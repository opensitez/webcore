//! `<script>` elements are part of the tree wherever the parser meets them
//! (HTML §13.2.6.4.4): in the head, as a body child, and nested. Their
//! default display comes from the UA stylesheet.

use crate::renderer::Renderer;

fn load(html: &str) -> (Renderer, crate::types::Document) {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 400.0, 300.0);
    renderer.layout_engine().layout(&mut doc, 400.0);
    (renderer, doc)
}

#[test]
fn head_and_body_child_scripts_are_elements_of_the_tree() {
    let (_, doc) = load("<!doctype html><head><script src=h.js></script></head>\
        <body><p id=a>x</p><script>var x = 1;</script><div><script id=n>2</script></div></body>");
    let scripts = doc.query_selector_all("script");
    assert_eq!(scripts.len(), 3, "head, body child and nested scripts");
    assert!(doc.query_selector("head > script[src='h.js']").is_some());
    let body_child = doc.query_selector("body > script").expect("a body-child script");
    assert_eq!(doc.text_content(body_child), "var x = 1;");
    assert_eq!(doc.query_selector("#a + script"), Some(body_child));
}

/// The kept script has no box: sibling layout is as before, and sibling
/// selectors count it as Chrome does (`#b` is the third child).
#[test]
fn a_body_script_adds_no_box_and_counts_as_a_sibling() {
    let page = |script: &str| format!("<!doctype html><style>body{{margin:0}}p{{margin:0;height:20px}}\
        p:nth-child(3){{height:30px}}</style><body><p id=a>x</p>{script}<p id=b>y</p><p id=c>z</p></body>");
    let (_, with) = load(&page("<script>var x;</script>"));
    let (_, without) = load(&page(""));
    let rect = |doc: &crate::types::Document, id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect;
    assert_eq!(rect(&with, "b").y, rect(&without, "b").y);
    // Chrome: with the script, #b is child 3; without it, #c is.
    assert_eq!(rect(&with, "b").h, 30.0);
    assert_eq!(rect(&without, "c").h, 30.0);
    let script = with.query_selector("script").unwrap();
    assert_eq!(with.get_node(script).unwrap().layout.border_rect.h, 0.0);
}

#[test]
fn author_display_applies_to_parsed_scripts_and_their_generated_content() {
    let (_, mut doc) = load(r#"<!doctype html><head><style>
        head { display: block }
        script.visible { display: block; font: 20px/1 sans-serif; border: 2px solid }
        script.visible::before { content: attr(data-label) }
        </style><script id=h class=visible data-label=Head type=text/plain></script>
        <script id=hidden type=text/plain>Hidden</script></head>
        <body><script id=b class=visible data-label=Body type=text/plain></script>
        <div><script id=n class=visible data-label=Nested type=text/plain>Raw source</script></div></body>"#);
    for (id, label, source) in [("h", "Head", ""), ("b", "Body", ""), ("n", "Nested", "Raw source")] {
        let node_id = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property(node_id, "display"), "block", "{id}");
        let node = doc.get_node(node_id).unwrap();
        assert_eq!(node.layout.border_rect.h, 24.0, "{id}");
        assert_eq!(node.style.before_content, label, "{id}");
        assert_eq!(doc.text_content(node_id), source, "{id}");
    }
    let hidden = doc.get_element_by_id("hidden").unwrap();
    assert_eq!(doc.computed_style_property(hidden, "display"), "none");
    assert_eq!(doc.get_node(hidden).unwrap().layout.border_rect.h, 0.0);
}

/// HTML §13.2.6.4.4: a raw text or RCDATA element's content is its Text
/// child, in the head and the body, so `textContent`, `firstChild` and
/// `innerHTML` see a script's source (css-paint-api's worklet code is read
/// from `<script type=text/worklet>.textContent`).
#[test]
fn raw_text_elements_keep_their_source_as_a_text_child() {
    let (_, doc) = load("<!doctype html><head><script id=h>var a = '<b>';</script><title id=t>T &amp; U</title>\
        </head><body><script id=b type=text/worklet>registerPaint('x', class {});</script>\
        <style id=s>p{color:red}</style><textarea id=ta>a &lt; b</textarea><xmp id=x><i></xmp></body>");
    let id = |name: &str| doc.get_element_by_id(name).unwrap();
    assert_eq!(doc.text_content(id("h")), "var a = '<b>';");
    assert_eq!(doc.text_content(id("b")), "registerPaint('x', class {});");
    let first = doc.first_child(id("b")).expect("a Text child");
    assert_eq!(doc.node_type(first), 3);
    assert_eq!(doc.text_content(first), "registerPaint('x', class {});");
    assert_eq!(doc.inner_html(id("b")), "registerPaint('x', class {});", "raw text serializes verbatim");
    assert_eq!(doc.inner_html(id("h")), "var a = '<b>';");
    // Unchanged: RCDATA is decoded, raw text is not.
    assert_eq!(doc.text_content(id("t")), "T & U");
    assert_eq!(doc.text_content(id("ta")), "a < b");
    assert_eq!(doc.text_content(id("x")), "<i>");
    assert_eq!(doc.text_content(id("s")), "p{color:red}");
    assert_eq!(doc.child_nodes(id("b")).len(), 1, "one copy of the source");
}

/// The element's source and its Text child are one: a body `<style>`'s
/// sheet follows `textContent` and an edit of the Text node's data.
#[test]
fn a_parsed_body_style_follows_its_text_child() {
    let (mut renderer, mut doc) = load("<!doctype html><body><p id=p>x</p><style id=s>#p{color:rgb(255, 0, 0)}</style></body>");
    let p = doc.get_element_by_id("p").unwrap();
    let s = doc.get_element_by_id("s").unwrap();
    assert_eq!(doc.computed_style_property(p, "color"), "rgb(255, 0, 0)");
    doc.set_text_content(s, "#p{color:rgb(0, 128, 0)}");
    renderer.layout_engine().layout(&mut doc, 400.0);
    assert_eq!(doc.computed_style_property(p, "color"), "rgb(0, 128, 0)");
    let text = doc.first_child(s).unwrap();
    doc.set_text_data(text, "#p{color:rgb(0, 0, 255)}");
    renderer.layout_engine().layout(&mut doc, 400.0);
    assert_eq!(doc.computed_style_property(p, "color"), "rgb(0, 0, 255)");
}

/// The streaming parser gives a script its Text child too.
#[test]
fn a_streamed_script_keeps_its_source_as_a_text_child() {
    let mut frame = crate::frame::EngineFrame::empty(400.0, 200.0);
    frame.start_streaming("https://example.test/scripts");
    frame.feed_html_chunk(b"<body><script id=a>var x = '</scr");
    frame.feed_html_chunk(b"ipt'.length;</script><p>after</p>");
    frame.update_frame();
    let a = frame.doc.get_element_by_id("a").unwrap();
    // `</script'` is not an end tag: the source runs to the real one.
    assert_eq!(frame.doc.text_content(a), "var x = '</script'.length;");
    assert!(frame.doc.query_selector("p").is_some());
}
