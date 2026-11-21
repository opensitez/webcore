//! css-grid-3 `display: grid-lanes` (masonry): parsing and layout.

use crate::tests::harness::parse_and_layout;

fn rect(doc: &crate::types::Document, id: &str) -> crate::types::Rect {
    crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect
}

fn computed(doc: &crate::types::Document, id: &str, property: &str) -> String {
    let node = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().node_id;
    doc.computed_style_property_current(node, property)
}

#[test]
fn grid_lanes_display_and_lane_properties_parse_and_serialize() {
    // WPT `grid-lanes/tentative/parsing/*` and Chrome 155 with grid lanes on.
    let doc = parse_and_layout("<!doctype html>\
        <div id=a style='display:grid-lanes;flow-tolerance:calc(0.5em + 10px);font-size:40px'></div>\
        <div id=b style='display:inline grid-lanes;grid-lanes-direction:row track-reverse fill-reverse;\
            grid-lanes-pack:dense;flow-tolerance:infinite'></div>\
        <div id=c style='display:grid-lanes;flow-tolerance:-1px;grid-lanes-direction:normal fill-reverse'></div>\
        <div id=d style='display:grid-lanes;display:grid;fit-tolerance:20%'></div>", 400.0);
    assert_eq!(computed(&doc, "a", "display"), "grid-lanes");
    assert_eq!(computed(&doc, "a", "flow-tolerance"), "30px");
    assert_eq!(computed(&doc, "a", "grid-lanes-direction"), "normal");
    assert_eq!(computed(&doc, "a", "grid-lanes-pack"), "normal");
    assert_eq!(computed(&doc, "b", "display"), "inline-grid-lanes");
    assert_eq!(computed(&doc, "b", "grid-lanes-direction"), "row fill-reverse track-reverse");
    assert_eq!(computed(&doc, "b", "grid-lanes-pack"), "dense");
    assert_eq!(computed(&doc, "b", "flow-tolerance"), "infinite");
    // Invalid values are dropped declarations.
    assert_eq!(computed(&doc, "c", "flow-tolerance"), "normal");
    assert_eq!(computed(&doc, "c", "grid-lanes-direction"), "normal");
    assert_eq!(computed(&doc, "d", "display"), "grid");
    assert_eq!(computed(&doc, "d", "flow-tolerance"), "20%");
    for (property, value, valid) in [("display", "inline-grid-lanes", true), ("display", "grid-lanes list-item", false),
        ("grid-lanes-direction", "column fill-reverse track-reverse", true),
        ("grid-lanes-direction", "row fill-reverse fill-reverse", false), ("grid-lanes-pack", "dense", true),
        ("grid-lanes-pack", "normal dense", false), ("flow-tolerance", "0", true), ("flow-tolerance", "10", false)]
    {
        assert_eq!(crate::css::supports_declaration_matches(property, value), valid, "{property}: {value}");
    }
}

#[test]
fn column_lanes_stack_items_in_the_shortest_lane_with_gaps_and_spans() {
    // Three 50px lanes, 10px gaps; item 4 spans two lanes and waits for the
    // taller of them. The auto height is the stacking range.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}\
        #g{display:grid-lanes;grid-template-columns:repeat(3,50px);gap:10px;flow-tolerance:0}\
        #g>div{height:var(--h)}</style><div id=g>\
        <div id=a style='--h:30px'></div><div id=b style='--h:50px'></div><div id=c style='--h:20px'></div>\
        <div id=d style='--h:10px;grid-column:span 2'></div><div id=e style='--h:5px'></div></div>", 400.0);
    let at = |id| { let r = rect(&doc, id); (r.x, r.y, r.w, r.h) };
    assert_eq!(at("a"), (0.0, 0.0, 50.0, 30.0));
    assert_eq!(at("b"), (60.0, 0.0, 50.0, 50.0));
    assert_eq!(at("c"), (120.0, 0.0, 50.0, 20.0));
    // Lanes 1-2 end at 40 and 60, lanes 2-3 at 60 and 30: the first wins.
    assert_eq!(at("d"), (0.0, 60.0, 110.0, 10.0));
    assert_eq!(at("e"), (120.0, 30.0, 50.0, 5.0));
    assert_eq!(rect(&doc, "g").h, 70.0);
    assert_eq!(computed(&doc, "g", "grid-template-columns"), "50px 50px 50px");
}

#[test]
fn column_lanes_size_auto_tracks_from_every_auto_item_and_keep_explicit_items() {
    // An auto-placed item contributes to every lane: both `auto` lanes take
    // the widest item. The explicit item stays in lane 2.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}\
        #g{display:inline-grid-lanes;grid-template-columns:auto auto;flow-tolerance:0}\
        #g>div{height:20px}</style><div id=g>\
        <div id=a style='width:80px'></div><div id=b style='width:30px'></div>\
        <div id=c style='grid-column:2;width:10px'></div></div>", 400.0);
    assert_eq!(rect(&doc, "g").w, 160.0);
    assert_eq!((rect(&doc, "a").x, rect(&doc, "a").y), (0.0, 0.0));
    assert_eq!((rect(&doc, "b").x, rect(&doc, "b").y), (80.0, 0.0));
    assert_eq!((rect(&doc, "c").x, rect(&doc, "c").y), (80.0, 20.0));
}

#[test]
fn row_lanes_stack_items_inline_and_reverse_fill_from_the_end() {
    // `grid-template-rows` alone makes row lanes; items stack left to right.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}\
        #g{display:grid-lanes;grid-template-rows:20px 20px;width:300px;column-gap:5px;flow-tolerance:0}\
        #g>div{width:var(--w)}</style><div id=g>\
        <div id=a style='--w:40px'></div><div id=b style='--w:60px'></div><div id=c style='--w:30px'></div></div>\
        <div id=r style='display:grid-lanes;grid-template-columns:50px;height:100px;\
            grid-lanes-direction:column fill-reverse'><div id=x style='height:30px'></div>\
            <div id=y style='height:20px'></div></div>", 400.0);
    let at = |id| { let r = rect(&doc, id); (r.x, r.y, r.w, r.h) };
    assert_eq!(at("a"), (0.0, 0.0, 40.0, 20.0));
    assert_eq!(at("b"), (0.0, 20.0, 60.0, 20.0));
    assert_eq!(at("c"), (45.0, 0.0, 30.0, 20.0));
    assert_eq!(rect(&doc, "g").h, 40.0);
    // `fill-reverse` stacks from the block end of the 100px box.
    let top = rect(&doc, "r").y;
    assert_eq!(rect(&doc, "x").y - top, 70.0);
    assert_eq!(rect(&doc, "y").y - top, 50.0);
}

#[test]
fn intrinsic_auto_repeat_counts_hypothetical_lane_sizes_and_auto_fit_collapses_empty_lanes() {
    // WPT `intrinsic-auto-repeat/column-auto-repeat-auto-001`: the span-2
    // item makes the listing repeat twice; each `auto` lane is 100px, so
    // three fit in 300px.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}\
        .g{display:grid-lanes;flow-tolerance:0;width:300px}.g>div{width:100px;height:100px}</style>\
        <div id=g class=g style='grid-template-columns:repeat(auto-fill,auto)'><div></div><div></div><div></div>\
        <div></div><div id=x></div><div style='grid-column:span 2;width:200px'></div></div>\
        <div id=f class=g style='grid-template-columns:repeat(auto-fit,50px);column-gap:10px'>\
        <div id=p style='width:auto'></div><div id=q style='width:auto'></div></div>", 400.0);
    assert_eq!(computed(&doc, "g", "grid-template-columns"), "100px 100px 100px");
    assert_eq!((rect(&doc, "x").x, rect(&doc, "x").y - rect(&doc, "g").y), (100.0, 100.0));
    // Five 50px lanes fit; the three no item needs collapse (§3.3.1).
    assert_eq!(computed(&doc, "f", "grid-template-columns"), "50px 50px 0px 0px 0px");
    assert_eq!((rect(&doc, "p").x, rect(&doc, "q").x, rect(&doc, "q").w), (0.0, 60.0, 50.0));
}

#[test]
fn intrinsic_widths_size_flexible_lanes_and_size_containment_keeps_the_block_size() {
    // WPT `items/column-flex-spanning-items`: under a min-content constraint
    // a span over `1fr 30px` has no automatic minimum (css-grid-2 §6.6), so
    // the lanes come out as the plain grid of the reference: 30px (Chrome
    // 154 and Firefox; `test_grid::min_content_grid_ignores_a_spanning_items_
    // contribution_across_a_flexible_track`).
    // WPT `intrinsic-sizing/grid-lanes-contain-intrinsic-size-001`.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div id=g style='display:grid-lanes;grid-template-columns:1fr 30px;width:min-content'>\
        <div style='grid-column:1/span 2'><div style='width:300px;height:50px'></div></div></div>\
        <div id=c style='display:grid-lanes;contain:size;contain-intrinsic-size:111px 222px'><div style='height:5px'></div></div>\
        <div id=s class=sub style='display:grid-lanes;grid-template-rows:[a] 50px 50px [a] 50px;width:200px'>\
        <div id=t style='display:grid;grid:subgrid/50px;grid-row:1/span 3'><b id=u style='grid-row:span a/a -1'></b></div></div>",
        400.0);
    assert_eq!(rect(&doc, "g").w, 30.0);
    assert_eq!(rect(&doc, "c").h, 222.0);
    // WPT `items/column-intrinsic-track-sizes-min-size`: contributions are
    // limited by the fixed `0` maxima, floored by the 100px minimum.
    let limited = parse_and_layout("<!doctype html><div id=g style='display:inline grid-lanes;\
        grid-template-columns:minmax(auto,0) minmax(auto,0)'><div style='grid-column:1/span 2;\
        border-inline:50px solid;min-width:0;height:10px'><div style='display:inline-block;width:100px'></div></div></div>",
        400.0);
    assert_eq!(rect(&limited, "g").w, 100.0);
    // A subgrid in the lanes inherits the lanes' line names.
    let top = rect(&doc, "t").y;
    assert_eq!((rect(&doc, "u").y - top, rect(&doc, "u").h), (0.0, 100.0));
}

#[test]
fn ch_tracks_use_the_same_font_metrics_as_ch_widths() {
    // The grid-lanes intrinsic-sizing references size `2ch` tracks; they must
    // match items of `width: 2ch` (css-values-4 §6.1.1).
    let doc = parse_and_layout("<!doctype html><style>body{margin:0;font:15px/1 monospace}</style>\
        <div id=g style='display:inline-grid;grid-template-columns:repeat(2,2ch)'><i id=a>1</i><i>2</i></div>\
        <div id=w style='width:2ch;height:1px'></div>", 400.0);
    assert_eq!(rect(&doc, "a").w, rect(&doc, "w").w);
    assert_eq!(rect(&doc, "g").w, 2.0 * rect(&doc, "w").w);
}

#[test]
fn negative_margins_shrink_the_outer_size_without_rewinding_the_lane() {
    // WPT `item-placement/column-negative-margin-001` (Chrome 155): the
    // fourth item's outer size is -50, floored at 0, so the fifth item
    // follows the third.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}#g>div{height:50px}</style>\
        <div id=g style='display:grid-lanes;grid-template-columns:50px;flow-tolerance:0'><div></div><div></div>\
        <div></div><div id=d style='margin-top:-100px'></div><div id=e></div><div id=f style='margin-bottom:-20px'></div>\
        <div id=h></div></div>", 400.0);
    assert_eq!(rect(&doc, "d").y, 50.0);
    assert_eq!(rect(&doc, "e").y, 150.0);
    assert_eq!(rect(&doc, "h").y, 230.0);
}

#[test]
fn stacking_axis_percentages_resolve_against_a_definite_container() {
    // WPT `items/column-item-percentage-sizes-001` (Chrome 155): a 10px
    // tall column-lanes container gives `height: 100%` 10px.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div style='display:grid-lanes;grid-template-columns:30px;height:10px;align-items:start'>\
        <div id=a style='height:100%'></div><div id=b style='min-height:100%;height:5px'></div></div>", 400.0);
    assert_eq!(rect(&doc, "a").h, 10.0);
    assert_eq!(rect(&doc, "b").h, 10.0);
}

#[test]
fn inline_lanes_take_the_first_baseline_of_the_first_lane() {
    // css-grid-3 §6.5: the first lane's first item sets the baseline, so
    // `a` (a 30px padded first item) sits higher than `b` and `c`.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0;font:15px/1 monospace}\
        .g{display:inline grid-lanes;grid-template-columns:repeat(2,20px);height:100px}</style>\
        <div class=g id=a><i style='padding-top:30px'>1</i><i>2</i></div>\
        <div class=g id=b><i>1</i><i style='padding-top:30px'>2</i></div>\
        <div class=g id=c><i>1</i><i>2</i></div>", 400.0);
    assert_eq!(rect(&doc, "b").y, rect(&doc, "c").y);
    assert!(rect(&doc, "a").y < rect(&doc, "b").y);
}

/// Prints the border boxes of every grid lanes container's children in the
/// files named by `WC_LANES_FILES` (whitespace separated), in the format of
/// the Chrome dump used to triage WPT failures. Ignored: a probe.
#[test]
#[ignore]
fn probe_grid_lanes_geometry() {
    let Ok(files) = std::env::var("WC_LANES_FILES") else { return };
    for file in files.split_whitespace() {
        let html = std::fs::read_to_string(file).unwrap();
        let doc = parse_and_layout(&html, 1280.0);
        println!("== {file}");
        fn walk(node: &crate::types::WebCore) {
            if node.style.box_.grid_lanes {
                let b = node.layout.border_rect;
                println!("C {},{} {}x{}", b.x, b.y, b.w, b.h);
                for child in node.children.iter().filter(|child| !child.is_text_node()) {
                    let b = child.layout.border_rect;
                    let text: String = child.text_content().trim().chars().take(8).collect();
                    println!("  {text} {},{} {}x{}", b.x, b.y, b.w, b.h);
                }
            }
            for child in &node.children { walk(child); }
        }
        walk(&doc.root);
    }
}

#[test]
fn column_flow_inline_grid_counts_row_locked_items_in_its_intrinsic_width() {
    // css-grid-1 §8.5 (column flow): items 1-4 fill column 1; item 5 is
    // locked to row 2, which is taken there, so it opens column 2. The
    // intrinsic width has both columns (the refs of WPT `grid-lanes/
    // intrinsic-sizing/grid-lanes-intrinsic-sizing-rows-*`).
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}\
        #g{display:inline-grid;grid-template-rows:repeat(4,auto);grid-auto-flow:column;column-gap:2px}\
        #g>div{width:10px;height:10px}</style><div id=g><div></div><div></div><div></div><div></div>\
        <div id=e style='grid-row:2'></div></div>", 400.0);
    assert_eq!(rect(&doc, "g").w, 22.0);
    assert_eq!(rect(&doc, "e").x, 12.0);
    // An auto item spanning all four rows, and one locked to rows 1-3
    // before the cursor, each open a new column.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}        #g{display:inline-grid;grid-template-rows:repeat(4,auto);grid-auto-flow:column;column-gap:2px}        #g>div{width:10px;height:10px}</style><div id=g><div></div><div></div><div></div><div></div>        <div id=e style='grid-row:span 4'></div><div id=f style='grid-row:span 3/4'></div></div>", 400.0);
    assert_eq!(rect(&doc, "g").w, 34.0);
    assert_eq!((rect(&doc, "e").x, rect(&doc, "f").x), (12.0, 24.0));
}

#[test]
fn column_subgrid_in_lanes_sizes_the_lanes_through_its_items() {
    // css-grid-3 §3.4.1: the subgrid's items size the lanes they sit in,
    // with its padding as extra margin at its edges (WPT `grid-lanes/subgrid/
    // grid-subgridded-to-grid-lanes/gap/column-subgrid-grid-gap-001`).
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}\
        #g{display:inline-grid-lanes;grid-template-columns:repeat(3,auto);column-gap:10px}\
        #s{grid-column:1/4;display:grid;grid-template-columns:subgrid;padding:0 5px}\
        #s>div{height:10px}</style><div id=g><div id=s>\
        <div id=x style='width:30px'></div><div id=y style='width:40px'></div><div id=z style='width:50px'></div>\
        </div></div>", 400.0);
    // Lanes 35, 40, 55 (the edge items carry 5px each), two 10px gaps.
    assert_eq!(rect(&doc, "g").w, 150.0);
    assert_eq!(rect(&doc, "y").x, 45.0);
    assert_eq!(rect(&doc, "z").x, 95.0);
}

#[test]
fn row_subgrid_in_row_lanes_sizes_each_lane_from_its_own_row() {
    // WPT `grid-lanes/subgrid/grid-subgridded-to-grid-lanes/track-sizing/
    // row-subgrid-extra-margin-001`: the subgrid's 80px bottom border is
    // extra margin on its last row only, not shared over its four lanes.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}\
        #g{display:inline grid-lanes;grid-template-rows:repeat(4,auto)}\
        i{display:block;width:40px;height:18px}\
        #s{display:grid;grid:subgrid/auto;grid-row:1/span 4;border-bottom:80px solid}</style>\
        <div id=g><i></i><i></i><i></i><i id=d></i><div id=s><i></i><i></i></div></div>", 400.0);
    assert_eq!(rect(&doc, "g").h, 134.0);
    assert_eq!(rect(&doc, "d").y, 54.0);
}

#[test]
fn abspos_lane_lines_count_from_the_explicit_grid_past_leading_implicit_lanes() {
    // css-grid-3 §8 (WPT `grid-lanes/grid-placement/grid-lanes-grid-
    // placement-named-lines-001`): `grid-column: -3` on an item adds one
    // implicit lane before two 50px lanes; an abspos box at line 1 still
    // starts at the first explicit lane, and line -1 is the explicit end.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}\
        #g{display:grid-lanes;position:relative;grid-template-columns:50px 50px;grid-auto-columns:20px;width:200px}\
        #g>div{height:10px}</style><div id=g><div style='grid-column:-4'></div>\
        <div id=a style='position:absolute;left:0;right:0;grid-column:1/2'></div>\
        <div id=b style='position:absolute;grid-column:-1'></div></div>", 400.0);
    let a = rect(&doc, "a");
    assert_eq!((a.x, a.w), (20.0, 50.0));
    assert_eq!(rect(&doc, "b").x, 120.0);
}

#[test]
fn column_lanes_first_baseline_comes_from_the_first_items_with_one() {
    // css-grid-3 §6.5 as WPT `baseline/column-grid-lanes-container-
    // baseline-002a` has it: lane 1 starts with an empty item, so the next
    // item of lane 1 (`c`) gives the baseline, not lane 2's first item (`b`,
    // lower down), and not the empty item.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}\
        #g{display:grid-lanes;grid-template-columns:50px 50px;column-gap:10px;flow-tolerance:0}</style>\
        <div id=g><div id=a style='height:30px'></div><div id=b style='padding-top:40px'>X</div>\
        <div id=c style='padding-top:2px'>Y</div></div>", 400.0);
    let baseline = |id: &str| {
        let node = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
        crate::layout::flex::first_baseline_offset(node).unwrap() + node.layout.margin_rect.y
    };
    let grid = crate::dom::query_selector(&doc.root, "#g").unwrap();
    assert!(baseline("c") < baseline("b"));
    assert_eq!(grid.layout.baseline, baseline("c"));
}

#[test]
fn percentage_row_lanes_resolve_against_the_auto_height_they_left() {
    // WPT `track-sizing/grid-lanes-percentage-rows-indefinite-height-001`:
    // the `60%` lane counts as `auto` for the 25px auto height, then
    // resolves against it (15px); the item fills the lane.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}\
        #g{display:grid-lanes;grid-template-rows:60%;width:50px}\
        #g>div{width:100%}</style><div id=g><div id=a><div style='height:25px'></div></div></div>", 400.0);
    assert_eq!(rect(&doc, "g").h, 25.0);
    assert!((rect(&doc, "a").h - 15.0).abs() < 0.01);
}

#[test]
fn grid_lanes_subgrid_takes_its_parents_columns_as_lanes() {
    // css-grid-3 §3.2/§3.4.1: auto-placed items of a lanes subgrid count in
    // every parent column they could land in (both 50px), and the subgrid
    // stacks its items in those columns (WPT `grid-lanes/subgrid/grid-lanes-
    // subgridded-to-grid/column/*`).
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}\
        #p{display:inline-grid;grid-template-columns:auto auto}\
        #s{display:grid-lanes;grid-template-columns:subgrid;grid-column:1/3;flow-tolerance:0}\
        #s>div{height:10px}</style><div id=p><div id=s>\
        <div id=a style='width:30px'></div><div id=b style='width:50px;height:20px'></div>\
        <div id=c style='width:20px'></div></div></div>", 400.0);
    assert_eq!(rect(&doc, "p").w, 100.0);
    // Relative to the inline grid, whose line position follows its baseline.
    let top = rect(&doc, "p").y;
    assert_eq!((rect(&doc, "b").x, rect(&doc, "b").y - top), (50.0, 0.0));
    // `c` goes to the shorter first lane, under `a`.
    assert_eq!((rect(&doc, "c").x, rect(&doc, "c").y - top), (0.0, 10.0));
    assert_eq!(rect(&doc, "s").h, 20.0);
}

#[test]
fn grid_spanning_content_sized_tracks_keeps_its_tracks_in_its_intrinsic_width() {
    // WPT `grid-lanes/intrinsic-sizing/grid-lanes-intrinsic-sizing-cols-*`
    // references: a span over a `min-content` track leaves the fast
    // intrinsic pass; the grid is still its tracks wide (40px + 50px), not
    // its widest item.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div id=g style='display:inline-grid;grid-template-columns:min-content 50px'>\
        <div style='grid-column:span 2;width:20px;height:5px'></div><div style='width:40px;height:5px'></div></div>",
        400.0);
    assert_eq!(rect(&doc, "g").w, 90.0);
}

#[test]
fn max_content_row_lanes_are_as_wide_as_their_longest_lane() {
    // WPT `intrinsic-sizing/row-intrinsic-inline-container-size`: the two
    // items take one lane each, so `width: max-content` is 100px, not the
    // 150px of the passes' per-item tracks.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div id=g style='display:grid-lanes;grid-template-rows:repeat(2,20px);width:max-content;flow-tolerance:0'>\
        <div style='width:100px;height:20px'></div><div style='width:50px;height:20px'></div></div>", 400.0);
    assert_eq!(rect(&doc, "g").w, 100.0);
}

#[test]
fn overflowing_lanes_scroll_only_along_their_stacking_axis() {
    // WPT `overflow/grid-lanes-overflowing-container-006`: 150px of stacked
    // 50px items in a 100px `overflow: auto` box. The items sit beside the
    // vertical bar, so nothing overflows horizontally and no horizontal bar
    // shows (it did when the extents were measured against the content box
    // before the bar's gutter was taken out).
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div id=g style='display:grid-lanes;flow-tolerance:0;grid-template-columns:50px;width:100px;height:100px;\
        overflow:auto'><div style='width:50px;height:50px'></div><div style='width:50px;height:50px'></div>\
        <div style='width:50px;height:50px'></div></div>", 400.0);
    let g = crate::dom::query_selector(&doc.root, "#g").unwrap();
    let bar = g.style.scrollbar_width_px();
    assert!(bar > 0.0);
    assert!(g.layout.scroll_width <= 100.0 - bar + 0.5, "scroll width {}", g.layout.scroll_width);
    assert_eq!(g.layout.scroll_height, 150.0);
}

#[test]
fn empty_grid_tracks_are_scrollable_overflow() {
    // css-overflow-3 §2.2, css-grid-2 §6.2: the grid area is part of the
    // scrollable overflow, items or not (WPT `overflow/grid-lanes-
    // overflowing-container-007…010`; a plain grid scrolls the same way).
    // With end padding, the 100px track in a 50px content box reaches 150px.
    for display in ["grid", "grid-lanes"] {
        let doc = parse_and_layout(&format!("<!doctype html><style>body{{margin:0}}\
            div{{display:{display};width:100px;height:100px;overflow:auto}}</style>\
            <div id=r style='grid-template-rows:150px'></div><div id=c style='grid-template-columns:150px'></div>\
            <div id=p style='grid-template-rows:100px;box-sizing:border-box;padding:0 50px 50px 0'></div>\
            <div id=q style='grid-template-columns:100px;box-sizing:border-box;padding:0 50px 50px 0'></div>"), 400.0);
        let node = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
        let bar = node("r").style.scrollbar_width_px();
        assert!(bar > 0.0);
        let r = node("r");
        assert_eq!(r.layout.scroll_height, 150.0, "{display} rows");
        assert!(r.layout.scroll_width <= 100.0 - bar + 0.5, "{display} rows: width {}", r.layout.scroll_width);
        let c = node("c");
        assert_eq!(c.layout.scroll_width, 150.0, "{display} columns");
        // The bar takes its height from the content box, so the rows stay
        // clear of it: no vertical overflow.
        assert!(c.layout.scroll_height <= 100.0 - bar + 0.5, "{display} columns: height {}", c.layout.scroll_height);
        assert_eq!(node("p").layout.scroll_height, 100.0, "{display} padded rows");
        assert_eq!(node("q").layout.scroll_width, 100.0, "{display} padded columns");
    }
}

#[test]
fn column_flex_last_baseline_vertical_rl_items_align_at_the_start() {
    // The flex references of WPT `alignment/column-fill-reverse-justify-
    // {self,items}-indefinite-size-*`: a vertical-rl item's last baseline
    // faces its block-end (left) side, so a `last baseline` group in a
    // left-to-right column aligns those last lines at the start; a first
    // baseline one aligns its first (right) lines at the end (css-align-3
    // §9.1, §9.3; Chrome 154).
    let doc = parse_and_layout("<!doctype html><style>body{margin:0;font:16px/16px monospace}\
        .c{display:flex;flex-direction:column-reverse;width:80px}\
        i{display:block;width:min-content;height:min-content;writing-mode:vertical-rl}</style>\
        <div class=c id=l style='align-items:last baseline'><i id=l1>a</i><i id=l2>a b c</i></div>\
        <div class=c id=f style='align-items:baseline'><i id=f1>a</i><i id=f2>a b c</i></div>", 400.0);
    let (l, l1, l2) = (rect(&doc, "l"), rect(&doc, "l1"), rect(&doc, "l2"));
    assert!(l2.w > l1.w + 1.0, "{l1:?} {l2:?}");
    assert_eq!((l1.x, l2.x), (l.x, l.x), "last baseline");
    let (f, f1, f2) = (rect(&doc, "f"), rect(&doc, "f1"), rect(&doc, "f2"));
    assert_eq!((f1.right(), f2.right()), (f.right(), f.right()), "first baseline");
}

#[test]
fn auto_placed_subgrids_size_every_lane_they_could_land_in() {
    // csswg-drafts#10926, WPT `subgrid/grid-subgridded-to-grid-lanes/
    // track-sizing/column-subgrid-extra-margin-002` and `row-subgrid-extra-
    // margin-002`: an empty auto-placed span-2 subgrid's 50px start padding
    // (40px at its end) makes every lane 50px, the last one included.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}\
        .c{display:inline grid-lanes;grid-template-columns:repeat(4,auto)}\
        .c>i{display:block;width:10px;height:40px}\
        .c>.s{display:grid;grid:auto/subgrid;grid-column:span 2;padding-left:50px;padding-right:40px}\
        .r{display:inline grid-lanes;grid-template-rows:repeat(4,auto)}\
        .r>i{display:block;width:40px;height:10px}\
        .r>.s{display:grid;grid:subgrid/auto;grid-row:span 2;padding-top:50px;padding-bottom:40px}</style>\
        <div class=c id=c><i></i><i></i><i></i><i id=c4></i><div class=s></div></div><br>\
        <div class=r id=r><i></i><i></i><i></i><i id=r4></i><div class=s></div></div>", 400.0);
    let (c, r) = (rect(&doc, "c"), rect(&doc, "r"));
    assert_eq!((rect(&doc, "c4").x - c.x, c.w), (150.0, 200.0));
    assert_eq!(rect(&doc, "r4").y - r.y, 150.0);
}

#[test]
fn subgrids_of_column_lanes_stack_their_own_rows() {
    // css-grid-3 §3.4.1, WPT `subgrid/grid-subgridded-to-grid-lanes/column/
    // grid-lanes-subgrid-001a`: `grid: subgrid / subgrid` shares only the
    // lanes; its rows are its own implicit rows, so its third item wraps
    // under the first two.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div style='display:grid-lanes;grid-template-columns:50px 50px 50px'>\
        <div style='display:grid;grid:subgrid/subgrid;grid-column:2/span 2'>\
        <div id=a style='height:10px'></div><div id=b style='height:10px'></div>\
        <div id=c style='height:10px'></div></div></div>", 400.0);
    let (a, b, c) = (rect(&doc, "a"), rect(&doc, "b"), rect(&doc, "c"));
    assert_eq!((a.x, a.y), (50.0, 0.0));
    assert_eq!((b.x, b.y), (100.0, 0.0));
    assert_eq!((c.x, c.y), (50.0, 10.0));
}

#[test]
fn an_orthogonal_first_item_synthesizes_the_lanes_baseline() {
    // css-align-3 §9.1, WPT `subgrid/grid-subgridded-to-grid-lanes/gap/
    // column-subgrid-grid-gap-008`: a vertical item has no baseline in the
    // lanes' block axis, so the inline lanes box sits on the item's
    // border-box bottom, like an inline grid.
    let html = |display: &str| format!("<!doctype html><style>body{{margin:0;font:20px/1 monospace}}</style>\
        <div>x<div id=g style='display:{display};grid-template-columns:50px'>\
        <div style='writing-mode:vertical-lr;height:50px'><span style='writing-mode:horizontal-tb'>ab</span></div>\
        </div></div>");
    let lanes = parse_and_layout(&html("inline-grid-lanes"), 400.0);
    let grid = parse_and_layout(&html("inline-grid"), 400.0);
    assert_eq!(rect(&lanes, "g").y, rect(&grid, "g").y);
}

#[test]
fn reversed_lanes_scroll_from_their_end_edges() {
    // WPT `overflow/grid-lanes-overflow-reverse-001/002`: `fill-reverse`
    // moves the scroll origin to the stacking axis's end, `track-reverse`
    // to the grid axis's end.
    let doc = parse_and_layout("<!doctype html><style>div{display:grid-lanes;width:100px;height:100px;\
        overflow:auto}</style><div id=a style='grid-template-rows:40px 40px;grid-lanes-direction:row fill-reverse'></div>\
        <div id=b style='grid-template-columns:40px 40px;grid-lanes-direction:column fill-reverse'></div>\
        <div id=c style='grid-template-columns:40px 40px;grid-lanes-direction:column fill-reverse track-reverse'></div>\
        <div id=d style='grid-template-columns:40px 40px'></div>", 400.0);
    let origin = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().scroll_origin_reversed();
    assert_eq!(origin("a"), (true, false));
    assert_eq!(origin("b"), (false, true));
    assert_eq!(origin("c"), (true, true));
    assert_eq!(origin("d"), (false, false));
}

#[test]
fn overflowing_track_reverse_lanes_end_at_the_end_edge() {
    // WPT `overflow/grid-lanes-overflow-reverse-002`: 120px of
    // `track-reverse` lanes in a 100px box overflow towards the start, so
    // the first item, in the last lane, sits at 60px; lanes that fit are
    // not shifted.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}div{display:grid-lanes;width:100px;\
        height:100px;overflow:auto}i{display:block;height:10px}</style>\
        <div id=o style='grid-template-columns:40px 40px 40px;grid-lanes-direction:column track-reverse'><i id=a></i></div>\
        <div id=f style='grid-template-columns:40px 40px;grid-lanes-direction:column track-reverse'><i id=b></i></div>",
        400.0);
    assert_eq!(rect(&doc, "a").x - rect(&doc, "o").x, 60.0);
    assert_eq!(rect(&doc, "b").x - rect(&doc, "f").x, 40.0);
}

#[test]
fn auto_placed_subgrids_of_lanes_inherit_no_line_names() {
    // css-grid-3 §3.2, WPT `subgrid/grid-subgridded-to-grid-lanes/line-names/
    // column-line-names-016`: without the lanes' `a` lines, `span a / a 8`
    // covers the whole subgrid.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div style='display:grid-lanes;grid-template-columns:repeat(10,10px) repeat(10,[a] 10px) [a]'>\
        <div style='display:grid;grid:50px/subgrid;grid-column:auto/span 10'>\
        <div id=x style='grid-column:span a / a 8'></div></div></div>", 400.0);
    let x = rect(&doc, "x");
    assert_eq!((x.x, x.w), (0.0, 100.0));
}

#[test]
fn a_row_lanes_subgrid_is_as_wide_as_its_longest_lane() {
    // WPT `subgrid/grid-lanes-subgridded-to-grid/row/grid-lanes-subgrid-001a`:
    // a lanes subgrid of two grid rows puts its two items in a lane each, so
    // its auto column is the wider item's, not their sum.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div style='display:inline-grid;grid-template-rows:50px 50px'>\
        <div id=s style='display:grid-lanes;grid-template-rows:subgrid;grid-row:1/span 2'>\
        <div style='width:30px;height:10px'></div><div style='width:20px;height:10px'></div></div></div>", 400.0);
    assert_eq!(rect(&doc, "s").w, 30.0);
}

#[test]
fn abspos_items_of_empty_lanes_keep_their_lanes() {
    // WPT `alignment/column-grid-lanes-alignment-positioned-items-001`: with
    // no in-flow item, `grid-column: 2/3` still puts an abspos item in the
    // second lane, and `align-self: end` at the padding box's bottom.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div style='position:relative;display:grid-lanes;grid-template-columns:100px 150px;width:300px;height:200px;\
        gap:10px;padding:10px'><div id=a style='position:absolute;grid-column:2/3;align-self:end;width:20px;\
        height:20px'></div></div>", 400.0);
    let a = rect(&doc, "a");
    assert_eq!((a.x, a.y), (120.0, 200.0));
}

#[test]
fn flexible_row_lanes_of_an_auto_height_are_sized_again_against_it() {
    // WPT `track-sizing/grid-lanes-fr-rows-indefinite-001`: two
    // `minmax(0, 0.4fr)` lanes and a 100px item in the second: 40px lanes
    // make an 80px box, against which they are 32px.
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div id=g style='display:grid-lanes;grid-template-rows:repeat(2,minmax(0,0.4fr));flow-tolerance:0;width:100px'>\
        <div id=a style='grid-row:2/span 1;width:100px;height:100px'></div></div>", 400.0);
    assert_eq!(rect(&doc, "g").h, 80.0);
    assert_eq!(rect(&doc, "a").y, 32.0);
}

#[test]
fn items_spanning_flexible_row_lanes_size_the_fraction() {
    // css-grid-2 §12.7.1: with an indefinite height, an item crossing
    // flexible lanes finds the size of an fr from its max-content
    // contribution, although its minimum there is 0 (§6.6). A 100px item
    // over two `1fr` lanes makes them 50px each (WPT `intrinsic-sizing/
    // grid-lanes-intrinsic-sizing-rows-001-fr`).
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}</style>\
        <div id=g style='display:grid-lanes;grid-template-rows:1fr 1fr;flow-tolerance:0;width:100px'>\
        <div id=a style='grid-row:1/span 2;width:10px;height:100px'></div>\
        <div id=b style='grid-row:2;width:10px;height:10px'></div></div>", 400.0);
    assert_eq!(rect(&doc, "g").h, 100.0);
    assert_eq!(rect(&doc, "b").y, 50.0);
}

/// An item whose stacking size follows its lane is placed at the size the
/// lanes give it, not at its measured size: `height: 100%` items with an
/// aspect ratio in 100px row lanes are 100px wide, so the second item of a
/// lane starts 110px in (WPT `track-sizing/auto-repeat/row-auto-repeat-
/// 025`: 94px wide images 10px apart, not 113px).
#[test]
fn row_lane_items_sized_by_their_lane_are_placed_at_that_size() {
    let doc = parse_and_layout("<!doctype html><body style='margin:0'>\
        <div style='display:grid-lanes;flow-tolerance:0;grid-template-rows:repeat(auto-fill,100px);height:400px;\
        width:300px;gap:10px'>\
        <div id=a style='height:100%;aspect-ratio:1/1'></div><div id=b style='height:100%;aspect-ratio:1/1'></div>\
        <div id=c style='height:100%;aspect-ratio:1/1'></div><div id=d style='height:100%;aspect-ratio:1/1'></div>\
        </div>", 800.0);
    let (a, b, c, d) = (rect(&doc, "a"), rect(&doc, "b"), rect(&doc, "c"), rect(&doc, "d"));
    assert!((a.w - 100.0).abs() < 0.5 && (a.h - 100.0).abs() < 0.5, "{a:?}");
    assert!((a.x - 0.0).abs() < 0.5 && (b.x - 0.0).abs() < 0.5 && (c.x - 0.0).abs() < 0.5, "{a:?} {b:?} {c:?}");
    assert!((d.x - 110.0).abs() < 0.5 && (d.y - 0.0).abs() < 0.5, "{d:?}");
}

/// css-grid-2 §6.6 for row lanes: an `auto` item's content-based minimum is
/// clamped to a lane's fixed maximum while its margins stay (WPT
/// `items/row-minimum-size-grid-items-002`).
#[test]
fn fixed_maximum_row_lanes_clamp_only_the_content_of_an_automatic_minimum() {
    let doc = parse_and_layout("<!doctype html><style>body{margin:0}\
        .g{display:grid-lanes;font:10px/1 Ahem;width:50px;height:50px;grid-template-rows:minmax(auto,0px)}\
        .v{writing-mode:vertical-lr}</style>\
        <div class=g id=a><div class=v>XXXXXXXXXX</div><div></div></div>\
        <div class=g id=b style='grid-template-rows:minmax(auto,25px)'><div class=v>XXXXXXXXXX</div><div></div></div>\
        <div class=g id=c><div class=v style='margin:5px 0'></div><div></div></div>\
        <div class=g id=d><div class=v style='height:10px'>XXXXXXXXXX</div><div></div></div>", 400.0);
    let second = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().children[1].layout.border_rect.h;
    assert_eq!(second("a"), 0.0);
    assert_eq!(second("b"), 25.0);
    assert_eq!(second("c"), 10.0, "the margins stay in the minimum");
    assert_eq!(second("d"), 10.0, "a specified height is not clamped");
}

/// css-grid-3 §6 / css-align-3 §9: row lanes size with baseline shims; a
/// spanning item's shared baseline is the first lane's group, auto-placed
/// items contribute (with their shims) to every lane they may land in, and
/// a last lane's own group gets no cross-group shim (WPT
/// `grid-lanes-baseline-alignment-affects-intrinsic-size-009`).
#[test]
fn row_lanes_size_with_baseline_shims_of_spanning_and_auto_placed_items() {
    let doc = parse_and_layout("<!doctype html><body style='margin:0'>\
        <div id=g style='display:grid-lanes;width:300px;align-items:baseline;font-family:Ahem;line-height:1;\
        grid-template-rows:minmax(0px,auto) 30px minmax(0px,auto)'>\
        <div style='font-size:20px;width:60px'>É</div>\
        <div style='font-size:20px;width:60px'>É</div>\
        <div style='font-size:30px;width:60px'>É</div>\
        <div style='font-size:40px;padding-top:25px;width:60px;grid-row:span 2'>É</div>\
        <div style='font-size:20px;padding-bottom:5px;width:60px;grid-row:3'>É</div>\
        <div id=a style='font-size:20px;width:60px;height:100%;grid-row:1;align-self:normal'></div>\
        <div id=b style='font-size:20px;width:60px;height:100%;grid-row:3;align-self:normal'></div>\
        </div>", 800.0);
    let (g, a, b) = (rect(&doc, "g"), rect(&doc, "a"), rect(&doc, "b"));
    assert_eq!((g.h, a.h, b.h), (128.0, 63.0, 35.0), "lanes 63 + 30 + 35: {g:?} {a:?} {b:?}");
}

/// css-grid-3 §7.2 / css-grid-2 §12.8: `repeat(auto-fill, auto)` row lanes
/// of an indefinite-height container stretch into its `min-height` (WPT
/// `intrinsic-auto-repeat/row-auto-repeat-auto-009`).
#[test]
fn auto_repeated_row_lanes_stretch_into_the_containers_min_height() {
    let grid = "display:grid-lanes;grid-template-rows:repeat(auto-fill,auto);min-width:300px;min-height:200px;float:left;";
    let item = "grid-row:-2;width:300px;height:50px;";
    let doc = parse_and_layout(&format!("<!doctype html><body style='margin:0'>\
        <div id=g1 style='{grid}'><div id=a style='{item}'></div></div>\
        <div id=g2 style='{grid}width:200px;height:100px'><div id=b style='{item}'></div></div>\
        <div id=g3 style='{grid}border:10px solid'><div id=c style='{item}'></div></div>"), 800.0);
    for (grid, item, border) in [("g1", "a", 0.0), ("g2", "b", 0.0), ("g3", "c", 10.0)] {
        let (g, i) = (rect(&doc, grid), rect(&doc, item));
        assert_eq!((g.w, g.h), (300.0 + 2.0 * border, 200.0 + 2.0 * border), "{grid}: {g:?}");
        assert_eq!((i.x - g.x - border, i.y - g.y - border, i.w, i.h), (0.0, 112.5, 300.0, 50.0), "{item}: {i:?} in {g:?}");
    }
}

/// css-grid-1 §12.5: an orthogonal item's minimum contribution to a lane
/// (or a grid row) is its min-content inline size, and its max-content one
/// only the growth limit, so the auto lanes of a 100px box share it: two
/// vertical items of two 40px words make 50px lanes, not 80px ones (WPT
/// `grid-placement/row-explicit-placement-006`; Chrome 154).
#[test]
fn orthogonal_items_contribute_their_min_content_to_auto_lanes_and_rows() {
    let word = "<span style='display:inline-block;width:10px;height:40px'></span>";
    for display in ["grid-lanes", "grid"] {
        let doc = parse_and_layout(&format!("<!doctype html><body style='margin:0'>\
            <div style='display:{display};width:300px;height:100px;grid-template-rows:auto auto;font-size:0'>\
            <div id=a style='writing-mode:vertical-lr;grid-row:1'>{word} {word}</div>\
            <div id=b style='writing-mode:vertical-lr;grid-row:2'>{word} {word}</div>\
            </div>"), 800.0);
        let (a, b) = (rect(&doc, "a"), rect(&doc, "b"));
        assert_eq!([a.y, a.h, b.y, b.h], [0.0, 50.0, 50.0, 50.0], "{display}");
    }
}
