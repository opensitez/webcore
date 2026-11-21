//! CSS 2.1 §8.3.1 along the vertical block axis: a parent's block-start
//! (block-end) margin collapses with its first (last) in-flow child's when no
//! border, padding or formatting-context boundary separates them. Chrome 155
//! `wm6/pcm.html` at 1280px.

use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::types::Document;

fn rect(doc: &Document, id: &str) -> [f32; 4] {
    let id = doc.get_element_by_id(id).unwrap();
    let r = doc.get_node(id).unwrap().layout.border_rect;
    [r.x, r.y, r.w, r.h].map(|v| (v * 100.0).round() / 100.0)
}

const SOURCE: &str = "<!doctype html><style>body{margin:0}\
    .w{writing-mode:vertical-rl;height:100px;display:flow-root}\
    .p{margin-right:10px;margin-left:5px}.c{width:20px;margin-right:30px;margin-left:40px}\
    .lr{writing-mode:vertical-lr}</style>\
    <div class=w id=w1><div class=p id=p1><div class=c id=c1></div></div></div>\
    <div class=w id=w2><div class=p id=p2 style='padding-left:1px'><div class=c id=c2></div></div>\
    <div id=s2 style='width:7px;margin-right:12px'></div></div>\
    <div class='w lr' id=w3><div class=p id=p3 style='margin:0 15px 0 25px'>\
    <div class=c id=c3 style='margin:0 35px 0 45px'></div></div></div>";

#[test]
fn vertical_parent_and_child_block_axis_margins_collapse() {
    let mut doc = parse_html(SOURCE);
    LayoutEngine::new().layout(&mut doc, 1280.0);
    for (id, chrome) in [
        ("w1", [0.0, 0.0, 90.0, 100.0]), ("p1", [40.0, 0.0, 20.0, 100.0]), ("c1", [40.0, 0.0, 20.0, 100.0]),
        // Padding on the block-end (left) edge keeps the last child's margin
        // inside; the start margins still collapse.
        ("w2", [0.0, 100.0, 110.0, 100.0]), ("p2", [19.0, 100.0, 61.0, 100.0]),
        ("c2", [60.0, 100.0, 20.0, 100.0]), ("s2", [0.0, 100.0, 7.0, 100.0]),
        ("w3", [0.0, 200.0, 100.0, 100.0]), ("p3", [45.0, 200.0, 20.0, 100.0]), ("c3", [45.0, 200.0, 20.0, 100.0]),
    ] {
        assert_eq!(rect(&doc, id), chrome, "{id}");
    }
}

#[test]
fn vertical_body_and_first_paragraph_margins_collapse() {
    // WPT abs-pos-non-replaced-vrl-*: body's 8px and the paragraph's 16px
    // block-start margins collapse to 16px from the right edge.
    let mut doc = parse_html("<!doctype html><style>html{writing-mode:vertical-rl}</style>\
        <body><p id=p style='width:36px'></p><div id=d style='width:20px'></div>");
    LayoutEngine::new().layout(&mut doc, 800.0);
    let p = rect(&doc, "p");
    assert_eq!(p[0] + p[2], 784.0, "{p:?}");
    assert_eq!(rect(&doc, "d")[0] + 20.0, p[0] - 16.0);
}

#[test]
fn vertical_margins_collapse_through_empty_first_and_last_children() {
    // Chrome 155 `wm6/pcm2.html`.
    let mut doc = parse_html("<!doctype html><style>body{margin:0}\
        .w{writing-mode:vertical-rl;height:100px;display:flow-root}</style>\
        <div class=w id=w><div id=p style='margin-right:10px'><div id=e style='margin-right:20px;margin-left:25px'></div>\
        <div id=c style='width:20px;margin-right:30px'></div></div></div>\
        <div class=w id=w2><div id=p2 style='margin-left:10px'><div id=c2 style='width:20px;margin-left:5px'></div>\
        <div id=e2 style='margin-right:15px;margin-left:40px'></div></div></div>");
    LayoutEngine::new().layout(&mut doc, 1280.0);
    for (id, chrome) in [
        ("w", [0.0, 0.0, 50.0, 100.0]), ("p", [0.0, 0.0, 20.0, 100.0]), ("c", [0.0, 0.0, 20.0, 100.0]),
        ("w2", [0.0, 100.0, 60.0, 100.0]), ("p2", [40.0, 100.0, 20.0, 100.0]), ("c2", [40.0, 100.0, 20.0, 100.0]),
    ] {
        assert_eq!(rect(&doc, id), chrome, "{id}");
    }
}

/// CSS 2.1 §8.3.1/§9.5.2 along the block axis of a vertical flow: an empty
/// `clear` box whose hypothetical position is already past the float gets
/// no clearance, so the margins around it collapse through it (20, 100 and
/// 80 become 100), and the auto-width parent fits the collapsed stack (WPT
/// css-writing-modes `clearance-calculations-vrl-006`: 140px, not 220px).
/// One that does need clearance keeps its margins apart.
#[test]
fn an_empty_clear_box_without_clearance_collapses_through_in_a_vertical_flow() {
    let page = |float_width: &str| format!("<!doctype html><style>body{{margin:0}}\
        div{{height:100px}}#w{{writing-mode:vertical-rl;min-width:140px;font:20px/1 monospace}}\
        div>div{{width:20px}}#p{{margin-left:20px}}#f{{float:left;width:{float_width}}}\
        #c{{clear:left;margin-left:80px;margin-right:100px;width:0}}</style>\
        <div id=w><div id=p></div><div id=f></div><div id=c></div><div id=n></div></div>");
    let mut doc = parse_html(&page("20px"));
    LayoutEngine::new().layout(&mut doc, 1280.0);
    assert_eq!(rect(&doc, "w")[2], 140.0, "no clearance: {:?}", rect(&doc, "w"));
    assert_eq!(rect(&doc, "n")[0], 0.0, "following sibling: {:?}", rect(&doc, "n"));
    // A 150px-wide float reaches past the clearing box's hypothetical
    // border edge (120px along the block axis), so it has clearance: its
    // border edge moves to the float's end (190px), its block-end margin
    // collapses with the following sibling's (80px), so the stack is 290px.
    let mut doc = parse_html(&page("150px"));
    LayoutEngine::new().layout(&mut doc, 1280.0);
    let (w, n) = (rect(&doc, "w"), rect(&doc, "n"));
    assert_eq!(w[2], 290.0, "clearance: {w:?}");
    assert_eq!(n[0], 0.0, "following sibling: {n:?}");
}
