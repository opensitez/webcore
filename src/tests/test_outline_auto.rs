//! `outline-style: auto` (css-ui-4 §3.3). Grammar and serialization match
//! a Chrome 155 probe; paint matches Chrome's 2px focus ring, which straddles
//! the border edge pushed out by `outline-offset`.

use crate::html::parse_html;
use crate::Renderer;
use tiny_skia::Pixmap;

#[test]
fn outline_auto_parses_computes_and_serializes_like_chrome() {
    let mut doc = parse_html(r#"<style>#a { outline: auto } #b { outline: red auto thin }
        #c { outline-style: AUTO; outline-width: 5px } #d { outline: solid; outline: auto none }
        #e { outline: solid; outline-style: hidden } #f { outline: hidden }</style>
        <span id=a></span><span id=b></span><span id=c></span><span id=d></span><span id=e></span><span id=f></span>"#);
    let computed = |doc: &mut crate::types::Document, id: &str, property: &str| {
        doc.computed_style_property(doc.get_element_by_id(id).unwrap(), property)
    };
    assert_eq!(computed(&mut doc, "a", "outline-style"), "auto");
    assert_eq!(computed(&mut doc, "a", "outline-width"), "3px", "auto is not none, so the width computes");
    assert_eq!(computed(&mut doc, "b", "outline-style"), "auto");
    assert_eq!(computed(&mut doc, "b", "outline-width"), "1px");
    assert_eq!(computed(&mut doc, "b", "outline-color"), "rgb(255, 0, 0)");
    assert_eq!(computed(&mut doc, "c", "outline-style"), "auto");
    assert_eq!(computed(&mut doc, "c", "outline-width"), "5px");
    // `auto none` and `hidden` are invalid, so the earlier `solid` stays.
    assert_eq!(computed(&mut doc, "d", "outline-style"), "solid");
    assert_eq!(computed(&mut doc, "e", "outline-style"), "solid");
    assert_eq!(computed(&mut doc, "f", "outline-style"), "none");
    for (value, supported) in [("auto", true), ("thick auto", true), ("auto currentcolor", true),
        ("auto auto", false), ("auto none", false), ("hidden", false)] {
        assert_eq!(crate::css::supports_condition_matches(&format!("(outline: {value})")), supported, "outline: {value}");
    }
    assert!(crate::css::supports_condition_matches("(outline-style: auto)"));
    assert!(!crate::css::supports_condition_matches("(outline-style: hidden)"));
    assert!(!crate::css::supports_condition_matches("(border-style: auto)"));
    // Inline style keeps the longhand and the shorthand.
    let id = doc.get_element_by_id("a").unwrap();
    doc.set_style_property(id, "outline", "red auto 5px");
    assert_eq!(doc.get_style_property(id, "outline-style").as_deref(), Some("auto"));
    assert_eq!(doc.get_style_property(id, "outline").as_deref(), Some("red auto 5px"));
    doc.set_style_property(id, "outline", "");
    doc.set_style_property(id, "outline-style", "auto");
    assert_eq!(doc.get_style_property(id, "outline-style").as_deref(), Some("auto"));
}

fn render(html: &str) -> Pixmap {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 200.0);
    let mut pixmap = Pixmap::new(200, 120).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

fn rgb(pixmap: &Pixmap, x: u32, y: u32) -> [u8; 3] {
    let p = pixmap.pixel(x, y).unwrap().demultiply();
    [p.red(), p.green(), p.blue()]
}

#[test]
fn outline_auto_paints_a_two_pixel_ring_across_the_border_edge() {
    // Chrome 155, box at 20,20 40x20: the ring covers x 19-20 on the left
    // and x 60-61 on the right of row 30 whatever the width; with
    // `outline-offset: 4px` it covers 15-16.
    for width in ["1px", "3px", "6px"] {
        let pixmap = render(&format!("<!doctype html><style>body{{margin:0;background:#fff}}\
            div{{position:absolute;left:20px;top:20px;width:40px;height:20px;background:#ddd;\
            outline:auto {width} black}}</style><div></div>"));
        assert_eq!(rgb(&pixmap, 18, 30), [255, 255, 255], "{width}: outside the ring");
        assert_eq!(rgb(&pixmap, 19, 30), [0, 0, 0], "{width}: ring outside the edge");
        assert_eq!(rgb(&pixmap, 20, 30), [0, 0, 0], "{width}: ring inside the edge");
        assert_eq!(rgb(&pixmap, 21, 30), [221, 221, 221], "{width}: box");
        assert_eq!(rgb(&pixmap, 59, 30), [0, 0, 0], "{width}: right ring inside");
        assert_eq!(rgb(&pixmap, 60, 30), [0, 0, 0], "{width}: right ring outside");
        assert_eq!(rgb(&pixmap, 61, 30), [255, 255, 255], "{width}: right outside");
        // The square box's ring is rounded: its outer corner pixel is lighter.
        assert!(rgb(&pixmap, 19, 19)[0] > 100, "{width}: rounded corner {:?}", rgb(&pixmap, 19, 19));
    }
    let pixmap = render("<!doctype html><style>body{margin:0;background:#fff}\
        div{position:absolute;left:20px;top:20px;width:40px;height:20px;background:#ddd;\
        outline:auto green;outline-offset:4px}</style><div></div>");
    assert_eq!(rgb(&pixmap, 14, 30), [255, 255, 255]);
    assert_eq!(rgb(&pixmap, 15, 30), [0, 128, 0]);
    assert_eq!(rgb(&pixmap, 16, 30), [0, 128, 0]);
    assert_eq!(rgb(&pixmap, 17, 30), [255, 255, 255]);
}
