//! css-link-params-1 `link-parameters` (cssgaps row "Native SVG geometry,
//! paint servers and use/symbol", svg r9): the parameters an element
//! passes to the SVG images it embeds, read there through `env(--name)`.

use crate::renderer::Renderer;
use tiny_skia::Pixmap;

fn render(html: &str, w: u32, h: u32) -> (Renderer, crate::Document, Pixmap) {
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
    let mut pixmap = Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    (renderer, doc, pixmap)
}

fn rgb(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8) {
    let c = pm.pixel(x, y).unwrap().demultiply();
    (c.red(), c.green(), c.blue())
}

const SOLID: &str = "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 10' width='10' height='10'>\
    <rect width='10' height='10' fill='env(--bg, red)'/></svg>";

/// The slot is carved out of `content_image_filters` (now a boxed str), so
/// `RareStyle` keeps its pinned size.
#[test]
fn link_parameters_keep_rare_style_size() {
    assert_eq!(std::mem::size_of::<crate::types::RareStyle>(), 2152);
}

/// `none | <param()>#`, `param()` needing its comma; computed as specified,
/// not inherited; `@supports` agrees with the parser (WPT css-link-params
/// `link-parameters-valid/-invalid/-computed`, `inheritance`).
#[test]
fn link_parameters_parse_and_compute_as_specified() {
    use crate::css::property_defs::parse_link_parameters;
    for valid in ["none", "param(--a, orange)", "param(--a, orange), param(--b, blue)", "param(--a, )", "param(--, --)"] {
        assert!(parse_link_parameters(valid).is_some(), "{valid}");
        assert!(crate::css::parser::supports_condition_matches(&format!("(link-parameters: {valid})")), "{valid}");
    }
    for invalid in ["non", "param(--a, red) param(--b, blue)", "param(-a)", "param(-a, blue)", "param--a)",
        "para(--a)", "param(--a red)", "param(--a)", "param(--a), param(--b)", "param(--a", "param(--)"] {
        assert!(parse_link_parameters(invalid).is_none(), "{invalid}");
    }
    let (_, doc, _) = render("<style>:root{--custom:1}#p{link-parameters:param(--a, var(--custom)), param(--b, )}</style>\
        <div id=p><div id=c></div></div>", 50, 50);
    let p = doc.get_element_by_id("p").unwrap();
    let c = doc.get_element_by_id("c").unwrap();
    assert_eq!(doc.computed_style_property_current(p, "link-parameters"), "param(--a, 1), param(--b, )");
    assert_eq!(doc.computed_style_property_current(c, "link-parameters"), "none");
}

/// Each `<img>` of one SVG resolves `env(--bg)` with its own parameters;
/// one without any, or with `none`, takes the fallback; the last duplicate
/// wins (WPT `link-parameters-basic`, `-per-container`, `-fallback`,
/// `-none`, `-duplicate-name`).
#[test]
fn img_link_parameters_reach_the_svg_per_element() {
    let (_, _, pm) = render(&format!("<style>body{{margin:0}} img{{display:block;width:20px;height:20px}}\
        #a{{link-parameters:param(--bg, rgb(0, 128, 0))}} #b{{link-parameters:param(--bg, red), param(--bg, rgb(0, 0, 255))}}\
        #d{{link-parameters:none}}</style>\
        <img id=a src=\"{SOLID}\"><img id=b src=\"{SOLID}\"><img id=c src=\"{SOLID}\"><img id=d src=\"{SOLID}\">"), 40, 80);
    assert_eq!(rgb(&pm, 10, 10), (0, 128, 0));
    assert_eq!(rgb(&pm, 10, 30), (0, 0, 255));
    assert_eq!(rgb(&pm, 10, 50), (255, 0, 0));
    assert_eq!(rgb(&pm, 10, 70), (255, 0, 0));
}

/// A background SVG reads its box's parameters (WPT
/// `link-parameters-background-image`).
#[test]
fn background_link_parameters_reach_the_svg() {
    let (_, _, pm) = render(&format!("<style>body{{margin:0}} div{{width:20px;height:20px;background-size:100% 100%;\
        background-image:url(\"{SOLID}\")}} #a{{link-parameters:param(--bg, rgb(0, 128, 0))}}</style>\
        <div id=a></div><div></div>"), 40, 40);
    assert_eq!(rgb(&pm, 10, 10), (0, 128, 0));
    assert_eq!(rgb(&pm, 10, 30), (255, 0, 0));
}
