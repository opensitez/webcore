//! `@font-face` `font-weight` descriptor ranges clamp a variable face's
//! `wght` axis (css-fonts-4 §7.1 step 4). Chrome 154 (probe `var.html`,
//! SFNS.ttf at 40px): a `200 500` face at weight 700 measures the same as a
//! `100 900` face at 500 (195.48px), at 100 the same as 200 (185.20px), and
//! a `600` face at 300 the same as 600 (200.41px).

const SFNS: &str = "/System/Library/Fonts/SFNS.ttf";

fn widths() -> Option<std::collections::HashMap<String, f32>> {
    if !std::path::Path::new(SFNS).exists() {
        eprintln!("no {SFNS}; skipping");
        return None;
    }
    let html = format!(r#"<style>
        @font-face{{font-family:R;src:url(file://{SFNS});font-weight:200 500}}
        @font-face{{font-family:F;src:url(file://{SFNS});font-weight:100 900}}
        @font-face{{font-family:S;src:url(file://{SFNS});font-weight:600}}
        body{{margin:0}} span{{font-size:40px;white-space:nowrap}}</style>
        <span id=r7 style="font-family:R;font-weight:700">Wwwmmm</span><br>
        <span id=f5 style="font-family:F;font-weight:500">Wwwmmm</span><br>
        <span id=f7 style="font-family:F;font-weight:700">Wwwmmm</span><br>
        <span id=r1 style="font-family:R;font-weight:100">Wwwmmm</span><br>
        <span id=f2 style="font-family:F;font-weight:200">Wwwmmm</span><br>
        <span id=s3 style="font-family:S;font-weight:300">Wwwmmm</span><br>
        <span id=f6 style="font-family:F;font-weight:600">Wwwmmm</span>"#);
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(&html, 800.0);
    super::harness::finish_pending_document_fonts(&mut renderer, &mut doc, 800.0);
    Some(["r7", "f5", "f7", "r1", "f2", "s3", "f6"].into_iter().map(|id| {
        let node = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
        (id.to_string(), node.layout.border_rect.w)
    }).collect())
}

#[test]
fn variable_axis_follows_the_clamped_descriptor_weight_in_layout() {
    let Some(w) = widths() else { return };
    let close = |a: &str, b: &str| (w[a] - w[b]).abs() < 0.05;
    assert!(close("r7", "f5"), "700 clamps to 500: {w:?}");
    assert!(close("r1", "f2"), "100 clamps to 200: {w:?}");
    assert!(close("s3", "f6"), "a single value pins the axis: {w:?}");
    assert!(w["f7"] > w["f5"] + 1.0, "the free range still varies: {w:?}");
    for (id, chrome) in [("f5", 195.48), ("f7", 205.31), ("f2", 185.20), ("f6", 200.41)] {
        assert!((w[id] - chrome).abs() < 1.0, "{id}: {} vs Chrome {chrome}", w[id]);
    }
}

/// Faces the CSS family `C` resolves to after loading `src`.
fn collection_faces(src: &str) -> Vec<(u32, String)> {
    let html = format!("<style>@font-face{{font-family:C;src:url({src})}}\
        body{{font-family:C}}</style><p>Hello</p>");
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(&html, 400.0);
    super::harness::finish_pending_document_fonts(&mut renderer, &mut doc, 400.0);
    renderer.font_system.db().faces()
        .filter(|face| face.families.first().is_some_and(|(name, _)| name == "C"))
        .map(|face| (face.index, face.post_script_name.clone())).collect()
}

#[test]
fn font_collections_bind_their_first_or_named_face() {
    // css-fonts-4 §4.3: a collection source supplies one face, the first
    // unless a URL fragment names another (Chrome uses the first).
    const TTC: &str = "/System/Library/Fonts/Helvetica.ttc";
    if !std::path::Path::new(TTC).exists() { return; }
    assert_eq!(collection_faces(&format!("file://{TTC}")), vec![(0, "Helvetica".to_string())]);
    let named = collection_faces(&format!("file://{TTC}#Helvetica-Bold"));
    assert_eq!(named.len(), 1, "{named:?}");
    assert_eq!(named[0].1, "Helvetica-Bold");
}

#[test]
fn local_faces_from_a_collection_keep_their_own_face() {
    // A `local()` match is one specific face, even at a TTC index > 0.
    if !std::path::Path::new("/System/Library/Fonts/Helvetica.ttc").exists() { return; }
    let html = "<style>@font-face{font-family:L;src:local(\"Helvetica-Bold\")}\
        body{font-family:L}</style><p>Hello</p>";
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(html, 400.0);
    super::harness::finish_pending_document_fonts(&mut renderer, &mut doc, 400.0);
    let faces: Vec<_> = renderer.font_system.db().faces()
        .filter(|face| face.families.first().is_some_and(|(name, _)| name == "L"))
        .map(|face| face.post_script_name.clone()).collect();
    assert_eq!(faces, vec!["Helvetica-Bold".to_string()]);
}
