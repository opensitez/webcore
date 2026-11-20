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
    if let Some(valid) = super::corner_shape::declaration_valid(id, value) {
        return valid;
    }
    if let Some(valid) = value_parse::border_declaration_valid(id, value) {
        return valid;
    }
    if value_parse::is_radius_property(id) {
        return value_parse::radius_declaration_valid(id, value);
    }
    if super::anchor::mentions_anchor(value) {
        use super::anchor::{valid, AnchorContext};
        return match id {
            Top | Right | Bottom | Left | InsetBlockStart | InsetBlockEnd | InsetInlineStart
            | InsetInlineEnd => valid(value, AnchorContext::Inset),
            Inset => values(value, 1, 4, |part| part == "auto" || valid(part, AnchorContext::Inset)
                || value_parse::parse_box_length(part, value_parse::BoxLengthGrammar::Offset).is_some()),
            InsetBlock | InsetInline => values(value, 1, 2, |part| part == "auto"
                || valid(part, AnchorContext::Inset)
                || value_parse::parse_box_length(part, value_parse::BoxLengthGrammar::Offset).is_some()),
            _ if value_parse::is_sizing_property(id) => valid(value, AnchorContext::Size),
            _ if value_parse::box_length_grammar(id) == Some(value_parse::BoxLengthGrammar::Offset) =>
                value_parse::parse_box_declaration(id, value).is_some(),
            _ => false,
        };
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
    match id {
        Hyphens => return value_parse::parse_hyphens(value).is_some(),
        WordBreak => return value_parse::parse_word_break(value).is_some(),
        OverflowWrap | WordWrap => return value_parse::parse_overflow_wrap(value).is_some(),
        _ => {}
    }
    let lower = value.to_ascii_lowercase();
    let v = lower.as_str();
    let keywords = |words: &str| words.split_whitespace().any(|word| word == v);
    let list = |words: &str, max: usize| keyword_list(v, words, max);
    match id {
        All => super::rule::css_wide_keyword(value).is_some(),
        PaintOrder => super::paint_order::parse(value).is_some(),
        Zoom => super::zoom::parse(value).is_some(),
        ClipRule | TextAnchor | DominantBaseline | MarkerStart | MarkerMid | MarkerEnd | Marker | SvgPathLength =>
            super::svg_props::declaration_valid(id, value),
        WebkitTextStroke => super::text_stroke::parse_stroke(value).is_some(),
        WebkitTextStrokeWidth => super::text_stroke::parse_width(value).is_some(),
        WebkitTextStrokeColor | WebkitTextFillColor => super::text_stroke::parse_color(value).is_some(),
        GridTemplateColumns | GridTemplateRows => track_list(v),
        GridAutoColumns | GridAutoRows => track_sizes(v),
        GridTemplateAreas => super::grid_parse::parse_grid_template_areas_checked(value).is_some(),
        GridAutoFlow => super::property_defs::parse_grid_auto_flow(value).is_some(),
        FlowTolerance => super::property_defs::parse_flow_tolerance(value).is_some(),
        BlockStepSize => super::rhythm::parse_size(value).is_some(),
        BlockStepInsert => super::rhythm::parse_insert(value).is_some(),
        BlockStepAlign => super::rhythm::parse_align(value).is_some(),
        BlockStepRound => super::rhythm::parse_round(value).is_some(),
        BlockStep => super::rhythm::parse_shorthand(value).is_some(),
        GridLanesDirection => crate::types::GridLanesDirection::parse(value).is_some(),
        GridLanesPack => keywords("normal dense"),
        GridColumnStart | GridColumnEnd | GridRowStart | GridRowEnd | GridColumn | GridRow | GridArea =>
            super::grid_parse::prepare_grid_placement(id, value).is_some(),
        GridTemplate => super::grid_parse::validate_grid_template(value),
        Grid => super::grid_parse::validate_grid(value),
        Display if keywords("flow-root contents") => true,
        ContainerType => super::scroll_state::parse_container_type(value).is_some(),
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
        ObjectViewBox => super::property_defs::parse_object_view_box(value).is_some(),
        LinkParameters => super::property_defs::parse_link_parameters(value).is_some(),
        BackgroundPosition => comma_list(value, |p| {
            super::property_defs::parse_background_position_pair(p).is_some()
        }),
        // css-masking-1: `<position>#`, which (unlike `<bg-position>`) has no
        // three-value form; Chrome 154 rejects `right 10% bottom` too.
        MaskPosition => comma_list(value, |p| {
            super::property_defs::parse_object_position_pair(p).is_some()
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
        FontSize => value_parse::parse_font_size_checked(v).is_some() || v.eq_ignore_ascii_case("math"),
        MathDepth => {
            let value = v.trim();
            value.eq_ignore_ascii_case("auto-add")
                || calc::parse_css_integer(value).is_some()
                || value.get(..4)
                    .filter(|prefix| prefix.eq_ignore_ascii_case("add("))
                    .and_then(|_| value.get(4..))
                    .and_then(|body| body.strip_suffix(')'))
                    .is_some_and(|body| calc::parse_css_integer(body.trim()).is_some())
        }
        MathStyle => keyword_list(v, "normal compact", 1),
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
        FontSizeAdjust => super::font_adjust::parse_font_size_adjust(value).is_some(),
        FontOpticalSizing => super::font_adjust::parse_font_optical_sizing(value).is_some(),
        FontLanguageOverride => super::font_adjust::parse_font_language_override(value).is_some(),
        FontPalette => super::font_palette::parse_font_palette(value).is_some(),
        FontVariationSettings => super::font::parse_variation_settings_checked(value).is_some(),
        FontSynthesis => super::property_defs::parse_font_synthesis(value).is_some(),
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
        TextWrap => super::rule::parse_text_wrap(value).is_some(),
        TextWrapMode => super::rule::parse_text_wrap_mode(value).is_some(),
        TextWrapStyle => super::rule::parse_text_wrap_style(value).is_some(),
        WhiteSpaceCollapse => super::rule::parse_white_space_collapse(value).is_some(),
        TextDecorationLine => super::value_parse::parse_decoration_line(value).is_some(),
        TextDecorationStyle => super::value_parse::parse_decoration_style(value).is_some(),
        TextDecorationThickness => super::value_parse::parse_decoration_thickness(value).is_some(),
        TextDecorationSkipInk => keywords("auto none all"),
        TextDecorationFill | TextDecorationStroke => property_defs::parse_decoration_paint(value).is_some(),
        TextDecorationInset => super::value_parse::parse_text_decoration_inset(value).is_some(),
        TextDecorationSkipSpaces => super::property_defs::parse_text_decoration_skip_spaces(value).is_some(),
        TextGroupAlign => super::property_defs::parse_text_group_align(value).is_some(),
        TextBoxTrim => super::text_box::parse_trim(value).is_some(),
        TextBoxEdge => super::text_box::TextBoxEdge::parse(value).is_some(),
        TextBox => super::text_box::parse_shorthand(value).is_some(),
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
        TextEmphasisPosition => super::property_defs::parse_text_emphasis_position(value).is_some(),
        RubyPosition => super::property_defs::parse_ruby_position(value).is_some(),
        RubyAlign => super::property_defs::parse_ruby_align(value).is_some(),
        RubyOverhang => super::property_defs::parse_ruby_overhang(value).is_some(),
        TextJustify => super::property_defs::parse_text_justify(value).is_some(),
        TextAutospace => super::text_spacing::parse_text_autospace(value).is_some(),
        TextSpacingTrim => super::text_spacing::parse_text_spacing_trim(value).is_some(),
        HyphenateCharacter => super::property_defs::parse_hyphenate_character(value).is_some(),
        HyphenateLimitChars => super::property_defs::parse_hyphenate_limit_chars(value).is_some(),
        HangingPunctuation => super::text_spacing::parse_hanging_punctuation(value).is_some(),
        WordSpaceTransform => super::text_spacing::parse_word_space_transform(value).is_some(),
        TextFit => super::text_spacing::parse_text_fit(value).is_some(),
        TextEmphasis => {
            declaration_value(TextEmphasisStyle, value)
                || values(v, 1, 3, |p| {
                    declaration_value(TextEmphasisStyle, p) || color(p)
                })
        }
        TextOrientation => keywords("mixed upright sideways"),
        TextCombineUpright => keywords("none all"),
        WhiteSpace => super::rule::parse_white_space_keyword(value).is_some(),
        Hyphens | WordBreak | OverflowWrap | WordWrap => unreachable!("checked above"),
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
        VectorEffect => keywords("none non-scaling-stroke"),
        ImageOrientation => keywords("none from-image"),
        PointerEvents => crate::types::PointerEvents::parse(value).is_some(),
        UserSelect => keywords("auto none text all contain"),
        TouchAction => crate::types::TouchAction::parse(value).is_some(),
        LineBreak => crate::types::LineBreak::parse(value).is_some(),
        TextRendering => crate::types::TextRendering::parse(value).is_some(),
        Resize => keywords("none both horizontal vertical block inline"),
        Cursor => cursor(v),
        Appearance => super::property_defs::APPEARANCE_KEYWORDS.iter().any(|keyword| v.eq_ignore_ascii_case(keyword)),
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
        Overlay => keywords("none auto"),
        // One keyword table with the parser (`property_defs::BLEND_MODES`);
        // `mix-blend-mode` takes one value, `background-blend-mode` a list.
        MixBlendMode => property_defs::parse_mix_blend_mode(v).is_some(),
        BackgroundBlendMode => comma_list(v, |p| property_defs::parse_mix_blend_mode(p).is_some()),
        Interactivity => property_defs::parse_interactivity(v).is_some(),
        InterpolateSize => keywords("numeric-only allow-keywords"),
        ColumnCount => value_parse::parse_column_count(value).is_some(),
        ColumnWidth => value_parse::parse_column_width(value).is_some(),
        Columns => value_parse::parse_columns(value).is_some(),
        ColumnSpan => keywords("none all"),
        ColumnFill => crate::types::ColumnFill::parse(value).is_some(),
        ColumnHeight => value_parse::parse_column_height(value).is_some(),
        ColumnWrap => crate::types::ColumnWrap::parse(value).is_some(),
        LineClamp => value_parse::parse_line_clamp_shorthand(value).is_some(),
        WebkitLineClamp => value_parse::parse_line_clamp(value).is_some(),
        WebkitBoxOrient => super::property_defs::parse_webkit_box_orient(value).is_some(),
        WebkitBoxAlign => super::property_defs::parse_webkit_box_align(value).is_some(),
        WebkitBoxPack => super::property_defs::parse_webkit_box_pack(value).is_some(),
        WebkitBoxDirection => super::property_defs::parse_webkit_box_direction(value).is_some(),
        WebkitBoxFlex => super::property_defs::parse_webkit_box_flex(value).is_some(),
        MaxLines => value_parse::parse_max_lines(value).is_some(),
        BlockEllipsis => value_parse::parse_block_ellipsis(value).is_some(),
        Continue => crate::types::OverflowContinue::parse(value).is_some(),
        Orphans | Widows | FlexLineCount => calc::parse_positive_integer(v).is_some(),
        TabSize => super::value_parse::parse_tab_size(v).is_some(),
        PageBreakBefore | PageBreakAfter => value_parse::parse_break_before_after(value, true).is_some(),
        PageBreakInside => value_parse::parse_break_inside(value, true).is_some(),
        BreakBefore | BreakAfter => value_parse::parse_break_before_after(value, false).is_some(),
        Page => super::page::parse_page_property(value).is_some(),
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
        OutlineColor if v.eq_ignore_ascii_case("auto") => true,
        Color
        | BackgroundColor
        | Fill
        | Stroke
        | FloodColor
        | StopColor
        | LightingColor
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
        | TextEmphasisColor => color(v),
        ColumnRuleColor | RowRuleColor | RuleColor => super::gap_rule_colors::valid(value),
        CaretColor => super::caret::color_valid(value),
        CaretShape => super::caret::CaretShape::parse(value).is_some(),
        CaretAnimation => super::caret::parse_animation(value).is_some(),
        Caret => super::caret::parse_shorthand(value).is_some(),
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
        OverflowClipMargin | OverflowClipMarginTop | OverflowClipMarginRight | OverflowClipMarginBottom
        | OverflowClipMarginLeft | OverflowClipMarginBlockStart | OverflowClipMarginInlineStart
        | OverflowClipMarginBlockEnd | OverflowClipMarginInlineEnd | OverflowClipMarginInline
        | OverflowClipMarginBlock => super::parse_overflow_clip_margin(v).is_some(),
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
        | ColumnRuleStyle | RowRuleStyle => value_parse::try_parse_border_style(v).is_some(),
        OutlineStyle => value_parse::parse_outline_style(v).is_some(),
        BorderBlockStartWidth
        | BorderBlockEndWidth
        | BorderInlineStartWidth
        | BorderInlineEndWidth
        | OutlineWidth
        | ColumnRuleWidth | RowRuleWidth => keywords("thin medium thick") || length(v, false, false),
        OutlineOffset => v == "inset" || length(v, false, true),
        ShapeMargin => super::shape::valid_shape_margin(value),
        ShapeImageThreshold => super::calc::parse_alpha_value(value).is_some(),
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
        | BorderInlineEnd | Outline | ColumnRule | RowRule => values(v, 1, 3, |p| {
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
        SvgX | SvgY | SvgCx | SvgCy | SvgR | SvgRx | SvgRy => super::property_defs::svg_geometry_value_valid(
            match id { SvgX => "x", SvgY => "y", SvgCx => "cx", SvgCy => "cy", SvgR => "r", SvgRx => "rx", _ => "ry" }, v),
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
        MarginTrim => property_defs::parse_margin_trim(v).is_some(),
        // These currently only retain their tokens; no used-value consumer
        // implements the feature. Registration alone must not advertise it.
        AnchorName => v == "none" || comma_list(v, |name| name.starts_with("--") && name.len() > 2
            && super::syntax::keyword_token(name).is_some()),
        AnchorScope => super::anchor::parse_anchor_scope(v).is_some(),
        PositionAnchor => ["auto", "none", "normal"].iter().any(|keyword| v.eq_ignore_ascii_case(keyword)) || (v.starts_with("--") && v.len() > 2
            && super::syntax::keyword_token(v).is_some()),
        PositionArea => v == "none" || super::anchor::parse_position_area(v).is_some(),
        PositionTryFallbacks => v == "none" || super::anchor::parse_try_fallbacks(v).is_some(),
        PositionTryOrder => crate::types::PositionTryOrder::parse(v).is_some(),
        PositionVisibility => super::anchor::parse_position_visibility(v).is_some(),
        PositionTry => super::anchor::split_position_try(v).is_some(),
        AnimationTimeline => crate::types::AnimationTimeline::parse_list(v).is_some(),
        ScrollTimeline => crate::types::scroll_timeline_valid(v),
        AnimationRange => crate::types::parse_animation_range(v).is_some(),
        AnimationRangeStart | AnimationRangeEnd => crate::types::TimelineRangeEdge::parse_list(v).is_some(),
        ScrollTimelineName | ViewTimelineName => crate::types::parse_view_timeline_names(v).is_some(),
        ScrollTimelineAxis | ViewTimelineAxis => crate::types::parse_timeline_axes(v).is_some(),
        ViewTimeline => crate::types::parse_view_timeline(v).is_some(),
        ViewTimelineInset => crate::types::parse_view_timeline_insets(v).is_some(),
        TimelineScope => crate::types::timeline_scope_valid(v),
        OffsetPath => crate::types::motion::parse_offset_path(v).is_some(),
        OffsetDistance => crate::types::motion::parse_offset_distance(v).is_some(),
        OffsetRotate => crate::types::motion::parse_offset_rotate(v).is_some(),
        OffsetAnchor => crate::types::motion::parse_offset_anchor(v).is_some(),
        OffsetPosition => crate::types::motion::parse_offset_position(v).is_some(),
        Offset => crate::types::motion::parse_offset_shorthand(v).is_some(),
        // css-view-transitions-1: `none | <custom-ident>`, with the
        // named-element rendering consolidation implemented.
        ViewTransitionName => super::view_transition::valid_name_value(v),
        // css-view-transitions-2 §3.3: `none | <custom-ident>+`.
        ViewTransitionClass => super::view_transition::parse_class_value(v).is_some(),
        ViewTransitionScope => super::view_transition::parse_scope_value(v).is_some(),
        ViewTransitionGroup => super::view_transition::parse_group_value(v).is_some(),
        ZIndex if v == "auto" => true,
        FloodOpacity | StopOpacity => calc::parse_alpha_value(v).is_some(),
        Opacity => calc::parse_opacity_value(v).is_some(),
        TextAlignLast => keyword_list(v, "auto start end left right center justify match-parent", 1),
        LetterSpacing | WordSpacing if super::syntax::keyword_eq(value, "normal") => true,
        // `<length-percentage>` only: no unitless numbers, `auto` or `none`
        // (WPT `css-text/parsing/{letter,word}-spacing-invalid.html`,
        // `text-indent-invalid.html`).
        LetterSpacing | WordSpacing => length(v, true, true),
        // `<length-percentage> && hanging? && each-line?` (css-text-3 §7.1).
        TextIndent => super::property_defs::parse_text_indent(v).is_some(),
        Display => super::display_value::parse_display_value(v).is_some(),
        Position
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
        | TextAlign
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
        // css-text-3/4: a case keyword combines with `full-width` and `full-size-kana`.
        TextTransform => super::case_mapping::parse_text_transform(v).is_some(),
        Content | Unknown => false, // Content has its own structured validator.
BorderTopRadius | BorderRightRadius | BorderBottomRadius | BorderLeftRadius | BorderBlockStartRadius
        | BorderBlockEndRadius | BorderInlineStartRadius | BorderInlineEndRadius | CornerShape | CornerTopLeftShape
        | CornerTopRightShape | CornerBottomRightShape | CornerBottomLeftShape | CornerStartStartShape
        | CornerStartEndShape | CornerEndStartShape | CornerEndEndShape | CornerTopShape | CornerRightShape
        | CornerBottomShape | CornerLeftShape | CornerBlockStartShape | CornerBlockEndShape
        | CornerInlineStartShape | CornerInlineEndShape | Corner | CornerTopLeft | CornerTopRight
        | CornerBottomRight | CornerBottomLeft | CornerStartStart | CornerStartEnd | CornerEndStart | CornerEndEnd
        | CornerTop | CornerRight | CornerBottom | CornerLeft | CornerBlockStart | CornerBlockEnd
        | CornerInlineStart | CornerInlineEnd | BorderShape => false, // `corner_shape::declaration_valid`; handled above.
FillColor | FillImage | FillOrigin | FillPosition | FillSize | FillRepeat | FillOpacity | FillRule | FillBreak | StrokeColor | StrokeImage | StrokeOrigin | StrokePosition | StrokeSize | StrokeRepeat | StrokeOpacity | StrokeAlign | StrokeLinecap | StrokeLinejoin | StrokeMiterlimit | StrokeBreak | StrokeDashCorner | StrokeDashJustify => false, // Staged typed paint; handled above.
    }
}

fn keyword_list(v: &str, words: &str, max: usize) -> bool {
    let tokens: Vec<_> = super::syntax::split_component_values(v).into_iter().collect();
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
    // A colour function holding `currentcolor` is a `<color>` too (css-color-5).
    value_parse::is_color_component(v)
}

fn ident(v: &str) -> bool {
    let mut chars = v.chars();
    chars
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_' || c == '-' || c == '\\')
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '\\'))
}

fn identifiers(v: &str) -> bool {
    !v.is_empty() && super::syntax::split_component_values(v).into_iter().all(ident)
}
fn css_string(v: &str) -> bool {
    super::apply::consume_css_string(v).is_some_and(|(_, rest)| rest.trim().is_empty())
}

fn font_shorthand(v: &str) -> bool {
    super::font::parse_font_shorthand(v).is_some()
}

/// css-ui-4 `cursor`: `[<cursor-image> [<number> <number>]?,]* <keyword>`,
/// where a cursor image is `url()`, `image-set()` or a `light-dark()` of
/// those; gradients are not cursor images (WPT `cursor-valid`/`-invalid`).
/// `v` is already lowercased.
fn cursor(v: &str) -> bool {
    const KEYWORDS: &str = "auto default none context-menu help pointer progress wait cell crosshair text vertical-text alias copy move no-drop not-allowed grab grabbing all-scroll col-resize row-resize n-resize e-resize s-resize w-resize ne-resize nw-resize se-resize sw-resize ew-resize ns-resize nesw-resize nwse-resize zoom-in zoom-out";
    fn cursor_image(v: &str) -> bool {
        let v = v.trim();
        if let Some(inner) = v.strip_prefix("light-dark(").and_then(|rest| rest.strip_suffix(')')) {
            let parts = value_parse::split_top_level_commas(inner);
            return parts.len() == 2 && parts.iter().all(|part| {
                let part = part.trim();
                !part.starts_with("light-dark(") && cursor_image(part)
            });
        }
        if v.starts_with("image-set(") || v.starts_with("-webkit-image-set(") { return image(v); }
        super::apply::parse_url_function(v).is_some_and(|(_, end)| end == v.len())
    }
    let parts = value_parse::split_top_level_commas(v);
    let Some((keyword, images)) = parts.split_last() else { return false };
    keyword_list(keyword.trim(), KEYWORDS, 1) && images.iter().all(|item| {
        let tokens = value_parse::split_css_values(item.trim());
        match tokens.as_slice() {
            [image] => cursor_image(image),
            [image, x, y] => cursor_image(image)
                && calc::parse_css_number(x).is_some() && calc::parse_css_number(y).is_some(),
            _ => false,
        }
    })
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
