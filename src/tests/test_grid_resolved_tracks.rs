//! css-grid-1 §7.2.6, css-grid-2 §7.2.6: `getComputedStyle` reports a grid
//! container's `grid-template-columns`/`-rows` as its used track list.
//! Expected values are Chrome 154's.

use crate::tests::harness::parse_and_layout;

#[test]
fn grid_template_resolved_values_list_used_tracks() {
    let mut doc = parse_and_layout(r#"<!doctype html><style>body{margin:0;width:400px}</style>
<div id=a style="display:grid"></div>
<div id=b style="display:grid"><div></div><div></div></div>
<div id=c style="display:grid;grid-template-columns:[a] 10px [b c] 20px [d] 30px"><div style="grid-column:5"></div></div>
<div id=d style="display:grid;grid-template-columns:repeat(auto-fit,[x] 10px) [z] 5px;width:50px"><div style="grid-column:2"></div></div>
<div id=e style="display:grid;grid-template-columns:subgrid"></div>
<div style="display:grid;grid-template-columns:1fr 1fr"><div id=f style="display:grid;grid-column:span 2;grid-template-columns:subgrid [a] [b]"></div></div>
<div id=g style="display:block;grid-template-columns:10px 1fr"></div>
<div id=h style="display:grid;writing-mode:vertical-lr;grid-template-columns:10px 1fr;height:100px"></div>
<div id=i style="display:grid;grid-template-columns:repeat(2,10px);gap:3px;grid-template-rows:5px"><div style="grid-row:3"></div></div>
"#, 800.0);
    for (id, columns, rows) in [
        ("a", "none", "none"),
        ("b", "400px", "0px 0px"),
        ("c", "[a] 10px [b c] 20px [d] 30px 170px 170px", "0px"),
        ("d", "[x] 0px [x] 10px [x] 0px [x] 0px [z] 5px", "0px"),
        ("e", "none", "none"),
        ("f", "subgrid [a] [b] []", "none"),
        ("g", "10px 1fr", "none"),
        ("h", "10px 90px", "none"),
        ("i", "10px 10px", "5px 0px 0px"),
    ] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property(node, "grid-template-columns"), columns, "{id} columns");
        assert_eq!(doc.computed_style_property(node, "grid-template-rows"), rows, "{id} rows");
    }
}

/// css-overflow-4 §scrollbar-gutter: a grid scroll container lays its tracks
/// out beside its always-present scrollbars, as a block lays out its
/// children (WPT `subgrid/scrollbar-gutter-001/002` compare the two).
#[test]
fn grid_scroll_containers_keep_items_clear_of_scrollbars() {
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(r#"<!doctype html><style>body{margin:0}.s{width:100px;height:60px}
.s>div{height:10px}</style>
<div class=s style="overflow:scroll;display:grid"><div id=g1></div></div>
<div class=s style="overflow:scroll"><div id=b1></div></div>
<div class=s style="overflow:hidden;scrollbar-gutter:stable;display:grid"><div id=g2></div></div>
<div class=s style="overflow:hidden;scrollbar-gutter:stable"><div id=b2></div></div>
<div class=s style="overflow-x:scroll;overflow-y:hidden;display:grid;height:auto"><div id=g3></div></div>"#, "", 800.0, 600.0);
    let rect = |id| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    for (grid, block) in [("g1", "b1"), ("g2", "b2")] {
        let (g, b) = (rect(grid), rect(block));
        assert!(g.w < 100.0 && (g.w - b.w).abs() < 0.01, "{grid} {} vs {block} {}", g.w, b.w);
    }
    let bar = 100.0 - rect("g1").w;
    let g3 = doc.get_element_by_id("g3").unwrap();
    let parent = doc.parent_node(g3);
    let h = doc.get_bounding_client_rect(parent).unwrap().h;
    assert!((h - 10.0 - bar).abs() < 0.01, "auto height {h} holds the 10px row and the {bar}px bar");
}
