//! Table track distribution as css-tables-3 and Chrome's TablesNG: rowspan>1
//! cell heights over the spanned rows (WPT `css-tables/tentative/
//! rowspan-height-redistribution`) and cell widths in column minimums.

fn heights(html: &str, ids: &[&str]) -> Vec<f32> {
    let html = format!("<!doctype html><style>body{{margin:0;font:16px/18px monospace}}\
        table{{border-collapse:collapse}}td{{padding:0}}.s{{width:30px;height:100px}}</style>{html}");
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(&html, "", 800.0, 600.0);
    ids.iter().map(|id| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap().h).collect()
}

/// Unconstrained rows grow in proportion to their heights; empty ones do
/// not; constrained ones only when nothing else can.
#[test]
fn rowspan_excess_goes_to_unconstrained_non_empty_rows() {
    assert_eq!(heights("<table><tr id=a><td>x</td><td rowspan=3><div class=s></div></td></tr>\
        <tr id=b></tr><tr id=c><td>x</td></tr></table>", &["a", "b", "c"]), [50.0, 0.0, 50.0]);
    assert_eq!(heights("<table><tr id=a style='height:30px'><td>x</td><td rowspan=2><div class=s></div></td></tr>\
        <tr id=b><td>x</td></tr></table>", &["a", "b"]), [30.0, 70.0]);
    assert_eq!(heights("<table><tr id=a style='height:20px'><td>x</td><td rowspan=3><div class=s></div></td></tr>\
        <tr id=b style='height:20px'><td>x</td></tr><tr id=c style='height:40px'><td>x</td></tr></table>",
        &["a", "b", "c"]), [25.0, 25.0, 50.0]);
    // A percentage row has no resolution size here: unconstrained.
    assert_eq!(heights("<table><tr id=a style='height:30%'><td>x</td><td rowspan=2><div class=s></div></td></tr>\
        <tr id=b><td>x</td></tr><tr style='height:100px'><td>x</td></tr></table>", &["a", "b"]), [50.0, 50.0]);
}

/// All-empty spans give everything to the last row; rows that start another
/// rowspan cell take precedence; enclosed spans distribute first.
#[test]
fn rowspan_excess_prefers_originating_rows_then_last_empty_row() {
    assert_eq!(heights("<table><tr id=a><td rowspan=3><div style='height:99px;width:20px'></div></td></tr>\
        <tr id=b></tr><tr id=c></tr><tr><td>x</td><td>x</td></tr></table>", &["a", "b", "c"]), [0.0, 0.0, 99.0]);
    assert_eq!(heights("<table><tr id=a><td rowspan=5><div style='height:100px'>r</div></td><td></td></tr>\
        <tr id=b><td rowspan=5><div style='height:100px'>r</div></td></tr>\
        <tr id=c></tr><tr></tr><tr></tr><tr></tr><tr></tr></table>", &["b", "c"]), [100.0, 0.0]);
    // The inner span (rows 1-2, 100px) distributes before its encloser.
    assert_eq!(heights("<table><tr id=a><td rowspan=4><div style='height:50px;width:20px'></div></td><td></td></tr>\
        <tr id=b><td></td><td rowspan=2><div style='height:100px;width:20px'></div></td></tr>\
        <tr id=c></tr><tr id=d></tr></table>", &["a", "b", "c", "d"]), [0.0, 0.0, 100.0, 0.0]);
}

fn widths(html: &str, ids: &[&str]) -> Vec<f32> {
    let html = format!("<!doctype html><style>body{{margin:0}}td{{padding:0}}table{{border-spacing:8px}}</style>{html}");
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(&html, "", 800.0, 600.0);
    ids.iter().map(|id| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap().w).collect()
}

/// css-tables-3 §outer min-content: a cell's `width` is not part of its
/// min-content contribution in auto layout (Chrome 154: `width:100px`
/// cells with 50px content in a `width:50px` table are 50px; in a 60px
/// container a two-cell table is 60px), while it still sets the
/// max-content (specified) guess.
#[test]
fn auto_layout_cell_width_is_not_a_column_minimum() {
    let div = |w: u32| format!("<div style='width:{w}px;height:1px'></div>");
    assert_eq!(widths(&format!("<table id=t style='width:50px'><tr><td id=c style='width:100px'>{}</td>\
        <td id=d style='width:100px'>{}</td></tr></table>", div(50), div(50)), &["t", "c", "d"]), [124.0, 50.0, 50.0]);
    assert_eq!(widths(&format!("<div style='width:60px'><table id=t><tr><td id=a style='width:100px'>{}</td>\
        <td id=b style='width:100px'>{}</td></tr></table></div>", div(18), div(18)), &["t", "a", "b"]), [60.0, 18.0, 18.0]);
    assert_eq!(widths(&format!("<table id=t style='width:180px'><tr><td id=e style='width:100px'>{}</td>\
        <td id=f>{}</td></tr></table>", div(50), div(50)), &["t", "e", "f"]), [180.0, 100.0, 56.0]);
}

/// A table's extra height goes to auto rows with content in any group;
/// failing those, to body rows before header and footer rows (Chrome 154,
/// WPT `css-tables/tentative/table-height-redistribution`).
#[test]
fn table_height_excess_prefers_body_rows() {
    let html = |head: &str| format!("<table style='height:100px;border-spacing:0'>\
        <thead id=h>{head}</thead><tbody id=b><tr></tr></tbody></table>");
    assert_eq!(heights(&html("<tr></tr>"), &["h", "b"]), [0.0, 100.0]);
    assert_eq!(heights(&html("<tr><td style='height:20px'>x</td></tr>"), &["h", "b"]), [20.0, 80.0]);
    // Rows with content grow alike in any group (WPT
    // `height-distribution/extra-height-given-to-all-row-groups-004`).
    assert_eq!(heights(&html("<tr><td><div style='height:10px'></div></td></tr>").replace("<tr></tr></tbody>",
        "<tr><td><div style='height:10px'></div></td></tr></tbody>"), &["h", "b"]), [50.0, 50.0]);
    // Two bodies share it.
    assert_eq!(heights("<table style='height:100px;border-spacing:0'><tbody id=a><tr><td>x</td></tr></tbody>\
        <tbody id=b><tr><td>x</td></tr></tbody></table>", &["a", "b"]), [50.0, 50.0]);
}

/// Section heights (TablesNG; WPT css-tables/tentative/`tbody-height-
/// redistribution`, `table-height-redistribution`): a fixed `<tbody>` height
/// is a minimum spread over its rows, percentage rows resolve against it, and
/// a table's extra height goes to percentage sections, then to body sections
/// before header and footer groups.
#[test]
fn section_heights_are_row_minimums_and_distribution_targets() {
    // Unconstrained rows share in proportion to their height.
    assert_eq!(heights("<table><tbody id=g style='height:100px'><tr id=a><td><div style='height:10px'></div></td></tr>\
        <tr id=b><td><div style='height:30px'></div></td></tr></tbody></table>", &["g", "a", "b"]), [100.0, 25.0, 75.0]);
    // Percentage rows first, against the section height.
    assert_eq!(heights("<table><tbody style='height:100px'><tr id=a style='height:25%'><td>x</td></tr>\
        <tr id=b style='height:50%'><td>x</td></tr><tr id=c><td>x</td></tr></tbody></table>", &["a", "b", "c"]),
        [25.0, 50.0, 25.0]);
    // Empty unconstrained rows grow before constrained ones; a 0px row stays.
    assert_eq!(heights("<table><tbody style='height:100px'><tr id=a style='height:20px'><td>x</td></tr>\
        <tr id=b style='height:30px'><td>x</td></tr><tr id=c><td></td></tr></tbody></table>", &["a", "b", "c"]),
        [20.0, 30.0, 50.0]);
    assert_eq!(heights("<table style='width:50px'><tbody style='height:50px'><tr id=a style='height:0'><td></td></tr>\
        <tr id=b><td></td></tr><tr id=c><td></td></tr></tbody></table>", &["a", "b", "c"]), [0.0, 25.0, 25.0]);
    let table = |body: &str| format!("<table style='height:100px;width:100px;border-spacing:0'>{body}</table>");
    // A percentage section takes its share, the auto one the rest.
    assert_eq!(heights(&table("<tbody id=a style='height:40%'><tr><td>x</td></tr></tbody>\
        <tbody id=b><tr><td>x</td></tr></tbody>"), &["a", "b"]), [40.0, 60.0]);
    // With no auto section, a fixed body takes it, not the percentage one.
    assert_eq!(heights(&table("<tbody id=a style='height:40%'><tr><td>x</td></tr></tbody>\
        <tbody id=b style='height:40px'><tr><td>x</td></tr></tbody>"), &["a", "b"]), [40.0, 60.0]);
    // Fixed header and body: the body grows.
    assert_eq!(heights(&table("<thead id=a style='height:20px'><tr><td>x</td></tr></thead>\
        <tbody id=b style='height:30px'><tr><td>x</td></tr></tbody>"), &["a", "b"]), [20.0, 80.0]);
    // Constrained rows in auto sections: the body grows.
    assert_eq!(heights(&table("<thead id=a><tr style='height:20px'><td>x</td></tr></thead>\
        <tbody id=b><tr style='height:30px'><td>x</td></tr></tbody>"), &["a", "b"]), [20.0, 80.0]);
}

/// A collapsed table without columns has no borders or padding (Chrome 154:
/// 0×0); a separated one keeps its borders but no spacing.
#[test]
fn collapsed_table_without_columns_has_no_borders() {
    let html = "<!doctype html><style>body{margin:0}</style>\
        <table id=c style='border-collapse:collapse;border-spacing:10px;border:10px solid green;padding:5px'><tbody><tr></tr></tbody></table>\
        <table id=e style='border-collapse:collapse;border:10px solid green'></table>\
        <table id=s style='border-spacing:10px;border:10px solid green'><tbody><tr></tr></tbody></table>\
        <table style='border-spacing:10px;height:100px'><tbody id=g><tr></tr></tbody></table>\
        <table cellspacing=10 style='box-sizing:border-box;width:60px;height:60px'><tr id=r1></tr><tr id=r2></tr></table>";
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 800.0, 600.0);
    let size = |id: &str| { let b = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap(); (b.w, b.h) };
    assert_eq!(size("c"), (0.0, 0.0));
    assert_eq!(size("e"), (0.0, 0.0));
    assert_eq!(size("s"), (20.0, 20.0));
    // A definite height still keeps the outer spacing out of the rows.
    assert_eq!(size("g").1, 80.0);
    // Rows span the inner width (WPT `table-rows-with-zero-columns`).
    assert_eq!((size("r1"), size("r2")), ((60.0, 15.0), (60.0, 15.0)));
}

/// CSSOM View §offsetParent: a static element's offset parent may be a
/// `td`, `th` or `table` ancestor (WPT `table-height-redistribution`
/// measures the second `<tbody>` 40px into its table).
#[test]
fn table_parts_measure_offsets_from_their_table() {
    let html = "<!doctype html><style>body{margin:0}td{padding:0}</style><div style='height:30px'></div>\
        <table id=t style='height:100px;border-spacing:0'><tbody style='height:40px'><tr><td>x</td></tr></tbody>\
        <tbody id=b><tr><td><span id=s>x</span></td></tr></tbody></table>";
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base(html, "", 800.0, 600.0);
    let (b, s, t) = (doc.get_element_by_id("b").unwrap(), doc.get_element_by_id("s").unwrap(),
        doc.get_element_by_id("t").unwrap());
    assert_eq!(doc.offset_parent(b), Some(t));
    assert_eq!(doc.offset_top(b), 40.0);
    assert_ne!(doc.offset_parent(s), Some(t));
    assert_eq!(doc.offset_top(t), 30.0);
}

/// CSS 2 §17.2: only the first header group moves to the top and only the
/// first footer group to the bottom; later ones stay in place (WPT
/// css-tables `row-group-order`).
#[test]
fn only_the_first_header_and_footer_groups_move() {
    let html = "<!doctype html><style>body{margin:0}td{padding:0;height:10px}</style><table style='border-spacing:0'>\
        <tbody id=b1><tr><td></td></tr></tbody><thead id=h1><tr><td></td></tr></thead>\
        <thead id=h2><tr><td></td></tr></thead><tfoot id=f1><tr><td></td></tr></tfoot>\
        <tbody id=b2><tr><td></td></tr></tbody><tfoot id=f2><tr><td></td></tr></tfoot></table>";
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 800.0, 600.0);
    let top = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap().y;
    let order: Vec<f32> = ["h1", "b1", "h2", "b2", "f2", "f1"].iter().map(|id| top(id)).collect();
    assert_eq!(order, [0.0, 10.0, 20.0, 30.0, 40.0, 50.0]);
}

/// A row group without rows keeps its height, takes no border spacing, and
/// receives a table's extra height like any body (Chrome 154; WPT
/// css-tables/tentative/`tbody-height-redistribution` 9,
/// `table-height-redistribution` "single empty tbody").
#[test]
fn row_groups_without_rows_keep_and_receive_height() {
    let html = "<!doctype html><style>body{margin:0}td{padding:0;height:18px}</style>\
        <table id=a><tbody id=ag style='height:75px'></tbody></table>\
        <table id=b style='border-spacing:10px'><tbody id=b1><tr><td>x</td></tr></tbody>\
        <tbody id=b2 style='height:75px'></tbody><tbody id=b3><tr><td>y</td></tr></tbody></table>\
        <table id=c style='height:100px;border-spacing:0'><tbody id=cg></tbody></table>";
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 800.0, 600.0);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    assert_eq!((rect("a").h, rect("ag").h), (75.0, 75.0));
    let b = rect("b").y;
    assert_eq!(rect("b").h, 141.0);
    assert_eq!([rect("b1").y - b, rect("b2").y - b, rect("b2").h, rect("b3").y - b], [10.0, 28.0, 75.0, 113.0]);
    assert_eq!((rect("c").h, rect("cg").h), (100.0, 100.0));
}
