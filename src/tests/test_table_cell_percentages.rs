//! Percentage heights inside table cells, abspos table sizing, column track
//! merging with mixed calc() widths and cell `max-width` (WPT css-tables
//! round 2026-10-29). Expected values are Chrome 154's.

fn rects(html: &str, ids: &[&str]) -> Vec<(f32, f32)> {
    let html = format!("<!doctype html><style>body{{margin:0;font:16px/18px monospace}}</style>{html}");
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(&html, "", 800.0, 600.0);
    ids.iter().map(|id| {
        let rect = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
        (rect.w, rect.h)
    }).collect()
}

fn heights(html: &str, ids: &[&str]) -> Vec<f32> {
    rects(html, ids).into_iter().map(|(_, h)| h).collect()
}

/// A replaced child of a cell with a fixed height resolves its percentage
/// height against that height, in a stretched row too
/// (WPT `percent-height-replaced-in-percent-cell-002..004`).
#[test]
fn replaced_children_of_fixed_height_cells_resolve_against_the_cell_height() {
    let tall = "<div style='display:table-cell'><div style='height:150px'></div></div>";
    assert_eq!(heights(&format!("<div style='display:table'><div style='display:table-cell;height:50px'>\
        <canvas id=a width=1 height=1 style='height:100%'></canvas></div>{tall}</div>"), &["a"]), [50.0]);
    // The resolved max-height transfers through the natural ratio.
    assert_eq!(rects("<div style='display:table-cell;height:100px;line-height:0'>\
        <canvas id=b width=200 height=200 style='max-height:100%'></canvas></div>", &["b"]), [(100.0, 100.0)]);
    assert_eq!(heights("<div style='display:table'><div style='display:table-cell;height:50px'><span>\
        <canvas id=c width=1 height=1 style='display:block;height:200%'></canvas></span></div>\
        <div style='display:table-cell'><div style='height:100px'></div></div></div>", &["c"]), [100.0]);
    // Behind an auto-height block the percentage is cyclic: natural size.
    assert_eq!(heights("<div style='display:table'><div style='display:table-cell;height:50px'><div>\
        <canvas id=d width=1 height=1 style='height:100%;display:block'></canvas></div></div></div>", &["d"]), [1.0]);
}

/// A cell is laid out again against its final height only when the row
/// stretched it or it has a fixed height; otherwise percentages behaved as
/// `auto` (WPT `percent-height-table-cell-child`).
#[test]
fn cells_resolve_child_percentages_only_when_stretched_or_fixed() {
    let child = "style='width:100px;height:50%'><div style='height:100px'></div></div>";
    assert_eq!(heights(&format!("<table style='height:100%'><td><div id=a {child}</td></table>"), &["a"]), [100.0]);
    assert_eq!(heights(&format!("<table style='height:104px'><td><div id=b {child}</td></table>"), &["b"]), [100.0]);
    assert_eq!(heights(&format!("<table style='height:100%'><td><div id=c {child}</td>\
        <td><div style='height:150px'></div></td></table>"), &["c"]), [75.0]);
    assert_eq!(heights(&format!("<table><td style='height:100px'><div id=d {child}</td></table>"), &["d"]), [50.0]);
}

/// A scrollable child with a percentage height is compressible: it adds
/// nothing to the measured cell when the table has a height
/// (WPT `percentage-sizing-of-table-cell-007`).
#[test]
fn percentage_scrollers_in_cells_are_compressible() {
    let scroller = |id: &str, extra: &str| format!("<div id={id} style='width:100px;height:100%;overflow:auto;{extra}'>\
        <div style='height:200px'></div></div>");
    assert_eq!(heights(&format!("<table style='height:100%'><td>{}</td></table>", scroller("a", "min-height:100px")),
        &["a"]), [100.0]);
    assert_eq!(heights(&format!("<table style='height:100%'><td>{}</td></table>", scroller("b", "")), &["b"]), [0.0]);
    assert_eq!(heights(&format!("<table><td>{}</td></table>", scroller("c", "")), &["c"]), [200.0]);
    assert_eq!(heights(&format!("<table><td style='height:50px'>{}</td></table>", scroller("d", "")), &["d"]), [50.0]);
    assert_eq!(heights(&format!("<table style='height:100%'><td>{}</td><td><div style='height:70px'></div></td></table>",
        scroller("e", "min-height:30px")), &["e"]), [70.0]);
    // `overflow: hidden` is not compressed (Chrome 154).
    assert_eq!(heights("<table style='height:100%'><td><div id=f style='width:100px;height:100%;overflow:hidden'>\
        <div style='height:200px'></div></div></td></table>", &["f"]), [200.0]);
}

/// Negative insets never give an abspos table more room than its containing
/// block (WPT `absolute-tables-008..011`).
#[test]
fn abspos_table_available_width_is_capped_by_the_containing_block() {
    let table = "border-spacing:0;position:absolute;font:20px/20px monospace";
    let cells = "<td style='padding:0'>X X X X X X X X X</td>";
    assert_eq!(rects(&format!("<div style='position:relative;width:100px;height:100px;margin-left:100px'>\
        <table id=a style='{table};left:-100px'>{cells}</table></div>"), &["a"])[0].0, 100.0);
    assert_eq!(rects(&format!("<div style='position:relative;width:100px;height:100px;margin-left:-100px'>\
        <table id=b style='{table};right:-100px'>{cells}</table></div>"), &["b"])[0].0, 100.0);
}

/// Columns covered only by a `<col>` whose width mixes a length and a
/// percentage merge like auto ones (WPT `col-definite-size-001`).
#[test]
fn mixed_calc_col_widths_do_not_keep_empty_columns() {
    let html = "<table id=a border=1 cellspacing=10><colgroup><col style='width:calc(100px + 1%)'>\
        <col style='width:calc(100px + 1%)'><col style='width:calc(100px + 1%)'></colgroup>\
        <tr><td id=c>1</td></tr></table>";
    let r = rects(html, &["a", "c"]);
    // One column: border + spacing + cell + spacing + border.
    assert_eq!(r[0].0, 1.0 + 10.0 + r[1].0 + 10.0 + 1.0);
}

/// A cell's fixed `max-width` caps its min-content contribution too
/// (WPT `baseline-empty-cell-001`'s reference).
#[test]
fn cell_max_width_caps_its_min_content_contribution() {
    let r = rects("<style>td{border:1px solid}</style><table style='border-collapse:collapse'><tr><td>ABCDE</td>\
        <td id=a style='max-width:0'>&nbsp;</td><td id=b style='max-width:0'>x</td></tr></table>",
        &["a", "b"]);
    assert_eq!((r[0].0, r[1].0), (3.0, 3.0));
}

/// A root table's auto margins centre it in the initial containing block
/// (WPT `html-display-table`).
#[test]
fn root_table_auto_margins_centre_it() {
    let html = "<!doctype html><html id=h style='display:table;border:10px solid green;border-spacing:0;margin:auto'>\
        <body style='margin:0'><div style='width:280px;height:30px'></div></body></html>";
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 800.0, 600.0);
    let rect = doc.get_bounding_client_rect(doc.get_element_by_id("h").unwrap()).unwrap();
    assert_eq!((rect.x, rect.w), (250.0, 300.0));
}

/// An inline-table whose first row holds only empty cells keeps that row's
/// baseline: CSS 2.1 §17.5.3 gives a row without baseline-aligned content
/// the bottom content edge of its lowest cell, and css-tables-3 makes the
/// first row's baseline the table's (Chrome 154; the references of
/// css-backgrounds `border-image-repeat-round-003`, `-round-stretch-001`,
/// `-stretch-round-001`).
#[test]
fn inline_table_with_empty_first_row_cells_uses_the_first_row_baseline() {
    let html = "<!doctype html><style>body{margin:8px}\
        #a{background:black;display:inline-table;margin-right:1em;table-layout:fixed;height:320px;width:224px}\
        #b{background:blue;display:inline-table;table-layout:fixed;height:256px;width:208px;vertical-align:bottom}</style>\
        <div id=a><div style='display:table-row'><div style='display:table-cell;height:64px;width:64px'></div>\
        <div style='display:table-cell'></div></div><div style='display:table-row'><div style='display:table-cell'></div></div></div>\n\
        <div id=b><div style='display:table-row'><div style='display:table-cell;height:64px;width:64px'></div></div></div>";
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 800.0, 600.0);
    let rect = |id| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("a").y, rect("b").y), (8.0, 72.0));
}

/// A `th` is centred only when its parent's `text-align` is the initial
/// value; otherwise it inherits (HTML §15.3.10; WPT `th-text-align`).
#[test]
fn th_centres_only_under_an_initial_text_align() {
    use crate::types::TextAlign;
    let html = "<!doctype html><table><tr><th id=a>A</th></tr></table>\
        <table style='text-align:end'><tr><th id=b>A</th></tr></table>\
        <table style='text-align:left'><tr><th id=c>A</th></tr></table>\
        <table><tr><th id=d style='text-align:inherit'>A</th></tr></table>\
        <table><tr><th id=e align=right>A</th></tr></table>";
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 800.0, 600.0);
    let align = |id| doc.get_computed_style(doc.get_element_by_id(id).unwrap()).unwrap().text.text_align;
    assert_eq!([align("a"), align("b"), align("c"), align("d")],
        [TextAlign::Center, TextAlign::End, TextAlign::Left, TextAlign::Start]);
    assert_ne!(align("e"), TextAlign::Center);
}

/// A row group inside a row group (or a cell) is wrapped in an anonymous
/// table that is fixed up before the enclosing table measures it, so its
/// cell is as wide as the nested grid (css-tables-3 §fixup; WPT
/// `table-row-group-nested-anonymous-001`).
#[test]
fn nested_row_groups_are_measured_as_anonymous_tables() {
    let cell = "style='display:table-cell;padding:4px;font:16px monospace'";
    let html = format!("<!doctype html><div style='display:table-row-group'><div style='display:table-row-group'>\
        <div id=a {cell}>a</div><div id=b {cell}>b</div></div><div id=c {cell}>cccc</div></div>");
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(&html, "", 800.0, 600.0);
    let rect = |id| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let (a, b, c) = (rect("a"), rect("b"), rect("c"));
    assert_eq!(b.x, a.x + a.w);
    assert_eq!(c.x, b.x + b.w);
}

/// `max-height` does not apply to table cells (Chrome 154; WPT
/// `table-cell-overflow-explicit-height-002`).
#[test]
fn cells_ignore_max_height() {
    assert_eq!(heights("<table style='border-spacing:0'><td id=a style='padding:0;height:20px;max-height:20px;\
        overflow:hidden'><div style='height:300px'></div></td></table>", &["a"]), [300.0]);
}

/// White space between inline children that share one anonymous cell is
/// kept (css-tables-3 §fixup; WPT `anonymous-table-ws-001`).
#[test]
fn whitespace_between_inlines_of_an_anonymous_cell_is_kept() {
    let html = "<!doctype html><div style='display:table;font:16px monospace'><span id=a>a</span> <span id=b>b</span></div>";
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 800.0, 600.0);
    let rect = |id| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let (a, b) = (rect("a"), rect("b"));
    assert!(b.x - (a.x + a.w) > 5.0, "gap {}", b.x - (a.x + a.w));
}
