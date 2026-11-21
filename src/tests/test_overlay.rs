//! css-position-4 §3.4 `overlay` and HTML's pending top-layer removal: a
//! closing modal dialog or popover with an `overlay … allow-discrete`
//! transition stays in the top layer (and keeps its `::backdrop`) until the
//! transition ends. WPT css-position `overlay/*` (the testharness ones are
//! checked here; the reftests run through the script replay probe).

use crate::frame::inset_animation_work_tests::Clock;
use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::types::{Document, TopLayerKind};
use std::time::{Duration, Instant};

fn relayout(doc: &mut Document, engine: &mut LayoutEngine, clock: &Clock, now: Instant) {
    clock.set(now);
    engine.layout(doc, 400.0);
}

/// Rendered in the top layer with this frame's `overlay` sample (the
/// runtime's overrides are restored after each layout and paint).
fn rendered(doc: &Document, id: u32) -> bool {
    kind(doc, id).is_some() && doc.computed_style_property_current(id, "overlay") == "auto"
}

fn kind(doc: &Document, id: u32) -> Option<TopLayerKind> {
    doc.find_webcore(id).and_then(|node| node.top_layer_kind)
}

/// WPT `overlay-computed`, `overlay-user-agent-rules`, `overlay-valid`:
/// `overlay` parses, but authors cannot set it; it is `auto` exactly while
/// the element is in the top layer.
#[test]
fn overlay_is_ua_controlled_and_parses() {
    let mut doc = parse_html("<style>div{overlay:auto !important}</style>\
        <div id=a></div><div id=p popover style='overlay:none'></div>");
    let (a, p) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("p").unwrap());
    assert_eq!(doc.computed_style_property(a, "overlay"), "none");
    assert!(doc.show_popover(p));
    assert_eq!(doc.computed_style_property(p, "overlay"), "auto");
    assert!(doc.hide_popover(p));
    assert_eq!(kind(&doc, p), None, "no overlay transition: removed at once");
    assert_eq!(doc.computed_style_property(p, "overlay"), "none");
    assert!(crate::css::parser::supports_condition_matches("(overlay: auto)"));
    assert!(crate::css::parser::supports_condition_matches("(overlay: none)"));
    assert!(!crate::css::parser::supports_condition_matches("(overlay: normal)"));
}

/// WPT `overlay-interpolation`: intermediate progress maps to `auto`; the
/// endpoints keep their own value.
#[test]
fn overlay_interpolates_auto_for_intermediate_progress() {
    use crate::types::animation_helpers::{discrete_transition_value as v, transition_property_matches};
    assert_eq!(v("overlay", "none", "auto", 0.0), "none");
    assert_eq!(v("overlay", "none", "auto", 0.1), "auto");
    assert_eq!(v("overlay", "auto", "none", 0.9), "auto");
    assert_eq!(v("overlay", "auto", "none", 1.0), "none");
    assert!(!transition_property_matches("all", "overlay"), "`all` does not select overlay");
    assert!(transition_property_matches("all", "opacity"));
}

/// WPT `overlay-transition` / `-backdrop` / `-out-rendering`: hiding a popover
/// whose `overlay` transitions keeps it in the top layer (`:popover-open`
/// false, `overlay: auto`, backdrop still rendered) until the transition
/// ends; then it leaves.
#[test]
fn hidden_popover_stays_in_top_layer_while_overlay_transitions() {
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut doc = parse_html("<style>[popover]{display:block;transition:overlay 1s step-end allow-discrete}\
        [popover]::backdrop{background:green}</style><div id=p popover></div>");
    let p = doc.get_element_by_id("p").unwrap();
    let mut engine = LayoutEngine::new();
    relayout(&mut doc, &mut engine, &clock, start);
    assert!(doc.show_popover(p));
    // Show with a fresh style: a none→auto transition starts, step-end keeps
    // `none` (WPT `overlay-transition-in-rendering`).
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(10));
    assert_eq!(doc.computed_style_property_current(p, "overlay"), "none");
    assert!(!rendered(&doc, p));
    // After it ends the popover renders in the top layer.
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(1100));
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(1110));
    assert_eq!(doc.computed_style_property_current(p, "overlay"), "auto");
    assert!(rendered(&doc, p));
    assert!(doc.hide_popover(p));
    assert_eq!(kind(&doc, p), Some(TopLayerKind::ClosingPopover));
    assert!(!doc.popover_open(p));
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(1200));
    assert_eq!(kind(&doc, p), Some(TopLayerKind::ClosingPopover), "transition out keeps it");
    assert_eq!(doc.computed_style_property_current(p, "overlay"), "auto");
    assert!(doc.top_layer_nodes().contains(&p));
    let node = doc.find_webcore(p).unwrap();
    assert!(node.style.backdrop_style.as_ref().is_some_and(|b|
        b.box_.position == crate::types::Position::Fixed), "the backdrop keeps its UA box");
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(2300));
    assert_eq!(kind(&doc, p), None, "removed once overlay is none");
    assert!(doc.top_layer_nodes().is_empty());
}

/// WPT `overlay-transition-dialog`: a modal dialog closed with
/// `transition: overlay 2s allow-discrete, display 2s allow-discrete` —
/// added in the same task as `close()` — keeps its modal layout and tinted
/// backdrop while `:modal` stops matching.
#[test]
fn closing_modal_dialog_keeps_modal_rendering_during_overlay_transition() {
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut doc = parse_html("<style>dialog.animate{transition:overlay 2s allow-discrete,display 2s allow-discrete}\
        </style><dialog id=d>dialog</dialog>");
    let d = doc.get_element_by_id("d").unwrap();
    let mut engine = LayoutEngine::new();
    relayout(&mut doc, &mut engine, &clock, start);
    doc.show_dialog(d, true);
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(10));
    doc.class_list_add(d, "animate");
    doc.close_dialog(d);
    assert_eq!(kind(&doc, d), Some(TopLayerKind::ClosingModalDialog));
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(20));
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(500));
    assert_eq!(kind(&doc, d), Some(TopLayerKind::ClosingModalDialog));
    assert_eq!(doc.computed_style_property_current(d, "overlay"), "auto");
    assert_eq!(doc.computed_style_property_current(d, "display"), "block");
    let node = doc.find_webcore(d).unwrap();
    assert_eq!(node.style.box_.position, crate::types::Position::Fixed, "modal UA layout kept");
    assert!(!doc.query_selector_all(":modal").contains(&d), ":modal no longer matches");
    assert!(rendered(&doc, d));
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(2600));
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(2610));
    assert_eq!(kind(&doc, d), None);
}

/// css-position-4 §3.1: boxes rendered in the top layer stack above any
/// author z-index, in top-layer order.
#[test]
fn top_layer_boxes_stack_above_author_z_index_in_insertion_order() {
    use crate::renderer::display_list_builder::stacking_order_level;
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut doc = parse_html("<div id=b popover=manual></div><div id=a popover=manual></div>\
        <div id=r style='position:fixed;z-index:2147483647'></div>");
    let (a, b, r) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("b").unwrap(),
        doc.get_element_by_id("r").unwrap());
    let mut engine = LayoutEngine::new();
    assert!(doc.show_popover(a));
    assert!(doc.show_popover(b));
    relayout(&mut doc, &mut engine, &clock, start);
    let level = |id| stacking_order_level(doc.find_webcore(id).unwrap());
    assert!(level(b) > level(a), "b was shown last");
    assert!(level(a) >= level(r) - 0x1_0000 && level(a) > 0);
}
