//! `margin-trim` on multi-column containers (css-box-4 §3.3): WPT
//! `css-box/margin-trim/multicol-spanner-001…007` and a see-through
//! paragraph. Chrome 154 lacks block-container `margin-trim`; the untrimmed
//! geometry it shares (adjacent spanners, `margin:0` paragraph) is from it.

fn boxes(html: &str, ids: &[&str]) -> Vec<(f32, f32)> {
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 1280.0, 733.0);
    ids.iter().map(|id| {
        let b = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
        (b.y, b.h)
    }).collect()
}

/// Each WPT case expects a 100px green square: spanner margins at a trimmed
/// edge vanish, and adjacent spanners' margins collapse.
#[test]
fn multicol_spanner_margins_trim_at_the_container_edges_and_collapse() {
    let s = "column-span:all;margin:20px 0";
    let cases: [(String, &[(&str, f32, f32)]); 7] = [
        (format!("<div style='display:flow-root;width:100px;height:100px'><div id=m style='columns:2;margin-trim:block'>\
            <div id=a style='{s};height:100px'></div></div></div>"), &[("m", 0.0, 100.0), ("a", 0.0, 100.0)]),
        (format!("<div style='display:flow-root;width:100px;height:100px'><div id=m style='columns:2;margin-trim:block-start'>\
            <div id=a style='{s};height:80px'></div></div></div>"), &[("m", 0.0, 100.0), ("a", 0.0, 80.0)]),
        (format!("<div style='display:flow-root;width:100px;height:100px'><div id=m style='columns:2;margin-trim:block-end'>\
            <div id=a style='{s};height:80px'></div></div></div>"), &[("m", 0.0, 100.0), ("a", 20.0, 80.0)]),
        (format!("<div id=m style='columns:2;width:100px;margin-trim:block'><div id=a style='{s};height:20px'></div>\
            <div id=b style='{s};height:20px'></div><div id=c style='{s};height:20px'></div></div>"),
            &[("m", 0.0, 100.0), ("a", 0.0, 20.0), ("b", 40.0, 20.0), ("c", 80.0, 20.0)]),
        (format!("<div id=m style='columns:2;width:100px;gap:0;margin-trim:block'><div id=b style='height:120px'></div>\
            <div id=a style='{s};height:20px'></div></div>"), &[("m", 0.0, 100.0), ("b", 0.0, 60.0), ("a", 80.0, 20.0)]),
        (format!("<div id=m style='columns:2;width:100px;gap:0;margin-trim:block'><div id=a style='{s};height:20px'></div>\
            <div id=b style='height:120px'></div></div>"), &[("m", 0.0, 100.0), ("a", 0.0, 20.0), ("b", 40.0, 60.0)]),
        (format!("<div style='width:100px'><div id=m style='columns:2;gap:0;margin-trim:block'><div id=a style='{s};height:20px'></div>\
            <div id=b style='height:40px'></div><div id=c style='{s};height:20px'></div></div></div>"),
            &[("m", 0.0, 100.0), ("a", 0.0, 20.0), ("b", 40.0, 20.0), ("c", 80.0, 20.0)]),
    ];
    for (index, (markup, expected)) in cases.iter().enumerate() {
        let ids: Vec<&str> = expected.iter().map(|e| e.0).collect();
        let got = boxes(&format!("<!doctype html><body style=margin:0>{markup}"), &ids);
        for ((id, y, h), g) in expected.iter().zip(&got) {
            assert!((g.0 - y).abs() < 0.5 && (g.1 - h).abs() < 0.5,
                "case {}: #{id} {g:?}, expected ({y}, {h}); all {got:?}", index + 1);
        }
    }
    // Untrimmed adjacent spanners collapse too (Chrome 154: 140px, 40px apart).
    let got = boxes(&format!("<!doctype html><body style=margin:0><div id=m style='columns:2;width:100px'>\
        <div id=a style='{s};height:20px'></div><div id=b style='{s};height:20px'></div>\
        <div id=c style='{s};height:20px'></div></div>"), &["m", "a", "b", "c"]);
    assert_eq!(got, [(0.0, 140.0), (20.0, 20.0), (60.0, 20.0), (100.0, 20.0)]);
}

/// A lone paragraph seen through by a `margin-trim:block` multicol container
/// loses both margins: it splits like a `margin:0` paragraph (Chrome 154:
/// two 25×40 fragments in a 40px container).
#[test]
fn multicol_see_through_paragraph_margins_trim() {
    let html = "<!doctype html><body style=margin:0><div id=m style='columns:2;width:60px;column-gap:10px;margin-trim:block'>\
        <p id=p style='margin:20px 0;font:20px/20px monospace'>a b c d</p></div>";
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 1280.0, 733.0);
    let m = doc.get_bounding_client_rect(doc.get_element_by_id("m").unwrap()).unwrap();
    assert_eq!((m.y, m.h), (0.0, 40.0));
    let rects: Vec<_> = doc.get_client_rects(doc.get_element_by_id("p").unwrap()).iter()
        .map(|r| (r.x, r.y, r.w, r.h)).collect();
    assert_eq!(rects, [(0.0, 0.0, 25.0, 40.0), (35.0, 0.0, 25.0, 40.0)]);
}
