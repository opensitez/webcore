//! `auto-fill`/`auto-fit` repetitions in both axes against Chrome 154
//! (css-grid-1 §7.2.3.2; WPT `grid-definition/grid-auto-fill-rows-001`,
//! `grid-auto-fit-columns-001`, `abspos/grid-positioned-items-and-autofit-tracks-*`).

/// Rows repeat against a definite height, else `max-height` floored by
/// `min-height`, else enough to reach `min-height`; a `minmax()` track counts
/// as its larger fixed bound. Line names inside the pattern exist in every
/// repetition and the names after it shift. Empty `auto-fit` columns
/// collapse wherever they are (leading and interior too), with their
/// gutters, and their lines sit on the next kept line.
#[test]
fn auto_repeat_counts_rows_names_lines_and_collapses_empty_auto_fit_tracks() {
    let html = r#"<!doctype html><style>.g{display:grid;width:100px;grid-auto-columns:100px;grid-auto-rows:7px;position:relative;margin-bottom:5px}</style><body style=margin:0>
<div class=g id=g1 style="height:200px;grid-template-rows:10px [x] repeat(auto-fill,[a] 30px [b]) [y] 20px;row-gap:5px"><div id=a1 style="grid-row:a 2/b 3"></div><div id=b1 style="grid-row:y/span 1"></div></div>
<div class=g id=g2 style="max-height:100px;min-height:130px;grid-template-rows:repeat(auto-fill,30px);row-gap:20px"><div id=a2></div><div id=b2></div><div id=c2></div></div>
<div class=g id=g3 style="min-height:95px;grid-template-rows:repeat(auto-fill,minmax(30px,13px))"><div id=a3 style="grid-row:1/-1"></div></div>
<div class=g id=g4 style="width:300px;grid-template-columns:repeat(auto-fit,50px);column-gap:10px"><div id=a4 style="grid-column:3"></div><div id=b4 style="grid-column:5"></div><div id=c4 style="position:absolute;grid-column:2/-1;top:0;height:5px;left:0;right:0"></div></div>
<div class=g id=g5 style="width:300px;grid-template-columns:20px repeat(auto-fill,[c] 40px) minmax(10px,1fr)"><div id=a5 style="grid-column:c 3/span 2"></div></div>"#;
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base(html, "", 1280.0, 733.0);
    let chrome = [("g1", [0.0, 0.0, 100.0, 200.0]), ("a1", [0.0, 50.0, 100.0, 65.0]), ("b1", [0.0, 155.0, 100.0, 20.0]),
        ("g2", [0.0, 205.0, 100.0, 130.0]), ("a2", [0.0, 0.0, 100.0, 30.0]), ("b2", [0.0, 50.0, 100.0, 30.0]),
        ("c2", [0.0, 100.0, 100.0, 30.0]), ("g3", [0.0, 340.0, 100.0, 120.0]), ("a3", [0.0, 0.0, 100.0, 120.0]),
        ("g4", [0.0, 465.0, 300.0, 7.0]), ("a4", [0.0, 0.0, 50.0, 7.0]), ("b4", [60.0, 0.0, 50.0, 7.0]),
        ("c4", [0.0, 0.0, 110.0, 5.0]), ("g5", [0.0, 477.0, 300.0, 7.0]), ("a5", [100.0, 0.0, 80.0, 7.0])];
    let mut wrong = Vec::new();
    for (id, want) in chrome {
        let node = doc.get_element_by_id(id).unwrap();
        let got = [doc.offset_left(node), doc.offset_top(node), doc.offset_width(node), doc.offset_height(node)];
        if !got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.6) { wrong.push(format!("{id}: {got:?} vs Chrome {want:?}")); }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
