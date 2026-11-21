//! css-ui-3 §5.1 `box-sizing: border-box` on replaced elements (WPT
//! `css-ui/box-sizing-007` … `025`): the given size and the min/max limits
//! measure the border box, so the natural-ratio transfer of CSS 2.1 §10.3.2,
//! §10.6.2 and §10.4 works on them minus padding and border.

/// Load `html` at 800×600 and let image decodes land, like the WPT runner.
fn load(html: &str) -> crate::types::Document {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base(html, "file:///", 800.0, 600.0);
    for _ in 0..200 {
        let changed = doc.poll_pending_images();
        if changed {
            let engine = r.layout_engine();
            engine.viewport_h = 600.0;
            engine.layout(&mut doc, 800.0);
        }
        if doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0 && !changed { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    doc
}

fn rect(doc: &crate::types::Document, id: &str) -> (f32, f32) {
    let b = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    (b.w, b.h)
}

/// A `data:` SVG with the given root attributes.
fn svg(attrs: &str) -> String {
    format!("data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20{}/%3E", attrs.replace(' ', "%20"))
}

/// WPT `box-sizing-007` (`#t03`, `#t04`), `010` and `020`: border-box
/// sizes and limits on a 100×100 image lose the padding before the ratio
/// transfer (Chrome 154 and the references: 100×100 and 70×70 and 130×130
/// content boxes).
#[test]
fn border_box_replaced_ratio_uses_content_box_sizes_and_limits() {
    let natural = svg("width='100' height='100'");
    let ratio = svg("width='100' viewBox='0 0 100 100'");
    let doc = load(&format!("<body style='margin:0'><style>img{{box-sizing:border-box;display:block}}</style>\
        <img id=w src=\"{natural}\" style='width:120px;padding-left:20px'>\
        <img id=h src=\"{natural}\" style='height:120px;padding-bottom:20px'>\
        <img id=rh src=\"{ratio}\" style='height:120px;padding-bottom:20px'>\
        <img id=max src=\"{natural}\" style='max-height:100px;padding-bottom:30px'>\
        <img id=min src=\"{natural}\" style='min-height:160px;padding-bottom:30px'>\
        <img id=maxw src=\"{natural}\" style='max-width:100px;padding-right:30px'>\
        <div style='display:inline-block'><img id=shrink src=\"{natural}\" style='height:120px;padding-bottom:20px'></div>\
        <span id=fit style='display:inline-block'><img src=\"{natural}\" style='max-height:100px;padding-bottom:30px;display:inline'></span>"));
    assert_eq!(rect(&doc, "w"), (120.0, 100.0));
    assert_eq!(rect(&doc, "h"), (100.0, 120.0));
    assert_eq!(rect(&doc, "rh"), (100.0, 120.0));
    assert_eq!(rect(&doc, "max"), (70.0, 100.0));
    assert_eq!(rect(&doc, "min"), (130.0, 160.0));
    assert_eq!(rect(&doc, "maxw"), (100.0, 70.0));
    // Shrink-to-fit measurement agrees with layout.
    assert_eq!(rect(&doc, "shrink").0, 100.0);
    assert_eq!(rect(&doc, "fit").0, 70.0);
}

/// Content-box limits are unchanged: `max-height:100px` with 30px padding
/// on a 100×100 image keeps a 100×100 content box.
#[test]
fn content_box_replaced_limits_exclude_padding() {
    let natural = svg("width='100' height='100'");
    let doc = load(&format!("<body style='margin:0'>\
        <img id=a src=\"{natural}\" style='display:block;max-height:100px;padding-bottom:30px'>"));
    assert_eq!(rect(&doc, "a"), (100.0, 130.0));
}

/// css-backgrounds-3 §2.11.2: the root element's background paints the
/// canvas of an SVG image (the WPT `css-ui/support/*.svg` files are
/// `<svg style="background: green">` with no content).
#[test]
fn svg_image_root_background_paints_canvas() {
    let paint = |source: &str| {
        let mut doc = crate::svg::parse_svg_document(source).unwrap();
        doc.image_document = true;
        crate::svg::paint::rasterize_svg_document_to_rgba(&doc, 4, 4, (4.0, 4.0),
            crate::types::Color::BLACK, None, None).unwrap()
    };
    let green = [0, 128, 0, 255];
    assert_eq!(paint("<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4' style='background: green'/>")[..4], green);
    assert_eq!(paint("<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4' style='background: url(x.png) no-repeat green'/>")[60..], green);
    assert_eq!(paint("<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'><style>svg{background-color:green}</style></svg>")[..4], green);
    // No background: transparent.
    assert_eq!(paint("<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'/>")[..4], [0, 0, 0, 0]);
}
