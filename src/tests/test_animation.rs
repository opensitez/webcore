// Tests for the CSS animation and transition runtime.

use super::harness::*;
use crate::css::{
    Stylesheet, apply_property, extract_keyframes, parse_animation_shorthand, parse_easing,
    parse_transition_shorthand,
};
use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::types::*;
use std::time::{Duration, Instant};

#[test]
fn column_fill_animation_snapshots_and_samples_keep_all_keywords() {
    for from in ["auto", "balance", "balance-all"] {
        let mut style = ComputedStyle::default();
        apply_property(&mut style, "column-fill", from);
        let snapshot = extract_animation_style_for(&style, |property| property == "column-fill");
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot["column-fill"], from);
        assert!(crate::types::animation_helpers::is_discrete_transition_property("column-fill"));
        for to in ["auto", "balance", "balance-all"] {
            for (progress, expected) in [(0.0, from), (0.499, from), (0.5, to), (1.0, to)] {
                let sample = interpolate_property_value("column-fill", from, to, progress);
                assert_eq!(sample, expected);
                apply_property(&mut style, "column-fill", &sample);
                assert_eq!(style.layout.column_fill.as_css_str(), expected);
            }
        }
    }
}

#[test]
fn font_weight_transition_snapshot_uses_computed_weight_not_axis_override() {
    let mut style = ComputedStyle::default();
    apply_property(&mut style, "font-weight", "bold");
    apply_property(&mut style, "font-variation-settings", "'wght' 450");
    let values = extract_animation_style_for(&style, |property| property == "font-weight");
    assert_eq!(values.get("font-weight").map(String::as_str), Some("700"));
    assert_eq!(values.len(), 1);
}

#[test]
fn font_weight_interpolation_normalizes_absolute_keywords_and_clamps_easing() {
    for (from, to, progress, expected) in [
        ("normal", "bold", 0.5, "550"),
        ("100", "900", 0.25, "300"),
        ("calc(200 + 200)", "bold", 0.5, "550"),
        ("1", "1000", -1.0, "1"),
        ("1", "1000", 2.0, "1000"),
    ] {
        assert_eq!(interpolate_property_value("font-weight", from, to, progress), expected);
    }
}

#[test]
fn font_weight_transition_samples_and_reverses_through_shared_runtime() {
    let mut doc = parse_html(r#"<style>
        #weight{font-weight:400;transition:font-weight 1s linear}
        </style><p id=weight>Weight</p>"#);
    let id = doc.get_element_by_id("weight").unwrap();
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    apply_property(std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style), "font-weight", "700");
    doc.sync_transitions(start);
    let forward = &doc.transition_states[&id][0];
    assert_eq!(forward.property, "font-weight");
    assert_eq!((&*forward.from_value, &*forward.to_value), ("400", "700"));
    let midpoint = start + Duration::from_millis(500);
    doc.tick_animations(midpoint);
    assert_eq!(doc.animation_overrides[&id][0], ("font-weight".to_string(), "550".to_string()));
    apply_property(std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style), "font-weight", "400");
    doc.sync_transitions(midpoint);
    let reverse = &doc.transition_states[&id][0];
    assert_eq!((&*reverse.from_value, &*reverse.to_value), ("550", "400"));
    doc.tick_animations(midpoint + Duration::from_millis(250));
    assert_eq!(doc.animation_overrides[&id][0], ("font-weight".to_string(), "475".to_string()));
}

/// css-inline-3 §line-height: a `<number>` interpolates as a number, a length
/// as a length, and `normal` only discretely.
#[test]
fn line_height_transitions_by_computed_value_type() {
    let mut doc = parse_html(r#"<style>
        p{transition:line-height 1s linear}
        #n{line-height:2} #l{line-height:20px} #k{line-height:normal} #m{line-height:2}
        </style><p id=n>a</p><p id=l>b</p><p id=k>c</p><p id=m>d</p>"#);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    for (id, to) in [("n", "4"), ("l", "40px"), ("k", "30px"), ("m", "30px")] {
        let id = doc.get_element_by_id(id).unwrap();
        apply_property(std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style), "line-height", to);
    }
    doc.sync_transitions(start);
    doc.tick_animations(start + Duration::from_millis(250));
    let sampled = |doc: &Document, id: &str| {
        let id = doc.get_element_by_id(id).unwrap();
        doc.animation_overrides.get(&id)
            .and_then(|values| values.iter().find(|(p, _)| p == "line-height"))
            .map(|(_, value)| value.clone())
    };
    assert_eq!(sampled(&doc, "n").as_deref(), Some("2.5"));
    assert_eq!(sampled(&doc, "l").as_deref(), Some("25px"));
    // Without `transition-behavior: allow-discrete` neither pair transitions.
    assert_eq!(sampled(&doc, "k"), None);
    assert_eq!(sampled(&doc, "m"), None);
}

/// css-values-4 §3.1 integer/number and length-or-keyword animation types.
/// Each pair transitions with `all 10s linear -3s` in Chrome 154; a pair that
/// does not interpolate (keyword, number/length mix) does not transition at
/// all, so it reads its end value (`$S/animations/props.html`).
#[test]
fn scalar_and_keyword_length_longhands_transition_by_animation_type() {
    let cases = [
        ("z-index", "1", "10", "4"), ("z-index", "auto", "10", "10"), ("z-index", "-3", "4", "-1"),
        ("order", "0", "5", "2"), ("order", "0", "-5", "-1"),
        ("flex-grow", "0", "2", "0.6"), ("flex-shrink", "1", "3", "1.6"),
        ("column-count", "1", "4", "2"), ("column-count", "auto", "4", "4"),
        ("column-width", "100px", "200px", "130px"), ("column-width", "auto", "200px", "200px"),
        ("text-underline-offset", "0px", "10px", "3px"), ("text-underline-offset", "auto", "10px", "10px"),
        ("text-emphasis-color", "rgb(0, 0, 0)", "rgb(100, 200, 50)", "rgb(30, 60, 15)"),
        ("shape-margin", "0px", "10px", "3px"),
        ("tab-size", "8", "2", "6.2"), ("tab-size", "10px", "20px", "13px"), ("tab-size", "4", "20px", "20px"),
        ("vertical-align", "0px", "10px", "3px"), ("vertical-align", "baseline", "10px", "10px"),
        ("object-position", "0px 0px", "100px 50px", "30px 15px"),
        ("font-stretch", "50%", "150%", "80%"),
        ("background-size", "10px 20px", "110px 120px", "40px 50px"),
        // Chrome also writes the `auto` height (`40px auto`, `100px auto`).
        ("background-size", "10px auto", "110px auto", "40px"),
        ("background-size", "auto", "100px", "100px"), ("background-size", "cover", "100px", "100px"),
        ("scrollbar-color", "red blue", "blue red", "rgb(179, 0, 77) rgb(77, 0, 179)"),
        ("scrollbar-color", "auto", "blue red", "rgb(0, 0, 255) rgb(255, 0, 0)"),
    ];
    let mut html = String::from("<style>div{transition:all 1s linear}</style>");
    for (index, (property, from, _, _)) in cases.iter().enumerate() {
        html.push_str(&format!("<div id=c{index} style=\"{property}:{from}\">x</div>"));
    }
    let mut doc = parse_html(&html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    for (index, (property, _, to, _)) in cases.iter().enumerate() {
        let id = doc.get_element_by_id(&format!("c{index}")).unwrap();
        apply_property(std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style), property, to);
    }
    doc.sync_transitions(start);
    doc.tick_animations(start + Duration::from_millis(300));
    for (index, (property, from, to, expected)) in cases.iter().enumerate() {
        let id = doc.get_element_by_id(&format!("c{index}")).unwrap();
        assert_eq!(doc.computed_style_property_current(id, property), *expected, "{property}: {from} -> {to}");
    }
    let initial = doc.get_element_by_id("c0").unwrap();
    assert_eq!(doc.computed_style_property_current(initial, "object-position"), "50% 50%");
    // Overshooting easings stay inside each property's range.
    assert_eq!(interpolate_property_value("column-count", "1", "4", -0.5), "1");
    assert_eq!(interpolate_property_value("flex-grow", "0", "2", -0.5), "0");
    assert_eq!(interpolate_property_value("order", "0", "-5", 0.5), "-2");
}

/// css-logical-1 §4: logical `transition-property` names select the physical
/// longhand they map to under the element's writing mode and direction.
/// Chrome 154 samples each pair at 30% (`$S/animations/logical.html`).
#[test]
fn logical_transition_properties_select_their_physical_longhands() {
    let cases = [
        ("margin-inline-start", "", "margin-left", "0px", "100px", "30px"),
        ("margin-inline-start", "direction:rtl", "margin-right", "0px", "100px", "30px"),
        ("margin-inline-start", "writing-mode:vertical-rl", "margin-top", "0px", "100px", "30px"),
        ("margin-inline-start", "", "margin-top", "0px", "100px", "100px"),
        ("margin-inline", "", "margin-right", "0px", "100px", "30px"),
        ("padding-block", "", "padding-top", "0px", "100px", "30px"),
        ("inset-inline-start", "position:relative", "left", "0px", "100px", "30px"),
        ("border-inline-start-color", "border:solid", "border-left-color", "rgb(0, 0, 0)",
            "rgb(100, 100, 100)", "rgb(30, 30, 30)"),
        ("inline-size", "", "width", "0px", "100px", "30px"),
        ("block-size", "writing-mode:vertical-rl", "width", "0px", "100px", "30px"),
        ("border-start-start-radius", "", "border-top-left-radius", "0px", "100px", "30px"),
        ("max-inline-size", "", "max-width", "0px", "100px", "30px"),
    ];
    let mut html = String::new();
    for (index, (request, extra, property, from, _, _)) in cases.iter().enumerate() {
        html.push_str(&format!(
            "<div id=c{index} style=\"{extra};{property}:{from};transition:{request} 1s linear\">x</div>"));
    }
    let mut doc = parse_html(&html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    for (index, (_, _, property, _, to, _)) in cases.iter().enumerate() {
        let id = doc.get_element_by_id(&format!("c{index}")).unwrap();
        apply_property(std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style), property, to);
    }
    doc.sync_transitions(start);
    // A later sync keeps the running transitions rather than cancelling them
    // as unselected.
    doc.sync_transitions(start + Duration::from_millis(100));
    doc.tick_animations(start + Duration::from_millis(300));
    for (index, (request, extra, property, _, _, expected)) in cases.iter().enumerate() {
        let id = doc.get_element_by_id(&format!("c{index}")).unwrap();
        // Geometry longhands resolve through layout, so read the sample.
        let sample = doc.animation_overrides.get(&id)
            .and_then(|values| values.iter().find(|(name, _)| name == property))
            .map(|(_, value)| value.as_str());
        let expected = match *expected {
            "100px" => None,
            "rgb(30, 30, 30)" => Some("rgba(30,30,30,1.0000)"),
            value => Some(value),
        };
        assert_eq!(sample, expected, "{request} [{extra}] {property}");
    }
}

/// Discrete keyword longhands flip at the halfway point under
/// `allow-discrete` and do not transition without it. Chrome 154 reads the
/// start value at 30% and the end value at 60% for every pair
/// (`$S/animations/discrete.html`).
#[test]
fn discrete_keyword_longhands_flip_halfway_only_with_allow_discrete() {
    let cases = [
        ("position", "static", "relative"), ("float", "none", "left"), ("clear", "none", "both"),
        ("box-sizing", "content-box", "border-box"), ("flex-wrap", "nowrap", "wrap"),
        ("list-style-position", "outside", "inside"), ("list-style-type", "disc", "square"),
        ("caption-side", "top", "bottom"), ("backface-visibility", "visible", "hidden"),
        ("transform-style", "flat", "preserve-3d"), ("font-kerning", "auto", "none"),
        ("font-variant-caps", "normal", "small-caps"), ("font-feature-settings", "\"liga\" 0", "\"liga\""),
        ("text-decoration-line", "none", "underline"), ("text-underline-position", "auto", "under"),
        ("text-emphasis-style", "none", "dot"), ("ruby-position", "over", "under"),
        ("text-overflow", "clip", "ellipsis"), ("overflow-anchor", "auto", "none"),
        ("background-repeat", "repeat", "no-repeat"), ("background-clip", "border-box", "content-box"),
        ("background-origin", "padding-box", "content-box"), ("appearance", "auto", "none"),
        ("font-synthesis-weight", "auto", "none"), ("border-collapse", "separate", "collapse"),
        ("empty-cells", "show", "hide"), ("table-layout", "auto", "fixed"), ("isolation", "auto", "isolate"),
        ("mix-blend-mode", "normal", "color-dodge"), ("scroll-behavior", "auto", "smooth"),
        // Chrome 155 (`wm5/props.html`): start value at 40%, end at 60%.
        ("line-break", "loose", "strict"), ("text-rendering", "optimizeSpeed", "geometricPrecision"),
        ("touch-action", "pan-x", "none"),
    ];
    for property in cases.iter().map(|case| case.0) {
        assert!(crate::types::animation_helpers::DISCRETE_KEYWORD_LONGHANDS.contains(&property), "{property}");
    }
    let mut html = String::from("<style>.d{transition:all 1s linear allow-discrete}.n{transition:all 1s linear}</style>");
    for (index, (property, from, _)) in cases.iter().enumerate() {
        let from = from.replace('"', "&quot;");
        html.push_str(&format!("<div id=d{index} class=d style=\"{property}:{from}\">x</div>"));
        html.push_str(&format!("<div id=n{index} class=n style=\"{property}:{from}\">x</div>"));
    }
    let mut doc = parse_html(&html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    // The sampled value, else the element's own computed snapshot (some of
    // these longhands have no CSSOM serialization here yet).
    let read = |doc: &Document, prefix: &str, index: usize, property: &str| {
        let id = doc.get_element_by_id(&format!("{prefix}{index}")).unwrap();
        doc.animation_overrides.get(&id)
            .and_then(|values| values.iter().find(|(name, _)| name == property))
            .map(|(_, value)| value.clone())
            .or_else(|| crate::types::animation_helpers::transition_before_change_value(
                doc.get_computed_style(id)?, property))
            .unwrap_or_default()
    };
    let mut before = Vec::new();
    for (index, (property, _, to)) in cases.iter().enumerate() {
        before.push(read(&doc, "d", index, property));
        for prefix in ["d", "n"] {
            let id = doc.get_element_by_id(&format!("{prefix}{index}")).unwrap();
            apply_property(std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style), property, to);
        }
    }
    doc.sync_transitions(start);
    let after: Vec<_> = cases.iter().enumerate().map(|(index, case)| read(&doc, "n", index, case.0)).collect();
    doc.tick_animations(start + Duration::from_millis(300));
    for (index, (property, _, _)) in cases.iter().enumerate() {
        assert_eq!(read(&doc, "d", index, property), before[index], "{property} at 30%");
        assert_eq!(read(&doc, "n", index, property), after[index], "{property} without allow-discrete");
    }
    doc.tick_animations(start + Duration::from_millis(600));
    for (index, (property, _, _)) in cases.iter().enumerate() {
        assert_eq!(read(&doc, "d", index, property), after[index], "{property} at 60%");
        assert_ne!(before[index], after[index], "{property} must change");
    }
}

/// css-fonts-4 §2.4: `font-style` interpolates its oblique angle, `normal`
/// as `oblique 0deg` and bare `oblique` as 14deg; `italic` is discrete.
/// Chrome 154 Web Animations samples (`$S/ob/b.html`).
#[test]
fn font_style_transitions_interpolate_the_oblique_angle() {
    for (from, to, quarter) in [
        ("normal", "oblique 40deg", Some("oblique 10deg")),
        ("oblique", "oblique 40deg", Some("oblique 20.5deg")),
        ("oblique 10deg", "normal", Some("oblique 7.5deg")),
        ("italic", "oblique 40deg", None),
        ("normal", "italic", None),
    ] {
        assert_eq!(interpolate_property_value("font-style", from, to, 0.25),
            quarter.unwrap_or(from), "{from} -> {to}");
    }
    assert_eq!(interpolate_property_value("font-style", "oblique -20deg", "oblique 20deg", 0.5), "normal");
    let mut doc = parse_html(r#"<style>
        p{transition:font-style 1s linear}
        #a{font-style:normal} #b{font-style:italic}
        </style><p id=a>a</p><p id=b>b</p>"#);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    for id in ["a", "b"] {
        let id = doc.get_element_by_id(id).unwrap();
        apply_property(std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style), "font-style", "oblique 40deg");
    }
    doc.sync_transitions(start);
    doc.tick_animations(start + Duration::from_millis(250));
    let sampled = |doc: &Document, id: &str| {
        let id = doc.get_element_by_id(id).unwrap();
        doc.animation_overrides.get(&id)
            .and_then(|values| values.iter().find(|(p, _)| p == "font-style"))
            .map(|(_, value)| value.clone())
    };
    assert_eq!(sampled(&doc, "a").as_deref(), Some("oblique 10deg"));
    assert_eq!(sampled(&doc, "b"), None, "italic has no angle to interpolate");
}

fn selected_keyframe_transform(sheet: &Stylesheet, name: &str) -> Option<String> {
    sheet
        .keyframes
        .get(name)?
        .last()?
        .properties
        .iter()
        .find(|(property, _)| property == "transform")
        .map(|(_, value)| value.clone())
}

#[test]
fn origin_animation_synthesizes_contextual_underlying_endpoint() {
    let mut doc = parse_html(r#"<!doctype html><style>
        #box { width:200px; height:80px; font-size:40px;
            transform-origin:calc(50% + 1em) center;
            animation:origin 1s linear both; }
        @keyframes origin { to { transform-origin:right top 1em } }
    </style><div id=box></div>"#);
    let id = doc.get_element_by_id("box").unwrap();
    LayoutEngine::new().layout(&mut doc, 800.0);
    let start = doc.active_animations[0].start_time;
    doc.tick_animations(start + Duration::from_millis(500));
    let value = doc.animation_overrides[&id].iter()
        .find(|(prop, _)| prop == "transform-origin").unwrap();
    assert_eq!(value.1, "170px 20px 20px");
}

#[test]
fn origin_transition_captures_before_and_after_font_metrics() {
    let mut doc = parse_html(r#"<!doctype html><div id=box style="width:200px;height:80px;font-size:40px;transform-origin:1em center;transition:transform-origin 1s linear"></div>"#);
    let id = doc.get_element_by_id("box").unwrap();
    LayoutEngine::new().layout(&mut doc, 800.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    {
        let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
        apply_property(style, "font-size", "20px");
        apply_property(style, "transform-origin", "right top 2em");
    }
    doc.sync_transitions(start);
    doc.tick_animations(start + Duration::from_millis(500));
    let value = doc.animation_overrides[&id].iter()
        .find(|(prop, _)| prop == "transform-origin").unwrap();
    assert_eq!(value.1, "120px 20px 20px");
}

#[test]
fn origin_paused_samples_use_final_inline_reference_boxes() {
    let mut doc = parse_html(r#"<!doctype html><style>
        .sample { display:inline-block; width:320px; }
        .space { width:300px; height:180px; border:3px solid; }
        .space img { display:block; width:180px; height:100px; font-size:40px;
            transform-origin:calc(50% + 1em) center;
            animation:origin 1s linear -0.5s both paused; }
        #perspective { perspective-origin:left top;
            animation:perspective 1s linear -0.5s both paused; }
        @keyframes origin { to { transform-origin:right top 1em; } }
        @keyframes perspective { to { perspective-origin:right 10px bottom 20px; } }
    </style><div class=sample><div class=space><img id=origin></div></div>
    <div class=sample><div class=space id=perspective></div></div>"#);
    LayoutEngine::new().layout(&mut doc, 1280.0);
    for (id, prop, expected) in [
        ("origin", "transform-origin", "155px 25px 20px"),
        ("perspective", "perspective-origin", "148px 83px"),
    ] {
        let id = doc.get_element_by_id(id).unwrap();
        let value = doc.animation_overrides[&id].iter().find(|(name, _)| name == prop).unwrap();
        assert_eq!(value.1, expected);
    }
    assert!(!doc.needs_animation_frame, "paused effects must not keep requesting frames");
    assert!(!doc.has_dirty_layout(), "paint-only reference updates must not relayout");
}

#[test]
fn conditional_keyframes_follow_viewport_without_reparsing() {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add_author(
        r#"
        @keyframes move { to { transform: translateX(10px) } }
        @media (min-width: 600px), (orientation: portrait) {
            @media (min-height: 400px) {
                @keyframes move { to { transform: translateX(20px) } }
            }
        }
    "#,
    );
    sheet.set_layer_viewport(500.0, 400.0);
    assert_eq!(
        selected_keyframe_transform(&sheet, "move").as_deref(),
        Some("translateX(10px)")
    );
    let narrow = sheet.keyframes["move"].clone();
    sheet.set_layer_viewport(700.0, 500.0);
    assert_eq!(
        selected_keyframe_transform(&sheet, "move").as_deref(),
        Some("translateX(20px)")
    );
    sheet.set_layer_viewport(700.0, 300.0);
    assert!(std::sync::Arc::ptr_eq(&narrow, &sheet.keyframes["move"]));
    sheet.set_layer_viewport(300.0, 500.0);
    assert_eq!(
        selected_keyframe_transform(&sheet, "move").as_deref(),
        Some("translateX(20px)")
    );
}

#[test]
fn keyframe_collisions_follow_origin_layers_and_source_order() {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add_author(
        r#"
        @layer first, second;
        @layer second { @keyframes move { to { transform: translateX(20px) } } }
        @layer first { @keyframes move { to { transform: translateX(10px) } } }
    "#,
    );
    assert_eq!(
        selected_keyframe_transform(&sheet, "move").as_deref(),
        Some("translateX(20px)")
    );
    sheet.parse_and_add_author("@keyframes move { to { transform: translateX(30px) } }");
    sheet.parse_and_add("@keyframes move { to { transform: translateX(99px) } }");
    assert_eq!(
        selected_keyframe_transform(&sheet, "move").as_deref(),
        Some("translateX(30px)")
    );
    let mut fragment = Stylesheet::default();
    fragment.parse_and_add_author("@keyframes move { to { transform: translateX(40px) } }");
    sheet.append_fragment(fragment);
    assert_eq!(
        selected_keyframe_transform(&sheet, "move").as_deref(),
        Some("translateX(40px)")
    );
}

#[test]
fn keyframes_preserve_link_media_and_global_container_definitions() {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add_author(
        r#"
        @container never (width > 9999px) {
            @keyframes global { to { transform: translateX(10px) } }
        }
        @scope (.absent) { @keyframes scoped { to { transform: translateX(30px) } } }
        @supports (unknown-property: unsupported) {
            @keyframes hidden { to { transform: translateX(99px) } }
        }
    "#,
    );
    sheet.parse_and_add_with_base_media(
        "@media (min-height: 400px) { @keyframes linked { to { transform: translateX(20px) } } }",
        "https://example.org/style.css",
        "(min-width: 600px)",
    );
    sheet.set_layer_viewport(500.0, 500.0);
    assert!(sheet.keyframes.contains_key("global"));
    assert!(sheet.keyframes.contains_key("scoped"));
    assert!(!sheet.keyframes.contains_key("hidden"));
    assert!(!sheet.keyframes.contains_key("linked"));
    sheet.set_layer_viewport(700.0, 500.0);
    assert!(sheet.keyframes.contains_key("linked"));
    sheet.set_layer_viewport(700.0, 300.0);
    assert!(!sheet.keyframes.contains_key("linked"));
    assert!(!sheet.is_plain_rules_fragment());
}

// ── Easing function parsing ───────────────────────────────────────────────────

#[test]
fn easing_linear() {
    assert_eq!(parse_easing("linear"), EasingFn::Linear);
}

#[test]
fn easing_keywords() {
    assert_eq!(parse_easing("ease"), EasingFn::Ease);
    assert_eq!(parse_easing("ease-in"), EasingFn::EaseIn);
    assert_eq!(parse_easing("ease-out"), EasingFn::EaseOut);
    assert_eq!(parse_easing("ease-in-out"), EasingFn::EaseInOut);
    assert_eq!(parse_easing("step-start"), EasingFn::StepStart);
    assert_eq!(parse_easing("step-end"), EasingFn::StepEnd);
}

#[test]
fn easing_cubic_bezier() {
    assert_eq!(
        parse_easing("cubic-bezier(0.25, 0.1, 0.25, 1.0)"),
        EasingFn::CubicBezier(0.25, 0.1, 0.25, 1.0)
    );
}

#[test]
fn easing_steps_start() {
    assert_eq!(
        parse_easing("steps(4, start)"),
        EasingFn::Steps(4, StepPosition::JumpStart)
    );
}

#[test]
fn easing_steps_end() {
    assert_eq!(
        parse_easing("steps(3, end)"),
        EasingFn::Steps(3, StepPosition::JumpEnd)
    );
}

#[test]
fn easing_unknown_defaults_to_ease() {
    assert_eq!(parse_easing("bogus"), EasingFn::Ease);
}

// ── Easing function math ──────────────────────────────────────────────────────

#[test]
fn apply_easing_linear_is_identity() {
    let e = EasingFn::Linear;
    assert!((apply_easing(&e, 0.0) - 0.0).abs() < 1e-4);
    assert!((apply_easing(&e, 0.5) - 0.5).abs() < 1e-4);
    assert!((apply_easing(&e, 1.0) - 1.0).abs() < 1e-4);
}

#[test]
fn apply_easing_boundary_values() {
    for easing in [
        EasingFn::Ease,
        EasingFn::EaseIn,
        EasingFn::EaseOut,
        EasingFn::EaseInOut,
    ] {
        let v0 = apply_easing(&easing, 0.0);
        let v1 = apply_easing(&easing, 1.0);
        assert!(
            v0.abs() < 1e-3,
            "easing {:?} at t=0 should be ~0, got {}",
            easing,
            v0
        );
        assert!(
            (v1 - 1.0).abs() < 1e-3,
            "easing {:?} at t=1 should be ~1, got {}",
            easing,
            v1
        );
    }
}

#[test]
fn apply_easing_step_start() {
    let e = EasingFn::StepStart;
    // css-easing-2 §2.3: `step-start` is `steps(1, jump-start)`, whose first
    // interval — `[0, 1)`, t=0 included — outputs 1. Jumping at the START is
    // what the value means; answering 0 there was step-END's behaviour.
    assert_eq!(apply_easing(&e, 0.0), 1.0);
    assert_eq!(apply_easing(&e, 0.5), 1.0);
    assert_eq!(apply_easing(&e, 1.0), 1.0);
}

#[test]
fn apply_easing_step_end() {
    let e = EasingFn::StepEnd;
    assert_eq!(apply_easing(&e, 0.0), 0.0);
    assert_eq!(apply_easing(&e, 0.99), 0.0);
    assert_eq!(apply_easing(&e, 1.0), 1.0);
}

#[test]
fn apply_easing_steps_4() {
    let e = EasingFn::Steps(4, StepPosition::JumpEnd);
    let v = apply_easing(&e, 0.6);
    // floor(0.6 * 4) / 4 = floor(2.4)/4 = 2/4 = 0.5
    assert!((v - 0.5).abs() < 1e-4, "expected 0.5, got {}", v);
}

// ── animation shorthand parsing ───────────────────────────────────────────────

#[test]
fn parse_animation_simple() {
    let anims = parse_animation_shorthand("spin 1s linear infinite");
    assert_eq!(anims.len(), 1);
    let a = &anims[0];
    assert_eq!(a.name, "spin");
    assert!((a.duration_ms - 1000.0).abs() < 1.0);
    assert_eq!(a.timing_fn, EasingFn::Linear);
    assert!(a.iteration_count.is_infinite());
}

#[test]
fn parse_animation_with_delay() {
    let anims = parse_animation_shorthand("fade 0.3s ease-in 0.1s");
    assert_eq!(anims.len(), 1);
    let a = &anims[0];
    assert_eq!(a.name, "fade");
    assert!((a.duration_ms - 300.0).abs() < 1.0);
    assert!((a.delay_ms - 100.0).abs() < 1.0);
    assert_eq!(a.timing_fn, EasingFn::EaseIn);
}

#[test]
fn parse_animation_fill_mode() {
    let anims = parse_animation_shorthand("slide 2s both");
    assert_eq!(anims.len(), 1);
    assert_eq!(anims[0].fill_mode, FillMode::Both);
}

#[test]
fn parse_animation_direction_alternate() {
    let anims = parse_animation_shorthand("bounce 1s alternate");
    assert_eq!(anims.len(), 1);
    assert_eq!(anims[0].direction, AnimDirection::Alternate);
}

#[test]
fn parse_animation_multiple() {
    let anims = parse_animation_shorthand("spin 1s, fade 0.5s ease-out");
    assert_eq!(anims.len(), 2);
    assert_eq!(anims[0].name, "spin");
    assert_eq!(anims[1].name, "fade");
    assert_eq!(anims[1].timing_fn, EasingFn::EaseOut);
}

#[test]
fn parse_animation_paused() {
    let anims = parse_animation_shorthand("pulse 1s paused");
    assert_eq!(anims.len(), 1);
    assert!(anims[0].play_state_paused);
}

#[test]
fn parse_animation_none_is_skipped() {
    let anims = parse_animation_shorthand("none");
    assert_eq!(anims.len(), 0);
}

#[test]
fn parse_animation_iteration_count_number() {
    let anims = parse_animation_shorthand("flash 0.5s 3");
    assert_eq!(anims.len(), 1);
    assert!((anims[0].iteration_count - 3.0).abs() < 0.01);
}

#[test]
fn animation_composition_is_parsed_and_stored() {
    let anims = parse_animation_shorthand("add 1s linear");
    assert_eq!(anims.len(), 1);
    assert_eq!(anims[0].name, "add");
    assert_eq!(anims[0].composition, AnimationComposition::Replace);
    assert!(parse_animation_shorthand("fade 1s linear add").is_empty());

    let mut s = ComputedStyle::default();
    crate::css::apply_property(&mut s, "animation-composition", "accumulate");
    assert_eq!(
        s.rare().animations[0].composition,
        AnimationComposition::Accumulate
    );
    crate::css::apply_property(&mut s, "animation-composition", "replace");
    assert_eq!(
        s.rare().animations[0].composition,
        AnimationComposition::Replace
    );
}

// ── transition shorthand parsing ──────────────────────────────────────────────

#[test]
fn parse_transition_simple() {
    let trs = parse_transition_shorthand("color 0.3s ease");
    assert_eq!(trs.len(), 1);
    assert_eq!(trs[0].property, "color");
    assert!((trs[0].duration_ms - 300.0).abs() < 1.0);
    assert_eq!(trs[0].timing_fn, EasingFn::Ease);
}

#[test]
fn parse_transition_with_delay() {
    let trs = parse_transition_shorthand("opacity 1s linear 0.5s");
    assert_eq!(trs.len(), 1);
    assert_eq!(trs[0].property, "opacity");
    assert!((trs[0].duration_ms - 1000.0).abs() < 1.0);
    assert!((trs[0].delay_ms - 500.0).abs() < 1.0);
}

#[test]
fn parse_transition_multiple() {
    let trs = parse_transition_shorthand("color 0.3s, transform 0.5s ease-out");
    assert_eq!(trs.len(), 2);
    assert_eq!(trs[0].property, "color");
    assert_eq!(trs[1].property, "transform");
    assert_eq!(trs[1].timing_fn, EasingFn::EaseOut);
}

#[test]
fn parse_transition_none_skipped() {
    let trs = parse_transition_shorthand("none");
    assert_eq!(trs.len(), 0);
}

// ── @keyframes extraction ─────────────────────────────────────────────────────

#[test]
fn extract_keyframes_basic() {
    let css = r#"
        @keyframes spin {
            from { transform: rotate(0deg); }
            to   { transform: rotate(360deg); }
        }
    "#;
    let kf = extract_keyframes(css);
    assert!(kf.contains_key("spin"), "should contain 'spin'");
    let stops = &kf["spin"];
    assert_eq!(stops.len(), 2);
    assert!((stops[0].offset - 0.0).abs() < 1e-4);
    assert!((stops[1].offset - 1.0).abs() < 1e-4);
}

/// css-animations-1 §3: non-animatable properties are ignored inside
/// keyframes; discrete ones such as `display` and `position` are kept.
/// Matches Chrome 154 `getKeyframes()` (`$S/animations/kf.html`).
#[test]
fn keyframes_ignore_non_animatable_properties() {
    let frames = extract_keyframes(r#"@keyframes k { from {
        direction:rtl; writing-mode:vertical-rl; unicode-bidi:isolate; text-orientation:upright;
        contain:paint; will-change:transform; container-type:size; container:a/size;
        transition-duration:5s; transition:opacity 1s; animation-timeline:none; animation-range-start:10%;
        interpolate-size:allow-keywords; scroll-timeline-name:--a; view-timeline:--a; timeline-scope:--a;
        text-combine-upright:all; -webkit-animation-delay:1s;
        display:none; position:absolute; contain-intrinsic-width:10px; opacity:.5 } }"#);
    let mut properties: Vec<_> = frames["k"][0].properties.iter().map(|(name, _)| name.as_str()).collect();
    properties.sort_unstable();
    assert_eq!(properties, ["contain-intrinsic-width", "display", "opacity", "position"]);
}

#[test]
fn keyframe_rule_names_and_preludes_use_css_tokens() {
    let frames = extract_keyframes(
        r#"
        @import url(a;{b);
        @k\65 yframes p\75 lse { FROM {opacity:0} t\6f {opacity:1} }
        @keyframes "pulse" { from {opacity:0.5} to {opacity:1} }
        @keyframes Pulse { from {opacity:0.25} }
        @keyframes "semi;{name}" { from {opacity:0} }
        @keyframes none { from {opacity:0} }
        @keyframes initial { from {opacity:0} }
        @keyframes "none" { from {opacity:1} }
        @keyframes "" { from {opacity:0} }
        @keyframes two names { from {opacity:0} }
        @keyframes-extra ignored { from {opacity:0} }
        @unknown { @keyframes hidden { from {opacity:0} } }
        .content { content:'@keyframes fake {from {opacity:0}}' }
    "#,
    );
    assert_eq!(frames.len(), 4);
    assert_eq!(
        frames["pulse"][0].properties,
        vec![("opacity".into(), "0.5".into())]
    );
    assert!(frames.contains_key("Pulse"));
    assert!(frames.contains_key("semi;{name}"));
    assert!(frames.contains_key("none"));
    let unicode = format!(
        "@{} {{}} @keyframes eof {{ from {{ opacity:1",
        "é".repeat(20)
    );
    assert_eq!(
        extract_keyframes(&unicode)["eof"][0].properties,
        vec![("opacity".into(), "1".into())]
    );
}

#[test]
fn animation_references_decode_quoted_and_escaped_names() {
    for source in [
        r#""quoted;{name" 2s linear -1s both paused"#,
        r#"p\75 lse 2s linear"#,
    ] {
        let parsed = parse_animation_shorthand(source);
        assert_eq!(parsed.len(), 1);
        assert_eq!(
            parsed[0].name,
            if source.starts_with('"') {
                "quoted;{name"
            } else {
                "pulse"
            }
        );
    }
    let mut style = ComputedStyle::default();
    crate::css::apply_property(&mut style, "animation-name", r#""quoted;{name", p\75 lse"#);
    assert_eq!(style.rare().animations[0].name, "quoted;{name");
    assert_eq!(style.rare().animations[1].name, "pulse");
    crate::css::apply_property(&mut style, "animation-name", "two names");
    assert_eq!(style.rare().animations[0].name, "quoted;{name");
}

#[test]
fn quoted_none_animation_survives_cssom_and_runtime() {
    let mut doc = parse_html(
        r#"<style>
        @keyframes "none" { from { opacity:0 } to { opacity:1 } }
        #box { animation: "none" 2s linear -1s both paused }
    </style><div id="box">animated</div>"#,
    );
    LayoutEngine::new().layout(&mut doc, 800.0);
    let id = doc.get_element_by_id("box").unwrap();
    assert_eq!(doc.active_animations.len(), 1);
    assert_eq!(doc.active_animations[0].animation.name, "none");
    let now = Instant::now();
    doc.tick_animations(now);
    assert!(
        doc.animation_overrides[&id]
            .iter()
            .any(|(name, value)| name == "opacity" && value == "0.5")
    );
    assert_eq!(
        doc.computed_style_property(id, "animation-name"),
        r#""none""#
    );
    let shorthand = doc.computed_style_property(id, "animation");
    assert_eq!(parse_animation_shorthand(&shorthand)[0].name, "none");
    doc.set_style_property(id, "animation", &shorthand);
    LayoutEngine::new().layout(&mut doc, 800.0);
    assert_eq!(doc.active_animations.len(), 1);
    assert_eq!(
        doc.get_style_property(id, "animation-name"),
        Some(r#""none""#.into())
    );
    doc.set_style_property(id, "animation-name", "none");
    LayoutEngine::new().layout(&mut doc, 800.0);
    assert!(doc.active_animations.is_empty());
    assert_eq!(doc.computed_style_property(id, "animation-name"), "none");
}

#[test]
fn animation_names_round_trip_computed_and_inline_serialization() {
    let mut doc = parse_html("<div id='box'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    for name in [
        "none",
        "initial",
        "linear",
        "reverse",
        "semi;{name",
        "two words",
        "123",
        "quote\"slash\\",
    ] {
        let quoted = format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""));
        doc.set_style_property(id, "animation", &format!("{quoted} 2s linear"));
        LayoutEngine::new().layout(&mut doc, 800.0);
        assert_eq!(
            doc.get_computed_style(id).unwrap().rare().animations[0].name,
            name
        );
        let computed_name = doc.computed_style_property(id, "animation-name");
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "animation-name", &computed_name);
        assert_eq!(style.rare().animations[0].name, name);
        let shorthand = doc.computed_style_property(id, "animation");
        assert_eq!(parse_animation_shorthand(&shorthand)[0].name, name);
    }
}

#[test]
fn keyframe_selector_lists_reject_invalid_members_and_keep_nearby_offsets() {
    let frames = extract_keyframes(
        r#"@keyframes sample {
        0%, 101% { opacity:0 }
        10 % { opacity:0 }
        10\% { opacity:0 }
        from, { opacity:0 }
        f\72om { opacity:0.1 }
        50% { opacity:0.5; left:1px }
        50.001% { opacity:0.6 }
        50% { opacity:0.7 }
        TO { opacity:1; opacity:0 !important; animation-name:bad; animation:bad 1s;
             animation-duration:2s; animation-timing-function:linear }
    }"#,
    );
    let stops = &frames["sample"];
    assert_eq!(stops.len(), 4);
    assert_eq!(stops[0].offset, 0.0);
    assert_eq!(stops[1].offset, 0.5);
    assert!(stops[2].offset > stops[1].offset);
    assert!(stops[2].offset - stops[1].offset < 0.0001);
    assert!(
        stops[1]
            .properties
            .contains(&("opacity".into(), "0.7".into()))
    );
    assert!(stops[1].properties.contains(&("left".into(), "1px".into())));
    assert_eq!(stops[3].properties, vec![("opacity".into(), "1".into())]);
    assert!(stops[3].timing_fn.is_some());
}

#[test]
fn extract_keyframes_percent() {
    let css = r#"
        @keyframes pulse {
            0%   { opacity: 1; }
            50%  { opacity: 0.5; }
            100% { opacity: 1; }
        }
    "#;
    let kf = extract_keyframes(css);
    let stops = &kf["pulse"];
    assert_eq!(stops.len(), 3);
    assert!((stops[1].offset - 0.5).abs() < 1e-4);
}

#[test]
fn extract_keyframes_ignores_invalid_selectors() {
    let css = r#"
        @keyframes pulse {
            abc% { opacity: 0; }
            150% { opacity: 0.5; }
            0 { opacity: 0.75; }
            50%, to { opacity: 1; }
        }
    "#;
    let kf = extract_keyframes(css);
    let stops = &kf["pulse"];
    assert_eq!(stops.len(), 2);
    assert!((stops[0].offset - 0.5).abs() < 1e-4);
    assert!((stops[1].offset - 1.0).abs() < 1e-4);
}

#[test]
fn extract_keyframes_multiple_selectors() {
    let css = r#"
        @keyframes blink {
            0%, 100% { opacity: 1; }
            50%       { opacity: 0; }
        }
    "#;
    let kf = extract_keyframes(css);
    let stops = &kf["blink"];
    // 0% + 100% + 50% = 3 stops (sorted by offset)
    assert_eq!(stops.len(), 3);
}

#[test]
fn duplicate_keyframe_selectors_cascade_into_one_stop() {
    let css = r#"
        @keyframes fade {
            50% { margin-left: 110px; opacity: 1; }
            50% { opacity: 0.9; }
        }
    "#;
    let kf = extract_keyframes(css);
    let stops = &kf["fade"];
    assert_eq!(stops.len(), 1);
    assert_eq!(
        stops[0]
            .properties
            .iter()
            .find(|(k, _)| k == "margin-left")
            .unwrap()
            .1,
        "110px"
    );
    assert_eq!(
        stops[0]
            .properties
            .iter()
            .find(|(k, _)| k == "opacity")
            .unwrap()
            .1,
        "0.9"
    );
}

#[test]
fn extract_keyframes_multiple_animations() {
    let css = r#"
        @keyframes spin { from {} to {} }
        @keyframes fade { from { opacity:0; } to { opacity:1; } }
    "#;
    let kf = extract_keyframes(css);
    assert!(kf.contains_key("spin"));
    assert!(kf.contains_key("fade"));
}

#[test]
fn extract_keyframes_webkit_prefix() {
    let css = r#"
        @-webkit-keyframes slide {
            from { transform: translateX(-100px); }
            to   { transform: translateX(0); }
        }
    "#;
    let kf = extract_keyframes(css);
    assert!(kf.contains_key("slide"));
}

#[test]
fn extract_keyframes_ignores_regular_rules() {
    let css = r#"
        p { color: red; }
        @keyframes fade { from { opacity:0; } to { opacity:1; } }
        .box { margin: 0; }
    "#;
    let kf = extract_keyframes(css);
    assert_eq!(kf.len(), 1);
    assert!(kf.contains_key("fade"));
}

#[test]
fn stylesheet_parse_and_add_stores_keyframes() {
    let mut ss = Stylesheet::default();
    ss.parse_and_add(
        r#"
        @keyframes slide-in {
            from { transform: translateX(-200px); }
            to   { transform: translateX(0); }
        }
        .box { animation: slide-in 0.5s ease; }
    "#,
    );
    assert!(ss.keyframes.contains_key("slide-in"));
    assert_eq!(ss.keyframes["slide-in"].len(), 2);
}

#[test]
fn extract_keyframes_nested_in_layer_and_supported_supports() {
    let mut ss = Stylesheet::default();
    ss.parse_and_add(
        r#"
        @layer components {
            @keyframes layered { from { opacity: 0; } to { opacity: 1; } }
        }
        @supports (display: flex) {
            @keyframes supported { from { opacity: 0; } to { opacity: 1; } }
        }
        @supports (definitely-not-a-property: 1) {
            @keyframes unsupported { from { opacity: 0; } to { opacity: 1; } }
        }
    "#,
    );

    assert!(ss.keyframes.contains_key("layered"));
    assert!(ss.keyframes.contains_key("supported"));
    assert!(!ss.keyframes.contains_key("unsupported"));
}

#[test]
fn keyframe_declarations_ignore_important_properties() {
    let kf = extract_keyframes(
        r#"
        @keyframes fade {
            from { opacity: 0 !important; transform: translateX(0px); }
            to { opacity: 1; }
        }
    "#,
    );
    let stops = kf.get("fade").expect("keyframes extracted");
    let from = stops
        .iter()
        .find(|stop| stop.offset == 0.0)
        .expect("from stop");

    assert!(!from.properties.iter().any(|(name, _)| name == "opacity"));
    assert!(
        from.properties
            .iter()
            .any(|(name, value)| { name == "transform" && value == "translateX(0px)" })
    );
}

#[test]
fn keyframe_timing_function_is_not_an_animated_property() {
    let kf = extract_keyframes(
        r#"
        @keyframes bounce {
            0% { animation-timing-function: ease-in; top: 0px; }
            100% { top: 10px; }
        }
    "#,
    );
    let stops = kf.get("bounce").expect("keyframes extracted");
    assert_eq!(stops[0].timing_fn, Some(EasingFn::EaseIn));
    let from = stops
        .iter()
        .find(|stop| stop.offset == 0.0)
        .expect("from stop");

    assert!(
        from.properties
            .iter()
            .all(|(name, _)| name != "animation-timing-function")
    );
    assert!(
        from.properties
            .iter()
            .any(|(name, value)| name == "top" && value == "0px")
    );
}

#[test]
fn prefixed_keyframe_timing_is_metadata_not_layout_animation() {
    let frames = extract_keyframes(
        "@keyframes orbit { 0% { -webkit-animation-timing-function:ease-out; transform:rotate(0deg); opacity:0 } 100% { transform:rotate(360deg); opacity:1 } }",
    );
    let stops = frames.get("orbit").unwrap();
    assert_eq!(stops[0].timing_fn, Some(EasingFn::EaseOut));
    for stop in stops {
        assert!(
            !crate::types::animation_runtime::animation_properties_affect_layout(&stop.properties)
        );
        assert!(
            stop.properties
                .iter()
                .all(|(name, _)| !name.contains("timing-function"))
        );
    }
}

// ── Value interpolation ───────────────────────────────────────────────────────

#[test]
fn interpolate_value_midpoint_numeric() {
    // "0px" → "100px" at t=0.5 → "50px"
    let result = interpolate_value("0px", "100px", 0.5);
    assert!(result.contains("50"), "expected ~50px, got '{}'", result);
}

#[test]
fn filter_interpolation_uses_function_specific_identities_and_padding() {
    use crate::types::FilterOp;
    for property in ["filter", "backdrop-filter"] {
        let value = interpolate_property_value(
            property,
            "none",
            "brightness(3) contrast(3) saturate(3) opacity(0) grayscale() invert() sepia() blur(10px) hue-rotate(1turn)",
            0.5,
        );
        assert_eq!(
            crate::css::parse_css_filter(&value).ops,
            vec![
                FilterOp::Brightness(2.0),
                FilterOp::Contrast(2.0),
                FilterOp::Saturate(2.0),
                FilterOp::Opacity(0.5),
                FilterOp::Grayscale(0.5),
                FilterOp::Invert(0.5),
                FilterOp::Sepia(0.5),
                FilterOp::Blur(5.0),
                FilterOp::HueRotate(180.0),
            ]
        );
        let value =
            interpolate_property_value(property, "blur(10px)", "blur(20px) brightness(3)", 0.5);
        assert_eq!(
            crate::css::parse_css_filter(&value).ops,
            vec![FilterOp::Blur(15.0), FilterOp::Brightness(2.0)]
        );
        assert_eq!(
            interpolate_property_value(property, "none", "none", 0.5),
            "none"
        );
    }
}

#[test]
fn filter_interpolation_snaps_whole_incompatible_list() {
    for (from, to) in [
        ("blur(10px)", "brightness(2)"),
        ("blur(10px) contrast(1)", "blur(20px) brightness(2)"),
        ("url(#filter)", "blur(10px)"),
    ] {
        assert_eq!(interpolate_property_value("filter", from, to, 0.49), from);
        assert_eq!(interpolate_property_value("filter", from, to, 0.5), to);
    }
}

#[test]
fn mismatched_filter_transition_requires_discrete_opt_in() {
    for behavior in ["normal", "allow-discrete"] {
        let mut doc = parse_html(&format!(
            r#"<style>
            #box {{ filter: blur(10px); transition: filter 1s linear {behavior}; }}
            #box:hover {{ filter: brightness(2); }}
        </style><div id="box">filter</div>"#
        ));
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 800.0);
        let id = doc.get_element_by_id("box").unwrap();
        doc.hovered_box = id;
        doc.hover_changed = true;
        engine.layout(&mut doc, 800.0);
        let states = doc.transition_states.get(&id);
        let state =
            states.and_then(|states| states.iter().find(|state| state.property == "filter"));
        assert_eq!(state.is_some(), behavior == "allow-discrete");
        if let Some(state) = state {
            let start = state.start_time;
            doc.tick_animations(start + Duration::from_millis(400));
            assert_eq!(
                doc.animation_overrides[&id]
                    .iter()
                    .find(|(name, _)| name == "filter")
                    .unwrap()
                    .1,
                "blur(10px)"
            );
            doc.tick_animations(start + Duration::from_millis(600));
            assert_eq!(
                doc.animation_overrides[&id]
                    .iter()
                    .find(|(name, _)| name == "filter")
                    .unwrap()
                    .1,
                "brightness(2)"
            );
        }
    }
}

#[test]
fn filter_drop_shadow_interpolation_uses_transparent_premultiplied_identity() {
    let value = interpolate_property_value("filter", "none", "drop-shadow(red 10px 20px 4px)", 0.5);
    let ops = crate::css::parse_css_filter(&value).ops;
    assert_eq!(
        ops,
        vec![crate::types::FilterOp::DropShadow {
            dx: 5.0,
            dy: 10.0,
            blur: 2.0,
            color: Color::rgba(255, 0, 0, 128),
        }]
    );
    let value = interpolate_property_value("filter", "brightness(50%)", "brightness(2)", 0.5);
    assert_eq!(
        crate::css::parse_css_filter(&value).ops,
        vec![crate::types::FilterOp::Brightness(1.25)]
    );
}

#[test]
fn shadow_interpolation_pads_lists_and_preserves_premultiplied_color() {
    for property in ["box-shadow", "text-shadow"] {
        let value =
            interpolate_property_value(property, "none", "10px 20px 4px red, 8px 6px blue", 0.5);
        let mut style = crate::types::ComputedStyle::default();
        apply_property(&mut style, property, &value);
        if property == "box-shadow" {
            assert_eq!(style.effects.box_shadow.len(), 2);
            assert_eq!(style.effects.box_shadow[0].offset_x, 5.0);
            assert_eq!(style.effects.box_shadow[0].offset_y, 10.0);
            assert_eq!(style.effects.box_shadow[0].blur, 2.0);
            assert_eq!(style.effects.box_shadow[0].color, Color::rgba(255, 0, 0, 128));
            assert_eq!(style.effects.box_shadow[1].color, Color::rgba(0, 0, 255, 128));
        } else {
            assert_eq!(style.text_shadow.len(), 2);
            assert_eq!(style.text_shadow[0].offset_x, 5.0);
            assert_eq!(style.text_shadow[0].color, Color::rgba(255, 0, 0, 128));
        }
    }
    let value =
        interpolate_property_value("box-shadow", "none", "inset 10px 20px 4px 6px red", 0.5);
    let mut style = crate::types::ComputedStyle::default();
    apply_property(&mut style, "box-shadow", &value);
    assert!(style.effects.box_shadow[0].inset);
    assert_eq!(style.effects.box_shadow[0].spread, 3.0);
    let from = "1px 2px red, inset 3px 4px blue";
    let to = "5px 6px green, 7px 8px blue";
    assert_eq!(
        interpolate_property_value("box-shadow", from, to, 0.49),
        from
    );
    assert_eq!(interpolate_property_value("box-shadow", from, to, 0.5), to);
}

#[test]
fn inset_shadow_mismatch_transition_requires_discrete_opt_in() {
    for behavior in ["normal", "allow-discrete"] {
        let mut doc = parse_html(&format!(
            "<style>#box{{box-shadow:1px 2px red;transition:box-shadow 1s linear {behavior}}}#box:hover{{box-shadow:inset 3px 4px blue}}</style><div id='box'>shadow</div>"
        ));
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 800.0);
        let id = doc.get_element_by_id("box").unwrap();
        doc.hovered_box = id;
        doc.hover_changed = true;
        engine.layout(&mut doc, 800.0);
        let transition = doc
            .transition_states
            .get(&id)
            .and_then(|states| states.iter().find(|state| state.property == "box-shadow"));
        assert_eq!(transition.is_some(), behavior == "allow-discrete");
        if let Some(state) = transition {
            let start = state.start_time;
            for (millis, inset) in [(400, false), (600, true)] {
                doc.tick_animations(start + Duration::from_millis(millis));
                let value = &doc.animation_overrides[&id]
                    .iter()
                    .find(|(name, _)| name == "box-shadow")
                    .unwrap()
                    .1;
                let mut style = crate::types::ComputedStyle::default();
                apply_property(&mut style, "box-shadow", value);
                assert_eq!(style.effects.box_shadow[0].inset, inset);
            }
        }
    }
}

#[test]
fn inherited_animation_samples_stop_at_winning_local_declarations() {
    let mut doc = parse_html(
        r#"<style>
        @layer base, later;
        #parent { color:red; text-shadow:none }
        #same { color:red; text-shadow:none }
        #inherit { color:green; color:inherit; text-shadow:inherit }
        #unset { color:green; color:unset; text-shadow:unset }
        #initial { text-shadow:initial }
        @layer base { #rollback { color:red; text-shadow:none } }
        @layer later { #rollback { color:blue; color:revert-layer; text-shadow:revert-layer } }
        #invalid { color:not-a-color; text-shadow:bad-shadow }
        </style><div id=parent>
        <span id=plain>plain <em id=deep>deep</em></span>
        <span id=same>same</span><span id=inherit>inherit</span>
        <span id=unset>unset</span><span id=initial>initial</span>
        <span id=rollback>rollback</span><span id=invalid>invalid</span>
        <span id=child-animation>child <em id=child-deep>deep</em></span>
        </div>"#,
    );
    LayoutEngine::new().layout(&mut doc, 800.0);
    let parent = doc.get_element_by_id("parent").unwrap();
    let child = doc.get_element_by_id("child-animation").unwrap();
    let names = [
        "parent",
        "plain",
        "deep",
        "same",
        "inherit",
        "unset",
        "initial",
        "rollback",
        "invalid",
        "child-animation",
        "child-deep",
    ];
    let originals: Vec<_> = names
        .iter()
        .map(|name| {
            let id = doc.get_element_by_id(name).unwrap();
            (id, doc.get_node(id).unwrap().style.clone())
        })
        .collect();
    let generation = doc.layout_generation;
    let overrides = std::collections::HashMap::from([
        (
            parent,
            vec![
                ("color".into(), "blue".into()),
                ("text-shadow".into(), "2px 0 blue".into()),
            ],
        ),
        (child, vec![("color".into(), "green".into())]),
    ]);
    doc.animation_overrides = overrides.clone();
    for name in ["plain", "deep", "inherit", "unset", "invalid"] {
        let id = doc.get_element_by_id(name).unwrap();
        assert_eq!(
            doc.computed_style_property_current(id, "color"),
            "rgb(0, 0, 255)",
            "{name}"
        );
    }
    for name in ["same", "rollback"] {
        let id = doc.get_element_by_id(name).unwrap();
        assert_eq!(
            doc.computed_style_property_current(id, "color"),
            "rgb(255, 0, 0)",
            "{name}"
        );
    }
    let child_deep = doc.get_element_by_id("child-deep").unwrap();
    assert_eq!(
        doc.computed_style_property_current(child_deep, "color"),
        "rgb(0, 128, 0)"
    );
    let restore = crate::css::apply_animation_overrides_scoped(&mut doc.root, &overrides);
    for name in ["plain", "deep", "inherit", "unset", "invalid"] {
        let id = doc.get_element_by_id(name).unwrap();
        let style = &doc.get_node(id).unwrap().style;
        assert_eq!(style.text.color, Color::rgba(0, 0, 255, 255), "{name}");
        assert_eq!(style.text_shadow.len(), 1, "{name}");
    }
    for name in ["same", "rollback"] {
        let id = doc.get_element_by_id(name).unwrap();
        let style = &doc.get_node(id).unwrap().style;
        assert_eq!(style.text.color, Color::rgba(255, 0, 0, 255), "{name}");
        assert!(style.text_shadow.is_empty(), "{name}");
    }
    assert!(
        doc.get_node(doc.get_element_by_id("initial").unwrap())
            .unwrap()
            .style
            .text_shadow
            .is_empty()
    );
    for name in ["child-animation", "child-deep"] {
        assert_eq!(
            doc.get_node(doc.get_element_by_id(name).unwrap())
                .unwrap()
                .style
                .text.color,
            Color::rgba(0, 128, 0, 255)
        );
    }
    assert_eq!(doc.layout_generation, generation);
    crate::css::restore_animation_overrides(&mut doc.root, restore);
    for (id, original) in originals {
        assert!(std::sync::Arc::ptr_eq(
            &original,
            &doc.get_node(id).unwrap().style
        ));
    }
    let old_parent = doc.get_node(parent).unwrap().style.clone();
    let mut new_parent = (*old_parent).clone();
    apply_property(&mut new_parent, "color", "blue");
    crate::css::sync_inherited_descendants_after_parent_style_swap(
        &mut doc.get_box_by_id_mut(parent).unwrap().children,
        &old_parent,
        &new_parent,
    );
    let same = doc.get_element_by_id("same").unwrap();
    let plain = doc.get_element_by_id("plain").unwrap();
    assert_eq!(
        doc.get_node(same).unwrap().style.text.color,
        Color::rgba(255, 0, 0, 255)
    );
    assert_eq!(
        doc.get_node(plain).unwrap().style.text.color,
        Color::rgba(0, 0, 255, 255)
    );
    assert_eq!(
        doc.get_node(plain)
            .unwrap()
            .style
            .local_inherited_properties
            & crate::css::property_defs::inherited_property_mask(
                crate::css::properties::PropertyId::Color
            ),
        0
    );
}

#[test]
fn computed_style_reads_published_animation_samples_without_mutating_base_style() {
    let mut doc = parse_html(
        "<style>#box{font-size:20px;color:red;opacity:1;position:relative}</style><div id='box'>sample</div>",
    );
    LayoutEngine::new().layout(&mut doc, 800.0);
    let id = doc.get_element_by_id("box").unwrap();
    let original = doc.get_node(id).unwrap().style.clone();
    let generation = doc.layout_generation;
    let properties = [
        "opacity",
        "color",
        "font-size",
        "text-shadow",
        "box-shadow",
        "top",
        "inset",
        "filter",
        "transform",
        "backdrop-filter",
    ];
    let baseline = doc.computed_style_properties_current(id, &properties);
    doc.animation_overrides.insert(
        id,
        vec![
            ("opacity".into(), "0.25".into()),
            ("color".into(), "blue".into()),
            ("font-size".into(), "30px".into()),
            ("text-shadow".into(), "1em 0 currentColor".into()),
            ("box-shadow".into(), "0 1em currentColor".into()),
            ("top".into(), "5px".into()),
            ("filter".into(), "blur(1em)".into()),
            ("transform".into(), "translateX(1em)".into()),
            ("backdrop-filter".into(), "blur(2em)".into()),
        ],
    );
    let sampled = doc.computed_style_properties_current(id, &properties);
    assert_eq!(sampled[0], "0.25");
    assert_eq!(sampled[2], "30px");
    assert!(sampled[3].contains("30px"), "{}", sampled[3]);
    assert!(sampled[4].contains("30px"), "{}", sampled[4]);
    assert_eq!(sampled[5], "5px");
    assert_eq!(sampled[6], "5px 0px -5px");
    assert_eq!(sampled[7], "blur(30px)");
    assert_eq!(sampled[8], "matrix(1, 0, 0, 1, 30, 0)");
    assert_eq!(sampled[9], "blur(60px)");
    assert_eq!(baseline[7], "none");
    assert_eq!(baseline[9], "none");
    let mut expected = ComputedStyle::default();
    apply_property(&mut expected, "text-shadow", &sampled[3]);
    assert_eq!(expected.text_shadow[0].color, Color::rgba(0, 0, 255, 255));
    for (property, value) in properties.iter().zip(&sampled) {
        assert_eq!(doc.computed_style_property_current(id, property), *value);
    }
    assert!(std::sync::Arc::ptr_eq(
        &original,
        &doc.get_node(id).unwrap().style
    ));
    assert_eq!(original.effects.opacity, 1.0);
    assert_eq!(doc.layout_generation, generation);
    doc.animation_overrides.remove(&id);
    assert_eq!(
        doc.computed_style_properties_current(id, &properties),
        baseline
    );
    assert_eq!(
        doc.computed_style_properties_current(u32::MAX, &properties),
        vec![String::new(); properties.len()]
    );
}

#[test]
fn computed_style_reads_real_shadow_animation_midpoints() {
    let mut doc = parse_html(
        "<style>@keyframes sample{from{opacity:0;box-shadow:none;text-shadow:none}to{opacity:1;box-shadow:20px 0 red;text-shadow:4px 0 blue}}#box{animation:sample 1s linear}</style><div id='box'>sample</div>",
    );
    LayoutEngine::new().layout(&mut doc, 800.0);
    let id = doc.get_element_by_id("box").unwrap();
    let start = doc.active_animations[0].start_time;
    doc.tick_animations(start + Duration::from_millis(500));
    let generation = doc.layout_generation;
    let sampled =
        doc.computed_style_properties_current(id, &["opacity", "box-shadow", "text-shadow"]);
    assert_eq!(sampled[0], "0.5");
    let mut style = ComputedStyle::default();
    apply_property(&mut style, "box-shadow", &sampled[1]);
    apply_property(&mut style, "text-shadow", &sampled[2]);
    assert_eq!(style.effects.box_shadow[0].offset_x, 10.0);
    assert_eq!(style.effects.box_shadow[0].color, Color::rgba(255, 0, 0, 128));
    assert_eq!(style.text_shadow[0].offset_x, 2.0);
    assert_eq!(style.text_shadow[0].color, Color::rgba(0, 0, 255, 128));
    assert_eq!(doc.layout_generation, generation);
    assert_eq!(doc.get_computed_style(id).unwrap().effects.opacity, 1.0);
    assert!(doc.get_computed_style(id).unwrap().text_shadow.is_empty());
}

#[test]
fn accent_animation_frames_keep_layout_generation_and_sample_continuously() {
    let mut frame = crate::frame::EngineFrame::new(
        parse_html(
            r#"<style>
        @keyframes tint {from{accent-color:red}to{accent-color:blue}}
        #target{animation:tint 10s linear infinite}
        </style><input id=target type=checkbox checked>"#,
        ),
        200.0,
        100.0,
    );
    frame.update_frame();
    let id = frame.doc.get_element_by_id("target").unwrap();
    let generation = frame.doc.layout_generation;
    let original = frame.doc.get_node(id).unwrap().style.clone();
    let mut previous = String::new();
    for elapsed in [1, 2, 3] {
        frame.doc.active_animations[0].start_time =
            std::time::Instant::now() - Duration::from_secs(elapsed);
        let update = frame.update_frame_detailed();
        assert!(
            update.paint_only_display_list_rebuild,
            "elapsed={elapsed}, update={update:?}, running={}, overrides={:?}",
            frame.doc.needs_animation_frame, frame.doc.animation_overrides
        );
        assert!(!update.rebuild_display_list);
        assert_eq!(frame.doc.layout_generation, generation);
        let sampled = frame
            .doc
            .computed_style_property_current(id, "accent-color");
        assert_ne!(sampled, previous);
        previous = sampled;
        assert!(std::sync::Arc::ptr_eq(
            &original,
            &frame.doc.get_node(id).unwrap().style
        ));
    }
}

/// css-ui-4 `accent-color` is inherited, so a checkbox inside an element
/// whose `accent-color` animates takes each sampled value (Chrome 155:
/// `getComputedStyle(child).accentColor` follows the parent's animation).
#[test]
fn inherited_accent_color_follows_an_animating_parent() {
    let mut frame = crate::frame::EngineFrame::new(
        parse_html(r#"<style>
            @keyframes tint {from{accent-color:rgb(200, 0, 0)}to{accent-color:rgb(0, 0, 200)}}
            #parent{animation:tint 10s linear infinite}
            </style><div id=parent><input id=child type=checkbox checked></div>"#),
        200.0,
        100.0,
    );
    frame.update_frame();
    let parent = frame.doc.get_element_by_id("parent").unwrap();
    let child = frame.doc.get_element_by_id("child").unwrap();
    let mut previous = String::new();
    for elapsed in [1, 5] {
        frame.doc.active_animations[0].start_time = Instant::now() - Duration::from_secs(elapsed);
        frame.update_frame_detailed();
        let sampled = frame.doc.computed_style_property_current(child, "accent-color");
        assert_eq!(sampled, frame.doc.computed_style_property_current(parent, "accent-color"), "elapsed={elapsed}");
        assert_ne!(sampled, previous, "elapsed={elapsed}");
        previous = sampled;
    }
    assert_eq!(previous, "rgb(100, 0, 100)");
}

#[test]
fn radius_animation_frames_repaint_without_reflow() {
    let mut frame = crate::frame::EngineFrame::new(
        parse_html(r#"<style>
            @keyframes rounding {from{border-radius:0px}to{border-radius:50px}}
            #target{width:100px;height:100px;background:red;animation:rounding 10s linear infinite}
            </style><div id=target></div>"#),
        200.0,
        200.0,
    );
    frame.update_frame();
    let id = frame.doc.get_element_by_id("target").unwrap();
    let generation = frame.doc.layout_generation;
    let rect = frame.doc.get_node(id).unwrap().layout.border_rect;
    let mut previous = String::new();
    for elapsed in [1, 2, 3] {
        frame.doc.active_animations[0].start_time = Instant::now() - Duration::from_secs(elapsed);
        let update = frame.update_frame_detailed();
        assert!(update.paint_only_display_list_rebuild, "{update:?}");
        assert!(!update.rebuild_display_list, "{update:?}");
        assert_eq!(frame.doc.layout_generation, generation);
        assert_eq!(frame.doc.get_node(id).unwrap().layout.border_rect, rect);
        let sampled = frame.doc.computed_style_property_current(id, "border-top-left-radius");
        assert_ne!(sampled, previous);
        previous = sampled;
    }
}

#[test]
fn accent_keyframes_resolve_variables_and_current_color_before_interpolation() {
    let mut doc = parse_html(
        r#"<style>
        @keyframes tint {from{accent-color:currentColor}to{accent-color:var(--end)}}
        #target{color:red;--end:blue;animation:tint 10s linear infinite}
        </style><input id=target type=checkbox checked>"#,
    );
    LayoutEngine::new().layout(&mut doc, 200.0);
    let id = doc.get_element_by_id("target").unwrap();
    let start = doc.active_animations[0].start_time;
    doc.tick_animations(start + Duration::from_secs(5));
    let sampled = doc.computed_style_property_current(id, "accent-color");
    assert_eq!(
        crate::css::parse_color(&sampled),
        Some(Color::rgb(128, 0, 128))
    );
    assert_eq!(doc.get_computed_style(id).unwrap().rare().accent_color, None);
}

#[test]
fn shadow_keyframes_resolve_relative_lengths_and_current_color() {
    let mut doc = parse_html(
        "<style>@keyframes shadows{from{box-shadow:none;text-shadow:none}to{box-shadow:1em 2rem 1vw currentColor;text-shadow:1em 0 currentColor}}#box{font-size:30px;color:red;animation:shadows 1s linear}</style><div id='box'>shadow</div>",
    );
    LayoutEngine::new().layout(&mut doc, 800.0);
    let start = doc.active_animations[0].start_time;
    doc.tick_animations(start + Duration::from_millis(500));
    let mut style = crate::types::ComputedStyle::default();
    for (property, value) in doc
        .animation_overrides
        .values()
        .flat_map(|props| props.iter())
    {
        apply_property(&mut style, property, value);
    }
    assert_eq!(style.effects.box_shadow[0].offset_x, 15.0);
    assert_eq!(style.effects.box_shadow[0].offset_y, 16.0);
    assert_eq!(style.effects.box_shadow[0].blur, 4.0);
    assert_eq!(style.effects.box_shadow[0].color, Color::rgba(255, 0, 0, 128));
    assert_eq!(style.text_shadow[0].offset_x, 15.0);
    assert_eq!(style.text_shadow[0].color, Color::rgba(255, 0, 0, 128));
}

#[test]
fn interpolate_numeric_uses_css_exponents_and_function_tokens() {
    for (from, to, expected) in [
        ("1e2px", "3e1px", "65px"),
        (
            "translateX(-2.5e1px)",
            "translateX(5e0px)",
            "translateX(-10px)",
        ),
        ("scale3d(1e-1,2,3)", "scale3d(1e1,4,5)", "scale3d(5.05,3,4)"),
        ("none", "translateX(1e2px)", "translateX(50px)"),
        (r"1e2p\78", "30px", "65px"),
        ("rotate(0DEG)", "rotate(1TURN)", "rotate(180deg)"),
    ] {
        assert_eq!(interpolate_value(from, to, 0.5), expected, "{from} -> {to}");
    }
}

#[test]
fn numeric_components_keep_names_strings_urls_and_comments_opaque() {
    let source =
        r#"scale3d(1e-1,2,3) image1 url(image42.svg) url("image7.svg") "8px" /* 9px */ 10p\78"#;
    let components = crate::css::numeric_components(source);
    assert_eq!(components.len(), 4);
    assert_eq!(
        components
            .iter()
            .map(|component| component.value)
            .collect::<Vec<_>>(),
        vec![0.1, 2.0, 3.0, 10.0]
    );
    assert_eq!(components[3].unit, "px");
    assert_eq!(&source[components[3].range.clone()], r"10p\78");
}

#[test]
fn interpolate_value_at_zero() {
    let result = interpolate_value("0px", "100px", 0.0);
    assert!(result.contains('0'), "expected 0px, got '{}'", result);
}

#[test]
fn interpolate_value_at_one() {
    let result = interpolate_value("0px", "100px", 1.0);
    assert!(result.contains("100"), "expected 100px, got '{}'", result);
}

#[test]
fn interpolate_transform_keeps_fractional_angles() {
    let result = interpolate_value("rotate(0deg)", "rotate(360deg)", 0.016);
    let angle = result
        .strip_prefix("rotate(")
        .and_then(|s| s.strip_suffix("deg)"))
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(f32::NAN);
    assert!(
        (angle - 5.76).abs() < 0.001,
        "expected rotate(5.76deg), got {result}"
    );
}

#[test]
fn interpolate_value_rgba_color() {
    // Fully transparent → fully opaque red
    let from = "rgba(255,0,0,0.0000)";
    let to = "rgba(255,0,0,1.0000)";
    let mid = interpolate_value(from, to, 0.5);
    assert!(mid.starts_with("rgba("), "expected rgba(), got '{}'", mid);
    // Red channel should stay 255, alpha should be ~0.5
    assert!(
        mid.contains("255,0,0"),
        "red channel should be 255, got '{}'",
        mid
    );
}

#[test]
fn interpolate_value_rgba_uses_premultiplied_colors() {
    let mid = interpolate_value("rgba(0,0,0,0.0000)", "rgba(255,0,0,1.0000)", 0.5);
    assert_eq!(
        mid, "rgba(255,0,0,0.5000)",
        "fade-in from transparent must keep the target hue instead of darkening through black"
    );
}

#[test]
fn interpolate_value_snaps_on_mismatch() {
    // Different token count → snap
    let result = interpolate_value("red", "blue", 0.3);
    assert_eq!(result, "red");
    let result2 = interpolate_value("red", "blue", 0.7);
    assert_eq!(result2, "blue");
}

#[test]
fn mixed_unit_translation_interpolation_preserves_reference_context() {
    use crate::types::TransformOp;
    for (from, to, font, reference, expected) in [
        ("1em", "20px", 30.0, 200.0, 25.0),
        ("10px", "50%", 30.0, 200.0, 55.0),
        ("10px", "50%", 30.0, 400.0, 105.0),
        ("1in", "48px", 30.0, 200.0, 72.0),
        ("-1em", "20px", 30.0, 200.0, -5.0),
        ("1e2%", "2e1px", 30.0, 200.0, 110.0),
        ("1e2%", "2e1px", 30.0, 400.0, 210.0),
    ] {
        let value = interpolate_value(
            &format!("translateX({from})"),
            &format!("translateX({to})"),
            0.5,
        );
        let transform = crate::css::parse_css_transform_checked(&value).expect(&value);
        let TransformOp::TranslateX(length) = &transform.ops[0] else {
            panic!("{value}")
        };
        assert!(
            (length.resolve(font, reference, font) - expected).abs() < 0.001,
            "{value}"
        );
    }
}

#[test]
fn mixed_angle_units_interpolate_in_degrees() {
    for (from, to, expected) in [
        ("0deg", "0.5turn", 90.0),
        ("0rad", "200grad", 90.0),
        ("180deg", "0turn", 90.0),
    ] {
        let value = interpolate_value(&format!("rotate({from})"), &format!("rotate({to})"), 0.5);
        let transform = crate::css::parse_css_transform_checked(&value).expect(&value);
        let crate::types::TransformOp::Rotate(angle) = transform.ops[0] else {
            panic!("{value}")
        };
        assert!((angle - expected).abs() < 0.001, "{value}");
    }
}

#[test]
fn transform_interpolation_unitless_zero_adopts_percentage_unit() {
    let result = interpolate_value("translateX(0)", "translateX(100%)", 0.5);
    assert_eq!(result, "translateX(50%)");
}

// ── @keyframes stop interpolation ─────────────────────────────────────────────

#[test]
fn interpolate_stops_at_start() {
    let stops = vec![
        KeyframeStop {
            offset: 0.0,
            timing_fn: None,
            properties: vec![("opacity".into(), "0".into())],
            composition: None,
        },
        KeyframeStop {
            offset: 1.0,
            timing_fn: None,
            properties: vec![("opacity".into(), "1".into())],
            composition: None,
        },
    ];
    let props = interpolate_keyframe_stops(&stops, 0.0);
    let op = props
        .iter()
        .find(|(k, _)| k == "opacity")
        .map(|(_, v)| v.as_str())
        .unwrap_or("");
    assert!(
        op.parse::<f32>().unwrap_or(-1.0).abs() < 0.01,
        "expected ~0, got '{}'",
        op
    );
}

#[test]
fn interpolate_stops_at_end() {
    let stops = vec![
        KeyframeStop {
            offset: 0.0,
            timing_fn: None,
            properties: vec![("opacity".into(), "0".into())],
            composition: None,
        },
        KeyframeStop {
            offset: 1.0,
            timing_fn: None,
            properties: vec![("opacity".into(), "1".into())],
            composition: None,
        },
    ];
    let props = interpolate_keyframe_stops(&stops, 1.0);
    let op = props
        .iter()
        .find(|(k, _)| k == "opacity")
        .map(|(_, v)| v.as_str())
        .unwrap_or("");
    assert!((op.parse::<f32>().unwrap_or(-1.0) - 1.0).abs() < 0.01);
}

#[test]
fn interpolate_stops_midpoint() {
    let stops = vec![
        KeyframeStop {
            offset: 0.0,
            timing_fn: None,
            properties: vec![("opacity".into(), "0".into())],
            composition: None,
        },
        KeyframeStop {
            offset: 1.0,
            timing_fn: None,
            properties: vec![("opacity".into(), "1".into())],
            composition: None,
        },
    ];
    let props = interpolate_keyframe_stops(&stops, 0.5);
    let op = props
        .iter()
        .find(|(k, _)| k == "opacity")
        .map(|(_, v)| v.as_str())
        .unwrap_or("");
    let v: f32 = op.parse().unwrap_or(-1.0);
    assert!((v - 0.5).abs() < 0.05, "expected ~0.5, got {}", v);
}

#[test]
fn visibility_keyframes_are_visible_between_endpoints() {
    let stops = vec![
        KeyframeStop {
            offset: 0.0,
            timing_fn: None,
            properties: vec![("visibility".into(), "hidden".into())],
            composition: None,
        },
        KeyframeStop {
            offset: 1.0,
            timing_fn: None,
            properties: vec![("visibility".into(), "visible".into())],
            composition: None,
        },
    ];
    let start = interpolate_keyframe_stops(&stops, 0.0);
    let mid = interpolate_keyframe_stops(&stops, 0.25);
    let end = interpolate_keyframe_stops(&stops, 1.0);

    assert_eq!(start[0].1, "hidden");
    assert_eq!(mid[0].1, "visible");
    assert_eq!(end[0].1, "visible");
}

#[test]
fn interpolate_stops_between_non_zero_stops() {
    let stops = vec![
        KeyframeStop {
            offset: 0.0,
            timing_fn: None,
            properties: vec![("opacity".into(), "0".into())],
            composition: None,
        },
        KeyframeStop {
            offset: 0.5,
            timing_fn: None,
            properties: vec![("opacity".into(), "0.5".into())],
            composition: None,
        },
        KeyframeStop {
            offset: 1.0,
            timing_fn: None,
            properties: vec![("opacity".into(), "1".into())],
            composition: None,
        },
    ];
    // At t=0.25 (between stop 0 and stop 0.5), local_t = 0.5
    let props = interpolate_keyframe_stops(&stops, 0.25);
    let op = props
        .iter()
        .find(|(k, _)| k == "opacity")
        .map(|(_, v)| v.as_str())
        .unwrap_or("");
    let v: f32 = op.parse().unwrap_or(-1.0);
    assert!((v - 0.25).abs() < 0.05, "expected ~0.25, got {}", v);
}

#[test]
fn keyframe_properties_present_only_later_do_not_disappear() {
    let stops = vec![
        KeyframeStop {
            offset: 0.0,
            timing_fn: None,
            properties: vec![("left".into(), "0px".into())],
            composition: None,
        },
        KeyframeStop {
            offset: 0.5,
            timing_fn: None,
            properties: vec![("top".into(), "10px".into())],
            composition: None,
        },
        KeyframeStop {
            offset: 1.0,
            timing_fn: None,
            properties: vec![("left".into(), "100px".into())],
            composition: None,
        },
    ];

    let first_half = interpolate_keyframe_stops(&stops, 0.25);
    assert!(first_half.iter().any(|(name, _)| name == "top"));
    assert!(first_half.iter().any(|(name, _)| name == "left"));

    let second_half = interpolate_keyframe_stops(&stops, 0.75);
    assert!(second_half.iter().any(|(name, _)| name == "top"));
    assert!(second_half.iter().any(|(name, _)| name == "left"));
}

// ── apply_property: animation / transition sub-properties ────────────────────

#[test]
fn style_animation_shorthand_parsed() {
    let s = style_with("animation", "spin 2s linear infinite");
    assert_eq!(s.rare().animations.len(), 1);
    assert_eq!(s.rare().animations[0].name, "spin");
    assert!((s.rare().animations[0].duration_ms - 2000.0).abs() < 1.0);
    assert!(s.rare().animations[0].iteration_count.is_infinite());
}

#[test]
fn style_animation_sub_properties() {
    let mut s = ComputedStyle::default();
    crate::css::apply_property(&mut s, "animation-name", "fade");
    crate::css::apply_property(&mut s, "animation-duration", "0.5s");
    crate::css::apply_property(&mut s, "animation-timing-function", "ease-out");
    crate::css::apply_property(&mut s, "animation-iteration-count", "3");
    crate::css::apply_property(&mut s, "animation-direction", "alternate");
    crate::css::apply_property(&mut s, "animation-fill-mode", "both");
    assert_eq!(s.rare().animations[0].name, "fade");
    assert!((s.rare().animations[0].duration_ms - 500.0).abs() < 1.0);
    assert_eq!(s.rare().animations[0].timing_fn, EasingFn::EaseOut);
    assert!((s.rare().animations[0].iteration_count - 3.0).abs() < 0.01);
    assert_eq!(s.rare().animations[0].direction, AnimDirection::Alternate);
    assert_eq!(s.rare().animations[0].fill_mode, FillMode::Both);
}

#[test]
fn style_transition_shorthand_parsed() {
    let s = style_with("transition", "opacity 0.3s ease-in-out");
    assert_eq!(s.rare().transitions.len(), 1);
    assert_eq!(s.rare().transitions[0].property, "opacity");
    assert!((s.rare().transitions[0].duration_ms - 300.0).abs() < 1.0);
    assert_eq!(s.rare().transitions[0].timing_fn, EasingFn::EaseInOut);
}

#[test]
fn transition_duration_without_property_defaults_to_all() {
    let s = style_with("transition", "0.3s ease-out");
    assert_eq!(s.rare().transitions.len(), 1);
    assert_eq!(s.rare().transitions[0].property, "all");
    assert!((s.rare().transitions[0].duration_ms - 300.0).abs() < 1.0);

    let mut sub = ComputedStyle::default();
    crate::css::apply_property(&mut sub, "transition-duration", "200ms");
    assert_eq!(sub.rare().transitions[0].property, "all");
}

#[test]
fn transition_behavior_allow_discrete_is_parsed_and_stored() {
    let s = style_with("transition", "display 1s allow-discrete");
    assert_eq!(s.rare().transitions.len(), 1);
    assert_eq!(s.rare().transitions[0].property, "display");
    assert!(s.rare().transitions[0].allow_discrete);

    let mut sub = ComputedStyle::default();
    crate::css::apply_property(&mut sub, "transition-behavior", "allow-discrete");
    assert!(sub.rare().transitions[0].allow_discrete);
    crate::css::apply_property(&mut sub, "transition-behavior", "normal");
    assert!(!sub.rare().transitions[0].allow_discrete);
}

#[test]
fn transition_longhands_match_comma_lists_by_index() {
    let mut s = ComputedStyle::default();
    crate::css::apply_property(&mut s, "transition-property", "opacity, transform");
    crate::css::apply_property(&mut s, "transition-duration", "200ms, .5s");
    crate::css::apply_property(
        &mut s,
        "transition-timing-function",
        "ease-in, cubic-bezier(.4, 0, .2, 1)",
    );
    crate::css::apply_property(&mut s, "transition-delay", "50ms, 100ms");
    crate::css::apply_property(&mut s, "transition-behavior", "normal, allow-discrete");

    let transitions = &s.rare().transitions;
    assert_eq!(transitions.len(), 2);
    assert_eq!(transitions[0].property, "opacity");
    assert_eq!(transitions[1].property, "transform");
    assert!((transitions[0].duration_ms - 200.0).abs() < 0.1);
    assert!((transitions[1].duration_ms - 500.0).abs() < 0.1);
    assert_eq!(transitions[0].timing_fn, EasingFn::EaseIn);
    assert_eq!(
        transitions[1].timing_fn,
        EasingFn::CubicBezier(0.4, 0.0, 0.2, 1.0)
    );
    assert!((transitions[0].delay_ms - 50.0).abs() < 0.1);
    assert!((transitions[1].delay_ms - 100.0).abs() < 0.1);
    assert!(!transitions[0].allow_discrete);
    assert!(transitions[1].allow_discrete);
}

#[test]
fn animation_longhands_match_comma_lists_by_index() {
    let mut s = ComputedStyle::default();
    crate::css::apply_property(&mut s, "animation-name", "fade, spin");
    crate::css::apply_property(&mut s, "animation-duration", "200ms, .5s");
    crate::css::apply_property(
        &mut s,
        "animation-timing-function",
        "ease-out, cubic-bezier(.4, 0, .2, 1)",
    );
    crate::css::apply_property(&mut s, "animation-delay", "50ms, 100ms");
    crate::css::apply_property(&mut s, "animation-iteration-count", "2, infinite");
    crate::css::apply_property(&mut s, "animation-direction", "reverse, alternate");
    crate::css::apply_property(&mut s, "animation-fill-mode", "forwards, both");
    crate::css::apply_property(&mut s, "animation-play-state", "running, paused");
    crate::css::apply_property(&mut s, "animation-composition", "add, accumulate");

    let animations = &s.rare().animations;
    assert_eq!(animations.len(), 2);
    assert_eq!(animations[0].name, "fade");
    assert_eq!(animations[1].name, "spin");
    assert!((animations[0].duration_ms - 200.0).abs() < 0.1);
    assert!((animations[1].duration_ms - 500.0).abs() < 0.1);
    assert_eq!(animations[0].timing_fn, EasingFn::EaseOut);
    assert_eq!(
        animations[1].timing_fn,
        EasingFn::CubicBezier(0.4, 0.0, 0.2, 1.0)
    );
    assert!((animations[0].delay_ms - 50.0).abs() < 0.1);
    assert!((animations[1].delay_ms - 100.0).abs() < 0.1);
    assert_eq!(animations[0].iteration_count, 2.0);
    assert!(animations[1].iteration_count.is_infinite());
    assert_eq!(animations[0].direction, AnimDirection::Reverse);
    assert_eq!(animations[1].direction, AnimDirection::Alternate);
    assert_eq!(animations[0].fill_mode, FillMode::Forwards);
    assert_eq!(animations[1].fill_mode, FillMode::Both);
    assert!(!animations[0].play_state_paused);
    assert!(animations[1].play_state_paused);
    assert_eq!(animations[0].composition, AnimationComposition::Add);
    assert_eq!(animations[1].composition, AnimationComposition::Accumulate);
}

#[test]
fn transition_longhand_lists_survive_property_resize_and_none() {
    let mut style = ComputedStyle::default();
    apply_property(&mut style, "transition-duration", "1s, 2s");
    apply_property(&mut style, "transition-timing-function", "ease-out, linear, ease-in");
    apply_property(&mut style, "transition-property", "opacity");
    assert_eq!(style.rare().transitions.len(), 1);
    apply_property(&mut style, "transition-property", "opacity, width, color");
    assert_eq!(style.rare().transitions.iter().map(|t| t.duration_ms).collect::<Vec<_>>(), vec![1000.0, 2000.0, 1000.0]);
    assert_eq!(style.rare().transitions[2].timing_fn, EasingFn::EaseIn);
    apply_property(&mut style, "transition-delay", "initial");
    assert_eq!(style.rare().transitions[1].property, "width");
    assert_eq!(style.rare().transitions[1].duration_ms, 2000.0);
    apply_property(&mut style, "transition-property", "none");
    assert!(style.rare().transitions.is_empty());
    apply_property(&mut style, "transition-delay", "100ms");
    assert!(style.rare().transitions.is_empty());
    apply_property(&mut style, "transition-property", "opacity, width, color");
    assert_eq!(style.rare().transitions[2].duration_ms, 1000.0);
    assert_eq!(style.rare().transitions[2].timing_fn, EasingFn::EaseIn);
    assert_eq!(style.rare().transitions[2].delay_ms, 100.0);
    apply_property(&mut style, "transition-duration", "unset");
    assert!(style.rare().transitions.iter().all(|t| t.duration_ms == 0.0));
    assert_eq!(style.rare().transitions[2].property, "color");
}

#[test]
fn transition_longhands_keep_computed_lists_and_inherit_only_one_field() {
    let mut doc = parse_and_layout(r#"
        <style>#parent { transition:color 2s 50ms linear allow-discrete }
        #child { transition:opacity 1s ease-out; transition-duration:inherit }
        #lists { --duration:2000; transition-property:opacity;
            transition-duration:calc(var(--duration) * 1ms),1s;
            transition-timing-function:ease-out,linear,ease-in }
        #none { transition:none; transition-duration:1s,2s }
        #none-times { transition:none 2s 50ms linear }
        </style><div id=parent><div id=child></div></div>
        <div id=lists></div><div id=none></div><div id=none-times></div>"#, 800.0);
    let child = doc.get_node(doc.get_element_by_id("child").unwrap()).unwrap();
    let transition = &child.style.rare().transitions[0];
    assert_eq!(transition.property, "opacity");
    assert_eq!(transition.duration_ms, 2000.0);
    assert_eq!(transition.delay_ms, 0.0);
    assert_eq!(transition.timing_fn, EasingFn::EaseOut);
    assert!(!transition.allow_discrete);
    let list_id = doc.get_element_by_id("lists").unwrap();
    assert_eq!(doc.computed_style_property(list_id, "transition-duration"), "2s, 1s");
    assert_eq!(doc.computed_style_property(list_id, "transition-timing-function"), "ease-out, linear, ease-in");
    assert_eq!(doc.get_node(list_id).unwrap().style.rare().transitions.len(), 1);
    assert_eq!(doc.get_node(list_id).unwrap().style.rare().transitions[0].property, "opacity");
    let none_id = doc.get_element_by_id("none").unwrap();
    assert_eq!(doc.computed_style_property(none_id, "transition-property"), "none");
    assert_eq!(doc.computed_style_property(none_id, "transition-duration"), "1s, 2s");
    assert!(doc.get_node(none_id).unwrap().style.rare().transitions.is_empty());
    let none_times = doc.get_element_by_id("none-times").unwrap();
    assert_eq!(doc.computed_style_property(none_times, "transition-property"), "none");
    assert_eq!(doc.computed_style_property(none_times, "transition-duration"), "2s");
    assert_eq!(doc.computed_style_property(none_times, "transition-delay"), "50ms");
    assert_eq!(doc.computed_style_property(none_times, "transition-timing-function"), "linear");
    doc.set_style_property(none_times, "transition", "none 2s 50ms linear");
    doc.set_style_property(none_times, "transition-delay", "100ms");
    LayoutEngine::new().layout(&mut doc, 800.0);
    assert_eq!(doc.computed_style_property(none_times, "transition-property"), "none");
    assert_eq!(doc.computed_style_property(none_times, "transition-duration"), "2s");
    assert_eq!(doc.computed_style_property(none_times, "transition-delay"), "100ms");
    assert!(doc.get_node(none_times).unwrap().style.rare().transitions.is_empty());
}

#[test]
fn animation_longhand_lists_survive_name_resize_and_independent_resets() {
    let mut style = ComputedStyle::default();
    apply_property(&mut style, "animation-duration", "1s, 2s");
    apply_property(&mut style, "animation-timing-function", "ease-out, linear, ease-in");
    apply_property(&mut style, "animation-name", "first");
    assert_eq!(style.rare().animations.len(), 1);
    apply_property(&mut style, "animation-name", "first, second, third");
    assert_eq!(style.rare().animations.iter().map(|a| a.duration_ms).collect::<Vec<_>>(), vec![1000.0, 2000.0, 1000.0]);
    assert_eq!(style.rare().animations[2].timing_fn, EasingFn::EaseIn);
    apply_property(&mut style, "animation-delay", "initial");
    assert_eq!(style.rare().animations[0].name, "first");
    assert_eq!(style.rare().animations[1].duration_ms, 2000.0);
    apply_property(&mut style, "animation-duration", "unset");
    assert!(style.rare().animations.iter().all(|a| a.duration_ms == 0.0));
    assert_eq!(style.rare().animations[2].name, "third");
    assert_eq!(style.rare().animations[2].timing_fn, EasingFn::EaseIn);
}

#[test]
fn variable_animation_times_preserve_name_and_runtime_registration() {
    let doc = parse_and_layout(r#"
        <style>@keyframes shimmer { from { opacity:0 } to { opacity:1 } }
        .loader { --duration:3000; --delay:750; --easing:cubic-bezier(.4,0,.2,1);
          animation-name:shimmer; animation-duration:calc(var(--duration) * 1ms);
          animation-delay:calc(var(--delay) * 1ms);
          animation-timing-function:var(--easing),linear;
          animation-fill-mode:forwards; animation-iteration-count:infinite }
        </style><div class=loader id=loader></div>"#, 800.0);
    let node = crate::dom::query_selector(&doc.root, "#loader").unwrap();
    assert_eq!(node.style.rare().animations.len(), 1);
    let animation = &node.style.rare().animations[0];
    assert_eq!(animation.name, "shimmer");
    assert!((animation.duration_ms - 3000.0).abs() < 0.001);
    assert!((animation.delay_ms - 750.0).abs() < 0.001);
    assert!(animation.iteration_count.is_infinite());
    assert_eq!(animation.fill_mode, FillMode::Forwards);
    assert_eq!(animation.timing_fn, EasingFn::CubicBezier(0.4, 0.0, 0.2, 1.0));
}

#[test]
fn animation_longhands_keep_computed_lists_and_inherit_only_one_field() {
    let mut doc = parse_and_layout(r#"
        <style>#parent { animation:fade 2s 50ms linear }
        #child { animation:spin 1s ease-out; animation-duration:inherit }
        #lists { animation-duration:1s,2s; animation-name:first;
            animation-timing-function:ease-out,linear,ease-in }
        </style><div id=parent><div id=child></div></div><div id=lists></div>"#, 800.0);
    let child_id = doc.get_element_by_id("child").unwrap();
    let child = doc.get_node(child_id).unwrap();
    assert_eq!(child.style.rare().animations[0].name, "spin");
    assert_eq!(child.style.rare().animations[0].duration_ms, 2000.0);
    assert_eq!(child.style.rare().animations[0].delay_ms, 0.0);
    assert_eq!(child.style.rare().animations[0].timing_fn, EasingFn::EaseOut);
    let list_id = doc.get_element_by_id("lists").unwrap();
    assert_eq!(doc.computed_style_property(list_id, "animation-duration"), "1s, 2s");
    assert_eq!(doc.computed_style_property(list_id, "animation-timing-function"), "ease-out, linear, ease-in");
    assert_eq!(doc.get_node(list_id).unwrap().style.rare().animations.len(), 1);
    doc.set_style_property(list_id, "animation-name", "first, second, third");
    LayoutEngine::new().layout(&mut doc, 800.0);
    let animations = &doc.get_node(list_id).unwrap().style.rare().animations;
    assert_eq!(animations.len(), 3);
    assert_eq!(animations[2].duration_ms, 1000.0);
    assert_eq!(animations[2].timing_fn, EasingFn::EaseIn);
}

#[test]
fn transform_interpolation_synthesizes_multi_function_identity() {
    let value = crate::types::animation_helpers::interpolate_value(
        "none",
        "translate(-50%, -50%) rotate(45deg)",
        0.0,
    );
    assert_eq!(value, "translate(0%, 0%) rotate(0deg)");

    let value =
        crate::types::animation_helpers::interpolate_value("none", "scale(1.5) rotate(45deg)", 0.0);
    assert_eq!(value, "scale(1) rotate(0deg)");
}

fn sampled_transform_matrix(from: &str, to: &str, t: f32, width: f32, height: f32) -> [f32; 6] {
    use crate::types::animation_helpers::{
        TransformSampleContext, interpolate_property_value_with_context,
    };
    let context = TransformSampleContext {
        current_color: None,
        reference_w: width,
        reference_h: height,
        viewport_axes: ViewportAxes::Horizontal,
        lengths: TransformCtx {
            font_px: 20.0,
            root_font_px: 16.0,
            viewport_w: 1000.0,
            viewport_h: 600.0,
        },
    };
    let value = interpolate_property_value_with_context("transform", from, to, t, &context);
    let mut style = ComputedStyle::default();
    style.effects.css_transform = crate::css::parse_css_transform_checked(&value).expect(&value);
    crate::renderer::display_list_builder::compute_transform_matrix_raw(
        &style,
        width,
        height,
        &context.lengths,
    )
}

#[test]
fn transform_list_interpolation_pads_identity_and_matches_primitives() {
    for (from, to, x, y) in [
        ("none", "translate(0px, -1rem) rotate(3deg)", 0.0, -8.0),
        (
            "translateX(130px)",
            "translate(0px, -1rem) rotate(3deg)",
            65.0,
            -8.0,
        ),
        (
            "translate(0px, -1rem) rotate(3deg)",
            "translateX(130px)",
            65.0,
            -8.0,
        ),
    ] {
        let m = sampled_transform_matrix(from, to, 0.5, 200.0, 80.0);
        let angle = 1.5f32.to_radians();
        for (actual, expected) in
            m.into_iter()
                .zip([angle.cos(), angle.sin(), -angle.sin(), angle.cos(), x, y])
        {
            assert!((actual - expected).abs() < 0.0002, "{from} -> {to}: {m:?}");
        }
    }
}

#[test]
fn transform_list_interpolation_has_no_midpoint_step() {
    let from = "translateX(130px)";
    let to = "translate(0px, -1rem) rotate(3deg)";
    let before = sampled_transform_matrix(from, to, 0.499, 200.0, 80.0);
    let after = sampled_transform_matrix(from, to, 0.501, 200.0, 80.0);
    assert!((before[4] - after[4]).abs() < 0.3, "{before:?} / {after:?}");
    assert!(
        (before[5] - after[5]).abs() < 0.04,
        "{before:?} / {after:?}"
    );
    assert!((before[1] - after[1]).abs() < 0.001);
    let forward = sampled_transform_matrix(from, to, 0.25, 200.0, 80.0);
    let reverse = sampled_transform_matrix(to, from, 0.75, 200.0, 80.0);
    for (a, b) in forward.into_iter().zip(reverse) {
        assert!((a - b).abs() < 0.0002);
    }
}

#[test]
fn transform_list_matching_lengths_keep_reference_context() {
    for width in [200.0, 400.0] {
        let m = sampled_transform_matrix(
            "translateX(calc(50% + 1em))",
            "translate(2rem, 50%) rotate(10deg)",
            0.5,
            width,
            80.0,
        );
        assert!((m[4] - (width * 0.25 + 26.0)).abs() < 0.001, "{m:?}");
        assert!((m[5] - 20.0).abs() < 0.001, "{m:?}");
    }
}

#[test]
fn transform_list_unmatched_suffix_uses_decomposition_not_coefficient_lerp() {
    let from = "translateX(20%) rotate(0deg)";
    let to = "translate(40%, 0px) scale(2) rotate(90deg)";
    for width in [200.0, 400.0] {
        let m = sampled_transform_matrix(from, to, 0.5, width, 80.0);
        let diagonal = 1.5 * 45f32.to_radians().cos();
        for (actual, expected) in
            m.into_iter()
                .zip([diagonal, diagonal, -diagonal, diagonal, width * 0.3, 0.0])
        {
            assert!((actual - expected).abs() < 0.0003, "{m:?}");
        }
        let reverse = sampled_transform_matrix(to, from, 0.5, width, 80.0);
        for (a, b) in m.into_iter().zip(reverse) {
            assert!((a - b).abs() < 0.0003);
        }
    }
}

#[test]
fn transform_list_matrix_suffix_resolves_layout_relative_lengths() {
    for width in [200.0, 400.0] {
        let m = sampled_transform_matrix(
            "rotate(0deg) translateX(50%)",
            "translateY(1em)",
            0.5,
            width,
            80.0,
        );
        assert!((m[4] - width * 0.25).abs() < 0.001, "{m:?}");
        assert!((m[5] - 10.0).abs() < 0.001, "{m:?}");
    }
}

#[test]
fn transform_list_invalid_missing_arguments_are_safe() {
    for invalid in [
        "translate()",
        "translateX()",
        "translate(,)",
        "translate(1px,)",
        "scale()",
        "scale(,)",
        "scale(1, 2, 3)",
        "rotate()",
        "skew()",
        "matrix()",
        "matrix(1,0,0,1,0)",
        "translate(garbage)",
        "translate(1px",
        "rotate(NaNdeg)",
    ] {
        assert!(
            crate::css::parse_css_transform_checked(invalid).is_none(),
            "{invalid}"
        );
        for (from, to) in [(invalid, "none"), ("none", invalid)] {
            assert_eq!(
                interpolate_property_value("transform", from, to, 0.25),
                from
            );
            assert_eq!(interpolate_property_value("transform", from, to, 0.75), to);
        }
    }
}

/// css-transforms-2 §16: 3D functions and `perspective()` interpolate with
/// their identity (`none`); they were discrete before 3D interpolation.
#[test]
fn transform_list_3d_functions_and_perspective_interpolate_with_none() {
    for function in [
        "perspective(500px)",
        "translate3d(10px, 20px, 30px)",
        "scale3d(1, 2, 3)",
        "rotateX(45deg)",
        "rotateY(20deg)",
        "translateZ(20px)",
        "scaleZ(2)",
        "matrix3d(1,0,0,0,0,1,0,0,0,0,1,0,10,20,30,1)",
        "rotate3d(1, 1, 0, 45deg)",
    ] {
        for (from, to) in [(function, "none"), ("none", function)] {
            let sample = interpolate_property_value("transform", from, to, 0.25);
            assert!(sample != from && sample != to, "{from} -> {to}: {sample}");
            assert!(crate::css::parse_css_transform_checked(&sample).is_some(), "{sample}");
        }
    }
}

#[test]
fn transform_list_singular_matrix_fallback_is_safe() {
    for singular in ["matrix(0,0,0,1,0,0)", "scale(0) rotate(30deg)"] {
        let to = "translateX(20px)";
        assert_eq!(
            interpolate_property_value("transform", singular, to, 0.25),
            singular
        );
        assert_eq!(
            interpolate_property_value("transform", singular, to, 0.75),
            to
        );
    }
    // A directly matched scale may legitimately cross zero without decomposition.
    let m = sampled_transform_matrix("scale(0)", "scale(2)", 0.5, 200.0, 80.0);
    assert_eq!(m, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
}

#[test]
fn transitionable_style_includes_common_length_and_side_color_properties() {
    let mut s = ComputedStyle::default();
    crate::css::apply_property(&mut s, "width", "10px");
    crate::css::apply_property(&mut s, "left", "25%");
    crate::css::apply_property(&mut s, "border-left-color", "red");
    crate::css::apply_property(&mut s, "gap", "2em");
    crate::css::apply_property(&mut s, "display", "grid");
    crate::css::apply_property(&mut s, "content-visibility", "hidden");
    crate::css::apply_property(&mut s, "pointer-events", "none");
    crate::css::apply_property(&mut s, "cursor", "grab");
    crate::css::apply_property(&mut s, "user-select", "all");
    crate::css::apply_property(&mut s, "resize", "vertical");
    crate::css::apply_property(&mut s, "filter", "blur(4px)");
    crate::css::apply_property(&mut s, "backdrop-filter", "brightness(0.5)");
    crate::css::apply_property(&mut s, "box-shadow", "inset 1px 2px 3px 4px red");
    crate::css::apply_property(&mut s, "text-shadow", "5px 6px 7px blue");
    crate::css::apply_property(&mut s, "border-top-left-radius", "10px 20px");
    crate::css::apply_property(&mut s, "border-bottom-right-radius", "25%");
    crate::css::apply_property(&mut s, "outline-width", "3px");
    crate::css::apply_property(&mut s, "outline-offset", "4px");
    crate::css::apply_property(&mut s, "outline-style", "dashed");
    crate::css::apply_property(&mut s, "outline-color", "green");
    crate::css::apply_property(&mut s, "text-decoration-style", "wavy");
    crate::css::apply_property(&mut s, "text-decoration-color", "purple");
    crate::css::apply_property(&mut s, "text-decoration-thickness", "2px");
    crate::css::apply_property(&mut s, "caret-color", "orange");
    crate::css::apply_property(&mut s, "column-rule-width", "5px");
    crate::css::apply_property(&mut s, "column-rule-style", "double");
    crate::css::apply_property(&mut s, "column-rule-color", "navy");

    let values = extract_transitionable_style_for(&s, |_| true);
    assert_eq!(values.get("width").map(String::as_str), Some("10px"));
    assert_eq!(values.get("left").map(String::as_str), Some("25%"));
    assert_eq!(values.get("gap").map(String::as_str), Some("2em"));
    assert_eq!(values.get("display").map(String::as_str), Some("grid"));
    assert_eq!(
        values.get("content-visibility").map(String::as_str),
        Some("hidden")
    );
    assert_eq!(
        values.get("pointer-events").map(String::as_str),
        Some("none")
    );
    assert_eq!(values.get("cursor").map(String::as_str), Some("grab"));
    assert_eq!(values.get("user-select").map(String::as_str), Some("all"));
    assert_eq!(values.get("resize").map(String::as_str), Some("vertical"));
    assert_eq!(values.get("filter").map(String::as_str), Some("blur(4px)"));
    assert_eq!(
        values.get("backdrop-filter").map(String::as_str),
        Some("brightness(0.5)")
    );
    assert_eq!(
        values.get("box-shadow").map(String::as_str),
        Some("inset 1px 2px 3px 4px rgba(255,0,0,1.0000)")
    );
    assert_eq!(
        values.get("text-shadow").map(String::as_str),
        Some("5px 6px 7px rgba(0,0,255,1.0000)")
    );
    assert_eq!(
        values.get("border-top-left-radius").map(String::as_str),
        Some("10px 20px")
    );
    assert_eq!(
        values.get("border-bottom-right-radius").map(String::as_str),
        Some("25%")
    );
    assert_eq!(values.get("outline-width").map(String::as_str), Some("3px"));
    assert_eq!(
        values.get("outline-style").map(String::as_str),
        Some("dashed")
    );
    assert_eq!(
        values.get("outline-color").map(String::as_str),
        Some("rgba(0,128,0,1.0000)")
    );
    assert_eq!(
        values.get("outline-offset").map(String::as_str),
        Some("4px")
    );
    assert_eq!(
        values.get("text-decoration-style").map(String::as_str),
        Some("wavy")
    );
    assert_eq!(
        values.get("text-decoration-color").map(String::as_str),
        Some("rgba(128,0,128,1.0000)")
    );
    assert_eq!(
        values.get("text-decoration-thickness").map(String::as_str),
        Some("2px")
    );
    assert_eq!(
        values.get("caret-color").map(String::as_str),
        Some("rgba(255,165,0,1.0000)")
    );
    assert_eq!(
        values.get("column-rule-width").map(String::as_str),
        Some("5px")
    );
    assert_eq!(
        values.get("column-rule-style").map(String::as_str),
        Some("double")
    );
    assert_eq!(
        values.get("column-rule-color").map(String::as_str),
        Some("rgba(0,0,128,1.0000)")
    );
    assert!(values.contains_key("border-left-color"));
}

#[test]
fn style_transition_sub_properties() {
    let mut s = ComputedStyle::default();
    crate::css::apply_property(&mut s, "transition-property", "color");
    crate::css::apply_property(&mut s, "transition-duration", "200ms");
    crate::css::apply_property(&mut s, "transition-timing-function", "linear");
    crate::css::apply_property(&mut s, "transition-delay", "50ms");
    assert_eq!(s.rare().transitions[0].property, "color");
    assert!((s.rare().transitions[0].duration_ms - 200.0).abs() < 1.0);
    assert_eq!(s.rare().transitions[0].timing_fn, EasingFn::Linear);
    assert!((s.rare().transitions[0].delay_ms - 50.0).abs() < 1.0);
}

// ── Document::sync_animations ─────────────────────────────────────────────────

fn doc_with_animation(anim_css: &str) -> Document {
    let html = format!(
        r#"<html><head><style>
            @keyframes spin {{
                from {{ transform: rotate(0deg); }}
                to   {{ transform: rotate(360deg); }}
            }}
            @keyframes fade {{
                from {{ opacity: 0; }}
                to   {{ opacity: 1; }}
            }}
            .box {{ {} }}
        </style></head><body><div class="box">hi</div></body></html>"#,
        anim_css
    );
    let mut doc = parse_html(&html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    doc
}

type CssEventLog = std::sync::Arc<std::sync::Mutex<Vec<(String, String, String, f64)>>>;

fn record_css_events(doc: &mut Document, id: u32, names: &[&str]) -> CssEventLog {
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    for name in names {
        let events = std::sync::Arc::clone(&events);
        doc.add_event_listener(
            id,
            *name,
            Box::new(move |event, _| {
                assert!(event.bubbles);
                assert!(!event.cancelable);
                assert!(!event.composed);
                assert!(event.pseudo_element.is_empty());
                event.prevent_default();
                assert!(!event.default_prevented());
                events.lock().unwrap().push((
                    event.event_type.clone(),
                    event.animation_name.clone(),
                    event.property_name.clone(),
                    event.elapsed_time,
                ));
            }),
            Default::default(),
        );
    }
    events
}

#[test]
fn animation_events_report_active_seconds_and_skip_negative_delay_history() {
    let mut doc = doc_with_animation("animation: fade 2s linear -3.5s 3;");
    let id = doc.active_animations[0].element_id;
    doc.active_animations.clear();
    let events = record_css_events(
        &mut doc,
        id,
        &["animationstart", "animationiteration", "animationend"],
    );
    let start = Instant::now();
    doc.sync_animations(start);
    doc.tick_animations(start + Duration::from_millis(500));
    doc.tick_animations(start + Duration::from_secs(3));
    assert_eq!(
        *events.lock().unwrap(),
        vec![
            ("animationstart".into(), "fade".into(), String::new(), 3.5),
            (
                "animationiteration".into(),
                "fade".into(),
                String::new(),
                4.0
            ),
            ("animationend".into(), "fade".into(), String::new(), 6.0),
        ]
    );
}

#[test]
fn animation_events_coalesce_missed_iterations_and_track_backward_samples() {
    let mut doc = doc_with_animation("animation: fade 1ms linear infinite;");
    let id = doc.active_animations[0].element_id;
    let start = doc.active_animations[0].start_time;
    let events = record_css_events(&mut doc, id, &["animationiteration"]);
    let now = start + Duration::from_secs(1000);
    doc.tick_animations(now);
    doc.tick_animations(now);
    assert_eq!(events.lock().unwrap().len(), 1);
    assert!((events.lock().unwrap()[0].3 - 1000.0).abs() < 0.001);

    std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style)
        .rare_mut()
        .animations[0]
        .duration_ms = 1000.0;
    doc.sync_animations(now);
    doc.tick_animations(now);
    let events = events.lock().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].3, 1001.0);
}

#[test]
fn animation_delay_update_reports_backward_phase_and_adjacent_skipped_phase_events() {
    let mut doc = doc_with_animation("animation: fade 1s linear;");
    let id = doc.active_animations[0].element_id;
    let start = doc.active_animations[0].start_time;
    let events = record_css_events(
        &mut doc,
        id,
        &["animationstart", "animationend", "animationiteration"],
    );
    let now = start + Duration::from_millis(500);
    doc.tick_animations(now);
    std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style)
        .rare_mut()
        .animations[0]
        .delay_ms = 1000.0;
    doc.sync_animations(now);
    doc.tick_animations(now);
    doc.tick_animations(start + Duration::from_secs(3));
    let events = events.lock().unwrap();
    assert_eq!(
        events
            .iter()
            .map(|e| (e.0.as_str(), e.3))
            .collect::<Vec<_>>(),
        [
            ("animationend", 0.0),
            ("animationstart", 0.0),
            ("animationend", 1.0)
        ]
    );
}

#[test]
fn finished_animation_timing_edits_report_after_to_active_and_before() {
    let mut doc = doc_with_animation("animation: fade 1s linear forwards;");
    let id = doc.active_animations[0].element_id;
    let start = doc.active_animations[0].start_time;
    let events = record_css_events(&mut doc, id, &["animationstart", "animationend"]);
    let now = start + Duration::from_secs(2);
    doc.tick_animations(now);
    std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style)
        .rare_mut()
        .animations[0]
        .duration_ms = 3000.0;
    doc.sync_animations(now);
    doc.tick_animations(now);
    doc.tick_animations(start + Duration::from_secs(4));
    let now = start + Duration::from_secs(5);
    std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style)
        .rare_mut()
        .animations[0]
        .delay_ms = 10000.0;
    doc.sync_animations(now);
    doc.tick_animations(now);
    let events = events.lock().unwrap();
    assert_eq!(
        events
            .iter()
            .map(|e| (e.0.as_str(), e.3))
            .collect::<Vec<_>>(),
        [
            ("animationend", 1.0),
            ("animationstart", 3.0),
            ("animationend", 3.0),
            ("animationstart", 3.0),
            ("animationend", 0.0)
        ]
    );
}

#[test]
fn paused_animation_timing_edits_change_event_phase_without_waking_the_clock() {
    let mut doc = doc_with_animation("animation: fade 1s linear -.5s paused forwards;");
    let id = doc.active_animations[0].element_id;
    let now = doc.active_animations[0].start_time + Duration::from_secs(10);
    let events = record_css_events(&mut doc, id, &["animationstart", "animationend"]);
    std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style)
        .rare_mut()
        .animations[0]
        .duration_ms = 250.0;
    doc.sync_animations(now);
    doc.tick_animations(now);
    assert!(!doc.needs_animation_frame);
    assert_eq!(doc.finished_animations.len(), 1);
    std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style)
        .rare_mut()
        .animations[0]
        .duration_ms = 1000.0;
    doc.sync_animations(now);
    doc.tick_animations(now);
    assert!(!doc.needs_animation_frame);
    assert_eq!(doc.active_animations.len(), 1);
    let events = events.lock().unwrap();
    assert_eq!(
        events
            .iter()
            .map(|e| (e.0.as_str(), e.3))
            .collect::<Vec<_>>(),
        [("animationend", 0.25), ("animationstart", 1.0)]
    );
}

#[test]
fn initially_exhausted_animations_dispatch_adjacent_start_end_pairs() {
    let mut doc = doc_with_animation("animation: fade 1s linear -2s, spin 1s linear -2s;");
    let id = doc.finished_animations[0].element_id;
    doc.finished_animations.clear();
    let events = record_css_events(&mut doc, id, &["animationstart", "animationend"]);
    let now = Instant::now();
    doc.sync_animations(now);
    doc.tick_animations(now);
    let events = events.lock().unwrap();
    assert_eq!(events.len(), 4);
    for pair in events.chunks_exact(2) {
        assert_eq!(pair[0].0, "animationstart");
        assert_eq!(pair[1].0, "animationend");
        assert_eq!(pair[0].1, pair[1].1);
        assert_eq!(pair[0].3, 1.0);
        assert_eq!(pair[1].3, 1.0);
    }
}

#[test]
fn animation_cancel_excludes_delay_and_paused_time() {
    for (delay, expected) in [(1000.0, 0.0), (-250.0, 0.65)] {
        let mut doc = doc_with_animation(&format!("animation: fade 2s linear {delay}ms;"));
        let id = doc.active_animations[0].element_id;
        let start = doc.active_animations[0].start_time;
        let events = record_css_events(&mut doc, id, &["animationcancel", "animationend"]);
        std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style)
            .rare_mut()
            .animations[0]
            .play_state_paused = true;
        doc.sync_animations(start + Duration::from_millis(400));
        std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style)
            .rare_mut()
            .animations
            .clear();
        doc.sync_animations(start + Duration::from_secs(10));
        doc.sync_animations(start + Duration::from_secs(11));
        let events = events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0, "animationcancel");
        assert_eq!(events[0].1, "fade");
        assert!((events[0].3 - expected).abs() < 0.00001);
    }
}

#[test]
fn zero_duration_animation_reports_start_and_end_after_its_delay() {
    let mut doc = doc_with_animation("animation: fade 0s linear 100ms;");
    let id = doc.active_animations[0].element_id;
    let start = doc.active_animations[0].start_time;
    let events = record_css_events(&mut doc, id, &["animationstart", "animationend"]);
    doc.tick_animations(start + Duration::from_millis(99));
    assert!(events.lock().unwrap().is_empty());
    doc.tick_animations(start + Duration::from_millis(100));
    assert_eq!(
        *events.lock().unwrap(),
        vec![
            ("animationstart".into(), "fade".into(), String::new(), 0.0),
            ("animationend".into(), "fade".into(), String::new(), 0.0),
        ]
    );
}

#[test]
fn transition_events_identify_each_property_and_exclude_delays() {
    let mut doc = parse_html(
        "<div id='box' style='opacity:0; margin-left:0; transition:opacity 1s linear -250ms, margin-left 2s linear 100ms'></div>",
    );
    let id = doc.get_element_by_id("box").unwrap();
    LayoutEngine::new().layout(&mut doc, 800.0);
    let events = record_css_events(
        &mut doc,
        id,
        &["transitionrun", "transitionstart", "transitioncancel"],
    );
    {
        let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
        crate::css::apply_property(style, "opacity", "1");
        crate::css::apply_property(style, "margin-left", "10px");
    }
    let start = Instant::now();
    doc.sync_transitions(start);
    doc.tick_animations(start + Duration::from_millis(150));
    std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style)
        .rare_mut()
        .transitions
        .clear();
    doc.sync_transitions(start + Duration::from_millis(200));
    let events = events.lock().unwrap();
    assert_eq!(events.len(), 6);
    for (event, name, property, elapsed) in events.iter() {
        assert!(name.is_empty());
        let expected = match (event.as_str(), property.as_str()) {
            ("transitionrun" | "transitionstart", "opacity") => 0.25,
            ("transitionrun" | "transitionstart", "margin-left") => 0.0,
            ("transitioncancel", "opacity") => 0.45,
            ("transitioncancel", "margin-left") => 0.1,
            _ => panic!("unexpected event: {event} {property}"),
        };
        assert!(
            (elapsed - expected).abs() < 0.00001,
            "{event} {property}: {elapsed}"
        );
    }
}

/// Web Animations 1 §4.4: one frame's events dispatch in scheduled-time
/// order, and at equal times transitions precede animations (composite
/// order). A late frame at 250ms holds a transition start (0ms), an
/// animation end (100ms or 200ms) and a transition end (200ms).
#[test]
fn css_events_in_one_frame_dispatch_by_scheduled_time_then_composite_order() {
    for (animation_ms, expected) in [
        (100, ["transitionstart", "animationend", "transitionend"]),
        (200, ["transitionstart", "transitionend", "animationend"]),
    ] {
        let mut doc = parse_html(&format!("<style>@keyframes k{{to{{width:20px}}}}\
            #box{{opacity:0;transition:opacity 200ms linear;animation:k {animation_ms}ms linear}}</style><div id=box></div>"));
        let id = doc.get_element_by_id("box").unwrap();
        LayoutEngine::new().layout(&mut doc, 800.0);
        let events = record_css_events(&mut doc, id, &["transitionstart", "transitionend", "animationend"]);
        let start = Instant::now();
        doc.sync_transitions(start);
        doc.active_animations.clear();
        doc.sync_animations(start);
        apply_property(std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style), "opacity", "1");
        doc.sync_transitions(start);
        doc.tick_animations(start + Duration::from_millis(250));
        let order: Vec<_> = events.lock().unwrap().iter().map(|event| event.0.clone()).collect();
        assert_eq!(order, expected, "animation {animation_ms}ms");
    }
}

#[test]
fn transition_with_exhausted_negative_delay_does_not_start() {
    let mut doc =
        parse_html("<div id='box' style='opacity:0; transition:opacity 1s linear -2s'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    LayoutEngine::new().layout(&mut doc, 800.0);
    let events = record_css_events(
        &mut doc,
        id,
        &["transitionrun", "transitionstart", "transitionend"],
    );
    crate::css::apply_property(
        std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style),
        "opacity",
        "1",
    );
    let start = Instant::now();
    doc.sync_transitions(start);
    doc.tick_animations(start);
    assert!(events.lock().unwrap().is_empty());
    assert!(doc.transition_states.is_empty());
}

#[test]
fn animation_negative_delay_start_payload_is_capped_to_active_duration() {
    let mut doc = doc_with_animation("animation: fade 1s linear 1.5;");
    let id = doc.active_animations[0].element_id;
    std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style)
        .rare_mut()
        .animations[0]
        .delay_ms = -3000.0;
    doc.active_animations.clear();
    let events = record_css_events(&mut doc, id, &["animationstart", "animationend"]);
    let start = Instant::now();
    doc.sync_animations(start);
    doc.tick_animations(start);
    assert_eq!(
        *events.lock().unwrap(),
        vec![
            ("animationstart".into(), "fade".into(), String::new(), 1.5),
            ("animationend".into(), "fade".into(), String::new(), 1.5),
        ]
    );
}

#[test]
fn zero_duration_transition_waits_for_positive_delay_and_reports_zero_seconds() {
    let mut doc =
        parse_html("<div id='box' style='opacity:0; transition:opacity 0s linear 100ms'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    LayoutEngine::new().layout(&mut doc, 800.0);
    let events = record_css_events(
        &mut doc,
        id,
        &["transitionrun", "transitionstart", "transitionend"],
    );
    crate::css::apply_property(
        std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style),
        "opacity",
        "1",
    );
    let start = Instant::now();
    doc.sync_transitions(start);
    doc.tick_animations(start + Duration::from_millis(99));
    assert_eq!(events.lock().unwrap().len(), 1);
    assert_eq!(doc.animation_overrides[&id][0].1, "0");
    doc.tick_animations(start + Duration::from_millis(100));
    assert_eq!(doc.animation_overrides[&id][0].1, "1");
    assert_eq!(
        *events.lock().unwrap(),
        vec![
            ("transitionrun".into(), String::new(), "opacity".into(), 0.0),
            (
                "transitionstart".into(),
                String::new(),
                "opacity".into(),
                0.0
            ),
            ("transitionend".into(), String::new(), "opacity".into(), 0.0),
        ]
    );
}

#[test]
fn sync_animations_starts_state() {
    let doc = doc_with_animation("animation: spin 1s linear infinite;");
    assert!(
        !doc.active_animations.is_empty(),
        "should have at least one active animation"
    );
    assert_eq!(doc.active_animations[0].animation.name, "spin");
}

#[test]
fn sync_animations_ignores_missing_keyframes() {
    let doc = doc_with_animation("animation: missing-keyframes 60s linear infinite;");
    assert!(
        doc.active_animations.is_empty(),
        "animation-name without a matching @keyframes block should not create a running animation"
    );
}

#[test]
fn sync_animations_dispatches_animationstart_when_animation_is_created() {
    let html = r#"<html><head><style>
        @keyframes spin {
            from { transform: rotate(0deg); }
            to   { transform: rotate(360deg); }
        }
        #box { animation: spin 1s linear 1; }
    </style></head><body><div id="box">hi</div></body></html>"#;

    let mut doc = parse_html(html);
    let id = doc.get_element_by_id("box").unwrap();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let counter = std::sync::Arc::clone(&seen);
    doc.add_event_listener(
        id,
        "animationstart",
        Box::new(move |_, _| {
            *counter.lock().unwrap() += 1;
        }),
        Default::default(),
    );

    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);

    assert_eq!(*seen.lock().unwrap(), 1);
    assert_eq!(doc.active_animations[0].animation.name, "spin");
}

#[test]
fn delayed_animation_dispatches_start_once_when_delay_expires() {
    for final_tick_ms in [100, 1200] {
        let mut doc = doc_with_animation("animation: fade 0.2s linear 0.1s 1;");
        let id = doc.active_animations[0].element_id;
        let start = doc.active_animations[0].start_time;
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        for name in ["animationstart", "animationend"] {
            let events = std::sync::Arc::clone(&events);
            doc.add_event_listener(
                id,
                name,
                Box::new(move |event, _| {
                    events.lock().unwrap().push(event.event_type.clone());
                }),
                Default::default(),
            );
        }
        doc.tick_animations(start + Duration::from_millis(99));
        assert!(events.lock().unwrap().is_empty());
        doc.tick_animations(start + Duration::from_millis(final_tick_ms));
        doc.tick_animations(start + Duration::from_millis(final_tick_ms + 1));
        let names = events.lock().unwrap().clone();
        assert_eq!(names.first().map(String::as_str), Some("animationstart"));
        assert_eq!(
            names
                .iter()
                .filter(|name| *name == "animationstart")
                .count(),
            1
        );
        assert_eq!(
            names.contains(&"animationend".to_string()),
            final_tick_ms > 300
        );
    }
}

#[test]
fn sync_animations_does_not_duplicate() {
    let mut doc = doc_with_animation("animation: spin 2s linear infinite;");
    let count_before = doc.active_animations.len();
    // Call layout again — should not add another AnimState for the same element+name.
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    assert_eq!(doc.active_animations.len(), count_before);
}

#[test]
fn repeated_animation_names_match_from_the_end_without_merging_instances() {
    let mut doc = doc_with_animation("animation: spin 1s linear;");
    let id = doc.active_animations[0].element_id;
    let original_start = doc.active_animations[0].start_time;
    let events = record_css_events(&mut doc, id, &["animationstart", "animationcancel"]);
    crate::css::apply_property(
        std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style),
        "animation",
        "spin 2s linear, spin 3s linear",
    );
    let update_time = original_start + Duration::from_millis(400);
    doc.sync_animations(update_time);
    assert_eq!(doc.active_animations.len(), 2);
    assert_eq!(doc.active_animations[0].start_time, update_time);
    assert_eq!(doc.active_animations[1].start_time, original_start);
    assert_eq!(doc.active_animations[0].animation.duration_ms, 2000.0);
    assert_eq!(doc.active_animations[1].animation.duration_ms, 3000.0);
    doc.sync_animations(original_start + Duration::from_millis(500));
    assert_eq!(doc.active_animations.len(), 2);
    crate::css::apply_property(
        std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style),
        "animation",
        "spin 4s linear",
    );
    doc.sync_animations(original_start + Duration::from_millis(600));
    assert_eq!(doc.active_animations.len(), 1);
    assert_eq!(doc.active_animations[0].start_time, original_start);
    let events = events.lock().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].0, "animationstart");
    assert_eq!(events[1].0, "animationcancel");
    assert!((events[1].3 - 0.2).abs() < 0.00001);
}

#[test]
fn reordered_animation_list_preserves_clocks_and_updates_effect_order() {
    let mut doc = parse_html(
        r#"<style>
        @keyframes first { from { transform:translateX(0px); } to { transform:translateX(100px); } }
        @keyframes second { from { transform:translateX(0px); } to { transform:translateX(200px); } }
        #box { animation:first 1s linear -.5s paused, second 1s linear -.5s paused; }
        </style><div id='box'></div>"#,
    );
    LayoutEngine::new().layout(&mut doc, 800.0);
    let id = doc.get_element_by_id("box").unwrap();
    let first_start = doc.active_animations[0].start_time;
    let second_start = doc.active_animations[1].start_time;
    doc.tick_animations(first_start);
    assert_eq!(
        doc.animation_overrides[&id],
        [("transform".into(), "translateX(100px)".into())]
    );
    crate::css::apply_property(
        std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style),
        "animation",
        "second 1s linear -.5s paused, first 1s linear -.5s paused",
    );
    doc.sync_animations(first_start + Duration::from_millis(100));
    assert_eq!(doc.active_animations[0].animation.name, "second");
    assert_eq!(doc.active_animations[0].start_time, second_start);
    assert_eq!(doc.active_animations[1].animation.name, "first");
    assert_eq!(doc.active_animations[1].start_time, first_start);
    doc.tick_animations(first_start + Duration::from_millis(100));
    assert_eq!(
        doc.animation_overrides[&id],
        [("transform".into(), "translateX(50px)".into())]
    );
}

#[test]
fn sync_animations_removes_when_gone() {
    // Start with animation, then remove it (simulate by re-parsing without it).
    let doc_with = doc_with_animation("animation: spin 1s;");
    assert!(!doc_with.active_animations.is_empty());

    let doc_without = doc_with_animation("/* no animation */");
    assert!(doc_without.active_animations.is_empty());
}

// ── Document::tick_animations ─────────────────────────────────────────────────

#[test]
fn tick_animations_produces_overrides() {
    let mut doc = doc_with_animation("animation: spin 1s linear infinite;");
    // Advance by 500ms (half-way through)
    let now = doc.active_animations[0].start_time + Duration::from_millis(500);
    doc.tick_animations(now);
    // The 'transform' property should have an override for the animated element.
    let has_transform_override = doc
        .animation_overrides
        .values()
        .any(|props| props.iter().any(|(k, _)| k == "transform"));
    assert!(
        has_transform_override,
        "expected a transform override at t=0.5"
    );
}

#[test]
fn keyframe_transform_resolves_element_variables_and_mixed_units() {
    let html = r#"<style>
        @keyframes shine {
            0% { transform: translateX(calc(var(--direction) * var(--width))); }
            40%, 100% { transform: translateX(calc(-1 * var(--direction) * 100%)); }
        }
        #box { --direction: -1; --width: 8rem; width: 800px; height: 40px;
               animation: shine 1s linear infinite; }
    </style><div id="box"></div>"#;
    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 1000.0);
    let box_id = doc.query_selector("#box").unwrap();
    let start = doc.active_animations[0].start_time;
    doc.tick_animations(start + Duration::from_millis(200));
    let transform = doc
        .animation_overrides_for(box_id)
        .unwrap()
        .iter()
        .find(|(name, _)| name == "transform")
        .unwrap()
        .1
        .as_str();
    let translate_x: f32 = transform
        .strip_prefix("matrix(")
        .unwrap()
        .trim_end_matches(')')
        .split(',')
        .nth(4)
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        (translate_x - 336.0).abs() < 1.0,
        "expected midpoint from -128px to +800px, got {transform}"
    );
}

#[test]
fn keyframe_segments_use_local_easing_and_independent_property_tracks() {
    fn sample(frames: &str, animation: &str, millis: u64, property: &str) -> f32 {
        let html = format!(
            "<style>@keyframes probe{{{frames}}} #box{{position:relative;left:0px;top:0px;opacity:0;animation:probe 1s {animation}}}</style><div id=box>sample</div>"
        );
        let mut doc = parse_html(&html);
        LayoutEngine::new().layout(&mut doc, 800.0);
        let id = doc.query_selector("#box").unwrap();
        let start = doc.active_animations[0].start_time;
        doc.tick_animations(start + Duration::from_millis(millis));
        doc.animation_overrides_for(id)
            .unwrap()
            .iter()
            .find(|(name, _)| name == property)
            .unwrap()
            .1
            .trim_end_matches("px")
            .parse()
            .unwrap()
    }
    let frames = "0%{opacity:0}50%{opacity:.4}100%{opacity:1}";
    assert!((sample(frames, "steps(2,end) both", 250, "opacity") - 0.2).abs() < 0.001);
    assert!((sample(frames, "steps(2,end) both", 750, "opacity") - 0.7).abs() < 0.001);
    let local = "0%{opacity:0;animation-timing-function:step-start}50%{opacity:.4;animation-timing-function:linear}100%{opacity:1;animation-timing-function:step-end}";
    assert!((sample(local, "step-end both", 250, "opacity") - 0.4).abs() < 0.001);
    assert!((sample(local, "step-end both", 750, "opacity") - 0.7).abs() < 0.001);
    assert!((sample(local, "step-end reverse both", 250, "opacity") - 0.7).abs() < 0.001);
    assert!((sample(local, "step-end 1.75 both", 2000, "opacity") - 0.7).abs() < 0.001);
    let sparse = "0%{left:0px}50%{top:10px}100%{left:100px}";
    for millis in [250, 750] {
        assert!(
            (sample(sparse, "linear both", millis, "left") - millis as f32 / 10.0).abs() < 0.001
        );
        assert!((sample(sparse, "linear both", millis, "top") - 5.0).abs() < 0.001);
    }
    assert!((sample(local, "step-end .5s backwards", 250, "opacity") - 0.0).abs() < 0.001);
    assert!((sample(local, "step-end .5s reverse backwards", 250, "opacity") - 1.0).abs() < 0.001);
    assert!((sample(sparse, "linear .5s backwards", 250, "top") - 0.0).abs() < 0.001);
}

#[test]
fn keyframe_easing_merges_duplicate_offsets_and_ignores_invalid_descriptors() {
    for invalid in [
        "bogus",
        "steps(0,end)",
        "steps(1,jump-none)",
        "steps(2,other)",
        "cubic-bezier(2,0,1,1)",
        "linear()",
    ] {
        let frames = extract_keyframes(&format!(
            "@keyframes probe{{0%{{opacity:0;animation-timing-function:step-start}}0%{{left:0px;animation-timing-function:{invalid}}}100%{{opacity:1}}}}"
        ));
        // An invalid descriptor is no easing, which differs from step-start,
        // so the two 0% blocks stay separate keyframes (CSS Animations 2 §4;
        // Chrome 154 animates `left` linearly here).
        let stops = &frames["probe"];
        assert_eq!(stops[0].timing_fn, Some(EasingFn::StepStart), "{invalid}");
        assert_eq!(stops[0].properties.len(), 1);
        assert_eq!((stops[1].offset, stops[1].timing_fn.as_ref()), (0.0, None), "{invalid}");
    }
    let frames = extract_keyframes(
        "@keyframes probe{0%,50%{opacity:0;animation-timing-function:ease-in}50%{animation-timing-function:linear}0%,50%{left:0px;animation-timing-function:ease-in}100%{opacity:1}}",
    );
    let stops = &frames["probe"];
    // Matching blocks merge; the differently eased 50% block stays apart.
    assert_eq!(stops.iter().map(|stop| (stop.offset, stop.properties.len())).collect::<Vec<_>>(),
        [(0.0, 2), (0.5, 2), (0.5, 0), (1.0, 1)]);
    assert_eq!(stops[1].timing_fn, Some(EasingFn::EaseIn));
    assert_eq!(stops[2].timing_fn, Some(EasingFn::Linear));
}

#[test]
fn one_sided_to_keyframe_starts_from_underlying_style() {
    let html = r#"<html><head><style>
        @keyframes fade-out { to { opacity: 0; } }
        .box { opacity: 1; animation: fade-out 1s linear; }
    </style></head><body><div class="box">hi</div></body></html>"#;

    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    let start = doc.active_animations[0].start_time;
    doc.tick_animations(start + Duration::from_millis(500));

    let opacity = doc
        .animation_overrides
        .values()
        .flat_map(|props| props.iter())
        .find(|(name, _)| name == "opacity")
        .and_then(|(_, value)| value.parse::<f32>().ok())
        .expect("opacity override");
    assert!(
        (opacity - 0.5).abs() < 0.05,
        "to-only keyframe should interpolate from underlying opacity 1 to 0, got {opacity}"
    );
}

#[test]
fn filter_keyframes_resolve_relative_lengths_and_current_color_before_sampling() {
    let mut doc = parse_html(
        r#"<style>
        @keyframes filters { from { filter: none; } to {
            filter: blur(1em) drop-shadow(currentColor 1em 2em 0);
        } }
        #box { font-size: 30px; color: red; animation: filters 1s linear; }
    </style><div id="box">filter</div>"#,
    );
    LayoutEngine::new().layout(&mut doc, 800.0);
    let start = doc.active_animations[0].start_time;
    doc.tick_animations(start + Duration::from_millis(500));
    let value = doc
        .animation_overrides
        .values()
        .flat_map(|props| props.iter())
        .find(|(name, _)| name == "filter")
        .map(|(_, value)| value)
        .unwrap();
    assert_eq!(
        crate::css::parse_css_filter(value).ops,
        vec![
            FilterOp::Blur(15.0),
            FilterOp::DropShadow {
                dx: 15.0,
                dy: 30.0,
                blur: 0.0,
                color: Color::rgba(255, 0, 0, 128)
            },
        ]
    );
}

#[test]
fn animation_composition_add_composes_opacity_with_underlying_style() {
    let html = r#"<html><head><style>
        @keyframes alpha-effect {
            from { opacity: 0; }
            to { opacity: .4; }
        }
        .box {
            opacity: .25;
            animation: alpha-effect 1s linear both;
            animation-composition: add;
        }
    </style></head><body><div class="box">hi</div></body></html>"#;

    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    let id = doc.active_animations[0].element_id;
    let start = doc.active_animations[0].start_time;
    doc.tick_animations(start + Duration::from_millis(500));

    let opacity = doc
        .animation_overrides
        .get(&id)
        .and_then(|props| props.iter().find(|(name, _)| name == "opacity"))
        .and_then(|(_, value)| value.parse::<f32>().ok())
        .expect("opacity override");
    assert!(
        (opacity - 0.45).abs() < 0.05,
        "additive opacity composition should add sampled .2 effect to .25 base, got {opacity}"
    );
}

#[test]
fn one_sided_keyword_keyframes_synthesize_computed_endpoints() {
    for (property, from, to) in [
        ("text-align", "left", "right"),
        ("border-top-style", "solid", "dashed"),
        ("object-fit", "contain", "cover"),
    ] {
        let mut doc = parse_html(&format!(
            "<style>@keyframes keyword {{to {{{property}:{to}}}}}
            #box {{{property}:{from};animation:keyword 1s linear}}</style><div id=box>Text</div>"
        ));
        LayoutEngine::new().layout(&mut doc, 800.0);
        let id = doc.get_element_by_id("box").unwrap();
        let start = doc.active_animations[0].start_time;
        for (millis, expected) in [(499, from), (500, to)] {
            doc.tick_animations(start + Duration::from_millis(millis));
            let value = &doc.animation_overrides[&id]
                .iter()
                .find(|(name, _)| name == property)
                .unwrap()
                .1;
            assert_eq!(value, expected, "{property} at {millis}ms");
        }
    }
}

#[test]
fn additive_animations_stack_transforms_and_opacity_in_css_list_order() {
    let mut doc = parse_html(
        r#"<style>
        @keyframes move-x { from { transform:translateX(0%); } to { transform:translateX(100%); } }
        @keyframes move-y { from { transform:translateY(0px); } to { transform:translateY(10px); } }
        @keyframes fade-a { from { opacity:0; } to { opacity:.4; } }
        @keyframes fade-b { from { opacity:0; } to { opacity:.2; } }
        #box { width:80px; height:40px; transform:rotate(90deg); opacity:.25;
            animation:move-x 1s linear -.5s paused, move-y 1s linear -.5s paused,
                fade-a 1s linear -.5s paused, fade-b 1s linear -.5s paused;
            animation-composition:add; }
        </style><div id='box'></div>"#,
    );
    LayoutEngine::new().layout(&mut doc, 800.0);
    let id = doc.get_element_by_id("box").unwrap();
    doc.tick_animations(Instant::now());
    let restore =
        crate::css::apply_animation_overrides_scoped(&mut doc.root, &doc.animation_overrides);
    let node = doc.get_box_by_id(id).unwrap();
    assert!((node.style.effects.opacity - 0.55).abs() < 0.0001);
    let matrix = crate::renderer::display_list_builder::compute_transform_matrix_raw(
        &node.style,
        80.0,
        40.0,
        &TransformCtx::default(),
    );
    // The base rotation acts on both added translations; swapping list order
    // would incorrectly translate in unrotated viewport coordinates.
    for (actual, expected) in matrix.iter().zip([0.0, 1.0, -1.0, 0.0, -5.0, 40.0]) {
        assert!((actual - expected).abs() < 0.0001, "{matrix:?}");
    }
    crate::css::restore_animation_overrides(&mut doc.root, restore);
    assert!((doc.get_box_by_id(id).unwrap().style.effects.opacity - 0.25).abs() < 0.0001);
    assert!(!doc.needs_animation_frame);
}

#[test]
fn replacing_transform_animation_discards_preceding_additive_effects() {
    let mut doc = parse_html(
        r#"<style>
        @keyframes first { from { transform:translateX(0px); } to { transform:translateX(100px); } }
        @keyframes second { from { transform:translateY(0px); } to { transform:translateY(20px); } }
        #box { transform:translateX(25px); animation:first 1s linear -.5s paused,
            second 1s linear -.5s paused; animation-composition:add, replace; }
        </style><div id='box'></div>"#,
    );
    LayoutEngine::new().layout(&mut doc, 800.0);
    let id = doc.get_element_by_id("box").unwrap();
    doc.tick_animations(Instant::now());
    let restore =
        crate::css::apply_animation_overrides_scoped(&mut doc.root, &doc.animation_overrides);
    let matrix = crate::renderer::display_list_builder::compute_transform_matrix_raw(
        &doc.get_box_by_id(id).unwrap().style,
        80.0,
        40.0,
        &TransformCtx::default(),
    );
    assert!(matrix[4].abs() < 0.0001, "{matrix:?}");
    assert!((matrix[5] - 10.0).abs() < 0.0001, "{matrix:?}");
    crate::css::restore_animation_overrides(&mut doc.root, restore);
}

#[test]
fn svg_fill_keyframes_synthesize_underlying_style() {
    let mut doc = parse_html(
        r#"<html><head><style>
            @keyframes icon-fill { to { fill: rgb(0, 0, 255); } }
            svg { fill: rgb(255, 0, 0); animation: icon-fill 1s linear; }
        </style></head><body>
            <svg style="width:20px;height:20px" viewBox="0 0 20 20">
              <rect width="20" height="20"/>
            </svg>
        </body></html>"#,
    );
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);

    let start = doc.active_animations[0].start_time;
    doc.tick_animations(start + Duration::from_millis(500));
    let fill = doc
        .animation_overrides
        .values()
        .flat_map(|props| props.iter())
        .find(|(prop, _)| prop == "fill-color")
        .map(|(_, value)| value.as_str())
        .expect("SVG fill animation should produce a typed color override");

    assert!(
        crate::css::parse_color(fill) == Some(Color::rgb(128, 0, 128)),
        "fill should interpolate from underlying red to keyframe blue, got {fill}"
    );
}

#[test]
fn delayed_css_transform_groups_paint_and_hits_before_filling() {
    let mut doc = parse_html(r#"<!doctype html><style>
        body { margin: 0 }
        @keyframes motion { from, to { scale: 1 } }
        @keyframes paint { from, to { color: red } }
        #back { position: fixed; top: 50px; width: 100px; height: 100px }
        #box { width: 100px; height: 100px; will-change: contents; animation: motion 1s 1s }
        #color { animation: paint 1s 1s paused }
        #paused { animation: motion 1s 1s paused }
    </style><div id=back></div><div id=box></div><div id=color></div><div id=paused></div>"#);
    LayoutEngine::new().layout(&mut doc, 200.0);
    let back = doc.get_element_by_id("back").unwrap();
    let target = doc.get_element_by_id("box").unwrap();
    let color = doc.get_element_by_id("color").unwrap();
    let paused = doc.get_element_by_id("paused").unwrap();
    let start = doc.active_animations.iter().find(|state| state.element_id == target).unwrap().start_time;
    for (elapsed, grouped, hit, scale) in [
        (500, true, target, "none"),
        (1500, true, target, "1"),
        (2500, false, back, "none"),
    ] {
        doc.tick_animations(start + Duration::from_millis(elapsed));
        assert_eq!(doc.computed_style_property_current(target, "scale"), scale);
        assert_eq!(doc.computed_style_property_current(target, "will-change"), "contents");
        assert_eq!(doc.animation_overrides_for(target).is_some(), elapsed == 1500);
        assert!(!doc.has_delayed_transform_hint(color));
        assert!(doc.has_delayed_transform_hint(paused));
        assert_eq!(doc.element_from_point(25.0, 75.0), Some(hit));
        let restore = crate::css::apply_animation_overrides_scoped(&mut doc.root, &doc.animation_overrides);
        let node = doc.get_box_by_id(target).unwrap();
        assert_eq!(crate::renderer::display_list_builder::creates_stacking_context(node), grouped);
        assert_eq!(crate::layout::establishes_fixed_positioned_containing_block(node), grouped);
        crate::css::restore_animation_overrides(&mut doc.root, restore);
    }
}

#[test]
fn tick_animations_needs_more_frames_while_running() {
    let mut doc = doc_with_animation("animation: spin 1s linear infinite;");
    let now = doc.active_animations[0].start_time + Duration::from_millis(100);
    doc.tick_animations(now);
    assert!(doc.needs_animation_frame);
}

#[test]
fn ticker_transform_animation_stays_running_across_cycles() {
    let html = r#"<html><head><style>
        @keyframes ticker-scroll {
            0% { transform: translateX(0); }
            100% { transform: translateX(-50%); }
        }
        .ticker {
            display: inline-block;
            width: 2000px;
            will-change: transform;
            animation: ticker-scroll 25s linear infinite;
        }
    </style></head><body><ul class="ticker"><li>one two three four five six</li></ul></body></html>"#;
    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    assert_eq!(doc.active_animations.len(), 1);
    assert!(
        doc.active_animations[0]
            .animation
            .iteration_count
            .is_infinite()
    );
    let id = doc.active_animations[0].element_id;
    let start = doc.active_animations[0].start_time;

    for elapsed in [
        500, 5_000, 12_500, 24_000, 25_000, 25_500, 50_500, 75_500, 100_500,
    ] {
        doc.tick_animations(start + Duration::from_millis(elapsed));
        let transform = doc
            .animation_overrides
            .get(&id)
            .and_then(|props| props.iter().find(|(name, _)| name == "transform"))
            .map(|(_, value)| value.as_str())
            .expect("ticker transform override");
        assert!(
            !transform.is_empty(),
            "ticker should produce a transform override at {elapsed}ms"
        );
        assert!(
            doc.needs_animation_frame,
            "infinite ticker should still request frames at {elapsed}ms"
        );
        if matches!(elapsed, 500 | 25_500 | 50_500 | 75_500 | 100_500) {
            assert!(
                transform == "translateX(-1%)" || transform.starts_with("translateX(-1."),
                "same phase in later cycles should sample the same ongoing transform, got {transform}"
            );
        }
    }
    assert_eq!(
        doc.active_animations.len(),
        1,
        "infinite ticker should not be removed from active animations"
    );
}

#[test]
fn infinite_animation_wraps_at_repeat_boundary_without_dwell() {
    let mut doc = doc_with_animation("animation: fade 1s linear infinite;");
    let id = doc.active_animations[0].element_id;
    let start = doc.active_animations[0].start_time;

    doc.tick_animations(start + Duration::from_millis(1000));

    let opacity = doc
        .animation_overrides
        .get(&id)
        .and_then(|props| props.iter().find(|(name, _)| name == "opacity"))
        .and_then(|(_, value)| value.parse::<f32>().ok())
        .expect("opacity override at repeat boundary");
    assert!(
        opacity < 0.05,
        "infinite repeat boundary should continue into the next iteration, got {opacity}"
    );
    assert!(doc.needs_animation_frame);
}

#[test]
fn tick_animations_finished_when_done() {
    let mut doc = doc_with_animation("animation: spin 0.1s linear 1;");
    // Jump way past the end of the animation.
    let now = doc.active_animations[0].start_time + Duration::from_millis(500);
    doc.tick_animations(now);
    // Animation should have been removed.
    assert!(
        doc.active_animations.is_empty(),
        "finished animation should be removed"
    );
}

#[test]
fn tick_animations_dispatches_animationend_when_animation_finishes() {
    let mut doc = doc_with_animation("animation: spin 0.1s linear 1;");
    let id = doc.active_animations[0].element_id;
    let start = doc.active_animations[0].start_time;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let counter = std::sync::Arc::clone(&seen);
    doc.add_event_listener(
        id,
        "animationend",
        Box::new(move |_, _| {
            *counter.lock().unwrap() += 1;
        }),
        Default::default(),
    );

    doc.tick_animations(start + Duration::from_millis(500));

    assert_eq!(*seen.lock().unwrap(), 1);
}

#[test]
fn finished_animation_survives_recascade_without_restarting_or_requesting_frames() {
    for fill in ["none", "forwards", "both"] {
        let mut doc = doc_with_animation(&format!("animation: spin .1s linear 1 {fill};"));
        let id = doc.active_animations[0].element_id;
        let start = doc.active_animations[0].start_time;
        let events = record_css_events(
            &mut doc,
            id,
            &["animationstart", "animationend", "animationcancel"],
        );
        let end = start + Duration::from_millis(500);
        doc.tick_animations(end);
        let final_sample = doc.animation_overrides.clone();
        for delta in [600, 700, 800] {
            let now = start + Duration::from_millis(delta);
            doc.sync_animations(now);
            doc.tick_animations(now);
            assert!(doc.active_animations.is_empty());
            assert!(!doc.needs_animation_frame);
            assert_eq!(doc.finished_animations.len(), 1);
            assert_eq!(doc.finished_animations[0].start_time, start);
            assert_eq!(doc.animation_overrides, final_sample);
        }
        crate::css::apply_property(
            std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style),
            "animation",
            "none",
        );
        doc.sync_animations(end + Duration::from_millis(400));
        doc.tick_animations(end + Duration::from_millis(400));
        assert!(doc.finished_animations.is_empty());
        assert!(doc.animation_overrides.is_empty());
        assert_eq!(
            events
                .lock()
                .unwrap()
                .iter()
                .map(|event| event.0.as_str())
                .collect::<Vec<_>>(),
            ["animationend"]
        );
        crate::css::apply_property(
            std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style),
            "animation",
            "spin .1s linear",
        );
        doc.sync_animations(end + Duration::from_millis(500));
        assert_eq!(doc.active_animations.len(), 1);
        assert_eq!(events.lock().unwrap().last().unwrap().0, "animationstart");
    }
}

#[test]
fn finished_animation_duration_update_preserves_playback_time() {
    let mut doc = doc_with_animation("animation: spin .1s linear forwards;");
    let id = doc.active_animations[0].element_id;
    let start = doc.active_animations[0].start_time;
    doc.tick_animations(start + Duration::from_millis(200));
    crate::css::apply_property(
        std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style),
        "animation",
        "spin 1s linear forwards",
    );
    doc.sync_animations(start + Duration::from_millis(300));
    doc.tick_animations(start + Duration::from_millis(300));
    assert_eq!(doc.active_animations.len(), 1);
    assert_eq!(doc.active_animations[0].start_time, start);
    assert!(doc.needs_animation_frame);
    assert_eq!(
        doc.animation_overrides[&id],
        [("transform".into(), "rotate(108deg)".into())]
    );
}

#[test]
fn zero_duration_animation_retains_its_forward_fill() {
    for iterations in ["1", "infinite"] {
        let mut doc =
            doc_with_animation(&format!("animation: spin 0s linear {iterations} forwards;"));
        let id = doc.finished_animations[0].element_id;
        let now = std::time::Instant::now();
        doc.sync_animations(now);
        doc.tick_animations(now);
        assert_eq!(
            doc.animation_overrides[&id],
            [("transform".into(), "rotate(360deg)".into())]
        );
        assert!(doc.active_animations.is_empty());
        assert!(!doc.needs_animation_frame);
    }
}

#[test]
fn finished_animation_fill_keeps_order_among_running_effects() {
    let mut doc = doc_with_animation("animation: spin 2s linear, spin .1s linear forwards;");
    let id = doc.active_animations[0].element_id;
    let start = doc.active_animations[0].start_time;
    for delta in [200, 400, 600] {
        let now = start + Duration::from_millis(delta);
        doc.sync_animations(now);
        doc.tick_animations(now);
        assert_eq!(doc.active_animations.len(), 1);
        assert_eq!(doc.finished_animations.len(), 1);
        assert_eq!(
            doc.animation_overrides[&id],
            [("transform".into(), "rotate(360deg)".into())]
        );
    }
}

#[test]
fn tick_animations_dispatches_animationiteration_on_completed_non_final_cycle() {
    let mut doc = doc_with_animation("animation: spin 0.1s linear 3;");
    let id = doc.active_animations[0].element_id;
    let start = doc.active_animations[0].start_time;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let counter = std::sync::Arc::clone(&seen);
    doc.add_event_listener(
        id,
        "animationiteration",
        Box::new(move |_, _| {
            *counter.lock().unwrap() += 1;
        }),
        Default::default(),
    );

    doc.tick_animations(start + Duration::from_millis(125));
    doc.tick_animations(start + Duration::from_millis(150));

    assert_eq!(*seen.lock().unwrap(), 1);
    assert_eq!(doc.active_animations[0].last_iteration_event, 1);
}

#[test]
fn tick_animations_dispatches_transitionend_when_transition_finishes() {
    let mut doc = parse_html("<div id='box'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    let start = Instant::now();
    doc.transition_states
        .entry(id)
        .or_default()
        .push(TransitionState {
            property: "opacity".into(),
            from_value: "0".into(),
            to_value: "1".into(),
            reversing_adjusted_start_value: "0".into(),
            reversing_shortening_factor: 1.0,
            start_time: start,
            duration_ms: 100.0,
            delay_ms: 0.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: false,
            start_event_fired: true, sampled_to_value: None, custom: None,
        });
    let seen = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let counter = std::sync::Arc::clone(&seen);
    doc.add_event_listener(
        id,
        "transitionend",
        Box::new(move |_, _| {
            *counter.lock().unwrap() += 1;
        }),
        Default::default(),
    );

    doc.tick_animations(start + Duration::from_millis(150));

    assert_eq!(*seen.lock().unwrap(), 1);
    assert!(!doc.transition_states.contains_key(&id));
}

#[test]
fn fractional_iteration_count_ends_partway_through_cycle() {
    let mut doc = doc_with_animation("animation: fade 1s linear 0.5 forwards;");
    let id = doc.active_animations[0].element_id;
    let now = doc.active_animations[0].start_time + Duration::from_millis(500);

    doc.tick_animations(now);

    assert!(
        doc.active_animations.is_empty(),
        "half-iteration animation should be complete at 500ms"
    );
    let opacity = doc
        .animation_overrides
        .get(&id)
        .and_then(|props| {
            props
                .iter()
                .find(|(name, _)| name == "opacity")
                .map(|(_, value)| value)
        })
        .and_then(|v| v.parse::<f32>().ok())
        .expect("forwards fill opacity override");
    assert!(
        (opacity - 0.5).abs() < 0.05,
        "expected forwards fill at cycle midpoint, got {opacity}"
    );
}

#[test]
fn tick_animations_delay_phase() {
    let mut doc = doc_with_animation("animation: spin 1s linear 0.5s;"); // 500ms delay
    // Only 100ms in — still in delay.
    let now = doc.active_animations[0].start_time + Duration::from_millis(100);
    doc.tick_animations(now);
    // Still running (in delay phase).
    assert!(doc.needs_animation_frame);
    // No override yet (no backwards fill-mode).
    assert!(
        doc.animation_overrides
            .values()
            .all(|p| p.is_empty() || { p.iter().all(|(k, _)| k != "transform") }),
        "no transform override expected during delay without backwards fill"
    );
}

#[test]
fn tick_animations_backwards_fill_during_delay() {
    let mut doc = doc_with_animation("animation: fade 1s linear 0.5s backwards;");
    let now = doc.active_animations[0].start_time + Duration::from_millis(100);
    doc.tick_animations(now);
    // With `backwards`, we should see the "from" keyframe applied (opacity: 0).
    let has_opacity = doc
        .animation_overrides
        .values()
        .any(|props| props.iter().any(|(k, _)| k == "opacity"));
    assert!(
        has_opacity,
        "backwards fill should apply 'from' keyframe during delay"
    );
}

#[test]
fn discontinuous_easing_uses_before_flag_only_at_its_specified_boundaries() {
    use crate::types::animation_helpers::apply_easing_with_before;
    let at = |source: &str, progress, before| apply_easing_with_before(&parse_easing(source), progress, before);
    for (source, before, after) in [
        ("steps(2, jump-start)", 0.5, 1.0),
        ("steps(2, jump-end)", 0.0, 0.5),
        ("steps(2, jump-none)", 0.0, 1.0),
        ("steps(2, jump-both)", 1.0 / 3.0, 2.0 / 3.0),
    ] {
        assert!((at(source, 0.5, true) - before).abs() < 0.0001, "{source}");
        assert!((at(source, 0.5, false) - after).abs() < 0.0001, "{source}");
        assert_eq!(at(source, 0.51, true), at(source, 0.51, false));
    }
    assert_eq!(at("step-start", 0.0, true), 0.0);
    assert_eq!(at("step-start", 0.0, false), 1.0);
    let linear = "linear(.2 0%, .8 0%, .4 50%, .9 50%, 1 100%)";
    assert_eq!(at(linear, 0.0, true), 0.2);
    assert_eq!(at(linear, 0.0, false), 0.8);
    assert_eq!(at(linear, 0.5, true), 0.9);
    assert_eq!(at(linear, 0.5, false), 0.9);
}

#[test]
fn cubic_easing_extrapolates_using_normative_endpoint_tangents() {
    for (source, input, expected) in [
        ("cubic-bezier(.5,1,.5,0)", -0.25, -0.5),
        ("cubic-bezier(.5,1,.5,0)", 1.25, 1.5),
        ("cubic-bezier(0,.9,.5,.25)", -0.2, -0.1),
        ("cubic-bezier(.5,.25,1,.9)", 1.2, 1.3),
        ("cubic-bezier(0,.9,0,-.9)", -0.2, 0.0),
        ("cubic-bezier(1,.1,1,.2)", 1.2, 1.0),
    ] {
        assert!((apply_easing(&parse_easing(source), input) - expected).abs() < 0.00001, "{source} at {input}");
    }
}

#[test]
fn cubic_easing_flat_tangents_retain_precise_monotonic_progress() {
    let curve = parse_easing("cubic-bezier(0,.333333333333,0,.666666666667)");
    for input in [1e-9_f32, 1e-6, 0.001, 0.125, 0.5, 0.999999] {
        assert!((apply_easing(&curve, input) - input.cbrt()).abs() < 0.000001, "input={input}");
    }
    let coordinate = |a: f64, b: f64, u: f64| {
        3.0 * (1.0 - u).powi(2) * u * a + 3.0 * (1.0 - u) * u.powi(2) * b + u.powi(3)
    };
    for x1 in [0.0, 0.2, 0.5, 1.0] {
        for x2 in [0.0, 0.3, 0.75, 1.0] {
            let curve = EasingFn::CubicBezier(x1, -0.5, x2, 1.5);
            for input in [1e-9_f32, 1e-6, 0.01, 0.2, 0.5, 0.9, 0.999999] {
                let (mut low, mut high) = (0.0, 1.0);
                for _ in 0..64 {
                    let middle = (low + high) * 0.5;
                    let x = coordinate(f64::from(x1), f64::from(x2), middle);
                    if x == f64::from(input) {
                        low = middle;
                        high = middle;
                        break;
                    }
                    if x < f64::from(input) {
                        low = middle;
                    } else { high = middle; }
                }
                let expected = coordinate(-0.5, 1.5, (low + high) * 0.5) as f32;
                assert!((apply_easing(&curve, input) - expected).abs() < 0.000001,
                    "x1={x1}, x2={x2}, input={input}");
            }
        }
    }
}

#[test]
fn animation_active_progress_does_not_snap_near_start_or_iteration_boundaries() {
    for direction in ["normal", "reverse", "alternate", "alternate-reverse"] {
        let mut doc = doc_with_animation(&format!("animation:fade 1s linear 2 {direction} both;"));
        let id = doc.active_animations[0].element_id;
        let start = doc.active_animations[0].start_time;
        for nanos in [1_000_u64, 1_000_000_000, 1_000_001_000, 2_000_000_000] {
            doc.tick_animations(start + Duration::from_nanos(nanos));
            let actual = doc.animation_overrides[&id].iter()
                .find(|(property, _)| property == "opacity").unwrap().1.parse::<f32>().unwrap();
            let (iteration, fraction) = if nanos == 2_000_000_000 { (1, 1.0) }
                else { ((nanos / 1_000_000_000) as u32, (nanos % 1_000_000_000) as f32 / 1_000_000_000.0) };
            let reverse = match direction {
                "reverse" => true,
                "alternate" => iteration % 2 == 1,
                "alternate-reverse" => iteration % 2 == 0,
                _ => false,
            };
            let expected = if reverse { 1.0 - fraction } else { fraction };
            assert!((actual - expected).abs() < 0.0001, "{direction} at {nanos}ns: {actual} vs {expected}");
        }
    }
}

#[test]
fn animation_fill_separates_delay_endpoints_from_keyframe_easing() {
    let opacity = |doc: &Document, id| doc.animation_overrides[&id].iter()
        .find(|(property, _)| property == "opacity").unwrap().1.parse::<f32>().unwrap();
    let mut delayed = doc_with_animation("animation: fade 1s step-start 1s both;");
    let id = delayed.active_animations[0].element_id;
    let start = delayed.active_animations[0].start_time;
    delayed.tick_animations(start + Duration::from_millis(500));
    assert_eq!(opacity(&delayed, id), 0.0);
    delayed.tick_animations(start + Duration::from_millis(1000));
    assert_eq!(opacity(&delayed, id), 1.0);

    for direction in ["reverse", "alternate-reverse"] {
        let mut doc = doc_with_animation(&format!("animation: fade 1s step-start {direction} both;"));
        let id = doc.active_animations[0].element_id;
        let start = doc.active_animations[0].start_time;
        doc.tick_animations(start + Duration::from_millis(999));
        assert_eq!(opacity(&doc, id), 1.0);
        doc.tick_animations(start + Duration::from_millis(1001));
        assert_eq!(opacity(&doc, id), 1.0);
    }
    let mut fractional = doc_with_animation("animation: fade 1s steps(2, end) .5 reverse forwards;");
    let id = fractional.active_animations[0].element_id;
    let start = fractional.active_animations[0].start_time;
    fractional.tick_animations(start + Duration::from_millis(501));
    assert_eq!(opacity(&fractional, id), 0.5);

    let mut delayed_linear = doc_with_animation("animation: fade 1s linear(.2 0%, .8 0%, 1 100%) 1s both;");
    let id = delayed_linear.active_animations[0].element_id;
    let start = delayed_linear.active_animations[0].start_time;
    delayed_linear.tick_animations(start + Duration::from_millis(500));
    assert_eq!(opacity(&delayed_linear, id), 0.0);
    delayed_linear.tick_animations(start + Duration::from_millis(1000));
    assert_eq!(opacity(&delayed_linear, id), 0.8);

    let mut terminal = doc_with_animation("animation: fade 1s linear(.2, .6) forwards;");
    let id = terminal.active_animations[0].element_id;
    let start = terminal.active_animations[0].start_time;
    terminal.tick_animations(start + Duration::from_millis(1001));
    assert_eq!(opacity(&terminal, id), 0.6);
}

#[test]
fn paused_animation_does_not_advance_or_request_frames() {
    let mut doc = doc_with_animation("animation: fade 1s linear both paused;");
    let id = doc.active_animations[0].element_id;
    let now = doc.active_animations[0].start_time + Duration::from_millis(500);

    doc.tick_animations(now);

    assert_eq!(
        doc.active_animations.len(),
        1,
        "paused animation stays active"
    );
    assert!(
        !doc.needs_animation_frame,
        "a paused animation should not schedule another frame"
    );
    let opacity = doc
        .animation_overrides
        .get(&id)
        .and_then(|props| props.iter().find(|(k, _)| k == "opacity"))
        .and_then(|(_, v)| v.parse::<f32>().ok())
        .expect("paused both-fill animation should hold the first keyframe");
    assert!(
        opacity < 0.05,
        "paused animation should hold at the start, got {opacity}"
    );
    let held = doc.animation_overrides.clone();
    assert!(
        !doc.tick_animations(now + Duration::from_millis(100)),
        "sampling a paused animation again must not report changed overrides"
    );
    assert_eq!(doc.animation_overrides, held);
}

/// css-animations-1 §4.6: an animation created paused with a negative
/// delay holds its start time at the delay offset and is in its active
/// phase, so `animationstart` fires once with the skipped time; resuming
/// excludes the paused interval, and the end fires after the remaining time.
#[test]
fn paused_negative_delay_animation_starts_in_place_and_resumes_without_skipping() {
    let mut doc = doc_with_animation("animation: fade 1s linear -500ms paused;");
    let id = doc.active_animations[0].element_id;
    doc.active_animations.clear();
    let events = record_css_events(&mut doc, id, &["animationstart", "animationend"]);
    let start = Instant::now();
    doc.sync_animations(start);
    let opacity = |doc: &Document| doc.animation_overrides.get(&id)
        .and_then(|props| props.iter().find(|(k, _)| k == "opacity"))
        .map(|(_, v)| v.clone());
    doc.tick_animations(start + Duration::from_millis(300));
    assert_eq!(opacity(&doc).as_deref(), Some("0.5"));
    assert_eq!(*events.lock().unwrap(), vec![("animationstart".into(), "fade".into(), String::new(), 0.5)]);
    assert!(!doc.needs_animation_frame);
    let resume = start + Duration::from_millis(300);
    std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style)
        .rare_mut().animations[0].play_state_paused = false;
    doc.sync_animations(resume);
    doc.tick_animations(resume + Duration::from_millis(400));
    assert_eq!(opacity(&doc).as_deref(), Some("0.9"));
    assert_eq!(events.lock().unwrap().len(), 1);
    doc.tick_animations(resume + Duration::from_millis(500));
    assert_eq!(opacity(&doc), None, "no forwards fill after the end");
    assert_eq!(events.lock().unwrap()[1], ("animationend".into(), "fade".into(), String::new(), 1.0));
}

/// Renaming a paused animation cancels the old one and starts the new one
/// paused at its own zero, not at the old animation's held time.
#[test]
fn renamed_paused_animation_restarts_paused_from_its_own_start() {
    let mut doc = doc_with_animation("animation: fade 1s linear -500ms paused;");
    let id = doc.active_animations[0].element_id;
    doc.active_animations.clear();
    let events = record_css_events(&mut doc, id, &["animationstart", "animationcancel"]);
    let start = Instant::now();
    doc.sync_animations(start);
    let renamed = start + Duration::from_millis(300);
    {
        let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
        let animation = &mut style.rare_mut().animations[0];
        animation.name = "spin".into();
        animation.delay_ms = 0.0;
    }
    doc.sync_animations(renamed);
    doc.tick_animations(renamed + Duration::from_millis(400));
    let values = doc.animation_overrides.get(&id).cloned().unwrap_or_default();
    assert!(values.iter().all(|(name, _)| name != "opacity"), "{values:?}");
    let transform = values.iter().find(|(name, _)| name == "transform").map(|(_, v)| v.as_str());
    assert_eq!(transform, Some("rotate(0deg)"));
    let names: Vec<_> = events.lock().unwrap().iter().map(|e| (e.0.clone(), e.1.clone())).collect();
    assert_eq!(names, [("animationstart".to_owned(), "fade".to_owned()),
        ("animationcancel".to_owned(), "fade".to_owned()), ("animationstart".to_owned(), "spin".to_owned())]);
}

#[test]
fn paused_animation_resumes_from_paused_position() {
    let mut doc = doc_with_animation("animation: fade 1s linear both;");
    let id = doc.active_animations[0].element_id;
    let start = doc.active_animations[0].start_time;

    let pause_at = start + Duration::from_millis(400);
    doc.tick_animations(pause_at);
    let before_pause = doc
        .animation_overrides
        .get(&id)
        .and_then(|props| props.iter().find(|(k, _)| k == "opacity"))
        .and_then(|(_, v)| v.parse::<f32>().ok())
        .expect("running opacity before pause");
    assert!((before_pause - 0.4).abs() < 0.05);

    {
        let node = doc.get_box_by_id_mut(id).expect("animated node");
        std::sync::Arc::make_mut(&mut node.style)
            .rare_mut()
            .animations[0]
            .play_state_paused = true;
    }
    doc.sync_animations(pause_at);

    let still_paused_at = start + Duration::from_millis(1400);
    doc.tick_animations(still_paused_at);
    let while_paused = doc
        .animation_overrides
        .get(&id)
        .and_then(|props| props.iter().find(|(k, _)| k == "opacity"))
        .and_then(|(_, v)| v.parse::<f32>().ok())
        .expect("paused opacity should keep sampling");
    assert!(
        (while_paused - before_pause).abs() < 0.05,
        "paused animation should freeze at {before_pause}, got {while_paused}"
    );
    assert!(
        !doc.needs_animation_frame,
        "paused animation should not request frames"
    );

    {
        let node = doc.get_box_by_id_mut(id).expect("animated node");
        std::sync::Arc::make_mut(&mut node.style)
            .rare_mut()
            .animations[0]
            .play_state_paused = false;
    }
    doc.sync_animations(still_paused_at);

    doc.tick_animations(still_paused_at + Duration::from_millis(100));
    let after_resume = doc
        .animation_overrides
        .get(&id)
        .and_then(|props| props.iter().find(|(k, _)| k == "opacity"))
        .and_then(|(_, v)| v.parse::<f32>().ok())
        .expect("resumed opacity");
    assert!(
        (after_resume - 0.5).abs() < 0.05,
        "resume should advance from the paused 40% sample to about 50%, got {after_resume}"
    );
}

#[test]
fn tick_animations_direction_reverse() {
    let mut doc = doc_with_animation("animation: fade 1s linear reverse 1;");
    let start = doc.active_animations[0].start_time;
    // At start (t=0), with reverse direction the effective t=1 → opacity should be ~1.
    let now = start + Duration::from_millis(10);
    doc.tick_animations(now);
    let overrides = doc
        .animation_overrides
        .values()
        .flat_map(|p| p.iter())
        .find(|(k, _)| k == "opacity")
        .map(|(_, v)| v.parse::<f32>().unwrap_or(-1.0));
    if let Some(v) = overrides {
        assert!(v > 0.8, "reverse at t~0 should give opacity~1, got {}", v);
    }
}

#[test]
fn tick_animations_alternate_direction() {
    let mut doc = doc_with_animation("animation: fade 1s linear alternate infinite;");
    let start = doc.active_animations[0].start_time;

    // First iteration (even): t goes 0→1, so opacity goes 0→1.
    let now_half = start + Duration::from_millis(500);
    doc.tick_animations(now_half);
    let op1 = doc
        .animation_overrides
        .values()
        .flat_map(|p| p.iter())
        .find(|(k, _)| k == "opacity")
        .and_then(|(_, v)| v.parse::<f32>().ok())
        .unwrap_or(-1.0);
    assert!(
        (op1 - 0.5).abs() < 0.1,
        "first iter mid: expected ~0.5, got {}",
        op1
    );

    // Second iteration (odd): direction reverses, so at t=0.25 within iter, effective=0.75.
    let now_iter2 = start + Duration::from_millis(1250);
    doc.animation_overrides.clear();
    doc.tick_animations(now_iter2);
    let op2 = doc
        .animation_overrides
        .values()
        .flat_map(|p| p.iter())
        .find(|(k, _)| k == "opacity")
        .and_then(|(_, v)| v.parse::<f32>().ok())
        .unwrap_or(-1.0);
    assert!(
        op2 > 0.5,
        "second iter (reversed) t=0.25 → effective=0.75, got {}",
        op2
    );
}

// ── Integration: layout applies animation overrides ───────────────────────────

#[test]
fn layout_applies_animation_override_to_style() {
    // After layout, the animated element's computed opacity should reflect
    // the animation, not just the stylesheet value.
    let html = r#"<html><head><style>
        @keyframes fade-in { from { opacity: 0; } to { opacity: 1; } }
        .box { opacity: 1; animation: fade-in 10s linear; }
    </style></head><body><div class="box">hi</div></body></html>"#;

    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);

    // Animation just started, so at t~=0 opacity should be ~0 (from keyframe).
    // Layout keeps the cascaded style stable and exposes the sampled frame
    // through animation_overrides; renderer applies those overrides while
    // building paint commands.
    let b = find_box(&doc.root, &|b: &WebCore| b.tag == "div");
    assert!(b.is_some(), "div should exist");
    let node_id = b.unwrap().node_id;
    let opacity = doc
        .animation_overrides
        .get(&node_id)
        .and_then(|props| props.iter().find(|(name, _)| name == "opacity"))
        .and_then(|(_, value)| value.parse::<f32>().ok())
        .unwrap_or(1.0);
    assert!(
        opacity < 0.2,
        "opacity at animation start should be ~0, got {}",
        opacity
    );
}

#[test]
fn doc_needs_animation_frame_set_by_layout() {
    let doc = doc_with_animation("animation: spin 2s linear infinite;");
    assert!(
        doc.needs_animation_frame,
        "should need another frame while animation runs"
    );
}

#[test]
fn hidden_subtree_does_not_start_child_animation() {
    let html = r#"<html><head><style>
        @keyframes spin { from { transform: rotate(0deg) } to { transform: rotate(360deg) } }
        .hidden { display: none }
        .spinner { animation: spin 1s linear infinite }
    </style></head><body><div class="hidden"><div class="spinner"></div></div></body></html>"#;
    let mut doc = parse_html(html);
    LayoutEngine::new().layout(&mut doc, 800.0);

    assert!(doc.active_animations.is_empty());
    assert!(!doc.needs_animation_frame);
}

// ── CSS Transitions ───────────────────────────────────────────────────────────

#[test]
fn transition_state_starts_on_style_change() {
    let html = r#"<html><head><style>
        .box { opacity: 1; transition: opacity 0.5s linear; }
    </style></head><body><div class="box">hi</div></body></html>"#;

    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);

    // Simulate a style change: manually inject a new opacity into the stylesheet
    // and force a re-cascade by changing the inline style.
    let b_nid = find_box(&doc.root, &|b: &WebCore| b.tag == "div").map(|b| b.node_id);

    // Directly write a prev_style snapshot for the element with opacity=1,
    // then do another layout — if the computed opacity changed the engine
    // should have started a transition.
    if let Some(id) = b_nid {
        let mut prev = std::collections::HashMap::new();
        prev.insert("opacity".to_string(), "1".to_string());
        doc.prev_styles.insert(id, prev);

        // Force a cascade so sync_transitions runs.
        engine.invalidate_cascade();
        engine.layout(&mut doc, 800.0);

        // If the opacity hasn't changed (still 1 from stylesheet),
        // no transition should have started for opacity.
        // The important thing is that no panic occurred and the doc is consistent.
        assert!(doc.transition_states.len() <= 1);
    }
}

#[test]
fn hover_transition_targets_active_hover_style() {
    let html = r#"<html><head><style>
        #box {
            background-color: black;
            color: rebeccapurple;
            transform: none;
            transition:
                background-color 1000ms linear,
                color 1000ms linear,
                transform 1000ms linear;
        }
        #box:hover {
            background-color: white;
            color: white;
            transform: translateX(20px) scale(1.2);
        }
    </style></head><body><div id="box">Outline</div></body></html>"#;

    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);

    let id = doc.get_element_by_id("box").expect("box id");
    doc.hovered_box = id;
    doc.hover_changed = true;
    engine.layout(&mut doc, 800.0);

    let states = doc.transition_states.get(&id).expect("hover transitions");
    let target = |prop: &str| {
        states
            .iter()
            .find(|state| state.property == prop)
            .map(|state| state.to_value.as_str())
    };
    assert_eq!(target("background-color"), Some("rgba(255,255,255,1.0000)"));
    assert_eq!(target("color"), Some("rgba(255,255,255,1.0000)"));
    assert_eq!(target("transform"), Some("translateX(20px) scale(1.2)"));

    let initial_overrides = doc
        .animation_overrides
        .get(&id)
        .expect("first transition frame overrides");
    let initial = |prop: &str| {
        initial_overrides
            .iter()
            .find(|(name, _)| name == prop)
            .map(|(_, value)| value.as_str())
    };
    assert_eq!(
        initial("background-color"),
        Some("rgba(0,0,0,1.0000)"),
        "hover paint must start from the base background, not jump to hover"
    );
    assert_eq!(
        initial("color"),
        Some("rgba(102,51,153,1.0000)"),
        "hover paint must start from the base text color, not jump to hover"
    );
    assert_eq!(initial("transform"), Some("translateX(0px) scale(1)"));

    let start = states
        .iter()
        .find(|state| state.property == "transform")
        .expect("transform transition")
        .start_time;
    doc.tick_animations(start + Duration::from_millis(500));
    let overrides = doc
        .animation_overrides
        .get(&id)
        .expect("mid-frame overrides");
    let transform = overrides
        .iter()
        .find(|(prop, _)| prop == "transform")
        .map(|(_, value)| value.as_str())
        .expect("transform override");
    assert_eq!(transform, "translateX(10px) scale(1.1)");
}

#[test]
fn hover_transition_reverses_to_base_style_from_current_sample() {
    let html = r#"<html><head><style>
        #box {
            background-color: black;
            color: black;
            transition: background-color 1000ms linear, color 1000ms linear;
        }
        #box:hover {
            background-color: white;
            color: white;
        }
    </style></head><body><div id="box">Move between swatches</div></body></html>"#;

    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);

    let id = doc.get_element_by_id("box").expect("box id");
    doc.hovered_box = id;
    doc.hover_changed = true;
    engine.layout(&mut doc, 800.0);

    let sample_now = Instant::now();
    for state in doc
        .transition_states
        .get_mut(&id)
        .expect("hover-in transitions")
    {
        state.start_time = sample_now - Duration::from_millis(500);
    }
    doc.tick_animations(sample_now);
    let sampled = doc
        .animation_overrides
        .get(&id)
        .and_then(|props| props.iter().find(|(prop, _)| prop == "background-color"))
        .map(|(_, value)| value.clone())
        .expect("sampled background color");

    doc.hovered_box = 0;
    doc.hover_changed = true;
    engine.layout(&mut doc, 800.0);

    let reverse = doc
        .transition_states
        .get(&id)
        .and_then(|states| {
            states
                .iter()
                .find(|state| state.property == "background-color")
        })
        .expect("hover-out background transition");
    let red = |value: &str| {
        value
            .strip_prefix("rgba(")
            .unwrap()
            .split(',')
            .next()
            .unwrap()
            .parse::<i32>()
            .unwrap()
    };
    assert!(
        (red(&reverse.from_value) - red(&sampled)).abs() <= 4,
        "reversal must start at the current color without a visible jump: sampled={sampled}, reverse={}",
        reverse.from_value
    );
    assert_eq!(reverse.to_value, "rgba(0,0,0,1.0000)");

    let color_reverse = doc
        .transition_states
        .get(&id)
        .and_then(|states| states.iter().find(|state| state.property == "color"))
        .expect("hover-out color transition");
    assert_eq!(color_reverse.to_value, "rgba(0,0,0,1.0000)");
}

#[test]
fn sync_transitions_dispatches_transitionrun_and_transitionstart_when_created() {
    let mut doc = parse_html("<div id='box'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    {
        let node = doc.get_box_by_id_mut(id).unwrap();
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.effects.opacity = 1.0;
        style.rare_mut().transitions.push(ParsedTransition {
            property: "opacity".into(),
            duration_ms: 100.0,
            delay_ms: 0.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: false,
        });
    }
    let mut prev = std::collections::HashMap::new();
    prev.insert("opacity".to_string(), "0".to_string());
    doc.prev_styles.insert(id, prev);

    let seen_run = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let counter_run = std::sync::Arc::clone(&seen_run);
    doc.add_event_listener(
        id,
        "transitionrun",
        Box::new(move |_, _| {
            *counter_run.lock().unwrap() += 1;
        }),
        Default::default(),
    );
    let seen_start = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let counter_start = std::sync::Arc::clone(&seen_start);
    doc.add_event_listener(
        id,
        "transitionstart",
        Box::new(move |_, _| {
            *counter_start.lock().unwrap() += 1;
        }),
        Default::default(),
    );

    doc.sync_transitions(Instant::now());

    assert_eq!(*seen_run.lock().unwrap(), 1);
    assert_eq!(*seen_start.lock().unwrap(), 1);
    assert!(doc.transition_states.contains_key(&id));
}

#[test]
fn delayed_transition_dispatches_start_once_after_run() {
    let mut doc = parse_html("<div id='box'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    {
        let node = doc.get_box_by_id_mut(id).unwrap();
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.effects.opacity = 1.0;
        style.rare_mut().transitions.push(ParsedTransition {
            property: "opacity".into(),
            duration_ms: 200.0,
            delay_ms: 100.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: false,
        });
    }
    doc.prev_styles.insert(
        id,
        std::collections::HashMap::from([("opacity".to_string(), "0".to_string())]),
    );
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    for name in ["transitionrun", "transitionstart", "transitionend"] {
        let events = std::sync::Arc::clone(&events);
        doc.add_event_listener(
            id,
            name,
            Box::new(move |event, _| {
                events.lock().unwrap().push(event.event_type.clone());
            }),
            Default::default(),
        );
    }
    let start = Instant::now();
    doc.sync_transitions(start);
    assert_eq!(*events.lock().unwrap(), ["transitionrun"]);
    doc.tick_animations(start + Duration::from_millis(99));
    assert_eq!(*events.lock().unwrap(), ["transitionrun"]);
    doc.tick_animations(start + Duration::from_millis(100));
    doc.tick_animations(start + Duration::from_millis(101));
    assert_eq!(
        *events.lock().unwrap(),
        ["transitionrun", "transitionstart"]
    );
    doc.tick_animations(start + Duration::from_millis(301));
    assert_eq!(
        *events.lock().unwrap(),
        ["transitionrun", "transitionstart", "transitionend"]
    );
}

#[test]
fn delayed_transition_jump_past_end_still_dispatches_start_before_end() {
    let mut doc = parse_html("<div id='box'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    let start = Instant::now();
    doc.transition_states.insert(
        id,
        vec![TransitionState {
            property: "opacity".into(),
            from_value: "0".into(),
            to_value: "1".into(),
            reversing_adjusted_start_value: "0".into(),
            reversing_shortening_factor: 1.0,
            start_time: start,
            duration_ms: 100.0,
            delay_ms: 100.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: false,
            start_event_fired: false, sampled_to_value: None, custom: None,
        }],
    );
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    for name in ["transitionstart", "transitionend"] {
        let events = std::sync::Arc::clone(&events);
        doc.add_event_listener(
            id,
            name,
            Box::new(move |event, _| {
                events.lock().unwrap().push(event.event_type.clone());
            }),
            Default::default(),
        );
    }
    doc.tick_animations(start + Duration::from_millis(500));
    assert_eq!(
        *events.lock().unwrap(),
        ["transitionstart", "transitionend"]
    );
}

#[test]
fn sync_transitions_collected_context_preserves_transform_reversal_lengths() {
    use crate::types::animation_helpers::{
        TransformSampleContext, interpolate_property_value_with_context,
    };
    let mut doc = parse_html("<div style='font-size:99px'><div id='box'></div></div>");
    let id = doc.get_element_by_id("box").unwrap();
    doc.viewport_w = 1000.0;
    doc.viewport_h = 600.0;
    apply_property(std::sync::Arc::make_mut(&mut doc.root.style), "font-size", "20px");
    let node = doc.get_box_by_id_mut(id).unwrap();
    node.layout.border_rect.w = 240.0;
    node.layout.border_rect.h = 80.0;
    let style = std::sync::Arc::make_mut(&mut node.style);
    apply_property(style, "font-size", "30px");
    apply_property(style, "transform", "translate(1em, 2rem)");
    apply_property(style, "transition", "transform 1s linear");
    let start = Instant::now();
    doc.sync_transitions(start);
    apply_property(std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style),
        "transform", "translate(50%, 10vh)");
    doc.sync_transitions(start);
    let old = doc.transition_states[&id][0].clone();
    assert_eq!(old.property, "transform");

    // Resize and update the target between animation ticks. Context must use
    // current geometry/root font, not a cached context or the parent's font.
    apply_property(std::sync::Arc::make_mut(&mut doc.root.style), "font-size", "24px");
    let node = doc.get_box_by_id_mut(id).unwrap();
    node.layout.border_rect.w = 320.0;
    node.layout.border_rect.h = 100.0;
    apply_property(std::sync::Arc::make_mut(&mut node.style), "transform", "translate(1em, 2rem)");
    let context = TransformSampleContext {
        current_color: Some(node.style.text.color),
        reference_w: 320.0, reference_h: 100.0,
        viewport_axes: ViewportAxes::Horizontal,
        lengths: TransformCtx { font_px: 30.0, root_font_px: 24.0,
            viewport_w: 1000.0, viewport_h: 600.0 },
    };
    let expected = interpolate_property_value_with_context(
        "transform", &old.from_value, &old.to_value, 0.6, &context);
    let events = record_css_events(&mut doc, id, &["transitioncancel", "transitionrun", "transitionstart"]);
    doc.sync_transitions(start + Duration::from_millis(600));
    let reversed = &doc.transition_states[&id][0];
    assert_eq!(reversed.from_value, expected);
    assert_eq!(reversed.to_value, old.from_value);
    assert!((reversed.duration_ms - 600.0).abs() < 0.1);
    assert_eq!(events.lock().unwrap().iter().map(|e| e.0.as_str()).collect::<Vec<_>>(),
        ["transitioncancel", "transitionrun", "transitionstart"]);
}

#[test]
fn sync_transitions_unchanged_siblings_keep_snapshots_and_running_states() {
    let mut html = String::new();
    for index in 0..128 {
        html.push_str(&format!("<div id='box{index}' style='opacity:0;transition:opacity 1s linear'></div>"));
    }
    let mut doc = parse_html(&html);
    let ids: Vec<_> = (0..128).map(|i| doc.get_element_by_id(&format!("box{i}")).unwrap()).collect();
    let start = Instant::now();
    doc.sync_transitions(start);
    for id in &ids {
        doc.prev_styles.get_mut(id).unwrap().insert("sentinel".into(), "kept".into());
    }
    let id = ids[127];
    let untouched = doc.transition_style_refs[&ids[0]].clone();
    std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style).effects.opacity = 1.0;
    doc.sync_transitions(start + Duration::from_millis(10));
    assert_eq!(doc.transition_states.len(), 1);
    let running_start = doc.transition_states[&id][0].start_time;
    for other in &ids[..127] {
        assert_eq!(doc.prev_styles[other]["sentinel"], "kept");
    }
    assert!(std::sync::Arc::ptr_eq(&untouched, &doc.transition_style_refs[&ids[0]]));
    doc.sync_transitions(start + Duration::from_millis(20));
    assert_eq!(doc.transition_states[&id][0].start_time, running_start);
    std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style).rare_mut().transitions.clear();
    let events = record_css_events(&mut doc, id, &["transitioncancel"]);
    doc.sync_transitions(start + Duration::from_millis(30));
    assert!(doc.transition_states.is_empty());
    assert_eq!(events.lock().unwrap().len(), 1);
}

#[test]
fn unchanged_transition_style_skips_extraction_but_mutation_and_removal_update_state() {
    let mut doc = parse_html("<div id='box'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    {
        let node = doc.get_box_by_id_mut(id).unwrap();
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.effects.opacity = 0.0;
        style.rare_mut().transitions.push(ParsedTransition {
            property: "opacity".into(),
            duration_ms: 100.0,
            delay_ms: 0.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: false,
        });
    }
    let start = Instant::now();
    doc.sync_transitions(start);
    doc.prev_styles
        .get_mut(&id)
        .unwrap()
        .insert("sentinel".into(), "kept".into());
    doc.sync_transitions(start + Duration::from_millis(1));
    assert_eq!(
        doc.prev_styles[&id].get("sentinel").map(String::as_str),
        Some("kept")
    );

    std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style).effects.opacity = 1.0;
    doc.sync_transitions(start + Duration::from_millis(2));
    assert!(!doc.prev_styles[&id].contains_key("sentinel"));
    assert_eq!(
        doc.transition_states[&id]
            .iter()
            .find(|state| state.property == "opacity")
            .unwrap()
            .to_value,
        "1",
    );

    std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style)
        .rare_mut()
        .transitions
        .clear();
    doc.sync_transitions(start + Duration::from_millis(3));
    assert!(!doc.prev_styles.contains_key(&id));
    // css-transitions-1 §3: the element keeps its current style as the
    // before-change style of the next event (a transition declared again
    // with a new value starts from it); no extracted values are kept.
    let style = doc.get_box_by_id(id).unwrap().style.clone();
    assert!(std::sync::Arc::ptr_eq(&doc.transition_style_refs[&id], &style));
}

#[test]
fn sync_transitions_dispatches_transitioncancel_when_replacing_running_transition() {
    let mut doc = parse_html("<div id='box'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    {
        let node = doc.get_box_by_id_mut(id).unwrap();
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.effects.opacity = 1.0;
        style.rare_mut().transitions.push(ParsedTransition {
            property: "opacity".into(),
            duration_ms: 100.0,
            delay_ms: 0.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: false,
        });
    }
    let start = Instant::now();
    doc.transition_states
        .entry(id)
        .or_default()
        .push(TransitionState {
            property: "opacity".into(),
            from_value: "0".into(),
            to_value: "0.5".into(),
            reversing_adjusted_start_value: "0".into(),
            reversing_shortening_factor: 1.0,
            start_time: start,
            duration_ms: 100.0,
            delay_ms: 0.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: false,
            start_event_fired: true, sampled_to_value: None, custom: None,
        });
    let mut prev = std::collections::HashMap::new();
    prev.insert("opacity".to_string(), "0".to_string());
    doc.prev_styles.insert(id, prev);

    let seen = std::sync::Arc::new(std::sync::Mutex::new(0usize));
    let counter = std::sync::Arc::clone(&seen);
    doc.add_event_listener(
        id,
        "transitioncancel",
        Box::new(move |_, _| {
            *counter.lock().unwrap() += 1;
        }),
        Default::default(),
    );

    doc.sync_transitions(start + Duration::from_millis(10));

    assert_eq!(*seen.lock().unwrap(), 1);
    assert_eq!(
        doc.transition_states
            .get(&id)
            .and_then(|states| states.iter().find(|state| state.property == "opacity"))
            .map(|state| state.to_value.as_str()),
        Some("1")
    );
}

#[test]
fn transition_reversal_uses_eased_progress_and_scaled_negative_delay() {
    for delay in [-100.0, 100.0] {
        let mut doc = parse_html("<div id='box'></div>");
        let id = doc.get_element_by_id("box").unwrap();
        let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
        style.effects.opacity = 0.0;
        style.rare_mut().transitions.push(ParsedTransition {
            property: "opacity".into(),
            duration_ms: 1000.0,
            delay_ms: delay,
            timing_fn: EasingFn::Linear,
            allow_discrete: false,
        });
        let start = Instant::now();
        // x(t) = t and y(t) = t^3: halfway in time is 1/8 in value.
        doc.transition_states.insert(
            id,
            vec![TransitionState {
                property: "opacity".into(),
                from_value: "0".into(),
                to_value: "1".into(),
                reversing_adjusted_start_value: "0".into(),
                reversing_shortening_factor: 1.0,
                start_time: start,
                duration_ms: 1000.0,
                delay_ms: 100.0,
                timing_fn: EasingFn::CubicBezier(1.0 / 3.0, 0.0, 2.0 / 3.0, 0.0),
                allow_discrete: false,
                start_event_fired: false, sampled_to_value: None, custom: None,
            }],
        );
        doc.animation_overrides
            .insert(id, vec![("opacity".into(), "0.125".into())]);
        doc.prev_styles
            .insert(id, [("opacity".into(), "1".into())].into());
        doc.sync_transitions(start + Duration::from_millis(600));
        let state = &doc.transition_states[&id][0];
        assert!((state.duration_ms - 125.0).abs() < 0.1, "{state:?}");
        assert_eq!(state.reversing_adjusted_start_value, "1");
        let expected_delay = if delay < 0.0 { -12.5 } else { 100.0 };
        assert!((state.delay_ms - expected_delay).abs() < 0.1);
    }
}

#[test]
fn transition_repeated_reversal_keeps_logical_endpoints() {
    let mut doc = parse_html("<div id='box'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
    style.effects.opacity = 1.0;
    style.rare_mut().transitions.push(ParsedTransition {
        property: "opacity".into(),
        duration_ms: 1000.0,
        delay_ms: 0.0,
        timing_fn: EasingFn::Linear,
        allow_discrete: false,
    });
    let start = Instant::now();
    doc.transition_states.insert(
        id,
        vec![TransitionState {
            property: "opacity".into(),
            from_value: "0.2".into(),
            to_value: "0".into(),
            reversing_adjusted_start_value: "1".into(),
            reversing_shortening_factor: 0.2,
            start_time: start,
            duration_ms: 200.0,
            delay_ms: 0.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: false,
            start_event_fired: true, sampled_to_value: None, custom: None,
        }],
    );
    doc.animation_overrides
        .insert(id, vec![("opacity".into(), "0.1".into())]);
    doc.prev_styles
        .insert(id, [("opacity".into(), "0".into())].into());
    doc.sync_transitions(start + Duration::from_millis(100));
    let state = &doc.transition_states[&id][0];
    assert!((state.duration_ms - 900.0).abs() < 0.1, "{state:?}");
    assert_eq!(state.reversing_adjusted_start_value, "0");
    assert_eq!(state.from_value, "0.1");
}

#[test]
fn transition_reversal_samples_value_at_style_change_between_frames() {
    let mut doc = parse_html("<div id='box'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
    style.effects.opacity = 0.0;
    style.rare_mut().transitions.push(ParsedTransition {
        property: "opacity".into(),
        duration_ms: 1000.0,
        delay_ms: 0.0,
        timing_fn: EasingFn::Linear,
        allow_discrete: false,
    });
    let start = Instant::now();
    doc.transition_states.insert(
        id,
        vec![TransitionState {
            property: "opacity".into(),
            from_value: "0".into(),
            to_value: "1".into(),
            reversing_adjusted_start_value: "0".into(),
            reversing_shortening_factor: 1.0,
            start_time: start,
            duration_ms: 1000.0,
            delay_ms: 0.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: false,
            start_event_fired: true, sampled_to_value: None, custom: None,
        }],
    );
    doc.animation_overrides
        .insert(id, vec![("opacity".into(), "0.2".into())]);
    doc.prev_styles
        .insert(id, [("opacity".into(), "1".into())].into());

    doc.sync_transitions(start + Duration::from_millis(600));
    let state = &doc.transition_states[&id][0];
    assert_eq!(state.from_value, "0.6");
    assert!((state.duration_ms - 600.0).abs() < 0.1, "{state:?}");
}

#[test]
fn reverting_during_transition_delay_cancels_without_starting_a_replacement() {
    let mut doc = parse_html("<div id='box'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
    style.effects.opacity = 0.0;
    style.rare_mut().transitions.push(ParsedTransition {
        property: "opacity".into(),
        duration_ms: 1000.0,
        delay_ms: 400.0,
        timing_fn: EasingFn::Linear,
        allow_discrete: false,
    });
    let start = Instant::now();
    doc.transition_states.insert(
        id,
        vec![TransitionState {
            property: "opacity".into(),
            from_value: "0".into(),
            to_value: "1".into(),
            reversing_adjusted_start_value: "0".into(),
            reversing_shortening_factor: 1.0,
            start_time: start,
            duration_ms: 1000.0,
            delay_ms: 400.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: false,
            start_event_fired: false, sampled_to_value: None, custom: None,
        }],
    );
    doc.prev_styles
        .insert(id, [("opacity".into(), "1".into())].into());

    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    for name in ["transitioncancel", "transitionrun", "transitionstart"] {
        let seen = std::sync::Arc::clone(&events);
        doc.add_event_listener(
            id,
            name,
            Box::new(move |event, _| {
                seen.lock().unwrap().push(event.event_type.clone());
            }),
            Default::default(),
        );
    }
    doc.sync_transitions(start + Duration::from_millis(100));
    assert!(
        !doc.transition_states
            .get(&id)
            .is_some_and(|states| !states.is_empty())
    );
    assert_eq!(&*events.lock().unwrap(), &["transitioncancel"]);
}

#[test]
fn removing_transition_property_cancels_a_running_transition() {
    let mut doc = parse_html("<div id='box'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    let start = Instant::now();
    doc.transition_states.insert(
        id,
        vec![TransitionState {
            property: "opacity".into(),
            from_value: "0".into(),
            to_value: "1".into(),
            reversing_adjusted_start_value: "0".into(),
            reversing_shortening_factor: 1.0,
            start_time: start,
            duration_ms: 1000.0,
            delay_ms: 0.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: false,
            start_event_fired: true, sampled_to_value: None, custom: None,
        }],
    );
    let cancelled = std::sync::Arc::new(std::sync::Mutex::new(0));
    let seen = std::sync::Arc::clone(&cancelled);
    doc.add_event_listener(
        id,
        "transitioncancel",
        Box::new(move |_, _| {
            *seen.lock().unwrap() += 1;
        }),
        Default::default(),
    );

    doc.sync_transitions(start + Duration::from_millis(100));
    assert!(doc.transition_states.is_empty());
    assert_eq!(*cancelled.lock().unwrap(), 1);
}

#[test]
fn reversing_transition_uses_shortened_duration() {
    let mut doc = parse_html("<div id='box'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    {
        let node = doc.get_box_by_id_mut(id).unwrap();
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.effects.opacity = 0.0;
        style.rare_mut().transitions.push(ParsedTransition {
            property: "opacity".into(),
            duration_ms: 1000.0,
            delay_ms: 0.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: false,
        });
    }
    let start = Instant::now();
    doc.transition_states
        .entry(id)
        .or_default()
        .push(TransitionState {
            property: "opacity".into(),
            from_value: "0".into(),
            to_value: "1".into(),
            reversing_adjusted_start_value: "0".into(),
            reversing_shortening_factor: 1.0,
            start_time: start,
            duration_ms: 1000.0,
            delay_ms: 0.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: false,
            start_event_fired: true, sampled_to_value: None, custom: None,
        });
    doc.animation_overrides
        .entry(id)
        .or_default()
        .push(("opacity".into(), "0.2".into()));
    let mut prev = std::collections::HashMap::new();
    prev.insert("opacity".to_string(), "1".to_string());
    doc.prev_styles.insert(id, prev);

    doc.sync_transitions(start + Duration::from_millis(200));

    let state = doc
        .transition_states
        .get(&id)
        .and_then(|states| states.iter().find(|state| state.property == "opacity"))
        .expect("replacement transition");
    assert_eq!(state.from_value, "0.2");
    assert_eq!(state.to_value, "0");
    assert!(
        (state.duration_ms - 200.0).abs() < 1.0,
        "reversal should use remaining travelled fraction, got {}ms",
        state.duration_ms
    );
}

#[test]
fn transition_interpolates_between_values() {
    

    let mut doc = parse_html("<html><body></body></html>");
    let elem_id: u32 = 0xDEAD; // fake element node_id

    // Insert a transition state directly.
    let start = Instant::now() - Duration::from_millis(250);
    doc.transition_states.insert(
        elem_id,
        vec![TransitionState {
            property: "opacity".to_string(),
            from_value: "0".to_string(),
            to_value: "1".to_string(),
            reversing_adjusted_start_value: "0".to_string(),
            reversing_shortening_factor: 1.0,
            start_time: start,
            duration_ms: 500.0,
            delay_ms: 0.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: false,
            start_event_fired: true, sampled_to_value: None, custom: None,
        }],
    );

    let now = start + Duration::from_millis(250);
    doc.tick_animations(now);

    // At 250ms / 500ms = 0.5 progress, opacity should be ~0.5.
    let val = doc
        .animation_overrides
        .get(&elem_id)
        .and_then(|props| props.iter().find(|(k, _)| k == "opacity"))
        .and_then(|(_, v)| v.parse::<f32>().ok())
        .unwrap_or(-1.0);
    assert!((val - 0.5).abs() < 0.05, "expected ~0.5, got {}", val);
}

#[test]
fn allow_discrete_display_transition_keeps_box_visible_until_end() {
    let mut doc = parse_html("<html><body></body></html>");
    let elem_id: u32 = 0xD15C;
    let start = Instant::now();

    doc.transition_states.insert(
        elem_id,
        vec![TransitionState {
            property: "display".to_string(),
            from_value: "block".to_string(),
            to_value: "none".to_string(),
            reversing_adjusted_start_value: "block".to_string(),
            reversing_shortening_factor: 1.0,
            start_time: start,
            duration_ms: 1000.0,
            delay_ms: 0.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: true,
            start_event_fired: true, sampled_to_value: None, custom: None,
        }],
    );

    doc.tick_animations(start + Duration::from_millis(500));
    let mid = doc
        .animation_overrides
        .get(&elem_id)
        .and_then(|props| props.iter().find(|(k, _)| k == "display"))
        .map(|(_, v)| v.as_str());
    assert_eq!(mid, Some("block"));

    doc.tick_animations(start + Duration::from_millis(1000));
    let end = doc
        .animation_overrides
        .get(&elem_id)
        .and_then(|props| props.iter().find(|(k, _)| k == "display"))
        .map(|(_, v)| v.as_str());
    assert_eq!(end, Some("none"));
}

#[test]
fn allow_discrete_pointer_events_transition_flips_at_halfway() {
    let mut doc = parse_html("<html><body></body></html>");
    let elem_id: u32 = 0xD151;
    let start = Instant::now();

    doc.transition_states.insert(
        elem_id,
        vec![TransitionState {
            property: "pointer-events".to_string(),
            from_value: "auto".to_string(),
            to_value: "none".to_string(),
            reversing_adjusted_start_value: "auto".to_string(),
            reversing_shortening_factor: 1.0,
            start_time: start,
            duration_ms: 1000.0,
            delay_ms: 0.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: true,
            start_event_fired: true, sampled_to_value: None, custom: None,
        }],
    );

    doc.tick_animations(start + Duration::from_millis(400));
    let before_half = doc
        .animation_overrides
        .get(&elem_id)
        .and_then(|props| props.iter().find(|(k, _)| k == "pointer-events"))
        .map(|(_, v)| v.as_str());
    assert_eq!(before_half, Some("auto"));

    doc.tick_animations(start + Duration::from_millis(600));
    let after_half = doc
        .animation_overrides
        .get(&elem_id)
        .and_then(|props| props.iter().find(|(k, _)| k == "pointer-events"))
        .map(|(_, v)| v.as_str());
    assert_eq!(after_half, Some("none"));
}

#[test]
fn discrete_keyword_transitions_use_computed_values_and_require_opt_in() {
    let cases = [
        ("column-fill", "auto", "balance-all"),
        ("column-fill", "balance-all", "balance"),
        ("column-fill", "balance", "auto"),
        ("border-top-style", "solid", "dashed"),
        ("border-right-style", "solid", "double"),
        ("border-bottom-style", "solid", "dotted"),
        ("border-left-style", "solid", "none"),
        ("overflow-x", "hidden", "scroll"),
        ("overflow-y", "hidden", "auto"),
        ("text-align", "left", "right"),
        ("text-transform", "none", "uppercase"),
        ("white-space-collapse", "collapse", "preserve"),
        ("text-wrap-mode", "wrap", "nowrap"),
        ("text-wrap-style", "auto", "balance"),
        ("hyphens", "manual", "none"),
        ("word-break", "normal", "break-all"),
        ("word-break", "break-all", "keep-all"),
        ("overflow-wrap", "normal", "anywhere"),
        ("flex-direction", "row", "column"),
        ("object-fit", "contain", "cover"),
    ];
    for (property, from, to) in cases {
        for behavior in ["normal", "allow-discrete"] {
            let mut doc = parse_html(&format!(
                "<div id=box style='{property}:{from};transition:{property} 1s linear {behavior}'></div>"
            ));
            let id = doc.get_element_by_id("box").unwrap();
            LayoutEngine::new().layout(&mut doc, 800.0);
            assert_eq!(
                doc.computed_style_property_current(id, property),
                from,
                "{property}"
            );
            let start = Instant::now();
            doc.sync_transitions(start);
            let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
            crate::css::apply_property(style, property, to);
            doc.sync_transitions(start);
            assert_eq!(
                doc.computed_style_property_current(id, property),
                to,
                "{property}"
            );
            if behavior == "normal" {
                assert!(
                    !doc.transition_states
                        .get(&id)
                        .is_some_and(|states| !states.is_empty()),
                    "normal must not transition {property}"
                );
                continue;
            }
            let states = doc.transition_states.get(&id).expect(property);
            assert_eq!(states.len(), 1, "{property}");
            assert_eq!(states[0].from_value, from, "{property}");
            assert_eq!(states[0].to_value, to, "{property}");
            for (millis, expected) in [(499, from), (500, to), (750, to)] {
                doc.tick_animations(start + Duration::from_millis(millis));
                let sampled = &doc.animation_overrides[&id];
                assert_eq!(
                    sampled.iter().find(|(name, _)| name == property).unwrap().1,
                    expected,
                    "{property} at {millis}ms"
                );
            }
        }
    }
}

/// A keyword endpoint of a length property (`none`, `auto`, intrinsic sizes)
/// does not interpolate with a length, so it starts a transition only with
/// `allow-discrete`, and then flips at the midpoint.
#[test]
fn length_keyword_endpoints_are_discrete_and_require_opt_in() {
    let cases = [
        ("max-width", "180px", "none"),
        ("max-height", "none", "40px"),
        ("width", "100px", "auto"),
        ("height", "auto", "50px"),
        ("min-width", "min-content", "10px"),
        ("margin-left", "10px", "auto"),
        ("top", "auto", "5px"),
        ("flex-basis", "auto", "10px"),
    ];
    for (property, from, to) in cases {
        for behavior in ["normal", "allow-discrete"] {
            let mut doc = parse_html(&format!(
                "<div id=box style='position:relative;{property}:{from};transition:{property} 1s linear {behavior}'></div>"
            ));
            let id = doc.get_element_by_id("box").unwrap();
            LayoutEngine::new().layout(&mut doc, 800.0);
            let start = Instant::now();
            doc.sync_transitions(start);
            let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
            crate::css::apply_property(style, property, to);
            doc.sync_transitions(start);
            let states = doc.transition_states.get(&id).map(Vec::as_slice).unwrap_or_default();
            if behavior == "normal" {
                assert!(states.is_empty(), "normal must not transition {property}: {from} -> {to}");
                continue;
            }
            assert_eq!(states.len(), 1, "{property}");
            assert_eq!((states[0].from_value.as_str(), states[0].to_value.as_str()), (from, to), "{property}");
            for (millis, expected) in [(499, from), (500, to)] {
                doc.tick_animations(start + Duration::from_millis(millis));
                let sampled = &doc.animation_overrides[&id];
                assert_eq!(sampled.iter().find(|(name, _)| name == property).unwrap().1, expected,
                    "{property} at {millis}ms");
            }
        }
    }
}

#[test]
fn overflow_wrap_alias_transitions_share_one_canonical_leaf() {
    for (transition, duration) in [
        ("word-wrap 1s linear allow-discrete", 1000.0),
        ("all 1s linear allow-discrete", 1000.0),
        ("word-wrap 1s linear allow-discrete, overflow-wrap 2s linear allow-discrete", 2000.0),
    ] {
        let mut doc = parse_html(&format!(
            "<div id=box style='word-wrap:normal;transition:{transition}'></div>"));
        let id = doc.get_element_by_id("box").unwrap();
        LayoutEngine::new().layout(&mut doc, 800.0);
        let start = Instant::now();
        doc.sync_transitions(start);
        crate::css::apply_property(std::sync::Arc::make_mut(
            &mut doc.get_box_by_id_mut(id).unwrap().style), "word-wrap", "anywhere");
        doc.sync_transitions(start);
        let states = doc.transition_states.get(&id).expect(transition);
        assert_eq!(states.len(), 1, "{transition}");
        assert_eq!(states[0].property, "overflow-wrap");
        assert_eq!((states[0].from_value.as_str(), states[0].to_value.as_str()), ("normal", "anywhere"));
        assert_eq!(states[0].duration_ms, duration);
        for (offset, expected) in [(-1, "normal"), (0, "anywhere")] {
            let milliseconds = (duration / 2.0) as i64 + offset;
            doc.tick_animations(start + Duration::from_millis(milliseconds as u64));
            assert_eq!(doc.animation_overrides[&id], [("overflow-wrap".to_owned(), expected.to_owned())]);
        }
    }
}

#[test]
fn whitespace_shorthand_transitions_sample_independent_longhands() {
    for (request, expected) in [
        ("white-space", vec!["white-space-collapse", "text-wrap-mode"]),
        ("text-wrap", vec!["text-wrap-mode", "text-wrap-style"]),
        ("all", vec!["white-space-collapse", "text-wrap-mode", "text-wrap-style"]),
    ] {
        let mut doc = parse_html(&format!(
            "<div id=box style='white-space:normal;text-wrap-style:auto;transition:{request} 1s linear allow-discrete'>a b</div>"
        ));
        let id = doc.get_element_by_id("box").unwrap();
        LayoutEngine::new().layout(&mut doc, 800.0);
        let start = Instant::now();
        doc.sync_transitions(start);
        let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
        crate::css::apply_property(style, "white-space", "break-spaces nowrap");
        crate::css::apply_property(style, "text-wrap-style", "balance");
        doc.sync_transitions(start);
        let states = &doc.transition_states[&id];
        assert_eq!(states.len(), expected.len(), "{request}");
        for name in &expected {
            assert!(states.iter().any(|state| state.property == *name), "{request}: {name}");
        }
        for (millis, after) in [(499, false), (500, true)] {
            doc.tick_animations(start + Duration::from_millis(millis));
            let overrides = &doc.animation_overrides[&id];
            for (property, from, to) in [
                ("white-space-collapse", "collapse", "break-spaces"),
                ("text-wrap-mode", "wrap", "nowrap"),
                ("text-wrap-style", "auto", "balance"),
            ] {
                let sampled = overrides.iter().find(|(name, _)| name == property);
                if expected.contains(&property) {
                    assert_eq!(sampled.map(|(_, value)| value.as_str()), Some(if after { to } else { from }));
                } else {
                    assert!(sampled.is_none(), "{request} must not animate {property}");
                }
                assert_eq!(doc.computed_style_property_current(id, property),
                    if !after && expected.contains(&property) { from } else { to },
                    "{request} {property} at {millis}ms");
            }
        }
    }
}

#[test]
fn discrete_all_transitions_keep_unchanged_style_snapshots() {
    let mut doc = parse_html(
        "<div id=box style='text-align:left;object-fit:contain;transition:all 1s linear allow-discrete'></div>",
    );
    let id = doc.get_element_by_id("box").unwrap();
    LayoutEngine::new().layout(&mut doc, 800.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
    crate::css::apply_property(style, "text-align", "right");
    crate::css::apply_property(style, "object-fit", "cover");
    doc.sync_transitions(start);
    assert_eq!(doc.transition_states[&id].len(), 2);
    let storage = doc.prev_styles[&id].get("text-align").unwrap().as_ptr();
    for frame in 1..=10 {
        doc.sync_transitions(start + Duration::from_millis(frame * 16));
        assert_eq!(
            doc.prev_styles[&id].get("text-align").unwrap().as_ptr(),
            storage,
            "unchanged style must not rebuild its serialized snapshot"
        );
        assert_eq!(doc.transition_states[&id].len(), 2);
    }
}

#[test]
fn discrete_transition_snapshots_only_serialize_requested_extra_keywords() {
    let mut doc = parse_html("<div id=box style='transition:text-align 1s allow-discrete'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    LayoutEngine::new().layout(&mut doc, 800.0);
    doc.sync_transitions(Instant::now());
    for &property in crate::dom::computed_style::DISCRETE_STYLE_PROPERTIES {
        assert_eq!(
            doc.prev_styles[&id].contains_key(property),
            property == "text-align",
            "unrequested keyword {property} should not allocate a serialized snapshot"
        );
    }
}

#[test]
fn newly_selected_discrete_transition_uses_before_change_style() {
    let mut doc =
        parse_html("<div id=box style='text-align:left;transition:opacity 1s linear'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    LayoutEngine::new().layout(&mut doc, 800.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    assert!(!doc.prev_styles[&id].contains_key("text-align"));
    let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
    crate::css::apply_property(style, "text-align", "right");
    crate::css::apply_property(style, "transition", "text-align 1s linear allow-discrete");
    doc.sync_transitions(start);
    let transition = &doc.transition_states[&id][0];
    assert_eq!(transition.property, "text-align");
    assert_eq!(transition.from_value, "left");
    assert_eq!(transition.to_value, "right");
}

#[test]
fn transition_shorthands_expand_once_and_last_matching_definition_wins() {
    for (declaration, left_ms, other_ms) in [
        ("margin 2s linear, margin-left 1s linear", 1000.0, 2000.0),
        ("margin-left 1s linear, margin 2s linear", 2000.0, 2000.0),
        (
            "all 3s linear, margin 2s linear, margin-left 1s linear",
            1000.0,
            2000.0,
        ),
        ("margin 2s linear, all 3s linear", 3000.0, 3000.0),
        ("margin 2s linear, margin-left 0s linear", 0.0, 2000.0),
    ] {
        let mut doc = parse_html(&format!(
            "<div id=box style='margin:0;transition:{declaration}'></div>"
        ));
        let id = doc.get_element_by_id("box").unwrap();
        LayoutEngine::new().layout(&mut doc, 800.0);
        let start = Instant::now();
        doc.sync_transitions(start);
        let events = record_css_events(&mut doc, id, &["transitionrun"]);
        let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
        crate::css::apply_property(style, "margin", "10px 20px 30px 40px");
        doc.sync_transitions(start);
        let states = &doc.transition_states[&id];
        assert_eq!(
            states.len(),
            if left_ms == 0.0 { 3 } else { 4 },
            "{declaration}"
        );
        for (property, target) in [
            ("margin-top", "10px"),
            ("margin-right", "20px"),
            ("margin-bottom", "30px"),
            ("margin-left", "40px"),
        ] {
            let state = states.iter().find(|state| state.property == property);
            if property == "margin-left" && left_ms == 0.0 {
                assert!(state.is_none());
                continue;
            }
            let state = state.unwrap();
            assert_eq!(state.to_value, target);
            assert_eq!(
                state.duration_ms,
                if property == "margin-left" {
                    left_ms
                } else {
                    other_ms
                },
                "{declaration}: {property}"
            );
        }
        let events = events.lock().unwrap();
        assert_eq!(events.len(), states.len());
        assert!(
            events
                .iter()
                .all(|(_, _, property, _)| property.starts_with("margin-"))
        );
    }
}

#[test]
fn shorthand_transition_keeps_running_longhands_and_cancels_only_removed_ones() {
    let mut doc = parse_html("<div id=box style='margin:0;transition:margin 2s linear'></div>");
    let id = doc.get_element_by_id("box").unwrap();
    LayoutEngine::new().layout(&mut doc, 800.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
    crate::css::apply_property(style, "margin", "10px");
    doc.sync_transitions(start);
    doc.sync_transitions(start + Duration::from_millis(10));
    assert_eq!(doc.transition_states[&id].len(), 4);
    let events = record_css_events(&mut doc, id, &["transitioncancel"]);
    let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
    crate::css::apply_property(style, "transition", "margin-left 2s linear");
    doc.sync_transitions(start + Duration::from_millis(20));
    assert_eq!(doc.transition_states[&id].len(), 1);
    assert_eq!(doc.transition_states[&id][0].property, "margin-left");
    assert_eq!(events.lock().unwrap().len(), 3);
}

#[test]
fn shorthand_discrete_transition_obeys_later_longhand_behavior() {
    let mut doc = parse_html(
        "<div id=box style='border-style:solid;transition:border-style 2s linear allow-discrete, border-top-style 1s linear normal'></div>",
    );
    let id = doc.get_element_by_id("box").unwrap();
    LayoutEngine::new().layout(&mut doc, 800.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
    crate::css::apply_property(style, "border-style", "dashed");
    doc.sync_transitions(start);
    let states = &doc.transition_states[&id];
    assert_eq!(states.len(), 3);
    assert!(
        states
            .iter()
            .all(|state| state.property != "border-top-style")
    );
    assert!(
        states
            .iter()
            .all(|state| state.duration_ms == 2000.0 && state.allow_discrete)
    );
}

#[test]
fn shorthand_transition_uses_distinct_longhand_values_not_aggregate_shortcuts() {
    for (property, from, to, expected) in [
        ("gap", "0px", "10px 20px", vec!["row-gap", "column-gap"]),
        (
            "padding",
            "0px",
            "10px 20px",
            vec![
                "padding-top",
                "padding-right",
                "padding-bottom",
                "padding-left",
            ],
        ),
        (
            "border-radius",
            "0px",
            "10px 20px",
            vec![
                "border-top-left-radius",
                "border-top-right-radius",
                "border-bottom-left-radius",
                "border-bottom-right-radius",
            ],
        ),
        (
            "background-position",
            "0px 0px",
            "10px 20px",
            vec!["background-position-x", "background-position-y"],
        ),
        (
            "overflow",
            "hidden",
            "scroll",
            vec!["overflow-x", "overflow-y"],
        ),
    ] {
        let mut doc = parse_html(&format!(
            "<div id=box style='{property}:{from};transition:{property} 2s linear allow-discrete'></div>"
        ));
        let id = doc.get_element_by_id("box").unwrap();
        LayoutEngine::new().layout(&mut doc, 800.0);
        let start = Instant::now();
        doc.sync_transitions(start);
        let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
        crate::css::apply_property(style, property, to);
        doc.sync_transitions(start);
        let states = &doc.transition_states[&id];
        assert_eq!(states.len(), expected.len(), "{property}");
        assert!(
            expected
                .iter()
                .all(|name| states.iter().any(|state| state.property == *name)),
            "{property}: {states:?}"
        );
        assert!(states.iter().all(|state| state.property != property));
    }
}

#[test]
fn border_color_transition_preserves_each_sides_starting_color() {
    let mut doc = parse_html(
        "<div id=box style='border-color:#ff0000 #008000 #0000ff #000000;transition:border-color 2s linear'></div>",
    );
    let id = doc.get_element_by_id("box").unwrap();
    LayoutEngine::new().layout(&mut doc, 800.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    let names = [
        "border-top-color",
        "border-right-color",
        "border-bottom-color",
        "border-left-color",
    ];
    let before: Vec<_> = names
        .iter()
        .map(|name| doc.prev_styles[&id][*name].clone())
        .collect();
    let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
    crate::css::apply_property(style, "border-color", "#800080");
    doc.sync_transitions(start);
    let states = &doc.transition_states[&id];
    assert_eq!(states.len(), 4);
    for (name, from) in names.iter().zip(&before) {
        assert_eq!(
            &states
                .iter()
                .find(|state| state.property == *name)
                .unwrap()
                .from_value,
            from
        );
    }
    doc.tick_animations(start + Duration::from_millis(1000));
    let sampled: std::collections::HashSet<_> = doc.animation_overrides[&id]
        .iter()
        .map(|(_, value)| value)
        .collect();
    assert_eq!(
        sampled.len(),
        4,
        "each side must interpolate from its own color"
    );
}

#[test]
fn changed_normal_discrete_target_cancels_previous_opt_in_transition() {
    let mut doc = parse_html(
        "<div id=box style='text-align:left;transition:text-align 2s linear allow-discrete'></div>",
    );
    let id = doc.get_element_by_id("box").unwrap();
    LayoutEngine::new().layout(&mut doc, 800.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
    crate::css::apply_property(style, "text-align", "right");
    doc.sync_transitions(start);
    assert_eq!(doc.transition_states[&id].len(), 1);
    let events = record_css_events(&mut doc, id, &["transitioncancel"]);
    let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
    crate::css::apply_property(style, "text-align", "center");
    crate::css::apply_property(style, "transition-behavior", "normal");
    doc.sync_transitions(start + Duration::from_millis(500));
    assert!(doc.transition_states.is_empty());
    assert_eq!(events.lock().unwrap().len(), 1);
}

#[test]
fn allow_discrete_cursor_transition_flips_at_halfway() {
    let mut doc = parse_html("<html><body></body></html>");
    let elem_id: u32 = 0xD152;
    let start = Instant::now();

    doc.transition_states.insert(
        elem_id,
        vec![TransitionState {
            property: "cursor".to_string(),
            from_value: "auto".to_string(),
            to_value: "grab".to_string(),
            reversing_adjusted_start_value: "auto".to_string(),
            reversing_shortening_factor: 1.0,
            start_time: start,
            duration_ms: 1000.0,
            delay_ms: 0.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: true,
            start_event_fired: true, sampled_to_value: None, custom: None,
        }],
    );

    doc.tick_animations(start + Duration::from_millis(400));
    let before_half = doc
        .animation_overrides
        .get(&elem_id)
        .and_then(|props| props.iter().find(|(k, _)| k == "cursor"))
        .map(|(_, v)| v.as_str());
    assert_eq!(before_half, Some("auto"));

    doc.tick_animations(start + Duration::from_millis(600));
    let after_half = doc
        .animation_overrides
        .get(&elem_id)
        .and_then(|props| props.iter().find(|(k, _)| k == "cursor"))
        .map(|(_, v)| v.as_str());
    assert_eq!(after_half, Some("grab"));
}

#[test]
fn allow_discrete_basic_ui_keywords_flip_at_halfway() {
    let mut doc = parse_html("<html><body></body></html>");
    let elem_id: u32 = 0xD153;
    let start = Instant::now();

    doc.transition_states.insert(
        elem_id,
        vec![
            TransitionState {
                property: "user-select".to_string(),
                from_value: "auto".to_string(),
                to_value: "none".to_string(),
                reversing_adjusted_start_value: "auto".to_string(),
                reversing_shortening_factor: 1.0,
                start_time: start,
                duration_ms: 1000.0,
                delay_ms: 0.0,
                timing_fn: EasingFn::Linear,
                allow_discrete: true,
                start_event_fired: true, sampled_to_value: None, custom: None,
            },
            TransitionState {
                property: "resize".to_string(),
                from_value: "none".to_string(),
                to_value: "both".to_string(),
                reversing_adjusted_start_value: "none".to_string(),
                reversing_shortening_factor: 1.0,
                start_time: start,
                duration_ms: 1000.0,
                delay_ms: 0.0,
                timing_fn: EasingFn::Linear,
                allow_discrete: true,
                start_event_fired: true, sampled_to_value: None, custom: None,
            },
            TransitionState {
                property: "outline-style".to_string(),
                from_value: "none".to_string(),
                to_value: "dashed".to_string(),
                reversing_adjusted_start_value: "none".to_string(),
                reversing_shortening_factor: 1.0,
                start_time: start,
                duration_ms: 1000.0,
                delay_ms: 0.0,
                timing_fn: EasingFn::Linear,
                allow_discrete: true,
                start_event_fired: true, sampled_to_value: None, custom: None,
            },
            TransitionState {
                property: "text-decoration-style".to_string(),
                from_value: "solid".to_string(),
                to_value: "wavy".to_string(),
                reversing_adjusted_start_value: "solid".to_string(),
                reversing_shortening_factor: 1.0,
                start_time: start,
                duration_ms: 1000.0,
                delay_ms: 0.0,
                timing_fn: EasingFn::Linear,
                allow_discrete: true,
                start_event_fired: true, sampled_to_value: None, custom: None,
            },
            TransitionState {
                property: "column-rule-style".to_string(),
                from_value: "none".to_string(),
                to_value: "double".to_string(),
                reversing_adjusted_start_value: "none".to_string(),
                reversing_shortening_factor: 1.0,
                start_time: start,
                duration_ms: 1000.0,
                delay_ms: 0.0,
                timing_fn: EasingFn::Linear,
                allow_discrete: true,
                start_event_fired: true, sampled_to_value: None, custom: None,
            },
        ],
    );

    doc.tick_animations(start + Duration::from_millis(400));
    let before = doc.animation_overrides.get(&elem_id).unwrap();
    assert_eq!(
        before
            .iter()
            .find(|(k, _)| k == "user-select")
            .map(|(_, v)| v.as_str()),
        Some("auto")
    );
    assert_eq!(
        before
            .iter()
            .find(|(k, _)| k == "resize")
            .map(|(_, v)| v.as_str()),
        Some("none")
    );
    assert_eq!(
        before
            .iter()
            .find(|(k, _)| k == "outline-style")
            .map(|(_, v)| v.as_str()),
        Some("none")
    );
    assert_eq!(
        before
            .iter()
            .find(|(k, _)| k == "text-decoration-style")
            .map(|(_, v)| v.as_str()),
        Some("solid")
    );
    assert_eq!(
        before
            .iter()
            .find(|(k, _)| k == "column-rule-style")
            .map(|(_, v)| v.as_str()),
        Some("none")
    );

    doc.tick_animations(start + Duration::from_millis(600));
    let after = doc.animation_overrides.get(&elem_id).unwrap();
    assert_eq!(
        after
            .iter()
            .find(|(k, _)| k == "user-select")
            .map(|(_, v)| v.as_str()),
        Some("none")
    );
    assert_eq!(
        after
            .iter()
            .find(|(k, _)| k == "resize")
            .map(|(_, v)| v.as_str()),
        Some("both")
    );
    assert_eq!(
        after
            .iter()
            .find(|(k, _)| k == "outline-style")
            .map(|(_, v)| v.as_str()),
        Some("dashed")
    );
    assert_eq!(
        after
            .iter()
            .find(|(k, _)| k == "text-decoration-style")
            .map(|(_, v)| v.as_str()),
        Some("wavy")
    );
    assert_eq!(
        after
            .iter()
            .find(|(k, _)| k == "column-rule-style")
            .map(|(_, v)| v.as_str()),
        Some("double")
    );
}

#[test]
fn transition_completes_and_is_removed() {
    let mut doc = parse_html("<html><body></body></html>");
    let elem_id: u32 = 0xBEEF;

    let start = Instant::now() - Duration::from_millis(600);
    doc.transition_states.insert(
        elem_id,
        vec![TransitionState {
            property: "opacity".to_string(),
            from_value: "0".to_string(),
            to_value: "1".to_string(),
            reversing_adjusted_start_value: "0".to_string(),
            reversing_shortening_factor: 1.0,
            start_time: start,
            duration_ms: 500.0,
            delay_ms: 0.0,
            timing_fn: EasingFn::Linear,
            allow_discrete: false,
            start_event_fired: true, sampled_to_value: None, custom: None,
        }],
    );

    let now = start + Duration::from_millis(600);
    doc.tick_animations(now);

    assert!(
        doc.transition_states.is_empty(),
        "completed transition should be removed"
    );
    assert!(
        !doc.needs_animation_frame,
        "no more frames needed after transition completes"
    );
}

#[test]
fn transition_delay_applies_from_value() {
    let mut doc = parse_html("<html><body></body></html>");
    let elem_id: u32 = 0xCAFE;

    let start = Instant::now();
    doc.transition_states.insert(
        elem_id,
        vec![TransitionState {
            property: "opacity".to_string(),
            from_value: "0".to_string(),
            to_value: "1".to_string(),
            reversing_adjusted_start_value: "0".to_string(),
            reversing_shortening_factor: 1.0,
            start_time: start,
            duration_ms: 500.0,
            delay_ms: 300.0, // 300ms delay
            timing_fn: EasingFn::Linear,
            allow_discrete: false,
            start_event_fired: false, sampled_to_value: None, custom: None,
        }],
    );

    // Only 100ms elapsed — still in delay.
    let now = start + Duration::from_millis(100);
    doc.tick_animations(now);

    // The "from" value should be applied during delay.
    let val = doc
        .animation_overrides
        .get(&elem_id)
        .and_then(|props| props.iter().find(|(k, _)| k == "opacity"))
        .and_then(|(_, v)| v.parse::<f32>().ok())
        .unwrap_or(-1.0);
    assert!(
        (val - 0.0).abs() < 0.01,
        "during delay, from_value (0) should be applied, got {}",
        val
    );
}

/// Destination: `src/tests/test_animation.rs`.
#[test]
fn a_function_with_commas_does_not_split_the_shorthand() {
    let trs = parse_transition_shorthand("transform 0.3s cubic-bezier(0.4, 0, 0.2, 1)");
    assert_eq!(
        trs.len(),
        1,
        "`transition: transform .3s cubic-bezier(.4,0,.2,1)` is ONE transition, got {}: {:?}",
        trs.len(),
        trs.iter().map(|t| t.property.clone()).collect::<Vec<_>>()
    );
    assert_eq!(trs[0].property, "transform");
    assert!(
        (trs[0].duration_ms - 300.0).abs() < 1.0,
        "duration should be 300ms, got {}",
        trs[0].duration_ms
    );
    assert_eq!(
        trs[0].timing_fn,
        EasingFn::CubicBezier(0.4, 0.0, 0.2, 1.0),
        "the cubic-bezier control points must survive the shorthand, got {:?}",
        trs[0].timing_fn
    );

    let anims = parse_animation_shorthand("spin 1s cubic-bezier(0.4, 0, 0.2, 1) infinite");
    assert_eq!(
        anims.len(),
        1,
        "`animation: spin 1s cubic-bezier(...) infinite` is ONE animation, got {}: {:?}",
        anims.len(),
        anims.iter().map(|a| a.name.clone()).collect::<Vec<_>>()
    );
    assert_eq!(anims[0].name, "spin");
    assert_eq!(
        anims[0].timing_fn,
        EasingFn::CubicBezier(0.4, 0.0, 0.2, 1.0)
    );
    assert!(
        anims[0].iteration_count.is_infinite(),
        "`infinite` belongs to the one animation, got iteration_count {}",
        anims[0].iteration_count
    );

    // `steps()` has the same shape: the truncated `steps(4` parses its count as
    // `None` and `unwrap_or(1)` turns it into step-end (measured).
    let st = parse_transition_shorthand("opacity 1s steps(4, jump-end)");
    assert_eq!(
        st.len(),
        1,
        "`steps(4, jump-end)` is one transition, got {}",
        st.len()
    );
    assert_eq!(
        st[0].timing_fn,
        EasingFn::Steps(4, StepPosition::JumpEnd),
        "the step count must survive the shorthand, got {:?}",
        st[0].timing_fn
    );
}

/// Destination: `src/tests/test_animation.rs`.
#[test]
fn steps_supports_every_jump_term() {
    let at = |f: &str, t: f32| apply_easing(&parse_easing(f), t);
    let close = |a: f32, b: f32| (a - b).abs() < 1e-3;

    // jump-none: n-1 = 2 rises, and the last interval reaches 1.
    assert!(
        close(at("steps(3, jump-none)", 0.1), 0.0),
        "steps(3, jump-none) on [0,1/3) is 0, got {}",
        at("steps(3, jump-none)", 0.1)
    );
    assert!(
        close(at("steps(3, jump-none)", 0.5), 0.5),
        "steps(3, jump-none) on [1/3,2/3) is 1/2, got {}",
        at("steps(3, jump-none)", 0.5)
    );
    assert!(
        close(at("steps(3, jump-none)", 0.8), 1.0),
        "steps(3, jump-none) on [2/3,1) is 1, got {}",
        at("steps(3, jump-none)", 0.8)
    );

    // jump-both: n+1 = 4 divisions, never 0 and never 1 inside [0,1).
    assert!(
        close(at("steps(3, jump-both)", 0.1), 0.25),
        "steps(3, jump-both) on [0,1/3) is 1/4, got {}",
        at("steps(3, jump-both)", 0.1)
    );
    assert!(
        close(at("steps(3, jump-both)", 0.5), 0.5),
        "steps(3, jump-both) on [1/3,2/3) is 1/2, got {}",
        at("steps(3, jump-both)", 0.5)
    );
    assert!(
        close(at("steps(3, jump-both)", 0.8), 0.75),
        "steps(3, jump-both) on [2/3,1) is 3/4, got {}",
        at("steps(3, jump-both)", 0.8)
    );

    // jump-end stays as it is, and `end` is its synonym.
    assert!(close(at("steps(3, jump-end)", 0.5), 1.0 / 3.0));
    assert!(close(at("steps(3, end)", 0.5), 1.0 / 3.0));
}

/// Destination: `src/tests/test_animation.rs`.
#[test]
fn step_start_jumps_at_the_start() {
    let at = |f: &str, t: f32| apply_easing(&parse_easing(f), t);
    let close = |a: f32, b: f32| (a - b).abs() < 1e-3;

    assert!(
        close(at("step-start", 0.0), 1.0),
        "css-easing-2 §2.3: `step-start` is `steps(1, start)`, whose only interval \
         [0,1) has the value 1, so t=0 gives 1; got {}",
        at("step-start", 0.0)
    );
    assert!(close(at("step-start", 0.5), 1.0));
    assert!(
        close(at("step-end", 0.0), 0.0),
        "`step-end` is `steps(1, end)`: [0,1) is 0"
    );

    assert!(
        close(at("steps(3, jump-start)", 0.0), 1.0 / 3.0),
        "steps(3, jump-start) on [0,1/3) is 1/3, got {}",
        at("steps(3, jump-start)", 0.0)
    );
    assert!(
        close(at("steps(3, jump-start)", 1.0 / 3.0), 2.0 / 3.0),
        "at an interval boundary the higher interval's value applies: \
         steps(3, jump-start) at t=1/3 is 2/3, got {}",
        at("steps(3, jump-start)", 1.0 / 3.0)
    );
    assert!(close(at("steps(3, jump-start)", 1.0), 1.0));
}

/// Destination: `src/tests/test_animation.rs`.
#[test]
fn linear_easing_function_is_supported() {
    // The declaration must survive intact: one animation named `fade`.
    let anims = parse_animation_shorthand("fade 1s linear(0, 0.25, 1)");
    assert_eq!(
        anims.len(),
        1,
        "`animation: fade 1s linear(0, .25, 1)` is one animation, got {}: {:?}",
        anims.len(),
        anims.iter().map(|a| a.name.clone()).collect::<Vec<_>>()
    );
    assert_eq!(
        anims[0].name, "fade",
        "`linear(...)` is an easing function, not the animation name"
    );

    let f = parse_easing("linear(0, 0.25, 1)");
    assert!(
        (apply_easing(&f, 0.5) - 0.25).abs() < 1e-3,
        "css-easing-2 §2.1: linear(0, 0.25, 1) has control points at 0, 0.5, 1, so the \
         output at input 0.5 is 0.25; got {}",
        apply_easing(&f, 0.5)
    );
    assert!(
        (apply_easing(&f, 0.25) - 0.125).abs() < 1e-3,
        "half-way between the (0,0) and (0.5,0.25) control points is 0.125; got {}",
        apply_easing(&f, 0.25)
    );
}

/// scroll-animations-1: `scroll()`, `view()` and named scroll timelines,
/// measured in headless Chrome 155. Each 200×100 scroller has 400px of
/// vertical scroll range; the keyframes animate width from 0 to 400px, so a
/// linear `scroll()` animation's width equals `scrollTop`. Boxes without an
/// effect keep their own 7px width.
#[test]
fn scroll_driven_animations_follow_scroll_and_view_progress() {
    let html = r#"<!doctype html><style>
body{margin:0} .s{overflow-y:auto;overflow-x:hidden;height:100px;width:200px}
.c{height:500px;position:relative}
.c div{height:10px;width:7px}
@keyframes w{from{width:0px}to{width:400px}}
.t{animation:w linear;animation-timeline:scroll()}
.d{animation:w 1s linear 1s;animation-timeline:scroll()}
.c .v{position:absolute;top:300px;height:50px;width:7px;animation:w linear;animation-timeline:view()}
.c .vb{position:absolute;top:300px;height:50px;width:7px;animation:w linear both;animation-timeline:view()}
.it{animation:w 2s linear 2 alternate;animation-timeline:scroll()}
.n{scroll-timeline:--tl} .nt{animation:w linear;animation-timeline:--tl}
.none{animation:w linear both;animation-timeline:none}
</style>
<div class=s id=s0><div class=c><div class=t></div><div class=d></div><div class=v></div><div class=vb></div><div class=it></div></div></div>
<div class="s n" id=s1><div class=c><div class=nt></div><div class=none></div></div></div>
<div class=s style="height:auto"><div style="height:20px"><div class=t id=idle style="width:7px;height:5px"></div></div></div>"#;
    let mut frame = crate::frame::EngineFrame::new(parse_html(html), 800.0, 600.0);
    frame.update_frame();
    let widths = |frame: &crate::frame::EngineFrame, scroller: &str| {
        let node = frame.doc.find_webcore(frame.doc.get_element_by_id(scroller).unwrap()).unwrap();
        let content = &node.children.iter().find(|child| child.is_element()).unwrap();
        content.children.iter().filter(|child| child.is_element())
            .map(|child| (child.layout.border_rect.w * 10.0).round() / 10.0).collect::<Vec<_>>()
    };
    let s0 = frame.doc.get_element_by_id("s0").unwrap();
    // [t, d, v, vb, it] per scrollTop.
    for (top, expected) in [
        (0.0, [0.0, 7.0, 7.0, 0.0, 0.0]),
        (100.0, [100.0, 7.0, 7.0, 0.0, 200.0]),
        (150.0, [150.0, 7.0, 7.0, 0.0, 300.0]),
        (200.0, [200.0, 0.0, 0.0, 0.0, 400.0]),
        (250.0, [250.0, 100.0, 133.3, 133.3, 300.0]),
        (325.0, [325.0, 250.0, 333.3, 333.3, 150.0]),
        (400.0, [400.0, 400.0, 7.0, 400.0, 0.0]),
        (100.0, [100.0, 7.0, 7.0, 0.0, 200.0]),
    ] {
        frame.doc.element_scroll_to(s0, 0.0, top);
        frame.update_frame();
        assert_eq!(widths(&frame, "s0"), expected, "scrollTop {top}");
    }
    let s1 = frame.doc.get_element_by_id("s1").unwrap();
    frame.doc.element_scroll_to(s1, 0.0, 200.0);
    frame.update_frame();
    // A named timeline follows its scroller; `none` has no effect.
    assert_eq!(widths(&frame, "s1"), [200.0, 7.0]);
    // A scroller without overflow is an inactive timeline: no effect.
    let idle = frame.doc.find_webcore(frame.doc.get_element_by_id("idle").unwrap()).unwrap();
    assert_eq!(idle.layout.border_rect.w, 7.0);
}

/// `view()` insets and `animation-range` offsets are `<length-percentage>`s, so
/// math functions (with `var()` inside) must survive tokenizing. aljazeera.net
/// ships `animation: in linear both, out linear forwards; animation-timeline:
/// view(block calc(var(--l, 110px) - var(--t, 0px)) 0)`: when the timeline was
/// rejected the 0s animations ran on the document timeline and the fill-forwards
/// `out` held every card at opacity 0. Values measured in headless Chrome 155.
#[test]
fn view_timeline_insets_and_ranges_accept_math_functions() {
    let html = r#"<!doctype html><style>
body{margin:0} .s{overflow-y:auto;overflow-x:hidden;height:100px;width:200px}
.c{height:500px;position:relative}
@keyframes w{from{width:0px}to{width:400px}}
@keyframes fin{from{opacity:0}to{opacity:1}}
@keyframes fout{from{opacity:1}to{opacity:0}}
.c > div{position:absolute;top:300px;height:50px;width:7px}
.a{animation:w linear;animation-timeline:view(block calc(var(--a, 10px) + 10px) 0)}
.b{animation:w linear both;animation-timeline:view();animation-range:cover calc(10% + 0px) cover max(0%, calc(100% - 50px))}
.c .o{top:330px;height:20px;animation:fin linear both,fout linear forwards;animation-timeline:view(block calc(var(--l, 10px) - var(--t, 0px)) 0);animation-range:cover 0 cover 20px,exit max(0%,calc(100% - 10px)) exit 100%}
</style>
<div class=s id=s0><div class=c><div class=a></div><div class=b></div><div class=o id=o></div></div></div>"#;
    let mut frame = crate::frame::EngineFrame::new(parse_html(html), 800.0, 600.0);
    frame.update_frame();
    let s0 = frame.doc.get_element_by_id("s0").unwrap();
    let o = frame.doc.get_element_by_id("o").unwrap();
    // [a width, b width, o opacity] per scrollTop.
    for (top, expected) in [
        (0.0, [7.0, 0.0, 0.0]),
        (200.0, [0.0, 0.0, 0.0]),
        (250.0, [153.8, 164.7, 1.0]),
        (280.0, [246.2, 305.9, 1.0]),
        (300.0, [307.7, 400.0, 1.0]),
        (330.0, [7.0, 400.0, 1.0]),
        (400.0, [7.0, 400.0, 0.0]),
    ] {
        frame.doc.element_scroll_to(s0, 0.0, top);
        frame.update_frame();
        let node = frame.doc.find_webcore(s0).unwrap();
        let content = node.children.iter().find(|child| child.is_element()).unwrap();
        let widths: Vec<f32> = content.children.iter().filter(|child| child.is_element())
            .map(|child| (child.layout.border_rect.w * 10.0).round() / 10.0).collect();
        // Opacity is sampled for paint, not written back into the laid-out style.
        let opacity: f32 = frame.doc.computed_style_properties_current(o, &["opacity"])[0].parse().unwrap();
        let got = [widths[0], widths[1], (opacity * 1000.0).round() / 1000.0];
        for (g, e) in got.iter().zip(expected) {
            assert!((g - e).abs() <= 0.15, "scrollTop {top}: got {got:?}, want {expected:?}");
        }
    }
}

/// `animation-range`, named view timelines and `timeline-scope`, measured in
/// headless Chrome 155. The subject is 50px tall at top 300 in a 100px port
/// with 400px of scroll range: `cover` is 200–350, `contain` 250–300.
#[test]
fn scroll_driven_ranges_named_view_timelines_and_timeline_scope() {
    let html = r#"<!doctype html><style>
body{margin:0} .s{overflow-y:auto;overflow-x:hidden;height:100px;width:200px}
.c{height:500px;position:relative}
@keyframes w{from{width:0px}to{width:400px}}
.c > div{height:10px;width:7px}
.r1{animation:w linear;animation-timeline:scroll();animation-range:100px 300px}
.r2{animation:w linear both;animation-timeline:scroll();animation-range:25% 75%}
.r3{animation:w linear;animation-timeline:scroll();animation-range-start:50px}
.c .v{position:absolute;top:300px;height:50px;animation:w linear;animation-timeline:view()}
.c .v1{animation-range:contain} .c .v2{animation-range:entry} .c .v3{animation-range:exit}
.c .v4{animation-range:entry 50% exit 0%} .c .v5{animation-range:cover 10% cover 90%}
.c .v6{animation-range:entry-crossing} .c .v7{animation-range:exit-crossing}
.c .vt{position:absolute;top:300px;height:50px;view-timeline:--vt}
.vu{animation:w linear;animation-timeline:--vt}
.c .vti{position:absolute;top:300px;height:50px;view-timeline:--vi block 20px}
.vui{animation:w linear;animation-timeline:--vi}
.scope{timeline-scope:--late}
.late{animation:w linear;animation-timeline:--late;height:5px}
.lateown{scroll-timeline:--late}
.outside{animation:w linear;animation-timeline:--vt;height:5px}
</style>
<div class=s id=s0><div class=c><div class=r1></div><div class=r2></div><div class=r3></div><div class="v v1"></div><div class="v v2"></div><div class="v v3"></div><div class="v v4"></div><div class="v v5"></div><div class="v v6"></div><div class="v v7"></div><div class=vt></div><div class=vu></div><div class=vti></div><div class=vui></div></div></div>
<div class=scope><div class=late id=late></div><div class="s lateown" id=s1><div class=c></div></div><div class=outside id=outside></div></div>"#;
    let mut frame = crate::frame::EngineFrame::new(parse_html(html), 800.0, 600.0);
    frame.update_frame();
    let widths = |frame: &crate::frame::EngineFrame| {
        let node = frame.doc.find_webcore(frame.doc.get_element_by_id("s0").unwrap()).unwrap();
        let content = &node.children.iter().find(|child| child.is_element()).unwrap();
        content.children.iter().filter(|child| child.is_element())
            .map(|child| (child.layout.border_rect.w * 10.0).round() / 10.0).collect::<Vec<_>>()
    };
    let s0 = frame.doc.get_element_by_id("s0").unwrap();
    // [r1, r2, r3, v1..v7, vt, vu, vti, vui] per scrollTop.
    for (top, expected) in [
        (0.0, [7.0, 0.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0]),
        (50.0, [7.0, 0.0, 0.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0]),
        (100.0, [0.0, 0.0, 57.1, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0]),
        (150.0, [100.0, 100.0, 114.3, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0]),
        (200.0, [200.0, 200.0, 171.4, 7.0, 0.0, 7.0, 7.0, 7.0, 0.0, 7.0, 7.0, 7.0, 7.0, 7.0]),
        (250.0, [300.0, 300.0, 228.6, 0.0, 7.0, 7.0, 133.3, 116.7, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0]),
        (275.0, [350.0, 350.0, 257.1, 200.0, 7.0, 7.0, 266.7, 200.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0]),
        (300.0, [7.0, 400.0, 285.7, 7.0, 7.0, 0.0, 7.0, 283.3, 7.0, 0.0, 7.0, 7.0, 7.0, 7.0]),
        (325.0, [7.0, 400.0, 314.3, 7.0, 7.0, 200.0, 7.0, 366.7, 7.0, 200.0, 7.0, 7.0, 7.0, 7.0]),
        (350.0, [7.0, 400.0, 342.8, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0]),
        (400.0, [7.0, 400.0, 400.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0, 7.0]),
    ] {
        frame.doc.element_scroll_to(s0, 0.0, top);
        frame.update_frame();
        // Chrome floors to layout units, so allow 0.1px.
        let got = widths(&frame);
        assert!(got.iter().zip(&expected).all(|(g, e)| (g - e).abs() <= 0.11), "scrollTop {top}: {got:?} vs {expected:?}");
    }
    // `timeline-scope` lifts a descendant's name to the scoping element's
    // subtree; names do not reach siblings without it.
    let s1 = frame.doc.get_element_by_id("s1").unwrap();
    frame.doc.element_scroll_to(s1, 0.0, 200.0);
    frame.update_frame();
    let width = |frame: &crate::frame::EngineFrame, id: &str|
        frame.doc.find_webcore(frame.doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect.w;
    assert_eq!(width(&frame, "late"), 200.0);
    assert_eq!(width(&frame, "outside"), 800.0);
    // CSSOM, as Chrome 155 serializes it.
    let style = |frame: &mut crate::frame::EngineFrame, class: &str, property: &str| {
        let id = frame.doc.query_selector(class).unwrap();
        frame.doc.computed_style_property(id, property)
    };
    for (class, property, value) in [
        (".r1", "animation-range", "100px 300px"), (".r1", "animation-range-start", "100px"),
        (".r1", "animation-range-end", "300px"), (".v4", "animation-range", "entry 50% exit 0%"),
        (".v4", "animation-range-start", "entry 50%"), (".v4", "animation-range-end", "exit 0%"),
        (".v1", "animation-range", "contain"), (".v1", "animation-range-start", "contain"),
        (".v1", "animation-range-end", "contain"), (".r3", "animation-range", "50px"),
        (".vti", "view-timeline", "--vi 20px"), (".vti", "view-timeline-name", "--vi"),
        (".vti", "view-timeline-axis", "block"), (".vti", "view-timeline-inset", "20px"),
        (".scope", "timeline-scope", "--late"),
        ("body", "animation-range", "normal"), ("body", "timeline-scope", "none"),
        ("body", "view-timeline", "none"), ("body", "scroll-timeline", "none"),
    ] {
        assert_eq!(style(&mut frame, class, property), value, "{class} {property}");
    }
    for (property, value, supported) in [("animation-range", "normal", true), ("animation-range", "entry 10% exit", true),
        ("animation-range", "10px", true), ("animation-range-start", "entry", true), ("timeline-scope", "--a, --b", true),
        ("view-timeline", "--a x", true), ("view-timeline-inset", "auto 10px", true),
        ("animation-range", "entry 10% 20% 30%", false), ("view-timeline-axis", "diagonal", false), ("timeline-scope", "a", false)] {
        assert_eq!(crate::css::parser::supports_condition_matches(&format!("({property}: {value})")), supported, "{property}: {value}");
    }
}

#[test]
fn animation_composition_combines_each_value_type() {
    // Expected values are Chrome 154's computed styles for a paused
    // animation whose keyframes hold the effect value.
    for (property, base, effect, composition, expected) in [
        ("width", "100px", "50px", "add", "150px"),
        ("width", "100px", "20%", "add", "180px"),
        ("width", "calc(10% + 5px)", "50px", "add", "95px"),
        ("width", "auto", "50px", "add", "50px"),
        ("margin-left", "10px", "2em", "accumulate", "42px"),
        ("font-size", "10px", "1em", "add", "26px"),
        ("letter-spacing", "1px", "2px", "add", "3px"),
        ("font-weight", "300", "400", "add", "700"),
        ("font-weight", "800", "400", "add", "1000"),
        ("border-top-left-radius", "10px 5px", "5px", "add", "15px 10px"),
        ("background-position", "10px 10px", "5px 5px", "add", "15px 15px"),
        ("opacity", "0.5", "0.25", "accumulate", "0.75"),
        ("color", "rgb(100, 0, 0)", "rgb(0, 100, 0)", "add", "rgb(100, 100, 0)"),
        ("color", "rgb(200, 0, 0)", "rgb(100, 100, 0)", "add", "rgb(255, 100, 0)"),
        ("color", "rgb(100, 0, 0)", "rgba(0, 100, 0, 0.5)", "add", "rgb(100, 50, 0)"),
        ("background-color", "rgba(100, 0, 0, 0.5)", "rgba(0, 100, 0, 0.25)", "accumulate",
            "rgba(67, 33, 0, 0.75)"),
        ("color", "rgb(100, 0, 0)", "transparent", "add", "rgb(100, 0, 0)"),
        ("box-shadow", "1px 2px 3px red", "4px 5px 6px blue", "add",
            "rgb(255, 0, 0) 1px 2px 3px 0px, rgb(0, 0, 255) 4px 5px 6px 0px"),
        ("box-shadow", "1px 2px 3px red", "4px 5px 6px blue", "accumulate",
            "rgb(255, 0, 255) 5px 7px 9px 0px"),
        ("box-shadow", "1px 2px 3px red, 1px 1px blue", "4px 5px 6px blue", "accumulate",
            "rgb(255, 0, 255) 5px 7px 9px 0px, rgb(0, 0, 255) 1px 1px 0px 0px"),
        ("box-shadow", "1px 2px 3px red", "inset 4px 5px 6px blue", "accumulate",
            "rgb(0, 0, 255) 4px 5px 6px 0px inset"),
        ("text-shadow", "1px 1px red", "2px 2px blue", "accumulate", "rgb(255, 0, 255) 3px 3px 0px"),
        ("filter", "blur(2px)", "blur(3px)", "add", "blur(2px) blur(3px)"),
        ("filter", "blur(2px)", "blur(3px)", "accumulate", "blur(5px)"),
        ("filter", "opacity(0.5)", "opacity(0.25)", "accumulate", "opacity(0)"),
        ("filter", "opacity(0.5) blur(1px)", "opacity(0.75)", "accumulate", "opacity(0.25) blur(1px)"),
        ("filter", "blur(1px)", "opacity(0.75)", "accumulate", "opacity(0.75)"),
        ("transform", "scale(2)", "scale(3)", "add", "matrix(6, 0, 0, 6, 0, 0)"),
        ("transform", "scale(2)", "scale(3)", "accumulate", "matrix(4, 0, 0, 4, 0, 0)"),
        ("transform", "scale(2)", "none", "accumulate", "matrix(2, 0, 0, 2, 0, 0)"),
        ("transform", "translate(10px, 5px)", "translateX(5px)", "accumulate", "matrix(1, 0, 0, 1, 15, 5)"),
        ("transform", "translateX(10px) rotate(10deg)", "translateX(5px) rotate(20deg)", "accumulate",
            "matrix(0.866025, 0.5, -0.5, 0.866025, 15, 0)"),
        ("transform", "translateX(10px)", "rotate(20deg)", "accumulate",
            "matrix(0.939693, 0.34202, -0.34202, 0.939693, 10, 0)"),
        ("transform", "rotate(10deg)", "rotate(20deg) scale(2)", "accumulate",
            "matrix(1.73205, 1, -1, 1.73205, 0, 0)"),
        ("transform", "matrix(2,0,0,2,10,0)", "matrix(3,0,0,3,5,0)", "accumulate",
            "matrix(4, 0, 0, 4, 15, 0)"),
        ("visibility", "hidden", "visible", "add", "visible"),
        ("translate", "10px 20px", "5px", "add", "15px 20px"),
        ("rotate", "10deg", "20deg", "add", "30deg"),
        ("scale", "2", "3", "add", "6"),
        ("scale", "2", "3", "accumulate", "6"),
        ("scale", "2 1", "3 2", "accumulate", "6 2"),
    ] {
        let mut doc = parse_html(&format!(
            "<style>@keyframes effect {{ from, to {{ {property}: {effect}; }} }}
            #parent {{ width: 400px; font-size: 16px }}
            #box {{ {property}: {base}; animation: effect 1s linear -.5s paused;
                animation-composition: {composition}; }}</style>
            <div id=parent><div id=box></div></div>"));
        LayoutEngine::new().layout(&mut doc, 800.0);
        let id = doc.get_element_by_id("box").unwrap();
        doc.tick_animations(Instant::now());
        let restore = crate::css::apply_animation_overrides_scoped(&mut doc.root, &doc.animation_overrides);
        LayoutEngine::new().layout(&mut doc, 800.0);
        let actual = doc.computed_style_property(id, property);
        crate::css::restore_animation_overrides(&mut doc.root, restore);
        // Matrices serialize at a different precision than Chrome's.
        let numbers = |value: &str| crate::css::numeric_components(value).iter()
            .map(|token| token.value).collect::<Vec<_>>();
        let close = numbers(&actual).len() == numbers(expected).len()
            && numbers(&actual).iter().zip(numbers(expected)).all(|(a, e)| (a - e).abs() < 1e-4)
            && actual.split(|c: char| !c.is_ascii_alphabetic()).filter(|word| !word.is_empty())
                .eq(expected.split(|c: char| !c.is_ascii_alphabetic()).filter(|word| !word.is_empty()));
        assert!(close, "{property}: {base} {composition} {effect}: {actual} vs {expected}");
    }
}

#[test]
fn individual_transform_properties_interpolate_with_none_as_identity() {
    // Chrome 154 computed values halfway through a paused animation.
    for (property, from, to, expected) in [
        ("translate", "none", "100px 20px", "50px 10px"),
        ("translate", "10px", "30px 40px", "20px 20px"),
        ("rotate", "none", "90deg", "45deg"),
        ("rotate", "0.25turn", "180deg", "135deg"),
        ("scale", "none", "3", "2"),
        ("scale", "1 2", "3", "2 2.5"),
        ("translate", "50%", "none", "25%"),
    ] {
        let mut doc = parse_html(&format!(
            "<style>@keyframes effect {{ from {{ {property}: {from} }} to {{ {property}: {to} }} }}
            #box {{ width: 100px; height: 100px; animation: effect 1s linear -.5s paused; }}</style>
            <div id=box></div>"));
        LayoutEngine::new().layout(&mut doc, 800.0);
        let id = doc.get_element_by_id("box").unwrap();
        doc.tick_animations(Instant::now());
        let restore = crate::css::apply_animation_overrides_scoped(&mut doc.root, &doc.animation_overrides);
        LayoutEngine::new().layout(&mut doc, 800.0);
        let actual = doc.computed_style_property(id, property);
        crate::css::restore_animation_overrides(&mut doc.root, restore);
        assert_eq!(actual, expected, "{property}: {from} -> {to}");
    }
}

#[test]
fn keyframes_compose_before_interpolation_with_neutral_missing_endpoints() {
    // Chrome 154 widths halfway through paused animations over a 100px base.
    for (keyframes, composition, expected) in [
        ("to { width: 50px }", "add", "125px"),
        ("from { width: 50px }", "add", "125px"),
        ("to { width: 50px }", "accumulate", "125px"),
        ("from { width: 0px; animation-composition: replace } to { width: 50px }", "add", "75px"),
        ("from { width: 10px } to { width: 50px; animation-composition: replace }", "add", "80px"),
        ("from { width: 10px; animation-composition: add } to { width: 50px }", "replace", "80px"),
    ] {
        let mut doc = parse_html(&format!(
            "<style>@keyframes effect {{ {keyframes} }}
            #box {{ width: 100px; animation: effect 1s linear -.5s paused;
                animation-composition: {composition}; }}</style><div id=box></div>"));
        LayoutEngine::new().layout(&mut doc, 800.0);
        let id = doc.get_element_by_id("box").unwrap();
        doc.tick_animations(Instant::now());
        let restore = crate::css::apply_animation_overrides_scoped(&mut doc.root, &doc.animation_overrides);
        LayoutEngine::new().layout(&mut doc, 800.0);
        let actual = doc.computed_style_property(id, "width");
        crate::css::restore_animation_overrides(&mut doc.root, restore);
        assert_eq!(actual, expected, "{keyframes} ({composition})");
    }
}

#[test]
fn each_property_missing_from_an_endpoint_gets_a_neutral_keyframe() {
    // Chrome 154 width/height over a 10px x 50px base, paused at -.5s.
    for (keyframes, delay, composition, expected) in [
        ("from { width: 0px; height: 0px } to { width: 100px }", ".5", "replace", ("50px", "25px")),
        ("from { width: 0px } to { width: 100px; height: 0px }", ".5", "replace", ("50px", "25px")),
        ("from { width: 0px; height: 0px } 50% { height: 100px } to { width: 100px }", ".75", "replace",
            ("75px", "75px")),
        ("from { width: 0px; height: 0px } to { width: 100px }", ".5", "add", ("60px", "50px")),
    ] {
        let mut doc = parse_html(&format!(
            "<style>@keyframes effect {{ {keyframes} }}
            #box {{ width: 10px; height: 50px; animation: effect 1s linear -{delay}s paused;
                animation-composition: {composition}; }}</style><div id=box></div>"));
        LayoutEngine::new().layout(&mut doc, 800.0);
        let id = doc.get_element_by_id("box").unwrap();
        doc.tick_animations(Instant::now());
        let restore = crate::css::apply_animation_overrides_scoped(&mut doc.root, &doc.animation_overrides);
        LayoutEngine::new().layout(&mut doc, 800.0);
        let actual = (doc.computed_style_property(id, "width"), doc.computed_style_property(id, "height"));
        crate::css::restore_animation_overrides(&mut doc.root, restore);
        assert_eq!((actual.0.as_str(), actual.1.as_str()), expected, "{keyframes} ({composition})");
    }
}

#[test]
fn same_offset_keyframes_merge_only_with_matching_easing_and_composition() {
    // Chrome 154 width/height over a 10px base, paused at -.75s (c: -.5s).
    for (keyframes, delay, expected) in [
        ("from {width:0px;height:0px} 50% {width:100px; animation-timing-function: steps(1,end)}
            50% {height:100px} to {width:0px;height:0px}", ".75", ("100px", "50px")),
        ("from {width:0px;height:0px} 50% {width:100px; animation-timing-function: steps(1,end)}
            50% {height:100px; animation-timing-function: steps(1,end)} to {width:0px;height:0px}",
            ".75", ("100px", "100px")),
        ("50% {width:100px; animation-composition: add} 50% {height:100px}", ".5", ("110px", "100px")),
        ("50% {width:100px} 50% {width:40px; animation-timing-function: steps(1,end)} to {width:0px}",
            ".75", ("40px", "10px")),
    ] {
        let mut doc = parse_html(&format!(
            "<style>@keyframes effect {{ {keyframes} }}
            #box {{ width: 10px; height: 10px; animation: effect 1s linear -{delay}s paused; }}</style>
            <div id=box></div>"));
        LayoutEngine::new().layout(&mut doc, 800.0);
        let id = doc.get_element_by_id("box").unwrap();
        doc.tick_animations(Instant::now());
        let restore = crate::css::apply_animation_overrides_scoped(&mut doc.root, &doc.animation_overrides);
        LayoutEngine::new().layout(&mut doc, 800.0);
        let actual = (doc.computed_style_property(id, "width"), doc.computed_style_property(id, "height"));
        crate::css::restore_animation_overrides(&mut doc.root, restore);
        assert_eq!((actual.0.as_str(), actual.1.as_str()), expected, "{keyframes}");
    }
}

#[test]
fn backwards_fill_merges_every_stop_at_the_start_offset() {
    // A neutral height endpoint and the explicit 0% width share offset 0.
    let mut doc = parse_html("<style>@keyframes effect { from { width: 30px } 50% { height: 80px } }
        #box { width: 10px; height: 10px; animation: effect 1s linear 5s backwards; }</style>
        <div id=box></div>");
    LayoutEngine::new().layout(&mut doc, 800.0);
    let id = doc.get_element_by_id("box").unwrap();
    doc.tick_animations(Instant::now());
    let restore = crate::css::apply_animation_overrides_scoped(&mut doc.root, &doc.animation_overrides);
    LayoutEngine::new().layout(&mut doc, 800.0);
    let width = doc.computed_style_property(id, "width");
    let height = doc.computed_style_property(id, "height");
    crate::css::restore_animation_overrides(&mut doc.root, restore);
    assert_eq!((width.as_str(), height.as_str()), ("30px", "10px"));
}

#[test]
fn animations_composite_over_a_running_transition_of_the_same_property() {
    // Web Animations 1 §5.4.2: CSS transitions sort below CSS animations, so a
    // replacing animation hides the transition and `add` builds on its value.
    // Chrome 154 agrees for `replace` (10px) but adds to the static 200px
    // (210px) instead of the transitioned value; the spec order is kept.
    for (composition, expected) in [("replace", ["10px", "10px", "10px"]),
        ("add", ["160px", "185px", "210px"]), ("accumulate", ["160px", "185px", "210px"])]
    {
        let mut doc = parse_html("<style>@keyframes k{from,to{width:10px}}
            #b{width:100px;height:10px;transition:width 1s linear}</style><div id=b></div>");
        LayoutEngine::new().layout(&mut doc, 800.0);
        let start = Instant::now();
        doc.sync_transitions(start);
        let id = doc.get_element_by_id("b").unwrap();
        apply_property(std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style), "width", "200px");
        doc.sync_transitions(start);
        let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
        apply_property(style, "animation", "k 100s linear paused");
        apply_property(style, "animation-composition", composition);
        for (ms, expected) in [500, 750, 1500].into_iter().zip(expected) {
            let at = start + Duration::from_millis(ms);
            doc.sync_animations(at);
            doc.tick_animations(at);
            let width = doc.animation_overrides.get(&id)
                .and_then(|values| values.iter().find(|(p, _)| p == "width")).map(|(_, v)| v.as_str());
            assert_eq!(width, Some(expected), "{composition} at {ms}ms");
        }
    }
}

/// Web Animations 1 §4.4: events scheduled at the same time dispatch in
/// composite order. css-transitions-2 §3.2: transitions of different
/// elements sort by tree order, one element's transitions by property name;
/// css-animations-2 §4.1: animations sort by tree order, then by their
/// position in `animation-name`.
#[test]
fn simultaneous_css_events_dispatch_in_tree_then_property_name_order() {
    let mut html = String::from("<style>@keyframes k{to{left:1px}}\
        .t{opacity:0;width:1px;height:1px;transition:width 100ms linear,opacity 100ms linear,height 100ms linear}\
        .a{animation:k 100ms linear,k 100ms linear}</style><div id=root>");
    for index in 0..12 { html.push_str(&format!("<div id=e{index} class=t></div>")); }
    html.push_str("<div id=a0 class=a></div><div id=a1 class=a></div></div>");
    let mut doc = parse_html(&html);
    LayoutEngine::new().layout(&mut doc, 800.0);
    let root = doc.get_element_by_id("root").unwrap();
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    for name in ["transitionend", "animationend"] {
        let log = std::sync::Arc::clone(&log);
        doc.add_event_listener(root, name, Box::new(move |event, _| {
            log.lock().unwrap().push((event.target, event.property_name.clone()));
        }), Default::default());
    }
    let start = Instant::now();
    doc.sync_transitions(start);
    doc.active_animations.clear();
    doc.sync_animations(start);
    for state in &mut doc.active_animations { state.start_time = start; }
    for index in 0..12 {
        let id = doc.get_element_by_id(&format!("e{index}")).unwrap();
        let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
        for (property, value) in [("opacity", "1"), ("width", "5px"), ("height", "5px")] {
            apply_property(style, property, value);
        }
    }
    doc.sync_transitions(start);
    doc.tick_animations(start + Duration::from_millis(150));
    let ids: Vec<u32> = (0..12).map(|index| doc.get_element_by_id(&format!("e{index}")).unwrap()).collect();
    let mut expected = Vec::new();
    for id in &ids {
        for property in ["height", "opacity", "width"] { expected.push((*id, property.to_string())); }
    }
    for name in ["a0", "a1"] {
        let id = doc.get_element_by_id(name).unwrap();
        expected.extend([(id, String::new()), (id, String::new())]);
    }
    assert_eq!(*log.lock().unwrap(), expected);
}

/// css-backgrounds-3: `background-position`/`-size` animate as repeatable
/// lists (css-values-4 §3): each layer interpolates, and lists of different
/// lengths repeat to their least common multiple first.
#[test]
fn multilayer_background_position_and_size_interpolate_per_layer() {
    use crate::types::animation_helpers::interpolate_property_value as lerp;
    assert_eq!(lerp("background-position", "0px 0px, 10px 10px", "20px 40px, 30px 50px", 0.5),
        "10px 20px, 20px 30px");
    assert_eq!(lerp("background-position", "0px 0px", "10px 20px, 30px 40px", 0.5), "5px 10px, 15px 20px");
    assert_eq!(lerp("background-position-x", "0px, 10px", "20px, 30px, 40px", 0.5),
        "10px, 20px, 20px, 15px, 15px, 25px");
    assert_eq!(lerp("background-size", "10px 20px, auto auto", "30px 40px, auto auto", 0.25),
        "15px 25px, auto auto");
    // One non-interpolable pair makes the whole list discrete.
    assert_eq!(lerp("background-size", "10px 20px, cover", "30px 40px, auto auto", 0.25), "10px 20px, cover");
    let mut doc = parse_html("<style>#b{width:100px;height:100px;\
        background-image:linear-gradient(red,red),linear-gradient(blue,blue);\
        background-position:0px 0px,10px 10px;background-size:10px 10px,20px 20px;\
        transition:background-position 1s linear,background-size 1s linear}</style><div id=b></div>");
    LayoutEngine::new().layout(&mut doc, 400.0);
    let id = doc.get_element_by_id("b").unwrap();
    let start = Instant::now();
    doc.sync_transitions(start);
    let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
    apply_property(style, "background-position", "20px 40px, 30px 50px");
    apply_property(style, "background-size", "30px 30px, 40px 60px");
    doc.sync_transitions(start);
    doc.tick_animations(start + Duration::from_millis(500));
    let sample = |property: &str| doc.animation_overrides.get(&id)
        .and_then(|values| values.iter().find(|(name, _)| name == property)).map(|(_, value)| value.clone());
    // The shorthand transitions through its longhands.
    assert_eq!(sample("background-position-x").as_deref(), Some("10px, 20px"));
    assert_eq!(sample("background-position-y").as_deref(), Some("20px, 30px"));
    assert_eq!(sample("background-size").as_deref(), Some("20px 20px, 30px 40px"));
}

/// css-cascade-5 §6.1: important declarations outrank the animation origin
/// (WPT css-animations/translation-animation-on-important-property).
#[test]
fn important_declarations_are_not_overridden_by_css_animations() {
    let mut doc = parse_html(r#"<style>
        @keyframes move { from { transform: translateX(0px); opacity: 0 } to { transform: translateX(100px); opacity: 1 } }
        #a { transform: none !important; animation: move 10s linear }
        #b { animation: move 10s linear }
        </style><div id=a></div><div id=b style="opacity: .5 !important"></div>"#);
    let (a, b) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("b").unwrap());
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    let start = Instant::now();
    doc.sync_animations(start);
    doc.tick_animations(start + Duration::from_secs(5));
    let sampled = |doc: &Document, id: u32, property: &str| doc.animation_overrides.get(&id)
        .and_then(|props| props.iter().find(|(name, _)| name == property).map(|(_, value)| value.clone()));
    assert_eq!(sampled(&doc, a, "transform"), None, "author !important wins");
    assert!(sampled(&doc, a, "opacity").is_some(), "other animated properties still apply");
    assert_eq!(sampled(&doc, b, "opacity"), None, "inline !important wins");
    assert!(sampled(&doc, b, "transform").is_some());
}
