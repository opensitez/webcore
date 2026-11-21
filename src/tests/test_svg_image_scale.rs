//! SVG images render at their destination's device size (cssgaps row
//! "Native SVG geometry, paint servers and use/symbol", svg r7): `<img>`,
//! CSS backgrounds and SVG `<image>` lay the document out in its own CSS
//! pixels and raster it at device scale, instead of rastering the natural
//! size and stretching it.

use crate::renderer::Renderer;
use tiny_skia::Pixmap;

fn render_at(html: &str, w: u32, h: u32, scale: f32) -> Pixmap {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, w as f32);
    // Images (data URLs included) decode off-thread; wait as the WPT probe does.
    for _ in 0..400 {
        let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
        let changed = doc.poll_pending_images();
        if changed { renderer.layout_engine().layout(&mut doc, w as f32); }
        if !changed && idle { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let mut pixmap = Pixmap::new((w as f32 * scale) as u32, (h as f32 * scale) as u32).unwrap();
    renderer.render(&mut doc, &mut pixmap, scale);
    pixmap
}

fn render(html: &str, w: u32, h: u32) -> Pixmap { render_at(html, w, h, 1.0) }

fn rgb(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
    let c = pm.pixel(x, y).unwrap().demultiply();
    (c.red(), c.green(), c.blue())
}

fn is_green(pm: &Pixmap, x: u32, y: u32) -> bool {
    let (r, g, b) = rgb(pm, x, y);
    g > 100 && r < 40 && b < 40
}

const STROKE: &str = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 50 50'><line x1='0' y1='25' x2='50' y2='25' \
    stroke-width='50' stroke='green' vector-effect='non-scaling-stroke'/></svg>";

/// SVG 2 §13.6 with css-viewport-1 §5 (WPT svg/painting
/// `non-scaling-stroke-009/010`): under `zoom: 2` a 50px non-scaling stroke
/// is 50 of the image's CSS pixels, 100 device pixels, in an `<img>` and in
/// a background alike.
#[test]
fn non_scaling_stroke_in_a_zoomed_svg_image_keeps_its_css_width() {
    let style = "<style>body{margin:0;background:white}#t{width:50px;height:50px;zoom:2;background-color:red;display:block}</style>";
    let img = render(&format!("{style}<img id=t src=\"data:image/svg+xml,{STROKE}\">"), 120, 120);
    let bg = render(&format!("{style}<div id=t style=\"background-image:url(&quot;data:image/svg+xml,{STROKE}&quot;);\
        background-size:100% 100%\"></div>"), 120, 120);
    for (name, pm) in [("img", &img), ("background", &bg)] {
        for (x, y) in [(50, 2), (50, 97), (2, 50), (97, 97)] {
            assert!(is_green(pm, x, y), "{name} ({x}, {y}): {:?}", rgb(pm, x, y));
        }
    }
}

/// css-viewport-1 §5: a zoomed background SVG lays out in its own CSS
/// pixels, so content without a `viewBox` zooms with the box (Chrome 155:
/// a 5px rect paints 10 device pixels under `zoom: 2`).
#[test]
fn zoomed_background_svg_content_zooms_with_the_box() {
    let pm = render("<style>body{margin:0;background:white}</style><div style=\"width:40px;height:40px;zoom:2;\
        background:url(&quot;data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg'><rect width='5' height='5' \
        fill='rgb(0,128,0)'/></svg>&quot;) 0 0/20px 20px no-repeat\"></div>", 100, 100);
    assert!(is_green(&pm, 9, 9), "{:?}", rgb(&pm, 9, 9));
    assert_eq!(rgb(&pm, 11, 11), (255, 255, 255));
}

/// An SVG image with a natural width and height but no `viewBox`
/// synthesizes one, each axis on its own, in a background as in an `<img>`
/// (Chrome 155; WPT svg/coordinate-systems `viewBox-synthesized-in-img-001`).
#[test]
fn svg_background_without_view_box_stretches_per_axis() {
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><rect width='5' height='5' fill='rgb(0,128,0)'/></svg>";
    let pm = render(&format!("<style>body{{margin:0;background:white}}</style><div style=\"width:40px;height:20px;\
        background:url(&quot;data:image/svg+xml,{svg}&quot;) 0 0/40px 20px no-repeat\"></div>\
        <img style='display:block;width:40px;height:20px' src=\"data:image/svg+xml,{svg}\">"), 60, 60);
    for top in [0, 20] {
        assert!(is_green(&pm, 18, top + 8), "top {top}: {:?}", rgb(&pm, 18, top + 8));
        assert_eq!(rgb(&pm, 22, top + 8), (255, 255, 255), "top {top}");
        assert_eq!(rgb(&pm, 10, top + 12), (255, 255, 255), "top {top}");
    }
}

/// WPT svg/as-image `sprite-sheet-fractional-size`: the `viewBox` fits the
/// fractional used size exactly, so a 40-frame sprite sheet is not
/// letterboxed and its first frame stays inside the first 1/40th.
#[test]
fn fractional_svg_image_size_is_not_letterboxed() {
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 800 20'><rect width='800' height='20' fill='red'/>\
        <rect width='20' height='20' fill='rgb(0,128,0)'/></svg>";
    let pm = render(&format!("<style>body{{margin:0;background:white}}img{{display:block}}</style>\
        <img style='width:804px;height:20.1px' src=\"data:image/svg+xml,{svg}\">"), 820, 30);
    for x in [1, 10, 19] {
        assert!(is_green(&pm, x, 10), "x {x}: {:?}", rgb(&pm, x, 10));
    }
}

/// A replaced SVG image rasters at device scale: at a 2x device scale a
/// 5-unit square in a 10-unit viewBox shown at 20px has a sharp edge at
/// device pixel 20, not a stretched 1x raster's blur.
#[test]
fn svg_img_rasters_at_the_device_scale() {
    let pm = render_at("<style>body{margin:0;background:white}img{display:block;width:20px;height:20px}</style>\
        <img src=\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 10'>\
        <rect width='5' height='5' fill='rgb(0,128,0)'/></svg>\">", 40, 40, 2.0);
    assert_eq!(rgb(&pm, 19, 10), (0, 128, 0));
    assert_eq!(rgb(&pm, 20, 10), (255, 255, 255));
}

/// A huge destination never rasters the whole image: a 20000px background
/// size and a 20000px `<img>` raster only their visible window.
#[test]
fn huge_svg_image_destinations_raster_their_visible_window() {
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 10'><rect width='10' height='10' fill='rgb(0,128,0)'/></svg>";
    let pm = render(&format!("<style>body{{margin:0;background:white}}</style><div style=\"width:100px;height:50px;\
        background:url(&quot;data:image/svg+xml,{svg}&quot;) 0 0/20000px 20000px no-repeat\"></div>\
        <div style='width:100px;height:50px;overflow:hidden'><img style='display:block;width:20000px;height:20000px' \
        src=\"data:image/svg+xml,{svg}\"></div>"), 200, 150);
    for (x, y) in [(5, 5), (95, 45), (5, 55), (95, 95)] {
        assert!(is_green(&pm, x, y), "({x}, {y}): {:?}", rgb(&pm, x, y));
    }
}

/// SVG 2 §12.3 (WPT svg/painting `non-scaling-stroke-non-uniform-scale`):
/// an `<image>` with `preserveAspectRatio="none"` stretches its SVG image's
/// content with the box, and a non-scaling stroke inside stays 1px wide.
#[test]
fn svg_image_element_stretches_vector_content_with_preserve_aspect_ratio_none() {
    let pm = render("<style>body{margin:0}svg{display:block}</style><svg width='200' height='100'>\
        <rect width='200' height='100' fill='rgb(0,128,0)'/><image preserveAspectRatio='none' width='200' height='100' \
        href=\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' stroke-width='1px' stroke='black' width='50' \
        height='50' viewBox='0 0 50 50'%3E%3Cpolyline vector-effect='non-scaling-stroke' points='50 0 0 50'/%3E%3C/svg%3E\"/></svg>",
        200, 100);
    // The diagonal from (200, 0) to (0, 100) passes (100, 50).
    let (r, g, b) = rgb(&pm, 100, 49);
    assert!(r < 100 && g < 100 && b < 100, "the line is drawn: {:?}", (r, g, b));
    assert!(is_green(&pm, 100, 46) && is_green(&pm, 100, 53), "1px wide: {:?} {:?}", rgb(&pm, 100, 46), rgb(&pm, 100, 53));
}

/// An `<image>` of an SVG image without a natural size gives it the whole
/// viewport, laid out with the document's own `preserveAspectRatio` (WPT
/// svg/embedded `image-fractional-width-vertical-fidelity`).
#[test]
fn svg_image_element_without_natural_size_uses_the_root_aspect_ratio() {
    let pm = render("<style>body{margin:0;background:white}svg{display:block}</style><svg width='120' height='100'>\
        <image width='101.2' height='100' href=\"data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' \
        viewBox='0 0 100 100' preserveAspectRatio='xMinYMin'%3E%3Crect width='100' height='100' fill='rgb(0,128,0)'/%3E%3C/svg%3E\"/></svg>",
        120, 100);
    assert!(is_green(&pm, 0, 50) && is_green(&pm, 98, 50), "{:?} {:?}", rgb(&pm, 0, 50), rgb(&pm, 98, 50));
    assert_eq!(rgb(&pm, 101, 50), (255, 255, 255));
}

/// A local page may `<use>` elements of a local SVG file in its directory
/// or below (`SvgDocument::pending_external_uses`; `file:` origins are
/// opaque, so WPT svg/struct `use-same-origin` runs from disk as over http).
#[test]
fn local_page_uses_a_local_svg_resource() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("data/wpt/wpt/svg/struct/reftests").canonicalize().unwrap();
    let base = format!("file://{}/page.html", dir.display());
    let html = "<!doctype html><style>body{margin:0}</style><svg width=100 height=100 style='display:block'>\
        <use href='support/sprites.svg#green-rect'/></svg>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_with_base(html, &base, 200.0, 100.0);
    for _ in 0..400 {
        let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
        let changed = doc.poll_pending_images();
        if changed { renderer.layout_engine().layout(&mut doc, 200.0); }
        if !changed && idle { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let mut pixmap = Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let svg = doc.root.children.iter().flat_map(|child| child.children.iter())
        .find(|node| node.tag == "svg").and_then(|node| node.svg_document.as_deref()).expect("inline svg");
    assert!(is_green(&pixmap, 50, 50), "{:?}; pending {:?}; attached {:?}", rgb(&pixmap, 50, 50),
        svg.pending_external_resources(&base), svg.external_documents.keys().collect::<Vec<_>>());
}

/// An SVG image without a `viewBox` synthesizes one per axis (WPT
/// svg/coordinate-systems `viewBox-synthesized-in-img-001.tentative`):
/// a definite `height='10'` scales that axis to the 20px image, while the
/// omitted width keeps the viewport's size (no horizontal scale); an
/// explicit zero (`width='0'`, `0%`) synthesizes nothing at all.
#[test]
fn svg_image_synthesizes_a_view_box_per_axis_unless_an_axis_is_zero() {
    let page = |attrs: &str| render(&format!("<style>body{{margin:0}} img{{display:block}}</style>\
        <img width=20 height=20 src=\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' {attrs}>\
        <rect x='2' y='2' width='6' height='6' fill='green'/></svg>\">"), 40, 40);
    for attrs in ["height='10'", "width='-5' height='10'"] {
        let pm = page(attrs);
        // y 4..16 (scaled by 2), x 2..8 (not scaled).
        assert!(is_green(&pm, 5, 14), "{attrs}: scaled vertically {:?}", rgb(&pm, 5, 14));
        assert!(!is_green(&pm, 11, 10), "{attrs}: not scaled horizontally {:?}", rgb(&pm, 11, 10));
    }
    for attrs in ["width='0' height='10'", "width='0%' height='10'"] {
        let pm = page(attrs);
        assert!(is_green(&pm, 5, 5), "{attrs}: {:?}", rgb(&pm, 5, 5));
        assert!(!is_green(&pm, 5, 12), "{attrs}: zero width synthesizes nothing {:?}", rgb(&pm, 5, 12));
    }
}
