//! Flex, grid and table containers fragmented by a column or page flow
//! (css-break-3 §4–§5; css-grid-1 §12; css-flexbox-1 §12; css-tables-3
//! fragmentation). They go through the one fragmentation engine
//! (`layout::block` `flatten_split_box` / `flatten_split_container`):
//! breaks between rows and lines, and lanes of a row that fragment each on
//! their own (`ParallelFlow`). Expectations follow the WPT css-break
//! `flexbox/`, `grid/` and `table/` references.

/// Client rects (x, y, w, h) of each `#id`, rounded to 0.1px, in a page
/// with no body margin.
fn rects(html: &str, ids: &[&str]) -> Vec<Vec<(f32, f32, f32, f32)>> {
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(&format!("<!doctype html><body style=margin:0>{html}"), "", 800.0, 600.0);
    let round = |v: f32| (v * 10.0).round() / 10.0;
    ids.iter().map(|id| {
        let node = doc.get_element_by_id(id).unwrap();
        doc.get_client_rects(node).iter().map(|b| (round(b.x), round(b.y), round(b.w), round(b.h))).collect()
    }).collect()
}

const MULTICOL: &str = "columns:2;column-fill:auto;column-gap:0;width:200px;height:100px";

/// An empty sized grid container is empty space that breaks anywhere (WPT
/// css-break `grid/grid-container-fragmentation-001`).
#[test]
fn empty_grid_container_splits_over_the_columns() {
    let html = format!("<div style='{MULTICOL}'><div id=g style='display:grid;height:200px'></div></div>");
    assert_eq!(rects(&html, &["g"])[0], [(0.0, 0.0, 100.0, 100.0), (100.0, 0.0, 100.0, 100.0)]);
}

/// A grid row of monolithic items moves to the next column whole: the break
/// falls between rows (css-grid-1 §12, class A).
#[test]
fn grid_breaks_between_rows_of_monolithic_items() {
    let html = format!("<div style='{MULTICOL}'><div id=g style='display:grid;grid-template-columns:50px 50px'>\
        <div id=a style='height:60px;overflow:hidden'></div><div id=b style='height:60px;overflow:hidden'></div>\
        <div id=c style='height:60px;overflow:hidden'></div><div id=d style='height:60px;overflow:hidden'></div>\
        </div></div>");
    let got = rects(&html, &["a", "b", "c", "d", "g"]);
    assert_eq!(got[0], [(0.0, 0.0, 50.0, 60.0)]);
    assert_eq!(got[1], [(50.0, 0.0, 50.0, 60.0)]);
    assert_eq!(got[2], [(100.0, 0.0, 50.0, 60.0)]);
    assert_eq!(got[3], [(150.0, 0.0, 50.0, 60.0)]);
    assert_eq!(got[4], [(0.0, 0.0, 100.0, 100.0), (100.0, 0.0, 100.0, 60.0)]);
}

/// Items of a column flexbox break between each other like blocks.
#[test]
fn column_flex_items_break_between_items() {
    let html = format!("<div style='{MULTICOL}'><div style='display:flex;flex-direction:column'>\
        <div id=a style='height:60px;overflow:hidden;flex:none'></div>\
        <div id=b style='height:60px;overflow:hidden;flex:none'></div></div></div>");
    let got = rects(&html, &["a", "b"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 60.0)]);
    assert_eq!(got[1], [(100.0, 0.0, 100.0, 60.0)]);
}

/// The items of one flex line fragment each on their own, and the next line
/// follows the first one's end (WPT css-break
/// `flexbox/multi-line-row-flex-fragmentation-001`).
#[test]
fn multi_line_row_flex_items_fragment_in_parallel() {
    let html = "<div style='columns:5;column-fill:auto;column-gap:0;width:100px;height:100px'>\
        <div style='display:flex;flex-wrap:wrap;height:500px;width:20px'>\
        <div id=a style='width:10px;height:250px'></div><div id=b style='width:10px;height:250px'></div>\
        <div id=c style='width:10px;height:250px'></div><div id=d style='width:10px;height:250px'></div>\
        </div></div>";
    let got = rects(html, &["a", "b", "c", "d"]);
    assert_eq!(got[0], [(0.0, 0.0, 10.0, 100.0), (20.0, 0.0, 10.0, 100.0), (40.0, 0.0, 10.0, 50.0)]);
    assert_eq!(got[1], [(10.0, 0.0, 10.0, 100.0), (30.0, 0.0, 10.0, 100.0), (50.0, 0.0, 10.0, 50.0)]);
    assert_eq!(got[2], [(40.0, 50.0, 10.0, 50.0), (60.0, 0.0, 10.0, 100.0), (80.0, 0.0, 10.0, 100.0)]);
    assert_eq!(got[3], [(50.0, 50.0, 10.0, 50.0), (70.0, 0.0, 10.0, 100.0), (90.0, 0.0, 10.0, 100.0)]);
}

/// A grid item that is a paragraph breaks between its lines while its
/// neighbour in the row keeps its place (css-break-3 §4; css-grid-1 §12).
#[test]
fn grid_item_lines_break_beside_a_short_neighbour() {
    let lines: String = (0..5).map(|i| format!("<span id=l{i}>x</span><br>")).collect();
    let html = format!("<div style='{MULTICOL};height:60px'><div style='display:grid;\
        grid-template-columns:50px 50px;align-items:start;font:20px/20px monospace'>\
        <div id=a>{lines}</div><div id=b style='height:20px'></div></div></div>");
    let got = rects(&html, &["a", "b", "l3"]);
    assert_eq!(got[0], [(0.0, 0.0, 50.0, 60.0), (100.0, 0.0, 50.0, 40.0)]);
    assert_eq!(got[1], [(50.0, 0.0, 50.0, 20.0)]);
    // Line 3 heads the second column (its inline box overhangs the
    // 20px line by the font's half-leading).
    assert!(got[2][0].1.abs() <= 3.0 && got[2][0].0 >= 100.0, "{:?}", got[2]);
}

/// Splitting nested containers costs no layout pass per nesting level: the
/// flex passes of a nested chain inside a multicol grow by a bounded amount
/// per level, as they do outside one.
#[test]
fn nested_split_containers_do_not_relayout_per_level() {
    let passes = |depth: usize, columns: bool| {
        let mut page = String::from("<!doctype html><body style=margin:0><div style='");
        page.push_str(if columns { MULTICOL } else { "width:200px" });
        page.push_str("'>");
        for _ in 0..depth { page.push_str("<div style='display:flex;flex-direction:column'>"); }
        page.push_str("<div style='height:300px'></div>");
        for _ in 0..depth { page.push_str("</div>"); }
        page.push_str("</div>");
        let before = crate::layout::flex::flex_passes_for_test();
        let mut r = crate::Renderer::new();
        let _ = r.load_html_with_base(&page, "", 800.0, 600.0);
        crate::layout::flex::flex_passes_for_test() - before
    };
    let extra: Vec<usize> = (1..=4).map(|depth| passes(depth, true).saturating_sub(passes(depth, false))).collect();
    // The fragmentation work per level is constant, not doubling.
    for pair in extra.windows(3) {
        assert!(pair[2] - pair[1] <= pair[1] - pair[0] + 2, "multicol extra flex passes by depth: {extra:?}");
    }
}

/// A hundred nested split flex containers in a multicol lay out and paint
/// on a 2 MiB thread (lean recursive frames in `apply_split_placement_at`).
#[test]
fn deeply_nested_split_containers_fit_a_small_stack() {
    let ok = std::thread::Builder::new().stack_size(2 * 1024 * 1024).spawn(|| {
        let mut html = format!("<!doctype html><body style=margin:0><div style='{MULTICOL}'>");
        for _ in 0..100 { html.push_str("<div style='display:flex;flex-direction:column'>"); }
        html.push_str("<div style='height:300px'></div>");
        for _ in 0..100 { html.push_str("</div>"); }
        html.push_str("</div>");
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&html, 300.0);
        let mut pm = tiny_skia::Pixmap::new(300, 120).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        doc.root.node_id != 0
    }).unwrap().join();
    assert!(matches!(ok, Ok(true)), "overflowed or panicked");
}

const TABLE: &str = "<table id=t style='border-spacing:0;width:100%'>\
    <thead><tr><th id=h style='padding:0;height:20px;background:rgb(0,128,0)'></th></tr></thead>\
    <tbody><tr><td id=r1 style=padding:0><div style='height:40px;overflow:hidden'></div></td></tr>\
    <tr><td id=r2 style=padding:0><div style='height:40px;overflow:hidden'></div></td></tr>\
    <tr><td id=r3 style=padding:0><div style='height:40px;overflow:hidden'></div></td></tr></tbody></table>";

/// A table breaks between its rows and repeats its header at the top of the
/// next fragment (css-tables-3 fragmentation; CSS 2 §17.2).
#[test]
fn table_breaks_between_rows_and_repeats_its_header() {
    let html = format!("<div style='{MULTICOL}'>{TABLE}</div>");
    let got = rects(&html, &["r1", "r2", "r3", "t"]);
    assert_eq!(got[0], [(0.0, 20.0, 100.0, 40.0)]);
    assert_eq!(got[1], [(0.0, 60.0, 100.0, 40.0)]);
    assert_eq!(got[2], [(100.0, 20.0, 100.0, 40.0)]);
    assert_eq!(got[3], [(0.0, 0.0, 100.0, 100.0), (100.0, 0.0, 100.0, 60.0)]);
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base(&format!("<!doctype html><body style=margin:0>{html}"), "", 800.0, 600.0);
    let mut pm = tiny_skia::Pixmap::new(220, 120).unwrap();
    r.render(&mut doc, &mut pm, 1.0);
    let px = |x: u32, y: u32| { let p = pm.pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(px(50, 10), (0, 128, 0), "header in the first fragment");
    assert_eq!(px(150, 10), (0, 128, 0), "header repeated in the second fragment");
    assert_ne!(px(150, 70), (0, 128, 0));
}

/// The repeated header is paint only: a point over it hits no header cell
/// (hit testing reads layout geometry, which holds the header once).
#[test]
fn repeated_table_header_is_not_a_hit_target() {
    let html = format!("<!doctype html><body style=margin:0><div style='{MULTICOL}'>{TABLE}</div>");
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(&html, "", 800.0, 600.0);
    let header = doc.get_element_by_id("h").unwrap();
    assert_eq!(doc.element_from_point(50.0, 10.0), Some(header));
    assert_ne!(doc.element_from_point(150.0, 10.0), Some(header));
}

/// The repeated header adds no accessibility node.
#[cfg(feature = "accessibility")]
#[test]
fn repeated_table_header_adds_no_accessibility_node() {
    let html = format!("<!doctype html><body style=margin:0><div style='{MULTICOL}'>{TABLE}</div>");
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(&html, "", 800.0, 600.0);
    let tree = crate::accessibility::build_tree(&doc, 1.0);
    let headers = tree.nodes.iter().filter(|(_, n)| n.role() == accesskit::Role::ColumnHeader).count();
    assert_eq!(headers, 1);
}

/// The repeat paints in the table's own order: a positioned box of a later
/// row, which paints after the table's in-flow content, stays above it.
#[test]
fn repeated_table_header_paints_below_positioned_descendants_of_later_rows() {
    let table = TABLE.replace("<td id=r3 style=padding:0><div style='height:40px;overflow:hidden'></div>",
        "<td id=r3 style=padding:0><div style='height:40px;overflow:hidden'></div>\
         <div style='position:absolute;left:100px;top:0;width:100px;height:20px;background:rgb(0,0,255)'></div>");
    let html = format!("<!doctype html><body style=margin:0><div style='{MULTICOL};position:relative'>{table}</div>");
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base(&html, "", 800.0, 600.0);
    let mut pm = tiny_skia::Pixmap::new(220, 120).unwrap();
    r.render(&mut doc, &mut pm, 1.0);
    let p = pm.pixel(150, 10).unwrap();
    assert_eq!((p.red(), p.green(), p.blue()), (0, 0, 255));
}

/// A float no longer keeps its parent whole: the parent breaks between its
/// blocks and the float runs beside the flow from where it starts, moving
/// with it to the next column (CSS 2 §9.5; css-break-3 §4).
#[test]
fn float_in_a_split_block_moves_with_the_flow_beside_it() {
    let html = format!("<div style='{MULTICOL}'><div>\
        <div id=a style='height:80px;overflow:hidden'></div>\
        <div id=f style='float:left;width:50px;height:50px;overflow:hidden'></div>\
        <div id=b style='height:40px;overflow:hidden'></div></div></div>");
    let got = rects(&html, &["a", "f", "b"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 80.0)]);
    assert_eq!(got[1], [(100.0, 0.0, 50.0, 50.0)]);
    // `b` is a formatting-context root beside the float in both columns.
    assert_eq!(got[2], [(150.0, 0.0, 50.0, 40.0)]);
}

/// An item that cannot start in what is left of the column takes its whole
/// line along (Chrome; WPT css-break
/// `flexbox/single-line-row-flex-fragmentation-014`).
#[test]
fn unbreakable_item_moves_its_flex_line_to_the_next_column() {
    let html = format!("<div style='{MULTICOL}'><div style='height:20px'></div>\
        <div style='display:flex'><div id=a style='width:25px;height:100px'></div>\
        <div id=b style='width:25px;break-inside:avoid'></div></div></div>");
    let got = rects(&html, &["a", "b"]);
    assert_eq!(got[0], [(100.0, 0.0, 25.0, 100.0)]);
    assert_eq!(got[1], [(125.0, 0.0, 25.0, 100.0)]);
}

/// A forced break before a row's first content applies before the row
/// (css-break-3 §3.1; WPT css-break
/// `flexbox/multi-line-row-flex-fragmentation-025`).
#[test]
fn forced_break_inside_the_first_item_moves_the_row() {
    let html = format!("<div style='{MULTICOL}'><div style='height:50px'></div>\
        <div style='display:flex;flex-wrap:wrap'><div><div id=a style='height:50px;width:50px;\
        break-before:column'></div></div><div id=b style='height:50px;width:50px'></div></div></div>");
    let got = rects(&html, &["a", "b"]);
    assert_eq!(got[0], [(100.0, 0.0, 50.0, 50.0)]);
    assert_eq!(got[1], [(150.0, 0.0, 50.0, 50.0)]);
}

/// A column flex item whose content overflows it runs that overflow on in
/// parallel while the next item follows its box (css-break-3 §4.1; WPT
/// css-break `flexbox/single-line-column-flex-fragmentation-053`).
#[test]
fn overflowing_flex_item_content_runs_beside_the_next_item() {
    let html = format!("<div style='{MULTICOL}'><div style='display:flex;flex-direction:column'>\
        <div style='height:10px;flex:none'><div id=a style='height:50px;contain:size'></div>\
        <div id=b style='height:100px;contain:size'></div></div>\
        <div id=c style='height:40px;flex:none;overflow:hidden'></div></div></div>");
    let got = rects(&html, &["a", "b", "c"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 50.0)]);
    assert_eq!(got[1], [(100.0, 0.0, 100.0, 100.0)]);
    assert_eq!(got[2], [(0.0, 10.0, 100.0, 40.0)]);
}

/// A repeated footer keeps its space at the end of every fragment and
/// paints there; the last fragment holds the footer itself.
#[test]
fn table_footer_repeats_at_the_end_of_each_fragment() {
    let table = "<table style='border-spacing:0;width:100%'>\
        <tfoot><tr><td id=f style='padding:0;height:20px;background:rgb(0,128,0)'></td></tr></tfoot>\
        <tbody><tr><td id=r1 style=padding:0><div style='height:40px;overflow:hidden'></div></td></tr>\
        <tr><td id=r2 style=padding:0><div style='height:40px;overflow:hidden'></div></td></tr>\
        <tr><td id=r3 style=padding:0><div style='height:40px;overflow:hidden'></div></td></tr></tbody></table>";
    let got = rects(&format!("<div style='{MULTICOL}'>{table}</div>"), &["r2", "r3", "f"]);
    let html = format!("<!doctype html><body style=margin:0><div style='{MULTICOL}'>{table}</div>");
    assert_eq!(got[0], [(0.0, 40.0, 100.0, 40.0)]);
    assert_eq!(got[1], [(100.0, 0.0, 100.0, 40.0)]);
    assert_eq!(got[2], [(100.0, 40.0, 100.0, 20.0)]);
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base(&html, "", 800.0, 600.0);
    let mut pm = tiny_skia::Pixmap::new(220, 120).unwrap();
    r.render(&mut doc, &mut pm, 1.0);
    let px = |x: u32, y: u32| { let p = pm.pixel(x, y).unwrap(); (p.red(), p.green(), p.blue()) };
    assert_eq!(px(50, 90), (0, 128, 0), "footer repeated in the first fragment");
    assert_eq!(px(150, 50), (0, 128, 0), "footer in the last fragment");
}

/// A captioned table splits too: the caption is a block before the grid,
/// and the grid box is published per fragment.
#[test]
fn captioned_table_breaks_between_rows() {
    let html = format!("<div style='{MULTICOL}'><table id=t style='border-spacing:0;width:100%'>\
        <caption style='height:30px;padding:0'></caption>\
        <tr><td id=r1 style=padding:0><div style='height:40px;overflow:hidden'></div></td></tr>\
        <tr><td id=r2 style=padding:0><div style='height:40px;overflow:hidden'></div></td></tr>\
        <tr><td id=r3 style=padding:0><div style='height:40px;overflow:hidden'></div></td></tr></table></div>");
    let got = rects(&html, &["r1", "r2", "r3"]);
    assert_eq!(got[0], [(0.0, 30.0, 100.0, 40.0)]);
    assert_eq!(got[1], [(100.0, 0.0, 100.0, 40.0)]);
    assert_eq!(got[2], [(100.0, 40.0, 100.0, 40.0)]);
}

/// Track space above an end-aligned item breaks like empty space, so the
/// item starts in the next column (WPT css-break
/// `grid/grid-item-fragmentation-004`).
#[test]
fn empty_track_space_before_an_item_breaks_anywhere() {
    let html = format!("<div style='{MULTICOL}'><div style='display:grid;grid-template-rows:200px'>\
        <div id=a style='height:100px;align-self:end'></div></div></div>");
    assert_eq!(rects(&html, &["a"])[0], [(100.0, 0.0, 100.0, 100.0)]);
}

/// `break-before: avoid` on a cell keeps its row with the previous one
/// (css-break-3 §3.2; WPT css-break `table/break-avoidance-001`).
#[test]
fn break_before_avoid_on_a_cell_keeps_rows_together() {
    let html = format!("<div style='{MULTICOL}'><table style='border-spacing:0'>\
        <tr><td id=a style='padding:0;height:50px;width:50px;break-inside:avoid'></td></tr>\
        <tr><td id=b style='padding:0;height:50px;width:50px;break-inside:avoid'></td></tr>\
        <tr><td id=c style='padding:0;height:50px;width:50px;break-inside:avoid;break-before:avoid'></td></tr>\
        </table></div>");
    let got = rects(&html, &["a", "b", "c"]);
    assert_eq!(got[0], [(0.0, 0.0, 50.0, 50.0)]);
    assert_eq!(got[1], [(100.0, 0.0, 50.0, 50.0)]);
    assert_eq!(got[2], [(100.0, 50.0, 50.0, 50.0)]);
}

/// A table without rows whose height makes its grid tall splits that empty
/// grid over the columns (WPT css-break `table/specified-block-size-003`).
#[test]
fn rowless_table_grid_splits_like_empty_space() {
    let html = format!("<div style='{MULTICOL}'><table id=t style='height:300px;width:100%;border-spacing:0'>\
        <caption id=c style='height:100px;padding:0'></caption></table></div>");
    let got = rects(&html, &["c"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(&format!("<!doctype html><body style=margin:0>{html}"), "", 800.0, 600.0);
    let table = doc.get_node(doc.get_element_by_id("t").unwrap()).unwrap();
    // The grid box (as tall as table layout makes it) fills whole columns
    // after the caption's.
    let fragments = &table.layout.box_fragments;
    assert!(fragments.len() >= 2 && fragments.iter().all(|f| f.h == 100.0 && f.y == 0.0)
        && fragments[0].x == 100.0, "{fragments:?}");
}

/// A row gap at a break is truncated: the next line starts at the top of
/// the next column (css-align-3 §8.1; WPT css-break
/// `flexbox/multi-line-row-flex-fragmentation-084`).
#[test]
fn row_gap_at_a_break_is_truncated() {
    let html = format!("<div style='{MULTICOL}'><div style='display:flex;flex-wrap:wrap;row-gap:100px'>\
        <div id=a style='contain:size;width:100%;height:100px'></div>\
        <div id=b style='contain:size;width:100%;height:100px'></div></div></div>");
    let got = rects(&html, &["a", "b"]);
    assert_eq!(got[0], [(0.0, 0.0, 100.0, 100.0)]);
    assert_eq!(got[1], [(100.0, 0.0, 100.0, 100.0)]);
}

/// `break-before: avoid` on a grid item moves the break back to the
/// previous row when that keeps the two together, and is relaxed when no
/// earlier break exists in the column (css-break-3 §4.4; WPT css-break
/// `grid/grid-item-fragmentation-037`, `-038`).
#[test]
fn break_before_avoid_on_a_grid_item_falls_back_or_relaxes() {
    let item = "<div id=c style='break-before:avoid;line-height:0'>\
        <span style='display:inline-block;width:100%;height:60px'></span></div>";
    let html = format!("<div style='{MULTICOL}'><div style='display:grid'>\
        <div id=a style='height:50px'></div><div id=b style='height:40px'></div>{item}</div></div>");
    let got = rects(&html, &["b", "c"]);
    assert_eq!(got[0], [(100.0, 0.0, 100.0, 40.0)]);
    assert_eq!(got[1], [(100.0, 40.0, 100.0, 60.0)]);
    let html = format!("<div style='columns:4;column-fill:auto;column-gap:0;width:400px;height:100px'>\
        <div style='display:grid'><div style='height:150px'></div><div style='height:110px'></div>{item}</div></div>");
    assert_eq!(rects(&html, &["c"])[0], [(300.0, 0.0, 100.0, 60.0)]);
}
