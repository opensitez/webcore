//! fill-stroke-3 §text-decor: `text-decoration-fill` / `text-decoration-stroke`
//! (`match-text | <paint>`), the grammar WPT `css/fill-stroke/text-decoration-*`
//! and `inheritance.html` check. Chrome 155 does not implement either property;
//! the spec grammar is followed.
use crate::css::parser::declaration_is_valid;
use crate::css::properties::{is_inherited, PropertyId};
use crate::types::Document;

#[test]
fn text_decoration_fill_and_stroke_take_the_paint_grammar() {
    for property in ["text-decoration-fill", "text-decoration-stroke"] {
        for value in ["match-text", "none", "context-fill", "context-stroke", "rgb(12, 34, 56)",
            "currentcolor", "url(\"https://example.com/\")", "url(\"https://example.com/\") none",
            "url(\"https://example.com/\") rgb(12, 34, 56)", "url(#server) currentColor"] {
            assert!(declaration_is_valid(property, value), "{property}: {value}");
        }
        for value in ["auto", "none red", "none url(\"https://example.com/\")",
            "red url(\"https://example.com/\")", "url(\"https://example.com/\") none red",
            "url(\"https://example.com/\") match-text", "context-fill none"] {
            assert!(!declaration_is_valid(property, value), "{property}: {value}");
        }
    }
    assert!(!is_inherited(PropertyId::TextDecorationFill));
    assert!(!is_inherited(PropertyId::TextDecorationStroke));
}

#[test]
fn text_decoration_fill_and_stroke_compute_as_specified() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(r#"<style>
        #parent { text-decoration-fill: context-stroke; text-decoration-stroke: rgb(12, 34, 56); }
        #a { text-decoration-fill: none; text-decoration-stroke: url("https://example.com/") rgb(12, 34, 56) }
        #b { text-decoration-fill: url("https://example.com/") none; text-decoration-stroke: context-fill }
        #c { text-decoration-fill: red; text-decoration-fill: auto; text-decoration-stroke: inherit }
        #d { text-decoration-fill: url(a) }
        </style>
        <div id=parent><span id=a>a</span><span id=b>b</span><span id=c>c</span><span id=d>d</span>
        <span id=e>e</span></div>"#, 400.0);
    let value = |doc: &mut Document, id: &str, property: &str| {
        let node = doc.get_element_by_id(id).unwrap();
        doc.computed_style_property(node, property)
    };
    assert_eq!(value(&mut doc, "parent", "text-decoration-fill"), "context-stroke");
    assert_eq!(value(&mut doc, "parent", "text-decoration-stroke"), "rgb(12, 34, 56)");
    assert_eq!(value(&mut doc, "a", "text-decoration-fill"), "none");
    assert_eq!(value(&mut doc, "a", "text-decoration-stroke"), "url(\"https://example.com/\") rgb(12, 34, 56)");
    assert_eq!(value(&mut doc, "b", "text-decoration-fill"), "url(\"https://example.com/\") none");
    assert_eq!(value(&mut doc, "b", "text-decoration-stroke"), "context-fill");
    // An invalid declaration drops; the earlier valid one stands.
    assert_eq!(value(&mut doc, "c", "text-decoration-fill"), "rgb(255, 0, 0)");
    assert_eq!(value(&mut doc, "c", "text-decoration-stroke"), "rgb(12, 34, 56)");
    assert_eq!(value(&mut doc, "d", "text-decoration-fill"), "url(\"a\")");
    // Not inherited: the initial value is `match-text`.
    assert_eq!(value(&mut doc, "e", "text-decoration-fill"), "match-text");
    assert_eq!(value(&mut doc, "e", "text-decoration-stroke"), "match-text");
}

fn painted_decoration(html: &str, text: &str) -> crate::renderer::display_list::TextDecoration {
    use crate::renderer::display_list::PaintCmd;
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(html, 400.0);
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(&doc.root,
        400.0, 200.0, 0.0, 0.0, doc.hovered_box, 0, &Default::default(), "",
        Some(&mut renderer.font_system as *mut _));
    list.commands.into_iter().find_map(|command| match command {
        PaintCmd::Text { text: painted, decoration, .. } if painted == text => Some(decoration),
        _ => None,
    }).unwrap_or_else(|| panic!("no text command for {text:?}"))
}

fn render(html: &str, w: u32, h: u32) -> tiny_skia::Pixmap {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(html, w as f32, h as f32);
    let mut pixels = tiny_skia::Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    pixels
}

fn count(pixels: &tiny_skia::Pixmap, wanted: impl Fn(u8, u8, u8) -> bool) -> usize {
    pixels.pixels().iter().filter(|p| { let c = p.demultiply(); wanted(c.red(), c.green(), c.blue()) }).count()
}

/// fill-stroke-3 §5: a `text-decoration-fill` paint replaces the line's
/// colour (`match-text` keeps `text-decoration-color`); `none` and paints
/// without a usable server draw no fill; the decorating box's fill reaches
/// the lines it propagates to descendants.
#[test]
fn text_decoration_fill_paints_the_lines() {
    use crate::types::Color;
    let colour = |style: &str| {
        let html = format!("<div style='color:red;text-decoration:underline;text-decoration-color:blue;{style}'>xx</div>");
        painted_decoration(&html, "xx").painted_layers()[0].color
    };
    assert_eq!(colour(""), Color::rgb(0, 0, 255));
    assert_eq!(colour("text-decoration-fill:match-text"), Color::rgb(0, 0, 255));
    assert_eq!(colour("text-decoration-fill:rgb(0, 128, 0)"), Color::rgb(0, 128, 0));
    assert_eq!(colour("text-decoration-fill:currentcolor"), Color::rgb(255, 0, 0));
    assert_eq!(colour("text-decoration-fill:url(#missing) rgb(1, 2, 3)"), Color::rgb(1, 2, 3));
    assert_eq!(colour("text-decoration-fill:none").a, 0);
    assert_eq!(colour("text-decoration-fill:context-fill").a, 0);
    let html = "<div style='text-decoration:underline;text-decoration-fill:rgb(0, 128, 0)'>a <b>bold</b></div>";
    assert_eq!(painted_decoration(html, "bold").painted_layers()[0].color, Color::rgb(0, 128, 0));
}

/// fill-stroke-3 §5 `text-decoration-stroke`: the lines carry the stroke
/// colour and the element's `stroke-width`; `match-text` (HTML text has no
/// stroke) and `none` stroke nothing.
#[test]
fn text_decoration_stroke_reaches_the_display_list() {
    use crate::types::Color;
    let stroke = |style: &str| {
        let html = format!("<div style='text-decoration:underline;{style}'>xx</div>");
        painted_decoration(&html, "xx").painted_layers()[0].stroke
    };
    assert_eq!(stroke(""), None);
    assert_eq!(stroke("text-decoration-stroke:none"), None);
    assert_eq!(stroke("text-decoration-stroke:rgb(0, 0, 255)"), Some((Color::rgb(0, 0, 255), 1.0, false)));
    assert_eq!(stroke("text-decoration-stroke:rgb(0, 0, 255);stroke-width:3px"), Some((Color::rgb(0, 0, 255), 3.0, false)));
    assert_eq!(stroke("text-decoration-stroke:rgb(0, 0, 255);paint-order:stroke"), Some((Color::rgb(0, 0, 255), 1.0, true)));
}

/// The stroke outlines every decoration style, over the fill.
#[test]
fn text_decoration_stroke_outlines_every_line_style() {
    for style in 0..=4u8 {
        let path = crate::renderer::display_list_replay::deco_outline_path(10.0, 100.0, 20.0, style, 4.0)
            .unwrap_or_else(|| panic!("style {style} has an outline"));
        let bounds = path.bounds();
        // A wavy line ends on a whole wave, as its fill does.
        let slack = if style == 4 { 4.0 * 4.0 + 4.0 } else { 1.0 };
        assert!(bounds.left() >= 10.0 - slack && bounds.right() <= 110.0 + slack, "style {style}: {bounds:?}");
        assert!(bounds.width() > 50.0, "style {style}: {bounds:?}");
    }
    let page = |style: &str| render(&format!("<style>body{{margin:0;background:white}}div{{font:40px/60px monospace;\
        color:transparent;text-decoration:underline {style};text-decoration-thickness:8px;\
        text-decoration-color:rgb(0,128,0)}}</style><div style='text-decoration-stroke:rgb(0,0,255);\
        stroke-width:2px'>xxxx</div><div style='margin-top:40px'>xxxx</div>"), 200, 200);
    for style in ["solid", "double", "dotted", "dashed", "wavy"] {
        let pixels = page(style);
        let blue_top = (0..90).flat_map(|y| (0..200).map(move |x| (x, y)))
            .filter(|&(x, y)| { let c = pixels.pixel(x, y).unwrap().demultiply(); c.blue() > 200 && c.red() < 60 && c.green() < 60 })
            .count();
        let blue_bottom = (100..200).flat_map(|y| (0..200).map(move |x| (x, y)))
            .filter(|&(x, y)| { let c = pixels.pixel(x, y).unwrap().demultiply(); c.blue() > 200 && c.red() < 60 && c.green() < 60 })
            .count();
        assert!(blue_top > 20, "{style}: stroked line paints its outline ({blue_top})");
        assert_eq!(blue_bottom, 0, "{style}: an unstroked line paints no stroke");
        assert!(count(&pixels, |r, g, b| r < 30 && g > 100 && g < 160 && b < 30) > 20, "{style}: fill stays");
    }
}
