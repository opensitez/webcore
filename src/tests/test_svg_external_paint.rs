//! External SVG resources and inline-root raster scale (cssgaps row
//! "Native SVG geometry, paint servers and use/symbol", svg r10): paint
//! servers in another document, a referenced document's own references,
//! resource documents without an `<svg>` root, `:target` in a `<use>`d
//! document, `url(... param())` modifiers, and inline `<svg>` roots
//! rasterized at their device size under an ancestor transform.

use crate::renderer::Renderer;
use tiny_skia::Pixmap;

/// A fresh directory holding `files`, for pages that load local resources.
fn resource_dir(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("webcore-svg-external-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (file, content) in files {
        std::fs::write(dir.join(file), content).unwrap();
    }
    dir.canonicalize().unwrap()
}

fn render_page(dir: &std::path::Path, html: &str, w: u32, h: u32) -> Pixmap {
    let base = format!("file://{}/page.html", dir.display());
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_with_base(html, &base, w as f32, h as f32);
    for _ in 0..400 {
        let idle = doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire) == 0;
        let changed = doc.poll_pending_images();
        if changed { renderer.layout_engine().layout(&mut doc, w as f32); }
        if !changed && idle { break; }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let mut pixmap = Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

fn rgb(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
    let c = pm.pixel(x, y).unwrap().demultiply();
    (c.red(), c.green(), c.blue())
}

fn is_green(pm: &Pixmap, x: u32, y: u32) -> bool {
    let (r, g, b) = rgb(pm, x, y);
    g > 100 && r < 40 && b < 40
}

const RESOURCES: &str = r##"<svg xmlns="http://www.w3.org/2000/svg">
  <linearGradient id="base"><stop stop-color="green"/></linearGradient>
  <linearGradient id="green" href="#base"/>
  <pattern id="tile" viewBox="0 0 1 1" width="1" height="1"><rect width="1" height="1" fill="green"/></pattern>
</svg>"##;

/// SVG 2 §13.2: `fill`/`stroke` `url(file.svg#id)` paint with a server in
/// another document, resolved in that document (its `href` template chain
/// too); the fallback colour is not used (WPT svg/painting
/// `gradient-external-reference`, `pattern-external-reference`).
#[test]
fn fill_and_stroke_use_paint_servers_in_another_document() {
    let dir = resource_dir("servers", &[("resources.svg", RESOURCES)]);
    let html = "<!doctype html><style>body{margin:0}</style><svg width=200 height=100 style='display:block'>\
        <rect width=100 height=100 fill='url(resources.svg#green) red'/>\
        <rect x=110 y=10 width=80 height=80 fill='none' stroke-width=20 stroke='url(resources.svg#tile) red'/></svg>";
    let pm = render_page(&dir, html, 200, 100);
    assert!(is_green(&pm, 50, 50), "gradient fill {:?}", rgb(&pm, 50, 50));
    assert!(is_green(&pm, 110, 50), "pattern stroke {:?}", rgb(&pm, 110, 50));
}

/// A `<use>`d symbol's own external `<use>` resolves against its document
/// (WPT svg/struct `use-external-resource-nested-symbol`).
#[test]
fn a_referenced_documents_own_external_use_renders() {
    let dir = resource_dir("nested", &[
        ("sprites.svg", r#"<svg xmlns="http://www.w3.org/2000/svg"><rect id="r" width="100" height="100" fill="green"/></svg>"#),
        ("symbols.svg", r#"<svg xmlns="http://www.w3.org/2000/svg"><symbol id="s"><use href="sprites.svg#r"/></symbol></svg>"#),
    ]);
    let html = "<!doctype html><style>body{margin:0}</style><svg width=100 height=100 style='display:block'>\
        <rect width=100 height=100 fill=red /><use href='symbols.svg#s'/></svg>";
    let pm = render_page(&dir, html, 100, 100);
    assert!(is_green(&pm, 50, 50), "{:?}", rgb(&pm, 50, 50));
}

/// An XML resource whose root is not `<svg>` still provides its SVG
/// elements (WPT svg/struct `use-external-resource-no-svg-root`), and the
/// referenced element is its document's `:target` (WPT
/// `use-external-resource-target-pseudo-002`).
#[test]
fn foreign_root_resources_and_target_in_used_documents() {
    let dir = resource_dir("roots", &[
        ("plain.xml", r#"<other><symbol id="g" xmlns="http://www.w3.org/2000/svg"><rect width="100" height="100" fill="green"/></symbol></other>"#),
        ("target.svg", r#"<svg xmlns="http://www.w3.org/2000/svg"><style>:target { fill: green; }</style><rect id="t" width="100" height="100" fill="red"/></svg>"#),
    ]);
    let html = "<!doctype html><style>body{margin:0}</style><svg width=200 height=100 style='display:block'>\
        <use href='plain.xml#g'/><use x=100 href='target.svg#t'/></svg>";
    let pm = render_page(&dir, html, 200, 100);
    assert!(is_green(&pm, 50, 50), "non-svg root {:?}", rgb(&pm, 50, 50));
    assert!(is_green(&pm, 150, 50), ":target {:?}", rgb(&pm, 150, 50));
}

/// css-link-params-1 §2.3: `param()` url modifiers pass link parameters,
/// winning over the fragment's (WPT css-linked-parameters
/// `img-with-url-function-1`, `-precedence-2`).
#[test]
fn url_param_modifiers_pass_link_parameters() {
    assert_eq!(crate::css::apply::parse_url_function(r#"url("a.svg" param(--c, green))"#).map(|(url, _)| url),
        Some("a.svg#param(--c, green)".to_owned()));
    assert_eq!(crate::css::apply::parse_url_function(r#"url("a.svg#param(--c,red)" param(--c: green) param(--s, blue))"#)
        .map(|(url, _)| url), Some("a.svg#param(--c,red), param(--c, green), param(--s, blue)".to_owned()));
    assert!(crate::css::apply::parse_url_function(r#"url("a.svg" other(--c, green))"#).is_none());
    assert!(crate::css::apply::parse_url_function(r#"url("a.svg#view" param(--c, green))"#).is_none());
    let dir = resource_dir("params", &[("circle.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><rect width="100" height="100" fill="env(--c, red)"/></svg>"#)]);
    let html = "<!doctype html><style>body{margin:0}div{width:100px;height:100px;\
        background-image:url('circle.svg#param(--c,red)' param(--c, green))}</style><div></div>";
    let pm = render_page(&dir, html, 100, 100);
    assert!(is_green(&pm, 50, 50), "{:?}", rgb(&pm, 50, 50));
}

/// An inline `<svg>` scaled by `transform: scale(2)` rasters at its device
/// size, so its edges land on whole pixels instead of being resampled (WPT
/// svg/painting `non-scaling-stroke-003`).
#[test]
fn an_inline_svg_under_a_scale_rasters_at_device_size() {
    let dir = resource_dir("scale", &[]);
    let html = "<!doctype html><style>body{margin:0}#o{display:block;width:100px;height:100px;\
        transform:scale(2);transform-origin:0 0}</style>\
        <svg id=o><rect x=25 y=25 width=25 height=25 fill='rgb(0,128,0)'/></svg>";
    let pm = render_page(&dir, html, 200, 200);
    for (x, y) in [(50, 50), (99, 99), (50, 99), (99, 50)] {
        assert_eq!(rgb(&pm, x, y), (0, 128, 0), "({x}, {y})");
    }
    for (x, y) in [(49, 70), (100, 70), (70, 49), (70, 100)] {
        let pixel = pm.pixel(x, y).unwrap();
        assert!(pixel.alpha() == 0 || rgb(&pm, x, y) == (255, 255, 255), "({x}, {y}): {:?}", rgb(&pm, x, y));
    }
}

/// SVG 2 §13.3: a `<tspan>` with its own paint server inside text painted
/// flat paints with the server, not its fallback colour; the `<text>`'s
/// flat runs keep their colour.
#[test]
fn a_tspan_paint_server_inside_flat_text_paints_with_the_server() {
    let dir = resource_dir("tspan", &[]);
    let html = "<!doctype html><style>body{margin:0}</style><svg width=300 height=60 style='display:block'>\
        <linearGradient id=g><stop stop-color='rgb(0,0,255)'/></linearGradient>\
        <text x=5 y=45 font-size=40 fill='rgb(0,128,0)'>MM<tspan fill='url(#g) rgb(255,0,0)'>MM</tspan></text></svg>";
    let pm = render_page(&dir, html, 300, 60);
    let (mut blue, mut red, mut green) = (0, 0, 0);
    for y in 0..60 {
        for x in 0..300 {
            let (r, g, b) = rgb(&pm, x, y);
            if pm.pixel(x, y).unwrap().alpha() < 200 { continue; }
            if b > 200 && r < 40 && g < 40 { blue += 1; }
            if r > 200 && g < 40 && b < 40 { red += 1; }
            if g > 100 && r < 40 && b < 40 { green += 1; }
        }
    }
    assert!(blue > 50 && green > 50 && red == 0, "blue {blue} green {green} red {red}");
}

/// SVG 2 §5.10.1: `getBBox()` of a `<use>` is its instance's box in the
/// `<use>`'s user space (`x`/`y` included; a symbol's content through its
/// viewBox), and a group containing one includes it; it was 0×0.
#[test]
fn get_bbox_of_a_use_is_its_instance_box() {
    let html = "<svg width=300 height=200><defs><rect id=r x=10 y=20 width=30 height=40/>\
        <symbol id=s viewBox='0 0 10 10'><rect width=5 height=10/></symbol></defs>\
        <use id=u href='#r' x=100 y=5 /><use id=v href='#s' x=50 width=20 height=20 />\
        <g id=g><use href='#r'/><rect x=200 y=100 width=10 height=10/></g></svg>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 400.0);
    let mut pixmap = Pixmap::new(400, 200).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let bbox = |id: &str| {
        let r = doc.svg_get_bbox(doc.get_element_by_id(id).unwrap());
        (r.x, r.y, r.w, r.h)
    };
    assert_eq!(bbox("u"), (110.0, 25.0, 30.0, 40.0));
    assert_eq!(bbox("v"), (50.0, 0.0, 10.0, 20.0));
    assert_eq!(bbox("g"), (10.0, 20.0, 200.0, 90.0));
}

/// SVG 2 §13.2: a paint server in another document named only from the
/// SVG's own style sheet is fetched and painted too.
#[test]
fn style_sheet_paint_servers_in_another_document_are_fetched() {
    let dir = resource_dir("sheet", &[("resources.svg", RESOURCES)]);
    let html = "<!doctype html><style>body{margin:0}</style><svg width=100 height=100 style='display:block'>\
        <style>rect { fill: url(resources.svg#green) red; }</style><rect width=100 height=100 /></svg>";
    let pm = render_page(&dir, html, 100, 100);
    assert!(is_green(&pm, 50, 50), "{:?}", rgb(&pm, 50, 50));
}
