//! The root element establishes a block formatting context (CSS 2.1 §8.3.1),
//! so neither of its first/last child's block-axis margins collapse through
//! it. Chrome 155 at 1280x733 (`wm6/rootm.html`, `wm6/rootv_*.html`).

use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::types::Document;

fn rect(doc: &Document, selector: &str) -> [f32; 4] {
    let id = doc.query_selector(selector).unwrap();
    let r = doc.get_node(id).unwrap().layout.border_rect;
    [r.x, r.y, r.w, r.h].map(|v| (v * 100.0).round() / 100.0)
}

#[test]
fn root_contains_the_bodys_block_end_margin() {
    // Chrome: html 140 tall (10 + 120 + 10), body at y=10.
    let mut doc = parse_html("<!doctype html><style>body{margin:10px}div{height:120px}</style><body><div></div>");
    LayoutEngine::new().layout(&mut doc, 1280.0);
    assert_eq!(rect(&doc, "html"), [0.0, 0.0, 1280.0, 140.0]);
    assert_eq!(rect(&doc, "body"), [10.0, 10.0, 1260.0, 120.0]);
    // A last child's margin that collapses through body is contained too.
    let mut doc = parse_html("<!doctype html><style>body{margin:10px}div{height:120px;margin-bottom:25px}</style><body><div></div>");
    LayoutEngine::new().layout(&mut doc, 1280.0);
    assert_eq!(rect(&doc, "html")[3], 155.0);
}

#[test]
fn vertical_roots_contain_the_bodys_block_end_margin() {
    // Chrome: vertical-rl html 1100,0,180x733 with body at 1140; -lr at 0 and 40.
    for (mode, html_x, body_x) in [("vertical-rl", 1100.0, 1140.0), ("vertical-lr", 0.0, 40.0)] {
        let mut doc = parse_html(&format!("<!doctype html><style>html{{writing-mode:{mode}}}\
            body{{margin:10px 20px 30px 40px}}div{{width:120px}}</style><body><div></div>"));
        LayoutEngine::new().layout(&mut doc, 1280.0);
        assert_eq!(rect(&doc, "html"), [html_x, 0.0, 180.0, rect(&doc, "html")[3]], "{mode}");
        assert_eq!(rect(&doc, "body")[0], body_x, "{mode}");
        assert_eq!(rect(&doc, "body")[2], 120.0, "{mode}");
    }
}
