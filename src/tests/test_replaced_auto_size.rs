//! CSS 2.1 §10.4: replaced elements with `width`/`height` both `auto` take
//! the ratio-preserving size their min/max constraints allow, in flow and as
//! flex items (WPT `css-flexbox/image-as-flexitem-size-*`, Chrome 154).

#[test]
fn replaced_auto_size_resolves_min_max_constraints_of_both_axes() {
    let html = "<!doctype html><style>body{margin:0}.f{display:flex;width:40px;height:40px;\
        align-items:flex-start;float:left}.f>*{min-width:0;min-height:0}canvas{vertical-align:top}</style>\
        <div class=f><canvas width=16 height=16 id=a style='min-height:34px'></canvas></div>\
        <div class=f><canvas width=16 height=16 id=b style='min-width:30px;min-height:34px'></canvas></div>\
        <div class=f><canvas width=16 height=16 id=c style='min-width:30px;max-height:10px'></canvas></div>\
        <div class=f><canvas width=16 height=16 id=d style='max-width:10px;min-height:30px'></canvas></div>\
        <div style='clear:both'><canvas width=16 height=16 id=h style='min-height:34px'></canvas>\
        <canvas width=16 height=16 id=i style='min-width:30px;max-height:10px'></canvas>\
        <canvas width=20 height=10 id=j style='max-width:10px;max-height:4px'></canvas>\
        <canvas width=20 height=10 id=k style='min-width:30px;min-height:30px'></canvas></div>";
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 1280.0, 733.0);
    let chrome = [("a", 34.0, 34.0), ("b", 34.0, 34.0), ("c", 30.0, 10.0), ("d", 10.0, 30.0),
        ("h", 34.0, 34.0), ("i", 30.0, 10.0), ("j", 8.0, 4.0), ("k", 60.0, 30.0)];
    for (id, w, h) in chrome {
        let b = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
        assert!((b.w - w).abs() < 0.6 && (b.h - h).abs() < 0.6, "{id}: {}x{} vs Chrome {w}x{h}", b.w, b.h);
    }
}
