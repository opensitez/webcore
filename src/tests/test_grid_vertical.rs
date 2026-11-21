//! Grid containers in vertical writing modes against Chrome 154: columns run
//! in the inline axis (top to bottom) and rows in the block axis (left to
//! right for `vertical-lr`, right to left for `vertical-rl`).

fn rects(html: &str, ids: &[&str]) -> Vec<(String, [f32; 4])> {
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 1280.0, 733.0);
    ids.iter().map(|id| {
        let b = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
        (id.to_string(), [b.x, b.y, b.w, b.h])
    }).collect()
}

/// css-grid-1 §3, §7.2: a vertical grid's template columns are physical
/// rows and its template rows physical columns; `justify-*` align along y,
/// `align-*` along x, `column-gap` separates the vertical tracks, and the
/// auto-placement cursor walks columns (inline axis) first.
#[test]
fn vertical_grid_columns_run_in_the_inline_axis() {
    let html = "<!doctype html><style>body{margin:0}.g{display:inline-grid;grid-template-columns:50px 70px;\
        grid-template-rows:30px 40px;column-gap:4px;row-gap:6px;vertical-align:top}</style>\
        <div class=g id=lr style='writing-mode:vertical-lr'><div id=a1></div>\
        <div id=a2 style='justify-self:end;height:10px'></div><div id=a3 style='align-self:center;width:10px'></div></div>\
        <div class=g id=sp style='writing-mode:vertical-lr;width:90px'><div id=p1></div><div id=p2></div><div id=p3></div>\
        <div id=p4 style='grid-column:1/3;justify-self:start;height:20px'></div></div>\
        <div class=g id=rl style='writing-mode:vertical-rl;justify-content:start;align-content:end;width:100px;height:150px'>\
        <div id=b1></div><div id=b2 style='justify-self:end;height:10px'></div>\
        <div id=b3 style='align-self:start;width:10px'></div><div id=b4 style='grid-row:1/3;grid-column:2'></div></div>";
    let chrome = [("lr", [0.0, 0.0, 76.0, 124.0]), ("a1", [0.0, 0.0, 30.0, 50.0]), ("a2", [0.0, 114.0, 30.0, 10.0]),
        ("a3", [51.0, 0.0, 10.0, 50.0]), ("sp", [76.0, 0.0, 90.0, 124.0]), ("p1", [76.0, 0.0, 30.0, 50.0]),
        ("p2", [76.0, 54.0, 30.0, 70.0]), ("p3", [112.0, 0.0, 40.0, 50.0]), ("p4", [158.0, 0.0, 8.0, 20.0]),
        ("rl", [166.0, 0.0, 100.0, 150.0]), ("b1", [228.0, 0.0, 30.0, 50.0]), ("b2", [182.0, 40.0, 40.0, 10.0]),
        ("b3", [166.0, 0.0, 10.0, 50.0]), ("b4", [182.0, 54.0, 76.0, 70.0])];
    let ids: Vec<&str> = chrome.iter().map(|(id, _)| *id).collect();
    for ((id, got), (_, want)) in rects(html, &ids).into_iter().zip(chrome) {
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.6), "{id}: {got:?} vs Chrome {want:?}");
    }
}

/// css-grid-1 §8.5: in column flow, step 2 places column-locked items and a
/// row-locked item (definite row, auto column) follows the auto-placement
/// cursor, moving to the next column when its row starts before the cursor
/// (Chrome 154).
#[test]
fn column_flow_row_locked_items_follow_the_cursor() {
    let html = "<!doctype html><style>body{margin:0}.g{display:inline-grid;grid-auto-flow:column;\
        grid-template-rows:50px 70px;grid-template-columns:30px 40px;vertical-align:top;gap:5px;width:200px}\
        .g>div{min-width:5px}</style>\
        <div class=g style='justify-content:start'><div id=a1></div><div id=a2></div><div id=a3></div><div id=a4 style='grid-row:1/3'></div></div>\
        <div class=g style='justify-content:start'><div id=c1 style='grid-row:2'></div><div id=c2></div><div id=c3 style='grid-row:2'></div>\
        <div id=c4 style='grid-row:1'></div><div id=c5 style='grid-column:2'></div></div>\
        <div class=g style='justify-content:start;grid-auto-flow:column dense'><div id=d1 style='grid-row:2'></div><div id=d2></div>\
        <div id=d3 style='grid-row:2'></div><div id=d4 style='grid-row:1'></div></div>";
    let chrome = [("a1", [0.0, 0.0, 30.0, 50.0]), ("a2", [0.0, 55.0, 30.0, 70.0]), ("a3", [35.0, 0.0, 40.0, 50.0]),
        ("a4", [80.0, 0.0, 5.0, 125.0]), ("c1", [200.0, 55.0, 30.0, 70.0]), ("c2", [235.0, 55.0, 40.0, 70.0]),
        ("c3", [280.0, 55.0, 5.0, 70.0]), ("c4", [290.0, 0.0, 5.0, 50.0]), ("c5", [235.0, 0.0, 40.0, 50.0]),
        ("d1", [400.0, 55.0, 30.0, 70.0]), ("d2", [400.0, 0.0, 30.0, 50.0]), ("d3", [435.0, 55.0, 40.0, 70.0]),
        ("d4", [435.0, 0.0, 40.0, 50.0])];
    let ids: Vec<&str> = chrome.iter().map(|(id, _)| *id).collect();
    for ((id, got), (_, want)) in rects(html, &ids).into_iter().zip(chrome) {
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.6), "{id}: {got:?} vs Chrome {want:?}");
    }
}

/// A vertical grid whose inline axis runs bottom to top (`direction: rtl`,
/// or `sideways-lr`) puts column 1 at the bottom; `start` is the bottom edge
/// while `left` stays line-left, the top (Chrome 154).
#[test]
fn bottom_to_top_vertical_grid_columns_start_at_the_bottom() {
    let html = "<!doctype html><style>body{margin:0}.g{display:inline-grid;grid-template-columns:50px 70px;\
        grid-template-rows:30px 40px;column-gap:4px;row-gap:6px;vertical-align:top;height:150px;direction:rtl}</style>\
        <div class=g id=g1 style='writing-mode:vertical-lr'><div id=a1></div>\
        <div id=a2 style='justify-self:start;height:10px;margin-top:3px'></div>\
        <div id=a3 style='justify-self:left;height:10px'></div><div id=a4 style='justify-self:right;height:10px'></div></div>\
        <div class=g id=g2 style='writing-mode:vertical-rl;justify-content:end'><div id=b1></div>\
        <div id=b2 style='justify-self:end;height:10px'></div><div id=b3></div></div>\
        <div class=g id=g3 style='writing-mode:sideways-lr;direction:ltr'><div id=c1></div>\
        <div id=c2 style='height:10px'></div><div id=c3></div></div>";
    let chrome = [("g1", [0.0, 0.0, 76.0, 150.0]), ("a1", [0.0, 100.0, 30.0, 50.0]), ("a2", [0.0, 86.0, 30.0, 10.0]),
        ("a3", [36.0, 100.0, 40.0, 10.0]), ("a4", [36.0, 86.0, 40.0, 10.0]), ("g2", [76.0, 0.0, 76.0, 150.0]),
        ("b1", [122.0, 74.0, 30.0, 50.0]), ("b2", [122.0, 0.0, 30.0, 10.0]), ("b3", [76.0, 74.0, 40.0, 50.0]),
        ("g3", [152.0, 0.0, 76.0, 150.0]), ("c1", [152.0, 100.0, 30.0, 50.0]), ("c2", [152.0, 86.0, 30.0, 10.0]),
        ("c3", [188.0, 100.0, 40.0, 50.0])];
    let ids: Vec<&str> = chrome.iter().map(|(id, _)| *id).collect();
    for ((id, got), (_, want)) in rects(html, &ids).into_iter().zip(chrome) {
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.6), "{id}: {got:?} vs Chrome {want:?}");
    }
}

/// css-align-3 §5.1: `self-start`/`self-end` use the item's own writing
/// mode and direction, so an orthogonal or opposite-direction item aligns to
/// the container's other edge (WPT `abspos/grid-abspos-staticpos-*-vertWM-002`,
/// `-rtl-002`). §4.2: an absolutely positioned item takes no part in
/// baseline alignment and `last baseline` falls back to `end` (WPT
/// `abspos/grid-abspos-staticpos-*-last-baseline-*`). Chrome 154 offsets.
#[test]
fn self_edges_follow_the_item_writing_mode_and_abspos_last_baseline_aligns_end() {
    let html = "<!doctype html><style>body{margin:0}.g{display:grid;position:relative;grid:10px 40px 10px / 10px 50px 10px;\
        width:70px;height:60px;float:left;margin-right:10px}.g>div{position:absolute;grid-area:2/2/3/3;width:20px;height:10px}</style>\
        <div class=g><div id=a style='align-self:last baseline;justify-self:last baseline'></div></div>\
        <div class=g style='direction:rtl'><div id=b style='justify-self:last baseline'></div></div>\
        <div class=g style='writing-mode:vertical-rl'><div id=c style='writing-mode:horizontal-tb;align-self:self-start'></div>\
        <div id=d style='writing-mode:horizontal-tb;align-self:self-end;justify-self:self-end'></div></div>\
        <div class=g style='direction:rtl;justify-items:self-start'><div id=e style='direction:ltr'></div>\
        <div id=f style='direction:ltr;position:static;width:auto;justify-self:self-end'></div></div>\
        <div class=g><div id=h style='position:static;writing-mode:vertical-rl;justify-self:self-start;width:10px;height:10px'></div>\
        <div id=i style='position:static;writing-mode:vertical-lr;direction:rtl;align-self:self-start;width:10px;height:10px'></div></div>";
    let chrome = [("a", [40.0, 40.0, 20.0, 10.0]), ("b", [90.0, 10.0, 20.0, 10.0]), ("c", [180.0, 10.0, 20.0, 10.0]),
        ("d", [200.0, 50.0, 20.0, 10.0]), ("e", [250.0, 10.0, 20.0, 10.0]), ("f", [300.0, 10.0, 0.0, 10.0]),
        ("h", [370.0, 10.0, 10.0, 10.0]), ("i", [330.0, 40.0, 10.0, 10.0])];
    let ids: Vec<&str> = chrome.iter().map(|(id, _)| *id).collect();
    for ((id, got), (_, want)) in rects(html, &ids).into_iter().zip(chrome) {
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.6), "{id}: {got:?} vs Chrome {want:?}");
    }
}

#[test]
fn vertical_rl_grid_block_size_grows_to_the_re_resolved_rows() {
    // WPT `grid-items-percentage-margins-vertical-rl-002`: the 50% margin
    // resolves against the 100px track only once the columns are sized, and
    // the grid's auto block size (its width) then holds both rows.
    let html = "<!doctype html><style>body{margin:0}.g{display:grid;grid-template-columns:minmax(auto,100px);\
        height:500px;justify-items:start;writing-mode:vertical-rl}.g>div{width:10px;height:10px}</style>\
        <div class=g id=g><div id=a style='margin-left:50%'></div><div id=b style='height:100%'></div></div>";
    let want = [("g", [0.0, 0.0, 70.0, 500.0]), ("a", [60.0, 0.0, 10.0, 10.0]), ("b", [0.0, 0.0, 10.0, 100.0])];
    let ids: Vec<&str> = want.iter().map(|(id, _)| *id).collect();
    for ((id, got), (_, want)) in rects(html, &ids).into_iter().zip(want) {
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.6), "{id}: {got:?} vs {want:?}");
    }
}

/// css-grid-2 §9: an orthogonal subgrid's axes match its parent's
/// physically, so a vertical subgrid's columns (its inline axis) adopt the
/// parent's rows and its rows the parent's columns; `vertical-rl` rows start
/// at the right and an inline axis running bottom to top (`direction: rtl`)
/// starts at the bottom (`layout::grid::physicalize_subgrids`; Chrome 154).
#[test]
fn orthogonal_subgrids_adopt_the_parent_tracks_physically() {
    let html = "<!doctype html><style>body{margin:0}.g{display:grid;grid-template-rows:10px 20px 30px;\
        grid-template-columns:40px 50px 60px;width:150px}\
        .s{display:grid;grid-row:1/4;grid-column:1/4;grid-template-columns:subgrid;grid-template-rows:subgrid}</style>\
        <div class=g><div class=s style='writing-mode:vertical-lr'>\
        <div id=a1 style='grid-area:1/1'></div><div id=b1 style='grid-area:2/3'></div></div></div>\
        <div class=g><div class=s style='writing-mode:vertical-rl'>\
        <div id=a2 style='grid-area:1/1'></div><div id=b2 style='grid-area:2/3'></div></div></div>\
        <div class=g><div class=s style='writing-mode:vertical-lr;direction:rtl'>\
        <div id=a3 style='grid-area:1/1'></div><div id=b3 style='grid-area:2/3'></div></div></div>";
    let chrome = [("a1", [0.0, 0.0, 40.0, 10.0]), ("b1", [40.0, 30.0, 50.0, 30.0]),
        ("a2", [90.0, 60.0, 60.0, 10.0]), ("b2", [40.0, 90.0, 50.0, 30.0]),
        ("a3", [0.0, 150.0, 40.0, 30.0]), ("b3", [40.0, 120.0, 50.0, 10.0])];
    let ids: Vec<&str> = chrome.iter().map(|(id, _)| *id).collect();
    for ((id, got), (_, want)) in rects(html, &ids).into_iter().zip(chrome) {
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.6), "{id}: {got:?} vs Chrome {want:?}");
    }
}

/// css-grid-2 §9: a `vertical-rl` subgrid's block axis runs right to left,
/// so its first row is the parent's last column, and its items size that
/// column with the gap difference as extra margin (WPT
/// `subgrid/grid-gap-007`; Chrome 154: the inline grid is 190px wide).
#[test]
fn vertical_rl_subgrid_items_size_the_reversed_parent_columns() {
    let html = "<!doctype html><style>body{margin:0}.g{display:inline-grid;grid:100px auto/100px auto;gap:20px;border:3px solid}</style>\
        <div class=g id=g><div style='writing-mode:vertical-rl;display:grid;grid:subgrid/subgrid;gap:100px;grid-area:span 2/span 2'>\
        <div style='writing-mode:horizontal-tb;display:grid;grid:subgrid/100px;gap:100px;grid-column:span 2'><i></i><i></i></div>\
        <div id=c style='grid-area:1/2;width:24px;height:32px'></div></div></div>";
    let chrome = [("g", [0.0, 0.0, 190.0, 198.0]), ("c", [163.0, 163.0, 24.0, 32.0])];
    let ids: Vec<&str> = chrome.iter().map(|(id, _)| *id).collect();
    for ((id, got), (_, want)) in rects(html, &ids).into_iter().zip(chrome) {
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.6), "{id}: {got:?} vs Chrome {want:?}");
    }
}

/// An upward inline axis (`vertical-lr` with `direction: rtl`) is laid out
/// top to bottom and mirrored; the items' physical top/bottom margins must
/// stay on their own sides. Chrome 154: #a (`margin-top: auto`, column 1 at
/// the bottom) at y 160, #b (`margin-bottom: auto`, column 2 at the top) at
/// y 0, #c (`justify-self: start`, i.e. the bottom of column 2) at y 60.
#[test]
fn upward_vertical_grid_keeps_physical_item_margins() {
    let html = r#"<!doctype html><style>body{margin:0}.g{display:grid;writing-mode:vertical-lr;direction:rtl;grid-template-columns:100px 100px;grid-template-rows:200px 200px;position:relative;width:400px;height:200px}
.i{width:20px;height:40px}</style>
<div class=g>
<div class=i id=a style="margin-top:auto;grid-column:1;grid-row:1"></div>
<div class=i id=b style="margin-bottom:auto;grid-column:2;grid-row:2"></div>
<div class=i id=c style="margin-top:10px;grid-column:2;grid-row:1;align-self:start;justify-self:start"></div>
<div class=i id=d style="position:absolute;top:5px;grid-column:1;grid-row:2"></div>
<div class=i id=e style="position:absolute;bottom:7px;grid-column:2;grid-row:2"></div>
</div>"#;
    // #d/#e: abspos areas run from the start line (1 at the bottom, 2 at
    // y 100) to the `auto` end, the top padding edge; `top: 5px` and
    // `bottom: 7px` stay physical (Chrome 154: y 5 and 53).
    let got = rects(html, &["a", "b", "c", "d", "e"]);
    for ((id, r), (x, y)) in got.iter().zip([(0.0, 160.0), (200.0, 0.0), (0.0, 60.0), (200.0, 5.0), (200.0, 53.0)]) {
        assert!((r[0] - x).abs() < 0.5 && (r[1] - y).abs() < 0.5, "#{id}: {r:?}, Chrome {x},{y}");
    }
}

/// A size-contained vertical grid keeps the vertical track directions:
/// columns run down the inline axis, rows across the block axis.
/// Chrome 154 geometry.
#[test]
fn size_contained_vertical_grids_keep_vertical_tracks() {
    let html = r#"<!doctype html><style>body{margin:0}.g{display:grid;writing-mode:vertical-lr;grid-template-columns:30px 50px;grid-template-rows:20px 40px;contain:size;width:100px;height:120px;vertical-align:top}</style>
<div class=g id=g><div id=a></div><div id=b></div><div id=c></div></div>"#;
    let chrome = [("g", [0.0, 0.0, 100.0, 120.0]), ("a", [0.0, 0.0, 20.0, 30.0]), ("b", [0.0, 30.0, 20.0, 50.0]),
        ("c", [20.0, 0.0, 40.0, 30.0])];
    let ids: Vec<&str> = chrome.iter().map(|(id, _)| *id).collect();
    for ((id, got), (_, want)) in rects(html, &ids).into_iter().zip(chrome) {
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.6), "{id}: {got:?} vs Chrome {want:?}");
    }
}

/// Absolutely positioned descendants (not grid items) of a vertical grid
/// take their grid areas from its transposed tracks, mirrored for an
/// upward inline axis; an `auto` end line is the padding edge
/// (css-grid-2 §9.1). Chrome 154 geometry.
#[test]
fn abspos_descendants_of_vertical_grids_use_their_grid_areas() {
    let html = r#"<!doctype html><style>body{margin:0}.g{position:relative;grid-template-columns:30px 50px;grid-template-rows:20px 40px;padding:5px;vertical-align:top;display:inline-grid}
.a{position:absolute;inset:0}</style>
<div class=g style="writing-mode:vertical-lr" id=g1><div><span><i class=a id=a style="grid-column:2;grid-row:1"></i></span></div></div>
<div class=g style="writing-mode:vertical-lr;direction:rtl" id=g2><div><span><i class=a id=b style="grid-column:1;grid-row:2"></i></span></div></div>
<div class=g style="writing-mode:vertical-rl" id=g3><div><span><i class=a id=c style="grid-column:2 / 3;grid-row:2"></i></span></div></div>"#;
    // Relative to each grid's border box (the inter-grid spaces differ by
    // font): grid, then descendant.
    let chrome = [("g1", "a", [5.0, 35.0, 65.0, 55.0]), ("g2", "b", [25.0, 0.0, 45.0, 85.0]),
        ("g3", "c", [0.0, 35.0, 45.0, 50.0])];
    for (grid, id, want) in chrome {
        let got = rects(html, &[grid, id]);
        let (g, r) = (got[0].1, got[1].1);
        assert!((g[2] - 70.0).abs() < 0.6 && (g[3] - 90.0).abs() < 0.6, "{grid}: {g:?}, Chrome 70x90");
        let rel = [r[0] - g[0], r[1] - g[1], r[2], r[3]];
        assert!(rel.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.6), "{id}: {rel:?} vs Chrome {want:?}");
    }
}

/// Sizes (width, height) of `ids`.
fn sizes(html: &str, ids: &[&str]) -> Vec<(String, [f32; 2])> {
    rects(html, ids).into_iter().map(|(id, r)| (id, [r[2], r[3]])).collect()
}

fn assert_sizes(html: &str, want: &[(&str, [f32; 2])]) {
    let ids: Vec<&str> = want.iter().map(|(id, _)| *id).collect();
    for ((id, got), (_, want)) in sizes(html, &ids).into_iter().zip(want) {
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.6), "{id}: {got:?} vs Chrome {want:?}");
    }
}

/// css-contain-3 §3.3: `contain: inline-size` (and `container-type:
/// inline-size`) on a vertical grid contains its physical height, also in
/// the transposed layout, while its width stays the block size of its
/// tracks; the vertical tracks still run in the inline axis. Chrome 154.
#[test]
fn inline_size_contained_vertical_grids_contain_their_height() {
    let html = r#"<!doctype html><style>body{margin:0}.g{display:grid;writing-mode:vertical-rl;contain:inline-size;float:left;margin:4px}
.i{width:30px;height:70px}</style>
<div class=g id=a><div class=i></div></div>
<div class=g id=b style="grid-template-columns:20px 40px"><div class=i></div><div class=i></div></div>
<div class=g id=c style="contain-intrinsic-height:50px"><div class=i></div></div>
<div class=g id=d style="contain:none;container-type:inline-size"><div class=i></div></div>
<div class=g id=e style="writing-mode:vertical-lr;grid-template-rows:25px 25px"><div class=i></div></div>
<div style="height:200px;writing-mode:vertical-rl;float:left"><div class=g id=f style="float:none;margin:0"><div class=i id=fi></div></div></div>"#;
    assert_sizes(html, &[("a", [30.0, 0.0]), ("b", [30.0, 60.0]), ("c", [30.0, 50.0]), ("d", [30.0, 0.0]),
        ("e", [50.0, 0.0]), ("f", [30.0, 200.0]), ("fi", [30.0, 70.0])]);
}

/// css-sizing-3 §3.2, css-grid-1 §12.5 and §12.7.1: `height: min-content`
/// on a vertical grid sizes its columns (physical rows) under a
/// min-content constraint: no track grows past its base size and flexible
/// tracks take a zero fraction. `max-content` grows them to their limits.
/// Chrome 154 (the first case is WPT `grid-container-sizing-constraints-001`).
#[test]
fn min_content_height_vertical_grids_size_columns_under_a_min_content_constraint() {
    let html = r#"<!doctype html><style>body{margin:0}.g{display:grid;writing-mode:vertical-lr;height:min-content;float:left;margin-right:4px}
.i{width:10px;height:30px}</style>
<div class=g id=a style="grid-template-columns:minmax(100px,200px);grid-template-rows:minmax(50px,100px)"></div>
<div class=g id=b style="grid-template-columns:minmax(20px,1fr) auto"><div class=i style="grid-column:2"></div></div>
<div class=g id=c style="grid-template-columns:2fr minmax(10px,80px)"><div class=i></div></div>
<div class=g id=d style="writing-mode:vertical-rl;grid-template-columns:fit-content(100px) 1fr;row-gap:5px;column-gap:7px"><div class=i></div></div>
<div class=g id=e style="grid-template-columns:minmax(10px,auto)"><div class=i></div></div>
<div class=g id=f style="grid-auto-columns:minmax(5px,90px);height:max-content"><div class=i></div></div>"#;
    assert_sizes(html, &[("a", [100.0, 100.0]), ("b", [10.0, 50.0]), ("c", [10.0, 40.0]), ("d", [10.0, 37.0]),
        ("e", [10.0, 10.0]), ("f", [10.0, 90.0])]);
}

/// css-sizing-3 §3.2: a vertical block with `height: min-content` takes its
/// children's min-content inline sizes, so a vertical grid child sizes its
/// columns under a min-content constraint; `max-content` takes their
/// maximum (WPT css-grid `grid-container-sizing-constraints-001`).
#[test]
fn min_content_vertical_blocks_size_grid_children_at_their_min_content() {
    // Floated grids in such a wrapper still take 200px (their shrink-to-fit
    // inline size ignores the min-content constraint); see the grid
    // vertical-modes row in cssgaps.
    let html = r#"<!doctype html><style>body{margin:0}.g{display:grid;grid-template-columns:minmax(100px,200px);grid-template-rows:minmax(50px,100px)}</style>
<div style="writing-mode:vertical-lr">
<div style="width:min-content;height:min-content" id=w><div class=g id=a></div></div>
<div style="width:max-content;height:max-content"><div class=g id=b style="grid-template-columns:minmax(50px,100px)"></div></div>
<div style="height:min-content" id=v><div style="min-height:100px;max-height:200px" id=c></div></div>
</div>"#;
    assert_sizes(html, &[("w", [100.0, 100.0]), ("a", [100.0, 100.0]), ("b", [100.0, 100.0]), ("c", [0.0, 100.0])]);
}

/// css-contain-2 §3.2: a size-contained grid sizes as if empty, its explicit
/// tracks still sized; `contain-intrinsic-*` replaces that size (WPT
/// css-contain `contain-size-grid-003`).
#[test]
fn size_contained_grids_keep_their_explicit_track_sizes() {
    let html = r#"<!doctype html><style>body{margin:0}.g{display:inline-grid;contain:size;vertical-align:top}</style>
<div class=g id=a style="grid:50px / 100px"><div style="width:300px;height:300px"></div></div>
<div class=g id=b style="grid:50px / 100px;contain-intrinsic-size:20px 30px"></div>
<div class=g id=c style="grid:20px 30px / 40px;gap:5px"></div>"#;
    assert_sizes(html, &[("a", [100.0, 50.0]), ("b", [20.0, 30.0]), ("c", [40.0, 55.0])]);
}
