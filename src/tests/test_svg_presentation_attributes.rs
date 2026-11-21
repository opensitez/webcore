//! SVG 2 §6.6 presentation attributes that map straight onto supported CSS
//! properties (cssgaps row "Native SVG geometry, paint servers and
//! use/symbol", svg r10). Mirrors WPT svg/styling
//! `presentation-attributes-relevant.html`,
//! `presentation-attributes-irrelevant.html` and `presentation-attributes.js`
//! (testharness; no runner in this binary): an attribute changes the computed
//! value on a relevant and an irrelevant SVG element alike, author CSS and
//! the `style` attribute beat it, an invalid value is ignored, and an HTML
//! element does not take it. `shape-rendering`, `alignment-baseline`,
//! `baseline-shift` and `color-rendering` are not supported properties, and
//! `color-interpolation` parses but has no computed value (`apply_noop`), so
//! none of them maps an attribute.

use crate::html::parse_html;
use tiny_skia::Pixmap;

/// (attribute, value, relevant element, irrelevant element, invalid value),
/// from the WPT `PROPERTIES` table. `image-rendering` uses `pixelated`, the
/// table's alternative to the unsupported legacy `optimizeSpeed`.
const MAPPED: &[(&str, &str, &str, &str, &str)] = &[
    ("cursor", "pointer", "g", "defs", "bogus"),
    ("letter-spacing", "1px", "text", "rect", "bogus"),
    ("word-spacing", "1", "text", "rect", "bogus"),
    ("text-decoration", "underline", "text", "rect", "bogus"),
    ("text-rendering", "geometricPrecision", "text", "rect", "bogus"),
    ("image-rendering", "pixelated", "image", "path", "bogus"),
    ("font-stretch", "expanded", "text", "rect", "bogus"),
    ("font-variant", "small-caps", "text", "rect", "bogus"),
    ("pointer-events", "none", "g", "linearGradient", "bogus"),
    ("visibility", "hidden", "g", "linearGradient", "bogus"),
    ("display", "block", "g", "rect", "bogus"),
    ("font-size-adjust", "0.5", "text", "rect", "bogus"),
];

fn computed(markup: &str, property: &str) -> String {
    let mut doc = parse_html(&format!("<svg id=svg>{markup}</svg>"));
    let id = doc.get_element_by_id("e").unwrap();
    doc.computed_style_property(id, property)
}

#[test]
fn straight_presentation_attributes_set_their_property_on_any_svg_element() {
    for &(attr, value, relevant, irrelevant, invalid) in MAPPED {
        for element in [relevant, irrelevant] {
            let before = computed(&format!("<{element} id=e stroke=red/>"), attr);
            let after = computed(&format!("<{element} id=e {attr}='{value}' stroke=red/>"), attr);
            assert_ne!(before, after, "{attr}='{value}' on <{element}>");
            let bad = computed(&format!("<{element} id=e {attr}='{invalid}'/>"), attr);
            assert_eq!(before, bad, "invalid {attr}='{invalid}' on <{element}> is ignored");
        }
    }
}

#[test]
fn author_css_and_style_attribute_beat_straight_presentation_attributes() {
    for &(attr, value, relevant, _, _) in MAPPED {
        let initial = computed(&format!("<{relevant} id=e/>"), attr);
        let sheet = computed(
            &format!("<style>#e{{{attr}:initial}}</style><{relevant} id=e {attr}='{value}'/>"),
            attr,
        );
        assert_eq!(sheet, initial, "a style sheet beats {attr}='{value}'");
        let inline = computed(&format!("<{relevant} id=e style='{attr}:initial' {attr}='{value}'/>"), attr);
        assert_eq!(inline, initial, "the style attribute beats {attr}='{value}'");
    }
}

#[test]
fn html_elements_take_no_svg_presentation_attributes() {
    for &(attr, value, _, _, _) in MAPPED {
        if attr == "display" {
            continue;
        }
        let mut doc = parse_html(&format!("<div id=a></div><div id=b {attr}='{value}'></div>"));
        let (a, b) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("b").unwrap());
        assert_eq!(
            doc.computed_style_property(a, attr),
            doc.computed_style_property(b, attr),
            "{attr} on an HTML <div>"
        );
    }
}

fn render(html: &str) -> Pixmap {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(html, 100.0, 60.0);
    let mut pixmap = Pixmap::new(100, 60).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

fn rgb(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
    let c = pm.pixel(x, y).unwrap().demultiply();
    (c.red(), c.green(), c.blue())
}

/// `display="none"` hides an SVG child for the DOM's computed style and the
/// native painter alike, and an author `display` beats it in both.
#[test]
fn display_none_attribute_agrees_between_dom_and_painter() {
    let markup = "<style>body{margin:0}#shown{display:inline}</style>\
        <svg width=100 height=60><rect width=100 height=60 fill=lime/>\
        <rect id=hidden display=none width=50 height=60 fill=red/>\
        <rect id=shown display=none x=50 width=50 height=60 fill=blue/></svg>";
    let mut doc = parse_html(markup);
    let (hidden, shown) = (doc.get_element_by_id("hidden").unwrap(), doc.get_element_by_id("shown").unwrap());
    assert_eq!(doc.computed_style_property(hidden, "display"), "none");
    assert_eq!(doc.computed_style_property(shown, "display"), "inline");
    let pm = render(markup);
    assert_eq!(rgb(&pm, 25, 30), (0, 255, 0), "display=none rect is not painted");
    assert_eq!(rgb(&pm, 75, 30), (0, 0, 255), "author display beats the attribute in the painter");
}

/// `visibility="hidden"` inherits, and a child's own `visibility="visible"`
/// shows it again (CSS 2 §11.2), for computed style and paint.
#[test]
fn visibility_hidden_attribute_inherits_and_a_child_can_override() {
    let markup = "<style>body{margin:0}</style><svg width=100 height=60>\
        <rect width=100 height=60 fill=lime/><g id=g visibility=hidden>\
        <rect id=a width=50 height=60 fill=red/>\
        <rect id=b visibility=visible x=50 width=50 height=60 fill=blue/></g></svg>";
    let mut doc = parse_html(markup);
    let (a, b) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("b").unwrap());
    assert_eq!(doc.computed_style_property(a, "visibility"), "hidden");
    assert_eq!(doc.computed_style_property(b, "visibility"), "visible");
    let pm = render(markup);
    assert_eq!(rgb(&pm, 25, 30), (0, 255, 0), "inherited hidden is not painted");
    assert_eq!(rgb(&pm, 75, 30), (0, 0, 255), "visible child of a hidden group is painted");
}
