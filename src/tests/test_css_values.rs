//! Tests for CSS value AST: min(), max(), clamp(), calc() with proper resolution.

use crate::css::{parse_color, parse_length};

#[test]
fn svg_mask_type_checked_cascade_presentation_and_cssom() {
    use crate::types::SvgMaskType;
    assert_eq!(SvgMaskType::default(), SvgMaskType::Luminance);
    for value in ["alpha", "ALPHA", r"al\70 ha"] {
        assert_eq!(SvgMaskType::parse(value), Some(SvgMaskType::Alpha));
        assert!(crate::css::supports_condition_matches(&format!("(mask-type:{value})")));
    }
    for value in ["auto", "match-source", "alpha junk", "alpha,luminance", "\"alpha\""] {
        assert_eq!(SvgMaskType::parse(value), None);
        assert!(!crate::css::supports_condition_matches(&format!("(mask-type:{value})")));
    }
    let mut doc = crate::parse_html(r#"<style>
        @layer base, top;
        @layer base { #rollback { mask-type: alpha } }
        @layer top { #rollback { mask-type: luminance; mask-type: revert-layer } }
        #css { --mode:alpha; mask-type:var(--mode) }
        #inherit { mask-type:inherit } #unset { mask-type:unset }
        </style><svg><defs><mask id=parent mask-type=alpha>
        <mask id=plain></mask><mask id=inherit></mask><mask id=unset></mask>
        </mask><mask id=css mask-type=luminance></mask><mask id=rollback></mask>
        </defs></svg>"#);
    for (name, expected) in [("parent", "alpha"), ("plain", "luminance"),
        ("inherit", "alpha"), ("unset", "luminance"), ("css", "alpha"), ("rollback", "alpha")] {
        let id = doc.get_element_by_id(name).unwrap();
        assert_eq!(doc.computed_style_property(id, "mask-type"), expected, "{name}");
    }
}

#[test]
fn box_decoration_break_checked_keywords_defaults_and_copy() {
    use crate::types::{BoxDecorationBreak as B, ComputedStyle};
    let mut style = ComputedStyle::default();
    assert_eq!(style.rare().box_decoration_break, B::Slice);
    crate::css::apply_property(&mut style, "box-decoration-break", "slice");
    assert!(style.rare.is_none());
    for value in ["CLONE", r"cl\6f ne", " /*before*/ clone /*after*/ "] {
        assert_eq!(B::parse(value), Some(B::Clone));
        assert!(crate::css::supports_condition_matches(&format!("(box-decoration-break:{value})")));
    }
    crate::css::apply_property(&mut style, "-webkit-box-decoration-break", "clone");
    for value in ["", "auto", "clone slice", "clone junk", "clone,", "\"clone\"", "cl one"] {
        assert_eq!(B::parse(value), None, "{value}");
        assert!(!crate::css::supports_condition_matches(&format!("(box-decoration-break:{value})")), "{value}");
        crate::css::apply_property(&mut style, "box-decoration-break", value);
        assert_eq!(style.rare().box_decoration_break, B::Clone, "{value}");
    }
    let def = crate::css::property_defs::get(crate::css::properties::PropertyId::BoxDecorationBreak);
    assert!(!def.inherited);
    let mut copied = ComputedStyle::default();
    (def.copy)(&mut copied, &style);
    assert_eq!(copied.rare().box_decoration_break, B::Clone);
    (def.copy)(&mut copied, &ComputedStyle::default());
    assert_eq!(copied.rare().box_decoration_break, B::Slice);
    assert_eq!(crate::dom::computed_style::discrete_style_value(&style, "box-decoration-break").as_deref(), Some("clone"));
    crate::css::apply_property(&mut style, "all", "initial");
    assert_eq!(style.rare().box_decoration_break, B::Slice);
}

#[test]
fn box_decoration_break_cascade_variables_alias_cssom_and_rollback() {
    let mut doc = crate::parse_html(r#"<style>
        @layer base, top;
        @layer base { #rollback { box-decoration-break: clone } }
        @layer top { #rollback { box-decoration-break: slice; box-decoration-break: revert-layer } }
        #parent { box-decoration-break: clone }
        #compiled { box-decoration-break: clone; box-decoration-break: invalid }
        #variable { --decoration: clone; box-decoration-break: var(--decoration) }
        #inherit { box-decoration-break: inherit }
        #unset { box-decoration-break: unset }
        #initial { box-decoration-break: clone; box-decoration-break: initial }
        #revert { box-decoration-break: clone; box-decoration-break: revert }
        @supports (-webkit-box-decoration-break: clone) { #supports { box-decoration-break: clone } }
        </style><div id=parent>
        <div id=plain></div><div id=compiled></div><div id=variable></div>
        <div id=inherit></div><div id=unset></div><div id=initial></div>
        <div id=revert></div><div id=rollback></div><div id=supports></div>
        <div id=inline style='-webkit-box-decoration-break:clone'></div></div>"#);
    for (name, expected) in [("plain", "slice"), ("compiled", "clone"),
        ("variable", "clone"), ("inherit", "clone"), ("unset", "slice"),
        ("initial", "slice"), ("revert", "slice"), ("rollback", "clone"),
        ("supports", "clone"), ("inline", "clone")] {
        let id = doc.get_element_by_id(name).unwrap();
        assert_eq!(doc.computed_style_property(id, "box-decoration-break"), expected, "{name}");
        assert_eq!(doc.computed_style_property(id, "-webkit-box-decoration-break"), expected, "{name} alias");
    }
    let inline = doc.get_element_by_id("inline").unwrap();
    doc.set_style_property(inline, "box-decoration-break", "slice");
    assert_eq!(doc.computed_style_property(inline, "box-decoration-break"), "slice");
    doc.set_style_property(inline, "box-decoration-break", "clone junk");
    assert_eq!(doc.get_style_property(inline, "box-decoration-break").as_deref(), Some("slice"));
    assert_eq!(doc.computed_style_property(inline, "box-decoration-break"), "slice");
    doc.set_style_property(inline, "box-decoration-break", "inherit");
    assert_eq!(doc.computed_style_property(inline, "box-decoration-break"), "clone");
}

#[test]
fn gradient_interpolation_methods_reach_all_declaration_paths_and_cssom() {
    for kind in ["linear", "radial", "conic", "repeating-linear", "repeating-radial", "repeating-conic"] {
        for method in ["srgb", "srgb-linear", "xyz-d50", "xyz-d65", "display-p3", "display-p3-linear", "a98-rgb", "prophoto-rgb", "rec2020", "lab", "oklab", "hsl", "hwb longer hue", "lch increasing hue", "oklch decreasing hue"] {
            let source = format!("{kind}-gradient(in {method}, red, blue)");
            assert!(crate::css::supports_condition_matches(&format!("(background-image:{source})")), "{source}");
            let mut doc = crate::parse_html(&format!("<style>#compiled{{background-image:{source}}}
                #variable{{--image:{source};background-image:var(--image)}}
                @supports(background-image:{source}){{#supports{{background-image:{source}}}}}
                </style><div id=compiled></div><div id=variable></div><div id=supports></div>
                <div id=inline style='background-image:{source}'></div>"));
            for id in ["compiled", "variable", "supports", "inline"] {
                let node = doc.get_element_by_id(id).unwrap();
                assert!(doc.get_node(node).unwrap().style.rare().gradient_interpolation.is_some(), "{source}: {id}");
                assert!(doc.computed_style_property(node, "background-image").contains(&format!("in {method}")), "{source}: {id}");
            }
        }
    }
}

#[test]
fn predefined_rgb_color_and_interpolation_values_reach_all_declaration_paths() {
    use crate::types::Color;
    for (name, channels, midpoint) in [
        ("display-p3", [95,128,156], [128,10,145]),
        ("display-p3-linear", [165,188,205], [188,0,188]),
        ("a98-rgb", [89,129,155], [129,0,129]),
        ("prophoto-rgb", [69,151,173], [186,3,157]),
        ("rec2020", [64,123,151], [160,18,144]),
    ] {
        let mix = format!("color-mix(in {name},red,blue)");
        let expected = Color::rgb(midpoint[0],midpoint[1],midpoint[2]);
        assert_eq!(parse_color(&mix), Some(expected), "{mix}");
        assert!(parse_color(&format!("color-mix(in {name} longer hue,red,blue)")).is_none());
        for source in [format!("color({name} .4 .5 .6)"), format!("color({name} calc(40%) .5 .6)")] {
            let expected = Color::rgb(channels[0],channels[1],channels[2]);
            assert_eq!(parse_color(&source), Some(expected), "{source}");
            assert!(crate::css::supports_condition_matches(&format!("(color:{source})")));
            let doc = crate::parse_html(&format!("<style>#compiled{{color:{source}}}
                #variable{{--source:{source};color:var(--source)}}
                @supports(color:{source}){{#supports{{color:{source}}}}}</style>
                <p id=compiled></p><p id=variable></p><p id=supports></p>
                <p id=inline style='color:{source}'></p>"));
            for id in ["compiled", "variable", "supports", "inline"] {
                let node = doc.get_element_by_id(id).unwrap();
                assert_eq!(doc.get_node(node).unwrap().style.text.color,expected,"{id}: {source}");
            }
        }
    }
}

#[test]
fn xyz_interpolation_alias_and_linear_midpoint_reach_color_mix_and_gradients() {
    use crate::types::{Color, ComputedStyle};
    for name in ["xyz", "xyz-d50", "xyz-d65"] {
        let midpoint = parse_color(&format!("color-mix(in {name},black,white)")).unwrap();
        assert_eq!(midpoint, Color::rgb(188,188,188), "{name}");
        assert_eq!(parse_color(&format!("color-mix(in {name},rgb(255 0 0 / 20%),rgb(0 0 255 / 80%))")),
            parse_color("color-mix(in srgb-linear,rgb(255 0 0 / 20%),rgb(0 0 255 / 80%))"));
        assert!(parse_color(&format!("color-mix(in {name} longer hue,red,blue)")).is_none());
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style,"background-image", &format!("linear-gradient(in {name},black,white)"));
        assert_eq!(style.rare().gradient_interpolation.unwrap().space.name(),
            if name == "xyz" { "xyz-d65" } else { name });
    }
}

#[test]
fn gradient_interpolation_preludes_validate_order_and_preserve_previous_images() {
    use crate::types::ComputedStyle;
    for source in ["linear-gradient(red in srgb, blue)", "linear-gradient(in srgb longer hue, red, blue)",
        "linear-gradient(in oklab increasing hue, red, blue)", "radial-gradient(in bogus, red, blue)",
        "conic-gradient(in hsl sideways hue, red, blue)", "linear-gradient(in hsl shorter, red, blue)",
        "linear-gradient(in srgb in oklab, red, blue)"] {
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "background-image", "linear-gradient(in oklab, red, blue)");
        let previous = style.clone();
        crate::css::apply_property(&mut style, "background-image", source);
        assert_eq!(style, previous, "{source}");
        assert!(!crate::css::supports_condition_matches(&format!("(background-image:{source})")), "{source}");
    }
    for source in ["linear-gradient(to right in srgb-linear,red,blue)",
        "linear-gradient(in srgb-linear to right,red,blue)",
        r"radial-gradient(circle at center \69n oklab, red, blue)",
        "conic-gradient(from 45deg at right top in hsl longer hue,red,blue)"] {
        assert!(crate::css::supports_condition_matches(&format!("(background-image:{source})")), "{source}");
    }
}

#[test]
fn gradient_interpolation_survives_layers_inheritance_resets_and_streaming() {
    let mut frame = crate::frame::EngineFrame::empty(500.0, 400.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(br#"<!doctype html><style>
        #parent{width:200px;height:100px;background-image:linear-gradient(in srgb-linear,black,white),radial-gradient(in oklab,red,blue)}
        #child{background-image:inherit;width:80px;height:40px}
        </style><div id=parent><div id=child></div>"#);
    frame.update_frame();
    for id in ["parent", "child"] {
        let node = frame.doc.get_element_by_id(id).unwrap();
        let image = frame.doc.computed_style_property(node,"background-image");
        assert!(image.contains("in srgb-linear") && image.contains("in oklab"), "{id}: {image}");
    }
    frame.feed_html_chunk(b"</div>");
    frame.finish_loading();
    frame.update_frame();
    let child = frame.doc.get_element_by_id("child").unwrap();
    frame.set_style(child, "background-image", "none");
    frame.update_frame();
    assert!(frame.doc.get_node(child).unwrap().style.rare().gradient_interpolation.is_none());
}

#[test]
fn conic_gradient_cssom_retains_angle_and_percentage_stop_types() {
    for (source, expected) in [
        ("conic-gradient(from 0 at center, red calc(10% + 36deg), blue max(50%, 270deg))",
         "conic-gradient(rgb(255, 0, 0) 72deg, rgb(0, 0, 255) 270deg)"),
        ("conic-gradient(from calc(1turn / 4), red 20%, blue 270deg)",
         "conic-gradient(from 90deg, rgb(255, 0, 0) 20%, rgb(0, 0, 255) 270deg)"),
        ("conic-gradient(red calc(10% + 10%), blue 75%)",
         "conic-gradient(rgb(255, 0, 0) 20%, rgb(0, 0, 255) 75%)"),
        ("conic-gradient(red 10deg 50%, blue 300deg)",
         "conic-gradient(rgb(255, 0, 0) 10deg, rgb(255, 0, 0) 50%, rgb(0, 0, 255) 300deg)"),
        ("repeating-conic-gradient(at right top, red 10deg, 90deg, blue 300deg)",
         "repeating-conic-gradient(at 100% 0%, rgb(255, 0, 0) 10deg, 90deg, rgb(0, 0, 255) 300deg)"),
    ] {
        let mut doc = crate::parse_html(&format!(r#"<!doctype html><style>
            #compiled {{background-image:{source}}}
            #variable {{--image:{source};background-image:var(--image)}}
            @supports(background-image:{source}) {{#supports {{background-image:{source}}}}}
            </style><div id=compiled></div><div id=variable></div><div id=supports></div>
            <div id=inline style="background-image:{source}"></div>"#));
        for id in ["compiled", "variable", "supports", "inline"] {
            let id = doc.get_element_by_id(id).unwrap();
            assert_eq!(doc.computed_style_property(id, "background-image"), expected, "{source}");
        }
    }
}

#[test]
fn conic_gradient_typed_positions_do_not_depend_on_a_length_basis() {
    use crate::types::{ComputedStyle, GradientStopPosition, TransformCtx};
    let mut style = ComputedStyle::default();
    crate::css::apply_property(&mut style, "background-image",
        "conic-gradient(red 10deg, 90deg, blue 300deg)");
    let authored = style.rare().gradient_stops.clone();
    assert!(matches!(authored[0].authored_position, Some(GradientStopPosition::Angle(10.0))));
    assert!(matches!(authored[1].authored_position, Some(GradientStopPosition::Angle(90.0))));
    let a = crate::css::resolve_gradient_color_stops(&authored, 20.0, TransformCtx::default());
    let b = crate::css::resolve_gradient_color_stops(&authored, 400.0, TransformCtx::default());
    assert_eq!(a, b);
    assert!((a.first().unwrap().1 - 10.0 / 360.0).abs() < 0.000001);
    assert!((a.last().unwrap().1 - 300.0 / 360.0).abs() < 0.000001);
    assert_eq!(style.rare().gradient_stops, authored);
}

#[test]
fn gradient_descriptor_angles_use_shared_typed_math_and_tokens() {
    use crate::types::{ComputedStyle, GradientDirection, GradientType};
    for (descriptor, angle) in [
        ("0", 0.0), ("-0", 0.0), ("calc(1turn / 8)", 45.0),
        ("min(90deg, .5turn)", 90.0), (r"90d\65 g", 90.0),
        (r"t\6f  r\69ght", 90.0), ("to/**/right", 90.0),
    ] {
        let source = format!("linear-gradient({descriptor}, red, blue)");
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "background-image", &source);
        assert_eq!(style.background.gradient_type, GradientType::Linear, "{source}");
        assert_eq!(style.background.gradient_direction, GradientDirection::Angle(angle), "{source}");
        assert!(crate::css::supports_condition_matches(&format!("(background-image:{source})")), "{source}");
    }
}

#[test]
fn gradient_radial_descriptors_preserve_tokens_and_radius_numeric_types() {
    use crate::types::{ComputedStyle, CssLength, GradientRadialShape, GradientType};
    for source in [r"radial-gradient(c\69 rcle a\74  r\69 ght t\6f p, red, blue)",
        "radial-gradient(circle/**/at/**/right/**/top, red, blue)"] {
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "background-image", source);
        assert_eq!(style.background.gradient_type, GradientType::Radial, "{source}");
        assert_eq!(style.background.gradient_radial_shape, GradientRadialShape::Circle);
        assert_eq!(style.background.gradient_radial_position_x, CssLength::Percent(100.0));
        assert_eq!(style.background.gradient_radial_position_y, CssLength::Percent(0.0));
    }
    for source in ["radial-gradient(circle calc(20% + 10px), red, blue)",
        "radial-gradient(calc(0% + 10px), red, blue)",
        "radial-gradient(circle min(10px, 20%), red, blue)"] {
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "background-image", "linear-gradient(red, blue)");
        let prior = style.clone();
        crate::css::apply_property(&mut style, "background-image", source);
        assert_eq!(style, prior, "{source}");
        assert!(!crate::css::supports_condition_matches(&format!("(background-image:{source})")), "{source}");
    }
}

#[test]
fn gradient_conic_positions_share_angle_percentage_math() {
    use crate::types::{ComputedStyle, GradientType};
    for source in [
        "conic-gradient(from 0, red calc(10% + 36deg), blue max(50%, 270deg))",
        r"conic-gradient(fr\6f m calc(1turn / 4) a\74  center, r\65 d c\61lc(10% + 36deg), blue max(50%, 270deg))",
    ] {
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "background-image", source);
        assert_eq!(style.background.gradient_type, GradientType::Conic, "{source}");
        let stops = &style.rare().gradient_stops;
        assert!((stops[0].position - 0.2).abs() < 0.00001, "{source}");
        assert!((stops[1].position - 0.75).abs() < 0.00001, "{source}");
        assert!(crate::css::supports_condition_matches(&format!("(background-image:{source})")), "{source}");
    }
}

#[test]
fn gradient_color_stop_tokens_are_not_split_at_escape_terminators() {
    use crate::types::{Color, ComputedStyle, GradientType};
    for source in [r"linear-gradient(r\65 d 10%, blue)",
        r"radial-gradient(r\65 d 10%, blue)",
        "linear-gradient(rgb(255/**/0/**/0)/**/10%, blue)"] {
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "background-image", source);
        assert_ne!(style.background.gradient_type, GradientType::None, "{source}");
        assert_eq!(style.rare().gradient_stops[0].color, Color::rgb(255, 0, 0), "{source}");
        assert_eq!(style.rare().gradient_stops[0].position, 0.1);
    }
}

#[test]
fn gradient_invalid_descriptors_do_not_partially_replace_image_geometry() {
    use crate::types::ComputedStyle;
    for source in ["conic-gradient(from 90deg at top, red, bogus)",
        "conic-gradient(at center from 45deg, red, blue)",
        "linear-gradient(90 deg, red, blue)",
        "linear-gradient(calc(1px), red, blue)",
        "radial-gradient(circle 20%, red, blue)",
        "conic-gradient(red calc(10% + 1px), blue)"] {
        let mut style = ComputedStyle::default();
        crate::css::apply_gradient(&mut style, "radial-gradient(circle 30px at 20% 30%, red, blue)");
        let prior = style.clone();
        crate::css::apply_gradient(&mut style, source);
        assert_eq!(style, prior, "direct parse: {source}");
        crate::css::apply_property(&mut style, "background-image", source);
        assert_eq!(style, prior, "declaration: {source}");
        assert!(!crate::css::supports_condition_matches(&format!("(background-image:{source})")), "{source}");
    }
}

#[test]
fn gradient_angular_math_respects_types_and_top_level_zero() {
    use crate::css::calc::{parse_css_angle_percentage_turns, parse_css_percentage};
    for (source, expected) in [("25%", 0.25), ("90deg", 0.25),
        ("0", 0.0), ("calc(10% + 36deg)", 0.2),
        ("calc(10% / 10% * 90deg)", 0.25), ("min(50%,270deg)", 0.5),
        ("calc(NaN * 1deg)", 0.0)] {
        let actual = parse_css_angle_percentage_turns(source).unwrap();
        assert!((actual - expected).abs() < 0.00001, "{source}: {actual}");
    }
    for source in ["5", "1px", "calc(0)", "calc(10% + 1px)", "90 deg", "90deg + 1deg"] {
        assert_eq!(parse_css_angle_percentage_turns(source), None, "{source}");
    }
    for source in ["-0%", "calc(-0 * 1%)"] {
        assert!(parse_css_percentage(source).unwrap().is_sign_positive(), "{source}");
        assert!(parse_css_angle_percentage_turns(source).unwrap().is_sign_positive(), "{source}");
    }
}

#[test]
fn sizing_property_grammar_is_shared_by_raw_compiled_logical_and_supports_paths() {
    use crate::css::{apply_property, properties, supports_condition_matches};
    use crate::types::{ComputedStyle, CssValue};
    for property in ["width", "height", "min-width", "min-height", "max-width", "max-height",
        "inline-size", "block-size", "min-inline-size", "min-block-size", "max-inline-size", "max-block-size"] {
        let id = properties::resolve(property);
        let maximum = property.starts_with("max-");
        for value in ["0", "20px", "20%", "min-content", "max-content", "fit-content",
            "fit-content(20px)", "calc(-20px)", "calc(infinity * 1px)",
            if maximum { r"n\6f ne" } else { r"a\75 to" }] {
            assert!(supports_condition_matches(&format!("({property}:{value})")), "{property}: {value}");
            assert!(matches!(crate::css::pre_parse_value(id, value), CssValue::Length(_)),
                "compiled {property}: {value}");
        }
        for value in ["-1px", "-10%", "3", "content", "banana", "fit-content(auto)",
            if maximum { "auto" } else { "none" }] {
            let mut style = ComputedStyle::default();
            apply_property(&mut style, property, "37px");
            let prior = style.clone();
            apply_property(&mut style, property, value);
            assert_eq!(style, prior, "raw {property}: {value}");
            assert!(matches!(crate::css::pre_parse_value(id, value), CssValue::Raw(_)),
                "compiled {property}: {value}");
            assert!(!supports_condition_matches(&format!("({property}:{value})")),
                "supports {property}: {value}");
        }
    }
}

#[test]
fn sizing_invalid_rules_preserve_winners_and_invalid_variables_use_initial_values() {
    use crate::types::CssLength;
    let doc = crate::tests::harness::parse_and_layout(r#"<!doctype html><style>
        #rule, #inline { width:83px; max-width:120px; }
        #rule { width:none !important; max-width:auto !important; }
        #variable { width:83px; --bad:none; width:var(--bad); }
        #max-variable { max-width:120px; --bad:auto; max-width:var(--bad); }
        #logical { writing-mode:vertical-rl; inline-size:47px; max-inline-size:90px;
            inline-size:-4px; max-inline-size:auto; }
        </style><div id=rule>x</div><div id=inline style="width:-2px;max-width:auto">x</div>
        <div id=variable>x</div><div id=max-variable>x</div><div id=logical>x</div>"#, 700.0);
    for id in ["rule", "inline"] {
        let style = &doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap().style;
        assert_eq!(style.box_.width, CssLength::Px(83.0));
        assert_eq!(style.box_.max_width, CssLength::Px(120.0));
    }
    let get = |id| &doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap().style;
    assert_eq!(get("variable").box_.width, CssLength::Auto);
    assert_eq!(get("max-variable").box_.max_width, CssLength::None);
    assert_eq!(get("logical").box_.height, CssLength::Px(47.0));
    assert_eq!(get("logical").box_.max_height, CssLength::Px(90.0));
}

#[test]
fn sizing_length_keywords_and_functions_use_shared_css_tokens() {
    use crate::types::CssLength;
    use crate::css::{apply_property, supports_condition_matches};
    for (value, expected) in [
        (r"a\75 to", CssLength::Auto),
        ("AUTO", CssLength::Auto),
        (r"m\69 n-content", CssLength::MinContent),
        (r"MAX-C\4f NTENT", CssLength::MaxContent),
        (r"f\69 t-content", CssLength::FitContent),
        (r"str\65 tch", CssLength::Stretch),
        (r"f\69 t-content(24px)", CssLength::FitContentArg(Box::new(CssLength::Px(24.0)))),
    ] {
        assert_eq!(parse_length(value), expected, "{value}");
        assert_eq!(parse_length(value), expected, "cached {value}");
        let mut style = crate::types::ComputedStyle::default();
        apply_property(&mut style, "width", "37px");
        apply_property(&mut style, "width", value);
        assert_eq!(style.box_.width, expected, "applied {value}");
        assert!(supports_condition_matches(&format!("(width:{value})")), "supports {value}");
    }
    let mut style = crate::types::ComputedStyle::default();
    for property in ["margin-left", "left"] {
        assert!(supports_condition_matches(&format!("({property}:a\\75 to)")));
        apply_property(&mut style, property, r"a\75 to");
    }
    assert_eq!(style.spacing.margin_left, CssLength::Auto);
    assert_eq!(style.box_.left, CssLength::Auto);
    for value in ["fit-content(banana)", "fit-content(auto)", "fit-content(-1px)",
        "fit-content(2)", "fit-content(10px) extra", "min/**/-content"] {
        let prior = style.clone();
        apply_property(&mut style, "width", value);
        assert_eq!(style, prior, "invalid {value}");
        assert!(!supports_condition_matches(&format!("(width:{value})")), "invalid supports {value}");
    }
    assert!(!supports_condition_matches(r"(padding:a\75 to)"));
    let nested = format!("{}10px{}", "fit-content(".repeat(4096), ")".repeat(4096));
    assert_eq!(parse_length(&nested), CssLength::Auto);
    assert!(!supports_condition_matches(&format!("(padding:{nested})")));
}

#[test]
fn transform_origin_rejects_invalid_axis_pairs_and_extra_components() {
    for value in ["", "left left", "top bottom", "top 10px", "10px right", "auto", "min-content", "12", "right 10px bottom 20px", "left top 10%", "left top calc(10% + 2px)", "left top garbage"] {
        let mut style = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut style, "transform-origin", "23px 37px");
        let previous = style.rare().transform_origin.clone();
        crate::css::apply_property(&mut style, "transform-origin", value);
        assert_eq!(style.rare().transform_origin, previous, "{value}");
    }
}

#[test]
fn origin_parsers_keep_math_and_escaped_keyword_tokens() {
    use crate::types::CssLength;
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "transform-origin", r"t\6f p r\69 ght");
    assert_eq!(style.rare().transform_origin.as_deref(), Some(&crate::types::TransformOrigin {
        x: CssLength::Percent(100.0), y: CssLength::Percent(0.0), z: CssLength::Zero,
    }));
    crate::css::apply_property(&mut style, "perspective-origin", "calc(50% + 2px) top");
    let origin = style.rare().perspective_origin.clone().unwrap();
    assert_eq!(origin[0].resolve(16.0, 100.0, 16.0), 52.0);
    assert_eq!(origin[1], CssLength::Percent(0.0));
    crate::css::apply_property(&mut style, "perspective-origin", "left left");
    assert_eq!(style.rare().perspective_origin.as_deref(), Some(origin.as_ref()));
}

#[test]
fn origin_support_queries_follow_property_specific_grammar() {
    for (property, value, valid) in [
        ("transform-origin", "left left", false),
        ("transform-origin", "right 10px bottom 20px", false),
        ("transform-origin", "left top 10%", false),
        ("transform-origin", "left top calc(2px - 5px)", true),
        ("transform-origin", r"t\6f p r\69 ght", true),
        ("perspective-origin", "left left", false),
        ("perspective-origin", "calc(50% + 2px) top", true),
        ("perspective-origin", "right 10px bottom 20px", true),
    ] {
        let doc = crate::tests::harness::parse_and_layout(&format!(
            "<style>#probe{{width:10px}}@supports ({property}:{value}){{#probe{{width:20px}}}}</style><div id=probe></div>"
        ),400.0);
        let probe = crate::dom::query_selector(&doc.root, "#probe").unwrap();
        assert_eq!(probe.layout.content_rect.w, if valid {20.0} else {10.0}, "{property}: {value}");
    }
}

#[test]
fn origin_validation_reaches_inline_variable_and_valid_z_paths() {
    use crate::types::CssLength;
    let doc = crate::tests::harness::parse_and_layout(
        "<style>#variable{--bad:left left;transform-origin:23px 37px;transform-origin:var(--bad)}#valid{--origin:calc(50% + 2px) top;transform-origin:var(--origin)}#depth{transform-origin:left top calc(2px - 5px)}</style><div id=inline style='transform-origin:23px 37px;transform-origin:top bottom'></div><div id=variable></div><div id=valid></div><div id=depth></div>",
        400.0,
    );
    let origin = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().style.rare().transform_origin.as_deref().cloned();
    assert_eq!(origin("inline"), Some(crate::types::TransformOrigin {
        x: CssLength::Px(23.0), y: CssLength::Px(37.0), z: CssLength::Zero,
    }));
    assert!(origin("variable").is_none());
    let crate::types::TransformOrigin { x, y, .. } = origin("valid").unwrap();
    assert_eq!(x.resolve(16.0,100.0,16.0), 52.0);
    assert_eq!(y, CssLength::Percent(0.0));
    let depth = origin("depth").unwrap();
    assert_eq!(depth.x, CssLength::Percent(0.0));
    assert_eq!(depth.y, CssLength::Percent(0.0));
    assert_eq!(depth.z.resolve(16.0, 0.0, 16.0), -3.0);
}

#[test]
fn static_origin_components_are_shared_and_match_raw_application() {
    use crate::css::{apply_css_value, apply_property_by_id_str, properties::PropertyId, rule::pre_parse_value};
    use crate::types::{ComputedStyle, CssValue};
    for (id, source) in [
        (PropertyId::TransformOrigin, "calc(50% + 2px) top calc(1em - 2rem)"),
        (PropertyId::PerspectiveOrigin, "right 10px bottom 20px"),
        (PropertyId::ObjectPosition, "calc(50% + 2px) top"),
    ] {
        let compiled = pre_parse_value(id, source);
        assert!(!matches!(compiled, CssValue::Raw(_)));
        let mut typed = ComputedStyle::default();
        assert!(typed.rare.is_none());
        let mut raw = typed.clone();
        apply_css_value(&mut typed, id, &compiled);
        apply_property_by_id_str(&mut raw, id, source);
        assert_eq!(typed, raw, "{id:?}");
        match &compiled {
            CssValue::TransformOrigin(origin) => {
                assert!(std::sync::Arc::ptr_eq(origin, typed.rare().transform_origin.as_ref().unwrap()));
            }
            CssValue::LengthPair(pair) if id == PropertyId::PerspectiveOrigin => {
                assert!(std::sync::Arc::ptr_eq(pair, typed.rare().perspective_origin.as_ref().unwrap()));
            }
            _ => {}
        }
        for dependent in ["var(--origin)", "env(--origin, 10px) top"] {
            assert!(matches!(pre_parse_value(id, dependent), CssValue::Raw(_)));
        }
        for invalid in ["left left", "top bottom", "auto"] {
            assert!(matches!(pre_parse_value(id, invalid), CssValue::Raw(_)));
        }
    }
}

#[test]
fn perspective_origin_resolves_context_and_css_wide_values() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_vp(
        "<!doctype html><style>html{font-size:20px}.probe{box-sizing:border-box;width:200px;height:100px;font-size:40px;border:5px solid;padding:10px}#edge{perspective-origin:right 10px bottom 20px}#relative{perspective-origin:calc(1em + 10%) calc(2rem + 10%)}#reset{perspective-origin:top left;perspective-origin:initial}#parent{perspective-origin:50% 50%}#child{width:120px;height:60px;perspective-origin:inherit}</style><div id=default class=probe></div><div id=edge class=probe></div><div id=relative class=probe></div><div id=reset class=probe></div><div id=parent><div id=child class=probe></div></div>",
        400.0, 600.0,
    );
    for (name, expected) in [
        ("default", "100px 50px"),
        ("edge", "190px 80px"),
        ("relative", "60px 50px"),
        ("reset", "100px 50px"),
        ("child", "60px 30px"),
    ] {
        let id = doc.get_element_by_id(name).unwrap();
        assert_eq!(doc.computed_style_property_current(id, "perspective-origin"), expected, "{name}");
    }
}

#[test]
fn transform_origin_retains_depth_and_serializes_resolved_lengths() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_vp(
        "<!doctype html><style>html{font-size:20px}.probe{box-sizing:border-box;width:200px;height:100px;font-size:40px}#relative{transform-origin:calc(50% + 2px) 20% calc(1em - 3rem)}#zero{transform-origin:10px 20px 0px}#reset{transform-origin:10px 20px 3em;transform-origin:initial}</style><div id=default class=probe></div><div id=relative class=probe></div><div id=zero class=probe></div><div id=reset class=probe></div>",
        400.0, 600.0,
    );
    for (name, expected) in [
        ("default", "100px 50px"),
        ("relative", "102px 20px -20px"),
        ("zero", "10px 20px"),
        ("reset", "100px 50px"),
    ] {
        let id = doc.get_element_by_id(name).unwrap();
        assert_eq!(doc.computed_style_property_current(id, "transform-origin"), expected, "{name}");
    }
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "transform-origin", "left top 2em");
    let mut child = crate::types::ComputedStyle::default();
    (crate::css::property_defs::get(crate::css::properties::PropertyId::TransformOrigin).copy)(&mut child, &style);
    // Inheritance keeps the depth, with `em` resolved against the source's
    // font size (computed value is an absolute length; WPT
    // `transform-inherit-origin-001`).
    let inherited = child.rare().transform_origin.as_ref().unwrap();
    assert_eq!((inherited.x.clone(), inherited.y.clone()), (crate::types::CssLength::Percent(0.0), crate::types::CssLength::Percent(0.0)));
    assert_eq!(inherited.z, crate::types::CssLength::Px(32.0));
    crate::css::apply_property(&mut child, "transform-origin", "10px 20px");
    assert_eq!(child.rare().transform_origin.as_ref().unwrap().z, crate::types::CssLength::Zero);
}

#[test]
fn object_position_rejects_invalid_values_without_losing_fallback() {
    for value in ["", "left left", "top bottom", "top 10px", "10px left", "right 10px top", "right 10px bottom 20px junk", "auto", "min-content", "2", "center garbage"] {
        let mut style = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut style, "object-position", "23px 37px");
        crate::css::apply_property(&mut style, "object-position", value);
        assert_eq!(style.box_.object_position_x, crate::types::CssLength::Px(23.0), "{value}");
        assert_eq!(style.box_.object_position_y, crate::types::CssLength::Px(37.0), "{value}");
    }
}

#[test]
fn position_keywords_decode_shared_tokens_and_keep_axis_grammar() {
    use crate::types::CssLength;
    for property in ["object-position", "background-position"] {
        let mut style = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut style, property, r"r\69 ght 10px b\6f ttom 20px");
        let (x, y) = if property == "object-position" {
            (&style.box_.object_position_x, &style.box_.object_position_y)
        } else { (&style.background.background_position_x, &style.background.background_position_y) };
        assert_eq!(x.resolve(16.0, 100.0, 16.0), 90.0, "{property}");
        assert_eq!(y.resolve(16.0, 100.0, 16.0), 80.0, "{property}");
    }
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "object-position", "center 12px");
    assert_eq!(style.box_.object_position_x, CssLength::Percent(50.0));
    assert_eq!(style.box_.object_position_y, CssLength::Px(12.0));
}

#[test]
fn position_feature_queries_share_complete_property_grammar() {
    for (property, value, valid) in [
        ("object-position", "left left", false),
        ("object-position", "right 10px top", false),
        ("object-position", r"r\69 ght top", true),
        ("background-position", "left left", false),
        ("background-position", "right 10px top", true),
        ("background-position", "left top, right bottom", true),
        ("background-position", "min-content", false),
        ("background-position-x", "top", false),
        ("background-position-y", "right", false),
    ] {
        let doc = crate::tests::harness::parse_and_layout(&format!(
            "<style>#probe{{width:10px}}@supports ({property}:{value}){{#probe{{width:20px}}}}</style><div id=probe></div>"
        ), 400.0);
        let probe = crate::dom::query_selector(&doc.root, "#probe").unwrap();
        assert_eq!(probe.layout.content_rect.w, if valid {20.0} else {10.0}, "{property}: {value}");
    }
}

#[test]
fn object_position_validation_reaches_inline_variable_and_inheritance_paths() {
    use crate::types::CssLength;
    let doc = crate::tests::harness::parse_and_layout(
        "<style>#parent{object-position:5px 7px}#ordinary{object-position:23px 37px;object-position:left left}#variable{--bad:top 10px;object-position:23px 37px;object-position:var(--bad)}#valid{--edge:right 10px bottom 20px;object-position:var(--edge)}</style><div id=parent><img id=ordinary><img id=inline style='object-position:23px 37px;object-position:top bottom'><img id=variable><img id=valid><img id=inherited style='object-position:inherit'></div>",
        400.0,
    );
    for (id, x, y) in [("ordinary",23.0,37.0), ("inline",23.0,37.0), ("variable",50.0,50.0), ("valid",90.0,80.0), ("inherited",5.0,7.0)] {
        let style = &crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().style;
        assert_eq!(style.box_.object_position_x.resolve(16.0,100.0,16.0), x, "{id}");
        assert_eq!(style.box_.object_position_y.resolve(16.0,100.0,16.0), y, "{id}");
        if id == "variable" { assert_eq!(style.box_.object_position_x, CssLength::Percent(50.0)); }
    }
}

#[test]
fn bad_declaration_tokens_preserve_fallbacks_and_later_declarations() {
    for bad in [
        "'broken\n",
        "fn('broken\n)",
        "url(a b)",
        "url(a\"b)",
        "red)",
        "[red)]",
        "fn([red)])",
        "red !no !important",
        "red !important !important",
    ] {
        let source = format!("--x:good;--x:{bad};color:green;width:10px");
        let plain = crate::css::parse_declarations(&source);
        assert_eq!(plain.get("--x").map(String::as_str), Some("good"), "{bad}");
        assert_eq!(
            plain.get("color").map(String::as_str),
            Some("green"),
            "{bad}"
        );
        assert_eq!(
            plain.get("width").map(String::as_str),
            Some("10px"),
            "{bad}"
        );
        let (normal, important) = crate::css::parse_declarations_important(&source);
        assert_eq!(normal.get("--x").map(String::as_str), Some("good"), "{bad}");
        assert_eq!(
            normal.get("color").map(String::as_str),
            Some("green"),
            "{bad}"
        );
        assert!(important.is_empty(), "{bad}");
    }
    for valid in [
        "fn(!x)",
        "{a:1;b:2}",
        "[red blue]",
        "'a\\\nb'",
        "url(a\\ b)",
    ] {
        let source = format!("--x:{valid};color:green");
        let values = crate::css::parse_declarations(&source);
        assert_eq!(
            values.get("--x").map(String::as_str),
            Some(valid),
            "{valid}"
        );
    }
}

#[test]
fn css_input_filtering_reaches_stylesheets_and_inline_declarations() {
    let source = "--nul:a\0b;--line:'a\\\r\nb';--ff:'c\\\x0cd';color:red";
    let expected =
        crate::css::parse_declarations("--nul:a\u{fffd}b;--line:'a\\\nb';--ff:'c\\\nd';color:red");
    assert_eq!(crate::css::parse_declarations(source), expected);
    let (normal, important) = crate::css::parse_declarations_important(source);
    assert!(important.is_empty());
    for (name, value) in &expected {
        assert_eq!(normal.get(name), Some(value));
    }
    let rules = crate::css::parse_stylesheet(&format!(".a\0b\r\n{{{source}}}")).unwrap();
    assert_eq!(rules.len(), 1);
    for (name, value) in &expected {
        assert_eq!(rules[0].declarations.get(name), Some(value));
    }
    assert_eq!(
        crate::css::parse_selector(".a\0b"),
        crate::css::parse_selector(".a\u{fffd}b")
    );
}

#[test]
fn css_urls_use_lexical_names_and_preserve_opaque_source() {
    for (source, expected) in [
        (r"url(icon\))", "icon)"),
        (r"url(icon\)", "icon)"),
        (r"url(icon\ )", "icon "),
    ] {
        assert_eq!(
            crate::css::extract_url(source).as_deref(),
            Some(expected),
            "{source}"
        );
    }
    for source in [
        r"u\72 l(icon.svg)",
        r#"u\72 l("icon.svg")"#,
        r#"url("icon.svg" /* ) */ )"#,
    ] {
        assert_eq!(
            crate::css::extract_url(source).as_deref(),
            Some("icon.svg"),
            "{source}"
        );
        for property in ["background", "background-image", "mask", "mask-image"] {
            let mut style = crate::types::ComputedStyle::default();
            crate::css::apply_property(&mut style, property, source);
            let url = if property.starts_with("mask") {
                &style.rare().mask_image_url
            } else {
                &style.background.background_image_url
            };
            assert_eq!(url, "icon.svg", "{property}: {source}");
        }
    }
    for source in [
        r#""url(fake.svg)""#,
        "/* url(fake.svg) */ none",
        "noturl(fake.svg)",
    ] {
        assert_eq!(crate::css::extract_url(source), None, "{source}");
    }
    let source = r#"/* url(comment.svg) */ .a { content: "url(string.svg)"; background: u\72 l(real.svg); } .b { background: url(bad url); mask: url(next.svg); }"#;
    let resolved = crate::css::resolve_css_urls(source, "https://example.test/css/main.css");
    assert!(resolved.contains("/* url(comment.svg) */"), "{resolved}");
    assert!(
        resolved.contains(r#"content: "url(string.svg)""#),
        "{resolved}"
    );
    assert!(
        resolved.contains("url('https://example.test/css/real.svg')"),
        "{resolved}"
    );
    assert!(resolved.contains("url(bad url)"), "{resolved}");
    assert!(
        resolved.contains("url('https://example.test/css/next.svg')"),
        "{resolved}"
    );
    assert_eq!(resolved.matches(".b {").count(), 1, "{resolved}");
}

#[test]
fn image_set_function_and_descriptor_names_follow_css_tokens() {
    use crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio as select;
    for source in [
        r#"ima\67 e-set("low.png" 1x, "high.png" 2x)"#,
        r#"image-set("low.png" 1x, "high.png" 2\78)"#,
        r#"image-set("low.png" 1x, "high.png" 192d\70 i)"#,
        r#"image-set("low.png" 1x, "high.png" 2x t\79 pe("image/png"))"#,
        r#"image-set("low.png" 1x, "high.png" calc(2dppx /* ) , */ + 0dppx))"#,
    ] {
        assert_eq!(select(source, 2.0).as_deref(), Some("high.png"), "{source}");
        for property in ["background-image", "background", "mask-image", "mask"] {
            let mut style = crate::types::ComputedStyle::default();
            crate::css::apply_property(&mut style, property, source);
            let url = if property.starts_with("mask") {
                &style.rare().mask_image_url
            } else {
                &style.background.background_image_url
            };
            assert_eq!(url, "low.png", "{property}: {source}");
        }
    }
    for source in [
        r#"-webkit-image-set("low.png" 1x, "high.png" 2x)"#,
        r#"-webkit-ima\67 e-set("low.png" 1x, "high.png" 2x)"#,
    ] {
        let mut style = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut style, "background", source);
        assert_eq!(style.background.background_image_url, "low.png", "{source}");
    }
    for source in [
        r#"image-set("low.png" 1x) extra"#,
        r#"image-set("low.png" 1\25)"#,
        r#"image-set("low.png" 1x type("image/png") extra)"#,
    ] {
        assert_eq!(select(source, 1.0), None, "{source}");
    }
}

#[test]
fn computed_image_set_preserves_options_and_resolves_urls_and_density() {
    let mut doc = crate::parse_html("<div id=target></div>");
    doc.base_url = "https://example.test/pages/index.html".into();
    doc.set_viewport(800.0, 600.0);
    let target = doc.get_element_by_id("target").unwrap();
    let source = r#"-webkit-image-set("low.png" 96dpi, url(high.png) type("image/png") calc(1dppx + 1dppx), "unsupported.bin" 3x type("application/unknown"))"#;
    doc.set_style_property(target, "background-image", source);
    doc.set_style_property(target, "mask-image", &format!("none, {source}"));
    let expected = "image-set(url(\"https://example.test/pages/low.png\") 1dppx, url(\"https://example.test/pages/high.png\") 2dppx type(\"image/png\"), url(\"https://example.test/pages/unsupported.bin\") 3dppx type(\"application/unknown\"))";
    assert_eq!(
        doc.computed_style_property(target, "background-image"),
        expected
    );
    assert_eq!(
        doc.computed_style_property(target, "mask-image"),
        format!("none, {expected}")
    );
    let generation = doc.layout_generation;
    let original = doc.get_node(target).unwrap().style.clone();
    assert_eq!(
        doc.computed_style_property_current(target, "background-image"),
        expected
    );
    assert!(std::sync::Arc::ptr_eq(
        &original,
        &doc.get_node(target).unwrap().style
    ));
    assert_eq!(doc.layout_generation, generation);
    assert_eq!(
        doc.get_node(target).unwrap().style.background.background_image_url,
        "low.png"
    );
    assert_eq!(
        crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio(source, 4.0)
            .as_deref(),
        Some("high.png"),
        "unsupported candidates remain in computed values, never in resource selection"
    );
    assert!(
        doc.get_style_property(target, "background-image")
            .unwrap()
            .contains("96dpi"),
        "specified readback must not be replaced by computed descriptors"
    );
}

#[test]
fn computed_image_set_file_urls_keep_their_scheme_and_normalize_segments() {
    let mut doc = crate::parse_html("<div id=target></div>");
    doc.base_url = "file:///tmp/site/pages/index.html".to_string();
    let id = doc.get_element_by_id("target").unwrap();
    doc.set_style_property(
        id,
        "background-image",
        "image-set('../images/low.png' 1x, url('/tmp/high.png') 2x)",
    );
    assert_eq!(
        doc.computed_style_property(id, "background-image"),
        "image-set(url(\"file:///tmp/site/images/low.png\") 1dppx, url(\"file:///tmp/high.png\") 2dppx)"
    );
}

#[test]
fn external_image_set_string_urls_use_the_stylesheet_base() {
    let mut sheet = crate::css::Stylesheet::default();
    sheet.parse_and_add_with_base(r#"
      #target {background-image: image-set("../images/low.png" 1x, url(../images/high.png) 2x type("image/png"));
               mask-image: -webkit-image-set("../images/mask.svg" 1x);}
      #target::before { content: "image-set('not-a-resource.png')"; }
    "#, "https://cdn.example.test/css/main.css");
    let mut doc = crate::parse_html("<div id=target></div>");
    doc.base_url = "https://document.example.test/page/".into();
    doc.stylesheet.append_fragment(sheet);
    doc.style_dirty = true;
    let target = doc.get_element_by_id("target").unwrap();
    assert_eq!(
        doc.computed_style_property(target, "background-image"),
        "image-set(url(\"https://cdn.example.test/images/low.png\") 1dppx, url(\"https://cdn.example.test/images/high.png\") 2dppx type(\"image/png\"))"
    );
    assert_eq!(
        doc.computed_style_property(target, "mask-image"),
        "image-set(url(\"https://cdn.example.test/images/mask.svg\") 1dppx)"
    );
    assert_eq!(
        doc.get_node(target).unwrap().style.background.background_image_url,
        "https://cdn.example.test/images/low.png"
    );
    assert_eq!(
        doc.get_node(target).unwrap().style.before_content,
        "image-set('not-a-resource.png')"
    );
}

#[test]
fn gradient_function_extraction_uses_css_tokens() {
    use crate::types::GradientType;
    for (source, kind) in [
        (r"l\69 near-gradient(red, blue)", GradientType::Linear),
        (r"r\61 dial-gradient(red, blue)", GradientType::Radial),
        (
            r"repeating-l\69 near-gradient(to right, red 10px, blue 30px)",
            GradientType::RepeatingLinear,
        ),
        (
            "repeating-radial-gradient(circle 20px, red -10px, blue 10px)",
            GradientType::RepeatingRadial,
        ),
        (
            "linear-gradient(red calc(0% /* ) , */ + 0%), blue)",
            GradientType::Linear,
        ),
    ] {
        for property in ["background", "background-image"] {
            let mut style = crate::types::ComputedStyle::default();
            crate::css::apply_property(&mut style, property, source);
            assert_eq!(style.background.gradient_type, kind, "{property}: {source}");
            assert_eq!(style.rare().gradient_stops.len(), 2, "{source}");
        }
    }
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_gradient(&mut style, r#"url("linear-gradient(red, blue)")"#);
    assert_eq!(style.background.gradient_type, GradientType::None);
    crate::css::apply_gradient(&mut style, "/* linear-gradient(red,blue) */ none");
    assert_eq!(style.background.gradient_type, GradientType::None);
    crate::css::apply_gradient(&mut style, "linear-gradient(red, blue");
    assert_eq!(style.background.gradient_type, GradientType::None);
    crate::css::apply_gradient(
        &mut style,
        r#"url("linear-gradient(red, blue)"), radial-gradient(red, blue)"#,
    );
    assert_eq!(style.background.gradient_type, GradientType::Radial);
}

#[test]
fn comma_components_use_shared_opaque_tokens_and_all_block_kinds() {
    let split = crate::css::value_parse::split_top_level_commas;
    for (source, expected) in [
        ("red/* , ) */ , blue", vec!["red/* , ) */ ", " blue"]),
        (r"first\,family, serif", vec![r"first\,family", " serif"]),
        ("[a,b], {c,d}, e", vec!["[a,b]", " {c,d}", " e"]),
        ("url(x,y}) , rgb(1,2,3)", vec!["url(x,y}) ", " rgb(1,2,3)"]),
        (
            r#""a,b", url("c),d"), e"#,
            vec![r#""a,b""#, r#" url("c),d")"#, " e"],
        ),
        ("a,,", vec!["a", "", ""]),
    ] {
        assert_eq!(split(source), expected, "{source}");
    }
    let vars = crate::types::var_map::VarMap::from([("--color".to_string(), "green".to_string())]);
    assert_eq!(
        crate::css::resolve_var_references("var(--color/* , ) */ , red)", &vars),
        "green"
    );
    assert_eq!(
        crate::css::resolve_var_references("var(--missing, [a,b], {c,d})", &vars),
        "[a,b], {c,d}"
    );
}

#[test]
fn light_dark_color_grammar_uses_balanced_tokens_and_validates_both_branches() {
    for source in [
        "light-dark(rgb(1, 2, 3), black)",
        r"light-\64 ark(rgb(1, 2, 3), black)",
        "light-dark(light-dark(rgb(1, 2, 3), white), black)",
    ] {
        assert_eq!(parse_color(source), Some(Color::rgb(1, 2, 3)), "{source}");
    }
    for source in [
        "light-dark(red, nonsense)",
        "light-dark(red, blue, green)",
        "light-dark(red,)",
        "light-dark(red, blue) extra",
    ] {
        assert_eq!(parse_color(source), None, "{source}");
    }
}

#[test]
fn length_dimension_tokens_decode_units_without_merging_tokens() {
    for (source, expected) in [
        (r"10p\78", CssLength::Px(10.0)),
        (r"10\70 x", CssLength::Px(10.0)),
        ("10\\70\r\nx", CssLength::Px(10.0)),
        (r"2\65 m", CssLength::Em(2.0)),
        (r"1e2p\78", CssLength::Px(100.0)),
        (r".5\72 em", CssLength::Rem(0.5)),
        (r"3\56 W", CssLength::Vw(3.0)),
    ] {
        assert_eq!(parse_length(source), expected, "{source}");
        assert_eq!(parse_length(source), expected, "cached {source}");
    }
    for source in [
        r"10\25", "10/**/px", "10 px", "0.", "1.px", r"10p\", "1e+px",
    ] {
        assert_eq!(parse_length(source), CssLength::Auto, "{source}");
    }
}

#[test]
fn math_numeric_tokens_decode_units_and_keep_operator_whitespace() {
    for (source, expected) in [
        (r"calc(10\70 x + 2px)", 12.0),
        (r"calc(10p\78  + 2px)", 12.0),
        (r"calc(.5\72 em * 2)", 16.0),
        (r"min(1e1p\78, 20px)", 10.0),
        (r"calc(sin(90d\65 g) * 10px)", 10.0),
    ] {
        let value = parse_length(source);
        assert!(!matches!(value, CssLength::Auto), "{source}");
        assert!(
            (value.resolve_vp(16.0, 100.0, 16.0, 800.0, 600.0) - expected).abs() < 0.001,
            "{source}: {value:?}"
        );
    }
    assert_eq!(
        crate::css::calc::parse_math_time_ms(r"calc(2\6d s * 3)"),
        Some(6.0)
    );
    assert_eq!(
        crate::css::calc::parse_math_resolution_dppx(r"calc(192d\70 i / 2)"),
        Some(1.0)
    );
    for source in [
        r"calc(10p\78 + 2px)",
        r"calc(10\25)",
        "calc(1.px)",
        "calc(0.)",
        "calc(10px+ 2px)",
    ] {
        assert_eq!(parse_length(source), CssLength::Auto, "{source}");
    }
    assert!(
        crate::css::calc::parse_calc_number("calc(-INFINITY)")
            .unwrap()
            .is_infinite()
    );
}
use crate::types::{BorderStyle, Color, CssLength, Display, QueryContainerSizes};

#[test]
fn math_function_and_keyword_tokens_decode_css_escapes() {
    for (source, expected) in [
        (r"c\61 lc(10px + 2px)", 12.0),
        (r"C\41 LC(10P\58  + 2PX)", 12.0),
        (r"\63 alc(10px + 2px)", 12.0),
        (r"calc(m\69 n(10px, 20px) + 2px)", 12.0),
        (r"r\6f und(\75 p, 11px, 5px)", 15.0),
        (r"ROUND(U\50, 11PX, 5PX)", 15.0),
        (r"clamp(n\6f ne, 12px, n\6f ne)", 12.0),
        (r"calc(s\69 n(p\69 / 2) * 10px)", 10.0),
    ] {
        let value = parse_length(source);
        assert!(!matches!(value, CssLength::Auto), "{source}");
        assert!(
            (resolve(&value, 100.0, 800.0) - expected).abs() < 0.001,
            "{source}: {value:?}"
        );
    }
    assert!(
        crate::css::calc::parse_calc_number(r"calc(-\69 nfinity)")
            .unwrap()
            .is_infinite()
    );
    for source in [
        r"c\61 lc (10px)",
        r"calc(10px + p\69 x)",
        r"clamp(n\6f nex, 12px, none)",
    ] {
        assert_eq!(parse_length(source), CssLength::Auto, "{source}");
    }
}

#[test]
fn math_comments_preserve_tokens_and_operator_whitespace() {
    for (source, expected) in [
        ("calc(/*before*/10px/*left*/ * /*right*/2/*after*/)", 20.0),
        ("calc(10px/**//2)", 5.0),
        ("calc(10px/**/ + /**/2px)", 12.0),
        ("calc(10px /**/+/**/ 2px)", 12.0),
        ("min(10px/**/,/**/20px)", 10.0),
        ("calc(10px)/*tail*/", 10.0),
        ("round(up/**/,/**/11px, 5px)", 15.0),
    ] {
        let value = parse_length(source);
        assert!(!matches!(value, CssLength::Auto), "{source}");
        assert_eq!(
            parse_length(&crate::css::parser::strip_css_comments(source)),
            value,
            "normalized {source}"
        );
        assert!(
            (resolve(&value, 100.0, 800.0) - expected).abs() < 0.001,
            "{source}: {value:?}"
        );
    }
    for source in [
        "calc(10px/**/+/**/2px)",
        "calc(10px/* space */+/* space */2px)",
        "calc(10/**/px)",
        "calc(1/**/0px)",
        "calc(si/**/n(90deg) * 10px)",
        "calc(10px/*unterminated)",
    ] {
        assert_eq!(parse_length(source), CssLength::Auto, "{source}");
        assert_eq!(
            parse_length(&crate::css::parser::strip_css_comments(source)),
            CssLength::Auto,
            "normalized {source}"
        );
    }
}

#[test]
fn environment_functions_preserve_names_indices_and_complete_fallbacks() {
    for (source, expected) in [
        ("ENV(safe-area-inset-top, 12px)", 0.0),
        ("env(safe-area-inset-top, \"text)\")", 0.0),
        ("calc(env(safe-area-inset-top, \"text)\") + 2px)", 2.0),
        (r"e\6e v(safe-area-inset-top, 12px)", 0.0),
        (r"env(safe-area-inset-\74 op, 12px)", 0.0),
        ("env(SAFE-AREA-INSET-TOP, 12px)", 12.0),
        ("env(safe-area-inset-top 0, 12px)", 12.0),
        ("env(viewport-segment-width 0 1, 12px)", 12.0),
        ("env(/*before*/unknown/**/, min(12px, 20px))", 12.0),
        (r"calc(e\6e v(unknown, min(10px, 20px)) + 2px)", 12.0),
    ] {
        let value = parse_length(source);
        assert!(!matches!(value, CssLength::Auto), "{source}");
        assert!(
            (resolve(&value, 100.0, 800.0) - expected).abs() < 0.001,
            "{source}: {value:?}"
        );
    }
    for source in [
        "env(unknown, 10px, 20px)",
        "env(, 10px)",
        "env(1, 10px)",
        "env(unknown -1, 10px)",
        "env(unknown 1.0, 10px)",
        "env(unknown 1e0, 10px)",
        "env(unknown 1px, 10px)",
        "env(inherit, 10px)",
        "env(unknown, 10px)extra",
        "env(safe-area-inset-top, [mismatched})",
    ] {
        assert_eq!(parse_length(source), CssLength::Auto, "{source}");
    }
    assert_eq!(
        parse_color("ENV(SAFE-AREA-INSET-TOP, red)"),
        Some(Color::rgb(255, 0, 0))
    );
    assert_eq!(
        parse_color(r"e\6e v(unknown, rgb(255, 0, 0))"),
        Some(Color::rgb(255, 0, 0))
    );
    assert_eq!(parse_color("env(safe-area-inset-top, red)"), None);
    assert_eq!(parse_color("env(unknown, red, blue)"), None);
    assert_eq!(parse_color("env(, red)"), None);
}

fn resolve(val: &CssLength, containing: f32, vw: f32) -> f32 {
    val.resolve_vp(16.0, containing, 16.0, vw, 600.0)
}

// ── Basic parsing ──────────────────────────────────────────────────────────

#[test]
fn parse_px() {
    assert_eq!(parse_length("100px"), CssLength::Px(100.0));
}

#[test]
fn parse_percent() {
    assert_eq!(parse_length("50%"), CssLength::Percent(50.0));
}

#[test]
fn parse_em() {
    assert_eq!(parse_length("2em"), CssLength::Em(2.0));
}

#[test]
fn parse_rem() {
    assert_eq!(parse_length("1.5rem"), CssLength::Rem(1.5));
}

#[test]
fn parse_vw() {
    assert_eq!(parse_length("100vw"), CssLength::Vw(100.0));
}

#[test]
fn container_query_units_parse_to_axis_lengths() {
    assert_eq!(parse_length("5cqw"), CssLength::Cqw(5.0));
    assert_eq!(parse_length("5cqi"), CssLength::Cqi(5.0));
    assert_eq!(parse_length("5cqh"), CssLength::Cqh(5.0));
    assert_eq!(parse_length("5cqb"), CssLength::Cqb(5.0));
    assert_eq!(parse_length("5cqmin"), CssLength::Cqmin(5.0));
    assert_eq!(parse_length("5cqmax"), CssLength::Cqmax(5.0));
}

#[test]
fn container_units_use_viewport_without_an_eligible_container() {
    assert!((resolve(&parse_length("143cqi"), 325.0, 1366.0) - 1953.38).abs() < 0.01);
    assert!((resolve(&parse_length("10cqb"), 325.0, 1366.0) - 60.0).abs() < 0.01);
}

#[test]
fn container_units_resolve_their_distinct_axes() {
    // A horizontal element under a vertical size container: `cqi`/`cqb` follow
    // the element's axes (width/height), not the container's logical ones.
    let query = QueryContainerSizes {
        width: Some(400.0),
        height: Some(300.0),
        inline: Some(300.0),
        block: Some(400.0),
        fallback_vertical: false,
    };
    for (unit, expected) in [
        ("10cqw", 40.0),
        ("10cqh", 30.0),
        ("10cqi", 40.0),
        ("10cqb", 30.0),
        ("10cqmin", 30.0),
        ("10cqmax", 40.0),
        ("calc(5cqw + 5cqh)", 35.0),
    ] {
        let actual = parse_length(unit).resolve_query_vp(16.0, 0.0, 16.0, 800.0, 600.0, query);
        assert!(
            (actual - expected).abs() < 0.01,
            "{unit}: {actual} != {expected}"
        );
    }
}

#[test]
fn logical_container_units_fall_back_to_vertical_viewport_axes() {
    let query = QueryContainerSizes {
        fallback_vertical: true,
        ..Default::default()
    };
    let resolve =
        |value| parse_length(value).resolve_query_vp(16.0, 0.0, 16.0, 800.0, 600.0, query);
    assert_eq!(resolve("10cqi"), 60.0);
    assert_eq!(resolve("10cqb"), 80.0);
    assert_eq!(resolve("10cqw"), 80.0);
    assert_eq!(resolve("10cqh"), 60.0);
}

#[test]
fn parse_auto() {
    assert_eq!(parse_length("auto"), CssLength::Auto);
}

#[test]
fn env_length_uses_fallback_and_known_safe_area_zero() {
    assert_eq!(
        parse_length("env(safe-area-inset-bottom, 20px)"),
        CssLength::Zero
    );
    assert_eq!(
        parse_length("env(--unknown-inset, 20px)"),
        CssLength::Px(20.0)
    );
    assert_eq!(parse_length("env(--unknown-inset)"), CssLength::Auto);
}

#[test]
fn env_length_works_inside_calc_expressions() {
    assert_eq!(
        parse_length("calc(env(safe-area-inset-bottom, 20px) + 6px)")
            .resolve_vp(16.0, 100.0, 16.0, 800.0, 600.0),
        6.0
    );
    assert_eq!(
        parse_length("calc(env(--unknown-inset, 20px) + 6px)")
            .resolve_vp(16.0, 100.0, 16.0, 800.0, 600.0),
        26.0
    );
}

/// css-env-1 §2: `preferred-text-scale` is the number 1 without a user text
/// scale, `titlebar-area-*` are unknown without a Window Controls Overlay and
/// take the fallback (Chrome 155: `calc(env(preferred-text-scale, 3) * 10px)`
/// = 10px, `env(titlebar-area-width, 7px)` = 7px, opacity 1).
#[test]
fn env_preferred_text_scale_is_one_and_titlebar_area_takes_the_fallback() {
    let px = |value: &str| parse_length(value).resolve_vp(16.0, 100.0, 16.0, 800.0, 600.0);
    assert_eq!(px("calc(env(preferred-text-scale, 3) * 10px)"), 10.0);
    assert_eq!(px("calc(env(unknown-scale, 3) * 10px)"), 30.0);
    assert_eq!(px("env(titlebar-area-width, 7px)"), 7.0);
    assert_eq!(px("calc(env(titlebar-area-x, 7px) + 1px)"), 8.0);
    assert_eq!(px("env(keyboard-inset-height, 7px)"), 0.0);
    assert!(crate::css::supports_condition_matches("env(preferred-text-scale)"));
    assert!(!crate::css::supports_condition_matches("env(titlebar-area-x)"));
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<div id=a style='opacity:0.2;opacity:env(preferred-text-scale, 0.5)'></div>\
        <div id=b style='width:env(titlebar-area-width, 7px)'></div>", 400.0);
    let style = |id: &str| doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap().style.clone();
    assert_eq!(style("a").effects.opacity, 1.0);
    assert_eq!(doc.get_bounding_client_rect(doc.get_element_by_id("b").unwrap()).unwrap().w, 7.0);
}

#[test]
fn env_color_uses_fallback_for_unknown_variables() {
    assert_eq!(
        parse_color("env(--brand-color, rebeccapurple)"),
        Some(Color::rgb(102, 51, 153))
    );
    assert_eq!(
        parse_color("env(--brand-color, color-mix(in srgb, red 25%, blue))"),
        Some(Color::rgb(64, 0, 191))
    );
    assert_eq!(parse_color("env(--brand-color)"), None);
    assert_eq!(parse_color("env(safe-area-inset-top, red)"), None);
}

// ── min() ──────────────────────────────────────────────────────────────────

#[test]
fn parse_min_two_args() {
    let val = parse_length("min(300px, 50%)");
    match &val {
        CssLength::Min(args) => assert_eq!(args.len(), 2),
        other => panic!("expected Min, got {:?}", other),
    }
}

#[test]
fn min_resolves_to_smaller() {
    let val = parse_length("min(300px, 50%)");
    // 50% of 800px = 400px, min(300, 400) = 300
    assert_eq!(resolve(&val, 800.0, 1024.0), 300.0);
    // 50% of 400px = 200px, min(300, 200) = 200
    assert_eq!(resolve(&val, 400.0, 1024.0), 200.0);
}

#[test]
fn min_with_vw() {
    let val = parse_length("min(100vw, 1200px)");
    // viewport 800: min(800, 1200) = 800
    assert_eq!(resolve(&val, 0.0, 800.0), 800.0);
    // viewport 1400: min(1400, 1200) = 1200
    assert_eq!(resolve(&val, 0.0, 1400.0), 1200.0);
}

// ── max() ──────────────────────────────────────────────────────────────────

#[test]
fn parse_max_two_args() {
    let val = parse_length("max(200px, 30%)");
    match &val {
        CssLength::Max(args) => assert_eq!(args.len(), 2),
        other => panic!("expected Max, got {:?}", other),
    }
}

#[test]
fn max_resolves_to_larger() {
    let val = parse_length("max(200px, 30%)");
    // 30% of 800px = 240px, max(200, 240) = 240
    assert!((resolve(&val, 800.0, 1024.0) - 240.0).abs() < 0.01);
    // 30% of 500px = 150px, max(200, 150) = 200
    assert!((resolve(&val, 500.0, 1024.0) - 200.0).abs() < 0.01);
}

// ── clamp() ────────────────────────────────────────────────────────────────

#[test]
fn parse_clamp_three_args() {
    let val = parse_length("clamp(200px, 50%, 600px)");
    match &val {
        CssLength::Clamp(_) => {} // ok
        other => panic!("expected Clamp, got {:?}", other),
    }
}

#[test]
fn clamp_resolves_correctly() {
    let val = parse_length("clamp(200px, 50%, 600px)");
    // 50% of 300 = 150 → clamped to min 200
    assert_eq!(resolve(&val, 300.0, 1024.0), 200.0);
    // 50% of 800 = 400 → within range
    assert_eq!(resolve(&val, 800.0, 1024.0), 400.0);
    // 50% of 1400 = 700 → clamped to max 600
    assert_eq!(resolve(&val, 1400.0, 1024.0), 600.0);
}

#[test]
fn clamp_with_mixed_units() {
    // Common responsive pattern: clamp(1rem, 2.5vw, 2rem)
    let val = parse_length("clamp(1rem, 2.5vw, 2rem)");
    // 1rem=16px, 2rem=32px, 2.5vw at 800px = 20px → within range
    assert_eq!(resolve(&val, 0.0, 800.0), 20.0);
    // 2.5vw at 500px = 12.5px → clamped to 1rem = 16px
    assert_eq!(resolve(&val, 0.0, 500.0), 16.0);
    // 2.5vw at 1600px = 40px → clamped to 2rem = 32px
    assert_eq!(resolve(&val, 0.0, 1600.0), 32.0);
}

// ── Nested ─────────────────────────────────────────────────────────────────

#[test]
fn nested_min_in_max() {
    // max(300px, min(50%, 600px))
    let val = parse_length("max(300px, min(50%, 600px))");
    // 50% of 800 = 400, min(400,600) = 400, max(300,400) = 400
    assert_eq!(resolve(&val, 800.0, 1024.0), 400.0);
    // 50% of 400 = 200, min(200,600) = 200, max(300,200) = 300
    assert_eq!(resolve(&val, 400.0, 1024.0), 300.0);
}

#[test]
fn clamp_with_calc() {
    // clamp(200px, calc(100% - 40px), 800px)
    let val = parse_length("clamp(200px, calc(100% - 40px), 800px)");
    // 100% of 500 - 40 = 460 → within range
    let r = resolve(&val, 500.0, 1024.0);
    assert!((r - 460.0).abs() < 1.0, "expected ~460, got {}", r);
    // 100% of 100 - 40 = 60 → clamped to 200
    assert_eq!(resolve(&val, 100.0, 1024.0), 200.0);
}

// ── Layout integration ─────────────────────────────────────────────────────

#[test]
fn min_width_in_layout() {
    let mut frame = crate::frame::EngineFrame::new(
        crate::html::parse_html(r#"<div id="box" style="width: min(300px, 80%)">content</div>"#),
        800.0,
        600.0,
    );
    frame.update_frame();

    let id = frame.doc.get_element_by_id("box").unwrap();
    let w = frame.doc.offset_width(id);
    // 80% of ~800 = 640, min(300, 640) = 300
    assert!(
        (w - 300.0).abs() < 5.0,
        "min(300px, 80%) at 800px viewport should be ~300px, got {}",
        w
    );
}

#[test]
fn clamp_width_in_layout() {
    let mut frame = crate::frame::EngineFrame::new(
        crate::html::parse_html(
            r#"<div id="box" style="width: clamp(200px, 50%, 600px)">content</div>"#,
        ),
        800.0,
        600.0,
    );
    frame.update_frame();

    let id = frame.doc.get_element_by_id("box").unwrap();
    let w = frame.doc.offset_width(id);
    // 50% of containing block (~784px after body margins), clamp(200, ~392, 600) → ~392
    assert!(
        w > 200.0 && w < 600.0,
        "clamp(200,50%,600) should be between bounds, got {}",
        w
    );
}

// ── line-height is not a plain length ────────────────────────────────────────

/// **A unitless `line-height` is a MULTIPLE of the font size, not pixels**
/// (CSS 2.1 §10.8.1). The value pre-parser had `line-height` in its generic
/// length group, so `line-height: 1.375` pre-parsed to 1.375 **pixels** while
/// the string path read it as `1.375em`. The two cascade paths therefore
/// disagreed: fr.wikipedia rendered normally and then, on the first hover,
/// every heading lost its leading and `#firstHeading` collapsed to one pixel
/// tall — its text vanished.
#[test]
fn line_height_number_is_a_multiple_not_pixels() {
    for (input, expect) in [
        ("1.375", crate::types::CssLength::Em(1.375)),
        ("2", crate::types::CssLength::Em(2.0)),
        ("calc(1.6 * .65)", crate::types::CssLength::Em(1.04)),
        ("normal", crate::types::CssLength::Auto),
        ("n\\6f rmal", crate::types::CssLength::Auto),
    ] {
        // The string path.
        let mut s = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut s, "line-height", input);
        assert_eq!(s.font.line_height, expect, "string path for {input:?}");

        // The pre-parsed path, which is what the cascade normally takes.
        let id = crate::css::properties::PropertyId::LineHeight;
        let pre = crate::css::rule::pre_parse_value(id, input);
        let mut p = crate::types::ComputedStyle::default();
        crate::css::apply_css_value(&mut p, id, &pre);
        assert_eq!(
            p.font.line_height, expect,
            "pre-parsed path for {input:?} (pre-parsed as {pre:?})"
        );
    }
}

/// A `line-height` written with a unit keeps that unit.
#[test]
fn line_height_with_a_unit_stays_a_length() {
    for input in ["20px", "1.5em", "150%", "2rem"] {
        let mut s = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut s, "line-height", input);
        let id = crate::css::properties::PropertyId::LineHeight;
        let pre = crate::css::rule::pre_parse_value(id, input);
        let mut p = crate::types::ComputedStyle::default();
        crate::css::apply_css_value(&mut p, id, &pre);
        assert_eq!(
            s.font.line_height, p.font.line_height,
            "the two value paths disagree about {input:?}"
        );
    }
}

// ── background-image url() forms ─────────────────────────────────────────────

/// **A protocol-relative, unquoted `url()` is a URL.** fr.wikipedia's main
/// banner is `background-image:url(//upload.wikimedia.org/...svg)`; the rule
/// applies (its `display:flex` reaches the box) but the image never painted.
#[test]
fn background_image_url_forms_all_parse() {
    for input in [
        "url(//upload.wikimedia.org/wikipedia/commons/a/aa/Wikipedia-logo-v2-o50.svg)",
        "url('//upload.wikimedia.org/wikipedia/commons/a/aa/Wikipedia-logo-v2-o50.svg')",
        "url(\"//upload.wikimedia.org/wikipedia/commons/a/aa/Wikipedia-logo-v2-o50.svg\")",
    ] {
        let mut s = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut s, "background-image", input);
        assert_eq!(
            s.background.background_image_url,
            "//upload.wikimedia.org/wikipedia/commons/a/aa/Wikipedia-logo-v2-o50.svg",
            "background-image did not parse: {input}"
        );
    }
}

#[test]
fn background_image_data_url_keeps_semicolon_and_comma_payload() {
    for input in [
        "url(data:image/png;base64,iVBORw0KGgo=)",
        "url('data:image/svg+xml;utf8,<svg viewBox=\"0 0 1 1\"></svg>')",
        "url(\"data:image/svg+xml;base64,PHN2Zy8+\")",
    ] {
        let mut s = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut s, "background-image", input);
        assert!(
            s.background.background_image_url.starts_with("data:image/"),
            "background-image did not keep data URL: {input:?} -> {:?}",
            s.background.background_image_url
        );
        assert!(
            s.background.background_image_url.contains(';') && s.background.background_image_url.contains(','),
            "data URL metadata/payload separator was lost: {input:?} -> {:?}",
            s.background.background_image_url
        );
    }
}

#[test]
fn background_image_data_url_keeps_escaped_quotes_in_svg_payload() {
    let mut s = crate::types::ComputedStyle::default();
    crate::css::apply_property(
        &mut s,
        "background-image",
        r#"url("data:image/svg+xml;utf8,<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 20 20\"><path d=\"M1 1h18v18H1z\"/></svg>")"#,
    );
    assert!(
        s.background.background_image_url
            .starts_with("data:image/svg+xml;utf8,<svg")
    );
    assert!(
        s.background.background_image_url
            .contains(r#"xmlns="http://www.w3.org/2000/svg""#)
    );
    assert!(s.background.background_image_url.contains(r#"viewBox="0 0 20 20""#));
    assert!(s.background.background_image_url.ends_with("</svg>"));
}

#[test]
fn background_image_image_set_selects_supported_one_x_candidate() {
    for (input, expected) in [
        (
            "image-set(url(hero@2x.png) 2x, url(hero.png) 1x)",
            "hero.png",
        ),
        (
            "image-set(\"hero.avif\" type(\"image/avif\") 1x, url(hero.png) type(\"image/png\") 1x)",
            "hero.avif",
        ),
        (
            "image-set(\"hero.avif\" type(\"image/avif\") 1x, url(hero.webp) type(\"image/webp\") 1x)",
            "hero.avif",
        ),
        (
            "image-set(\"logo.avif\" type(\"image/avif\") 1x, url(logo.svg) type(\"image/svg+xml; charset=utf-8\") 1x)",
            "logo.avif",
        ),
        (
            "image-set(url(hero@2x.png) 192dpi, url(hero.png) 96dpi)",
            "hero.png",
        ),
        (
            "image-set(url(hero@2x.png) 75.590552dpcm, url(hero.png) 37.795276dpcm)",
            "hero.png",
        ),
        (
            "-webkit-image-set(url(hero@2x.png) 2x, url(hero.png) 1x)",
            "hero.png",
        ),
    ] {
        let mut s = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut s, "background-image", input);
        assert_eq!(
            s.background.background_image_url, expected,
            "background-image image-set chose the wrong candidate for {input}"
        );
    }
}

#[test]
fn background_image_url_containing_gradient_is_not_parsed_as_a_gradient() {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(
        &mut style,
        "background-image",
        "url('/assets/gradient-logo.png')",
    );
    assert_eq!(style.background.background_image_url, "/assets/gradient-logo.png");
    assert!(style.rare().background_image_set_source.is_none());

    crate::css::apply_property(
        &mut style,
        "background-image",
        "image-set(url('/assets/gradient-logo.png') 1x, url('/assets/gradient-logo@2x.png') 2x)",
    );
    assert_eq!(style.background.background_image_url, "/assets/gradient-logo.png");
    assert!(style.rare().background_image_set_source.is_some());

    crate::css::apply_property(
        &mut style,
        "background",
        "url('/assets/gradient(logo).png') no-repeat center",
    );
    assert_eq!(style.background.background_image_url, "/assets/gradient(logo).png");
    assert!(style.rare().background_image_set_source.is_none());

    crate::css::apply_property(
        &mut style,
        "background",
        "image-set(url('/assets/gradient(logo).png') 1x, url('/assets/gradient(logo)@2x.png') 2x) no-repeat center",
    );
    assert_eq!(style.background.background_image_url, "/assets/gradient(logo).png");
    assert!(style.rare().background_image_set_source.is_some());
}

#[test]
fn invalid_background_image_layer_preserves_the_previous_declaration() {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(
        &mut style,
        "background-image",
        "url(first.png), url(second.png)",
    );
    assert_eq!(style.background.background_image_url, "first.png");
    assert_eq!(
        style.rare().additional_background_layers[0].image_url,
        "second.png"
    );

    for invalid in [
        "url(replacement.png), bogus",
        "url(replacement.png),",
        "url(replacement.png) trailing",
        "linear-gradient(red, blue) trailing",
        "image-set(url(high.png) 2x, url(low.png) broken)",
    ] {
        crate::css::apply_property(&mut style, "background-image", invalid);
        assert_eq!(style.background.background_image_url, "first.png", "{invalid}");
        assert_eq!(
            style.rare().additional_background_layers[0].image_url,
            "second.png",
            "{invalid}"
        );
    }
}

#[test]
fn background_shorthand_keeps_parentheses_in_quoted_url() {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(
        &mut style,
        "background",
        "URL('/assets/gradient(foo)bar).png') no-repeat center",
    );
    assert_eq!(style.background.background_image_url, "/assets/gradient(foo)bar).png");
    assert_eq!(
        style.background.background_position_x,
        crate::types::CssLength::Percent(50.0)
    );
    assert_eq!(
        style.background.background_position_y,
        crate::types::CssLength::Percent(50.0)
    );
}

#[test]
fn non_streaming_image_scan_reselects_loaded_image_set_layers_and_mask() {
    use crate::types::{DecodedBackgroundImage, PendingImageTarget, WebCore};

    let mut node = WebCore::new("div");
    node.layout.content_rect.w = 40.0;
    node.layout.border_rect.w = 40.0;
    node.layout.border_rect.h = 40.0;
    node.bg_image_data = Some(std::sync::Arc::new(vec![0; 4]));
    std::sync::Arc::make_mut(node.mask_images.get_or_insert_with(Default::default)).set(
        0,
        crate::types::DecodedMaskImage {
            data: std::sync::Arc::new(vec![0; 4]),
            width: 1,
            height: 1,
            resolution: 1.0,
        },
    );
    node.additional_bg_images.push(Some(DecodedBackgroundImage {
        data: std::sync::Arc::new(vec![0; 4]),
        width: 1,
        height: 1,
        ratio_only: false,
        resolution: 1.0,
    }));
    let style = std::sync::Arc::make_mut(&mut node.style);
    crate::css::apply_property(
        style,
        "background-image",
        "image-set(url(file:///main-1.png) 1x, url(file:///main-2.png) 2x), image-set(url(file:///layer-1.png) 1x, url(file:///layer-2.png) 2x)",
    );
    crate::css::apply_property(
        style,
        "mask-image",
        "image-set(url(file:///mask-1.png) 1x, url(file:///mask-2.png) 2x)",
    );

    let mut pending = Vec::new();
    crate::collect_remote_images(
        &node,
        "file:///",
        320.0,
        240.0,
        2.0,
        &mut Vec::new(),
        &mut pending,
    );
    assert!(
        pending.iter().any(|(_, _, target, url)| {
            *target == PendingImageTarget::Background && url == "/main-2.png"
        }),
        "pending={pending:?}, selected={}",
        node.style.background_image_url_for_dpr(2.0)
    );
    assert!(pending.iter().any(|(_, _, target, url)| {
        *target == PendingImageTarget::BackgroundLayer(0) && url == "/layer-2.png"
    }));
    assert!(pending.iter().any(|(_, _, target, url)| {
        *target == PendingImageTarget::Mask && url == "/mask-2.png"
    }));
    assert!(node.bg_image_data.is_some());
    assert!(node.mask_images.as_ref().unwrap().first.is_some());
    assert!(node.additional_bg_images[0].is_some());
}

#[test]
fn non_streaming_cached_image_set_replaces_loaded_lower_density_background() {
    let mut doc = crate::Document::new();
    let mut node = crate::types::WebCore::new("div");
    node.layout.content_rect.w = 40.0;
    node.layout.border_rect.w = 40.0;
    node.layout.border_rect.h = 40.0;
    crate::css::apply_property(
        std::sync::Arc::make_mut(&mut node.style),
        "background-image",
        "image-set(url(file:///cached-low-density.png) 1x, url(file:///cached-high-density.png) 2x)",
    );
    node.bg_image_data = Some(std::sync::Arc::new(vec![10, 0, 0, 255]));
    node.bg_image_width = 1;
    node.bg_image_height = 1;
    doc.root.children.push(node);
    doc.base_url = "file:///".to_string();
    doc.device_pixel_ratio = 2.0;

    let loader = |_: &str| {
        Some(crate::html::DecodedImage::Raster(
            std::sync::Arc::new(vec![20, 0, 0, 255]),
            1,
            1,
        ))
    };
    crate::cached_decoded_image("/cached-high-density.png", Some(&loader)).unwrap();
    crate::apply_ready_cached_images(&mut doc);

    assert_eq!(doc.root.children[0].bg_image_data.as_ref().unwrap()[0], 20);
    assert_eq!(doc.root.children[0].bg_image_resolution, 2.0);
}

#[test]
fn image_set_density_units_and_equal_density_order() {
    use crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio as select;
    for (source, ratio, expected) in [
        (
            "image-set('two.png' 2dppx, 'one.png' 1dppx)",
            1.0,
            "one.png",
        ),
        (
            "image-set('one.png' 1DPPX, 'two.png' 2DPPX)",
            2.0,
            "two.png",
        ),
        (
            "image-set('first.png' 2x, 'second.png' 192dpi)",
            3.0,
            "first.png",
        ),
        (
            "image-set('unsupported.bin' 2x type('image/unsupported'), 'first.png' 2x, 'second.png' 2x)",
            3.0,
            "first.png",
        ),
        (
            r#"image-set("quo\"te.png" 1x, "other.png" 2x)"#,
            1.0,
            "quo\"te.png",
        ),
        (
            r#"image-set("picture 3x type(unsupported).png" 1x, "other.png" 2x)"#,
            1.0,
            "picture 3x type(unsupported).png",
        ),
        (
            r#"image-set(url("picture 3x type(unsupported).png") 1x, "other.png" 2x)"#,
            1.0,
            "picture 3x type(unsupported).png",
        ),
    ] {
        assert_eq!(select(source, ratio).as_deref(), Some(expected), "{source}");
    }
}

#[test]
fn image_set_calculated_resolution_selects_by_device_density() {
    use crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio as select;
    let source = "image-set(url(low.png) calc(96dpi), url(mid.png) min(3dppx, 192dpi), url(high.png) calc(1dppx + 2dppx))";
    assert_eq!(select(source, 1.0).as_deref(), Some("low.png"));
    assert_eq!(select(source, 1.5).as_deref(), Some("mid.png"));
    assert_eq!(select(source, 2.5).as_deref(), Some("high.png"));

    let invalid = "image-set(url(length.png) calc(2px), url(zero.png) calc(2dppx - 2dppx), url(valid.png) 2x)";
    assert_eq!(select(invalid, 1.0), None);
}

#[test]
fn image_set_zero_resolution_is_valid_but_never_schedules_a_resource() {
    use crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio as select;
    for descriptor in [
        "0x",
        "0dppx",
        "0dpi",
        "0dpcm",
        "calc(-1dppx)",
        "calc(1x - 1x)",
    ] {
        let source = format!("image-set(url(zero.png) {descriptor})");
        assert_eq!(select(&source, 1.0).as_deref(), Some(""), "{source}");
        for property in ["background-image", "background", "mask-image", "mask"] {
            assert!(
                crate::css::supports_condition_matches(&format!("({property}:{source})")),
                "{property}: {source}"
            );
            let mut style = crate::types::ComputedStyle::default();
            crate::css::apply_property(&mut style, property, "url(previous.png)");
            crate::css::apply_property(&mut style, property, &source);
            let url = if property.starts_with("mask") {
                style.mask_image_url_for_dpr(2.0)
            } else {
                style.background_image_url_for_dpr(2.0)
            };
            assert_eq!(
                url, "",
                "zero-density declaration must replace the previous image"
            );
        }
        let mixed = format!("image-set(url(zero.png) {descriptor}, url(usable.png) 2x)");
        assert_eq!(select(&mixed, 1.0).as_deref(), Some("usable.png"));
        assert_eq!(select(&mixed, 3.0).as_deref(), Some("usable.png"));
        let mut doc = crate::parse_html("<div id=target></div>");
        doc.base_url = "https://example.test/".into();
        let id = doc.get_element_by_id("target").unwrap();
        doc.set_style_property(id, "background-image", &source);
        assert_eq!(
            doc.computed_style_property(id, "background-image"),
            "image-set(url(\"https://example.test/zero.png\") 0dppx)"
        );
    }
}

#[test]
fn image_set_rejects_malformed_descriptors_instead_of_using_one_x() {
    use crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio as select;
    for candidate in [
        "url(bad.png) nonsense",
        "url(bad.png) -1x",
        "url(bad.png) -1x",
        "url(bad.png) 1x 2x",
        "url(bad.png) 1e999x",
        "url(bad.png) type(image/png)",
        "url(bad.png) type('image/png') type('image/png')",
        "url(bad.png) type('image/png') extra",
    ] {
        let source = format!("image-set({candidate}, url(good.png) 2x)");
        assert_eq!(select(&source, 1.0), None, "{source}");
    }
    assert_eq!(
        select(
            "image-set(url(unsupported.bin) 2x type('image/unsupported'), url(good.png) 1x)",
            2.0
        )
        .as_deref(),
        Some("good.png"),
    );
    assert_eq!(
        select("image-set(url(unsupported.bin) type('image/unsupported'))", 1.0).as_deref(),
        Some(""),
    );
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "background-image", "url(original.png)");
    crate::css::apply_property(
        &mut style,
        "background-image",
        "image-set(url(unsupported.bin) type('image/unsupported'))",
    );
    assert_eq!(style.background.background_image_url, "");
    crate::css::apply_property(&mut style, "background-image", "url(original.png)");
    crate::css::apply_property(
        &mut style,
        "background-image",
        "image-set(url(bad.png) -1x, url(good.png) 2x)",
    );
    assert_eq!(style.background.background_image_url, "original.png");
    crate::css::apply_property(
        &mut style,
        "background",
        "red image-set(url(bad.png) -1x, url(good.png) 2x)",
    );
    assert_eq!(style.background.background_image_url, "original.png");

    crate::css::apply_property(&mut style, "mask-image", "url(original-mask.png)");
    crate::css::apply_property(
        &mut style,
        "mask-image",
        "image-set(url(bad.png) nonsense, url(good.png) 2x)",
    );
    assert_eq!(style.rare().mask_image_url, "original-mask.png");
    crate::css::apply_property(
        &mut style,
        "mask",
        "image-set(url(bad.png) -1x, url(good.png) 2x) no-repeat",
    );
    assert_eq!(style.rare().mask_image_url, "original-mask.png");
    assert_eq!(
        select(
            "image-set(url(good.png) type('image/png; charset=utf-8') 2x)",
            2.0
        )
        .as_deref(),
        Some("good.png"),
    );
}

#[test]
fn background_image_image_set_selector_honors_device_pixel_ratio() {
    assert_eq!(
        crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio(
            "image-set(url(hero@3x.png) 3x, url(hero@2x.png) 2x, url(hero.png) 1x)",
            2.0,
        )
        .as_deref(),
        Some("hero@2x.png")
    );
    assert_eq!(
        crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio(
            "image-set(url(hero@2x.png) 192dpi, url(hero.png) 96dpi)",
            1.5,
        )
        .as_deref(),
        Some("hero@2x.png")
    );
    assert_eq!(
        crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio(
            "image-set(url(hero@2x.png) 2x, url(hero.png) 1x)",
            3.0,
        )
        .as_deref(),
        Some("hero@2x.png")
    );
}

#[test]
fn background_image_image_set_keeps_quoted_data_url_candidate_together() {
    let mut s = crate::types::ComputedStyle::default();
    crate::css::apply_property(
        &mut s,
        "background-image",
        r#"image-set("data:image/png;base64,AAAA" 1x, url(hero@2x.png) 2x)"#,
    );
    assert_eq!(s.background.background_image_url, "data:image/png;base64,AAAA");
}

#[test]
fn background_image_image_set_works_in_multiple_layers() {
    let mut s = crate::types::ComputedStyle::default();
    crate::css::apply_property(
        &mut s,
        "background-image",
        "image-set(url(top@2x.png) 2x, url(top.png) 1x), image-set(url(bottom@2x.webp) 2x, url(bottom.webp) 1x)",
    );

    assert_eq!(s.background.background_image_url, "top.png");
    assert_eq!(s.rare().additional_background_layers.len(), 1);
    assert_eq!(
        s.rare().additional_background_layers[0].image_url,
        "bottom.webp"
    );
    assert_eq!(s.background_image_url_for_dpr(2.0), "top@2x.png");
    assert_eq!(
        s.rare().additional_background_layers[0].image_url_for_dpr(2.0),
        "bottom@2x.webp"
    );
}

#[test]
fn image_set_source_survives_background_shorthand_and_cssom() {
    let mut style = crate::types::ComputedStyle::default();
    let source = "image-set(url(hero.png) 1x, url(hero@2x.png) 2x)";
    crate::css::apply_property(
        &mut style,
        "background",
        &format!("{source} center / cover"),
    );
    assert_eq!(style.background_image_url_for_dpr(1.0), "hero.png");
    assert_eq!(style.background_image_url_for_dpr(2.0), "hero@2x.png");
    assert_eq!(
        style.rare().background_image_set_source.as_deref(),
        Some(source)
    );
    crate::css::apply_property(&mut style, "background-image", "url(plain.png)");
    assert!(style.rare().background_image_set_source.is_none());
    assert_eq!(style.background_image_url_for_dpr(2.0), "plain.png");

    let mut frame = crate::EngineFrame::new(
        crate::parse_html(
            "<div id=hero style='background-image:image-set(url(one.png) 1x, url(two.png) 2x)'></div>",
        ),
        200.0,
        100.0,
    );
    frame.update_frame();
    let id = frame.doc.get_element_by_id("hero").unwrap();
    assert_eq!(
        frame.doc.computed_style_property(id, "background-image"),
        "image-set(url(\"one.png\") 1dppx, url(\"two.png\") 2dppx)",
    );
}

#[test]
fn background_shorthand_image_set_keeps_image_and_box_tokens() {
    let mut s = crate::types::ComputedStyle::default();
    crate::css::apply_property(
        &mut s,
        "background",
        "image-set(url(hero@2x.png) 2x, url(hero.png) 1x) center / cover no-repeat",
    );

    assert_eq!(s.background.background_image_url, "hero.png");
    assert_eq!(s.background.background_size, crate::types::BackgroundSize::Cover);
    assert_eq!(
        s.background.background_repeat,
        crate::types::BackgroundRepeat::NoRepeat
    );
    assert_eq!(
        s.background.background_position_x,
        crate::types::CssLength::Percent(50.0)
    );
    assert_eq!(
        s.background.background_position_y,
        crate::types::CssLength::Percent(50.0)
    );
}

#[test]
fn background_shorthand_image_set_works_in_multiple_layers() {
    let mut s = crate::types::ComputedStyle::default();
    crate::css::apply_property(
        &mut s,
        "background",
        "image-set(url(top@2x.png) 2x, url(top.png) 1x) top left / 20px 10px no-repeat, image-set(url(bottom@2x.webp) 2x, url(bottom.webp) 1x) center / cover",
    );

    assert_eq!(s.background.background_image_url, "top.png");
    assert_eq!(s.background.background_size, crate::types::BackgroundSize::Explicit);
    assert_eq!(s.background.background_size_w, crate::types::CssLength::Px(20.0));
    assert_eq!(s.background.background_size_h, crate::types::CssLength::Px(10.0));
    assert_eq!(s.rare().additional_background_layers.len(), 1);
    assert_eq!(
        s.rare().additional_background_layers[0].image_url,
        "bottom.webp"
    );
    assert_eq!(
        s.rare().additional_background_layers[0].size,
        crate::types::BackgroundSize::Cover
    );
}

#[test]
fn mask_image_image_set_selects_supported_candidate() {
    let mut s = crate::types::ComputedStyle::default();
    crate::css::apply_property(
        &mut s,
        "mask-image",
        "image-set(url(mask@2x.png) 2x, url(mask.png) 1x)",
    );

    assert_eq!(s.rare().mask_image_url, "mask.png");
    assert_eq!(s.mask_image_url_for_dpr(2.0), "mask@2x.png");
}

#[test]
fn mask_image_image_set_source_survives_computed_style_readback() {
    let mut frame = crate::frame::EngineFrame::new(
        crate::html::parse_html(
            "<div id=icon style='mask-image:image-set(url(mask.png) 1x, url(mask@2x.png) 2x)'></div>",
        ),
        320.0,
        240.0,
    );
    frame.update_frame();
    let id = frame.doc.query_selector("#icon").unwrap();
    assert_eq!(
        frame.doc.computed_style_property(id, "mask-image"),
        "image-set(url(\"mask.png\") 1dppx, url(\"mask@2x.png\") 2dppx)",
    );
}

#[test]
fn mask_shorthand_image_set_keeps_image_and_mask_tokens() {
    let mut s = crate::types::ComputedStyle::default();
    crate::css::apply_property(
        &mut s,
        "mask",
        "image-set(url(mask@2x.png) 2x, url(mask.png) 1x) center / contain no-repeat alpha content-box border-box exclude",
    );

    assert_eq!(s.rare().mask_image_url, "mask.png");
    assert_eq!(s.rare().mask_position, "center");
    assert_eq!(s.rare().mask_size, "contain");
    assert_eq!(s.rare().mask_repeat, "no-repeat");
    assert_eq!(s.rare().mask_mode, "alpha");
    assert_eq!(s.rare().mask_origin, "content-box");
    assert_eq!(s.rare().mask_clip, "border-box");
    assert_eq!(s.rare().mask_composite, "exclude");
}

#[test]
fn mask_shorthand_does_not_split_slashes_inside_image_urls() {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(
        &mut style,
        "mask",
        "url('https://example.test/assets/mask.svg') center / contain no-repeat",
    );
    assert_eq!(
        style.rare().mask_image_url,
        "https://example.test/assets/mask.svg"
    );
    assert_eq!(style.rare().mask_position, "center");
    assert_eq!(style.rare().mask_size, "contain");
    assert_eq!(style.rare().mask_repeat, "no-repeat");
}

#[test]
fn border_image_shorthand_does_not_split_slashes_inside_image_urls() {
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(
        &mut style,
        "border-image",
        "url('https://example.test/assets/border.svg') 20 / 4 / 2 round",
    );
    assert_eq!(
        style.border.border_image_source,
        "url('https://example.test/assets/border.svg')"
    );
    assert_eq!(style.border.border_image_slice, "20");
    assert_eq!(style.border.border_image_width, "4");
    assert_eq!(style.border.border_image_outset, "2");
    assert_eq!(style.border.border_image_repeat, "round");
}

/// And it must resolve against the document origin, keeping the scheme.
#[test]
fn protocol_relative_url_takes_the_base_scheme() {
    let got = crate::html::images::resolve_url(
        "//upload.wikimedia.org/a.svg",
        "https://fr.wikipedia.org/wiki/Foo",
    );
    assert_eq!(got, "https://upload.wikimedia.org/a.svg");
}

#[test]
fn relative_url_ignores_query_when_resolving_directory() {
    let got = crate::html::images::resolve_url(
        "res/vendor/bootstrap/css/bootstrap.min.css",
        "http://localhost/genie/index.php?page=trees/list",
    );
    assert_eq!(
        got,
        "http://localhost/genie/res/vendor/bootstrap/css/bootstrap.min.css"
    );
}

#[test]
fn file_url_base_directory_resolves_relative_stylesheets() {
    let got = crate::html::images::resolve_url(
        "support/flexbox.css",
        "file:///tmp/webcore/wpt/css-flexbox",
    );
    assert_eq!(got, "/tmp/webcore/wpt/css-flexbox/support/flexbox.css");
}

#[test]
fn explicit_file_url_resolves_to_local_path() {
    let got = crate::html::images::resolve_url(
        "file:///tmp/webcore/wpt/fonts/ahem.css",
        "file:///tmp/webcore/wpt/css-flexbox",
    );
    assert_eq!(got, "/tmp/webcore/wpt/fonts/ahem.css");
}

// ── Colour keywords and accent-color ────────────────────────────────────────

/// **Colour keywords are ASCII case-insensitive.** Legacy presentational HTML
/// still ships `bgcolor="White"` and `color="Red"`; matching the keyword table
/// byte-exactly dropped the declaration and left the element at its default.
#[test]
fn colour_keywords_are_case_insensitive() {
    for (input, expect) in [
        ("White", (255u8, 255u8, 255u8)),
        ("RED", (255, 0, 0)),
        ("Blue", (0, 0, 255)),
        ("white", (255, 255, 255)),
    ] {
        let mut s = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut s, "background-color", input);
        let c = s.background.background_color;
        assert_eq!((c.r, c.g, c.b), expect, "background-color: {input}");
    }
}

#[test]
fn system_color_keywords_parse_case_insensitively() {
    let mut s = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut s, "background-color", "Canvas");
    crate::css::apply_property(&mut s, "color", "CanvasText");

    assert_eq!(s.background.background_color, crate::types::Color::WHITE);
    assert_eq!(s.text.color, crate::types::Color::BLACK);
}

#[test]
fn scrollbar_color_parses_pairs_and_auto_reset() {
    let mut s = crate::types::ComputedStyle::default();

    crate::css::apply_property(&mut s, "scrollbar-color", "red blue");
    assert_eq!(
        s.scrollbar_thumb_color,
        Some(crate::types::Color::rgb(255, 0, 0))
    );
    assert_eq!(
        s.scrollbar_track_color,
        Some(crate::types::Color::rgb(0, 0, 255))
    );

    crate::css::apply_property(&mut s, "scrollbar-color", "red banana");
    assert_eq!(
        s.scrollbar_thumb_color,
        Some(crate::types::Color::rgb(255, 0, 0))
    );
    assert_eq!(
        s.scrollbar_track_color,
        Some(crate::types::Color::rgb(0, 0, 255))
    );

    crate::css::apply_property(&mut s, "scrollbar-color", "auto");
    assert_eq!(s.scrollbar_thumb_color, None);
    assert_eq!(s.scrollbar_track_color, None);
}

/// A control accent must remain independent of the ordinary CSS background.
#[test]
fn accent_color_does_not_overwrite_the_background() {
    let mut s = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut s, "background-color", "white");
    crate::css::apply_property(&mut s, "accent-color", "red");
    let c = s.background.background_color;
    assert_eq!(
        (c.r, c.g, c.b),
        (255, 255, 255),
        "accent-color clobbered background-color: got {},{},{}",
        c.r,
        c.g,
        c.b
    );
}

/// `font-size: xxx-large` is a real absolute-size keyword; falling through to
/// the length parser made it `auto`, which resolves to **0** and the text
/// disappears.
#[test]
fn font_size_xxx_large_is_not_zero() {
    let mut s = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut s, "font-size", "xxx-large");
    let px = s.font.font_size.resolve(16.0, 0.0, 16.0);
    assert!(
        px > 30.0,
        "xxx-large should be larger than xx-large, got {px}"
    );
}

/// **`overflow: clip` clips.** An unrecognised value fell through to
/// `Overflow::Visible`, which does not merely ignore the declaration — it
/// actively disables the clipping the page asked for. Pages increasingly prefer
/// `clip` over `hidden` precisely because it does not create a scroll container.
#[test]
fn overflow_clip_is_not_visible() {
    let mut s = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut s, "overflow", "clip");
    assert_eq!(
        s.box_.overflow_x,
        crate::types::Overflow::Clip,
        "overflow: clip must clip"
    );
    assert_eq!(
        s.box_.overflow_y,
        crate::types::Overflow::Clip,
        "overflow: clip must clip"
    );
}

// ── currentColor (css-color-4 §6.2) ────────────────────────────────────────

/// `currentColor` computes to the value of the element's own `color`, whatever
/// order the declarations appear in. Resolving it as the declaration is applied
/// reads a `color` the cascade has not finished writing, so the second block
/// below is the one that discriminates: `border` is declared BEFORE `color`.
#[test]
fn current_color_resolves_to_the_elements_own_color() {
    fn border_top(html: &str) -> crate::types::Color {
        let doc = crate::tests::harness::parse_and_layout(html, 800.0);
        let b =
            crate::tests::harness::find_box(&doc.root, &|b: &crate::types::WebCore| b.tag == "div")
                .expect("div box");
        b.style.border.border_top_color
    }

    let c = border_top("<div style='color: white; border: 1px solid currentColor'>x</div>");
    assert_eq!(
        (c.r, c.g, c.b),
        (255, 255, 255),
        "color first: currentColor should be white, got {},{},{}",
        c.r,
        c.g,
        c.b
    );

    let c = border_top("<div style='border: 1px solid currentColor; color: white'>x</div>");
    assert_eq!(
        (c.r, c.g, c.b),
        (255, 255, 255),
        "border first: currentColor should still be white, got {},{},{}",
        c.r,
        c.g,
        c.b
    );

    // And a real colour declared after `currentColor` wins — the deferred
    // resolution must not overwrite the cascade's actual winner.
    let c = border_top(
        "<div style='color: white; border-color: currentColor; border-color: rgb(1,2,3)'>x</div>",
    );
    assert_eq!(
        (c.r, c.g, c.b),
        (1, 2, 3),
        "a later real colour must win over an earlier currentColor, got {},{},{}",
        c.r,
        c.g,
        c.b
    );
}

// ── Modern colour syntax (cssgaps.md row 2) ──────────────────────────────────

/// css-color-4 §7–§10 and css-color-5 §3: `oklch()`, `oklab()`, `lab()`,
/// `lch()`, `hwb()`, `color()` and `color-mix()` are all valid `<color>`
/// productions with a defined mapping into the sRGB gamut. `parse_color`
/// (`value_parse.rs:282`-`513`) has no branch for any of them — the function
/// ends after the `hsl(...)` arm — so each returns `None`, the declaration is
/// dropped, and the element keeps whatever colour it already had.
/// **Tailwind v4 emits `oklch()` for its entire default palette**, so every
/// one of those utility classes is currently a silent no-op.
///
/// Expected sRGB bytes are ground truth read from real Chrome
/// (152.0.7977.82, headless: `--remote-debugging-port=9241
/// --disable-gpu --user-data-dir=/tmp/kchrome-gap2`), not computed by hand —
/// css-color-4's oklab/oklch/lab/lch matrices are easy to get subtly wrong.
/// Method: a 1×1 `<canvas>`, `ctx.fillStyle = <value>` then
/// `ctx.fillRect(0,0,1,1)`, then `ctx.getImageData(0,0,1,1).data` — this
/// forces the browser's real colour-space conversion into concrete sRGB
/// bytes, unlike `getComputedStyle().color`, which serializes oklch/oklab/
/// lab/lch/color() back into their own notation and only converts hwb() to
/// rgb(). Allow ±2 per channel for rounding.
#[test]
fn modern_colour_syntax_parses() {
    for (input, expect) in [
        ("oklch(0.7 0.15 30)", (237u8, 118u8, 101u8)),
        ("oklch(62.8% 0.25768 29.23)", (255, 0, 0)), // canonical oklch red
        ("oklab(0.7 0.1 0.1)", (229, 127, 78)),
        ("lab(50% 40 59.5)", (191, 87, 0)),
        ("lch(52.2% 72.2 50)", (205, 86, 26)),
        ("hwb(120 20% 30%)", (51, 179, 51)),
        ("color(srgb 1 0 0)", (255, 0, 0)),
        ("color-mix(in srgb, red 50%, blue 50%)", (128, 0, 128)),
    ] {
        let mut s = crate::types::ComputedStyle::default();
        // Sentinel: default `color` is black, and none of the expected
        // values are black, so a dropped declaration is unambiguous.
        crate::css::apply_property(&mut s, "color", input);
        let c = s.text.color;
        let close = |a: u8, b: u8| (a as i32 - b as i32).abs() <= 2;
        assert!(
            close(c.r, expect.0) && close(c.g, expect.1) && close(c.b, expect.2),
            "color: {input} should resolve to rgb{:?} (+/-2), got rgb({},{},{})",
            expect,
            c.r,
            c.g,
            c.b
        );
    }
}

// ── opacity (cssgaps.md row "opacity rejects 50%/calc()") ───────────────────

/// css-color-4 §14: `<alpha-value>` is a `<number>` **or** a `<percentage>`
/// (the two are declared equivalent, `50%` == `0.5`), and `calc()` of either
/// is a normal value. `apply_opacity` (`property_defs.rs:496`) does
/// `v.parse::<f32>()` on the raw string, which fails on anything containing
/// `%` or `calc(`, and silently falls back to fully opaque (1.0) via
/// `unwrap_or(1.0)`.
#[test]
fn opacity_accepts_percentage_and_calc() {
    for (input, expect) in [
        ("50%", 0.5f32),
        ("calc(0.5)", 0.5f32),
        ("calc(50%)", 0.5f32),
    ] {
        let mut s = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut s, "opacity", input);
        assert!(
            (s.effects.opacity - expect).abs() < 0.01,
            "opacity: {input} should resolve to {expect}, got {}",
            s.effects.opacity
        );
    }
}

// ── calc() gaps (cssgaps.md rows under "Values, colour, fonts") ─────────────

/// css-values-4 §10.6: `Product` is `<calc-value> [ '*' <calc-value> ]*` —
/// multiplication commutes, so a leading scalar must work exactly like a
/// trailing one. `parse_calc_tree_multiplicative` (`calc.rs:69`-`100`) finds
/// the `*` and only accepts a bare scalar on the RIGHT
/// (`rhs_str.parse::<f32>()`); with the scalar on the left, that parse fails
/// and the code falls through to `parse_calc_tree_atom` on the WHOLE
/// expression `"2 * min(50%, 300px)"`, which `parse_length` cannot parse and
/// answers `CssLength::Auto` — silently 0 (`CssLength::Auto => 0.0`,
/// `length.rs:129`).
#[test]
fn calc_multiplication_by_a_leading_scalar_is_not_zero() {
    let containing = 800.0;
    let vw = 1024.0;
    let left = resolve(&parse_length("calc(2 * min(50%, 300px))"), containing, vw);
    let right = resolve(&parse_length("calc(min(50%, 300px) * 2)"), containing, vw);
    // min(50%, 300px) of an 800px containing block is min(400,300) = 300px; * 2 = 600px.
    assert_eq!(
        right, 600.0,
        "sanity: the scalar-on-the-right form must still work"
    );
    assert_eq!(
        left, right,
        "calc(2 * min(...)) should equal calc(min(...) * 2) — multiplication commutes; got {left} vs {right}"
    );
}

/// css-values-4 §6.1.2: `vmin` is "the smaller of vw and vh", the SAME
/// definition whether or not it appears inside `calc()`. The coefficient-
/// based calc parser has no vmin/vmax coefficient slot and reuses the `vw`
/// slot for `CssLength::Vmin`/`Vmax` (`calc.rs:294`-`309`, the `Vmin(v) |
/// Vmax(v) => c[4] = v` arm — the comment there already admits it is the
/// wrong axis). With only that one coefficient non-zero, `parse_calc`
/// (`calc.rs:36`-`43`) collapses the whole `calc(50vmin)` to plain
/// `CssLength::Vw(50.0)`, which then resolves against `vw` alone instead of
/// `min(vw, vh)` — the SAME textual length gives two different answers
/// depending only on whether it's spelled inside `calc()`.
#[test]
fn calc_vmin_resolves_against_the_smaller_axis_like_bare_vmin() {
    let viewport_w = 1024.0;
    let viewport_h = 600.0; // the smaller axis
    let bare_px = parse_length("50vmin").resolve_vp(16.0, 0.0, 16.0, viewport_w, viewport_h);
    let calc_px = parse_length("calc(50vmin)").resolve_vp(16.0, 0.0, 16.0, viewport_w, viewport_h);
    assert_eq!(
        bare_px, 300.0,
        "sanity: 50vmin of a 1024x600 viewport is min(1024,600)*0.5 = 300px"
    );
    assert_eq!(
        calc_px, bare_px,
        "calc(50vmin) disagreed with bare 50vmin: {calc_px}px vs {bare_px}px"
    );
}

/// css-values-4 §5.1 / css-syntax-3: a `calc()` component in a unit the
/// engine does not understand does not parse as a length at all — folding it
/// in as if it were pixels is not a conforming fallback. The coefficient-
/// based calc term parser's catch-all (`calc.rs:308`, `_ => c[1] = num`)
/// reads the numeric part of `"1lh"` as `"1"` and adds it to the px
/// coefficient as though the unit were absent — so `calc(1lh + 2px)`
/// silently becomes 3px instead of leaving the declaration invalid.
///
/// Two cases, because `lh`'s own fix is ambiguous: `parse_length` may grow a
/// real `lh`/`rlh` arm (they're legitimate CSS Values 4 units — cssgaps.md
/// lists them only as the example that currently triggers the bug), in which
/// case `calc(1lh + 2px)` should correctly resolve against the line box
/// rather than stay invalid, and the first case below would need reworking.
/// `zz` is not a CSS unit under any fix and pins the general rule
/// unambiguously: a calc() with a component in a unit `parse_length` cannot
/// ever recognise must not silently overwrite a value that DID parse.
#[test]
fn calc_does_not_silently_treat_an_unknown_unit_as_pixels() {
    for bad in ["calc(1qq + 2px)", "calc(1zz + 2px)"] {
        let mut s = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut s, "width", "50px");
        crate::css::apply_property(&mut s, "width", bad);
        let px = s.box_.width.resolve(16.0, 0.0, 16.0);
        assert_eq!(
            px, 50.0,
            "a calc() containing an unsupported unit must not silently overwrite a valid `width: 50px` (from {bad:?}); got {px}px"
        );
    }
}

// ── Flow-relative (logical) box properties ─────────────────────────────────
//
// These run through the real cascade, not `apply_property` alone: the mapping
// onto physical sides is deliberately DEFERRED to the end of the cascade (it
// depends on the element's final `direction`/`writing-mode`), so a test that
// applied declarations to a bare `ComputedStyle` would be asserting against a
// half-finished style.

fn cascaded(html: &str) -> std::sync::Arc<crate::types::ComputedStyle> {
    let doc = crate::tests::harness::parse_and_layout(html, 800.0);
    let b = crate::tests::harness::find_box(&doc.root, &|b: &crate::types::WebCore| {
        b.attributes.get("id").map(|s| s.as_str()) == Some("t")
    })
    .expect("the #t box");
    b.style.clone()
}

/// css-logical-1 §4.2/§4.4 and css-writing-modes-4 §6.4: which physical side
/// `inline-start` names comes from the element's computed `direction`. Tailwind
/// emits `margin-inline-start`/`padding-inline-end` for its `ms-*`/`pe-*`
/// utilities, so an RTL page had its whole gutter system mirrored.
#[test]
fn logical_inline_margins_and_padding_follow_direction() {
    let ltr = cascaded(
        "<div id='t' style='direction:ltr; margin-inline-start:12px; padding-inline-end:7px'>x</div>",
    );
    assert_eq!(
        ltr.spacing.margin_left,
        CssLength::Px(12.0),
        "ltr: inline-start is the left margin"
    );
    assert_ne!(
        ltr.spacing.margin_right,
        CssLength::Px(12.0),
        "and not also the right"
    );
    assert_eq!(
        ltr.spacing.padding_right,
        CssLength::Px(7.0),
        "ltr: inline-end is the right padding"
    );

    let rtl = cascaded(
        "<div id='t' style='direction:rtl; margin-inline-start:12px; padding-inline-end:7px'>x</div>",
    );
    assert_eq!(
        rtl.spacing.margin_right,
        CssLength::Px(12.0),
        "rtl: inline-start is the RIGHT margin"
    );
    assert_ne!(rtl.spacing.margin_left, CssLength::Px(12.0), "and not the left");
    assert_eq!(
        rtl.spacing.padding_left,
        CssLength::Px(7.0),
        "rtl: inline-end is the LEFT padding"
    );
}

#[test]
fn two_value_logical_shorthands_resolve_in_flow_order() {
    let ltr = cascaded(
        "<div id='t' style='position:relative; padding-inline:24px 12px; \
         padding-block:40px 32px; margin-inline:3px 7px; margin-block:2px 5px; \
         inset-inline:10px 20px; inset-block:4px 6px'>x</div>",
    );
    assert_eq!(ltr.spacing.padding_left, CssLength::Px(24.0));
    assert_eq!(ltr.spacing.padding_right, CssLength::Px(12.0));
    assert_eq!(ltr.spacing.padding_top, CssLength::Px(40.0));
    assert_eq!(ltr.spacing.padding_bottom, CssLength::Px(32.0));
    assert_eq!(ltr.spacing.margin_left, CssLength::Px(3.0));
    assert_eq!(ltr.spacing.margin_right, CssLength::Px(7.0));
    assert_eq!(ltr.spacing.margin_top, CssLength::Px(2.0));
    assert_eq!(ltr.spacing.margin_bottom, CssLength::Px(5.0));
    assert_eq!(ltr.box_.left, CssLength::Px(10.0));
    assert_eq!(ltr.box_.right, CssLength::Px(20.0));
    assert_eq!(ltr.box_.top, CssLength::Px(4.0));
    assert_eq!(ltr.box_.bottom, CssLength::Px(6.0));

    let rtl = cascaded(
        "<div id='t' style='direction:rtl; padding-inline:24px 12px; \
         margin-inline:3px 7px; inset-inline:10px 20px'>x</div>",
    );
    assert_eq!(rtl.spacing.padding_right, CssLength::Px(24.0));
    assert_eq!(rtl.spacing.padding_left, CssLength::Px(12.0));
    assert_eq!(rtl.spacing.margin_right, CssLength::Px(3.0));
    assert_eq!(rtl.spacing.margin_left, CssLength::Px(7.0));
    assert_eq!(rtl.box_.right, CssLength::Px(10.0));
    assert_eq!(rtl.box_.left, CssLength::Px(20.0));
}

#[test]
fn general_sibling_attribute_selector_matches_preceding_hidden_element() {
    let matched = cascaded(
        "<style>span[data-checked=''] ~ button .label { display:none }</style>\
         <div><span data-checked='' style='display:none'></span>\
         <button><span id='t' class='label'>Less</span></button></div>",
    );
    assert_eq!(matched.box_.display, Display::None);

    let unmatched = cascaded(
        "<style>span[data-checked=''] ~ button .label { display:none }</style>\
         <div><span data-checked='checked' style='display:none'></span>\
         <button><span id='t' class='label'>Less</span></button></div>",
    );
    assert_ne!(unmatched.box_.display, Display::None);
}

/// css-logical-1 §4.1 defines `min-`/`max-inline-size` and `-block-size`
/// alongside `inline-size`. They were not in the property table at all, so
/// `max-inline-size: 65ch` — the standard measure cap in a modern typographic
/// reset — was dropped and body text ran the full viewport width.
#[test]
fn logical_min_and_max_sizes_map_to_physical_min_and_max() {
    let s = cascaded(
        "<div id='t' style='max-inline-size:300px; min-inline-size:100px; \
                       max-block-size:400px; min-block-size:50px'>x</div>",
    );
    assert_eq!(
        s.box_.max_width,
        CssLength::Px(300.0),
        "max-inline-size is max-width in horizontal-tb"
    );
    assert_eq!(
        s.box_.min_width,
        CssLength::Px(100.0),
        "min-inline-size is min-width"
    );
    assert_eq!(
        s.box_.max_height,
        CssLength::Px(400.0),
        "max-block-size is max-height"
    );
    assert_eq!(
        s.box_.min_height,
        CssLength::Px(50.0),
        "min-block-size is min-height"
    );
}

#[test]
fn logical_borders_follow_direction_after_cascade() {
    let ltr = cascaded(
        "<div id='t' style='direction:ltr; border-inline-start:4px solid red; border-block-end-width:7px'>x</div>",
    );
    assert_eq!(ltr.border.border_left_width, CssLength::Px(4.0));
    assert_eq!(ltr.border.border_left_style, BorderStyle::Solid);
    assert_eq!(ltr.border.border_left_color, Color::rgb(255, 0, 0));
    assert_eq!(ltr.border.border_bottom_width, CssLength::Px(7.0));

    let rtl = cascaded(
        "<div id='t' style='border-inline-start-width:5px; border-inline-start-style:dashed; border-inline-start-color:blue; direction:rtl'>x</div>",
    );
    assert_eq!(
        rtl.border.border_right_width,
        CssLength::Px(5.0),
        "rtl inline-start maps to right even when direction is declared later"
    );
    assert_eq!(rtl.border.border_right_style, BorderStyle::Dashed);
    assert_eq!(rtl.border.border_right_color, Color::rgb(0, 0, 255));
}

/// css-writing-modes-4 §6.4: `inline-size` is `width` only while the inline
/// axis is horizontal. In `vertical-rl` it is the HEIGHT, and `block-size` is
/// the width — both were hard-aliased to `apply_width`/`apply_height`.
#[test]
fn inline_size_follows_the_writing_mode() {
    let s = cascaded(
        "<div id='t' style='writing-mode:vertical-rl; inline-size:120px; block-size:60px'>x</div>",
    );
    assert_eq!(
        s.box_.height,
        CssLength::Px(120.0),
        "vertical-rl: inline-size is the height"
    );
    assert_eq!(
        s.box_.width,
        CssLength::Px(60.0),
        "vertical-rl: block-size is the width"
    );
}

/// The mapping uses the element's COMPUTED `direction`, so it cannot depend on
/// where in the block `direction` was declared — css-logical-1 §4. Mapping as
/// each declaration was applied made these two orders disagree.
#[test]
fn logical_mapping_does_not_depend_on_declaration_order() {
    let before = cascaded(
        "<div id='t' style='direction:rtl; inset-inline-start:10px; position:relative'>x</div>",
    );
    let after = cascaded(
        "<div id='t' style='inset-inline-start:10px; direction:rtl; position:relative'>x</div>",
    );
    assert_eq!(
        before.box_.right,
        CssLength::Px(10.0),
        "rtl: inline-start is the right inset"
    );
    assert_eq!(
        after.box_.right, before.box_.right,
        "declaring `direction` after `inset-inline-start` must give the same answer, got {:?} vs {:?}",
        after.box_.right, before.box_.right
    );
    assert_eq!(after.box_.left, before.box_.left, "and the same left inset");
}
#[test]
fn conic_gradients_normalize_angular_stops_and_preserve_centers() {
    use crate::types::{ComputedStyle, CssLength, GradientType};
    let mut style = ComputedStyle::default();
    crate::css::apply_property(&mut style, "background-image",
        "conic-gradient(from .25turn at 25% 30%, red 0deg 90deg, 180deg, blue 1turn)");
    assert_eq!(style.background.gradient_type, GradientType::Conic);
    assert_eq!(style.background.gradient_angle, 90.0);
    assert_eq!(style.background.gradient_radial_position_x, CssLength::Percent(25.0));
    assert_eq!(style.background.gradient_radial_position_y, CssLength::Percent(30.0));
    let stops = &style.rare().gradient_stops;
    assert_eq!(stops.len(), 4);
    assert_eq!(stops[1].position, 0.25);
    assert!(stops[2].interpolation_hint);
    assert_eq!(stops[2].position, 0.5);
    assert_eq!(stops[3].position, 1.0);
    crate::css::apply_property(&mut style, "background-image", "repeating-conic-gradient(red 0%, blue 25%)");
    assert_eq!(style.background.gradient_type, GradientType::RepeatingConic);
    let mut invalid = ComputedStyle::default();
    crate::css::apply_property(&mut invalid, "background-image", "conic-gradient(red 10px, blue)");
    assert_eq!(invalid.background.gradient_type, GradientType::None);
}


/// css-color-5 §4 relative colors resolve to the absolute color Chrome 154
/// computes (`getComputedStyle().color`, `$S/rc/a.html`), compared through the
/// same absolute parser so both sides share gamut handling.
#[test]
fn relative_colors_bind_channel_keywords_in_every_color_function() {
    let close = |a: crate::types::Color, b: crate::types::Color| {
        [(a.r, b.r), (a.g, b.g), (a.b, b.b), (a.a, b.a)].iter().all(|&(x, y)| x.abs_diff(y) <= 1)
    };
    for (relative, chrome) in [
        ("rgb(from red g r b)", "color(srgb 0 1 0)"),
        ("rgb(from rgb(10 20 30) calc(r * 2) g b / 50%)", "color(srgb 0.0784314 0.0784314 0.117647 / 0.5)"),
        ("rgb(from rgb(0 0 255 / 0.5) r g b / calc(alpha / 2))", "color(srgb 0 0 1 / 0.25)"),
        ("rgb(from red 50% g b)", "color(srgb 0.5 0 0)"),
        ("rgb(from red r none b)", "color(srgb 1 none 0)"),
        ("rgb(from hsl(120 100% 50%) r g b)", "color(srgb 0 1 0)"),
        ("hsl(from red calc(h + 120) s l)", "color(srgb 0 1 0)"),
        ("hsl(from rgb(64 191 64) h s calc(l - 20))", "color(srgb 0.150588 0.449412 0.150588)"),
        ("hsl(from red 90deg s l)", "color(srgb 0.5 1 0)"),
        ("hsl(from white h s l)", "color(srgb 1 1 1)"),
        ("hwb(from red h w calc(b + 50))", "color(srgb 0.5 0 0)"),
        ("lab(from red l a b)", "lab(54.29 80.8198 69.8997)"),
        ("lab(from red l 0 0)", "lab(54.29 0 0)"),
        ("lch(from red l c calc(h + 180))", "lch(54.29 106.854 220.856)"),
        ("lch(from red l c 0.25turn)", "lch(54.29 106.854 90)"),
        ("lch(from rgb(255 0 0 / none) l c h / alpha)", "lch(54.29 106.854 40.856 / 0)"),
        ("oklch(from red calc(l / 2) c h)", "oklch(0.313983 0.257704 29.2346)"),
        ("oklch(from oklch(0.6 0.2 30) l 0 h)", "oklch(0.6 0 30)"),
        ("oklch(from #123456 l c h / 0.5)", "oklch(0.319161 0.0724438 251.176 / 0.5)"),
        ("oklab(from blue l b a)", "oklab(0.451981 -0.311523 -0.0324624)"),
        ("color(from red display-p3 r g b)", "color(display-p3 0.91753 0.200241 0.138502)"),
        ("color(from red xyz x y z)", "color(xyz-d65 0.412426 0.212648 0.0193173)"),
        ("color(from red srgb b g r / 0.25)", "color(srgb 0 0 1 / 0.25)"),
    ] {
        let (got, want) = (parse_color(relative), parse_color(chrome));
        assert!(want.is_some(), "{chrome} must parse");
        assert!(got.zip(want).is_some_and(|(got, want)| close(got, want)), "{relative}: {got:?} vs Chrome {want:?}");
    }
    for invalid in ["rgb(from red r g)", "rgb(from red r g b q)", "rgb(from red, r, g, b)",
        "lab(from red l c h)", "color(from red nowhere r g b)", "rgb(from nocolor r g b)"] {
        assert_eq!(parse_color(invalid), None, "{invalid}");
    }
}

/// css-fonts-4 §2.4: `font-style: oblique <angle>` keeps its angle through
/// the cascade, inheritance and the `font` shorthand. Expected values are
/// Chrome 154 `getComputedStyle().fontStyle` (`$S/ob/a.html`).
#[test]
fn oblique_font_style_keeps_its_angle_in_computed_values() {
    let mut html = String::from("<div id=p style='font-style:oblique 25deg'><span id=child>c</span></div>");
    let cases = [
        ("oblique", "oblique"), ("oblique 14deg", "oblique 14deg"), ("oblique 40deg", "oblique 40deg"),
        ("oblique -20deg", "oblique -20deg"), ("oblique 0deg", "normal"),
        ("oblique calc(10deg + 5deg)", "oblique 15deg"), ("oblique 0.1turn", "oblique 36deg"),
        ("italic", "italic"), ("oblique 91deg", "normal"), ("oblique 14deg 20deg", "normal"),
        // WPT css-fonts/parsing/font-style-computed.html.
        ("oblique calc(10deg - 10deg)", "normal"), ("oblique 90deg", "oblique 90deg"),
        ("oblique calc(100deg)", "oblique 90deg"), ("oblique calc(-100deg)", "oblique -90deg"),
        ("oblique calc(30deg * 2)", "oblique 60deg"),
    ];
    for (index, (value, _)) in cases.iter().enumerate() {
        html.push_str(&format!("<div id=c{index} style='font-style:{value}'>x</div>"));
    }
    html.push_str("<div id=short style='font:oblique 30deg bold 12px serif'>s</div>");
    let mut doc = crate::tests::harness::parse_and_layout(&html, 800.0);
    let mut computed = |id: &str| {
        let id = doc.get_element_by_id(id).unwrap();
        doc.computed_style_property(id, "font-style")
    };
    for (index, (value, want)) in cases.iter().enumerate() {
        assert_eq!(computed(&format!("c{index}")), *want, "font-style: {value}");
    }
    assert_eq!(computed("child"), "oblique 25deg", "inherited");
    assert_eq!(computed("short"), "oblique 30deg", "font shorthand");
}
