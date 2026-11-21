//! css-text-3 §5.1 soft wrap opportunities: after a zero width space
//! (UAX #14 LB8), also across element boundaries, and before and after
//! every atomic inline except next to a GL (other than U+00A0), WJ or ZWJ
//! character (WPT `css-text/line-breaking/line-breaking-0*`,
//! `line-breaking-atomic-*`). Chrome 155, 20px monospace in a 30px box:
//! `AB<span style=display:inline-block>CD</span>` is two lines, also with
//! `&nbsp;` or `,` before the span, or `&nbsp;` after it; Chrome 155 also
//! breaks after `&#x2060;`, which css-text-3 and WPT `-006` forbid.

use crate::Renderer;

fn line_counts(body: &str) -> Vec<usize> {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html(&format!("<!doctype html><meta charset=utf-8><style>body{{margin:0}}\
        div{{font:20px/1 monospace;width:30px}}.ib{{display:inline-block}}</style>{body}"), 800.0);
    let mut counts = Vec::new();
    let mut index = 0;
    while let Some(node) = crate::dom::query_selector(&doc.root, &format!("#d{index}")) {
        counts.push(node.layout.line_cache.len());
        index += 1;
    }
    counts
}

#[test]
fn a_zero_width_space_is_a_break_opportunity() {
    let counts = line_counts("<div id=d0>XY&#x200B;XY</div><div id=d1><span>XY&#x200B;</span>XY</div>\
        <div id=d2>XY<span>&#x200B;</span>XY</div><div id=d3><span>XY</span>&#x200B;<span>XY</span></div>\
        <div id=d4 style='white-space:nowrap'>XY&#x200B;XY</div><div id=d5>XYXY</div>\
        <div id=d6>X&#x2010;XY</div><div id=d7>XY<wbr>XY</div><div id=d8>XY<span><wbr></span>XY</div>\
        <div id=d9 style='white-space:nowrap'>XY<wbr>XY</div>");
    // A break also follows U+2010 HYPHEN (UAX #14 BA, WPT `hyphens-none-013`)
    // and `<wbr>`.
    assert_eq!(counts, vec![2, 2, 2, 2, 1, 1, 2, 2, 2, 1]);
}

#[test]
fn atomic_inlines_break_before_and_after() {
    let counts = line_counts("<div id=d0>AB<span class=ib>CD</span></div>\
        <div id=d1>AB&nbsp;<span class=ib>CD</span></div>\
        <div id=d2><span class=ib>CD</span>&nbsp;AB</div>\
        <div id=d3>AB&#x2060;<span class=ib>CD</span></div>\
        <div id=d4>AB,<span class=ib>CD</span></div>\
        <div id=d5 style='white-space:nowrap'>AB<span class=ib>CD</span></div>\
        <div id=d6><span style='white-space:nowrap'>AB<span class=ib>CD</span></span></div>\
        <div id=d7><span class=ib>CD</span><span style='white-space:nowrap'>AB</span></div>");
    // css-text-3 §5.1: U+00A0 does not glue to an atomic inline, but a WJ
    // (UAX #14 GL/WJ/ZWJ) does (WPT `line-breaking-atomic-006`). The
    // boundary after an atomic inline follows the nearest common ancestor's
    // `white-space`, not the next text's own.
    assert_eq!(counts, vec![2, 2, 2, 1, 2, 1, 1, 2]);
}

/// css-text-3 §7.1 `text-align: match-parent` takes the parent's value with
/// `start`/`end` resolved against the parent's direction (WPT
/// `text-align-match-parent-*`).
#[test]
fn text_align_match_parent_resolves_against_the_parent_direction() {
    use crate::types::TextAlign;
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>div>div{text-align:match-parent}</style>\
        <div style='text-align:start' dir=rtl><div id=a dir=ltr>x</div></div>\
        <div style='text-align:end'><div id=b dir=rtl>x</div></div>\
        <div style='text-align:center'><div id=c>x</div></div>", 800.0);
    let align = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().style.text.text_align;
    assert_eq!((align("a"), align("b"), align("c")), (TextAlign::Right, TextAlign::Right, TextAlign::Center));
}

/// UAX #14 LB8a: a zero width joiner glues ideographs (WPT
/// `line-breaking-021`; Chrome 155 keeps `じ&#x200D;字&#x200D;자` on one line
/// in a zero-width box).
#[test]
fn a_zero_width_joiner_glues_ideographs() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<!doctype html><meta charset=utf-8><div id=j style='width:0'>じ&#x200D;字&#x200D;자</div>\
        <div id=n style='width:0'>じ字자</div>", 800.0);
    let lines = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.line_cache.len();
    assert_eq!((lines("j"), lines("n")), (1, 3));
}
