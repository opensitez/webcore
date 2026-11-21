//! RTL grid column packing against Chrome 154 (WPT
//! `css-grid/alignment/grid-align-content-distribution.html` RTL cases).

/// In an RTL grid the start edge is the right edge: tracks pack there with
/// `normal`, `end` packs them left, distributed offsets measure from the
/// right, and overflowing tracks extend past the left edge.
#[test]
fn rtl_grid_tracks_pack_from_the_right_edge() {
    let html = "<!doctype html><style>.grid{display:grid;grid-auto-columns:20px;grid-auto-rows:40px;\
        width:200px;height:100px;column-gap:5px}.a{grid-column:1;grid-row:1}.b{grid-column:2;grid-row:1}</style>\
        <body style=margin:0>\
        <div class=grid style='direction:rtl'><div id=a1 class=a></div><div id=b1 class=b></div></div>\
        <div class=grid style='direction:rtl;justify-content:end'><div id=a2 class=a></div><div id=b2 class=b></div></div>\
        <div class=grid style='direction:rtl;justify-content:center'><div id=a3 class=a></div><div id=b3 class=b></div></div>\
        <div class=grid style='direction:rtl;justify-content:space-between'><div id=a4 class=a></div><div id=b4 class=b></div></div>\
        <div class=grid style='direction:rtl;grid-template-columns:150px 100px'><div id=a5 class=a></div><div id=b5 class=b></div></div>\
        <div class=grid style='direction:rtl;grid-template-columns:1fr 50px'><div id=a6 class=a></div><div id=b6 class=b></div></div>";
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 1280.0, 733.0);
    let chrome = [("a1", 180.0, 20.0), ("b1", 155.0, 20.0), ("a2", 25.0, 20.0), ("b2", 0.0, 20.0),
        ("a3", 102.5, 20.0), ("b3", 77.5, 20.0), ("a4", 180.0, 20.0), ("b4", 0.0, 20.0),
        ("a5", 50.0, 150.0), ("b5", -55.0, 100.0), ("a6", 55.0, 145.0), ("b6", 0.0, 50.0)];
    for (id, x, w) in chrome {
        let b = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
        assert!((b.x - x).abs() < 0.6 && (b.w - w).abs() < 0.6, "{id}: ({}, {}) vs Chrome ({x}, {w})", b.x, b.w);
    }
}

/// css-grid-1 §9.1 (WPT `abspos/grid-positioned-items-gaps-001`, Chrome 154):
/// an absolutely positioned grid child's `auto` side, a span-only axis and a
/// line outside the implicit grid all reach the padding edge; a span beside
/// one definite line resolves against it. RTL lines start at the right, and
/// `justify-content: left/right` keep their physical sides there.
#[test]
fn abspos_grid_items_resolve_auto_lines_to_padding_edges() {
    let html = "<!doctype html><style>.grid{display:grid;grid-template-columns:100px 100px 100px;\
        grid-template-rows:50px 50px;gap:25px 50px;width:500px;height:200px;padding:15px;border:5px solid;\
        position:relative}.grid>div{position:absolute;width:100%;height:100%}</style><body style=margin:0>\
        <div class=grid><div id=a style='grid-column:2/2;grid-row:1/2'></div></div>\
        <div class=grid><div id=b style='grid-column:span 2/auto;grid-row:span 1'></div></div>\
        <div class=grid><div id=c style='grid-column:2/span 2;grid-row:auto/2'></div></div>\
        <div class=grid><div id=d style='grid-column:1/9;grid-row:-1/1'></div></div>\
        <div class=grid style='direction:rtl'><div id=e style='grid-column:2/auto;grid-row:1/2'></div></div>\
        <div class=grid style='direction:rtl;justify-content:left'><div id=f style='grid-column:1/2;grid-row:1/2'></div></div>\
        <div class=grid style='direction:rtl;justify-content:right'><div id=g style='grid-column:1/2;grid-row:1/2'></div></div>";
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base(html, "", 1280.0, 733.0);
    let chrome = [("a", [165.0, 15.0, 100.0, 50.0]), ("b", [0.0, 0.0, 530.0, 230.0]),
        ("c", [165.0, 0.0, 250.0, 65.0]), ("d", [15.0, 15.0, 515.0, 125.0]), ("e", [0.0, 15.0, 365.0, 50.0]),
        ("f", [315.0, 15.0, 100.0, 50.0]), ("g", [415.0, 15.0, 100.0, 50.0])];
    for (id, want) in chrome {
        let node = doc.get_element_by_id(id).unwrap();
        let got = [doc.offset_left(node), doc.offset_top(node), doc.offset_width(node), doc.offset_height(node)];
        assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.6), "{id}: {got:?} vs Chrome {want:?}");
    }
}

/// WPT `abspos/grid-positioned-items-and-autofit-tracks-001/-006` and
/// `grid-positioned-items-padding-001`: lines of collapsed `auto-fit` columns
/// sit on the last line an in-flow item reaches (every line, with no items),
/// rather than leaving the grid and reaching the padding edge. Leading empty
/// repetitions collapse too (css-grid-1 §7.2.3.2; Chrome 154: `#b` at 0,
/// 65 wide), so `#b`'s line 2 sits on line 1.
#[test]
fn abspos_grid_items_use_collapsed_auto_fit_lines() {
    let abs = "position:absolute;top:0;right:0;bottom:0;left:0";
    let html = format!("<!doctype html><style>.g{{display:grid;position:relative;grid:10px / repeat(auto-fit, 30px);\
        width:200px}}</style><body style=margin:0>\
        <div class=g><span id=a style='grid-column:1 / 5;{abs}'></span><span style='grid-column:1'></span></div>\
        <div class=g style='grid-gap:5px'><span id=b style='grid-column:2 / 5;{abs}'></span>\
        <span style='grid-column:2 / 4'></span></div>\
        <div class=g style='padding:15px;grid-template-columns:repeat(auto-fit,100px)'>\
        <div id=c style='grid-column:-1 / auto;{abs}'></div><div id=d style='grid-column:auto / 1;{abs}'></div></div>");
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base(&html, "", 1280.0, 733.0);
    for (id, want) in [("a", [0.0, 30.0]), ("b", [0.0, 65.0]), ("c", [15.0, 215.0]), ("d", [0.0, 15.0])] {
        let node = doc.get_element_by_id(id).unwrap();
        let got = [doc.offset_left(node), doc.offset_width(node)];
        assert_eq!(got, want, "#{id}");
    }
}

/// css-align-3 §9: `justify-self: baseline` items in a horizontal RTL grid
/// synthesize their baseline at the start (right) edge, so they keep
/// start alignment (Chrome 154: both 50px items at 250 in a 200px column
/// that ends at 300).
#[test]
fn rtl_grid_justify_baseline_items_align_to_the_right_edge() {
    let html = "<!doctype html><body style=margin:0><div style='display:grid;width:300px;direction:rtl;\
        justify-items:baseline;grid-template-columns:200px'><div id=r1 style='width:50px;height:10px'></div>\
        <div id=r2 style='width:50px'>x</div></div>";
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base(html, "", 1280.0, 733.0);
    for id in ["r1", "r2"] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.offset_left(node), 250.0, "#{id}");
    }
}
