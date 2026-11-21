//! SVG `stop-color`, `stop-opacity` and `lighting-color` as CSS properties
//! (SVG 2 §14.2 / filter-effects-1 §15): computed storage, presentation
//! hints, `currentcolor`, CSSOM and transitions. Chrome 155
//! (`$S/values2/stop.html`): a red/0.25/blue, b lime/1/lime (currentcolor),
//! d green/0.5/white (attributes), c lighting red (attribute); a div
//! transitioning red→white, 1→0, white→black at 30% reads
//! rgb(255, 77, 77), 0.7, rgb(179, 179, 179).

use crate::css::apply_property;
use crate::html::parse_html;
use crate::layout::LayoutEngine;
use std::time::{Duration, Instant};

#[test]
fn stop_and_lighting_properties_compute_and_serialize() {
    let mut doc = parse_html("<style>#a{stop-color:red;stop-opacity:.25;lighting-color:blue}\
        #b{color:lime;stop-color:currentcolor;lighting-color:currentcolor}</style>\
        <svg><linearGradient><stop id=a /><stop id=b /><stop id=d stop-color=green stop-opacity=0.5 />\
        </linearGradient><filter><feDiffuseLighting id=c lighting-color=red /></filter></svg>\
        <div id=e></div>");
    LayoutEngine::new().layout(&mut doc, 400.0);
    let mut read = |id: &str| {
        let node = doc.get_element_by_id(id).unwrap();
        ["stop-color", "stop-opacity", "lighting-color"]
            .map(|property| doc.computed_style_property(node, property)).join("|")
    };
    assert_eq!(read("a"), "rgb(255, 0, 0)|0.25|rgb(0, 0, 255)");
    assert_eq!(read("b"), "rgb(0, 255, 0)|1|rgb(0, 255, 0)");
    assert_eq!(read("d"), "rgb(0, 128, 0)|0.5|rgb(255, 255, 255)");
    assert_eq!(read("c"), "rgb(0, 0, 0)|1|rgb(255, 0, 0)");
    assert_eq!(read("e"), "rgb(0, 0, 0)|1|rgb(255, 255, 255)");
    for (property, value) in [("stop-color", "red"), ("stop-opacity", "50%"), ("lighting-color", "currentcolor")] {
        assert!(crate::css::parser::supports_declaration_matches(property, value), "{property}: {value}");
    }
    assert!(!crate::css::parser::supports_declaration_matches("stop-opacity", "2px"));
    assert!(!crate::css::parser::supports_declaration_matches("lighting-color", "none"));
}

#[test]
fn stop_and_lighting_properties_transition() {
    let mut doc = parse_html("<style>#e{transition:all 10s linear;stop-color:red}</style><div id=e></div>");
    LayoutEngine::new().layout(&mut doc, 400.0);
    let start = Instant::now();
    doc.sync_transitions(start);
    let id = doc.get_element_by_id("e").unwrap();
    {
        let style = std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(id).unwrap().style);
        apply_property(style, "stop-color", "white");
        apply_property(style, "stop-opacity", "0");
        apply_property(style, "lighting-color", "black");
    }
    doc.sync_transitions(start);
    doc.tick_animations(start + Duration::from_secs(3));
    let sampled = |property: &str| doc.animation_overrides.get(&id)
        .and_then(|values| values.iter().find(|(p, _)| p == property))
        .map(|(_, value)| value.clone());
    assert_eq!(sampled("stop-opacity").as_deref(), Some("0.7"));
    let color = |value: Option<String>| crate::css::parse_color(&value.expect("sampled")).unwrap();
    let stop = color(sampled("stop-color"));
    assert_eq!((stop.r, stop.g, stop.b), (255, 77, 77));
    let lighting = color(sampled("lighting-color"));
    assert_eq!((lighting.r, lighting.g, lighting.b), (179, 179, 179));
}

/// Inline-SVG gradient stops paint from the HTML cascade's computed
/// `stop-color`/`stop-opacity`, so a document rule outside the `<svg>` and a
/// running transition on a stop both reach the gradient's pixels.
#[test]
fn inline_gradient_stops_paint_document_rules_and_transitioned_stop_color() {
    use crate::frame::inset_animation_work_tests::Clock;
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut frame = crate::frame::EngineFrame::empty(40.0, 20.0);
    frame.load_html("<style>body{margin:0}\
        stop{transition:stop-color 10s linear;stop-color:red}\
        .b stop{stop-color:blue}</style>\
        <svg id=svg width=20 height=10><defs><linearGradient id=g><stop offset=0 stop-color=lime />\
        <stop offset=1 stop-color=lime /></linearGradient></defs>\
        <rect width=20 height=10 fill='url(#g)'/></svg>");
    frame.update_frame();
    // A fresh renderer per sample keeps retained display lists out of the check.
    let pixel = |frame: &mut crate::frame::EngineFrame| {
        let mut renderer = crate::renderer::Renderer::new();
        let mut pixmap = tiny_skia::Pixmap::new(40, 20).unwrap();
        renderer.render(&mut frame.doc, &mut pixmap, 1.0);
        let px = pixmap.pixel(10, 5).unwrap().demultiply();
        (px.red(), px.green(), px.blue(), px.alpha())
    };
    // The author rule beats the presentation attribute (SVG 2 §6.6).
    assert_eq!(pixel(&mut frame), (255, 0, 0, 255));
    let svg = frame.doc.get_element_by_id("svg").unwrap();
    frame.doc.set_attribute(svg, "class", "b");
    frame.update_frame();
    let states = frame.doc.transition_states.len();
    clock.set(start + Duration::from_secs(5));
    frame.update_frame();
    let (r, g, b, a) = pixel(&mut frame);
    assert!(r.abs_diff(128) <= 2 && g == 0 && b.abs_diff(128) <= 2 && a == 255,
        "{:?} transitions={states} overrides={:?}", (r, g, b, a), frame.doc.animation_overrides);
}

#[test]
fn inline_gradient_stop_transition_repaints_through_a_retained_renderer() {
    let mut retained = crate::renderer::Renderer::new();
    use crate::frame::inset_animation_work_tests::Clock;
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut frame = crate::frame::EngineFrame::empty(40.0, 20.0);
    frame.load_html("<style>body{margin:0}\
        stop{transition:stop-color 10s linear;stop-color:red}\
        .b stop{stop-color:blue}</style>\
        <svg id=svg width=20 height=10><defs><linearGradient id=g><stop offset=0 stop-color=lime />\
        <stop offset=1 stop-color=lime /></linearGradient></defs>\
        <rect width=20 height=10 fill='url(#g)'/></svg>");
    frame.update_frame();
    let mut pixel = |frame: &mut crate::frame::EngineFrame| {
        let renderer = &mut retained;
        let mut pixmap = tiny_skia::Pixmap::new(40, 20).unwrap();
        renderer.render(&mut frame.doc, &mut pixmap, 1.0);
        let px = pixmap.pixel(10, 5).unwrap().demultiply();
        (px.red(), px.green(), px.blue(), px.alpha())
    };
    // The author rule beats the presentation attribute (SVG 2 §6.6).
    assert_eq!(pixel(&mut frame), (255, 0, 0, 255));
    let svg = frame.doc.get_element_by_id("svg").unwrap();
    frame.doc.set_attribute(svg, "class", "b");
    frame.update_frame();
    let states = frame.doc.transition_states.len();
    clock.set(start + Duration::from_secs(5));
    frame.update_frame();
    let (r, g, b, a) = pixel(&mut frame);
    assert!(r.abs_diff(128) <= 2 && g == 0 && b.abs_diff(128) <= 2 && a == 255,
        "{:?} transitions={states} overrides={:?}", (r, g, b, a), frame.doc.animation_overrides);
}

#[test]
fn inline_gradient_stop_paint_reads_the_dom_computed_stop_color() {
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}</style><svg id=svg width=20 height=10><defs>\
        <linearGradient id=g><stop offset=0 stop-color=lime /><stop offset=1 stop-color=lime /></linearGradient>\
        </defs><rect width=20 height=10 fill='url(#g)'/></svg>", 40.0);
    let mut stops = Vec::new();
    fn find(node: &crate::types::WebCore, out: &mut Vec<(u32, String, Option<Vec<usize>>)>) {
        if node.tag.eq_ignore_ascii_case("stop") || node.tag.eq_ignore_ascii_case("lineargradient")
            || node.tag == "defs" || node.tag == "svg"
        { out.push((node.node_id, node.tag.clone(), node.svg_tree_path.clone())); }
        for child in &node.children { find(child, out); }
    }
    find(&doc.root, &mut stops);
    for (id, tag, _) in &stops {
        if tag == "stop" {
            apply_property(std::sync::Arc::make_mut(&mut doc.get_box_by_id_mut(*id).unwrap().style), "stop-color", "blue");
        }
    }
    let mut pixmap = tiny_skia::Pixmap::new(40, 20).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let px = pixmap.pixel(10, 5).unwrap().demultiply();
    assert_eq!((px.red(), px.green(), px.blue()), (0, 0, 255), "{stops:?}");
}
