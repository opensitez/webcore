//! css-text-3 §5.1: a soft wrap opportunity precedes and follows every
//! atomic inline, even next to U+00A0, but none sits between an atomic
//! inline and an adjacent UAX #14 GL, WJ or ZWJ character (WPT
//! `css-text/line-breaking/line-breaking-atomic-001`..`-027`).

use crate::Renderer;

fn line_count(body: &str) -> usize {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html(&format!("<!doctype html><meta charset=utf-8><style>body{{margin:0}}\
        div{{font:20px/1 monospace;width:30px}}span{{display:inline-block;width:20px;height:10px}}</style>\
        <div id=t>{body}</div>"), 800.0);
    let div = crate::dom::query_selector(&doc.root, "#t").unwrap();
    div.layout.line_cache.len()
}

#[test]
fn glue_characters_keep_atomic_inlines_on_their_line() {
    for glue in ["&#x202F;", "&#x2060;", "&#x200D;", "&#xFEFF;", "&#x180E;", "&#x34F;", "&#x2007;", "&#x2011;",
        "&#xF0C;"]
    {
        assert_eq!(line_count(&format!("A{glue}<span></span>")), 1, "{glue} before the atomic inline");
        assert_eq!(line_count(&format!("<span></span>{glue}B")), 1, "{glue} after the atomic inline");
    }
    // U+00A0 and ordinary letters still break around it.
    assert_eq!(line_count("AB&nbsp;<span></span>"), 2);
    assert_eq!(line_count("<span></span>&nbsp;AB"), 2);
    assert_eq!(line_count("A<span></span>"), 2);
    assert_eq!(line_count("<span></span>B"), 2);
}
