use super::*;
use crate::css::fill_stroke::{self, Declaration, PaintColor};

fn sample(property: &str, from: &str, to: &str, t: f32) -> Declaration {
    let text = interpolate_property_value(property, from, to, t);
    parsed_paint_animation_value(property, &text).unwrap_or_else(|| panic!("{property}: {text}"))
}

#[test]
fn fill_stroke_animation_values_requested_defaults_do_not_select_sources() {
    let mut style = ComputedStyle::default();
    style.text.color = Color::rgb(12, 34, 56);
    let before = style.clone();
    let values = extract_animation_style_for(&style,
        |property| FILL_STROKE_ANIMATION_LONGHANDS.contains(&property));
    assert_eq!(values.len(), FILL_STROKE_ANIMATION_LONGHANDS.len());
    assert_eq!(crate::css::parse_color(&values["fill-color"]), Some(style.text.color));
    assert_eq!(crate::css::parse_color(&values["stroke-color"]), Some(Color::TRANSPARENT));
    assert_eq!(values["stroke-width"], "1px");
    assert_eq!(values["stroke-dasharray"], "none");
    assert_eq!(values["stroke-dashoffset"], "0px");
    assert_eq!(values["fill-opacity"], "1");
    assert_eq!(values["stroke-opacity"], "1");
    assert_eq!(style, before);
    assert!(!style.uses_unprefixed_fill());
    assert!(!style.uses_unprefixed_stroke());
    assert!(style.rare().fill_stroke.is_none());
}

#[test]
fn fill_stroke_animation_values_common_snapshots_do_not_eagerly_serialize_paint() {
    let style = ComputedStyle::default();
    STYLE_PROPERTIES_SERIALIZED.with(|count| count.set(0));
    let empty = extract_animation_style_for(&style, |_| false);
    assert!(empty.is_empty());
    assert_eq!(STYLE_PROPERTIES_SERIALIZED.with(|count| count.get()), 0);
    let common = extract_transitionable_style_for(&style, |_| false);
    assert!(FILL_STROKE_ANIMATION_LONGHANDS.iter().all(|property| !common.contains_key(*property)));
    assert!(style.rare().fill_stroke.is_none());
    STYLE_PROPERTIES_SERIALIZED.with(|count| count.set(0));
    let requested = extract_animation_style_for(&style, |property| property == "stroke-dashoffset");
    assert_eq!(requested.len(), 1);
    assert_eq!(STYLE_PROPERTIES_SERIALIZED.with(|count| count.get()), 1);
}

#[test]
fn fill_stroke_animation_values_snapshots_read_typed_lists_not_legacy_or_compatibility() {
    let mut style = ComputedStyle::default();
    for (property, value) in [("stroke-color", "red, currentcolor"),
        ("stroke-width", "1em, 10%"), ("stroke-dasharray", "2px 3% 1rem"),
        ("stroke-dashoffset", "-1em"), ("stroke-opacity", ".25"),
        ("-webkit-text-stroke", "9px blue")] {
        apply_property(&mut style, property, value);
    }
    let before = style.clone();
    let values = extract_animation_style_for(&style,
        |property| FILL_STROKE_ANIMATION_LONGHANDS.contains(&property));
    let Declaration::StrokeWidths(widths) = fill_stroke::parse("stroke-width", &values["stroke-width"]).unwrap()
        else { unreachable!() };
    assert_eq!(widths.as_ref(), &[CssLength::Em(1.0), CssLength::Percent(10.0)]);
    assert_eq!(values["stroke-opacity"], "0.25");
    assert_eq!(style, before);
}

#[test]
fn fill_stroke_animation_values_solid_color_lists_use_premultiplied_interpolation() {
    let Declaration::Colors(_, colors) = sample("stroke-color", "red, transparent", "blue, blue", 0.5)
        else { unreachable!() };
    assert_eq!(colors.as_ref(), &[PaintColor::Color(Color::rgb(128, 0, 128)),
        PaintColor::Color(Color::rgba(0, 0, 255, 128))]);
    let Declaration::Colors(_, colors) = sample("fill-color", "rgba(255,0,0,0)", "blue", 0.5)
        else { unreachable!() };
    assert_eq!(colors[0], PaintColor::Color(Color::rgba(0, 0, 255, 128)));
    assert!(transition_values_are_discrete("stroke-color", "red", "blue, green"));
    assert_eq!(interpolate_property_value("stroke-color", "red", "blue, green", 0.49), "red");
    assert_eq!(interpolate_property_value("stroke-color", "red", "blue, green", 0.5), "blue, green");
    assert!(interpolate_fill_stroke_value("fill-color", "currentcolor", "red", 0.5, None).is_none(),
        "runtime owns unresolved effective currentColor");
}

#[test]
fn fill_stroke_animation_values_widths_match_componentwise_and_preserve_contextual_units() {
    let Declaration::StrokeWidths(values) = sample("stroke-width", "1em, 4px", "2rem, 20%", 0.5)
        else { unreachable!() };
    assert_eq!(values.len(), 2);
    let used: Vec<_> = values.iter().map(|value| value.resolve(20.0, 400.0, 16.0)).collect();
    assert_eq!(used, [26.0, 42.0]);
    assert!(values.iter().any(CssLength::has_percentage));
    assert!(!transition_values_are_discrete("stroke-width", "1em, 4px", "2rem, 20%"));
    for (from, to) in [("1em, 4px", "2rem, 20%, 10px"), ("1px", "2px, 3px")] {
        assert!(transition_values_are_discrete("stroke-width", from, to));
        assert_eq!(interpolate_property_value("stroke-width", from, to, 0.49), from);
        assert_eq!(interpolate_property_value("stroke-width", from, to, 0.5), to);
    }
    let output = interpolate_property_value("stroke-width", "1em", "3em", 0.5);
    let Declaration::StrokeWidths(values) = fill_stroke::parse("stroke-width", &output).unwrap()
        else { unreachable!() };
    assert_eq!(values[0].resolve(10.0, 0.0, 16.0), 20.0);
    assert_eq!(values[0].resolve(30.0, 0.0, 16.0), 60.0);
}

#[test]
fn fill_stroke_animation_values_dash_lists_repeat_and_offsets_remain_signed_math() {
    let Declaration::DashArray(values) = sample("stroke-dasharray", "1px 2px 3px", "5px 6px", 0.5)
        else { unreachable!() };
    assert_eq!(values.len(), 6);
    assert_eq!(values.iter().map(|value| value.resolve(20.0, 400.0, 16.0)).collect::<Vec<_>>(),
        [3.0, 4.0, 4.0, 3.5, 3.5, 4.5]);
    let Declaration::DashOffset(offset) = sample("stroke-dashoffset", "-1em", "10%", 0.25)
        else { unreachable!() };
    assert!(offset.has_percentage());
    assert_eq!(offset.resolve(20.0, 400.0, 16.0), -5.0);
    assert_eq!(offset.resolve(20.0, 800.0, 16.0), 5.0);
    assert!(transition_values_are_discrete("stroke-dasharray", "none", "2px 4px"));
    assert_eq!(interpolate_property_value("stroke-dasharray", "none", "2px 4px", 0.49), "none");
    assert!(!transition_values_are_discrete("stroke-dashoffset", "-2px", "4%"));
}

#[test]
fn fill_stroke_animation_values_math_is_typed_and_does_not_use_reference_box() {
    let mut context = TransformSampleContext { current_color: None, reference_w: 1.0, reference_h: 2.0,
        lengths: TransformCtx { font_px: 20.0, root_font_px: 16.0, viewport_w: 800.0, viewport_h: 200.0 },
        viewport_axes: ViewportAxes::Horizontal };
    let from = "calc(10% + 1cqi)";
    let to = "min(2em, 20%)";
    let first = interpolate_property_value_with_context("stroke-width", from, to, 0.5, &context);
    context.reference_w = 1000.0;
    context.reference_h = 900.0;
    let second = interpolate_property_value_with_context("stroke-width", from, to, 0.5, &context);
    assert_eq!(first, second);
    let Declaration::StrokeWidths(values) = fill_stroke::parse("stroke-width", &first).unwrap()
        else { unreachable!() };
    assert!(crate::css::length_needs_container_context(&values[0]));
    assert!(values[0].has_percentage());
}

#[test]
fn fill_stroke_animation_values_discrete_geometry_and_opacity_are_property_specific() {
    for property in ["stroke-align", "stroke-linecap", "stroke-linejoin",
        "stroke-break", "fill-break", "fill-rule", "stroke-dash-justify", "fill-origin", "stroke-repeat"] {
        assert!(is_discrete_transition_property(property), "{property}");
    }
    assert!(!is_discrete_transition_property("stroke-miterlimit"));
    assert!(!transition_values_are_discrete("stroke-miterlimit", "4", "14"));
    assert_eq!(interpolate_property_value("stroke-miterlimit", "4", "14", 0.3), "7");
    assert_eq!(interpolate_property_value("stroke-miterlimit", "2", "8", -0.5), "1");
    assert_eq!(interpolate_property_value("fill-opacity", "25%", "75%", 0.5), "0.5");
    assert!(transition_values_are_discrete("stroke-dash-corner", "none", "2px"));
    assert!(!transition_values_are_discrete("stroke-dash-corner", "2px", "1em"));
    assert_eq!(paint_repeat_count(2, 3), Some(6));
    assert_eq!(paint_repeat_count(0, 3), None);
    assert_eq!(paint_repeat_count(usize::MAX, 2), None);
}

#[test]
fn fill_stroke_animation_values_current_color_uses_explicit_context_without_guessing() {
    let mut context = TransformSampleContext { current_color: Some(Color::rgb(0, 0, 255)),
        ..Default::default() };
    let midpoint = |context: &TransformSampleContext| {
        interpolate_property_value_with_context("fill-color", "currentcolor", "red", 0.5, context)
    };
    assert_eq!(crate::css::parse_color(&midpoint(&context)), Some(Color::rgb(128, 0, 128)));
    context.current_color = Some(Color::rgb(0, 128, 0));
    assert_eq!(crate::css::parse_color(&midpoint(&context)), Some(Color::rgb(128, 64, 0)));
    assert!(!transition_values_are_discrete("fill-color", "currentcolor", "red"));
    assert!(!transition_values_are_discrete("stroke-color", "red, currentcolor", "blue, green"));
    assert!(transition_values_are_discrete("stroke-color", "currentcolor", "blue, green"));
    assert!(interpolate_fill_stroke_value("fill-color", "currentcolor", "red", 0.5, None).is_none());
    let same = interpolate_property_value_with_context("fill-color", "currentcolor", "currentcolor",
        0.5, &context);
    assert_eq!(crate::css::parse_color(&same), context.current_color);
}

#[test]
fn fill_stroke_animation_values_keyframe_snapshots_preserve_symbolic_paint_only() {
    let mut style = ComputedStyle::default();
    style.text.color = Color::rgb(12, 34, 56);
    for (property, value) in [("fill-color", "currentcolor"),
        ("stroke-color", "red, currentcolor"), ("-webkit-text-stroke-color", "currentcolor"),
        ("-webkit-text-fill-color", "currentcolor")] {
        apply_property(&mut style, property, value);
    }
    let before = style.clone();
    let requested = |property: &str| matches!(property, "fill-color" | "stroke-color"
        | "-webkit-text-stroke-color" | "-webkit-text-fill-color");
    let symbolic = extract_keyframe_style_for(&style, requested);
    assert_eq!(symbolic.len(), 4);
    for property in ["fill-color", "-webkit-text-stroke-color", "-webkit-text-fill-color"] {
        assert_eq!(symbolic[property], "currentcolor");
    }
    let Declaration::Colors(_, colors) = fill_stroke::parse("stroke-color", &symbolic["stroke-color"]).unwrap()
        else { unreachable!() };
    assert_eq!(colors.as_ref(), &[PaintColor::Color(Color::rgb(255, 0, 0)), PaintColor::CurrentColor]);
    let old = extract_animation_style_for(&style, requested);
    let transitions = extract_transitionable_style_for(&style, requested);
    for property in symbolic.keys() {
        assert_eq!(old[property], transitions[property]);
        assert!(!old[property].contains("currentcolor"));
    }
    assert_eq!(style, before);
}

#[test]
fn fill_stroke_animation_values_keyframe_snapshots_stay_lazy_and_do_not_select_sources() {
    let style = ComputedStyle::default();
    let before = style.clone();
    STYLE_PROPERTIES_SERIALIZED.with(|count| count.set(0));
    let empty = extract_keyframe_style_for(&style, |_| false);
    assert_eq!(empty.capacity(), 0);
    assert_eq!(STYLE_PROPERTIES_SERIALIZED.with(|count| count.get()), 0);
    let values = extract_keyframe_style_for(&style, |property| property == "fill-color");
    assert_eq!(values.len(), 1);
    assert_eq!(values["fill-color"], "currentcolor");
    assert_eq!(STYLE_PROPERTIES_SERIALIZED.with(|count| count.get()), 1);
    assert_eq!(style, before);
    assert!(style.rare().fill_stroke.is_none());
    assert!(!style.uses_unprefixed_fill() && !style.uses_unprefixed_stroke());
}

#[test]
fn fill_stroke_animation_values_prefixed_current_color_uses_sample_context() {
    for property in ["-webkit-text-stroke-color", "-webkit-text-fill-color"] {
        let context = TransformSampleContext { current_color: Some(Color::rgb(0, 0, 255)),
            ..Default::default() };
        for (from, to) in [("currentcolor", "red"), ("red", "currentcolor")] {
            let value = interpolate_property_value_with_context(property, from, to, 0.5, &context);
            assert_eq!(crate::css::parse_color(&value), Some(Color::rgb(128, 0, 128)));
            assert!(!transition_values_are_discrete(property, from, to));
        }
        let value = interpolate_property_value_with_context(property, "currentcolor", "currentcolor", 0.5, &context);
        assert_eq!(crate::css::parse_color(&value), context.current_color);
        let value = interpolate_property_value_with_context(property, "transparent", "currentcolor", 0.5, &context);
        assert_eq!(crate::css::parse_color(&value), Some(Color::rgba(0, 0, 255, 128)));
        assert_eq!(interpolate_property_value(property, "currentcolor", "currentcolor", 0.5), "currentcolor");
        assert_eq!(interpolate_property_value(property, "currentcolor", "red", 0.49), "currentcolor");
        assert_eq!(interpolate_property_value(property, "currentcolor", "red", 0.5), "red");
    }
}

#[test]
fn fill_stroke_animation_values_symbolic_underlying_endpoints_follow_new_frame_color() {
    let mut style = ComputedStyle::default();
    style.text.color = Color::rgb(0, 255, 0);
    let values = extract_keyframe_style_for(&style, |property|
        matches!(property, "fill-color" | "-webkit-text-stroke-color" | "-webkit-text-fill-color"));
    for property in ["fill-color", "-webkit-text-stroke-color", "-webkit-text-fill-color"] {
        let from = &values[property];
        for (current, expected) in [(Color::rgb(0, 0, 255), Color::rgb(128, 0, 128)),
            (Color::rgb(0, 128, 0), Color::rgb(128, 64, 0))] {
            let context = TransformSampleContext { current_color: Some(current), ..Default::default() };
            let value = interpolate_property_value_with_context(property, from, "red", 0.5, &context);
            assert_eq!(crate::css::parse_color(&value), Some(expected));
        }
    }
    assert!(style.rare().fill_stroke.is_none());
}

fn used_opacity(value: &Declaration, font_px: f32, viewport_w: f32,
    query: QueryContainerSizes) -> f32 {
    use crate::css::fill_stroke::PaintOpacity;
    let Declaration::Opacity(_, value) = value else { panic!("expected opacity") };
    match value {
        PaintOpacity::Number(value) => *value,
        PaintOpacity::Calculation(node, percentage) => crate::css::calc::calculated_opacity(
            node.resolve_font_query_vp_wide(font_px, 0.0, 16.0, viewport_w, 600.0,
                query, &FontRelativeMetrics::default()), *percentage),
    }
}

#[test]
fn fill_stroke_animation_values_opacity_mixes_numbers_and_contextual_calculations() {
    for property in ["fill-opacity", "stroke-opacity"] {
        for (from, to) in [(".2", "calc(1vw / 10px)"), ("calc(1vw / 10px)", ".2")] {
            assert!(!transition_values_are_discrete(property, from, to));
            let result = sample(property, from, to, 0.5);
            assert!(matches!(&result, Declaration::Opacity(_,
                fill_stroke::PaintOpacity::Calculation(_, false))));
            assert!((used_opacity(&result, 20.0, 800.0, Default::default()) - 0.5).abs() < 1e-6);
            assert!((used_opacity(&result, 20.0, 400.0, Default::default()) - 0.3).abs() < 1e-6);
        }
    }
}

#[test]
fn fill_stroke_animation_values_opacity_percentage_math_normalizes_dimension() {
    for (from, to) in [
        ("calc((1vw / 10px) * 100%)", ".2"),
        (".2", "calc((1vw / 10px) * 100%)"),
        ("calc((1vw / 10px) * 100%)", "calc((1em / 100px) * 100%)"),
    ] {
        let result = sample("fill-opacity", from, to, 0.5);
        assert!(matches!(&result, Declaration::Opacity(_,
            fill_stroke::PaintOpacity::Calculation(_, false))));
        assert!((used_opacity(&result, 20.0, 800.0, Default::default()) - 0.5).abs() < 1e-6);
    }
}

#[test]
fn fill_stroke_animation_values_opacity_clamps_each_computed_endpoint_before_blending() {
    let from = "calc(-1 * 1vw / 1px)";
    let to = "calc(2 * 1vw / 1px)";
    for (t, expected) in [(0.0, 0.0), (0.25, 0.25), (0.75, 0.75), (1.0, 1.0),
        (-0.5, 0.0), (1.5, 1.0)] {
        let result = sample("stroke-opacity", from, to, t);
        assert_eq!(used_opacity(&result, 20.0, 100.0, Default::default()), expected);
    }
    let result = sample("fill-opacity", "-3", "calc(2 * 1vw / 1px)", 0.25);
    assert_eq!(used_opacity(&result, 20.0, 100.0, Default::default()), 0.25);
}

#[test]
fn fill_stroke_animation_values_opacity_retains_owner_context_not_transform_box() {
    let from = "calc(1em / 100px)";
    let to = "calc(1cqi / 10px)";
    let mut context = TransformSampleContext { reference_w: 1.0, reference_h: 2.0,
        ..Default::default() };
    let first = interpolate_property_value_with_context("fill-opacity", from, to, 0.5, &context);
    context.reference_w = 1000.0;
    context.reference_h = 900.0;
    context.lengths.font_px = 500.0;
    context.lengths.viewport_w = 2000.0;
    let second = interpolate_property_value_with_context("fill-opacity", from, to, 0.5, &context);
    assert_eq!(first, second);
    let result = parsed_paint_animation_value("fill-opacity", &first).unwrap();
    let query = QueryContainerSizes { inline: Some(600.0), ..Default::default() };
    assert!((used_opacity(&result, 20.0, 800.0, query) - 0.4).abs() < 1e-6);
    let query = QueryContainerSizes { inline: Some(200.0), ..Default::default() };
    assert!((used_opacity(&result, 40.0, 800.0, query) - 0.3).abs() < 1e-6);
    assert!(transition_values_are_discrete("fill-opacity", "calc(1px)", ".5"));
    assert!(interpolate_fill_stroke_value("stroke-opacity", ".2", "calc(1px)", 0.5, None).is_none());
}
