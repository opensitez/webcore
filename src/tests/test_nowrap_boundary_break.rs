//! css-text-3 §5.1: a soft wrap opportunity at an element boundary is
//! controlled by the `white-space` of the nearest common ancestor of the two
//! characters, not by either side's own value. Two adjacent `nowrap` spans
//! in a wrapping parent may break between them (as in Chrome; the reference
//! of WPT css-ruby `ruby-intrinsic-isize-001` relies on this).

use crate::Renderer;

#[test]
fn nowrap_siblings_break_at_their_boundary_under_a_wrapping_ancestor() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<!doctype html><meta charset=utf-8><style>body{margin:0;font:20px/1 sans-serif}\
        div{width:min-content}.n{white-space:nowrap}.w{white-space:normal}</style>\
        <div id=siblings><span class=n>あい</span><span class=n>うえ</span></div>\
        <div id=single><span class=n>あいうえ</span></div>\
        <div id=nested><span class=n><span class=w>あい</span><span class=w>うえ</span></span></div>\
        <div id=half><span class=n>あい</span></div>", 800.0);
    let node = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().clone();
    let lines = |id: &str| node(id).layout.line_cache.len();
    // Common ancestor is the wrapping div: the boundary breaks.
    assert_eq!(lines("siblings"), 2);
    let half = node("half").layout.border_rect.w;
    assert!(half > 0.0);
    assert!((node("siblings").layout.border_rect.w - half).abs() < 0.5,
        "min-content is one nowrap span's width");
    // In-element opportunities still follow the element's own `nowrap`.
    assert_eq!(lines("single"), 1);
    // Wrapping spans under a `nowrap` common ancestor break inside
    // themselves but not between each other: あ | いう | え.
    assert_eq!(lines("nested"), 3);
}
