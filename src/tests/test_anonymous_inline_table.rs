//! CSS 2.1 §17.2.1 rule 3: misparented table-internal boxes under an inline
//! box are wrapped in an anonymous *inline* table.

/// `span > div{display:table-header-group}` stays on the line between its
/// neighbours (Chrome 154: `aa`, the wrapped group and `bb` sit side by side
/// on one line) instead of splitting it as a block in an inline.
#[test]
fn table_internal_box_under_inline_gets_inline_table_wrapper() {
    let html = "<!doctype html><body style='margin:0;font:20px/1 monospace'><div style='width:400px'>\
        <span id=a>aa</span><span><div id=c style='display:table-header-group'>\
        <div style='display:table-cell'>XY</div></div></span><span id=b>bb</span></div>";
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 1280.0, 733.0);
    let rect = |id| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let (a, c, b) = (rect("a"), rect("c"), rect("b"));
    // `aa` and `XY` are both two monospace glyphs: the group starts one
    // group width in, and `bb` follows it.
    assert!((c.x - c.w).abs() < 1.0 && (b.x - (c.x + c.w)).abs() < 1.0,
        "not inline: a {a:?}, c {c:?}, b {b:?}");
    assert!((c.y - a.y).abs() < 6.0 && (b.y - a.y).abs() < 0.5, "not one line: a {a:?}, c {c:?}, b {b:?}");
    // `#a` ends at its own text, not after the following atomic (it was
    // 48px wide, `aa` plus the inline table).
    assert!((a.w - c.w).abs() < 0.5 && a.x.abs() < 0.5, "a spans the table: a {a:?}, c {c:?}");
}

/// The same for an explicit atomic inline after a span's text: the span's
/// client rect ends where its text does.
#[test]
fn span_before_an_atomic_inline_ends_at_its_text() {
    for atomic in ["inline-block", "inline-table", "inline-flex"] {
        let html = format!("<!doctype html><body style='margin:0;font:20px/1 monospace'><div style='width:400px'>\
            <span id=a>aa</span><span><span id=c style='display:{atomic}'>XY</span></span><span id=b>bb</span></div>");
        let mut r = crate::Renderer::new();
        let doc = r.load_html_with_base(&html, "", 1280.0, 733.0);
        let rect = |id| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
        let (a, c, b) = (rect("a"), rect("c"), rect("b"));
        assert!((a.right() - c.x).abs() < 0.5 && (a.w - c.w).abs() < 0.5, "{atomic}: a {a:?}, c {c:?}");
        assert!((b.x - c.right()).abs() < 0.5, "{atomic}: b {b:?}, c {c:?}");
    }
}

/// Probe (ignored): client rects of the spans around an anonymous inline table.
#[test]
#[ignore]
fn probe_anonymous_inline_table_rects() {
    let inner = std::env::var("WC_PROBE_INNER").unwrap_or_else(|_| "<div id=c style='display:table-header-group'>\
        <div style='display:table-cell'>XY</div></div>".into());
    let html = format!("<!doctype html><body style='margin:0;font:20px/1 monospace'><div style='width:400px'>\
        <span id=a>aa</span><span id=s>{inner}</span><span id=b>bb</span></div>");
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(&html, "", 1280.0, 733.0);
    let div = &doc.root.children[1].children[0];
    for line in &div.layout.line_cache {
        eprintln!("line start={} len={} x={} w={} char_x={:?}", line.text_start, line.text_length, line.x, line.width, line.char_x);
    }
    for id in ["a", "s", "c", "b"] {
        let Some(node) = doc.get_element_by_id(id) else { continue };
        let rects = doc.get_client_rects(node);
        let n = doc.get_node(node).unwrap();
        eprintln!("{id}: {rects:?} frags={:?} border={:?}", n.layout.box_fragments, n.layout.border_rect);
    }
    fn dump(node: &crate::types::WebCore, depth: usize) {
        eprintln!("{}{} {:?} {:?} {:?}", "  ".repeat(depth), node.tag, node.used_display(), node.layout.border_rect, node.layout.box_fragments);
        for child in node.effective_children() { dump(child, depth + 1); }
    }
    dump(&doc.root, 0);
}
