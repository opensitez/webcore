//! Flex sizing against Chrome 154 and WPT css-flexbox: the `flex: <number>`
//! basis, stretched heights reaching replaced content, and SVG images with
//! no natural size.

/// Load `html` at 1280×733 and let image decodes land, like the WPT runner.
fn load(html: &str) -> crate::types::Document {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html_with_base(html, "file:///", 1280.0, 733.0);
    for _ in 0..200 {
        let changed = doc.poll_pending_images();
        if changed {
            let engine = r.layout_engine();
            engine.viewport_h = 733.0;
            engine.layout(&mut doc, 1280.0);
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

/// WPT `flex-one-sets-flex-basis-to-zero-px` and
/// `flex-direction-column-overlap-001`: `flex: 1` (and `0`, `0.5`) has a `0%`
/// basis, which in a column of indefinite height behaves as `content`, so the
/// item keeps its 18px line; an explicit `0px` basis does not.
#[test]
fn flex_number_shorthand_basis_is_zero_percent() {
    let doc = load("<body style='margin:0;font:18px/1 monospace'>\
        <div style='display:flex;flex-direction:column'><div id=a style='flex:1;min-height:0'>XXX</div></div>\
        <div style='display:flex;flex-direction:column'><div id=b style='flex:0;min-height:0'>XXX</div></div>\
        <div style='display:flex;flex-direction:column'><div id=c style='flex:1 1 0px;min-height:0'>XXX</div></div>\
        <div style='display:flex;flex-direction:column;height:100px'><div id=d style='flex:1'>XXX</div><div style='height:20px'></div></div>");
    assert_eq!(rect(&doc, "a").1, 18.0);
    assert_eq!(rect(&doc, "b").1, 18.0);
    assert_eq!(rect(&doc, "c").1, 0.0);
    // A definite column still resolves 0% to zero and grows the item.
    assert_eq!(rect(&doc, "d").1, 80.0);
    let a = doc.get_element_by_id("a").unwrap();
    assert_eq!(doc.computed_style_property_current(a, "flex-basis"), "0%");
}

/// WPT `flex-item-percentage-height-img-001` (Chrome 154: 200×200): a canvas
/// with `height:100%` inside an item stretched in a definite single-line row
/// takes its width from that height, for the base size and the automatic
/// minimum alike (`flex-basis: 0` measures only the latter).
#[test]
fn stretched_row_item_sizes_percentage_height_canvas_from_its_height() {
    let item = |basis: &str, id: &str| format!("<div style='height:200px'><div style='display:flex;height:100%'>\
        <div id={id} style='flex-basis:{basis};border:5px solid yellow'>\
        <canvas width=400 height=400 style='height:100%'></canvas></div></div></div>");
    let doc = load(&format!("<body style=margin:0>{}{}", item("0", "zero"), item("auto", "auto")));
    assert_eq!(rect(&doc, "zero"), (200.0, 200.0));
    assert_eq!(rect(&doc, "auto"), (200.0, 200.0));
}

/// WPT `flex-aspect-ratio-img-column-017` and Chrome 154: an SVG image with
/// no width, height or viewBox has the 300×150 default object size and no
/// ratio, so it is 300×150 in flow, and in a zero-height column its automatic
/// minimum is the 150px content size suggestion (stretched to 150px wide).
#[test]
fn sizeless_svg_image_takes_the_default_object_size() {
    let svg = "data:image/svg+xml,<svg xmlns=\"http://www.w3.org/2000/svg\" />";
    let doc = load(&format!("<body style=margin:0>\
        <div style='width:150px'><img id=flow src='{svg}'></div>\
        <div style='display:flex;flex-direction:column;height:0;width:150px'>\
        <img id=column src='{svg}' style='height:200px'></div>\
        <div><img id=tall src='{svg}' style='height:50px'></div>"));
    let flow = doc.find_webcore(doc.get_element_by_id("flow").unwrap()).unwrap();
    assert_eq!(rect(&doc, "flow"), (300.0, 150.0), "failed={} svg={} size={}x{} src={:?}",
        flow.image_load_failed, flow.svg_document.is_some(), flow.image_width, flow.image_height,
        flow.resolved_src.get(..40));
    assert_eq!(rect(&doc, "column"), (150.0, 150.0));
    // No natural ratio: a specified height leaves the default width.
    assert_eq!(rect(&doc, "tall"), (300.0, 50.0));
}

/// csswg-drafts#12123 / WPT `flex-container-max-content-002` (Chrome 154): a
/// multi-line column container's max-content width breaks its items into
/// lines against its definite preferred height, then sums the lines. (The
/// items here do not shrink: Chrome's `min-height:max-content` keeps
/// shrinkable empty items' 20px, where the layout-based measurement shrinks
/// them into the zero-height lines.)
#[test]
fn column_wrap_max_content_width_sums_lines_broken_at_the_preferred_height() {
    let doc = load("<body style=margin:0>\
        <div id=a style='display:inline-flex;flex-flow:column wrap;width:0;height:0;min-width:max-content;\
        min-height:max-content;column-gap:7px'><div style='width:50px;height:20px;flex-shrink:0'></div>\
        <div style='width:30px;height:20px;flex-shrink:0'></div></div>\
        <div id=b style='display:inline-flex;flex-flow:column wrap;width:max-content;height:45px;column-gap:7px'>\
        <div style='width:50px;height:20px'></div><div style='width:30px;height:20px'></div>\
        <div style='width:40px;height:20px'></div></div>");
    assert_eq!(rect(&doc, "a"), (87.0, 20.0));
    assert_eq!(rect(&doc, "b"), (97.0, 45.0));
}

/// CSS 2.1 §10.7 (WPT `image-as-flexitem-size-*`, Chrome 154: 10×10 and
/// 30×30): `min-height`/`max-height` clamp a specified image height before
/// the natural ratio transfers it to the width, so the image is not distorted.
#[test]
fn image_height_is_clamped_by_min_max_height_before_the_ratio_transfer() {
    let svg = "data:image/svg+xml,<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\" />";
    let doc = load(&format!("<body style=margin:0>\
        <div><img id=i1 src='{svg}' style='height:50px;max-height:10px'></div>\
        <div><img id=i2 src='{svg}' style='height:20px;min-height:30px'></div>"));
    assert_eq!(rect(&doc, "i1"), (10.0, 10.0));
    assert_eq!(rect(&doc, "i2"), (30.0, 30.0));
}

/// WPT `image-as-flexitem-size-002/004/006/007`: a column image's main and
/// cross sizes transfer through its natural ratio: a stretched 16x16 image
/// in a 40px-wide column is 40 tall; a flexed one (`flex:1`, even with
/// `height:30px`) takes its width from the flexed height; a row image's
/// border-box `height` loses its padding before it transfers.
#[test]
fn column_flex_images_transfer_sizes_through_their_ratio() {
    let svg = "data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20width='16'%20height='16'/%3E";
    let column = |align: &str, style: &str, id: &str| format!("<div style='display:flex;flex-direction:column;\
        width:40px;height:40px;align-items:{align}'><img id={id} src=\"{svg}\" style='min-width:0;min-height:0;{style}'></div>");
    let doc = load(&format!("<body style=margin:0>{}{}{}{}<div style='display:flex;align-items:flex-start'>\
        <img id=row src=\"{svg}\" style='height:30px;padding:1px 2px 3px 4px;box-sizing:border-box'></div>",
        column("stretch", "", "stretch"), column("flex-start", "flex:1", "grow"),
        column("flex-start", "flex:1;height:30px", "grown"), column("flex-start", "flex:0 0 30px", "basis")));
    assert_eq!(rect(&doc, "stretch"), (40.0, 40.0));
    assert_eq!(rect(&doc, "grow"), (40.0, 40.0));
    assert_eq!(rect(&doc, "grown"), (40.0, 40.0));
    assert_eq!(rect(&doc, "basis"), (30.0, 30.0));
    assert_eq!(rect(&doc, "row"), (32.0, 30.0));
}
