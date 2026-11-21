//! A table cell's intrinsic widths include a nested `display: table` or
//! `inline-table` child's contribution, exactly as a shrink-to-fit block's do
//! (CSS 2.1 §17.5.2.2, css-tables-3 §3.9.2; Chrome 155). zh.wikipedia's main
//! page puts each sister-project logo in `<figure class=mw-halign-center>`
//! (`display: table`) inside an auto-width cell next to `width: 27%` cells:
//! the logo columns collapsed to their padding and the logos overlapped the
//! text cells. The outer row's anonymous-cell repair had stripped the nested
//! table's own anonymous cell, so the column measurement saw a row-only table.

use super::harness::*;

const CASES: [(&str, &str); 6] = [
    ("figure-table", "<figure style='display:table;margin:0'><img style='width:37px;height:35px;display:inline-block'></figure>"),
    ("div-table", "<div style='display:table'><img style='width:37px;height:35px;display:inline-block'></div>"),
    ("inline-table", "<div style='display:inline-table'><img style='width:37px;height:35px;display:inline-block'></div>"),
    ("div-table-box", "<div style='display:table'><span style='width:37px;height:35px;display:inline-block'></span></div>"),
    ("span-control", "<span><img style='width:37px;height:35px;display:inline-block'></span>"),
    ("block-control", "<div><img style='width:37px;height:35px;display:inline-block'></div>"),
];

fn page(content: &str) -> String {
    format!("<!doctype html><style>body{{margin:0}} table{{width:300px;border-spacing:0}} td{{padding:4px}}</style>\
        <table><tr><td id=c>{content}</td><td style='width:100%'>text</td></tr></table>")
}

/// Chrome 155 (sitesr1/tblmin.html): the first cell is 45px (37 + 2×4
/// padding) for every variant; the `width:100%` cell takes the rest.
#[test]
fn table_cell_measures_nested_table_children() {
    for (name, content) in CASES {
        let doc = parse_and_layout(&page(content), 800.0);
        let cell = find_box(&doc.root, &|node: &crate::WebCore| node.attributes.get("id").map(String::as_str) == Some("c"))
            .expect("cell");
        let w = cell.layout.border_rect.w;
        assert!((w - 45.0).abs() < 0.5, "{name}: first cell is {w}px, Chrome 45px");
    }
}

/// css-tables-3 §3.9.1: a table is never narrower than its min-content
/// width, so a length `max-inline-size` below it caps neither intrinsic
/// contribution (WPT css-tables `table-intrinsic-size-002`, Chrome 157: the
/// `min-content` wrapper is 100px = 60px content + 2×10px borders + 2×10px
/// margins; a `max-content` wrapper is the same).
#[test]
fn table_max_width_does_not_cap_its_intrinsic_contributions() {
    for sizing in ["min-content", "max-content", "fit-content"] {
        let doc = parse_and_layout(&format!("<!doctype html><style>body{{margin:0}}\
            #outer{{width:{sizing}}} #t{{display:table;max-inline-size:30px;block-size:100px;\
            border-inline:10px solid green;margin-inline:10px}} #c{{inline-size:60px;block-size:100px}}</style>\
            <div id=outer><div id=t><div id=c></div></div></div>"), 800.0);
        let outer = find_box(&doc.root, &|node| node.attributes.get("id").is_some_and(|id| id == "outer")).unwrap();
        assert_eq!(outer.layout.border_rect.w, 100.0, "{sizing}");
    }
}
