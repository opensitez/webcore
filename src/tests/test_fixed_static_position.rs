//! CSS 2.1 §10.3.7/§10.6.4 static position of `position: fixed` boxes whose
//! ancestors move after their own layout (collapsed margins).

fn rect(doc: &crate::types::Document, id: &str) -> crate::types::Rect {
    doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap()
}

/// WPT `css-overflow/scrollbar-gutter-fixedpos-003/004` (Chrome 154: the
/// fixed box and the following red box both at y=50): the `<p>`'s top
/// margin collapses through `<body>`, which moves `<body>` after its
/// content laid out; the fixed box's static-position axis follows, an inset
/// axis does not.
#[test]
fn viewport_fixed_static_position_follows_collapsed_margin_shift() {
    let html = "<!doctype html><style>body{margin:0;font:16px/18px sans-serif}.box{width:100px;height:100px}</style>\
        <p>Test</p><div id=f class=box style='position:fixed'></div>\
        <div id=t class=box style='position:fixed;top:5px'></div>\
        <div id=r class=box></div>";
    let mut r = crate::Renderer::new();
    let doc = r.load_html_with_base(html, "", 800.0, 600.0);
    let (f, t, red) = (rect(&doc, "f"), rect(&doc, "t"), rect(&doc, "r"));
    assert_eq!(red.y, 50.0, "red {red:?}");
    assert_eq!((f.x, f.y), (0.0, 50.0), "fixed {f:?}");
    // `top` is an inset: only the horizontal static position applies.
    assert_eq!((t.x, t.y), (0.0, 5.0), "inset {t:?}");
}
