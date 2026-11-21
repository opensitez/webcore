//! css-text-4 §2.3 `word-space-transform` (WPT
//! `css-text/word-space-transform/*`): U+200B and `<wbr>` show as a space
//! (`space`) or U+3000 (`ideographic-space`), inserted after white space
//! collapsing, except next to a forced break or the content's edges.
//! `auto-phrase` also preserves detected phrase boundaries in layout.

use crate::Renderer;

fn load(body: &str) -> crate::types::Document {
    let mut renderer = Renderer::new();
    renderer.load_html(&format!("<!doctype html><meta charset=utf-8><style>body{{margin:0;font:20px monospace}}\
        div{{margin:0;width:max-content}}</style>{body}"), 800.0)
}

fn width(doc: &crate::types::Document, id: &str) -> f32 {
    crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.content_rect.w
}

fn same(doc: &crate::types::Document, a: &str, b: &str) {
    assert!((width(doc, a) - width(doc, b)).abs() < 0.05, "{a} {} vs {b} {}", width(doc, a), width(doc, b));
}

#[test]
fn word_space_transform_parses_inherits_and_serializes() {
    let doc = load("<div id=a style='word-space-transform: auto-phrase space'><span id=b>x</span></div>\
        <div id=c style='word-space-transform: none auto-phrase'></div>");
    let node = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
    use crate::css::text_spacing::{WORD_SPACE_AUTO_PHRASE, WORD_SPACE_SPACE};
    assert_eq!(node("a").style.text.word_space_transform, WORD_SPACE_SPACE | WORD_SPACE_AUTO_PHRASE);
    assert_eq!(node("b").style.text.word_space_transform, node("a").style.text.word_space_transform);
    assert_eq!(node("c").style.text.word_space_transform, 0);
}

#[test]
fn zero_width_spaces_and_wbr_expand() {
    let doc = load("<div id=t style='word-space-transform:space'>a<wbr>b&#x200B;c</div><div id=r>a b c</div>\
        <div id=n>a<wbr>b&#x200B;c</div><div id=nr>abc</div>\
        <div id=o style='word-space-transform:space'>a<wbr style='word-space-transform:none'>b<span \
        style='word-space-transform:none'>&#x200B;</span>c</div>\
        <div id=i style='word-space-transform:ideographic-space'>a<wbr>b&#x200B;c</div>\
        <div id=ir>a&#x3000;b&#x3000;c</div>");
    same(&doc, "t", "r");
    same(&doc, "n", "nr");
    same(&doc, "o", "nr");
    same(&doc, "i", "ir");
}

#[test]
fn inserted_spaces_do_not_collapse_with_their_neighbours() {
    let doc = load("<div id=t style='word-space-transform:space'>a<wbr> b <wbr>c &#x200B;d i <wbr> j</div>\
        <div id=r style='white-space:pre'>a  b  c  d i   j</div>");
    same(&doc, "t", "r");
}

#[test]
fn no_separator_next_to_forced_breaks_or_content_edges() {
    let doc = load("<div id=t style='word-space-transform:ideographic-space'><wbr>a<wbr>b<wbr></div>\
        <div id=z style='word-space-transform:ideographic-space'><span>&#x200B;a&#x200B;b&#x200B;</span></div>\
        <div id=r>a&#x3000;b</div>\
        <div id=br style='word-space-transform:ideographic-space'>a<wbr>b<wbr><br><wbr>c</div>\
        <div id=pre style='white-space:pre;word-space-transform:ideographic-space'>a&#x200B;b&#x200B;\n&#x200B;c</div>\
        <div id=pre_wbr style='white-space:pre;word-space-transform:ideographic-space'>a<wbr>b<wbr>\n<wbr>c</div>\
        <div id=edge style='word-space-transform:ideographic-space'><span style='padding-inline:10px'>a<wbr>b<wbr></span></div>\
        <div id=edge_ref><span style='padding-inline:10px'>a&#x3000;b</span></div>");
    same(&doc, "t", "r");
    same(&doc, "z", "r");
    same(&doc, "br", "r");
    same(&doc, "pre", "r");
    same(&doc, "pre_wbr", "r");
    same(&doc, "edge", "edge_ref");
    let edge = crate::dom::query_selector(&doc.root, "#edge").unwrap();
    let edge_ref = crate::dom::query_selector(&doc.root, "#edge_ref").unwrap();
    assert_eq!(edge.layout.content_rect.h, edge_ref.layout.content_rect.h);
}

#[test]
fn separators_are_wrap_opportunities_even_with_keep_all() {
    let doc = load("<div id=t style='word-space-transform:space;word-break:keep-all;width:7ch'>aa<wbr>bb<wbr>cc</div>");
    let node = crate::dom::query_selector(&doc.root, "#t").unwrap();
    assert_eq!(node.layout.line_cache.len(), 2);
}

#[test]
fn retained_runs_split_at_measured_word_spaces() {
    let doc = load("<div id=explicit style='word-space-transform:space'>a&#x200B;b</div>\
        <div id=phrase lang=ja style='word-space-transform:ideographic-space auto-phrase'>東京へ行きましょう。</div>");
    for (selector, expected) in [("#explicit", ["a\u{200b}", "b"]), ("#phrase", ["東京へ", "行きましょう。"])] {
        let node = crate::dom::query_selector(&doc.root, selector).unwrap();
        let text = crate::layout::inline_layout::collect_flat_text(node);
        let runs: Vec<_> = node.layout.inline_runs.iter()
            .map(|run| &text[run.text_offset..run.text_offset + run.length]).collect();
        assert_eq!(runs, expected, "retained runs for {selector}");
        assert_eq!(text, expected.concat());
    }
}

