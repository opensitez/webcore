//! CSS Tables 3 caption sizing (CAPMIN) regressions. Expected values come
//! from Chrome 154 with the same markup.

/// Prints `id x,y,w,h` for every element with an id in the file named by
/// `CAPTION_PROBE` (1280px viewport), for comparison with Chrome.
#[test]
#[ignore]
fn caption_sizing_probe() {
    let Ok(path) = std::env::var("CAPTION_PROBE") else { return; };
    let source = std::fs::read_to_string(path).unwrap();
    let mut r = crate::Renderer::new();
    let d = r.load_html(&source, 1280.0);
    for id in d.query_selector_all("[id]") {
        let name = d.get_attribute(id, "id").unwrap_or_default();
        if let Some(b) = d.get_bounding_client_rect(id) {
            println!("{name} {},{},{},{}", b.x, b.y, b.w, b.h);
        }
    }
}

/// CAPMIN floors every table-width path: explicit, fixed-layout, max-width,
/// percentage and max-content tables, captionless grids, both border models,
/// and caption margins/padding/borders, min/max and box-sizing. Each case
/// matches Chrome 154 with text captions; inline blocks keep it font-free.
#[test]
fn table_caption_minimum_floors_every_table_width_path() {
    let cap = "<span class=w></span>"; // CAPMIN 50px
    let words = "<span class=h></span> <span class=h></span>"; // CAPMIN 25px
    let cases: &[(&str, &str, &str, f32, f32)] = &[
        // (table style, caption style, caption content, table width, caption width)
        ("", "", cap, 50.0, 50.0),
        ("width:20px", "", cap, 50.0, 50.0),
        ("width:20px;table-layout:fixed", "", cap, 50.0, 50.0),
        ("max-width:20px", "", cap, 50.0, 50.0),
        ("width:max-content", "", cap, 50.0, 50.0),
        ("width:min-content", "", cap, 50.0, 50.0),
        // Even max-content tables take CAPMIN, not the unwrapped caption.
        ("width:max-content", "", words, 25.0, 25.0),
        ("float:left", "", words, 25.0, 25.0),
        ("", "margin-left:20px;margin-right:7px", cap, 77.0, 50.0),
        ("", "padding:0 15px;border:3px solid", cap, 86.0, 86.0),
        ("padding:10px;border:5px solid", "", cap, 50.0, 50.0),
        ("width:20px;padding:0 10px;box-sizing:border-box", "", cap, 50.0, 50.0),
        ("border-collapse:collapse;border:6px solid", "", cap, 50.0, 50.0),
        ("", "width:300px", "", 300.0, 300.0),
        ("", "min-width:250px", "", 250.0, 250.0),
        ("", "max-width:30px", cap, 30.0, 30.0),
        ("", "width:50%", cap, 50.0, 25.0),
        ("width:20px", "box-sizing:border-box;width:120px;padding:0 10px", "", 120.0, 120.0),
        ("width:80%", "width:700px", "", 700.0, 700.0),
    ];
    for &(table, caption, content, table_w, caption_w) in cases {
        let source = format!("<style>body{{margin:0;width:600px}}table{{border-spacing:0}}\
            td{{padding:0}}.w{{display:inline-block;width:50px;height:10px}}\
            .h{{display:inline-block;width:25px;height:10px}}\
            .c{{display:inline-block;width:10px;height:10px}}</style>\
            <table id=t style='{table}'><caption id=cap style='{caption}'>{content}</caption>\
            <tr><td><span class=c></span></td></tr></table>");
        let mut r = crate::Renderer::new();
        let d = r.load_html(&source, 1280.0);
        let t = d.get_bounding_client_rect(d.get_element_by_id("t").unwrap()).unwrap();
        let c = d.get_bounding_client_rect(d.get_element_by_id("cap").unwrap()).unwrap();
        near(t.w, table_w, &format!("table width for table '{table}' caption '{caption}'"));
        near(c.w, caption_w, &format!("caption width for table '{table}' caption '{caption}'"));
    }
    // A caption-only table is still CAPMIN wide.
    let mut r = crate::Renderer::new();
    let d = r.load_html(&format!("<style>body{{margin:0}}.w{{display:inline-block;width:50px;height:10px}}</style>\
        <table id=t><caption>{cap}</caption></table>"), 1280.0);
    near(d.get_bounding_client_rect(d.get_element_by_id("t").unwrap()).unwrap().w, 50.0, "caption-only table");
}

// ─── visibility: collapse (CSS 2.1 §17.5.5, css-tables-3) ─────────────────────
// Tracks are sized as if visible, then removed with their border-spacing.
// Expected geometry is Chrome 154 on the same markup unless noted.

const COLLAPSE_STYLE: &str = "<style>body{margin:0}table{border-spacing:4px}\
    td{padding:0;width:30px;height:20px}</style>";

fn collapse_rects(source: &str, ids: &[&str]) -> Vec<crate::types::Rect> {
    let mut r = crate::Renderer::new();
    let d = r.load_html(&format!("{COLLAPSE_STYLE}{source}"), 800.0);
    ids.iter().map(|id| {
        let node = d.get_element_by_id(id).unwrap_or_else(|| panic!("#{id}"));
        d.get_bounding_client_rect(node).unwrap()
    }).collect()
}

fn near(actual: f32, expected: f32, what: &str) {
    assert!((actual - expected).abs() < 0.1, "{what}: got {actual}, expected {expected}");
}

#[test]
fn table_visibility_collapse_row_drops_height_and_spacing() {
    let rects = collapse_rects("<table id=t><tr><td id=a></td><td></td></tr>\
        <tr id=r2 style=visibility:collapse><td id=c></td><td></td></tr>\
        <tr><td id=e></td><td></td></tr></table>", &["t", "a", "r2", "c", "e"]);
    near(rects[0].w, 72.0, "table width");
    near(rects[0].h, 52.0, "table height");
    near(rects[1].y, 4.0, "first row cell y");
    near(rects[2].y, 24.0, "collapsed row y");
    near(rects[2].h, 0.0, "collapsed row height");
    near(rects[3].h, 0.0, "collapsed cell height");
    near(rects[4].y, 28.0, "following row y");
}

#[test]
fn table_visibility_collapse_leading_row_takes_no_spacing() {
    let rects = collapse_rects("<table id=t><tr id=r1 style=visibility:collapse><td></td></tr>\
        <tr><td id=b></td></tr></table>", &["t", "r1", "b"]);
    near(rects[0].h, 28.0, "table height");
    near(rects[1].y, 4.0, "collapsed row y");
    near(rects[2].y, 4.0, "visible row y");
}

#[test]
fn table_visibility_collapse_column_narrows_table_and_caption() {
    let rects = collapse_rects("<table id=t><caption id=cap></caption><col><col style=visibility:collapse><col>\
        <tr><td id=a></td><td id=b></td><td id=c></td></tr></table>", &["t", "cap", "a", "b", "c"]);
    near(rects[0].w, 72.0, "table width");
    near(rects[1].w, 72.0, "caption width");
    near(rects[2].x, 4.0, "first cell x");
    near(rects[3].x, 34.0, "collapsed cell x");
    near(rects[3].w, 0.0, "collapsed cell width");
    near(rects[4].x, 38.0, "last cell x");
}

#[test]
fn table_visibility_collapse_leading_column_and_rtl_placement() {
    let rects = collapse_rects("<table id=t><col style=visibility:collapse>\
        <tr><td id=a></td><td id=b></td></tr></table>", &["t", "a", "b"]);
    near(rects[0].w, 38.0, "table width");
    near(rects[1].x, 4.0, "collapsed cell x");
    near(rects[2].x, 4.0, "visible cell x");
    let rects = collapse_rects("<table id=t dir=rtl><col><col style=visibility:collapse><col>\
        <tr><td id=a></td><td id=b></td><td id=c></td></tr></table>", &["t", "a", "b", "c"]);
    near(rects[0].w, 72.0, "rtl table width");
    near(rects[1].x, 38.0, "rtl first cell x");
    near(rects[2].x, 38.0, "rtl collapsed cell x");
    near(rects[3].x, 4.0, "rtl last cell x");
}

#[test]
fn table_visibility_collapse_removes_tracks_after_definite_sizing() {
    // Chrome: a 300px table loses its collapsed 94.66px column (201.34px), and
    // a 200px-tall table loses its collapsed 94px row (102px).
    let rects = collapse_rects("<table id=t style=width:300px><col><col style=visibility:collapse><col>\
        <tr><td id=a style=width:auto></td><td style=width:auto></td><td id=c style=width:auto></td></tr>\
        </table>", &["t", "a", "c"]);
    near(rects[0].w, 201.34, "table width");
    near(rects[1].w, 94.66, "first cell width");
    near(rects[2].x, 102.66, "last cell x");
    let rects = collapse_rects("<table id=t style=height:200px><tr><td id=a style=height:auto></td></tr>\
        <tr style=visibility:collapse><td style=height:auto></td></tr></table>", &["t", "a"]);
    near(rects[0].h, 102.0, "table height");
    near(rects[1].h, 94.0, "visible row cell height");
}

#[test]
fn table_visibility_collapse_shortens_spanning_cells() {
    let rects = collapse_rects("<table id=t><tr><td id=s rowspan=3 style=height:auto></td>\
        <td style=height:30px></td></tr><tr style=visibility:collapse><td></td></tr>\
        <tr><td style=height:30px></td></tr></table>", &["t", "s"]);
    near(rects[1].h, 64.0, "rowspan cell height");
    near(rects[0].h, 72.0, "table height");
    let rects = collapse_rects("<table id=t><col><col><col style=visibility:collapse>\
        <tr><td></td><td id=s colspan=2 style=width:auto></td></tr>\
        <tr><td></td><td></td><td></td></tr></table>", &["t", "s"]);
    near(rects[1].w, 30.0, "colspan cell width");
    near(rects[0].w, 72.0, "table width");
}

#[test]
fn table_visibility_collapse_row_group_wins_over_visible_row() {
    // Chrome also collapses the row here, but keeps one border-spacing for
    // the emptied section (38x32); CSS 2.1 §17.5.5 removes the row's space.
    let rects = collapse_rects("<table id=t><tbody style=visibility:collapse>\
        <tr id=r style=visibility:visible><td></td></tr></tbody>\
        <tbody><tr><td id=b></td></tr></tbody></table>", &["t", "r", "b"]);
    near(rects[1].h, 0.0, "collapsed row height");
    near(rects[2].y, 4.0, "visible row y");
    near(rects[0].h, 28.0, "table height");
    // A visible column inside a collapsed group stays, as in Chrome.
    let rects = collapse_rects("<table id=t><colgroup style=visibility:collapse>\
        <col style=visibility:visible></colgroup><tr><td id=a></td><td></td></tr></table>", &["t", "a"]);
    near(rects[0].w, 72.0, "table width");
    near(rects[1].w, 30.0, "cell width");
}

#[test]
fn visibility_collapse_computes_to_collapse() {
    let mut r = crate::Renderer::new();
    let mut d = r.load_html("<table><tr id=r style=visibility:collapse><td id=c></td></tr></table>\
        <div id=v style=visibility:collapse><span id=s style=visibility:hidden></span></div>", 800.0);
    for (id, expected) in [("r", "collapse"), ("c", "collapse"), ("v", "collapse"), ("s", "hidden")] {
        let node = d.get_element_by_id(id).unwrap();
        assert_eq!(d.computed_style_property(node, "visibility"), expected, "#{id}");
    }
}


// ─── display: inline-table (CSS 2.1 §17.2, §10.8.1) ────────────────────────
// An atomic inline table whose baseline is its first row's. Expected geometry
// is Chrome 154 on the same markup.

#[test]
fn inline_table_sits_on_the_line_at_its_first_row_baseline() {
    let mut r = crate::Renderer::new();
    // Standards mode: in quirks mode the UA table rule resets font-size to
    // `medium` (13px for monospace), which Chrome applies too (7.83 x 30).
    let mut d = r.load_html("<!doctype html><style>body{margin:0;font:16px/20px monospace;width:800px}\
        td{padding:0}table{border-spacing:0}</style>\
        <div id=a0>a<table id=a1 style=display:inline-table><tr><td>x<br>y</td></tr></table>b</div>\
        <div id=b0>a<table id=b1 style='display:inline-table;width:200px;border:3px solid;margin:0 5px'>\
            <tr><td id=b2>x</td></tr></table>b</div>\
        <div id=c0>a<table id=c1 style=display:inline-table><caption id=c2>cap</caption>\
            <tr><td id=c3>x</td></tr></table>b</div>\
        <div id=d0>a<span id=d1 style=display:inline-table><span style=display:table-cell>x</span>\
            <span style=display:table-cell>yy</span></span>b</div>\
        <div id=e0>a<table id=e1 style=display:inline-table;float:left><tr><td>x</td></tr></table>b</div>\
        <div id=f0 style=width:300px>a<table id=f1 style=display:inline-table;width:50%><tr><td>x</td></tr></table>b</div>\
        <div id=h0 style=display:flex><table id=h1 style=display:inline-table><tr><td>x</td></tr></table></div>\
        <div id=i0>a<table id=i1 style='display:inline-table;border-spacing:4px;padding:2px'>\
            <tr><td id=i2 style='font-size:32px;line-height:40px'>X</td></tr></table>b</div>\
        <div id=k0><span id=k1 style=display:inline-table></span>z</div>", 1280.0);
    let rect = |d: &crate::types::Document, id: &str|
        d.get_bounding_client_rect(d.get_element_by_id(id).unwrap_or_else(|| panic!("#{id}"))).unwrap();
    let rel = |d: &crate::types::Document, id: &str, parent: &str| {
        let (b, p) = (rect(d, id), rect(d, parent));
        (b.x - p.x, b.y - p.y, b.w, b.h)
    };
    let check = |got: (f32, f32, f32, f32), want: (f32, f32, f32, f32), what: &str| {
        near(got.0, want.0, &format!("{what} x")); near(got.1, want.1, &format!("{what} y"));
        near(got.2, want.2, &format!("{what} w")); near(got.3, want.3, &format!("{what} h"));
    };
    check(rel(&d, "a1", "a0"), (9.64, 0.0, 9.64, 40.0), "two-line inline table");
    near(rect(&d, "a0").h, 45.0, "line holding a two-line inline table");
    check(rel(&d, "b1", "b0"), (14.64, 0.0, 200.0, 26.0), "explicit width, border and margins");
    check(rel(&d, "b2", "b0"), (17.64, 3.0, 194.0, 20.0), "its cell");
    check(rel(&d, "c1", "c0"), (9.64, 0.0, 28.9, 40.0), "captioned inline table");
    check(rel(&d, "c2", "c0"), (9.64, 0.0, 28.9, 20.0), "its caption");
    check(rel(&d, "c3", "c0"), (9.64, 20.0, 28.9, 20.0), "its cell under the caption");
    check(rel(&d, "d1", "d0"), (9.64, 0.0, 28.9, 20.0), "inline table of anonymous rows");
    near(rect(&d, "d0").h, 20.0, "single line");
    check(rel(&d, "e1", "e0"), (0.0, 0.0, 9.64, 20.0), "floated inline table");
    check(rel(&d, "f1", "f0"), (9.64, 0.0, 150.0, 20.0), "percentage of the line's containing block");
    check(rel(&d, "h1", "h0"), (0.0, 0.0, 9.64, 20.0), "flex item");
    check(rel(&d, "i1", "i0"), (9.64, 0.0, 31.27, 52.0), "spacing and padding");
    check(rel(&d, "i2", "i0"), (15.64, 6.0, 19.27, 40.0), "its cell");
    near(rect(&d, "i0").h, 52.0, "line holding the padded inline table");
    check(rel(&d, "k1", "k0"), (0.0, 15.0, 0.0, 0.0), "empty inline table on the baseline");
    for (id, display) in [("a1", "inline-table"), ("d1", "inline-table"), ("e1", "table"), ("h1", "table")] {
        let node = d.get_element_by_id(id).unwrap();
        assert_eq!(d.computed_style_property(node, "display"), display, "#{id}");
    }
}
