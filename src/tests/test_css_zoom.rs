//! CSS `zoom` (css-viewport-1 §5; `css::zoom`). Counting and value checks,
//! no timing.
use crate::css::properties::{PropertyId, PROPERTY_IDS};
use crate::css::property_defs;
use crate::tests::harness::parse_and_layout;
use crate::types::CssLength;

fn id(doc: &crate::Document, name: &str) -> u32 { doc.get_element_by_id(name).unwrap() }

#[test]
fn zoom_parses_numbers_percentages_and_legacy_zero() {
    for (value, expected) in [("normal", Some(1.0)), ("1", Some(1.0)), ("1.5", Some(1.5)), ("0.75", Some(0.75)),
        ("calc(1 - 0.5)", Some(0.5)), ("calc(1 * 0.5)", Some(0.5)), ("100%", Some(1.0)), ("150%", Some(1.5)),
        ("calc(100% - 50%)", Some(0.5)), ("0", Some(1.0)), ("0%", Some(1.0)), ("-1", None), ("10px", None),
        ("auto", None)] {
        assert_eq!(crate::css::zoom::parse(value), expected, "{value}");
    }
    let mut doc = parse_and_layout("<div id=a style='zoom:150%'></div><div id=b style='zoom:0'></div>\
        <div id=c style='zoom:-2'></div>", 400.0);
    for (name, expected) in [("a", "1.5"), ("b", "1"), ("c", "1")] {
        let element = id(&doc, name);
        assert_eq!(doc.computed_style_property(element, "zoom"), expected, "{name}");
    }
}

/// WPT `computedStyle-zoom`: lengths read back unzoomed, layout is zoomed,
/// and the effective zoom multiplies through ancestors.
#[test]
fn zoom_multiplies_lengths_and_computed_style_unzooms() {
    let mut doc = parse_and_layout("<style>body{margin:0}div{width:64px;height:64px;font-size:64px;\
        line-height:64px;text-indent:64px}.x4{zoom:4}.x2{zoom:2}</style>\
        <div id=plain></div><div class=x4 id=four></div><div class=x2 id=parent><div class=x4 id=nested></div></div>",
        800.0);
    for (name, zoom, effective) in [("plain", "1", 1.0), ("four", "4", 4.0), ("parent", "2", 2.0),
        ("nested", "4", 8.0)] {
        let element = id(&doc, name);
        for property in ["width", "height", "line-height", "text-indent", "font-size"] {
            assert_eq!(doc.computed_style_property(element, property), "64px", "{name} {property}");
        }
        assert_eq!(doc.computed_style_property(element, "zoom"), zoom, "{name}");
        let style = doc.get_computed_style(element).unwrap();
        assert_eq!(crate::css::zoom::effective(style), effective, "{name}");
        assert_eq!(style.box_.width, CssLength::Px(64.0 * effective), "{name}");
        assert_eq!(style.font.font_size, CssLength::Px(64.0 * effective), "{name}");
        let rect = doc.get_bounding_client_rect(element).unwrap();
        assert_eq!((rect.w, rect.h), (64.0 * effective, 64.0 * effective), "{name}");
    }
}

/// WPT `inherited-length`, `length-implicit-and-explicit-inheritance`: a
/// length taken from the parent is rezoomed by the child's zoom.
#[test]
fn zoom_rescales_inherited_and_explicitly_inherited_lengths() {
    let mut doc = parse_and_layout("<div style='zoom:2'><div style='zoom:2' id=parent>\
        <div style='zoom:2;width:inherit;word-spacing:inherit' id=explicit></div>\
        <div style='zoom:2' id=implicit></div></div></div>\
        <div style='width:50px' id=outer><div style='zoom:2;width:inherit;height:10px' id=child></div></div>", 800.0);
    for name in ["explicit", "implicit"] {
        let element = id(&doc, name);
        assert_eq!(crate::css::zoom::effective(doc.get_computed_style(element).unwrap()), 8.0);
    }
    let child = id(&doc, "child");
    assert_eq!(doc.get_computed_style(child).unwrap().box_.width, CssLength::Px(100.0));
    assert_eq!(doc.computed_style_property(child, "width"), "50px");
    assert_eq!(doc.get_bounding_client_rect(child).unwrap().w, 100.0);
}

#[test]
fn zoom_word_spacing_inherits_unzoomed_through_zoom_boundaries() {
    let mut doc = parse_and_layout("<div style='zoom:2'><div style='zoom:2;word-spacing:100px' id=parent>\
        <div style='zoom:2' id=implicit></div><div style='zoom:2;word-spacing:inherit' id=explicit></div>\
        <div style='zoom:2;width:inherit' id=reset></div></div></div>", 800.0);
    for name in ["implicit", "explicit"] {
        let element = id(&doc, name);
        assert_eq!(doc.computed_style_property(element, "word-spacing"), "100px", "{name}");
        assert_eq!(doc.get_computed_style(element).unwrap().font.word_spacing, CssLength::Px(800.0), "{name}");
    }
}

/// WPT `relative-units`: em and lh follow the zoomed font, rem the root's
/// font times the element's zoom over the root's, viewport units the zoom.
#[test]
fn zoom_relative_units_follow_font_root_and_viewport() {
    let mut doc = parse_and_layout("<style>:root,#zoomed{font-size:10px;line-height:10px;zoom:2}</style>\
        <div id=outside></div><div id=zoomed><div id=inside></div></div>", 800.0);
    // 1vw of the 800px viewport is 8px.
    for (unit, outside, zoomed) in [("em", 20.0, 40.0), ("rem", 20.0, 40.0), ("vw", 16.0, 32.0)] {
        for (name, expected) in [("outside", outside), ("zoomed", zoomed), ("inside", zoomed)] {
            let element = id(&doc, name);
            doc.set_attribute(element, "style", &format!("height:1{unit}"));
            doc.computed_style_property(element, "height");
            let height = doc.get_bounding_client_rect(element).unwrap().h;
            assert!((height - expected).abs() < 0.01, "{unit} in {name}: {height}");
            doc.set_attribute(element, "style", "");
        }
    }
}

/// Values the cascade resolves from em into px (shadows, decoration
/// thickness, border spacing) are zoomed once, not twice.
#[test]
fn zoom_em_resolved_values_are_zoomed_once() {
    let mut doc = parse_and_layout("<!DOCTYPE html><style>#z{zoom:2;font-size:10px}</style><div id=z>\
        <span id=s style='text-shadow:1em 1em 0 red;text-decoration:underline;text-decoration-thickness:0.5em'>x</span>\
        <div id=b style='box-shadow:1em 0 0 red'></div><table id=t style='border-spacing:1em'></table></div>", 800.0);
    let span = id(&doc, "s");
    let style = doc.get_computed_style(span).unwrap();
    assert_eq!((style.text_shadow[0].offset_x, style.text_shadow[0].offset_y), (20.0, 20.0));
    assert_eq!(doc.computed_style_property(span, "text-shadow"), "rgb(255, 0, 0) 10px 10px 0px");
    assert_eq!(doc.computed_style_property(span, "text-decoration-thickness"), "5px");
    let shadow = id(&doc, "b");
    assert_eq!(doc.get_computed_style(shadow).unwrap().effects.box_shadow[0].offset_x, 20.0);
    assert_eq!(doc.computed_style_property(shadow, "box-shadow"), "rgb(255, 0, 0) 10px 0px 0px 0px");
    let table = id(&doc, "t");
    assert_eq!(doc.computed_style_property(table, "border-spacing"), "10px");
}

/// `zoom: 1` (the clearfix idiom) allocates no rare storage, and a page
/// without zoom never enters the zoom step.
#[test]
fn zoom_one_allocates_nothing_and_unzoomed_pages_skip_the_step() {
    crate::css::zoom::step_entries::take();
    let mut doc = parse_and_layout("<style>.cf{zoom:1}</style><div class=cf id=a>text<span>x</span></div>\
        <p style='margin:1em;border:2px solid;box-shadow:1px 1px red'>para</p>", 800.0);
    let element = id(&doc, "a");
    assert!(doc.get_computed_style(element).unwrap().rare.is_none());
    assert_eq!(doc.computed_style_property(element, "zoom"), "1");
    assert_eq!(crate::css::zoom::step_entries::take(), 0);
}

/// The completeness guard: every longhand whose grammar takes a `<length>`
/// is set to 10px on a `zoom: 2` element and must read back 10px. getComputed
/// Style divides stored values by the zoom, so a property the zoom step
/// misses reads back 5px. A property added later without joining the step
/// fails here unless it is allow-listed with a reason.
#[test]
fn zoom_covers_every_length_property() {
    // Properties whose 10px is not a stored length the step owns, with why.
    let allowed: &[(PropertyId, &str)] = &[
        (PropertyId::FontSize, "zoomed where it is computed (css::zoom step 2)"),
    ];
    let mut prerequisites = std::collections::HashMap::new();
    for name in ["border-top-width", "border-right-width", "border-bottom-width", "border-left-width",
        "border-width", "border-block-start-width", "border-block-end-width", "border-inline-start-width",
        "border-inline-end-width", "border-block-width", "border-inline-width"] {
        prerequisites.insert(name, "border-style:solid;");
    }
    prerequisites.insert("outline-width", "outline-style:solid;");
    prerequisites.insert("column-rule-width", "column-rule-style:solid;");
    let mut failures = Vec::new();
    let mut checked = 0;
    for &property in PROPERTY_IDS {
        let def = property_defs::get(property);
        if def.name.is_empty() || !def.longhands.is_empty() || property == PropertyId::All { continue; }
        if !crate::css::parser::supports_declaration_matches(def.name, "10px") { continue; }
        if allowed.iter().any(|(id, _)| *id == property) { continue; }
        let before = prerequisites.get(def.name).copied().unwrap_or("");
        let mut doc = parse_and_layout(&format!("<div style='zoom:2'><div id=t style='{before}{}:10px'></div></div>",
            def.name), 800.0);
        let element = id(&doc, "t");
        let value = doc.computed_style_property(element, def.name);
        checked += 1;
        if value.contains("5px") || (!value.contains("10px") && value.contains("px")) {
            failures.push(format!("{} -> {value}", def.name));
        }
    }
    assert!(checked > 40, "only {checked} length properties found");
    assert!(failures.is_empty(), "length properties the zoom step misses:\n{}", failures.join("\n"));
}

/// Background natural sizes follow the one natural-size rule
/// (`css::zoom::natural_size_scale`, as layout's replaced sizes do): a 20x20
/// image tiles at 10x10 under `zoom: 0.5` and is unchanged at zoom 1 (WPT
/// `zoom/background-image`).
#[test]
fn zoom_scales_background_image_natural_size_once() {
    use crate::renderer::display_list::PaintCmd;
    let mut doc = parse_and_layout("<style>div{width:20px;height:20px;background:url(t.png) no-repeat}</style>\
        <div id=plain></div><div id=zoomed style='zoom:0.5'></div>", 400.0);
    for name in ["plain", "zoomed"] {
        let element = id(&doc, name);
        let node = doc.get_box_by_id_mut(element).unwrap();
        node.bg_image_data = Some(std::sync::Arc::new(vec![255; 20 * 20 * 4]));
        node.bg_image_width = 20;
        node.bg_image_height = 20;
        node.bg_image_resolution = 1.0;
    }
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 300.0);
    let mut sizes: Vec<(f32, f32)> = list.commands.iter().filter_map(|command| match command {
        PaintCmd::BackgroundImage { draw_w, draw_h, .. } => Some((*draw_w, *draw_h)),
        _ => None,
    }).collect();
    sizes.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(sizes, vec![(10.0, 10.0), (20.0, 20.0)]);
}
