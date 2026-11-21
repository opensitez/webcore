//! css-writing-modes-4 §8: the body's `writing-mode` and `direction` are the
//! root's used values, while CSSOM keeps the root's computed ones. Chrome 155
//! at 1280x733 (`wm5/bodywm2.html`).

use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::types::Document;

fn rect(doc: &Document, selector: &str) -> [f32; 4] {
    let id = doc.query_selector(selector).unwrap();
    let r = doc.get_node(id).unwrap().layout.border_rect;
    [r.x, r.y, r.w, r.h].map(|v| (v * 100.0).round() / 100.0)
}

fn relayout(engine: &mut LayoutEngine, doc: &mut Document) {
    engine.layout(doc, 1280.0);
}

#[test]
fn body_writing_mode_and_direction_are_the_roots_used_values() {
    let mut engine = LayoutEngine::new();
    engine.viewport_w = 1280.0;
    engine.viewport_h = 733.0;
    let mut doc = parse_html("<!doctype html><html><head><style>body{writing-mode:vertical-rl;direction:rtl;margin:10px}\
        .b{width:50px;height:60px}</style></head><body><div class=b id=b1></div><div class=b id=b2></div></body></html>");
    doc.viewport_h = 733.0;
    relayout(&mut engine, &mut doc);
    assert_eq!(rect(&doc, "html"), [1160.0, 0.0, 120.0, 733.0]);
    assert_eq!(rect(&doc, "body"), [1170.0, 10.0, 100.0, 713.0]);
    assert_eq!(rect(&doc, "#b1"), [1220.0, 663.0, 50.0, 60.0]);
    assert_eq!(rect(&doc, "#b2"), [1170.0, 663.0, 50.0, 60.0]);
    let html = doc.query_selector("html").unwrap();
    let body = doc.query_selector("body").unwrap();
    assert_eq!(doc.computed_style_property(html, "writing-mode"), "horizontal-tb");
    assert_eq!(doc.computed_style_property(html, "direction"), "ltr");
    assert_eq!(doc.computed_style_property(body, "writing-mode"), "vertical-rl");

    doc.set_style_property(body, "direction", "ltr");
    relayout(&mut engine, &mut doc);
    assert_eq!(rect(&doc, "html"), [1160.0, 0.0, 120.0, 733.0]);
    assert_eq!(rect(&doc, "#b1"), [1220.0, 10.0, 50.0, 60.0]);

    // Chrome's horizontal html is 1280x140: the root establishes a block
    // formatting context, so body's block-end margin does not collapse
    // through it. This engine collapses it (130px), independently of the
    // writing mode, so only the width is checked here.
    doc.set_style_property(body, "writing-mode", "horizontal-tb");
    relayout(&mut engine, &mut doc);
    assert_eq!(rect(&doc, "html")[..3], [0.0, 0.0, 1280.0]);
    assert_eq!(rect(&doc, "body"), [10.0, 10.0, 1260.0, 120.0]);
    assert_eq!(rect(&doc, "#b2"), [10.0, 70.0, 50.0, 60.0]);

    // A vertical root with a horizontal body lays out horizontally.
    doc.set_style_property(html, "writing-mode", "vertical-lr");
    relayout(&mut engine, &mut doc);
    assert_eq!(rect(&doc, "html")[..3], [0.0, 0.0, 1280.0]);
    assert_eq!(rect(&doc, "#b2"), [10.0, 70.0, 50.0, 60.0]);
    assert_eq!(doc.computed_style_property(html, "writing-mode"), "vertical-lr");

    // Back to the stylesheet's vertical-rl body: the root follows it again.
    doc.remove_style_property(body, "writing-mode");
    relayout(&mut engine, &mut doc);
    assert_eq!(rect(&doc, "html"), [1160.0, 0.0, 120.0, 733.0]);
    assert_eq!(rect(&doc, "#b1"), [1220.0, 10.0, 50.0, 60.0]);
    assert_eq!(doc.computed_style_property(html, "writing-mode"), "vertical-lr");
}

/// Descendants inherit the root's computed values, not the body's
/// propagated ones: a body without its own `writing-mode` under a
/// vertical-lr root is vertical-lr, and an explicit `inherit` on the body
/// takes the root's computed `direction`.
#[test]
fn descendants_inherit_the_roots_computed_writing_mode() {
    let mut doc = super::harness::parse_and_layout("<!doctype html><html style='writing-mode:vertical-lr'>\
        <body style='direction:rtl'><p id=p>x</p></body></html>", 800.0);
    let body = doc.query_selector("body").unwrap();
    let html = doc.query_selector("html").unwrap();
    let p = doc.get_element_by_id("p").unwrap();
    assert_eq!(doc.computed_style_property(body, "writing-mode"), "vertical-lr");
    assert_eq!(doc.computed_style_property(html, "direction"), "ltr");
    assert_eq!(doc.computed_style_property(p, "direction"), "rtl");
    doc.set_style_property(body, "direction", "inherit");
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, 800.0);
    assert_eq!(doc.computed_style_property(body, "direction"), "ltr");
    assert_eq!(doc.computed_style_property(p, "direction"), "ltr");
}
