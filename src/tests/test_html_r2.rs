//! HTML compliance lane r2: the parser keeps text as written (HTML §13.2.6;
//! white space collapses in layout, CSS Text §4), and `innerHTML` runs the
//! fragment parsing algorithm with its element as the context (§13.4).

fn child_texts(doc: &crate::types::Document, id: u32) -> Vec<String> {
    doc.child_nodes(id).into_iter().map(|child| match doc.node_name(child) {
        name if name == "#text" => format!("#{}", doc.node_value(child).unwrap_or_default()),
        name => name,
    }).collect()
}

#[test]
fn parsed_text_is_kept_as_written() {
    let doc = crate::html::parse_html("<p id=p>a\n  b</p>");
    assert_eq!(doc.text_content(doc.get_element_by_id("p").unwrap()), "a\n  b");
    // Text at the body's level, no `<body>` tag: kept verbatim, white space
    // between inline elements included; the white space before the body
    // starts is not body content (§13.2.6.4.6).
    let doc = crate::html::parse_html("<!doctype html>\n<title>t</title>\n  lead\n  text<b>x</b>\n  <i>y</i>\t\n");
    let body = doc.body().unwrap();
    assert_eq!(child_texts(&doc, body), ["#lead\n  text", "B", "#\n  ", "I", "#\t\n"]);
    assert_eq!(doc.inner_html(body), "lead\n  text<b>x</b>\n  <i>y</i>\t\n");
    // A no-break space is not white space to the parser.
    let doc = crate::html::parse_html("<b>x</b>\u{a0}<i>y</i>");
    assert_eq!(child_texts(&doc, doc.body().unwrap()), ["B", "#\u{a0}", "I"]);
}

#[test]
fn inner_html_parses_in_the_context_element() {
    let mut doc = crate::html::parse_html("<pre id=pre></pre><div id=div></div><style id=style></style>\
        <textarea id=area></textarea><title id=title></title>");
    let id = |doc: &crate::types::Document, name: &str| doc.get_element_by_id(name).unwrap();
    // The leading-LF rule belongs to a `<pre>` start tag the parser sees,
    // not to a fragment whose context is a pre.
    let pre = id(&doc, "pre");
    doc.set_inner_html(pre, "\nx\n<b>y</b>\n");
    assert_eq!(child_texts(&doc, pre), ["#\nx\n", "B", "#\n"]);
    doc.set_inner_html(pre, "<pre>\nz</pre>");
    assert_eq!(doc.inner_html(pre), "<pre>z</pre>");
    // Generic context: leading white space and comments are content.
    let div = id(&doc, "div");
    doc.set_inner_html(div, "  lead <!--c--> <style>p{}</style>\r\nx");
    assert_eq!(child_texts(&doc, div), ["#  lead ", "#comment", "# ", "STYLE", "#\nx"]);
    // Raw text and RCDATA contexts: the whole markup is one Text node.
    let style = id(&doc, "style");
    doc.set_inner_html(style, "a > b { color: red } &amp; <p>");
    assert_eq!(child_texts(&doc, style), ["#a > b { color: red } &amp; <p>"]);
    let area = id(&doc, "area");
    doc.set_inner_html(area, "<b>&amp;</b></textarea>x");
    assert_eq!(child_texts(&doc, area), ["#<b>&</b></textarea>x"]);
    let title = id(&doc, "title");
    doc.set_inner_html(title, "a&lt;\n b");
    assert_eq!(child_texts(&doc, title), ["#a<\n b"]);
    doc.set_inner_html(title, "");
    assert!(doc.child_nodes(title).is_empty());
}

fn rect(doc: &crate::types::Document, name: &str) -> crate::types::Rect {
    doc.get_bounding_client_rect(doc.get_element_by_id(name).unwrap()).unwrap()
}

/// WPT css-text `tab-size/tab-min-rendered-width-1`: markup assigned to a
/// `<pre>` keeps its newlines and tabs, so every row is its own line.
#[test]
fn inner_html_into_pre_keeps_line_breaks() {
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html("<body style='margin:0;font:16px/20px monospace'><pre id=p></pre>", 400.0);
    let pre = doc.get_element_by_id("p").unwrap();
    doc.set_inner_html(pre, "<span id=a>a</span>&#9;<tt>foo</tt>\n<span id=b>b</span>&#9;<tt>bar</tt>\n");
    assert_eq!(doc.text_content(pre), "a\tfoo\nb\tbar\n");
    let mut pixmap = tiny_skia::Pixmap::new(400, 200).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let (a, b) = (rect(&doc, "a"), rect(&doc, "b"));
    assert!(b.y >= a.y + a.h - 0.5, "separate lines: a {a:?}, b {b:?}");
    assert_eq!(a.x, b.x);
}

/// Text kept as written renders as the collapsed text did: white space
/// collapses in layout (`white-space: normal`), and the white space between
/// inline elements is one word space.
#[test]
fn verbatim_text_renders_like_collapsed_text() {
    let page = |body: &str| format!("<!doctype html><style>body{{margin:4px;font:16px/20px sans-serif}}</style>{body}");
    let spaced = page("\n  Lorem   ipsum\n\tdolor <b id=b>sit</b>\n\n   <i id=i>amet</i>\n<p id=p>x\n   y</p>\n  tail\n   text\n");
    let single = page("Lorem ipsum dolor <b id=b>sit</b> <i id=i>amet</i><p id=p>x y</p>tail text");
    let mut renderer = crate::renderer::Renderer::new();
    let mut pixels = Vec::new();
    let mut rects = Vec::new();
    for html in [&spaced, &single] {
        let mut doc = renderer.load_html(html, 300.0);
        let mut pixmap = tiny_skia::Pixmap::new(300, 200).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        pixels.push(pixmap.data().to_vec());
        rects.push(["b", "i", "p"].map(|name| rect(&doc, name)));
    }
    assert_eq!(rects[0], rects[1]);
    assert!(rects[0][1].x > rects[0][0].x + rects[0][0].w + 1.0, "a word space between the inline elements");
    assert!(pixels[0] == pixels[1], "the same pixels");
}
