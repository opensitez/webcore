//! Table grids in vertical writing modes (`layout/vertical_table.rs`).
//! Expected geometry is Chrome 154's (probes `fontswm/cap.html`, `vtab/p1.html`):
//! rows are block-axis tracks stepping from the block-start side (right in
//! `-rl`, left in `-lr`), columns inline-axis tracks from inline-start (top,
//! or bottom under `rtl` in vertical-lr), the first `border-spacing` value is
//! the inline-axis spacing (WPT `border-spacing-vrl-002`), and block-axis
//! captions sit on the block-start/end sides at the grid's inline size.

use crate::{Document, WebCore};
use crate::types::Rect;

fn node<'a>(doc: &'a Document, id: &str) -> &'a WebCore {
    crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap()
}

fn layout(body: &str) -> Document {
    super::harness::parse_and_layout(&format!(r#"<!doctype html><style>
        body{{margin:0;font:20px/20px monospace}} table{{margin:10px}} td{{padding:0}} caption{{padding:0}}
        </style>{body}"#), 1280.0)
}

fn check(doc: &Document, id: &str, expected: [f32; 4], tolerance: f32) {
    let r: Rect = node(doc, id).layout.border_rect;
    for (actual, want) in [r.x, r.y, r.w, r.h].into_iter().zip(expected) {
        assert!((actual - want).abs() <= tolerance, "{id}: {r:?}, expected {expected:?}");
    }
}

#[test]
fn vertical_rl_table_rows_flow_from_the_right_with_a_block_start_caption() {
    let doc = layout(r#"<style>td{width:30px;height:40px} table{border-spacing:0}</style>
        <table id=t1 style="writing-mode:vertical-rl"><caption id=c1>cap</caption><tr><td id=d1>a</td><td id=d2>b</td></tr><tr><td id=d3>c</td><td>d</td></tr></table>
        <table id=t2 style="writing-mode:vertical-rl"><caption id=c2 style="caption-side:bottom">cap</caption><tr><td id=e1>a</td><td>b</td></tr></table>
        <table id=t3 style="writing-mode:vertical-lr"><caption id=c3>cap</caption><tr><td id=f1>a</td><td id=f2>b</td></tr></table>"#);
    check(&doc, "t1", [10.0, 10.0, 80.0, 80.0], 0.5);
    check(&doc, "c1", [70.0, 10.0, 20.0, 80.0], 0.5);
    check(&doc, "d1", [40.0, 10.0, 30.0, 40.0], 0.5);
    check(&doc, "d2", [40.0, 50.0, 30.0, 40.0], 0.5);
    check(&doc, "d3", [10.0, 10.0, 30.0, 40.0], 0.5);
    check(&doc, "t2", [10.0, 100.0, 50.0, 80.0], 0.5);
    check(&doc, "c2", [10.0, 100.0, 20.0, 80.0], 0.5);
    check(&doc, "e1", [30.0, 100.0, 30.0, 40.0], 0.5);
    check(&doc, "t3", [10.0, 190.0, 50.0, 80.0], 0.5);
    check(&doc, "c3", [10.0, 190.0, 20.0, 80.0], 0.5);
    check(&doc, "f1", [30.0, 190.0, 30.0, 40.0], 0.5);
    check(&doc, "f2", [30.0, 230.0, 30.0, 40.0], 0.5);
}

#[test]
fn vertical_table_spacing_direction_and_spans_follow_logical_axes() {
    let doc = layout(r#"
        <table id=b style="writing-mode:vertical-rl;border-spacing:2px 7px"><tr><td id=b1 style="width:30px;height:40px"></td><td id=b2 style="width:30px;height:40px"></td></tr><tr><td id=b3 style="width:30px;height:40px"></td><td>x</td></tr></table>
        <table id=c style="writing-mode:vertical-lr;direction:rtl;border-spacing:0"><tr><td id=c1 style="width:30px;height:40px"></td><td id=c2 style="width:20px;height:50px"></td></tr><tr><td id=c3 style="width:10px;height:10px"></td><td id=c4></td></tr></table>
        <table id=d style="writing-mode:vertical-rl;border-spacing:0"><tr><td id=d1 colspan=2 style="width:30px;height:100px"></td><td id=d2 rowspan=2 style="width:20px;height:20px"></td></tr><tr><td id=d3 style="width:10px;height:30px"></td><td id=d4 style="width:10px;height:30px"></td></tr></table>"#);
    // First spacing value along the inline (physical vertical) axis.
    check(&doc, "b", [10.0, 10.0, 81.0, 86.0], 0.5);
    check(&doc, "b1", [54.0, 12.0, 30.0, 40.0], 0.5);
    check(&doc, "b2", [54.0, 54.0, 30.0, 40.0], 0.5);
    check(&doc, "b3", [17.0, 12.0, 30.0, 40.0], 0.5);
    // vertical-lr + rtl: rows from the left, cells from the bottom; cells
    // stretch to their tracks in both axes.
    check(&doc, "c", [10.0, 106.0, 40.0, 90.0], 0.5);
    check(&doc, "c1", [10.0, 156.0, 30.0, 40.0], 0.5);
    check(&doc, "c2", [10.0, 106.0, 30.0, 50.0], 0.5);
    check(&doc, "c3", [40.0, 156.0, 10.0, 40.0], 0.5);
    check(&doc, "c4", [40.0, 106.0, 10.0, 50.0], 0.5);
    // colspan crosses inline-axis tracks, rowspan block-axis tracks.
    check(&doc, "d", [10.0, 206.0, 40.0, 120.0], 0.5);
    check(&doc, "d1", [20.0, 206.0, 30.0, 100.0], 0.5);
    check(&doc, "d2", [10.0, 306.0, 40.0, 20.0], 0.5);
    check(&doc, "d3", [10.0, 206.0, 10.0, 50.0], 0.5);
    check(&doc, "d4", [10.0, 256.0, 10.0, 50.0], 0.5);
}

#[test]
fn vertical_table_height_is_its_inline_size_and_bottom_caption_is_block_end() {
    let doc = layout(r#"<table id=e style="writing-mode:vertical-rl;border-spacing:0;height:200px;border:3px solid;padding:5px"><caption id=ec style="caption-side:bottom">xy</caption><tr><td id=e1 style="width:30px;padding:2px 4px 6px 8px;border:1px solid">ab</td><td id=e2 style="vertical-align:top;width:10px">a</td></tr><tr><td id=e3 style="width:50px">ab</td><td id=e4>q</td></tr></table>"#);
    check(&doc, "e", [10.0, 10.0, 130.0, 200.0], 0.5);
    check(&doc, "ec", [10.0, 10.0, 20.0, 200.0], 0.5);
    // Extra inline space goes to the columns in proportion to their
    // max-content sizes (Chrome: 135.95/48.05 with its monospace advances).
    let (e1, e2) = (node(&doc, "e1").layout.border_rect, node(&doc, "e2").layout.border_rect);
    check(&doc, "e1", [88.0, 18.0, 44.0, e1.h], 0.5);
    assert!((e1.h - 135.95).abs() < 4.0, "e1 inline size {e1:?}");
    assert!((e1.h + e2.h - 184.0).abs() < 0.5, "columns fill the inline size: {e1:?} {e2:?}");
    check(&doc, "e3", [38.0, 18.0, 50.0, e1.h], 0.5);
    check(&doc, "e4", [38.0, e2.y, 50.0, e2.h], 0.5);
}

#[test]
fn vertical_table_text_cells_size_columns_by_inline_extent() {
    let doc = layout(r#"<table id=a style="writing-mode:vertical-rl;border-spacing:0"><tr><td id=a1>ab</td><td id=a2>abcd</td></tr><tr><td id=a3>a</td><td id=a4>abc</td></tr></table>"#);
    let (a1, a2, a3) = (node(&doc, "a1").layout.border_rect, node(&doc, "a2").layout.border_rect,
        node(&doc, "a3").layout.border_rect);
    // Chrome: 20px rows (one line each) from the right; columns 24.09/48.17.
    check(&doc, "a1", [30.0, 10.0, 20.0, a1.h], 0.5);
    check(&doc, "a3", [10.0, 10.0, 20.0, a1.h], 0.5);
    assert!((a2.h - 2.0 * a1.h).abs() < 1.0, "\"abcd\" column is twice \"ab\": {a1:?} {a2:?}");
    assert!((a2.y - a1.bottom()).abs() < 0.01 && (a3.h - a1.h).abs() < 0.01);
}

#[test]
fn orthogonal_cell_in_a_vertical_table_shrinks_to_fit_its_row() {
    // Chrome 154 (`vtab/oc.html`): a horizontal "abc" cell is 36.13x20, the
    // next cell in the same row below it, both as wide as the row.
    let doc = layout(r#"<table id=u style="writing-mode:vertical-rl;border-spacing:0"><tr><td id=c style="writing-mode:horizontal-tb">abc</td><td id=d>xy</td></tr></table>"#);
    let (u, c, d) = (node(&doc, "u").layout.border_rect, node(&doc, "c").layout.border_rect,
        node(&doc, "d").layout.border_rect);
    assert!(c.w > 25.0 && c.w < 45.0, "shrink-to-fit width: {c:?}");
    assert!((c.h - 20.0).abs() < 0.5, "one horizontal line: {c:?}");
    assert!((d.x - c.x).abs() < 0.01 && (d.w - c.w).abs() < 0.01, "same row: {c:?} {d:?}");
    assert!((d.y - c.bottom()).abs() < 0.01, "next column below: {c:?} {d:?}");
    assert!((u.w - c.w).abs() < 0.01, "table width is the row: {u:?}");
}

/// `vertical-align` moves a vertical cell's text along the block axis: the
/// painted glyphs, not only the boxes, follow (middle centres them in a 60px
/// row; top is block-start, the right in vertical-rl and the left in
/// vertical-lr).
#[test]
fn vertical_cell_alignment_moves_the_painted_text() {
    for (mode, align, expected) in [("vertical-rl", "middle", 0.5), ("vertical-rl", "top", 0.8),
        ("vertical-rl", "bottom", 0.2), ("vertical-lr", "top", 0.2), ("vertical-lr", "bottom", 0.8)]
    {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp(&format!(
            "<style>*{{margin:0;padding:0}}body{{background:white;font:20px/20px sans-serif}}\
             table{{writing-mode:{mode};border-spacing:0}}td{{padding:0}}</style>\
             <table><tr><td id=c style='vertical-align:{align}'>■■</td><td style='width:60px;height:20px'></td></tr></table>"),
            200.0, 100.0);
        let mut pixmap = tiny_skia::Pixmap::new(200, 100).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let cell = doc.get_bounding_client_rect(doc.get_element_by_id("c").unwrap()).unwrap();
        let ink: Vec<u32> = (0..200u32).filter(|&x| (0..100u32).any(|y| {
            let p = pixmap.pixel(x, y).unwrap().demultiply();
            p.red() < 100 && p.green() < 100 && p.blue() < 100
        })).collect();
        assert!(!ink.is_empty(), "{mode}/{align}: no ink");
        let centre = (ink[0] + ink[ink.len() - 1]) as f32 / 2.0;
        let relative = (centre - cell.x) / cell.w;
        assert!((relative - expected).abs() < 0.12, "{mode}/{align}: ink centre at {relative} of {cell:?}");
    }
}

#[test]
fn vertical_caption_of_a_horizontal_table_stretches_to_its_width() {
    // Chrome 154 (`vtab/oc.html`): 100x36.13 over a 100px table.
    let doc = layout(r#"<table id=w style="border-spacing:0"><caption id=wc style="writing-mode:vertical-rl">cap</caption><tr><td id=e style="width:100px">x</td></tr></table>"#);
    let (wc, e) = (node(&doc, "wc").layout.border_rect, node(&doc, "e").layout.border_rect);
    assert!((wc.w - 100.0).abs() < 0.5, "caption width {wc:?}");
    assert!(wc.h > 25.0 && wc.h < 45.0, "\"cap\" inline extent: {wc:?}");
    assert!((e.y - wc.bottom()).abs() < 0.5, "grid below the caption: {wc:?} {e:?}");
}

/// CSS 2.1 §17.5.2.1 in a vertical table: `table-layout: fixed` with a
/// definite inline size (height) takes column sizes from column elements
/// and the first row, shares the rest, spreads extra space in proportion
/// and grows the table to fit; an auto height keeps the automatic algorithm.
/// Chrome 155 `wm5/vfix.html` (cell offsets from the table's top).
#[test]
fn fixed_layout_vertical_tables_size_columns_from_the_first_row() {
    let doc = crate::tests::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0;font:16px/20px monospace}
        table{writing-mode:vertical-rl;table-layout:fixed;border-spacing:0;margin-bottom:10px}td{padding:0}</style>
        <table id=t1 style="height:300px"><tr><td id=a1 style="height:50px">a</td><td id=a2>bbbbbbbbbbbbbbbbbbbbbb</td><td id=a3>c</td></tr><tr><td>x</td><td>y</td><td id=a6 style="height:200px">z</td></tr></table>
        <table id=t2 style="height:300px"><tr><td id=b1 style="height:50px">a</td><td id=b2 style="height:100px">b</td></tr></table>
        <table id=t3 style="height:300px;border-spacing:4px 2px"><colgroup><col style="height:80px"><col></colgroup><tr><td id=c1 style="height:30px">a</td><td id=c2>b</td><td id=c3>c</td></tr></table>
        <table id=t5 style="height:100px"><tr><td id=e1 style="height:80px">a</td><td id=e2 style="height:60px">b</td><td id=e3>c</td></tr></table>
        <table id=t6 style="height:300px"><tr><td id=f1 colspan=2 style="height:100px">a</td><td id=f3>c</td></tr><tr><td id=f4>x</td><td id=f5>y</td><td>z</td></tr></table>"#, 800.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect;
    let spans = |table: &str, cells: &[&str]| -> Vec<(f32, f32)> {
        let top = rect(table).y;
        cells.iter().map(|id| { let r = rect(id); (r.y - top, r.h) }).collect()
    };
    assert_eq!(spans("t1", &["a1", "a2", "a3", "a6"]), [(0.0, 50.0), (50.0, 125.0), (175.0, 125.0), (175.0, 125.0)]);
    assert_eq!(spans("t2", &["b1", "b2"]), [(0.0, 100.0), (100.0, 200.0)]);
    assert_eq!(spans("t3", &["c1", "c2", "c3"]), [(4.0, 80.0), (88.0, 102.0), (194.0, 102.0)]);
    assert_eq!(rect("t5").h, 140.0);
    assert_eq!(spans("t5", &["e1", "e2", "e3"]), [(0.0, 80.0), (80.0, 60.0), (140.0, 0.0)]);
    assert_eq!(spans("t6", &["f1", "f3", "f4", "f5"]), [(0.0, 100.0), (100.0, 200.0), (0.0, 50.0), (50.0, 50.0)]);
}

/// Collapsed borders in vertical tables run the conflict model in logical
/// axes: rows are block-axis tracks, so the edge between two rows is a
/// physical vertical line, and cells and the table keep half of each winning
/// edge (Chrome 155 `tables2/c1.html`).
#[test]
fn collapsed_borders_in_vertical_tables_resolve_in_logical_axes() {
    let doc = layout(r#"<style>table{border-collapse:collapse}</style>
        <table id=t1 style="writing-mode:vertical-rl;border:6px solid black"><tr><td id=a1 style="width:30px;height:40px;border:2px solid red"></td><td id=a2 style="width:30px;height:40px;border-top:10px solid blue"></td></tr><tr><td id=a3 style="width:30px;height:40px;border-right:8px solid green"></td><td id=a4>x</td></tr></table>
        <table id=t2 style="writing-mode:vertical-lr;direction:rtl;border:4px solid black;padding:9px"><tr><td id=b1 style="width:30px;height:40px;border:2px solid red"></td><td id=b2 style="width:20px;height:50px"></td></tr><tr><td id=b3 style="width:10px;height:10px;border-left:12px solid blue"></td><td id=b4></td></tr></table>"#);
    check(&doc, "t1", [10.0, 10.0, 80.0, 102.0], 0.5);
    check(&doc, "a1", [50.0, 13.0, 37.0, 48.0], 0.5);
    check(&doc, "a2", [50.0, 61.0, 37.0, 48.0], 0.5);
    check(&doc, "a3", [13.0, 13.0, 37.0, 48.0], 0.5);
    check(&doc, "a4", [13.0, 61.0, 37.0, 48.0], 0.5);
    check(&doc, "t2", [10.0, 122.0, 60.0, 100.0], 0.5);
    check(&doc, "b1", [12.0, 177.0, 38.0, 43.0], 0.5);
    check(&doc, "b2", [12.0, 124.0, 38.0, 53.0], 0.5);
    check(&doc, "b3", [50.0, 177.0, 18.0, 43.0], 0.5);
    check(&doc, "b4", [50.0, 124.0, 18.0, 53.0], 0.5);
    // The green 8px edge between the rows is a vertical segment on x = 50.
    let mut segments = Vec::new();
    super::harness::walk_boxes(node(&doc, "t1"), &mut |b: &WebCore| segments.extend(b.layout.collapsed_border_segments.iter().cloned()));
    let green = segments.iter().find(|s| s.width == 8.0).expect("green edge");
    assert_eq!(green.axis, 1, "{green:?}");
    assert!((green.rect.x - 46.0).abs() < 0.5 && (green.rect.w - 8.0).abs() < 0.5, "{green:?}");
    // It reaches the table edge (half of 6px) and stops where the 10px blue edge takes the joint.
    assert!((green.rect.y - 10.0).abs() < 0.5 && (green.rect.bottom() - 56.0).abs() < 0.5, "{green:?}");
    let blue = segments.iter().find(|s| s.width == 10.0).expect("blue edge");
    assert_eq!(blue.axis, 0, "{blue:?}");
    assert!((blue.rect.y - 56.0).abs() < 0.5 && blue.rect.x <= 50.5 && blue.rect.right() >= 86.5, "{blue:?}");
}

/// Percentage `height`s on cells and columns are percentage inline-axis
/// tracks, and `visibility: collapse` rows and columns give up their size and
/// spacing after sizing, sitting at the preceding track's end (Chrome 155
/// `tables2/c2.html`).
#[test]
fn vertical_tables_take_percentage_and_collapsed_tracks() {
    let doc = layout(r#"<style>table{border-spacing:0}</style>
        <table id=t1 style="writing-mode:vertical-rl;height:200px"><tr><td id=a1 style="height:25%;width:20px"></td><td id=a2 style="width:20px">x</td></tr></table>
        <table id=t2 style="writing-mode:vertical-rl;height:200px"><colgroup><col style="height:60%"><col></colgroup><tr><td id=b1 style="width:20px"></td><td id=b2 style="width:20px">x</td><td id=b3 style="width:20px">y</td></tr></table>
        <table id=t3 style="writing-mode:vertical-rl;border-spacing:3px"><tr><td id=c1 style="width:20px;height:30px"></td><td id=c2 style="width:20px;height:30px"></td></tr><tr style="visibility:collapse"><td id=c3 style="width:25px;height:30px"></td><td style="width:20px;height:30px"></td></tr><tr><td id=c5 style="width:20px;height:30px"></td><td id=c6 style="width:20px;height:30px"></td></tr></table>
        <table id=t4 style="writing-mode:vertical-lr;border-spacing:3px"><col><col style="visibility:collapse"><col><tr><td id=d1 style="width:20px;height:30px"></td><td id=d2 style="width:20px;height:40px"></td><td id=d3 style="width:20px;height:30px"></td></tr></table>"#);
    check(&doc, "a1", [10.0, 10.0, 20.0, 50.0], 0.5);
    check(&doc, "a2", [10.0, 60.0, 20.0, 150.0], 0.5);
    check(&doc, "b1", [10.0, 220.0, 20.0, 120.0], 0.5);
    check(&doc, "b2", [10.0, 340.0, 20.0, 40.0], 0.5);
    check(&doc, "b3", [10.0, 380.0, 20.0, 40.0], 0.5);
    check(&doc, "t3", [10.0, 430.0, 49.0, 69.0], 0.5);
    check(&doc, "c1", [36.0, 433.0, 20.0, 30.0], 0.5);
    check(&doc, "c3", [36.0, 433.0, 0.0, 30.0], 0.5);
    check(&doc, "c5", [13.0, 433.0, 20.0, 30.0], 0.5);
    check(&doc, "c6", [13.0, 466.0, 20.0, 30.0], 0.5);
    check(&doc, "t4", [10.0, 509.0, 26.0, 69.0], 0.5);
    check(&doc, "d1", [13.0, 512.0, 20.0, 30.0], 0.5);
    check(&doc, "d2", [13.0, 542.0, 20.0, 0.0], 0.5);
    check(&doc, "d3", [13.0, 545.0, 20.0, 30.0], 0.5);
}

/// `writing-mode` does not apply to rows, row groups, columns and column
/// groups: they use their parent's (Chrome 155 `tables2/c4.html`; WPT
/// css-writing-modes `table-progression-*`). Their computed value still
/// exists and is inherited (css-cascade-4 §4: "applies to" limits the used
/// value only), so a cell under a `vertical-lr` row is vertical-lr: WPT
/// `ch-units-vrl-*`, `block-flow-direction-*` and `line-box-direction-*`
/// set the mode on `tr` for their cells. Chrome 155's `getComputedStyle`
/// gives the cell the table's mode instead; this follows the spec and WPT.
#[test]
fn table_tracks_and_groups_take_their_parents_writing_mode() {
    use crate::types::WritingMode;
    let doc = layout(r#"<style>tr,tbody,col,colgroup{writing-mode:vertical-lr}</style>
        <table id=t style="writing-mode:vertical-rl"><colgroup id=g><col id=c></colgroup><tbody id=b><tr id=r><td id=d>x</td></tr></tbody></table>
        <div id=dr style="display:table-row;writing-mode:vertical-lr"></div>"#);
    for id in ["t", "g", "c", "b", "r"] {
        assert_eq!(node(&doc, id).style.text.writing_mode, WritingMode::VerticalRL, "{id}");
    }
    assert_eq!(node(&doc, "d").style.text.writing_mode, WritingMode::VerticalLR, "the cell inherits the row's own value");
    assert_eq!(node(&doc, "dr").style.text.writing_mode, WritingMode::HorizontalTB);
}

/// An auto-height vertical table grows so that a percentage column gets its
/// share of the inline size (Chrome 155 `tables2/c5.html`).
#[test]
fn percentage_columns_widen_an_auto_vertical_table() {
    let doc = layout(r#"<style>table{border-spacing:0}</style>
        <table id=t1 style="writing-mode:vertical-rl"><tr><td id=a1 style="height:25%;width:20px">xx</td><td id=a2 style="width:20px">xxxx</td></tr></table>
        <table id=t2 style="writing-mode:vertical-rl"><tr><td id=b1 style="height:50%;width:20px">xxxxxx</td><td id=b2 style="width:20px">xx</td></tr></table>"#);
    let (t1, a1) = (node(&doc, "t1").layout.border_rect, node(&doc, "a1").layout.border_rect);
    let xx = node(&doc, "a1").layout.border_rect.h;
    assert!((t1.h - 4.0 * xx).abs() < 0.5 && xx > 15.0, "{t1:?} {a1:?}");
    let (t2, b1) = (node(&doc, "t2").layout.border_rect, node(&doc, "b1").layout.border_rect);
    assert!((t2.h - 2.0 * b1.h).abs() < 0.5 && b1.h > 50.0, "{t2:?} {b1:?}");
}

/// Baseline-aligned cells in a vertical row share their first (central)
/// baseline along the block axis, and the row is as wide as the largest
/// offsets before and after it (Chrome 155 `tables2/c6.html`: the "x"
/// boxes centre on x = 50 in -rl and x = 35 in -lr, rows 45px wide).
#[test]
fn baseline_cells_in_vertical_tables_share_their_central_baseline() {
    let doc = layout(r#"<style>table{border-spacing:0} td{vertical-align:baseline} span{display:inline-block}</style>
        <table id=t1 style="writing-mode:vertical-rl"><tr><td id=a1><span id=s1>x</span></td><td id=a2 style="font-size:40px;line-height:40px"><span id=s2>x</span></td><td id=a3 style="padding-right:15px"><span id=s3>x</span></td></tr><tr><td id=a4>y</td><td>z</td><td>w</td></tr></table>
        <table id=t2 style="writing-mode:vertical-lr"><tr><td id=b1><span id=u1>x</span></td><td id=b2 style="font-size:40px;line-height:40px"><span id=u2>x</span></td><td id=b3 style="padding-left:15px"><span id=u3>x</span></td></tr></table>"#);
    let rect = |id: &str| node(&doc, id).layout.border_rect;
    for id in ["s1", "s2", "s3"] {
        let r = rect(id);
        assert!((r.x + r.w / 2.0 - 50.0).abs() < 0.5, "{id}: {r:?}");
    }
    for id in ["u1", "u2", "u3"] {
        let r = rect(id);
        assert!((r.x + r.w / 2.0 - 35.0).abs() < 0.5, "{id}: {r:?}");
    }
    assert!((rect("a1").w - 45.0).abs() < 0.5 && (rect("a1").x - 30.0).abs() < 0.5, "{:?}", rect("a1"));
    assert!((rect("b1").w - 45.0).abs() < 0.5, "{:?}", rect("b1"));
}

/// Caption margins sit inside the table wrapper: they do not collapse with
/// the table's margins, each other's or the grid, while the wrapper's own
/// margins collapse with its neighbours (Chrome 155 `tables2/c7.html`).
#[test]
fn caption_margins_stay_inside_the_wrapper() {
    let doc = crate::tests::harness::parse_and_layout(r#"<!doctype html><style>body{margin:0;font:20px/20px monospace} td{padding:0}</style>
        <div id=p style="margin-top:0"><table id=t1 style="margin-top:10px;border-spacing:0"><caption id=c1 style="margin-top:20px;margin-bottom:15px">cap</caption><tr><td id=d1>x</td></tr></table></div>
        <div id=q style="margin-bottom:30px">q</div>
        <table id=t2 style="border-spacing:0;margin-top:5px"><caption id=c2 style="margin-top:25px;caption-side:top">a</caption><caption id=c3 style="margin-top:12px;margin-bottom:7px">b</caption><tr><td>x</td></tr><caption id=c4 style="caption-side:bottom;margin-top:9px;margin-bottom:40px">z</caption></table>
        <div id=after>after</div>
        <table id=t3 style="writing-mode:vertical-rl;border-spacing:0"><caption id=c5 style="margin-right:20px;margin-left:15px">cap</caption><tr><td id=d5>x</td></tr></table>"#, 1280.0);
    let rect = |id: &str| node(&doc, id).layout.border_rect;
    for (id, x, y, h) in [("p", 0.0, 10.0, 75.0), ("t1", 0.0, 10.0, 75.0), ("c1", 0.0, 30.0, 20.0), ("d1", 0.0, 65.0, 20.0),
        ("q", 0.0, 85.0, 20.0), ("t2", 0.0, 135.0, 173.0), ("c2", 0.0, 160.0, 20.0), ("c3", 0.0, 192.0, 20.0),
        ("c4", 0.0, 248.0, 20.0), ("after", 0.0, 308.0, 20.0)]
    {
        let r = rect(id);
        assert!((r.x - x).abs() < 0.5 && (r.y - y).abs() < 0.5 && (r.h - h).abs() < 1.0, "{id}: {r:?}");
    }
    // Block-axis caption margins of a vertical table add to its width. (The
    // inline extent of vertical "cap" is 33px here against Chrome's 36.13:
    // the vertical monospace advance, not table code.)
    for (id, x, w) in [("t3", 0.0, 75.0), ("c5", 35.0, 20.0), ("d5", 0.0, 20.0)] {
        let r = rect(id);
        assert!((r.x - x).abs() < 0.5 && (r.y - 328.0).abs() < 0.5 && (r.w - w).abs() < 0.5, "{id}: {r:?}");
    }
}

/// A caption in another writing mode still sits on the table's block-start
/// or block-end side and fills the grid's inline size; a horizontal one
/// shrinks to fit its text (Chrome 155 `tables2/c8.html`).
#[test]
fn captions_in_other_writing_modes_stay_on_the_block_axis() {
    let doc = layout(r#"<style>td{width:30px;height:60px} table{border-spacing:0}</style>
        <table id=t1 style="writing-mode:vertical-rl"><caption id=c1 style="writing-mode:horizontal-tb">cap tion</caption><tr><td id=d1>x</td></tr></table>
        <table id=t2 style="writing-mode:vertical-lr"><caption id=c2 style="writing-mode:horizontal-tb;caption-side:bottom">ca</caption><tr><td id=d2>x</td><td>y</td></tr></table>
        <table id=t3 style="writing-mode:vertical-rl"><caption id=c3 style="writing-mode:vertical-lr">cap</caption><tr><td id=d3>x</td></tr></table>
        <span id=r1>cap tion</span> <span id=r2>ca</span>"#);
    // The horizontal captions are as wide as their text (the harness font's
    // advances differ from Chrome's 12.04px).
    let (w1, w2) = (node(&doc, "r1").layout.border_rect.w, node(&doc, "r2").layout.border_rect.w);
    check(&doc, "t1", [10.0, 10.0, 30.0 + w1, 60.0], 0.5);
    check(&doc, "c1", [40.0, 10.0, w1, 60.0], 0.5);
    check(&doc, "d1", [10.0, 10.0, 30.0, 60.0], 0.5);
    check(&doc, "t2", [10.0, 80.0, 30.0 + w2, 120.0], 0.5);
    check(&doc, "c2", [40.0, 80.0, w2, 120.0], 0.5);
    check(&doc, "d2", [10.0, 80.0, 30.0, 60.0], 0.5);
    check(&doc, "t3", [10.0, 210.0, 50.0, 60.0], 0.5);
    check(&doc, "c3", [40.0, 210.0, 20.0, 60.0], 0.5);
    check(&doc, "d3", [10.0, 210.0, 30.0, 60.0], 0.5);
}

/// Ink extent (min x, max x, min y, max y) of dark pixels.
fn dark_ink(html: &str, w: u32, h: u32) -> (Document, [u32; 4]) {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(html, w as f32, h as f32);
    let mut pixmap = tiny_skia::Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let mut ink = [u32::MAX, 0, u32::MAX, 0];
    for y in 0..h {
        for x in 0..w {
            let p = pixmap.pixel(x, y).unwrap().demultiply();
            if p.red() < 100 && p.green() < 100 && p.blue() < 100 {
                ink = [ink[0].min(x), ink[1].max(x), ink[2].min(y), ink[3].max(y)];
            }
        }
    }
    (doc, ink)
}

#[test]
fn vertical_cells_of_a_horizontal_table_align_along_their_block_axis() {
    // WPT css-writing-modes `table-cell-valign-003/004`: `vertical-align` in
    // an orthogonal cell aligns along the cell's block axis (top is
    // block-start: left in vertical-lr, right in vertical-rl).
    for (mode, align, expected) in [("vertical-lr", "top", 0.25), ("vertical-lr", "middle", 0.5),
        ("vertical-lr", "bottom", 0.75), ("vertical-rl", "top", 0.75), ("vertical-rl", "middle", 0.5),
        ("vertical-rl", "bottom", 0.25)]
    {
        let (doc, ink) = dark_ink(&format!(
            "<style>*{{margin:0;padding:0}}body{{background:white;font:20px/20px sans-serif}}\
             table{{border-spacing:0}}td{{padding:0;writing-mode:{mode};width:40px}}</style>\
             <table><tr><td id=c style='vertical-align:{align}'>■■</td></tr></table>"), 200, 100);
        let cell = doc.get_bounding_client_rect(doc.get_element_by_id("c").unwrap()).unwrap();
        assert!(ink[0] != u32::MAX, "{mode}/{align}: no ink");
        let centre = (ink[0] + ink[1]) as f32 / 2.0;
        let relative = (centre - cell.x) / cell.w;
        assert!((relative - expected).abs() < 0.1, "{mode}/{align}: ink centre at {relative} of {cell:?}");
    }
}

#[test]
fn vertical_cells_of_a_horizontal_table_text_align_in_their_row_height() {
    // WPT `table-cell-align-005`: the row's height is the cell's inline size,
    // so its lines are laid out again at it and `text-align` applies.
    for (align, expected) in [("left", 0.125), ("center", 0.5), ("right", 0.875)] {
        let (doc, ink) = dark_ink(&format!(
            "<style>*{{margin:0;padding:0}}body{{background:white;font:20px/20px sans-serif}}\
             table{{border-spacing:0}}td{{padding:0;writing-mode:vertical-lr}}</style>\
             <table><tr><td id=c style='text-align:{align}'>■</td><td style='height:80px'></td></tr></table>"),
            200, 120);
        let cell = doc.get_bounding_client_rect(doc.get_element_by_id("c").unwrap()).unwrap();
        assert!((cell.h - 80.0).abs() < 0.5, "{cell:?}");
        let centre = (ink[2] + ink[3]) as f32 / 2.0;
        let relative = (centre - cell.y) / cell.h;
        assert!((relative - expected).abs() < 0.08, "{align}: ink centre at {relative} of {cell:?}");
    }
}

#[test]
fn max_height_wraps_a_vertical_cell_of_a_horizontal_table() {
    // WPT `table-cell-002`: `max-height` limits a vertical cell's inline size
    // as `max-width` does a horizontal cell's.
    let doc = layout(r#"<style>table{border-spacing:0} .v{writing-mode:vertical-rl;max-height:40px}</style>
        <table><tr><td id=c class=v>xx xx</td></tr></table>"#);
    let r = node(&doc, "c").layout.border_rect;
    assert!(r.h <= 40.5, "{r:?}");
    assert!(r.w >= 39.5, "two columns: {r:?}");
}

#[test]
fn upright_columns_measure_ch_in_their_own_writing_mode() {
    // WPT `ch-units-vrl-003/004`: a `<col>`/`<colgroup>` takes the table's
    // writing mode, but its `ch` follows its own computed upright vertical
    // mode: the vertical advance of `0`, as an upright div's `5ch` height.
    for track in ["col", "colgroup"] {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html_vp(&format!("<!doctype html><style>*{{margin:0}}
            table{{font-size:20px;border-collapse:collapse;border:none}} td{{padding:0}}
            {track}{{writing-mode:vertical-rl;text-orientation:upright;width:5ch}}
            div{{font-size:20px;writing-mode:vertical-rl;text-orientation:upright;height:5ch;width:1px}}</style>
            <table><{track}><tbody><tr><td id=c>&nbsp;</td></tr></tbody></table><div id=d></div>"), 400.0, 300.0);
        let (cell, div) = (node(&doc, "c").layout.border_rect, node(&doc, "d").layout.border_rect);
        assert!(div.h > 60.0, "{div:?}");
        assert!((cell.w - div.h).abs() <= 1.0, "{track}: cell {cell:?} vs upright 5ch {div:?}");
    }
}

#[test]
fn horizontal_cells_of_a_vertical_table_text_align_in_their_row_width() {
    // WPT `table-cell-align-006` (`table.h`): a horizontal cell of a
    // vertical-lr table is as wide as its row, and its line aligns in it.
    for (align, expected) in [("left", 0.1), ("center", 0.5), ("right", 0.9)] {
        let (doc, ink) = dark_ink(&format!(
            "<style>*{{margin:0;padding:0}}body{{background:white;font:20px/20px sans-serif}}\
             table{{border-spacing:0;writing-mode:vertical-lr}}td{{padding:0;writing-mode:horizontal-tb}}\
             #w{{width:100px;height:20px}}</style>\
             <table><tr><td id=w></td><td id=c style='text-align:{align}'>■</td></tr></table>"), 200, 120);
        let cell = doc.get_bounding_client_rect(doc.get_element_by_id("c").unwrap()).unwrap();
        assert!((cell.w - 100.0).abs() < 0.5, "{cell:?}");
        let centre = (ink[0] + ink[1]) as f32 / 2.0;
        let relative = (centre - cell.x) / cell.w;
        assert!((relative - expected).abs() < 0.08, "{align}: ink centre at {relative} of {cell:?}");
    }
}

/// A vertical cell's fixed `height` is its inline size (the size its lines
/// wrap at) and stays while the rows are measured; the row is that tall and
/// the cell's width is its line count (WPT css-writing-modes
/// `line-box-direction-vrl-015`, `block-flow-direction-vrl-017`: a
/// `height: 7em` vertical-rl table-cell holding 19 lines of 20px Ahem is
/// 420x180 with 1em borders; Chrome 157 agrees).
#[test]
fn a_vertical_table_cell_keeps_its_fixed_inline_size_while_rows_are_measured() {
    for mode in ["vertical-rl", "vertical-lr"] {
        let doc = layout(&format!(r#"<div id=c style="display:table-cell;writing-mode:{mode};height:140px;
            border:20px solid blue;font:20px/1 monospace;width:auto">AAAAAAA AAAAAAA AAAAAAA</div>"#));
        let cell = node(&doc, "c").layout.border_rect;
        assert!((cell.h - 180.0).abs() < 0.5 && (cell.w - 100.0).abs() < 0.5,
            "{mode}: the cell is {}x{}, expected 100x180", cell.w, cell.h);
        // Block children stack along the column's width: the cell is their
        // sum (WPT `block-flow-direction-vrl-017`), and each child fills the
        // cell's inline size.
        let doc = layout(&format!(r#"<div id=c style="display:table-cell;writing-mode:{mode};height:140px;
            font:20px/1 monospace"><div id=a style="border-right:20px solid blue">A</div><div id=b>C</div></div>"#));
        let (cell, a, b) = (node(&doc, "c").layout.border_rect, node(&doc, "a").layout.border_rect,
            node(&doc, "b").layout.border_rect);
        assert!((cell.w - 60.0).abs() < 0.5 && (cell.h - 140.0).abs() < 0.5
            && (a.w - 40.0).abs() < 0.5 && (b.w - 20.0).abs() < 0.5 && (a.h - 140.0).abs() < 0.5
            && a.x >= cell.x - 0.01 && b.x >= cell.x - 0.01 && a.right() <= cell.right() + 0.01
            && b.right() <= cell.right() + 0.01,
            "{mode}: cell {cell:?}, children {a:?} {b:?}");
    }
}
