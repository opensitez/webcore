//! css-tables-3 track merging (WPT `css-tables/column-track-merging.html`),
//! against Chrome 154.

fn boxes(html: &str, ids: &[&str]) -> Vec<(f32, f32)> {
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 1280.0, 733.0);
    ids.iter().map(|id| {
        let b = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
        (b.x, b.w)
    }).collect()
}

/// Columns in which no cell originates vanish from an auto-layout table,
/// border spacing included, whether a `colspan` or a `<col span>` made them;
/// a `<col>` with a width keeps its columns, and so does `table-layout:fixed`.
#[test]
fn auto_tables_merge_columns_without_originating_cells() {
    let html = "<!doctype html><style>table{border:10px solid gray;border-spacing:20px}\
        td{width:50px;height:50px;padding:0}</style><body style=margin:0>\
        <table id=t1><tr><td id=c1 colspan=10></td><td></td></tr><tr><td colspan=10></td><td></td></tr></table>\
        <table id=t2><col span=10><tr><td id=c2></td><td></td></tr></table>\
        <table id=t3><col span=10 style='width:30px'><tr><td></td><td></td></tr></table>\
        <table id=t4 style='table-layout:fixed;width:130px'><col span=10><tr><td></td><td></td></tr></table>\
        <table id=t5><tr><td colspan=3 id=c5></td></tr><tr><td></td><td colspan=2 id=c6></td></tr></table>\
        <table id=t6><col><col style='width:40px'><tr><td colspan=3 id=c7></td><td></td></tr></table>\
        <table id=t7 style='border-collapse:collapse'><tr><td colspan=4 style='border:3px solid' id=c8></td>\
        <td style='border:5px solid'></td></tr></table>\
        <table id=t8 style='width:400px'><tr><td id=c9 colspan=10></td><td></td></tr><tr><td colspan=10></td><td></td></tr></table>";
    let got = boxes(html, &["t1", "c1", "t2", "c2", "t3", "t4", "t5", "c5", "c6", "t6", "c7", "t7", "c8", "t8", "c9"]);
    let chrome = [(0.0, 180.0), (30.0, 50.0), (0.0, 180.0), (30.0, 50.0), (0.0, 580.0), (0.0, 340.0),
        (0.0, 180.0), (30.0, 120.0), (100.0, 50.0), (0.0, 190.0), (30.0, 60.0), (0.0, 125.0), (5.0, 57.5),
        // WPT `td_auto_width`: the merged span does not constrain its column.
        (0.0, 400.0), (30.0, 270.0)];
    for ((id, g), c) in ["t1", "c1", "t2", "c2", "t3", "t4", "t5", "c5", "c6", "t6", "c7", "t7", "c8", "t8", "c9"].iter()
        .zip(&got).zip(&chrome)
    {
        assert!((g.0 - c.0).abs() < 0.6 && (g.1 - c.1).abs() < 0.6, "{id}: {g:?} vs Chrome {c:?} (all: {got:?})");
    }
}

/// csswg-drafts#94 / WPT `fixed-layout-calc-width-001` (Chrome 154): in a
/// fixed-layout table a `calc()` width mixing a percentage and a length is
/// `auto`, on a `<col>` or a first-row cell; a pure percentage still counts.
#[test]
fn fixed_tables_treat_mixed_percentage_calc_widths_as_auto() {
    let html = "<!doctype html><style>table{width:200px;border-collapse:collapse;table-layout:fixed;height:20px}\
        td{padding:0}</style><body style=margin:0>\
        <table><col style='width:calc(20% + 80px)'><tr><td id=a></td><td id=b></td></tr></table>\
        <table><tr><td id=c style='width:calc(20% + 80px)'></td><td id=d></td></tr></table>\
        <table><col style='width:calc(10px + 80px)'><tr><td id=g></td><td id=h></td></tr></table>\
        <table><col style='width:calc(30%)'><tr><td id=i></td><td id=j></td></tr></table>";
    let ids = ["a", "b", "c", "d", "g", "h", "i", "j"];
    let got = boxes(html, &ids);
    let chrome = [100.0, 100.0, 100.0, 100.0, 90.0, 110.0, 60.0, 140.0];
    for ((id, g), c) in ids.iter().zip(&got).zip(chrome) {
        assert!((g.1 - c).abs() < 0.6, "{id}: {} vs Chrome {c} (all {got:?})", g.1);
    }
}

/// css-tables-3 §table-layout-property: `table-layout: fixed` with an
/// `auto` (or `max-content`) width lays out in auto mode, so a bordered
/// middle cell is its content width plus its borders (WPT
/// `css-backgrounds/border-image-006` reference; Chrome 155: 50 and 100).
#[test]
fn fixed_layout_needs_a_specified_table_width() {
    let html = "<!doctype html><style>table{border-spacing:0;table-layout:fixed}td{padding:0}\
        td.g{width:25px;height:25px}#b,#m{border:1px solid;width:48px;height:48px}</style><body style=margin:0>\
        <table id=t><tr><td class=g><td><td class=g><tr><td><td id=b><td><tr><td class=g><td><td class=g></table>\
        <table id=u style='width:max-content'><tr><td class=g><td><td class=g><tr><td><td id=m><td></table>";
    let got = boxes(html, &["t", "b", "u", "m"]);
    assert_eq!(got.iter().map(|g| g.1.round()).collect::<Vec<_>>(), [100.0, 50.0, 100.0, 50.0], "{got:?}");
}
