//! css-text-3 §8.2 `hanging-punctuation` (WPT
//! `css-text/hanging-punctuation/*`). Chrome 155 does not support it; this
//! follows the spec and WPT: `first` hangs an opening bracket or quote
//! outside the start of the block's first line (into `text-indent`),
//! `last` a closing one outside the end of its last line, `force-end` a
//! stop or comma at every line end and `allow-end` one that would not fit
//! otherwise. A `first` glyph opening the content, a `last` glyph ending
//! it and `force-end` stops take no intrinsic width (WPT
//! `hanging-punctuation-variable-font-size`, `hanging-scrollable-001`).

use crate::Renderer;

fn load(body: &str) -> crate::types::Document {
    let mut renderer = Renderer::new();
    renderer.load_html(&format!("<!doctype html><meta charset=utf-8><style>body{{margin:0;font:20px monospace}}\
        div{{margin:0}}</style>{body}"), 800.0)
}

fn node<'a>(doc: &'a crate::types::Document, id: &str) -> &'a crate::types::WebCore {
    crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap()
}

fn lines(doc: &crate::types::Document, id: &str) -> usize { node(doc, id).layout.line_cache.len() }

/// The x of the line's second character, relative to the content box.
fn second_x(doc: &crate::types::Document, id: &str, line: usize) -> f32 {
    let line = &node(doc, id).layout.line_cache[line];
    line.text_x_offset + line.char_x[1]
}

#[test]
fn hanging_punctuation_parses_and_computes() {
    let doc = load("<div id=a style='hanging-punctuation: last first'><span id=b>x</span></div>\
        <div id=c style='hanging-punctuation: force-end allow-end'></div>");
    assert_eq!(node(&doc, "a").style.text.hanging_punctuation, crate::css::text_spacing::HANG_FIRST
        | crate::css::text_spacing::HANG_LAST);
    assert_eq!(node(&doc, "b").style.text.hanging_punctuation, node(&doc, "a").style.text.hanging_punctuation,
        "inherited");
    assert_eq!(node(&doc, "c").style.text.hanging_punctuation, 0, "invalid");
}

#[test]
fn first_hangs_an_opening_bracket_on_the_first_line_only() {
    let doc = load("<div id=w style='width:max-content'>(</div>\
        <div id=h style='hanging-punctuation:first;width:400px'>(abc def<br>(ghi</div>\
        <div id=p style='width:400px'>(abc def<br>(ghi</div>");
    let bracket = node(&doc, "w").layout.content_rect.w;
    assert!(bracket > 5.0);
    assert!((second_x(&doc, "h", 0) - (second_x(&doc, "p", 0) - bracket)).abs() < 0.05,
        "first line hangs: {} vs {}", second_x(&doc, "h", 0), second_x(&doc, "p", 0));
    assert!((second_x(&doc, "h", 1) - second_x(&doc, "p", 1)).abs() < 0.05, "the line after <br> does not");
    // A decorated inline-start edge keeps the bracket inside.
    let doc = load("<div id=h style='hanging-punctuation:first'><span style='border-left:4px solid'>(abc</span></div>\
        <div id=p><span style='border-left:4px solid'>(abc</span></div>");
    assert!((second_x(&doc, "h", 0) - second_x(&doc, "p", 0)).abs() < 0.05);
}

#[test]
fn end_hanging_stops_and_closing_marks_fit_lines() {
    let doc = load("<div id=w style='width:max-content'>ab cd</div>");
    let fit = node(&doc, "w").layout.content_rect.w + 0.5;
    let doc = load(&format!("<style>.f{{width:{fit}px}}</style>\
        <div id=plain class=f>ab cd,</div>\
        <div id=allow class=f style='hanging-punctuation:allow-end'>ab cd,</div>\
        <div id=allow2 class=f style='hanging-punctuation:allow-end'>ab cd,,</div>\
        <div id=force class=f style='hanging-punctuation:force-end'>ab cd,</div>\
        <div id=last class=f style='hanging-punctuation:last'>ab cd)</div>\
        <div id=notlast class=f style='hanging-punctuation:last'>ab cd)<br>x</div>"));
    assert_eq!(lines(&doc, "plain"), 2);
    assert_eq!(lines(&doc, "allow"), 1, "the comma hangs");
    assert_eq!(lines(&doc, "allow2"), 2, "only the overflowing last stop hangs");
    assert_eq!(lines(&doc, "force"), 1);
    assert_eq!(lines(&doc, "last"), 1, "the closing bracket ends the last line");
    assert_eq!(lines(&doc, "notlast"), 3, "only on the last line");
}

#[test]
fn hanging_glyphs_take_no_intrinsic_width() {
    // Inline-blocks measure through the items; floats take a fallback
    // that does not see the hang yet (tracked in cssgaps).
    let doc = load("<div><span id=plain style='display:inline-block'>1234</span></div>\
        <div><span id=first style='display:inline-block;hanging-punctuation:first'>(1234</span></div>\
        <div><span id=last style='display:inline-block;hanging-punctuation:last'>1234)</span></div>\
        <div><span id=both style='display:inline-block;hanging-punctuation:first last'>(1234)</span></div>\
        <div id=min style='width:min-content;hanging-punctuation:last'>12 34)</div>\
        <div id=min0 style='width:min-content'>12 34</div>");
    let width = |id: &str| node(&doc, id).layout.content_rect.w;
    for id in ["first", "last", "both"] {
        assert!((width(id) - width("plain")).abs() < 0.05, "#{id}: {} vs {}", width(id), width("plain"));
    }
    assert!((width("min") - width("min0")).abs() < 0.05, "min-content: {} vs {}", width("min"), width("min0"));
}
