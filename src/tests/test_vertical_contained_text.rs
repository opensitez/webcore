//! Size-contained and query-container vertical boxes keep the vertical
//! inline flow (`vertical::supports` used to send them to the horizontal
//! formatter, so their text ran sideways across the page). Chrome 155
//! `wm6/cvt.html` (20px Ahem: three 20px columns in a 100px-tall box).

use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::types::Document;

fn rect(doc: &Document, id: &str) -> [f32; 4] {
    let id = doc.get_element_by_id(id).unwrap();
    let r = doc.get_node(id).unwrap().layout.border_rect;
    [r.x, r.y, r.w, r.h].map(|v| (v * 100.0).round() / 100.0)
}

#[test]
fn contained_vertical_boxes_lay_their_text_out_vertically() {
    let mut doc = parse_html("<!doctype html><style>body{margin:0;font:20px/1 monospace}\
        .v{writing-mode:vertical-rl;height:100px}</style>\
        <div class=v id=a style='container-type:inline-size'><span id=sa>AAAA BBBB CC</span></div>\
        <div class=v id=b style='contain:size;width:50px'><span id=sb>AAAA BBBB CC</span></div>\
        <div class=v id=c style='contain:inline-size'><span id=sc>AAAA BBBB CC</span></div>\
        <div class=v id=f style='contain:size'><span id=sf>AAAA BBBB CC</span></div>\
        <div class=v id=g style='contain:size;contain-intrinsic-width:30px'><span id=sg>AAAA BBBB CC</span></div>");
    LayoutEngine::new().layout(&mut doc, 1280.0);
    for (boxed, span) in [("a", "sa"), ("b", "sb"), ("c", "sc"), ("f", "sf"), ("g", "sg")] {
        let text = rect(&doc, span);
        assert!(text[3] > text[2], "{span}: text runs down the columns: {text:?}");
        assert!(text[3] <= 100.0, "{span}: lines break at the 100px inline size: {text:?}");
        let outer = rect(&doc, boxed);
        // vertical-rl: the first column starts at the box's right edge.
        assert_eq!(text[0] + text[2], outer[0] + outer[2], "{boxed}: {outer:?} {text:?}");
    }
    // Inline-size containment is the height here: the width still fits the
    // columns. Size containment takes contain-intrinsic-width (0 when unset).
    assert_eq!(rect(&doc, "a")[2], rect(&doc, "sa")[2]);
    assert_eq!(rect(&doc, "c")[2], rect(&doc, "sc")[2]);
    assert_eq!(rect(&doc, "b")[2], 50.0);
    assert_eq!(rect(&doc, "f")[2], 0.0);
    assert_eq!(rect(&doc, "g")[2], 30.0);
}
