//! Declaration feature queries. A deferred (`Raw`) value is not a parse error.
//! Keep value validation separate from stylesheet storage/compilation choices.

use super::{calc, properties::PropertyId, property_defs, value_parse};

pub(super) fn declaration_value(id: PropertyId, value: &str) -> bool {
    if super::fill_stroke::is_property(id) {
        return super::fill_stroke::legacy_value_valid(id, value);
    }
    declaration_grammar(id, value)
}

pub(super) fn declaration_grammar(id: PropertyId, value: &str) -> bool {
    use PropertyId::*;
    if super::fill_stroke::is_property(id) {
        return super::fill_stroke::declaration_valid(id, value);
    }
    if let Some(valid) = value_parse::border_declaration_valid(id, value) {
        return valid;
    }
    if value_parse::is_radius_property(id) {
        return value_parse::radius_declaration_valid(id, value);
    }
    if value_parse::box_length_grammar(id).is_some() {
        return value_parse::parse_box_declaration(id, value).is_some();
    }
    if value_parse::is_sizing_property(id) {
        return value_parse::parse_sizing_length(id, value).is_some();
    }
    if super::box_alignment::is_property(id) {
        return super::box_alignment::parse(id, value).is_some();
    }
    let lower = value.to_ascii_lowercase();
    let v = lower.as_str();
    let keywords = |words: &str| words.split_whitespace().any(|word| word == v);
    let list = |words: &str, max: usize| keyword_list(v, words, max);
    match id {
        All => super::rule::css_wide_keyword(value).is_some(),
        PaintOrder => super::paint_order::parse(value).is_some(),
        WebkitTextStroke => super::text_stroke::parse_stroke(value).is_some(),
        WebkitTextStrokeWidth => super::text_stroke::parse_width(value).is_some(),
        WebkitTextStrokeColor | WebkitTextFillColor => super::text_stroke::parse_color(value).is_some(),
        GridTemplateColumns | GridTemplateRows => track_list(v),
        GridAutoColumns | GridAutoRows => track_sizes(v),
        GridTemplateAreas => super::grid_parse::parse_grid_template_areas_checked(value).is_some(),
        GridAutoFlow => super::property_defs::parse_grid_auto_flow(value).is_some(),
        GridColumnStart | GridColumnEnd | GridRowStart | GridRowEnd => grid_line(value),
        GridColumn | GridRow => slash_list(value, 2, grid_line),
        GridArea => slash_list(value, 4, grid_line),
        GridTemplate => super::grid_parse::validate_grid_template(value),
        Grid => super::grid_parse::validate_grid(value),
        Display if keywords("flow-root contents") => true,
        ContainerType => keywords("normal size inline-size"),
        ContainerName => v == "none" || identifiers(value),
        Container => {
            let parts: Vec<_> = value.split('/').collect();
            parts.len() <= 2
                && declaration_value(ContainerName, parts[0].trim())
                && (parts.len() == 1 || declaration_value(ContainerType, parts[1].trim()))
        }
        Contain => {
            keywords("none strict content") || list("size inline-size layout style paint", 4)
        }
        ContainIntrinsicSize => value_parse::parse_contain_intrinsic_size(value).is_some(),
        ContainIntrinsicWidth
        | ContainIntrinsicHeight
        | ContainIntrinsicInlineSize
        | ContainIntrinsicBlockSize => value_parse::parse_contain_intrinsic_axis(value).is_some(),
        ContentVisibility => keywords("visible auto hidden"),
        Transform => super::transform_parse::parse_css_transform_checked(v).is_some(),
        Translate => super::transform_parse::parse_individual_translate(v).is_some(),
        Rotate => super::transform_parse::parse_individual_rotate(v).is_some(),
        Scale => super::transform_parse::parse_individual_scale(v).is_some(),
        Filter | BackdropFilter => {
            super::apply::parse_css_filter_checked(v, crate::types::Color::BLACK).is_some()
        }
        TransformBox => keywords("content-box border-box fill-box stroke-box view-box"),
        TransformStyle => keywords("flat preserve-3d"),
        BackfaceVisibility => keywords("visible hidden"),
        Perspective => v == "none" || length(v, false, false),
        TransformOrigin => super::transform_parse::parse_transform_origin_checked(value).is_some(),
        PerspectiveOrigin => super::property_defs::parse_object_position_pair(value).is_some(),
        ObjectPosition => super::property_defs::parse_object_position_pair(value).is_some(),
        BackgroundPosition => comma_list(value, |p| {
            super::property_defs::parse_background_position_pair(p).is_some()
        }),
        MaskPosition => comma_list(value, |p| {
            super::property_defs::parse_background_position_pair(p).is_some()
        }),
        BackgroundPositionX | BackgroundPositionY => comma_list(value, |p| {
            super::property_defs::parse_background_position_axis(p, id == BackgroundPositionX).is_some()
        }),
        AnimationDuration | TransitionDuration => super::animation::parse_time_list(v, true).is_some(),
        AnimationDelay | TransitionDelay => {
            super::animation::parse_time_list(v, false).is_some()
        }
        AnimationTimingFunction | TransitionTimingFunction => {
            super::animation::parse_easing_list(value).is_some()
        }
        AnimationIterationCount => comma_list(v, |p| {
            p == "infinite" || calc::parse_nonnegative_number(p).is_some()
        }),
        AnimationDirection => comma_list(v, |p| {
            keyword_list(p, "normal reverse alternate alternate-reverse", 1)
        }),
        AnimationFillMode => comma_list(v, |p| keyword_list(p, "none forwards backwards both", 1)),
        AnimationPlayState => comma_list(v, |p| keyword_list(p, "running paused", 1)),
        AnimationComposition => comma_list(v, |p| keyword_list(p, "replace add accumulate", 1)),
        TransitionBehavior => comma_list(v, |p| keyword_list(p, "normal allow-discrete", 1)),
        WillChange => super::property_defs::parse_will_change_hints(value).is_some(),
        AnimationName => comma_list(value, |p| ident(p) || css_string(p)),
        TransitionProperty => super::animation::parse_transition_property_list(value).is_some(),
        Animation => super::animation::parse_animation_checked(value).is_some(),
        Transition => super::animation::parse_transition_checked(value).is_some(),
        ColorScheme => v == "normal" || list("light dark only", 3),
        ForcedColorAdjust => keywords("auto none preserve-parent-color"),
        ColorInterpolation => keywords("auto srgb linearrgb"),
        FontSize => value_parse::parse_font_size_checked(v).is_some(),
        FontWeight => {
            super::font::font_keyword(value)
                .is_some_and(|keyword| matches!(keyword.as_str(), "bolder" | "lighter"))
                || super::font::parse_absolute_font_weight_number(value).is_some()
        }
        FontFamily => super::font::parse_font_families(value).is_some(),
        FontStyle => super::font_face::normalize_font_style(value, false).is_some(),
        Font => font_shorthand(value),
        LineHeight => super::value_parse::parse_line_height_checked(value).is_some(),
        FontVariant => super::font::parse_font_variant_shorthand(value).is_some(),
        FontVariantAlternates => super::font::parse_font_variant_alternates(value).is_some(),
        FontStretch => super::font::parse_font_width(value).is_some(),
        FontFeatureSettings => super::font::parse_feature_settings_checked(value).is_some(),
        FontKerning => super::property_defs::parse_font_kerning(value).is_some(),
        FontVariationSettings => super::font::parse_variation_settings_checked(value).is_some(),
        FontSynthesis => v == "none" || list("weight style small-caps position", 4),
        FontSynthesisWeight | FontSynthesisSmallCaps | FontSynthesisPosition => {
            keywords("auto none")
        }
        FontSynthesisStyle => keywords("auto none oblique-only"),
        FontVariantCaps | FontVariantEmoji | FontVariantPosition => {
            super::font::parse_font_variant_keyword(value, id).is_some()
        }
        FontVariantLigatures | FontVariantNumeric | FontVariantEastAsian => {
            super::font::parse_font_variant_groups(value, id).is_some()
        }
        TextWrap => list("wrap nowrap balance pretty stable auto", 2),
        TextDecorationLine => super::value_parse::parse_decoration_line(value).is_some(),
        TextDecorationStyle => super::value_parse::parse_decoration_style(value).is_some(),
        TextDecorationThickness => super::value_parse::parse_decoration_thickness(value).is_some(),
        TextDecorationSkipInk => keywords("auto none all"),
        TextUnderlinePosition => super::property_defs::parse_text_underline_position(value).is_some(),
        TextUnderlineOffset => super::value_parse::parse_box_length(
            value, super::value_parse::BoxLengthGrammar::Offset,
        ).is_some(),
        TextOverflow => keywords("clip ellipsis") || css_string(value),
        TextDecoration => super::value_parse::parse_text_decoration(value).is_some(),
        TextShadow | BoxShadow => shadow(v, id == BoxShadow),
        TextEmphasisStyle => {
            keywords("none")
                || css_string(value)
                || list("filled open dot circle double-circle triangle sesame", 2)
        }
        TextEmphasisPosition => list("over under left right", 2),
        TextEmphasis => {
            declaration_value(TextEmphasisStyle, value)
                || values(v, 1, 3, |p| {
                    declaration_value(TextEmphasisStyle, p) || color(p)
                })
        }
        TextOrientation => keywords("mixed upright sideways"),
        TextCombineUpright => keywords("none all"),
        WhiteSpace => super::rule::parse_white_space_keyword(value).is_some(),
        OverflowWrap | WordWrap => keywords("normal anywhere break-word"),
        Hyphens => keywords("none manual auto"),
        Direction => keywords("ltr rtl"),
        ListStyleType => value_parse::parse_list_style_type(value).is_some(),
        ListStylePosition => value_parse::parse_list_style_position(value).is_some(),
        ListStyleImage => value_parse::parse_list_style_image(value).is_some(),
        ListStyle => value_parse::parse_list_style(value).is_some(),
        UnicodeBidi => keywords("normal embed isolate bidi-override isolate-override plaintext"),
        WritingMode => keywords("horizontal-tb vertical-rl vertical-lr sideways-rl sideways-lr"),
        AlignItems | AlignSelf | AlignContent | JustifyContent | JustifyItems | JustifySelf => {
            list(
                "normal auto stretch start end self-start self-end flex-start flex-end center left right baseline first last safe unsafe space-between space-around space-evenly legacy",
                3,
            )
        }
        RowGap | ColumnGap => v == "normal" || length(v, true, false),
        Gap => values(v, 1, 2, |p| p == "normal" || length(p, true, false)),
        Flex => keywords("initial") || value_parse::parse_flex(value).is_some(),
        FlexFlow => value_parse::parse_flex_flow(value).is_some(),
        FlexBasis => value_parse::parse_flex_basis(value).is_some(),
        PlaceContent => values(v, 1, 4, |p| {
            declaration_value(AlignContent, p) || declaration_value(JustifyContent, p)
        }),
        PlaceItems => values(v, 1, 4, |p| {
            declaration_value(AlignItems, p) || declaration_value(JustifyItems, p)
        }),
        PlaceSelf => values(v, 1, 4, |p| {
            declaration_value(AlignSelf, p) || declaration_value(JustifySelf, p)
        }),
        BorderCollapse => keywords("collapse separate"),
        BorderSpacing => value_parse::parse_border_spacing(value).is_some(),
        TableLayout => keywords("auto fixed"),
        CaptionSide => value_parse::parse_caption_side_checked(value).is_some(),
        EmptyCells => keywords("show hide"),
        ObjectFit => keywords("fill contain cover none scale-down"),
        AspectRatio => property_defs::parse_aspect_ratio(value).is_some(),
        ImageRendering => crate::types::ImageRendering::parse(value).is_some(),
        BoxDecorationBreak => crate::types::BoxDecorationBreak::parse(value).is_some(),
        MaskType => crate::types::SvgMaskType::parse(value).is_some(),
        ImageOrientation => keywords("none from-image"),
        PointerEvents => keywords(
            "auto none visiblepainted visiblefill visiblestroke visible painted fill stroke all bounding-box",
        ),
        UserSelect => keywords("auto none text all contain"),
        TouchAction => {
            keywords("auto none manipulation")
                || list(
                    "pan-x pan-left pan-right pan-y pan-up pan-down pinch-zoom",
                    3,
                )
        }
        Resize => keywords("none both horizontal vertical block inline"),
        Cursor => comma_list(v, |p| {
            keyword_list(
                p,
                "auto default none context-menu help pointer progress wait cell crosshair text vertical-text alias copy move no-drop not-allowed grab grabbing all-scroll col-resize row-resize n-resize e-resize s-resize w-resize ne-resize nw-resize se-resize sw-resize ew-resize ns-resize nesw-resize nwse-resize zoom-in zoom-out",
                1,
            ) || super::extract_url(p).is_some()
        }),
        Appearance => keywords(
            "auto none textfield menulist-button button checkbox radio menulist listbox textarea searchfield push-button square-button slider-horizontal progress-bar meter",
        ),
        FieldSizing => keywords("fixed content"),
        SliderOrientation => crate::types::SliderOrientation::parse(value).is_some(),
        ScrollBehavior => keywords("auto smooth"),
        ScrollSnapType => v == "none" || list("x y block inline both mandatory proximity", 2),
        ScrollSnapAlign => list("none start end center", 2),
        ScrollSnapStop => keywords("normal always"),
        OverflowAnchor => keywords("auto none"),
        OverscrollBehavior => list("auto contain none", 2),
        OverscrollBehaviorX | OverscrollBehaviorY => keywords("auto contain none"),
        ScrollbarWidth => value_parse::parse_scrollbar_width(value).is_some(),
        ScrollbarGutter => value_parse::parse_scrollbar_gutter(value).is_some(),
        ScrollbarColor => v == "auto" || values(v, 2, 2, color),
        Isolation => keywords("auto isolate"),
        MixBlendMode | BackgroundBlendMode => comma_list(v, |p| {
            keyword_list(
                p,
                "normal multiply screen overlay darken lighten color-dodge color-burn hard-light soft-light difference exclusion hue saturation color luminosity plus-lighter",
                1,
            )
        }),
        InterpolateSize => false, // Keyword storage exists, intrinsic-size interpolation does not.
        ColumnCount => value_parse::parse_column_count(value).is_some(),
        ColumnWidth => value_parse::parse_column_width(value).is_some(),
        Columns => value_parse::parse_columns(value).is_some(),
        ColumnSpan => keywords("none all"),
        ColumnFill => keywords("auto balance balance-all"),
        LineClamp => value_parse::parse_line_clamp(value).is_some(),
        Orphans | Widows => calc::parse_positive_integer(v).is_some(),
        TabSize => super::value_parse::parse_tab_size(v).is_some(),
        PageBreakBefore | PageBreakAfter => value_parse::parse_break_before_after(value, true).is_some(),
        PageBreakInside => value_parse::parse_break_inside(value, true).is_some(),
        BreakBefore | BreakAfter => value_parse::parse_break_before_after(value, false).is_some(),
        BreakInside => value_parse::parse_break_inside(value, false).is_some(),
        Quotes => value_parse::parse_quotes(value).is_some(),
        CounterReset => super::apply::parse_counter_reset_checked(value).is_some(),
        CounterSet | CounterIncrement => {
            super::apply::parse_counter_list_checked(value, 0).is_some()
        }
        StrokeWidth => length(v, true, false),
        StrokeDasharray => super::svg_stroke::parse_dasharray(value).is_some(),
        StrokeDashoffset => super::svg_stroke::parse_distance(value, false).is_some(),
        ColorInterpolationFilters => crate::types::SvgFilterColorInterpolation::parse(value).is_some(),
        Fill | Stroke if v == "none" || v.starts_with("url(") => true,
        Color
        | BackgroundColor
        | Fill
        | Stroke
        | FloodColor
        | BorderTopColor
        | BorderRightColor
        | BorderBottomColor
        | BorderLeftColor
        | BorderBlockStartColor
        | BorderBlockEndColor
        | BorderInlineStartColor
        | BorderInlineEndColor
        | OutlineColor
        | TextDecorationColor
        | TextEmphasisColor
        | ColumnRuleColor => color(v),
        CaretColor => v == "auto" || color(v),
        AccentColor => matches!(v, "auto" | "currentcolor") || color(v),
        MinInlineSize | MinBlockSize | MaxInlineSize | MaxBlockSize => {
            keywords("auto none min-content max-content fit-content stretch")
                || length(v, true, false)
        }
        MarginBlockStart | MarginBlockEnd | MarginInlineStart | MarginInlineEnd => {
            v == "auto" || length(v, true, true)
        }
        PaddingBlockStart | PaddingBlockEnd | PaddingInlineStart | PaddingInlineEnd => {
            v == "auto" || length(v, true, false)
        }
        ScrollPaddingTop | ScrollPaddingRight | ScrollPaddingBottom | ScrollPaddingLeft
        | ScrollPaddingBlockStart | ScrollPaddingBlockEnd | ScrollPaddingInlineStart | ScrollPaddingInlineEnd => {
            super::scroll_spacing::padding(value).is_some()
        }
        ScrollMarginTop | ScrollMarginRight | ScrollMarginBottom | ScrollMarginLeft
        | ScrollMarginBlockStart | ScrollMarginBlockEnd | ScrollMarginInlineStart | ScrollMarginInlineEnd => {
            super::scroll_spacing::margin(value).is_some()
        }
        Margin | Inset => values(v, 1, 4, |p| p == "auto" || length(p, true, true)),
        MarginBlock | MarginInline | InsetBlock | InsetInline => {
            values(v, 1, 2, |p| p == "auto" || length(p, true, true))
        }
        Padding => values(v, 1, 4, |p| length(p, true, false)),
        ScrollPadding => super::scroll_spacing::shorthand(value, true).is_some(),
        ScrollPaddingBlock | ScrollPaddingInline => super::scroll_spacing::pair(value, true).is_some(),
        ScrollMarginBlock | ScrollMarginInline => super::scroll_spacing::pair(value, false).is_some(),
        PaddingBlock | PaddingInline => values(v, 1, 2, |p| length(p, true, false)),
        ScrollMargin => super::scroll_spacing::shorthand(value, false).is_some(),
        Overflow => list("visible hidden clip scroll auto", 2),
        OverflowClipMargin => super::parse_overflow_clip_margin(v).is_some(),
        BorderTopLeftRadius
        | BorderTopRightRadius
        | BorderBottomLeftRadius
        | BorderBottomRightRadius
        | BorderStartStartRadius
        | BorderStartEndRadius
        | BorderEndStartRadius
        | BorderEndEndRadius => values(v, 1, 2, |p| length(p, true, false)),
        BorderRadius => slash_list(v, 2, |p| values(p, 1, 4, |p| length(p, true, false))),
        BorderBlockStartStyle
        | BorderBlockEndStyle
        | BorderInlineStartStyle
        | BorderInlineEndStyle
        | OutlineStyle
        | ColumnRuleStyle => value_parse::try_parse_border_style(v).is_some(),
        BorderBlockStartWidth
        | BorderBlockEndWidth
        | BorderInlineStartWidth
        | BorderInlineEndWidth
        | OutlineWidth
        | ColumnRuleWidth => keywords("thin medium thick") || length(v, false, false),
        OutlineOffset => length(v, false, true),
        ShapeMargin => super::shape::valid_shape_margin(value),
        BorderWidth => values(v, 1, 4, |p| declaration_value(OutlineWidth, p)),
        BorderBlockWidth | BorderInlineWidth => {
            values(v, 1, 2, |p| declaration_value(OutlineWidth, p))
        }
        BorderBlockStyle | BorderInlineStyle => values(v, 1, 2, |p| {
            value_parse::try_parse_border_style(p).is_some()
        }),
        BorderBlockColor | BorderInlineColor => values(v, 1, 2, color),
        BorderStyle => values(v, 1, 4, |p| {
            value_parse::try_parse_border_style(p).is_some()
        }),
        BorderColor => values(v, 1, 4, color),
        Border | BorderTop | BorderRight | BorderBottom | BorderLeft | BorderBlock
        | BorderInline | BorderBlockStart | BorderBlockEnd | BorderInlineStart
        | BorderInlineEnd | Outline | ColumnRule => values(v, 1, 3, |p| {
            declaration_value(OutlineWidth, p)
                || value_parse::try_parse_border_style(p).is_some()
                || color(p)
        }),
        BackgroundImage => comma_list(value, image),
        BorderImageSource => super::property_defs::is_border_image_source_token(value),
        MaskImage => super::property_defs::mask_image_is_valid(value),
        Mask => super::property_defs::mask_shorthand_is_valid(value),
        MaskSize => comma_list(value, |p| {
            super::property_defs::parse_background_size_layer(p).is_some()
        }),
        BackgroundSize => comma_list(v, |p| {
            matches!(p, "cover" | "contain")
                || values(p, 1, 2, |n| n == "auto" || length(n, true, false))
        }),
        MaskRepeat => comma_list(value, |p| {
            super::property_defs::parse_background_repeat_value(p).is_some()
        }),
        BackgroundRepeat => comma_list(value, |p| {
            super::property_defs::parse_background_repeat_value(p).is_some()
        }),
        BackgroundAttachment => comma_list(value, |p| {
            super::property_defs::parse_background_attachment_value(p).is_some()
        }),
        BackgroundOrigin => comma_list(value, |p| {
            super::property_defs::parse_background_origin_value(p).is_some()
        }),
        MaskOrigin => comma_list(v, |p| {
            keyword_list(
                p,
                "border-box padding-box content-box fill-box stroke-box view-box",
                1,
            )
        }),
        MaskClip => comma_list(v, |p| {
            keyword_list(
                p,
                "border-box padding-box content-box fill-box stroke-box view-box no-clip",
                1,
            )
        }),
        BackgroundClip => comma_list(value, |p| {
            super::property_defs::parse_background_clip_value(p).is_some()
        }),
        MaskMode => comma_list(v, |p| keyword_list(p, "match-source alpha luminance", 1)),
        MaskComposite => comma_list(v, |p| keyword_list(p, "add subtract intersect exclude", 1)),
        BorderImageRepeat => values(v, 1, 2, property_defs::is_border_image_repeat_keyword),
        BorderImageSlice => property_defs::valid_border_image_slice_declaration(v),
        BorderImageWidth => values(v, 1, 4, |p| {
            property_defs::valid_border_image_width(p)
        }),
        BorderImageOutset => values(v, 1, 4, |p| {
            property_defs::valid_border_image_outset(p)
        }),
        BorderImage => property_defs::parse_border_image(v).is_some(),
        Background => property_defs::valid_background_declaration(value),
        ClipPath => super::property_defs::valid_clip_path(value),
        ShapeOutside => super::shape::valid_shape_outside_non_image(value) || image(value),
        Clip => {
            v == "auto"
                || v.strip_prefix("rect(")
                    .and_then(|p| p.strip_suffix(')'))
                    .is_some_and(|p| {
                        let p = p.replace(',', " ");
                        values(&p, 4, 4, |t| t == "auto" || length(t, false, true))
                    })
        }
        MarginTrim => {
            v == "none"
                || list(
                    "block inline block-start block-end inline-start inline-end",
                    4,
                )
        }
        // These currently only retain their tokens; no used-value consumer
        // implements the feature. Registration alone must not advertise it.
        AnchorName | PositionAnchor | ViewTransitionName | AnimationTimeline | ScrollTimeline
        | OffsetPath => false,
        ZIndex if v == "auto" => true,
        FloodOpacity => calc::parse_alpha_value(v).is_some(),
        Opacity => calc::parse_opacity_value(v).is_some(),
        TextAlignLast => keyword_list(v, "auto start end left right center justify match-parent", 1),
        LetterSpacing | WordSpacing if super::syntax::keyword_eq(value, "normal") => true,
        Display
        | Position
        | Float
        | Clear
        | BoxSizing
        | OverflowX
        | OverflowY
        | Visibility
        | ZIndex
        | Width
        | Height
        | MinWidth
        | MinHeight
        | MaxWidth
        | MaxHeight
        | MarginTop
        | MarginRight
        | MarginBottom
        | MarginLeft
        | PaddingTop
        | PaddingRight
        | PaddingBottom
        | PaddingLeft
        | BorderTopWidth
        | BorderRightWidth
        | BorderBottomWidth
        | BorderLeftWidth
        | BorderTopStyle
        | BorderRightStyle
        | BorderBottomStyle
        | BorderLeftStyle
        | Top
        | Right
        | Bottom
        | Left
        | LetterSpacing
        | WordSpacing
        | TextAlign
        | TextTransform
        | TextIndent
        | WordBreak
        | FlexDirection
        | FlexWrap
        | FlexGrow
        | FlexShrink
        | Order
        | InlineSize
        | BlockSize
        | InsetBlockStart
        | InsetBlockEnd
        | InsetInlineStart
        | InsetInlineEnd => !matches!(
            super::pre_parse_value(id, v),
            crate::types::CssValue::Raw(_)
        ),
        VerticalAlign => value_parse::parse_vertical_align_checked(v).is_some(),
        Content | Unknown => false, // Content has its own structured validator.
FillColor | FillImage | FillOrigin | FillPosition | FillSize | FillRepeat | FillOpacity | FillRule | FillBreak | StrokeColor | StrokeImage | StrokeOrigin | StrokePosition | StrokeSize | StrokeRepeat | StrokeOpacity | StrokeAlign | StrokeLinecap | StrokeLinejoin | StrokeMiterlimit | StrokeBreak | StrokeDashCorner | StrokeDashJustify => false, // Staged typed paint; handled above.
    }
}

fn keyword_list(v: &str, words: &str, max: usize) -> bool {
    let tokens: Vec<_> = v.split_whitespace().collect();
    !tokens.is_empty()
        && tokens.len() <= max
        && tokens
            .iter()
            .all(|token| words.split_whitespace().any(|word| word == *token))
}

fn values(v: &str, min: usize, max: usize, check: impl Fn(&str) -> bool) -> bool {
    let tokens = value_parse::split_css_values(v);
    (min..=max).contains(&tokens.len()) && tokens.iter().all(|token| check(token))
}

fn comma_list(v: &str, check: impl Fn(&str) -> bool) -> bool {
    value_parse::split_top_level_commas(v)
        .iter()
        .all(|part| !part.trim().is_empty() && check(part.trim()))
}

fn slash_list(v: &str, max: usize, check: impl Fn(&str) -> bool) -> bool {
    let mut start = 0;
    let mut count = 0;
    for end in super::syntax::top_level_delimiters(v, b'/').chain(std::iter::once(v.len())) {
        count += 1;
        let part = v[start..end].trim();
        if count > max || part.is_empty() || !check(part) { return false; }
        start = end + 1;
    }
    true
}

pub(super) fn length(v: &str, percent: bool, negative: bool) -> bool {
    if v.parse::<f32>().is_ok_and(|n| n != 0.0)
        || (!percent && v.ends_with('%'))
        || (!negative && v.starts_with('-'))
    {
        return false;
    }
    value_parse::parse_length_checked(v).is_some_and(|n| {
        !matches!(
            n,
            crate::types::CssLength::Auto
                | crate::types::CssLength::None
                | crate::types::CssLength::MinContent
                | crate::types::CssLength::MaxContent
                | crate::types::CssLength::FitContent
        )
    })
}

fn color(v: &str) -> bool {
    super::syntax::keyword_eq(v, "currentcolor") || value_parse::parse_color(v).is_some()
}

fn ident(v: &str) -> bool {
    let mut chars = v.chars();
    chars
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_' || c == '-' || c == '\\')
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '\\'))
}

fn identifiers(v: &str) -> bool {
    !v.is_empty() && v.split_whitespace().all(ident)
}
fn css_string(v: &str) -> bool {
    super::apply::consume_css_string(v).is_some_and(|(_, rest)| rest.trim().is_empty())
}

fn grid_line(v: &str) -> bool {
    if v == "auto" {
        return true;
    }
    let parts = value_parse::split_css_values(v);
    !parts.is_empty()
        && parts.len() <= 3
        && parts
            .iter()
            .all(|p| ident(p) || calc::parse_css_integer(p).is_some_and(|n| n != 0))
}

fn font_shorthand(v: &str) -> bool {
    super::font::parse_font_shorthand(v).is_some()
}

pub(crate) fn image(v: &str) -> bool {
    super::property_defs::background_image_is_valid(v)
}

fn shadow(v: &str, box_shadow: bool) -> bool {
    if box_shadow {
        return super::shadow::parse_box_shadows(v).is_some();
    }
    super::shadow::parse_text_shadows(v).is_some()
}

fn track_sizes(v: &str) -> bool {
    let tokens = super::syntax::split_component_tokens(v);
    !tokens.is_empty() && tokens.into_iter()
        .all(|value| super::grid_parse::parse_single_track_checked(value).is_some())
}

fn track_list(v: &str) -> bool {
    super::grid_parse::validate_track_list(v)
}
