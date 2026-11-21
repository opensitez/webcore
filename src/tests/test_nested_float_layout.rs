//! Nested unclosed floats (WPT `css-images/tools/template-object-fit-test.html`,
//! an unexpanded template) must lay out in time linear in their depth: a
//! block container's direct floats are laid out once by its own pass, not
//! also by the nested inline-block preparation.

#[test]
fn nested_floats_lay_out_in_linear_time() {
    let mut html = String::from("<!doctype html><style>x{border:1px dashed gray;padding:1px;float:left}\
        .w{width:48px;height:32px}.t{width:32px;height:48px}br{clear:both}</style><body>");
    for row in 0..3 {
        for _ in 0..8 { html.push_str(if row == 1 { "<x class=t>\n" } else { "<x class=w>\n" }); }
        html.push_str("<br>\n");
    }
    let start = std::time::Instant::now();
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(&html, "", 800.0, 600.0);
    let elapsed = start.elapsed();
    // Exponential relayout took minutes at this depth (24 floats).
    assert!(elapsed < std::time::Duration::from_secs(10), "24 nested floats took {elapsed:?}");
    let first = doc.query_selector_all("x")[0];
    let b = doc.get_bounding_client_rect(first).unwrap();
    assert!((b.w - 52.0).abs() < 0.6 && (b.h - 36.0).abs() < 0.6, "{b:?}");
}
