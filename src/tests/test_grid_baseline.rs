//! Grid baselines (css-grid-1 §10.10, css-align-3 §9): the container's
//! baselines follow grid order and baseline-aligned items, and an item whose
//! size depends on an intrinsic track does not take part in baseline
//! alignment.

fn rects(html: &str, ids: &[&str]) -> Vec<[f32; 4]> {
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 800.0, 600.0);
    ids.iter().map(|id| {
        let b = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
        [b.x, b.y, b.w, b.h]
    }).collect()
}

/// The first item in grid order (row-major) supplies an inline grid's
/// baseline, not the first in document order; a baseline-aligned item in
/// the first row wins over it.
#[test]
fn inline_grid_baseline_follows_grid_order_and_baseline_items() {
    let r = rects("<body style='margin:0;font:16px/20px sans-serif'><div>before \
        <div style='display:inline-grid;grid-auto-rows:50px'>\
        <div style='grid-row:2'>second</div><div style='grid-row:1;align-self:end'><span id=a>first</span></div></div>\
        <span id=s>after</span></div>", &["a", "s"]);
    assert!((r[0][1] - r[1][1]).abs() < 1.0, "grid-order item supplies the baseline: {r:?}");

    let r = rects("<body style='margin:0;font:16px/20px sans-serif'><div>before \
        <div style='display:inline-grid;grid-auto-flow:column;grid-auto-rows:50px'>\
        <div style='align-self:end'>below</div><div style='align-self:baseline;margin-top:15px'><span id=b>base</span></div>\
        </div><span id=s>after</span></div>", &["b", "s"]);
    assert!((r[0][1] - r[1][1]).abs() < 1.0, "baseline-aligned item supplies the baseline: {r:?}");
}

/// A grid nested in a baseline-aligned flex line exports its grid-order
/// baseline too (not the first line in document order).
#[test]
fn nested_grid_exports_grid_order_baseline_to_flex() {
    let r = rects("<body style='margin:0;font:16px/20px sans-serif'>\
        <div style='display:flex;align-items:baseline'><div><span id=s>x</span></div>\
        <div style='display:grid;grid-template-rows:60px 60px'>\
        <div style='grid-row:2'>late</div><div style='grid-row:1;align-self:end'><span id=a>early</span></div></div></div>",
        &["a", "s"]);
    assert!((r[0][1] - r[1][1]).abs() < 1.0, "{r:?}");
}

/// css-grid-2 §11.5: a percentage-height item in an auto row has a cyclic
/// size; it does not participate, so its neighbour is not pushed down
/// (WPT `grid-align-baseline-005`).
#[test]
fn cyclic_percentage_item_does_not_baseline_align() {
    let r = rects("<body style='margin:0'><div id=g style='display:inline-grid;\
        grid-template:auto/50px 50px;align-items:baseline'>\
        <canvas id=c style='width:100%;height:100%'></canvas>\
        <div id=d style='height:100px'><br></div></div>", &["g", "c", "d"]);
    assert_eq!(r[2][1], r[0][1], "{r:?}");
    assert_eq!(r[1][1], r[0][1], "{r:?}");
    assert_eq!(r[0][3], 100.0, "{r:?}");
}

/// css-align-3 §9.2: `align-content: baseline` on an item keeps its
/// self-aligned box at the top of the area, moves its content down to the
/// shared baseline, and grows the box to hold it.
#[test]
fn content_baseline_item_shifts_its_content_not_its_box() {
    let r = rects("<body style='margin:0'><div id=g style='display:grid;grid-template-columns:auto auto;\
        align-items:start;line-height:1'>\
        <div id=a style='align-content:baseline'><span id=ta style='font-size:10px'>a</span></div>\
        <div id=b style='align-content:baseline'><span id=tb style='font-size:40px'>b</span></div></div>",
        &["g", "a", "ta", "b", "tb"]);
    let [g, a, ta, b, tb] = [r[0], r[1], r[2], r[3], r[4]];
    assert_eq!(a[1], g[1], "box stays at the area start: {r:?}");
    assert_eq!(b[1], g[1], "{r:?}");
    assert!(ta[1] - a[1] > 15.0, "small text moves down to the shared baseline: {r:?}");
    assert!(a[1] + a[3] >= ta[1] + ta[3] - 0.5, "box grows to hold it: {r:?}");
    let _ = tb;
}

/// css-grid-2 §12 (orthogonal flows): a vertical item of a horizontal grid
/// wraps its lines in the definite row it spans when it is measured too, so
/// its synthesized baseline is that row's bottom, not one unwrapped line's
/// (WPT `grid-column-axis-self-baseline-synthesized-001`).
#[test]
fn orthogonal_item_synthesizes_its_baseline_in_its_definite_row() {
    let span = "<span style='display:inline-block;width:16px;height:100px'></span> ";
    let r = rects(&format!("<body style='margin:0'><div id=g style='display:grid;width:300px;\
        grid:200px 100px/100px 200px;align-items:baseline;font:0/0 serif'>\
        <div id=v style='writing-mode:vertical-rl'>{span}{span}{span}</div>\
        <div id=h><span style='display:inline-block;width:40px;height:40px'></span></div></div>"),
        &["g", "v", "h"]);
    assert_eq!(r[1][3], 200.0, "the vertical item wraps in its row: {r:?}");
    assert!((r[2][1] - r[0][1] - 160.0).abs() < 1.0, "baseline at the row's bottom: {r:?}");
}

/// A vertical item's width is its block size: in a vertical grid (laid out
/// transposed) a non-stretched item keeps the width of its wrapped lines,
/// not of one unwrapped line (WPT `grid-column-axis-self-baseline-synthesized-002`).
#[test]
fn vertical_item_keeps_the_width_of_its_wrapped_lines() {
    let span = "<span style='display:inline-block;width:50px;height:150px'></span> ";
    let r = rects(&format!("<body style='margin:0'><div style='display:grid;writing-mode:vertical-lr;\
        grid:200px 100px/100px 200px;align-items:baseline;font:0/0 serif'>\
        <div style='grid-area:1/1'></div>\
        <div id=i style='grid-area:1/2;padding-left:25px'>{span}{span}</div></div>"), &["i"]);
    assert_eq!(r[0][2], 125.0, "two 50px lines plus padding: {r:?}");
}

/// css-align-3 §9.1: opposite block flows have opposite baseline-alignment
/// preferences, so a vertical-lr item's last baseline shares the group of a
/// vertical-rl item's first one, from the right (WPT `grid-justify-baseline-002`).
#[test]
fn last_baseline_of_vertical_lr_shares_first_baseline_of_vertical_rl() {
    let lines = |px: u32| format!("<span style='display:inline-block;width:{px}px;height:{px}px'></span><br>\
        <span style='display:inline-block;width:{px}px;height:{px}px'></span>");
    let r = rects(&format!("<body style='margin:0'><div id=g style='display:grid;width:200px;\
        justify-items:last baseline;font:0/0 serif'>\
        <div style='justify-self:baseline;writing-mode:vertical-rl;margin-right:20px;padding-right:20px'>{}</div>\
        <div id=b style='writing-mode:vertical-lr'>{}</div></div>", lines(20), lines(30)), &["g", "b"]);
    assert!((r[1][0] - r[0][0] - 105.0).abs() < 1.0, "{r:?}");
}

/// css-grid-2 §11.6: an inline grid's `1fr` column is content-sized, so a
/// percentage-width item in it does not take part in baseline alignment
/// (WPT `grid-self-baseline-not-applied-if-sizing-cyclic-dependency-001`).
#[test]
fn percentage_width_item_in_inline_grid_fr_column_does_not_align() {
    let r = rects("<body style='margin:0'><div id=g style='display:inline-grid;\
        grid-template:100px 100px/1fr;justify-items:baseline'>\
        <div id=a style='writing-mode:vertical-rl;width:50px'></div>\
        <div id=b style='writing-mode:vertical-rl;width:200%'></div></div>", &["g", "a", "b"]);
    assert_eq!(r[1][0], r[0][0], "{r:?}");
    assert_eq!(r[2][0], r[0][0], "{r:?}");
}

/// css-flexbox-1 §8.5: a vertical flex container's first baseline comes
/// from the startmost item in its own writing mode (the top one, even in
/// `row-reverse`), its last baseline from the endmost; a vertical-rl grid
/// aligns its items to them (WPT `grid-align-baseline-flex-002`).
#[test]
fn vertical_flex_item_baselines_follow_its_startmost_and_endmost_items() {
    let page = |align: &str, direction: &str| format!("<body style='margin:0'>\
        <div id=g style='display:grid;grid-auto-flow:column;writing-mode:vertical-rl;line-height:0;\
        font-size:20px;height:200px;padding:10px;border:3px solid;align-items:{align}'>\
        <div id=a><span style='display:inline-block;width:1em;height:1em'></span></div>\
        <div id=f style='display:flex;flex-direction:{direction};border:5px solid;padding:10px'>\
        <div style='font-size:10px'><span style='display:inline-block;width:1em;height:1em'></span></div>\
        <div style='font-size:30px'><span style='display:inline-block;width:1em;height:1em'></span></div>\
        </div></div>");
    for (align, direction, want) in [("first baseline", "row-reverse", 30.0), ("last baseline", "row-reverse", 40.0),
        ("last baseline", "row", 30.0), ("first baseline", "column", 50.0), ("last baseline", "column", 30.0)]
    {
        let r = rects(&page(align, direction), &["g", "a", "f"]);
        assert!((r[1][0] - r[0][0] - 3.0 - want).abs() < 1.0, "{align} {direction}: {r:?}");
        assert!((r[2][0] - r[0][0] - 3.0 - 10.0).abs() < 1.0, "{align} {direction}: {r:?}");
    }
}

/// css-grid-1 §10.10 in a vertical line: a vertical-rl inline grid exports
/// its baseline-aligned item's (synthesized, left-edge) baseline in x, so
/// it sits on the line's baseline (WPT `grid-container-baseline-001`).
#[test]
fn vertical_inline_grid_exports_its_baseline_in_x() {
    let r = rects("<body style='margin:0'><div id=w style='writing-mode:vertical-rl;text-orientation:sideways;\
        line-height:0'><div id=b style='display:inline-block;width:20px;height:10px'></div>\
        <div style='display:inline-grid;grid-auto-flow:column'>\
        <div style='width:150px;height:100px'></div>\
        <div id=i style='align-self:baseline;width:75px;height:50px'></div>\
        <div style='width:100px;height:75px'></div></div></div>", &["w", "b", "i"]);
    assert!((r[1][0] - r[0][0] - 75.0).abs() < 1.0, "{r:?}");
    assert!((r[2][0] - r[0][0] - 75.0).abs() < 1.0, "{r:?}");
}

/// A vertical subgrid is laid out transposed and exports x baselines; the
/// horizontal parent must not read them as y. An inline grid whose only
/// item is a vertical-lr row subgrid synthesizes its baseline from its
/// bottom wherever the subgrid's item sits (WPT `subgrid/repeat-auto-fill-006`).
#[test]
fn vertical_subgrid_x_baselines_do_not_leak_into_its_parent_line() {
    let grid = |id: &str, cols: &str| format!("<div id={id} style='display:inline-grid;grid-auto-columns:20px'>\
        <div style='display:grid;grid-column:2 / span 4;writing-mode:vertical-lr;grid-template-rows:subgrid {cols}'>\
        <i style='display:block;min-height:10px;grid-row:x -2 / x -1;writing-mode:horizontal-tb'></i></div></div>");
    let r = rects(&format!("<body style='margin:0;font:10px/1 monospace'>{}{}",
        grid("a", "[] [] [] [x]"), grid("b", "[] [x] [] []")), &["a", "b"]);
    assert!((r[0][1] - r[1][1]).abs() < 0.5, "{r:?}");
}

/// An orthogonal item's percentage height in an auto row behaves as auto:
/// the row is indefinite while rows are sized (WPT
/// `grid-item-percentage-sizes-003`).
#[test]
fn orthogonal_item_percentage_height_in_auto_row_stays_auto() {
    let r = rects("<body style='margin:0'><div style='display:inline-grid;width:10px;height:10px;\
        grid:1px auto 2px / 3px auto 4px;place-items:start'><div id=i style='grid-area:2/2;\
        writing-mode:vertical-rl;height:calc(2px + 100%);width:calc(2px + 100%)'>\
        <div style='width:30px;height:30px'></div></div></div>", &["i"]);
    assert!((r[0][3] - 32.0).abs() < 0.5, "{r:?}");
}

/// Row-axis baseline shims in `minmax(auto, <length>)` columns (css-grid-2
/// §12.5.1; Chrome 154): the second vertical item is shimmed 25px to share
/// the first one's central baseline, and a fixed max clamps only the
/// automatic minimum's content (20px of the 45px item), so the column is
/// 50px under `minmax(auto, 0px)` and `minmax(auto, 50px)`, 60px under
/// `minmax(auto, 60px)` and 70px (the full 45px plus the shim) from 70px up.
#[test]
fn vertical_item_shims_survive_a_fixed_column_maximum() {
    let html = |max: &str| format!("<!doctype html><style>body{{margin:0}}\
        .g{{display:grid;position:relative;font:20px/1 monospace;height:0;width:0;margin-bottom:125px;\
        grid-template-rows:50px 50px;justify-items:baseline;grid-template-columns:minmax(auto,{max})}}\
        .i1,.i2{{writing-mode:vertical-lr}}.i1{{padding-left:25px}}.i2{{padding-right:25px}}\
        .a{{position:absolute;inset:0;grid-column:1/2;grid-row:1/3}}</style>\
        <div class=g><div class=i1 id=i1>X</div><div class=i2 id=i2>X</div><div class=a id=a></div></div>");
    for (max, width) in [("0px", 50.0), ("50px", 50.0), ("60px", 60.0), ("100px", 70.0), ("auto", 70.0)] {
        let r = rects(&html(max), &["i1", "i2", "a"]);
        assert_eq!((r[0][0], r[0][2], r[1][0], r[1][2], r[2][2]), (0.0, 45.0, 25.0, 45.0, width),
            "minmax(auto, {max}): {r:?}");
    }
}

/// css-grid-2 §10.10: a nested grid's last baseline comes from its last
/// row's baseline-sharing group even when that group aligns first
/// baselines, and its first baseline from a last-baseline group in its
/// first row (WPT `alignment/grid-align-baseline-grid-001`, cases 2 and 3;
/// Chrome 154).
#[test]
fn nested_grid_baselines_take_the_edge_rows_sharing_group_of_either_kind() {
    let html = |outer: &str, inner: &str| format!("<!doctype html><style>body{{margin:0}}\
        .t{{display:grid;grid-auto-flow:column;position:relative;line-height:0;font-size:20px;inline-size:300px;\
        padding:10px;border:solid 3px;align-items:{outer}}}\
        .i{{display:grid;gap:10px;grid-template:50px 50px / 50px 50px 50px;border:solid 5px;padding:10px;\
        align-items:{inner}}}.i>div:first-child,.i>div:last-child{{align-self:start}}\
        span{{display:inline-block;width:1em;height:1em}}</style>\
        <div class=t><div id=a><span></span></div><div class=i id=b>\
        <div style='font-size:20px'><span></span></div><div style='font-size:10px'><span></span></div>\
        <div style='font-size:30px'><span></span></div><div style='font-size:15px'><span></span></div>\
        <div style='font-size:35px'><span></span></div><div style='font-size:25px'><span></span></div>\
        </div></div>");
    for (outer, inner, y) in [("first baseline", "first baseline", 35.0), ("last baseline", "first baseline", 100.0),
        ("first baseline", "last baseline", 55.0), ("last baseline", "last baseline", 115.0)]
    {
        let r = rects(&html(outer, inner), &["a", "b"]);
        assert_eq!((r[0][1] - 3.0, r[1][1] - 3.0), (y, 10.0), "{outer} / {inner}: {r:?}");
    }
}

/// In a vertical grid's inline axis a box without a baseline there is
/// synthesized at its centre, the central baseline being the grid's
/// (WPT `alignment/grid-justify-baseline-003`/`-004`, Chrome 154): the
/// `last baseline` group sits 40px up from the 120px column's end, and the
/// 10px vertical item centres on it.
#[test]
fn vertical_grid_synthesizes_inline_axis_baselines_at_the_centre() {
    for mode in ["vertical-lr", "vertical-rl"] {
        let html = format!("<!doctype html><style>body{{margin:0}}\
            #t{{display:grid;grid-template-columns:120px;justify-items:last baseline;width:200px;border:solid 3px;\
            position:relative;line-height:0;writing-mode:{mode}}}\
            span{{display:inline-block;width:1em;height:1em}}\
            #a{{margin-bottom:20px;padding-bottom:20px;font-size:20px;writing-mode:horizontal-tb}}\
            #b{{font-size:30px;writing-mode:horizontal-tb}}#c{{font-size:10px}}</style>\
            <div id=t><div id=a><span></span><br><span></span></div><div id=b><span></span><br><span></span></div>\
            <div id=c><span></span><br><span></span></div></div>");
        let r = rects(&html, &["a", "b", "c"]);
        assert_eq!((r[0][1] - 3.0, r[1][1] - 3.0, r[2][1] - 3.0), (40.0, 20.0, 75.0), "{mode}: {r:?}");
    }
}

/// css-position-3 §3.5.2: an absolutely positioned grid item with both
/// insets set is stretched between them only under `normal`/`stretch`;
/// `baseline` sizes it fit-content at the start inset and `last baseline`
/// at the end (the `grid-baseline-align-001` reference; Chrome 154).
#[test]
fn abspos_grid_items_with_both_insets_fit_their_content_unless_stretched() {
    let html = "<!doctype html><style>body{margin:0;font:20px/1 monospace}\
        .g{display:inline-grid;position:relative;width:80px;height:96px;border:solid 3px silver}\
        .g>div{position:absolute;right:0;top:24px;bottom:0;width:10px;border:black 10px;border-style:solid none}</style>\
        <div class=g id=ga><div id=a style='align-self:baseline'>&nbsp;</div></div>\
        <div class=g id=gb><div id=b style='align-self:last baseline'>&nbsp;</div></div>\
        <div class=g id=gc><div id=c style='align-self:start'>&nbsp;</div></div>\
        <div class=g id=gd><div id=d>&nbsp;</div></div>\
        <div class=g id=ge><div id=e style='align-self:center'>&nbsp;</div></div>";
    let r = rects(html, &["a", "b", "c", "d", "e", "ga", "gb", "gc", "gd", "ge"]);
    let top = |i: usize| r[i][1] - r[i + 5][1] - 3.0;
    assert_eq!((top(0), r[0][3]), (24.0, 40.0), "baseline: {r:?}");
    assert_eq!((top(1), r[1][3]), (56.0, 40.0), "last baseline: {r:?}");
    assert_eq!((top(2), r[2][3]), (24.0, 40.0), "start: {r:?}");
    assert_eq!((top(3), r[3][3]), (24.0, 72.0), "normal: {r:?}");
    assert_eq!((top(4), r[4][3]), (40.0, 40.0), "center: {r:?}");
}

/// css-flexbox-1 §8.5 in y: a horizontal flex container's first (last)
/// baseline comes from the startmost (endmost) item of its visually first
/// (last) line, in its own writing mode: `row-reverse` puts the last item
/// at the start, `column-reverse` the last item at the top, and `wrap`
/// stacks lines downward, `wrap-reverse` upward (WPT
/// `grid-align-baseline-flex-001`). The 20px item beside it moves so that
/// its baseline meets the container's.
#[test]
fn horizontal_flex_container_baselines_follow_the_edge_lines_startmost_and_endmost_items() {
    let page = |align: &str, inner: &str, sizes: &[u32]| format!("<body style='margin:0'>\
        <div id=g style='display:grid;grid-auto-flow:column;line-height:0;font-size:20px;width:200px;\
        padding:10px;border:3px solid;align-items:{align}'>\
        <div id=a><span style='display:inline-block;width:1em;height:1em'></span></div>\
        <div id=f style='display:flex;border:5px solid;padding:10px;{inner}'>{}</div></div>",
        sizes.iter().map(|size| format!("<div style='font-size:{size}px'>\
            <span style='display:inline-block;width:1em;height:1em'></span></div>")).collect::<String>());
    let two = [10, 30];
    let four = [20, 30, 10, 35];
    for (align, inner, sizes, want) in [
        ("first baseline", "", &two[..], 15.0), ("last baseline", "", &two[..], 35.0),
        ("first baseline", "flex-direction:row-reverse", &two[..], 35.0),
        ("last baseline", "flex-direction:row-reverse", &two[..], 15.0),
        ("last baseline", "flex-direction:column", &two[..], 45.0),
        ("first baseline", "flex-direction:column-reverse", &two[..], 35.0),
        ("last baseline", "flex-direction:column-reverse", &two[..], 45.0),
        ("last baseline", "flex-wrap:wrap;width:50px", &four[..], 70.0),
        ("first baseline", "flex-wrap:wrap-reverse;width:50px", &four[..], 15.0),
        ("last baseline", "flex-wrap:wrap-reverse;width:50px", &four[..], 70.0),
        ("last baseline", "flex-wrap:wrap;flex-direction:column;height:50px", &four[..], 50.0),
    ] {
        let r = rects(&page(align, inner, sizes), &["g", "a", "f"]);
        assert!((r[1][1] - r[0][1] - 3.0 - want).abs() < 0.5, "{align} {inner}: {r:?}");
        assert!((r[2][1] - r[0][1] - 3.0 - 10.0).abs() < 0.5, "{align} {inner}: {r:?}");
    }
}

/// css-align-3 §9.2 in x: a vertical item's `align-content: baseline` acts
/// in its block axis, so the three `vertical-lr` items of one column share
/// a group there; each one's content moves right by the group's shim and
/// its box grows to hold it (WPT `grid-item-content-baseline-001`). A
/// `vertical-rl` item aligns from the right and grows there.
#[test]
fn vertical_items_content_baselines_align_in_x() {
    let page = |mode: &str| format!("<body style='margin:0'>\
        <div id=g style='display:grid;grid-template-columns:auto;width:200px;line-height:0;border:3px solid;\
        justify-items:self-start;align-items:self-start'>\
        <div id=a style='writing-mode:{mode};font-size:20px;align-content:baseline'>\
        <span style='display:inline-block;width:1em;height:1em'></span></div>\
        <div id=b style='writing-mode:{mode};font-size:30px;align-content:baseline'>\
        <span style='display:inline-block;width:1em;height:1em'></span></div>\
        <div id=c style='writing-mode:{mode};font-size:10px;align-content:baseline'>\
        <span style='display:inline-block;width:1em;height:1em'></span></div></div>");
    // Central baselines at 10, 15 and 5 from the block-start edge: shims of
    // 5, 0 and 10.
    let r = rects(&page("vertical-lr"), &["g", "a", "b", "c"]);
    let widths: Vec<f32> = r[1..].iter().map(|rect| rect[2]).collect();
    assert_eq!(widths, vec![25.0, 30.0, 20.0], "vertical-lr: {r:?}");
    assert!(r[1..].iter().all(|rect| (rect[0] - r[0][0] - 3.0).abs() < 0.5), "vertical-lr start: {r:?}");
    let r = rects(&page("vertical-rl"), &["g", "a", "b", "c"]);
    let widths: Vec<f32> = r[1..].iter().map(|rect| rect[2]).collect();
    assert_eq!(widths, vec![25.0, 30.0, 20.0], "vertical-rl: {r:?}");
    // `self-start` is the right edge for a vertical-rl item: the boxes share it.
    assert!(r[1..].iter().all(|rect| (rect[0] + rect[2] - r[1][0] - r[1][2]).abs() < 0.5), "vertical-rl end: {r:?}");
}

/// css-align-3 §9.1: a scroll container item aligns on its content's
/// baseline in the initial scroll position, clamped to its border box (WPT
/// `grid-align-baseline-overflow-001`, Chrome 154): content pushed 200px
/// down puts the first baseline at the border-box bottom, content pulled
/// 200px up puts the last baseline at the border-box top, and an `overflow:
/// hidden` box still exports its last line's baseline.
#[test]
fn scroll_container_items_align_on_their_clamped_content_baselines() {
    let page = |align: &str, margin: i32| format!("<body style='margin:0'>\
        <div id=g style='display:grid;grid-auto-flow:column;line-height:0;font-size:20px;width:300px;\
        padding:10px;border:3px solid;align-items:{align}'>\
        <div id=a><span style='display:inline-block;width:1em;height:1em'></span><br>\
        <span style='display:inline-block;width:1em;height:1em'></span></div>\
        <div id=f style='overflow:hidden;width:100px;height:80px;margin:10px;border:5px solid;padding:10px;\
        font-size:30px'><div style='margin-top:{margin}px'>\
        <span style='display:inline-block;width:1em;height:1em'></span><br>\
        <span style='display:inline-block;width:1em;height:1em'></span></div></div></div>");
    for (align, margin, a, f) in [("first baseline", 0, 45.0, 20.0), ("last baseline", 0, 55.0, 20.0),
        ("first baseline", -200, 10.0, 30.0), ("last baseline", -200, 10.0, 50.0),
        ("first baseline", 200, 110.0, 20.0), ("last baseline", 200, 90.0, 20.0)]
    {
        let r = rects(&page(align, margin), &["g", "a", "f"]);
        assert!((r[1][1] - r[0][1] - 3.0 - a).abs() < 0.5 && (r[2][1] - r[0][1] - 3.0 - f).abs() < 0.5,
            "{align} margin {margin}: {r:?}");
    }
}

/// HTML §15.3.13: a fieldset's rendered legend is its first `<legend>`
/// child wherever it comes, so a trailing one still sits in the border and
/// the fieldset's last baseline is its content's last line (WPT
/// `grid-align-baseline-fieldset-001`): the 30px item's last baseline meets
/// it 40px down.
#[test]
fn fieldset_last_baseline_skips_a_trailing_rendered_legend() {
    let html = "<body style='margin:0'><div id=g style='display:grid;width:min-content;grid-auto-flow:column;\
        line-height:0;align-items:last baseline'><div id=a style='font-size:30px'>\
        <span style='display:inline-block;width:1em;height:1em'></span></div>\
        <fieldset id=f style='padding:10px;border:solid 10px;margin:0;font-size:20px'>\
        <span style='display:inline-block;width:1em;height:1em'></span><br>\
        <span style='display:inline-block;width:1em;height:1em'></span>\
        <legend><span style='display:inline-block;width:1em;height:1em'></span></legend></fieldset></div>";
    let r = rects(html, &["g", "a", "f"]);
    assert!((r[1][1] - r[0][1] - 40.0).abs() < 0.5 && (r[2][1] - r[0][1]).abs() < 0.5, "{r:?}");
}

/// css-align-3 §9.1, CSS 2.1 §17.5.3: a table item aligns on its first or
/// last row's baseline, not its caption's; a row without baseline-aligned
/// cells takes the lowest cell's content-box bottom (WPT
/// `grid-align-baseline-table-001`, Chrome 154: 50px rows of empty
/// bordered cells have their baselines 40px down).
#[test]
fn table_items_align_on_their_first_and_last_row_baselines() {
    let page = |align: &str, rows: &str| format!("<body style='margin:0'><div id=g style='display:grid;\
        grid-auto-flow:column;justify-items:start;line-height:0;font-size:20px;align-items:{align}'>\
        <div id=a><span style='display:inline-block;width:1em;height:1em'></span></div>\
        <table id=t style='border-spacing:0;font-size:20px;line-height:0'>{rows}</table></div>");
    let cells = "<td style='padding:5px;border:solid 10px'></td><td style='padding:5px;border:solid 5px'></td>\
        <td style='padding:5px;border:solid 20px'></td>";
    let empty = format!("<tr>{cells}</tr><tr>{cells}</tr>");
    let span = "<span style='display:inline-block;width:1em;height:1em'></span>";
    let captioned = format!("<caption style='margin:10px;height:20px'>top</caption>\
        <tr style='vertical-align:baseline'><td style='padding:5px;font-size:10px'>{span}<br>{span}</td>\
        <td style='padding:5px'>{span}<br>{span}</td></tr>\
        <tr style='vertical-align:baseline'><td style='padding:5px'>{span}<br>{span}</td>\
        <td style='padding:5px;font-size:10px'>{span}<br>{span}</td></tr>");
    for (align, rows, want) in [("first baseline", &empty, 20.0), ("last baseline", &empty, 70.0),
        ("first baseline", &captioned, 45.0), ("last baseline", &captioned, 95.0)]
    {
        let r = rects(&page(align, rows), &["g", "a", "t"]);
        assert!((r[1][1] - r[0][1] - want).abs() < 0.5 && (r[2][1] - r[0][1]).abs() < 0.5, "{align}: {r:?}");
    }
}

/// css-grid-2 §10.10: an item shares the baseline group of its start row
/// (first baseline) or end row (last baseline), so a `last baseline` item
/// spanning both rows does not give the grid's first baseline; the first
/// item in grid order does, synthesized from its border-box bottom (WPT
/// `grid-baseline-004`, third container: the grid whose first-row item is
/// 50px tall sits 40px below the one whose first item spans 90px).
#[test]
fn spanning_last_baseline_item_is_not_in_the_first_rows_group() {
    let html = "<body style='margin:0;line-height:0'><div style='font-size:10px'>\
        <div id=a style='display:inline-grid;grid-template-columns:50px 50px;grid-template-rows:50px 50px;vertical-align:baseline'>\
        <div style='grid-area:1/1'></div>\
        <div style='grid-column:1/3;grid-row:1;margin:15px 0'></div>\
        <div style='grid-row:1/3;grid-column:1;margin:10px 10px 10px 0;border:solid;border-width:10px 0 5px;\
        padding:20px 0 10px;align-self:last baseline'></div></div>\
        <div id=b style='display:inline-grid;grid-template-columns:50px 50px;grid-template-rows:50px 50px;vertical-align:baseline'>\
        <div style='grid-row:1/3;grid-column:1;margin:10px 10px 10px 0'></div>\
        <div style='grid-area:1/1'></div>\
        <div style='grid-column:1/3;grid-row:1;margin:15px 0'></div></div></div>";
    let r = rects(html, &["a", "b"]);
    assert!((r[0][1] - r[1][1] - 40.0).abs() < 0.5, "{r:?}");
}

/// Probe (ignored): lays out each file in `WC_GRID_DUMP` (`:`-separated)
/// at 800x600 with Ahem, like `probe_wpt_reftests`, and prints every box's
/// border rect with its exported baselines: `layout.baseline`, the grid /
/// flex / table `grid_baselines`, and the first and last baselines a grid
/// item search would find.
#[test]
#[ignore]
fn probe_grid_baseline_dump() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    for path in std::env::var("WC_GRID_DUMP").unwrap_or_default().split(':').filter(|p| !p.is_empty()) {
        let path = std::path::Path::new(path);
        let mut html = std::fs::read_to_string(path).unwrap().replace("<![CDATA[", "").replace("]]>", "");
        let root = format!("file://{}/", wpt.display());
        for (from, to) in [("href=\"/", "href=\""), ("src=\"/", "src=\"")] {
            html = html.replace(from, &format!("{to}{root}"));
        }
        let mut fonts = webcanvas::fonts::new_font_system();
        let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
        let mut renderer = crate::Renderer::from_font_system(fonts);
        let base = format!("file://{}/", path.parent().unwrap().display());
        let mut doc = renderer.load_html_with_base(&html, &base, 800.0, 600.0);
        for _ in 0..200 {
            let fonts = renderer.layout_engine().poll_pending_fonts_budgeted(64, std::time::Duration::from_millis(20));
            if fonts { crate::frame::mark_font_layout_dirty(&mut doc.root); }
            let changed = doc.poll_pending_images() | fonts;
            if changed { renderer.layout_engine().layout(&mut doc, 800.0); }
            if !changed && !renderer.layout_engine().has_pending_fonts() { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        eprintln!("FILE {}", path.display());
        fn dump(node: &crate::types::WebCore, depth: usize) {
            if node.is_text_node() { return; }
            let r = node.layout.border_rect;
            let label = match (node.attributes.get("id"), node.attributes.get("class")) {
                (Some(id), _) => format!("#{id}"),
                (None, Some(class)) => format!(".{class}"),
                _ => String::new(),
            };
            let first = crate::layout::flex::first_baseline_offset(node).map(|o| o + node.layout.margin_rect.y);
            let last = crate::layout::block::find_last_in_flow_baseline(node);
            let exported = node.layout.rare_geometry.as_ref().and_then(|rare| rare.grid_baselines);
            let lines = node.layout.line_cache.iter().filter(|line| line.height > 0.0)
                .map(|line| line.y + line.ascent).collect::<Vec<_>>();
            eprintln!("{:indent$}{}{} {:?} [{:.1},{:.1} {:.1}x{:.1}] base={:.1} first={:?} last={:?} exported={:?} lines={:?}",
                "", node.tag, label, node.used_display(), r.x, r.y, r.w, r.h, node.layout.baseline, first, last,
                exported, lines, indent = depth * 2);
            for child in &node.children { dump(child, depth + 1); }
        }
        dump(&doc.root, 0);
    }
}

/// css-grid-1 §10.10, css-align-3 §9.1: a grid whose first-row item has no
/// baseline synthesizes one from that item's border-box bottom, and that
/// is the grid's baseline for every search, so an inline-block holding
/// such a grid sits on the item's bottom edge like one holding a flex
/// container (WPT `grid-baseline-002`: a grid with padding, one with a
/// border and one with margins all align on their items; Chrome 154).
#[test]
fn an_inline_block_sits_on_its_grids_synthesized_baseline() {
    let html = "<body style='margin:0;font:20px/1 monospace'><div>x\
        <div id=f style='display:inline-block;border:11px solid'><div style='display:flex;padding:13px'>\
        <div style='width:50px;height:50px'></div></div></div>\
        <div id=g style='display:inline-block;border:11px solid'><div style='display:grid;padding:13px'>\
        <div style='width:50px;height:50px'></div></div></div>\
        <div id=h style='display:inline-block;margin:8px 0'><div style='display:grid;border:11px solid'>\
        <div style='width:50px;height:50px'></div></div></div>\
        <div id=i style='display:inline-block;padding:13px 0'><div style='display:grid;margin:8px 0;border:11px solid'>\
        <div style='width:50px;height:50px'></div></div></div></div>";
    let r = rects(html, &["f", "g", "h", "i"]);
    // Item bottoms: 11 + 13 + 50 = 74 below the flex box's top.
    let line = r[0][1] + 74.0;
    assert!((r[1][1] + 74.0 - line).abs() < 0.5, "{r:?}");
    assert!((r[2][1] + 61.0 - line).abs() < 0.5, "{r:?}");
    assert!((r[3][1] + 13.0 + 8.0 + 61.0 - line).abs() < 0.5, "{r:?}");
}

/// HTML §15.3.11: `td, th { vertical-align: inherit }` lets a `tr`'s
/// `middle` reach its cells, while `display: table-cell` boxes in anonymous
/// rows keep their own `vertical-align` (`baseline`, not inherited) whatever
/// the table sets (Chrome 154: glyph tops 0/0, 60/60, 145/145).
#[test]
fn cells_in_anonymous_rows_inherit_the_tables_vertical_align() {
    let r = rects("<style>body{margin:0}.t{display:table;font:10px/1 Ahem}.c{display:table-cell}</style>\
        <div class=t><div class=c style='height:60px'><span id=a>X</span></div><div class=c><span id=b>X</span></div></div>\
        <div class=t style='vertical-align:middle'><div class=c style='height:60px'><span id=c>X</span></div>\
        <div class=c><span id=d>X</span></div></div>\
        <table style='font:10px/1 Ahem;border-spacing:0'><tr><td style='height:60px;padding:0'><span id=e>X</span></td>\
        <td style='padding:0'><span id=f>X</span></td></tr></table>", &["a", "b", "c", "d", "e", "f"]);
    assert_eq!(r[1][1], r[0][1], "anonymous row: baseline, {r:?}");
    assert_eq!(r[3][1], r[2][1], "anonymous row under a `middle` table: still baseline, {r:?}");
    assert_eq!(r[5][1], r[4][1], "`tr`: both cells middle, {r:?}");
    assert!((r[4][1] - 145.0).abs() <= 2.5, "`tr {{ vertical-align: middle }}` centres a cell's line, {r:?}");
}

/// css-align-3 §9.1 in the row axis of a vertical-rl grid: a scroll
/// container's baseline is clamped to its border box, a fieldset's skips
/// its rendered legend and a table's skips its captions (WPT
/// `grid-align-baseline-overflow-002`, `-fieldset-002`, `-table-002`;
/// Chrome 154 offsets).
#[test]
fn vertical_grids_read_nested_container_baselines_in_the_row_axis() {
    let target = "display:grid;grid-auto-flow:column;position:relative;line-height:0;font-size:20px;\
        inline-size:300px;padding:10px;border:solid 3px;writing-mode:vertical-rl;";
    let inner = "overflow:hidden;inline-size:100px;block-size:80px;margin:10px;border:solid 5px;padding:10px;font-size:30px;";
    let span = "<span style='display:inline-block;width:1em;height:1em'></span>";
    let r = rects(&format!("<style>body{{margin:0}}</style>\
        <div id=t1 style='{target}align-items:first baseline'><div id=a>{span}<br>{span}</div>\
        <div style='{inner}'><div style='margin-block-start:-200px'>{span}<br>{span}</div></div></div>\
        <div id=t2 style='{target}align-items:last baseline'><div id=b>{span}<br>{span}</div>\
        <div style='{inner}'><div style='margin-block-start:-200px'>{span}<br>{span}</div></div></div>\
        <div id=t3 style='{target}align-items:first baseline'><div id=c>{span}<br>{span}</div>\
        <div style='{inner}'><div style='margin-block-start:200px'>{span}<br>{span}</div></div></div>"),
        &["t1", "a", "t2", "b", "t3", "c"]);
    assert_eq!(r[1][0] - r[0][0] - 3.0, 100.0, "pushed out past the start edge: {r:?}");
    assert_eq!(r[3][0] - r[2][0] - 3.0, 120.0, "last baseline, pushed out past the start edge: {r:?}");
    assert_eq!(r[5][0] - r[4][0] - 3.0, 10.0, "pushed out past the end edge: {r:?}");

    let target = "display:grid;grid-auto-flow:column;width:min-content;position:relative;line-height:0;writing-mode:vertical-rl;";
    let fieldset = "padding:10px;border:solid 10px;margin:0;font-size:20px;";
    let r = rects(&format!("<style>body{{margin:0}}.target > div{{font-size:30px}}</style>\
        <div id=t1 class=target style='{target}align-items:first baseline'><div id=a>{span}</div>\
        <fieldset style='{fieldset}'><legend>{span}</legend>{span}<br>{span}</fieldset></div>\
        <div id=t2 class=target style='{target}align-items:last baseline'><div id=b>{span}</div>\
        <fieldset style='{fieldset}'>{span}<br>{span}<legend>{span}</legend></fieldset></div>"),
        &["t1", "a", "t2", "b"]);
    // WPT `grid-align-baseline-fieldset-002`: 35 and 15 (HTML §15.3.13: the
    // rendered legend is not part of the content whose lines give the
    // baselines; the grid's row is the fieldset's 90px block size).
    assert_eq!(r[1][0] - r[0][0], 35.0, "fieldset first baseline: {r:?}");
    assert_eq!(r[3][0] - r[2][0], 15.0, "fieldset last baseline: {r:?}");

    let target = "display:grid;grid-auto-flow:column;justify-items:start;position:relative;writing-mode:vertical-rl;";
    let table = "<table style='border-spacing:0'><caption style='margin:10px;block-size:20px'>top</caption>\
        <tr style='vertical-align:baseline'><td style='font-size:10px'>{s}<br>{s}</td><td>{s}<br>{s}</td></tr>\
        <tr style='vertical-align:baseline'><td>{s}<br>{s}</td><td style='font-size:10px'>{s}<br>{s}</td></tr>\
        <caption style='caption-side:bottom;margin:10px;block-size:20px'>bottom</caption></table>";
    let table = table.replace("{s}", span);
    let r = rects(&format!("<style>body{{margin:0}}.target > div,.target td{{font-size:20px;line-height:0}}\
        .target td{{padding:5px;min-width:5px;min-height:5px}}</style>\
        <div id=t1 class=target style='{target}align-items:first baseline'><div id=a>{span}</div>{table}</div>\
        <div id=t2 class=target style='{target}align-items:last baseline'><div id=b>{span}</div>{table}</div>"),
        &["t1", "a", "t2", "b"]);
    assert_eq!(r[1][0] - r[0][0], 115.0, "table first baseline: {r:?}");
    assert_eq!(r[3][0] - r[2][0], 65.0, "table last baseline: {r:?}");
}

/// css-grid-2 §9.4: items of a subgrid nested in a subgrid gain both
/// subgrids' edges (margins, borders, paddings in edge tracks, half the gap
/// difference inside) when their baselines are shared with the outer grid's
/// rows (WPT `subgrid/subgrid-baseline-005`).
#[test]
fn nested_subgrid_items_share_baselines_with_both_subgrids_edges() {
    let item = "inline-size:40px;box-sizing:border-box;border:solid 5px;line-height:0;margin-block:3px 5px;";
    let span = "<span style='width:20px;height:20px;box-sizing:border-box;border:solid 5px;display:inline-block'></span>";
    let lines = format!("{span}<br>{span}");
    let r = rects(&format!("<body style='margin:0'><div id=g style='position:relative;display:grid;\
        grid-template:150px 150px 150px / 100px 100px 100px 100px'>\
        <div style='display:grid;gap:10px;grid-column:1 / span 2;grid-row:1 / span 3;grid-template:subgrid / subgrid;\
        margin-block:5px 10px;border:solid 5px;padding-block:10px 20px'>\
        <div style='display:grid;gap:20px;grid-column:1 / span 2;grid-row:1 / span 2;grid-template:subgrid / subgrid;\
        margin-block:3px 7px;border:solid 5px;padding-block:5px 10px'>\
        <div id=a style='{item}align-self:baseline'>{lines}</div>\
        <div id=b style='{item}align-self:last baseline'>{lines}</div>\
        <div id=c style='{item}align-self:baseline'>{lines}</div>\
        <div id=d style='{item}align-self:last baseline'>{lines}</div>\
        </div></div></div>"), &["g", "a", "b", "c", "d"]);
    let ys: Vec<f32> = r[1..].iter().map(|b| b[1] - r[0][1]).collect();
    assert_eq!(ys, [36.0, 85.0, 163.0, 218.0], "{r:?}");
}

/// css-grid-2 §11.4 (self-baseline cyclic exclusion) applies to an
/// orthogonal item only when its inline size (the grid's row axis)
/// depends on the track: a `width: 25px; height: 100%` vertical item in an
/// auto column keeps its own implicit column and takes part in row-axis
/// baseline alignment (WPT
/// `grid-self-baseline-not-applied-if-sizing-cyclic-dependency-001`).
#[test]
fn orthogonal_fixed_width_items_keep_their_implicit_column() {
    let r = rects("<body style='margin:0'><div id=g style='position:relative;display:inline-grid;\
        justify-items:baseline;grid-template-rows:100px 100px;text-orientation:sideways;line-height:1'>\
        <div id=a style='grid-column:1;grid-row:1;writing-mode:vertical-rl;width:50px'></div>\
        <div id=b style='grid-column:1;grid-row:2;writing-mode:vertical-rl;width:200%'></div>\
        <div id=c style='grid-column:auto;grid-row:1 / span 2;height:100%;writing-mode:vertical-rl;width:25px'></div>\
        </div>", &["g", "a", "b", "c"]);
    let rel: Vec<[f32; 4]> = r[1..].iter().map(|b| [b[0] - r[0][0], b[1] - r[0][1], b[2], b[3]]).collect();
    assert_eq!(rel, [[0.0, 0.0, 50.0, 100.0], [0.0, 100.0, 100.0, 100.0], [50.0, 0.0, 25.0, 200.0]], "{r:?}");
    assert_eq!(r[0][2], 75.0, "two columns: {r:?}");
}

/// css-grid-1 §10.6: only a baseline synthesized from a size that depends
/// on a content-sized track is cyclic. A `height: 50%` item with a line box
/// in a `minmax(0px, 1fr)` row of an inline grid still aligns (WPT
/// `grid-self-baseline-not-applied-if-sizing-cyclic-dependency-003`; the
/// empty `height: 200%` items of `-001` keep their fallback; Chrome 154).
#[test]
fn percentage_height_items_with_a_line_box_still_baseline_align() {
    let span = "<span style='display:inline-block;width:30px;height:24px'></span>";
    let r = rects(&format!("<body style='margin:0'><div id=g style='position:relative;display:inline-grid;\
        align-items:baseline;grid:minmax(0px, 1fr) / 30px 50px;line-height:0'>\
        <div id=a style='height:50%'>{span}</div>\
        <div id=b style='height:80px'></div>\
        </div>"), &["g", "a", "b"]);
    let rel: Vec<[f32; 2]> = r[1..].iter().map(|b| [b[1] - r[0][1], b[3]]).collect();
    assert_eq!(rel, [[56.0, 40.0], [0.0, 80.0]], "{r:?}");
}

/// css-grid-1 §12.1 step 3 re-resolves the columns against the rows that
/// sized the auto-height container, percentage rows still `auto`: a `50%`
/// row lays out at half the grid's 400px, yet the image item's `auto`
/// column keeps the 800px it has at 400px (Chrome 154: item 800x200).
#[test]
fn percentage_rows_do_not_shrink_re_resolved_columns() {
    let r = rects("<body style='margin:0'><div id=g style='display:grid;width:1000px;\
        grid-template-columns:auto 1fr;grid-template-rows:50%'><div id=a>\
        <div style='height:100%'><img style='display:block;height:100%;width:auto' width=800 height=400></div>\
        </div><div></div></div>", &["g", "a"]);
    assert_eq!([r[0][3], r[1][2], r[1][3]], [400.0, 800.0, 200.0], "{r:?}");
}

/// css-grid-2 §12.5: baseline shims are part of the contributions that size
/// a flexible row of an indefinite grid: an 80px ascent plus a 6px descent
/// make a `minmax(0px, 1fr)` row 86px (WPT
/// `grid-self-baseline-not-applied-if-sizing-cyclic-dependency-003`).
#[test]
fn shims_size_flexible_rows_of_indefinite_grids() {
    let span = "<span style='display:inline-block;width:30px;height:24px'></span><div style='height:6px'></div>";
    let r = rects(&format!("<body style='margin:0'><div id=g style='position:relative;display:inline-grid;\
        align-items:baseline;grid:minmax(0px, 1fr) / 30px 50px;line-height:0'>\
        <div id=a>{span}</div>\
        <div id=b style='height:80px'></div>\
        </div>"), &["g", "a", "b"]);
    assert_eq!([r[0][3], r[1][1] - r[0][1]], [86.0, 56.0], "{r:?}");
}

/// css-grid-2 §12.5 before §12.7: column baseline shims size the columns
/// before `auto` tracks stretch, so a shrink-to-fit grid's shim growth is
/// not also spread over every auto column as free space. Two vertical-lr
/// items shimmed 30px apart make column 1 80px; the stretched item in
/// column 2 keeps its 50px max-content (Chrome 154: g 130, c 80/50, where
/// the old order gave c 65px; WPT `grid-self-baseline-two-dimensional`).
#[test]
fn column_shims_size_auto_columns_before_they_stretch() {
    let block = "<span style='display:inline-block;width:20px;height:20px'></span>";
    let r = rects(&format!("<body style='margin:0'><div id=g style='position:relative;display:inline-grid;\
        justify-items:baseline;text-orientation:sideways;line-height:1;grid-template-rows:40px 40px'>\
        <div id=a style='grid-column:1;grid-row:1;writing-mode:vertical-lr;padding-left:30px;font-size:0'>{block}</div>\
        <div id=b style='grid-column:1;grid-row:2;writing-mode:vertical-lr;padding-right:30px;font-size:0'>{block}</div>\
        <div id=c style='grid-column:2;grid-row:1;justify-self:stretch'><div style='width:50px;height:10px'></div></div>\
        </div>"), &["g", "a", "b", "c"]);
    let rel: Vec<[f32; 3]> = r[1..].iter().map(|b| [b[0] - r[0][0], b[1] - r[0][1], b[2]]).collect();
    assert_eq!(rel, [[0.0, 0.0, 50.0], [30.0, 40.0, 50.0], [80.0, 0.0, 50.0]], "{r:?}");
    assert_eq!(r[0][2], 130.0, "{r:?}");
}

/// css-grid-2 §12.5 for a column-axis self-baseline orthogonal item in
/// intrinsic rows: its row contributions and its synthesized baseline while
/// the rows are sized come from its min-content inline size (30px here);
/// it then lays out in the sized row and its group aligns again. Chrome
/// 154: a `max-content` row is 75px (the neighbour's 50px baseline plus its
/// 25px padding) and the vertical item 75px tall, pushing the neighbour 25px
/// down; in a 200px grid the auto rows stretch to 125px/75px and the item is
/// 125px (WPT `grid-self-baseline-not-applied-if-sizing-cyclic-dependency-002`).
#[test]
fn orthogonal_baseline_items_contribute_their_min_content_to_intrinsic_rows() {
    let spans = "<span></span> <span></span> <span></span> <span></span> <span></span> <span></span>";
    let r = rects(&format!("<body style='margin:0'><style>.g{{position:relative;display:inline-grid;\
        grid-template-columns:100px 100px;align-items:baseline;vertical-align:top}}\
        .v{{writing-mode:vertical-lr;font-size:0}}.v span{{display:inline-block;width:20px;height:30px}}\
        .h{{line-height:0}}.h span{{display:inline-block;width:20px;height:50px}}</style>\
        <div class=g id=g1 style='grid-template-rows:max-content'><div class=h id=b1 style='padding-bottom:25px'><span></span></div>\
        <div class=v id=a1>{spans}</div></div>\
        <div class=g id=g2 style='height:200px;grid-template-rows:auto auto'><div class=h id=b2 style='padding-bottom:25px'><span></span></div>\
        <div class=v id=a2>{spans}</div><div id=c2 style='grid-column:1/3;height:25px'></div></div>"),
        &["g1", "b1", "a1", "g2", "b2", "a2", "c2"]);
    let rel = |i: usize, g: usize| [r[i][1] - r[g][1], r[i][3]];
    assert_eq!(r[0][3], 75.0, "{r:?}");
    assert_eq!([rel(1, 0), rel(2, 0)], [[25.0, 75.0], [0.0, 75.0]], "{r:?}");
    assert_eq!([rel(4, 3), rel(5, 3), rel(6, 3)], [[75.0, 75.0], [0.0, 125.0], [125.0, 25.0]], "{r:?}");
}

/// css-grid-2 §12.5 in the row axis: a column shim adds to a fitted item's
/// contributions (min-content and max-content plus the shim), not to the
/// width it lays out at, so a wrapped item shimmed 35px fills a 175px auto
/// column of a 200px grid and overflows it rather than growing it past the
/// grid; a `min-content` column is the item's min-content plus the shim
/// (Chrome 154: b1 35/175 with c1 at 175; b2 35/65 with c2 at 65; WPT
/// `grid-self-baseline-not-applied-if-sizing-cyclic-dependency-002`).
#[test]
fn column_shims_add_to_fitted_items_contributions() {
    let spans = "<span></span> <span></span> <span></span> <span></span> <span></span> <span></span>";
    let grid = |id: &str, n: &str, columns: &str| format!("<div class=g id={id} style='{columns}'>\
        <div class=v id=a{n} style='grid-row:1;grid-column:1'><span></span></div>\
        <div class=h id=b{n} style='grid-row:2;grid-column:1'>{spans}</div>\
        <div id=c{n} style='grid-row:1/3;grid-column:2;width:25px'></div></div>");
    let r = rects(&format!("<body style='margin:0'><style>.g{{position:relative;display:grid;\
        grid-template-rows:100px 100px;justify-items:baseline;width:200px;text-orientation:sideways}}\
        .v{{writing-mode:vertical-lr;font-size:0;padding-left:35px}}.v span{{display:inline-block;width:20px;height:20px}}\
        .h{{font-size:0;line-height:0}}.h span{{display:inline-block;width:30px;height:20px}}</style>{}{}",
        grid("g1", "1", ""), grid("g2", "2", "grid-template-columns:min-content")),
        &["g1", "b1", "c1", "g2", "b2", "c2"]);
    let rel = |i: usize, g: usize| [r[i][0] - r[g][0], r[i][2]];
    assert_eq!([rel(1, 0), rel(2, 0)], [[35.0, 175.0], [175.0, 25.0]], "{r:?}");
    assert_eq!([rel(4, 3), rel(5, 3)], [[35.0, 65.0], [65.0, 25.0]], "{r:?}");
}

/// css-grid-2 §9 in the row axis: a column subgrid's `justify-self:
/// baseline` item shares its parent column's baseline-sharing group, its
/// subgrid's start edge (margin, border, padding) included, so an empty
/// item of the parent aligns its synthesized baseline (its left edge) with
/// the subgrid item's central one (Chrome 154: 20px subgrid edge + 10px to
/// the line's centre puts the outer item at x 30; WPT `subgrid/subgrid-
/// baseline-009`).
#[test]
fn column_subgrid_items_share_the_parents_row_axis_baseline_groups() {
    let r = rects("<body style='margin:0'><div style='display:grid;grid-template-columns:auto auto;width:300px'>\
        <div style='display:grid;grid-column:1;grid-row:1;grid-template-columns:subgrid;margin-left:7px;\
        border-left:3px solid;padding-left:10px'>\
        <div id=a style='writing-mode:vertical-lr;justify-self:baseline'>\
        <span style='display:inline-block;width:20px;height:20px'></span></div></div>\
        <div id=b style='grid-column:1;grid-row:2;writing-mode:vertical-lr;justify-self:baseline;width:10px;height:10px'></div>\
        <div style='grid-column:2;grid-row:1;width:50px;height:10px'></div></div>", &["a", "b"]);
    assert_eq!(r[0][0], 20.0, "{r:?}");
    assert_eq!(r[1][0], 30.0, "{r:?}");
}

/// The same through a nested column subgrid: each level adds its own edge
/// and half its gap difference (Chrome 154: the outer item at the nested
/// item's x + 10).
#[test]
fn nested_column_subgrid_items_share_the_outer_row_axis_baseline_groups() {
    let r = rects("<body style='margin:0'><div style='display:grid;grid-template-columns:auto auto;width:300px'>\
        <div style='display:grid;grid-column:1/3;grid-row:1;grid-template-columns:subgrid;padding-left:10px;column-gap:20px'>\
        <div style='display:grid;grid-column:2;grid-template-columns:subgrid;border-left:5px solid;margin-left:4px'>\
        <div id=a style='writing-mode:vertical-lr;justify-self:baseline'>\
        <span style='display:inline-block;width:20px;height:20px'></span></div></div></div>\
        <div id=b style='grid-column:2;grid-row:2;writing-mode:vertical-lr;justify-self:baseline;width:10px;height:10px'></div>\
        <div style='grid-column:1;grid-row:2;width:40px;height:10px'></div></div>", &["a", "b"]);
    assert!((r[1][0] - (r[0][0] + 10.0)).abs() < 0.6, "{r:?}");
}

/// css-grid-1 §8.5 in a transposed `vertical-rl` subgrid: its row flow is
/// column flow once transposed, so an auto item after one placed in the
/// last subgridded column wraps into the next row, which opens an implicit
/// physical column to the left. In an `auto` parent column the subgrid's
/// intrinsic width counts that column too (`subgridded_row_count`; Chrome
/// 154: 50px; WPT `subgrid/subgrid-baseline-002`).
#[test]
fn vertical_subgrid_auto_items_wrap_into_a_new_row() {
    let r = rects("<body style='margin:0'><div style='display:grid;grid-template:20px 20px / auto;place-content:start'>\
        <div id=s style='display:grid;grid-row:1/span 2;grid-template:auto / subgrid;writing-mode:vertical-rl;\
        align-items:start'>\
        <div id=a style='grid-column:2;writing-mode:horizontal-tb;width:30px;height:10px'></div>\
        <div id=b style='writing-mode:horizontal-tb;width:20px;height:10px'></div></div></div>", &["s", "a", "b"]);
    assert_eq!(r[0][2], 50.0, "{r:?}");
    assert_eq!(r[1], [20.0, 20.0, 30.0, 10.0], "{r:?}");
    assert_eq!(r[2], [0.0, 0.0, 20.0, 10.0], "{r:?}");
}

/// A vertical grid's baselines in x, its block axis, are central, so an
/// empty vertical item synthesizes its baseline at its centre, not its left
/// edge (Chrome 154: the 30px box centres on the line's baseline at x 85;
/// WPT `subgrid/subgrid-baseline-006`/`-008`).
#[test]
fn empty_vertical_items_of_vertical_grids_synthesize_central_baselines() {
    let r = rects("<body style='margin:0'><div style='writing-mode:vertical-rl;display:grid;\
        grid-template:100px / 50px 50px;width:100px'>\
        <div id=a style='align-self:baseline;line-height:0'><span style='display:inline-block;width:20px;height:20px'>\
        </span></div><div id=b style='align-self:baseline;width:30px;height:30px'></div></div>", &["a", "b"]);
    assert_eq!(r[0][0], 75.0, "{r:?}");
    assert_eq!(r[1][0], 70.0, "{r:?}");
}

/// A horizontal text input grid item aligns on its centred text line, as it
/// does inline (`control_baseline_y`): with the same 16px/1 font as its
/// neighbour, its text sits 8px below its border-box top (1px border, 7px
/// half the free space), so the neighbour moves down 8px. A vertical one has
/// no such baseline in y and synthesizes it from its border-box bottom, like
/// an empty box (Chrome 154; WPT css-align `baseline-rules/grid-item-input-type-text`).
#[test]
fn input_grid_items_align_on_their_text_line_unless_vertical() {
    let input = "-webkit-appearance:none;box-sizing:content-box;border:1px solid;padding:0;font:16px/1 serif";
    let grid = "display:grid;grid-template-columns:auto auto auto;align-items:baseline;width:max-content;font:16px/1 serif";
    let r = rects(&format!("<body style='margin:0'>\
        <div style='{grid}'><div id=a>X</div><input id=i value=9 style='{input};width:40px;height:30px'></div>\
        <div style='{grid}'><div id=b>X</div>\
        <input id=j value=9 style='{input};writing-mode:vertical-lr;width:30px;height:40px'>\
        <div id=e style='width:10px;height:42px'></div></div>"), &["a", "i", "b", "j", "e"]);
    assert_eq!((r[0][1], r[1][1]), (8.0, 0.0), "{r:?}");
    assert_eq!(r[3][1], r[4][1], "{r:?}");
}

/// `last baseline` too: a text input grid or flex item's last baseline is
/// its text line, not its border-box bottom (Chrome 154: next to three
/// 16px/1 lines it sits 24px down; `control_last_baseline`).
#[test]
fn input_items_last_baseline_is_their_text_line() {
    let input = "-webkit-appearance:none;box-sizing:content-box;border:1px solid;padding:0;font:16px/1 serif;\
        width:40px;height:30px";
    for container in ["display:grid;grid-template-columns:auto auto;width:max-content", "display:flex"] {
        let r = rects(&format!("<body style='margin:0'><div style='{container};align-items:last baseline;\
            font:16px/1 serif'><div id=a>X<br>Y<br>Z</div><input id=i value=9 style='{input}'></div>"),
            &["a", "i"]);
        assert_eq!((r[0][1], r[1][1]), (0.0, 24.0), "{container}: {r:?}");
    }
}
