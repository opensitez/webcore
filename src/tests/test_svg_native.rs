//! Native SVG rendering (cssgaps row "SVG native rendering (svg r6)"):
//! shape geometry, path distances, paint servers, viewports and
//! conditional processing, each against the WPT svg/ case it fixes.

use crate::renderer::Renderer;
use tiny_skia::Pixmap;

fn render_html(html: &str, w: u32, h: u32) -> Pixmap {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, w as f32);
    let mut pixmap = Pixmap::new(w, h).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

fn svg(body: &str) -> Pixmap {
    render_html(&format!(r##"<!doctype html><style>body{{margin:0}} svg{{display:block}}</style><svg width="200" height="100">{body}</svg>"##), 200, 100)
}

fn rgb(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8, u8) {
    let c = pm.pixel(x, y).unwrap().demultiply();
    (c.red(), c.green(), c.blue(), c.alpha())
}

fn is_green(pm: &Pixmap, x: u32, y: u32) -> bool {
    let (r, g, b, a) = rgb(pm, x, y);
    a > 200 && g > 100 && r < 40 && b < 40
}

fn is_red(pm: &Pixmap, x: u32, y: u32) -> bool {
    let (r, g, b, a) = rgb(pm, x, y);
    a > 200 && r > 200 && g < 40 && b < 40
}

fn is_blank(pm: &Pixmap, x: u32, y: u32) -> bool {
    let (r, g, b, a) = rgb(pm, x, y);
    a == 0 || (r > 240 && g > 240 && b > 240)
}

/// SVG 2 §10.4: `rx`/`ry` default to `auto`, which takes the other radius
/// (WPT svg/shapes `ellipse-02`, `ellipse-07`, `ellipse-auto-rx-*`).
#[test]
fn ellipse_auto_radius_mirrors_the_other() {
    for attrs in [r##"ry="40""##, r##"rx="auto" ry="40""##, r##"rx="40""##, r##"rx="40" ry="auto""##,
        r##"style="rx:40px;ry:auto""##]
    {
        let pm = svg(&format!(r##"<ellipse cx="50" cy="50" {attrs} fill="green"/>"##));
        assert!(is_green(&pm, 50, 50), "{attrs}");
        assert!(is_green(&pm, 15, 50) && is_green(&pm, 50, 15), "{attrs}: a 40px circle");
    }
    let pm = svg(r##"<ellipse cx="50" cy="50" fill="green"/>"##);
    assert!(is_blank(&pm, 50, 50), "both auto: not rendered");
}

/// A negative `rx`/`ry` is invalid and computes to `auto` (WPT svg/geometry
/// `ellipse-005`, `rect-007`).
#[test]
fn negative_shape_radius_computes_to_auto() {
    let pm = svg(r##"<ellipse cx="50" cy="50" rx="-40" ry="40" fill="green"/>"##);
    assert!(is_green(&pm, 15, 50) && is_green(&pm, 50, 15));
    // rx mirrors ry=40: the corner at (2,2) is cut; both negative: square.
    let pm = svg(r##"<rect width="100" height="100" rx="-30" ry="40" fill="green"/><rect x="100" width="100" height="100" rx="-30" ry="-40" fill="green"/>"##);
    assert!(is_blank(&pm, 2, 2), "rounded by the mirrored radius");
    assert!(is_green(&pm, 102, 2), "both auto: square corners");
}

/// SVG 2 §9.6.1: `pathLength="0"` scales distances by infinity: the first
/// dash covers the path, a positive `startOffset` runs past its end (WPT
/// svg/path/distance `pathlength-path-zero`, `pathLength-zero`).
#[test]
fn zero_path_length_scales_distances_by_infinity() {
    let pm = svg(r##"<path d="M0 50H200" pathLength="0" stroke="green" stroke-width="10" stroke-dasharray="1 1" stroke-dashoffset="1"/>"##);
    for x in [1, 2, 3, 50, 151] { assert!(is_green(&pm, x, 50), "solid at {x}"); }
    let pm = svg(r##"<path id="p" d="M10 60H190" pathLength="0"/><text font-size="30" fill="green"><textPath href="#p" startOffset="1">XXXX</textPath></text>"##);
    assert!((0..200).all(|x| (30..70).all(|y| !is_green(&pm, x, y))), "text past the end");
}

/// A non-invertible `gradientTransform`/`patternTransform` falls back to the
/// paint's fallback color (WPT svg/pservers `gradient-transform-01`/`-02`,
/// `pattern-transform-02`).
#[test]
fn non_invertible_paint_server_transform_uses_the_fallback() {
    let pm = svg(r##"<linearGradient id="l" gradientTransform="scale(0)"><stop stop-color="red"/><stop offset="1" stop-color="red"/></linearGradient>
        <radialGradient id="r" gradientTransform="matrix(0 0 0 0 0 0)"><stop stop-color="red"/><stop offset="1" stop-color="red"/></radialGradient>
        <pattern id="p" width="50" height="100" patternTransform="scale(0)"><rect width="50" height="100" fill="red"/></pattern>
        <rect width="50" height="100" fill="url(#l) green"/><rect x="50" width="50" height="100" fill="url(#r) green"/>
        <rect x="100" width="50" height="100" fill="url(#p) green"/>"##);
    for x in [25, 75, 125] { assert!(is_green(&pm, x, 50), "fallback at {x}: {:?}", rgb(&pm, x, 50)); }
}

/// SVG 2 §8.6: a zero-sized `viewBox` disables rendering of a nested `<svg>`
/// and of a `<symbol>` instance (WPT svg/coordinate-systems
/// `viewBox-zero-disables-rendering-*`).
#[test]
fn zero_view_box_disables_nested_svg_and_symbol() {
    let pm = svg(r##"<svg width="100" height="100" viewBox="0 0 0 100"><rect width="100" height="100" fill="red"/></svg>
        <symbol id="s" viewBox="0 0 100 0"><rect width="100" height="100" fill="red"/></symbol>
        <use href="#s" x="100" width="100" height="100"/>"##);
    assert!(is_blank(&pm, 50, 50) && is_blank(&pm, 150, 50));
}

/// SVG 2 §5.8.4: conditional attributes apply outside `<switch>`; an empty
/// `requiredExtensions` is false and the XHTML namespace is a supported
/// extension (WPT svg/struct `requiredextensions-empty-string`,
/// `requiredextensions-xhtml.tentative`).
#[test]
fn conditional_processing_applies_to_every_element() {
    let pm = svg(r##"<rect width="100" height="100" fill="green"/><rect width="100" height="100" fill="red" requiredExtensions=""/>
        <rect x="100" width="100" height="100" fill="red" systemLanguage=""/>"##);
    assert!(is_green(&pm, 50, 50));
    assert!(is_blank(&pm, 150, 50));
    let pm = svg(r##"<switch><rect width="100" height="100" fill="green" requiredExtensions="http://www.w3.org/1999/xhtml"/><rect width="100" height="100" fill="red"/></switch>"##);
    assert!(is_green(&pm, 50, 50));
}

/// A `<use>` of a `display: none` `<symbol>` renders nothing (WPT svg/struct
/// `use-symbol-display-none`).
#[test]
fn use_of_a_hidden_symbol_renders_nothing() {
    let pm = svg(r##"<symbol id="a" display="none"><rect width="100" height="100" fill="red"/></symbol><use href="#a"/>"##);
    assert!(is_blank(&pm, 50, 50));
}

/// `url(#missing) none`: the fallback `none` paints nothing, not the
/// inherited paint (WPT svg/pservers `fill-fallback-none-2`).
#[test]
fn missing_paint_server_with_none_fallback_paints_nothing() {
    let pm = svg(r##"<g fill="red"><rect width="100" height="100" fill="url(#notfound) none"/></g>"##);
    assert!(!is_red(&pm, 50, 50), "{:?}", rgb(&pm, 50, 50));
}

/// `fr` is the focal circle's radius (SVG 2 §14.3.4; WPT svg/pservers
/// `radialgradient-basic-002`): inside it the first stop's color is solid.
#[test]
fn radial_gradient_focal_radius_fills_with_the_first_stop() {
    let pm = svg(r##"<radialGradient id="g" fr="0.25"><stop stop-color="green"/><stop offset="1" stop-color="red"/></radialGradient><rect width="100" height="100" fill="url(#g)"/>"##);
    assert!(is_green(&pm, 50, 50) && is_green(&pm, 70, 50), "solid within fr");
}

/// Absolute units in an `objectBoundingBox` gradient coordinate are CSS
/// pixels used as bbox fractions (WPT svg/pservers
/// `gradient-objectBoundingBox-absolute-units`).
#[test]
fn bounding_box_gradient_takes_absolute_units_as_pixels() {
    let pm = svg(r##"<linearGradient id="g" x2="1in"><stop stop-color="green"/><stop offset="1" stop-color="red"/></linearGradient><rect width="200" height="100" fill="url(#g)"/>"##);
    assert!(is_green(&pm, 150, 50), "x2 = 96 bounding boxes: still the first stop");
}

/// Fragments are percent-decoded before the ID lookup (WPT svg/struct
/// `use-encoding`, svg/pservers `percent-encoded-fragment-fill-stroke`).
#[test]
fn percent_encoded_fragments_find_their_element() {
    let pm = svg(r##"<defs><rect id="a b" width="100" height="100" fill="green"/><linearGradient id="foo"><stop stop-color="green"/><stop offset="1" stop-color="green"/></linearGradient></defs>
        <use href="#a%20b"/><rect x="100" width="100" height="100" fill="url(#%66%6f%6f) red"/>"##);
    assert!(is_green(&pm, 50, 50), "use");
    assert!(is_green(&pm, 150, 50), "paint server: {:?}", rgb(&pm, 150, 50));
}

/// `<use>` `width`/`height` override the referenced `<symbol>`'s, inside an
/// `overflow: visible` nested viewport (WPT svg/struct
/// `use-symbol-dimensions-override-001`).
#[test]
fn use_size_overrides_symbol_size_in_a_nested_viewport() {
    let pm = svg(r##"<defs><symbol id="s" width="10" height="10"><rect width="100%" height="100%" fill="green"/></symbol></defs>
        <rect width="100" height="100" fill="red"/>
        <svg width="1" height="1" overflow="visible">
        <use href="#s" x="90" y="90"/><use href="#s" y="90" width="90"/><use href="#s" x="90" height="90"/><use href="#s" width="90" height="90"/></svg>"##);
    for (x, y) in [(5, 5), (95, 95), (5, 95), (95, 5), (50, 50)] { assert!(is_green(&pm, x, y), "{x},{y}: {:?}", rgb(&pm, x, y)); }
}

/// A `<symbol>` instance clips to its viewport (UA `overflow: hidden`; WPT
/// svg/struct `use-symbol-inline-css-001`).
#[test]
fn symbol_instance_clips_to_its_viewport() {
    let pm = svg(r##"<symbol id="s" width="200" height="200"><rect width="400" height="400" fill="green"/></symbol><use href="#s" width="50" height="50"/>"##);
    assert!(is_green(&pm, 25, 25));
    assert!(is_blank(&pm, 75, 25) && is_blank(&pm, 25, 75));
}

/// SVG 2 §8.6: a negative `viewBox` size is an error and the attribute is
/// ignored, as if absent; only zero disables rendering (WPT svg
/// `viewBox-baseVal-change-invalid`). On a nested `<svg>` and a marker too.
#[test]
fn negative_view_box_is_ignored_not_disabling() {
    let pm = render_html(r##"<!doctype html><style>body{margin:0} svg{display:block}</style><svg style="width:200px;height:100px" viewBox="0 0 -100 100"><rect width="100" height="100" fill="green"/></svg>"##, 200, 100);
    assert!(is_green(&pm, 50, 50) && is_blank(&pm, 150, 50), "root: user units unscaled");
    let pm = svg(r##"<svg width="100" height="100" viewBox="0 0 50 -50"><rect width="100" height="100" fill="green"/></svg>"##);
    assert!(is_green(&pm, 50, 50) && is_blank(&pm, 150, 50), "nested");
    assert!(crate::svg::geometry::parse_view_box(Some("0 0 -1 10")).is_none());
    assert!(crate::svg::geometry::parse_view_box(Some("0 0 0 10")).is_some_and(|vb| vb.width == 0.0));
}

/// A live change of a root or nested `viewBox` repaints like a fresh load:
/// the owner's parse-time viewBox size is re-derived
/// (`svg::source::rederive_cached_svg_state`).
#[test]
fn live_root_view_box_change_matches_a_fresh_load() {
    let paint = |renderer: &mut Renderer, doc: &mut crate::Document| {
        renderer.layout_engine().layout(doc, 200.0);
        let mut pixels = Pixmap::new(200, 200).unwrap();
        renderer.render(doc, &mut pixels, 1.0);
        pixels
    };
    let root = r##"<!doctype html><style>body{margin:0} svg{display:block}</style><svg id="s" style="width:200px;height:200px" viewBox="0 0 100 100"><rect width="100" height="100" fill="green"/></svg>"##;
    let nested = r##"<!doctype html><style>body{margin:0} svg{display:block}</style><svg width="200" height="200"><svg id="s" width="200" height="200" viewBox="0 0 100 100"><rect width="100" height="100" fill="green"/></svg></svg>"##;
    for (markup, value) in [(root, "0 0 -100 100"), (root, "0 0 200 200"), (root, "0 0 50 50"),
        (nested, "0 0 -100 100"), (nested, "0 0 200 200"), (nested, "0 0 0 100")]
    {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(markup, 200.0, 200.0);
        let before = paint(&mut renderer, &mut doc);
        assert!(is_green(&before, 150, 150));
        let svg = doc.get_element_by_id("s").unwrap();
        doc.set_attribute(svg, "viewBox", value);
        let after = paint(&mut renderer, &mut doc);
        let fresh_markup = markup.replace("0 0 100 100", value);
        let mut fresh_renderer = Renderer::new();
        let mut fresh_doc = fresh_renderer.load_html_vp(&fresh_markup, 200.0, 200.0);
        let fresh = paint(&mut fresh_renderer, &mut fresh_doc);
        let differing = after.data().chunks_exact(4).zip(fresh.data().chunks_exact(4))
            .filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 8)).count();
        assert_eq!(differing, 0, "{value} in {markup}");
    }
}

/// A `<use>` of a `<tspan>` renders nothing (WPT svg/struct `use-no-tspan`).
#[test]
fn use_of_a_tspan_renders_nothing() {
    let pm = svg(r##"<defs><text><tspan id="t" x="0" y="80" fill="red" font-size="80">XX</tspan></text></defs><use href="#t"/>"##);
    assert!((0..200).all(|x| (0..100).all(|y| !is_red(&pm, x, y))));
}

/// A nested `<svg>` takes a CSS `transform` (SVG 2 §8.5; WPT svg/struct
/// `inner-svg-css-transform`), applied before its `x`/`y` and viewport.
#[test]
fn nested_svg_takes_a_css_transform() {
    let pm = svg(r##"<svg width="25" height="25" style="transform: translate(100px, 25px) scale(2)"><rect width="25" height="25" fill="green"/></svg>"##);
    assert!(is_green(&pm, 125, 50) && is_green(&pm, 102, 27) && is_green(&pm, 148, 73));
    assert!(is_blank(&pm, 10, 10), "not at the untransformed position");
}

/// `overflow` is an SVG presentation attribute (SVG 2 §6.6): it beats the
/// UA `overflow: hidden` of a nested viewport, author CSS beats it, and it
/// does nothing on HTML elements (svg_hints only).
#[test]
fn overflow_presentation_attribute_maps_on_svg_elements_only() {
    let pm = svg(r##"<svg width="10" height="10" overflow="visible"><rect width="100" height="100" fill="green"/></svg>"##);
    assert!(is_green(&pm, 50, 50), "nested svg shows its overflow");
    let pm = svg(r##"<symbol id="s" overflow="visible"><rect width="100" height="100" fill="green"/></symbol><use href="#s" width="10" height="10"/>"##);
    assert!(is_green(&pm, 50, 50), "symbol instance shows its overflow");
    let pm = render_html(r##"<!doctype html><style>body{margin:0} svg{display:block} .h{overflow:hidden}</style><svg width="200" height="100"><svg class="h" width="10" height="10" overflow="visible"><rect width="100" height="100" fill="green"/></svg></svg>"##, 200, 100);
    assert!(is_green(&pm, 5, 5) && is_blank(&pm, 50, 50), "author CSS beats the attribute");
    let mut renderer = Renderer::new();
    let doc = renderer.load_html(r##"<!doctype html><div id="d" overflow="hidden">x</div><svg id="s" width="20" height="20" overflow="visible"></svg>"##, 200.0);
    let div = doc.get_element_by_id("d").unwrap();
    let svg = doc.get_element_by_id("s").unwrap();
    assert!(matches!(doc.get_node(div).unwrap().style.box_.overflow_x, crate::types::Overflow::Visible), "HTML element unaffected");
    assert!(matches!(doc.get_node(svg).unwrap().style.box_.overflow_x, crate::types::Overflow::Visible), "outer svg takes the attribute");
}

/// `vector-effect: non-scaling-stroke` under a non-uniform scale strokes in
/// the host space: the width is the same on both axes (SVG 2 §13.6; WPT
/// svg/painting `non-scaling-stroke-non-uniform-scale`).
#[test]
fn non_scaling_stroke_keeps_its_width_under_a_non_uniform_scale() {
    let pm = svg(r##"<svg width="200" height="100" viewBox="0 0 50 50" preserveAspectRatio="none">
        <line x1="0" y1="25" x2="20" y2="25" stroke="green" stroke-width="10" vector-effect="non-scaling-stroke"/>
        <line x1="40" y1="0" x2="40" y2="50" stroke="green" stroke-width="10" vector-effect="non-scaling-stroke"/></svg>"##);
    // Horizontal: 10px tall about y=50; vertical: 10px wide about x=160.
    assert!(is_green(&pm, 40, 46) && is_green(&pm, 40, 54), "{:?}", rgb(&pm, 40, 46));
    assert!(is_blank(&pm, 40, 43) && is_blank(&pm, 40, 57));
    assert!(is_green(&pm, 156, 20) && is_green(&pm, 164, 20));
    assert!(is_blank(&pm, 152, 20) && is_blank(&pm, 168, 20), "{:?}", rgb(&pm, 152, 20));
}

/// Path data renders up to the last complete segment before an error, an
/// incomplete implicit repeat included (SVG 2 §9.5.4; WPT svg/path/
/// error-handling `render-until-error`).
#[test]
fn path_renders_up_to_the_last_complete_segment() {
    let pm = svg(r##"<path d="M 10 50 L 190 50 120 z" stroke="green" stroke-width="10"/>"##);
    assert!(is_green(&pm, 100, 50), "the complete L segment paints: {:?}", rgb(&pm, 100, 50));
}

/// `<mpath>` follows the referenced path's CSS `d` (WPT svg/path/property
/// `mpath`).
#[test]
fn mpath_follows_the_css_d_property() {
    let pm = svg(r##"<path id="p" style='d: path("M20,50 h100")' fill="none"/><circle r="5" fill="green"><animateMotion dur="10s" keyPoints="0.5;0.5" keyTimes="0;1"><mpath href="#p"/></animateMotion></circle>"##);
    assert!(is_green(&pm, 70, 50), "{:?}", rgb(&pm, 70, 50));
}

/// A singular transform (`scale(0)`) has no inverse (`raster_guard::
/// checked_invert`): the element paints nothing, is not hit, and nothing
/// panics on the way (tiny-skia's own `invert` returns infinities there).
#[test]
fn singular_transform_paints_and_hits_nothing() {
    let html = r##"<!doctype html><style>body{margin:0} div{width:100px;height:100px}
        #z{background:red;transform:scale(0)} #s{background:red;transform:scale(0,1)}</style>
        <div id="z"></div><div id="s"></div><svg width="200" height="100" style="display:block">
        <g transform="scale(0)"><rect width="200" height="100" fill="red"/></g>
        <rect width="200" height="100" fill="url(#p)"/><pattern id="p" width="10" height="10" patternUnits="userSpaceOnUse" patternTransform="scale(0)"><rect width="10" height="10" fill="red"/></pattern></svg>"##;
    let pm = render_html(html, 200, 300);
    for (x, y) in [(50, 50), (50, 150), (100, 250)] {
        assert!(!is_red(&pm, x, y), "nothing painted at {x},{y}: {:?}", rgb(&pm, x, y));
    }
    let mut renderer = Renderer::new();
    let doc = renderer.load_html(html, 200.0);
    for id in ["z", "s"] {
        let hit = doc.element_from_point(50.0, if id == "z" { 50.0 } else { 150.0 });
        assert_ne!(hit, doc.get_element_by_id(id), "{id} is not hit");
    }
}

/// A pattern takes every attribute it does not set, and its content when it
/// has none, from its `href` chain, two levels deep (SVG 2 §14.3.4; WPT
/// svg/pservers `pattern-transform-clear`); a gradient's stops and
/// attributes follow the same walk.
#[test]
fn pattern_inherits_attributes_and_content_along_its_href_chain() {
    // c → b → a: the content and units come from a, the transform from b,
    // the size from c.
    let pm = svg(r##"<pattern id="a" patternUnits="userSpaceOnUse" x="0" y="0" width="10" height="10">
          <rect width="100" height="100" fill="green"/><rect x="100" width="100" height="100" fill="red"/></pattern>
        <pattern id="b" href="#a" patternTransform="scale(0.5)"/>
        <pattern id="c" href="#b" width="200" height="100"/>
        <rect width="200" height="100" fill="url(#c)"/>"##);
    // Scaled by b's 0.5, c's 200x100 tile repeats every 100x50 device
    // pixels: green on its left half, red on its right.
    for x in [10, 40, 110, 140] { assert!(is_green(&pm, x, 25), "{x}: {:?}", rgb(&pm, x, 25)); }
    for x in [60, 90, 160] { assert!(is_red(&pm, x, 75), "{x}: {:?}", rgb(&pm, x, 75)); }
    // A gradient's stops come through two levels of templates too.
    let pm = svg(r##"<linearGradient id="g1"><stop stop-color="green"/></linearGradient>
        <linearGradient id="g2" href="#g1"/><radialGradient id="g3" href="#g2"/>
        <rect width="200" height="100" fill="url(#g3)"/>"##);
    assert!(is_green(&pm, 100, 50), "{:?}", rgb(&pm, 100, 50));
}

/// A paint server's CSS `transform` is its `gradientTransform` /
/// `patternTransform` (SVG 2 §14.2.2, §14.3.2; WPT svg/pservers
/// `gradient-transform-03`, `pattern-transform-03`).
#[test]
fn css_transform_on_a_paint_server_replaces_its_transform_attribute() {
    let pm = svg(r##"<linearGradient id="g" style="transform: scale(2)" gradientTransform="translate(5)">
          <stop offset="0" stop-color="green"/><stop offset="0.5" stop-color="green"/><stop offset="1" stop-color="red"/></linearGradient>
        <rect width="100" height="100" fill="url(#g)"/>"##);
    for (x, y) in [(5, 50), (95, 50)] {
        assert!(is_green(&pm, x, y), "gradient {x},{y}: {:?}", rgb(&pm, x, y));
    }
    let pm = svg(r##"<pattern id="p" width="100" height="100" patternUnits="userSpaceOnUse" style="transform: translate(-25px, -25px) scale(2)">
          <rect x="25" y="25" width="75" height="75" fill="red"/><rect width="75" height="75" fill="green"/></pattern>
        <rect width="100" height="100" fill="url(#p)"/>"##);
    for (x, y) in [(5, 5), (95, 95), (50, 50), (95, 5)] {
        assert!(is_green(&pm, x, y), "pattern {x},{y}: {:?}", rgb(&pm, x, y));
    }
}

/// `fill-opacity` scales a pattern's paint, whether it precedes `fill` in
/// the attributes or not, inline and standalone (SVG 2 §13.3; WPT svg/
/// pservers `pattern-opacity-01`).
#[test]
fn fill_opacity_scales_a_paint_server_in_any_attribute_order() {
    let body = r##"<pattern id="p" width="1" height="1" patternContentUnits="objectBoundingBox"><rect fill="lime" width="1" height="1"/></pattern>
        <rect width="100" height="100" fill-opacity="0.5" fill="url(#p)"/><rect x="100" width="100" height="100" fill="url(#p)" fill-opacity="0.5"/>"##;
    let pm = svg(body);
    for x in [50, 150] {
        let (r, g, b, _) = rgb(&pm, x, 50);
        assert!(r > 110 && r < 145 && g == 255 && b > 110 && b < 145, "inline {x}: {:?}", (r, g, b));
    }
    let rgba = crate::svg::rasterize_svg_to_rgba(&format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100">{body}</svg>"##), 200, 100).unwrap();
    for x in [50usize, 150] {
        let at = (50 * 200 + x) * 4;
        // Lime at half alpha (premultiplied or not).
        assert!(rgba[at] < 8 && rgba[at + 1] >= 115 && (115..=140).contains(&rgba[at + 3]), "standalone {x}: {:?}", &rgba[at..at + 4]);
    }
}

/// An element of another vocabulary inside SVG content (not through
/// `<foreignObject>`) renders nothing, `display: contents` or not (WPT
/// svg/struct `nested-svg-through-display-contents`).
#[test]
fn foreign_element_inside_svg_renders_nothing() {
    for html in [
        r##"<!doctype html><style>body{margin:0} svg{display:block}</style><svg width="200" height="100"><rect width="100" height="100" fill="green"/><h:div style="display: contents"><svg width="200" height="100"><rect x="100" width="100" height="100" fill="red"/></svg></h:div></svg>"##,
    ] {
        let pm = render_html(html, 200, 100);
        assert!(is_green(&pm, 50, 50) && !is_red(&pm, 150, 50), "{:?}", rgb(&pm, 150, 50));
    }
}

/// Under `pathLength="0"` a `startOffset` percentage is of zero length: the
/// text starts at the path's start (WPT svg/path/distance
/// `pathLength-zero-percentage`).
#[test]
fn zero_path_length_makes_start_offset_percentages_zero() {
    let render = |extra: &str| svg(&format!(r##"<path id="t" d="M 10 50 h 180" {extra}/><text font-size="30" fill="green"><textPath href="#t" startOffset="50%">II</textPath></text>"##));
    let reference = svg(r##"<path id="t" d="M 10 50 h 180"/><text font-size="30" fill="green"><textPath href="#t">II</textPath></text>"##);
    let zero = render(r#"pathLength="0""#);
    assert_eq!(zero.data(), reference.data(), "50% of a zero path length is the start");
    assert_ne!(render("").data(), reference.data(), "without pathLength 50% moves the text");
}

/// A pattern whose viewBox has a zero size paints an empty tile, not its
/// content and not the fallback (WPT svg/coordinate-systems
/// `viewBox-zero-disables-rendering-pattern`).
#[test]
fn zero_view_box_pattern_paints_nothing() {
    let pm = svg(r##"<pattern id="p" viewBox="0 0 0 100" width="200" height="100" patternUnits="userSpaceOnUse"><rect width="100" height="100" fill="red"/></pattern>
        <rect width="200" height="100" fill="url(#p) red"/>"##);
    assert!(is_blank(&pm, 50, 50), "{:?}", rgb(&pm, 50, 50));
}

/// SVG 2 §11.10, §13.3: a `<tspan>` with its own paint inside a `<text>`
/// painted with a server keeps that paint (a colour, another server or
/// `none`), instead of taking the `<text>`'s server.
#[test]
fn tspan_keeps_its_own_paint_inside_server_painted_text() {
    let pm = svg(r##"<defs><linearGradient id="g"><stop stop-color="#008000"/><stop offset="1" stop-color="#008000"/></linearGradient>
        <pattern id="p" width="10" height="10" patternUnits="userSpaceOnUse"><rect width="10" height="10" fill="blue"/></pattern></defs>
        <text x="5" y="60" font-size="40" font-family="sans-serif" fill="url(#g) red">HH<tspan fill="url(#p) red">HH</tspan><tspan fill="none">HH</tspan></text>"##);
    let count = |pred: &dyn Fn((u8, u8, u8, u8)) -> bool, x0: u32, x1: u32| (x0..x1)
        .flat_map(|x| (20..70).map(move |y| (x, y))).filter(|&(x, y)| pred(rgb(&pm, x, y))).count();
    let blue = |(r, g, b, a): (u8, u8, u8, u8)| a > 200 && b > 200 && r < 40 && g < 40;
    let green = |(r, g, b, a): (u8, u8, u8, u8)| a > 200 && g > 100 && r < 40 && b < 40;
    let any = |(r, g, b, a): (u8, u8, u8, u8)| !(a == 0 || (r > 240 && g > 240 && b > 240));
    assert!(count(&green, 0, 200) > 50, "the text's own runs take its gradient");
    assert!(count(&blue, 0, 200) > 50, "the tspan paints with its pattern, not the text's gradient");
    // The `fill="none"` tspan (the third pair, right of the second) paints nothing.
    let last_blue = (0..200).rev().find(|&x| (20..70).any(|y| blue(rgb(&pm, x, y)))).unwrap();
    assert_eq!(count(&any, last_blue + 4, 200), 0, "fill=none paints nothing");
}

/// HTML §13.2.6.5: an HTML-only tag inside inline `<svg>` content breaks
/// out of the svg (`<svg><b>` puts the `b` beside the `<svg>`), except in
/// an HTML integration point such as `foreignObject`.
#[test]
fn html_tag_breaks_out_of_inline_svg() {
    let doc = crate::parse_html("<div id=d><svg id=s><g><b id=b>x</b></g></svg>\
        <svg id=t><foreignObject><b id=kept>y</b></foreignObject></svg></div>");
    let id = |name: &str| doc.get_element_by_id(name).unwrap();
    assert_eq!(doc.parent_element(id("b")), Some(id("d")), "b breaks out beside the svg");
    assert_eq!(doc.tag_name(doc.parent_element(id("kept")).unwrap()), Some("foreignObject"));
}

/// SVG 2 §16.2: an SVG `<a>` with only `xlink:href` is still a link, so
/// `a:link` matches it after its `href` is removed (WPT svg/linking
/// `href-a-element-attr-change`).
#[test]
fn svg_a_with_only_xlink_href_is_a_link() {
    let html = r##"<!doctype html><style>body{margin:0} svg{display:block} a:link rect{fill:lime}</style>
        <svg width="100" height="100" xmlns:xlink="http://www.w3.org/1999/xlink"><a id="l" href="abc.html" xlink:href="def.html"><rect width="100" height="100" fill="red"/></a></svg>"##;
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 100.0);
    let link = doc.get_element_by_id("l").unwrap();
    doc.remove_attribute(link, "href");
    renderer.layout_engine().layout(&mut doc, 100.0);
    let mut pm = Pixmap::new(100, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let (r, g, b, _) = rgb(&pm, 50, 50);
    assert!(g > 200 && r < 40 && b < 40, "{:?}", (r, g, b));
}

/// Removing `xlink:href` through the DOM removes the SVG tree's copy too,
/// so the `<image>` stops painting (WPT svg/embedded `image-remove-href-3`).
#[test]
fn removing_xlink_href_through_the_dom_clears_the_svg_tree_copy() {
    let mut node = crate::svg::parse_inline_svg_document(
        "<svg xmlns:xlink='http://www.w3.org/1999/xlink'><image xlink:href='a.png'/></svg>").unwrap().root;
    let image = &mut node.children[0];
    assert_eq!(image.reference_href(), Some("a.png"));
    image.set_attribute("xlink:href", Some("b.png"));
    assert_eq!(image.reference_href(), Some("b.png"));
    image.set_attribute("xlink:href", None);
    assert_eq!(image.reference_href(), None);
}

/// The browser's streaming parser sets `xlink:href` as a plain attribute
/// key; `a:link` still matches such an SVG `<a>` (the rule gate reads the
/// LINK state, not an `href` attribute bit).
#[test]
fn svg_a_with_a_plain_xlink_href_key_matches_link_as_subject() {
    let html = r##"<!doctype html><style>body{margin:0} svg{display:block} a:link{fill:lime}</style>
        <svg width="100" height="100"><a id="l"><rect width="100" height="100"/></a></svg>"##;
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 100.0);
    let link = doc.get_element_by_id("l").unwrap();
    doc.set_attribute(link, "xlink:href", "def.html");
    renderer.layout_engine().layout(&mut doc, 100.0);
    let mut pm = Pixmap::new(100, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let (r, g, b, _) = rgb(&pm, 50, 50);
    assert!(g > 200 && r < 40 && b < 40, "{:?}", (r, g, b));
}

/// SVG 2 §11.4.2: a `<text>` with an `inline-size` wraps into lines that
/// wide, the first baseline at `y`, each line starting at `x`; its box
/// (client rect / getBBox) covers the lines.
#[test]
fn svg_text_with_inline_size_wraps_into_lines() {
    let html = r##"<!doctype html><style>body{margin:0} svg{display:block}</style>
        <svg width="300" height="200"><text id="t" x="10" y="30" style="inline-size:100px;font:16px sans-serif;line-height:20px">aaa bbb ccc ddd eee fff ggg hhh</text></svg>"##;
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 300.0);
    renderer.layout_engine().layout(&mut doc, 300.0);
    let id = doc.get_element_by_id("t").unwrap();
    let svg = doc.find_webcore(doc.parent_node(id)).unwrap();
    let lines = svg.svg_document.as_deref().expect("inline svg document").text_lines.get(&id)
        .map(|lines| lines.lines.iter().map(|line| (line.baseline_offset(), line.segments.clone())).collect::<Vec<_>>());
    assert!(lines.as_ref().is_some_and(|lines| lines.len() >= 3), "{lines:?}");
    let mut pm = Pixmap::new(300, 200).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let ink = |x0: u32, x1: u32, y0: u32, y1: u32| (y0..y1).any(|y| (x0..x1).any(|x| rgb(&pm, x, y).0 < 128));
    assert!(ink(10, 110, 18, 32), "first line");
    assert!(ink(10, 110, 38, 52), "second line");
    assert!(ink(10, 110, 58, 72), "third line");
    assert!(!ink(120, 300, 0, 200), "nothing past the inline size");
    let text_box = doc.find_webcore(id).and_then(|node| node.layout.svg_text_box()).expect("text box");
    assert!(text_box.w <= 100.5 && text_box.h >= 55.0, "{text_box:?}");
}

#[test]
fn wrapped_svg_text_percentages_use_the_nearest_viewport() {
    for (viewport, x, y, inline_size) in [
        ("width='180' height='120' viewBox='0 0 90 60'", 18, 15, 45),
        ("width='100' height='80' style='width:200px;height:160px'", 20, 20, 50),
        ("width='50%' height='calc(10% + 56px)'", 30, 20, 75),
    ] {
        let html = format!(r#"<!doctype html><style>
            text {{ font: 16px/20px sans-serif }}
            </style><svg width="300" height="240" viewBox="0 0 300 240"><g><svg {viewport}>
            <text id="percent" x="20%" y="25%" style="inline-size:50%">One two three four five six seven eight</text>
            <text id="scalar" x="{x}" y="{y}" style="inline-size:{inline_size}px">One two three four five six seven eight</text>
            </svg></g></svg>"#);
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html(&html, 300.0);
        renderer.layout_engine().layout(&mut doc, 300.0);
        let percent = doc.get_element_by_id("percent").unwrap();
        let scalar = doc.get_element_by_id("scalar").unwrap();
        let expected = doc.svg_get_bbox(scalar);
        assert!(expected.w > 0.0 && expected.h > 20.0, "{viewport} {expected:?}");
        assert_eq!(doc.svg_get_bbox(percent), expected, "{viewport}");
        let expected = doc.get_bounding_client_rect(scalar).unwrap();
        assert!(expected.w > 0.0 && expected.h > 20.0, "{viewport} {expected:?}");
        assert_eq!(doc.get_bounding_client_rect(percent), Some(expected), "{viewport}");
    }
}

/// SVG 2 §8.10: text stroke geometry uses the undashed outline and keeps
/// the text's full glyph cells as its fill geometry.
#[test]
fn svg_text_stroke_bounds_include_miters_and_ignore_dash_and_opacity() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(r#"<!doctype html><style>
        #stroke text { font: 72px sans-serif; fill: none; stroke: black; stroke-width: 48px }
        #stroke .compact { font: 48px monospace }
        </style><svg id="stroke" width="350" height="310">
          <text id="miter" x="90" y="125" stroke-linejoin="miter" stroke-miterlimit="12">V</text>
          <text id="bevel" x="90" y="125" stroke-linejoin="bevel">V</text>
          <text id="dash" x="90" y="125" stroke-linejoin="miter" stroke-miterlimit="12"
            stroke-dasharray="1 200" stroke-dashoffset="50" stroke-opacity="0">V</text>
          <text id="no-stroke" x="90" y="125" style="stroke: none">V</text>
          <text id="transparent" x="90" y="125" stroke-linejoin="miter" stroke-miterlimit="12"
            style="stroke: transparent">V</text>
          <g style="stroke: none">
            <text id="inherited" x="90" y="125" style="stroke: inherit">V</text>
            <text id="overridden" x="90" y="125" stroke-linejoin="miter" stroke-miterlimit="12"
              style="stroke: inherit; stroke-color: transparent">V</text>
          </g>
          <text id="span-stroke" x="90" y="125" style="stroke: none"><tspan stroke="black"
            stroke-linejoin="miter" stroke-miterlimit="12">V</tspan></text>
          <text id="compact" class="compact" x="90" y="125" stroke-linejoin="bevel">V</text>
        </svg><svg id="plain" width="100" height="80"><text x="10" y="35">V</text></svg>"#, 350.0, 310.0);
    let id = |id| doc.get_element_by_id(id).unwrap();
    let fill = doc.svg_get_bbox(id("miter"));
    let miter = doc.svg_get_stroke_bbox(id("miter"));
    let bevel = doc.svg_get_stroke_bbox(id("bevel"));
    assert!(fill.w > 20.0 && fill.h > 50.0, "{fill:?}");
    assert_eq!(fill, doc.svg_get_bbox(id("bevel")));
    assert_eq!(fill, doc.svg_get_stroke_bbox(id("no-stroke")));
    assert_eq!(fill, doc.svg_get_stroke_bbox(id("inherited")));
    assert_eq!(miter, doc.svg_get_stroke_bbox(id("transparent")));
    assert_eq!(miter, doc.svg_get_stroke_bbox(id("overridden")));
    assert_eq!(miter, doc.svg_get_stroke_bbox(id("dash")));
    assert_eq!(miter, doc.svg_get_stroke_bbox(id("span-stroke")));
    assert!(miter.bottom() > bevel.bottom() + 1.0, "{miter:?} {bevel:?}");

    let plain = doc.find_webcore(id("plain")).unwrap().svg_document.as_deref().unwrap();
    assert!(plain.projected_text_geometry.is_none());
    let compact = doc.svg_get_stroke_bbox(id("compact"));
    assert_ne!(compact, bevel);
    let target = id("miter");
    doc.set_attribute(target, "stroke-linejoin", "bevel");
    renderer.layout_engine().layout(&mut doc, 350.0);
    assert_eq!(doc.svg_get_stroke_bbox(target), bevel);
    doc.set_attribute(target, "class", "compact");
    renderer.layout_engine().layout(&mut doc, 350.0);
    assert_eq!(doc.svg_get_stroke_bbox(target), compact);
    doc.set_style_property(target, "stroke", "none");
    renderer.layout_engine().layout(&mut doc, 350.0);
    assert_eq!(doc.svg_get_stroke_bbox(target), doc.svg_get_bbox(target));
    doc.set_style_property(target, "stroke-color", "transparent");
    renderer.layout_engine().layout(&mut doc, 350.0);
    assert_eq!(doc.svg_get_stroke_bbox(target), compact);
}

/// An SVG client rectangle contains every ancestor's viewport transform,
/// while getBBox still reports the shape in its own SVG user space.
#[test]
fn nested_svg_client_rects_apply_ancestor_viewbox_transforms() {
    use crate::types::Rect;
    let mut renderer = Renderer::new();
    for (markup, bounds, local) in [
        (
            r#"<svg x="20" y="30" width="180" height="120" viewBox="10 20 60 60" preserveAspectRatio="none">
                <svg x="15" y="30" width="30" height="20" viewBox="5 6 15 10" preserveAspectRatio="none">
                    <rect id="shape" x="6" y="7" width="5" height="4"/>
                </svg>
            </svg>"#,
            Rect::new(41.0, 54.0, 30.0, 16.0),
            Rect::new(6.0, 7.0, 5.0, 4.0),
        ),
        (
            r#"<svg x="20" y="30">
                <svg x="10" y="12" width="calc(50% + 30px)" viewBox="0 0 90 120" preserveAspectRatio="none">
                    <rect id="shape" x="11" y="13" width="17" height="21"/>
                </svg>
            </svg>"#,
            Rect::new(52.0, 68.0, 34.0, 42.0),
            Rect::new(11.0, 13.0, 17.0, 21.0),
        ),
        (
            r#"<svg x="20" y="30" width="80" height="60" transform="scale(2)">
                <rect id="shape" x="11" y="13" width="17" height="21"/>
            </svg>"#,
            Rect::new(62.0, 86.0, 34.0, 42.0),
            Rect::new(11.0, 13.0, 17.0, 21.0),
        ),
    ] {
        let page = format!(r#"<!doctype html><style>body {{ margin: 0 }} svg {{ display: block }}</style>
            <svg width="300" height="240" viewBox="0 0 300 240">{markup}</svg>"#);
        let doc = renderer.load_html_vp(&page, 300.0, 240.0);
        let shape = doc.get_element_by_id("shape").unwrap();
        assert_eq!(doc.svg_get_bbox(shape), local);
        assert_eq!(doc.get_client_rects(shape), vec![bounds]);
        assert_eq!(doc.get_bounding_client_rect(shape), Some(bounds));
        assert_eq!(doc.element_from_point(bounds.x + 2.0, bounds.y + 2.0), Some(shape));
    }
}

fn wrapped_svg_ink(svg: &str) -> (Pixmap, Option<crate::types::Rect>) {
    let html = format!("<!doctype html><style>body{{margin:0}} svg{{display:block}}</style>{svg}");
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(&html, 300.0);
    renderer.layout_engine().layout(&mut doc, 300.0);
    let mut pm = Pixmap::new(300, 300).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let id = doc.get_element_by_id("t").unwrap();
    let text_box = doc.find_webcore(id).and_then(|node| node.layout.svg_text_box());
    (pm, text_box)
}

fn has_ink(pm: &Pixmap, x0: u32, x1: u32, y0: u32, y1: u32) -> bool {
    (y0..y1).any(|y| (x0..x1).any(|x| rgb(pm, x, y).0 < 128))
}

/// SVG 2 §11.4.2: right-to-left wrapped text starts at `x` (its right
/// end, `text-anchor: start`) and wraps into lines below.
#[test]
fn rtl_svg_text_with_inline_size_wraps_from_its_right_end() {
    let (pm, text_box) = wrapped_svg_ink(r##"<svg width="300" height="300"><text id="t" x="250" y="30" direction="rtl" style="inline-size:100px;font:16px sans-serif;line-height:20px;direction:rtl">aaa bbb ccc ddd eee fff ggg hhh</text></svg>"##);
    assert!(has_ink(&pm, 150, 250, 18, 32) && has_ink(&pm, 150, 250, 38, 52), "two lines left of x");
    assert!(!has_ink(&pm, 252, 300, 0, 300) && !has_ink(&pm, 0, 140, 0, 300), "within the inline size before x");
    let text_box = text_box.expect("text box");
    assert!(text_box.x >= 149.0 && text_box.x + text_box.w <= 250.5, "{text_box:?}");
}

/// SVG 2 §11.4.2 + §11.7.2: vertical (`tb-rl`) wrapped text runs down from
/// (x, y) and its lines progress leftwards.
#[test]
fn vertical_svg_text_with_inline_size_wraps_into_columns() {
    let (pm, text_box) = wrapped_svg_ink(r##"<svg width="300" height="300"><text id="t" x="200" y="20" style="writing-mode:vertical-rl;inline-size:100px;font:16px sans-serif;line-height:20px">aaa bbb ccc ddd eee fff ggg hhh</text></svg>"##);
    assert!(has_ink(&pm, 192, 208, 20, 120), "first column on x");
    assert!(has_ink(&pm, 172, 188, 20, 120), "second column 20px left");
    assert!(!has_ink(&pm, 0, 300, 125, 300), "nothing past the inline size");
    let text_box = text_box.expect("text box");
    assert!(text_box.h <= 100.5 && text_box.w >= 35.0, "{text_box:?}");
}

/// A wrapped vertical block stacks columns along the writing mode's
/// block flow direction, both in paint and in the local geometry.
#[test]
fn wrapped_svg_text_columns_follow_their_writing_mode() {
    for (mode, second_x, y) in [
        ("vertical-lr", 170, 20),
        ("vertical-rl", 130, 20),
        ("sideways-lr", 170, 120),
        ("sideways-rl", 130, 20),
    ] {
        for (wrapping, text) in [("white-space:pre-line", "aaa\nbbb"), ("inline-size:35px", "aaa bbb")] {
            let markup = format!(r#"<svg width="300" height="300">
                <text id="t" x="150" y="{y}" style="font:16px/20px sans-serif;writing-mode:{mode};{wrapping}">{text}</text>
                </svg>"#);
            let (pixmap, text_box) = wrapped_svg_ink(&markup);
            assert!(has_ink(&pixmap, 142, 158, 0, 300), "{mode} first column");
            assert!(has_ink(&pixmap, second_x - 8, second_x + 8, 0, 300), "{mode} second column");
            let opposite_x = 300 - second_x;
            assert!(!has_ink(&pixmap, opposite_x - 8, opposite_x + 8, 0, 300), "{mode} opposite column");
            let text_box = text_box.expect("wrapped text box");
            let expected_center = (150 + second_x) as f32 / 2.0;
            assert!((text_box.x + text_box.w / 2.0 - expected_center).abs() < 0.05,
                "{mode} {wrapping}: {text_box:?}");
        }
    }
}

/// The first x/y entries set the wrapped area's origin.
#[test]
fn auto_wrapped_svg_text_uses_only_the_initial_absolute_position() {
    let render = |attributes: &str| {
        wrapped_svg_ink(&format!(r#"<svg width="300" height="160">
            <text id="t" {attributes} style="inline-size:45px;font:16px/20px sans-serif">One two three</text>
            </svg>"#))
    };
    let (expected_pixels, expected_box) = render(r#"x="32" y="34""#);
    assert!(expected_box.is_some_and(|rect| rect.h >= 40.0));
    assert!(has_ink(&expected_pixels, 32, 77, 20, 100));
    let (pixels, text_box) = render(r#"x="2em 180" y="calc(20% + 2px) 110""#);
    assert_eq!(text_box, expected_box);
    assert_eq!(pixels.data(), expected_pixels.data());
}

/// Auto-wrapped text ignores relative offsets, rotations and length adjustment.
#[test]
fn auto_wrapped_svg_text_ignores_relative_position_and_length_adjustment() {
    let render = |root_attributes: &str, span_attributes: &str| {
        wrapped_svg_ink(&format!(r#"<svg width="300" height="160">
            <text id="t" x="40" y="30" {root_attributes} style="inline-size:45px;font:16px/20px sans-serif">One <tspan {span_attributes}>two three</tspan></text>
            </svg>"#))
    };
    let (expected_pixels, expected_box) = render("", "");
    assert!(expected_box.is_some_and(|rect| rect.h >= 40.0));
    assert!(has_ink(&expected_pixels, 40, 85, 38, 72));
    for attributes in [
        r#"dx="25" dy="12" rotate="35""#,
        r#"textLength="115" lengthAdjust="spacingAndGlyphs""#,
    ] {
        for (root, span) in [(attributes, ""), ("", attributes)] {
            let (pixels, text_box) = render(root, span);
            assert_eq!(text_box, expected_box, "{attributes}");
            assert_eq!(pixels.data(), expected_pixels.data(), "{attributes}");
        }
    }
}

/// The first rendered tspan can supply a root's missing axis.
#[test]
fn auto_wrapped_svg_text_uses_the_first_rendered_tspan_coordinates() {
    let render = |root: &str, content: &str| {
        wrapped_svg_ink(&format!(r#"<svg width="300" height="160">
            <text id="t" {root} style="inline-size:85px;font:16px/20px sans-serif">{content}</text>
            </svg>"#))
    };
    let span = r#"<tspan style="font-size:20px">One two three</tspan>"#;
    let expected = render(r#"x="40" y="40""#, span);
    assert!(expected.1.is_some_and(|rect| rect.h >= 35.0));
    assert!(has_ink(&expected.0, 40, 125, 46, 75));
    let child_origin = render(r#"x="40""#,
        r#"<tspan x="185" y="130"> </tspan><tspan x="180" y="2em" style="font-size:20px">One two three</tspan>"#);
    assert_eq!(child_origin.1, expected.1);
    assert_eq!(child_origin.0.data(), expected.0.data());

    let expected = render(r#"x="40" y="40""#, "One <tspan>two three four</tspan>");
    let later_position = render(r#"x="40" y="40""#, r#"One <tspan x="210" y="110">two three four</tspan>"#);
    assert_eq!(later_position.1, expected.1);
    assert_eq!(later_position.0.data(), expected.0.data());
}

/// The straight vertical text turn does not rotate the referenced path.
#[test]
fn sideways_vertical_text_path_follows_svg_user_coordinates() {
    let render = |mode: &str| {
        render_html(&format!(r##"<!doctype html><style>body {{ margin: 0 }} svg {{ display: block }}</style>
            <svg width="320" height="140">
                <defs><path id="route" d="M 30 75 H 280"/></defs>
                <g transform="translate(10 5)">
                    <text style="font:24px sans-serif;dominant-baseline:central;{mode}">
                        <textPath href="#route">Along the path</textPath>
                    </text>
                </g>
            </svg>"##), 320, 140)
    };
    let expected = render("writing-mode:horizontal-tb");
    assert!(has_ink(&expected, 40, 230, 60, 100));
    let vertical = render("writing-mode:vertical-rl;text-orientation:sideways");
    assert_eq!(vertical.data(), expected.data());
}

/// An absolute RTL position list stays tied to source characters in a tspan.
#[test]
fn split_rtl_svg_position_lists_bind_x_and_dx_to_logical_characters() {
    let render = |content: &str| {
        render_html(&format!(r#"<!doctype html><style>
            body {{ margin: 0 }} svg {{ display: block }}
            text {{ font: 28px sans-serif; direction: rtl; text-anchor: end }}
            </style><svg width="300" height="160">{content}</svg>"#), 300, 160)
    };
    for (offsets, [a, b, c, d]) in [
        ("", [30, 80, 130, 180]),
        (r#"dx="2 5 -6 7""#, [32, 85, 124, 187]),
    ] {
        let split = render(&format!(r#"<text x="30 80 130 180" y="60" {offsets}>א<tspan fill="purple">בג</tspan>ד</text>"#));
        let expected = render(&format!(r#"<text x="{a}" y="60">א</text><text x="{b}" y="60" fill="purple">ב</text><text x="{c}" y="60" fill="purple">ג</text><text x="{d}" y="60">ד</text>"#));
        assert!(has_ink(&expected, 30, 65, 30, 70));
        assert_eq!(split.data(), expected.data(), "{offsets}");
    }
}

/// Upright text on a straight downward path uses vertical glyph cells.
#[test]
fn upright_svg_text_path_uses_vertical_cell_advances() {
    let render = |contents: &str| {
        render_html(&format!(r#"<!doctype html><style>
            body {{ margin: 0 }} svg {{ display: block }}
            text {{ font: 24px sans-serif; writing-mode: vertical-rl;
                text-orientation: upright; dominant-baseline: central }}
            </style><svg width="220" height="170">{contents}</svg>"#), 220, 170)
    };
    let inline = render(r#"<text x="100" y="28">ABCD</text>"#);
    assert!(has_ink(&inline, 85, 120, 94, 124));
    let on_path = render(r##"<defs><path id="route" d="M 100 28 V 142"/></defs>
        <text><textPath href="#route">ABCD</textPath></text>"##);
    assert_eq!(on_path.data(), inline.data());
}

/// CSS bidi scopes affect visual order along horizontal and sideways paths.
#[test]
fn svg_text_path_respects_a_descendant_bidi_override() {
    let render = |mode: &str, route: &str, content: &str| {
        render_html(&format!(r##"<!doctype html><style>
            body {{ margin: 0 }} svg {{ display: block }}
            text {{ font: 26px monospace; dominant-baseline: central; {mode} }}
            .reverse {{ direction: rtl; unicode-bidi: bidi-override }}
            </style><svg width="220" height="170">
                <defs><path id="route" d="{route}"/></defs>
                <text><textPath href="#route">{content}</textPath></text>
            </svg>"##), 220, 170)
    };
    for (mode, route) in [
        ("writing-mode: horizontal-tb", "M 32 70 H 205"),
        ("writing-mode: vertical-rl; text-orientation: sideways", "M 100 28 V 146"),
    ] {
        let scoped = render(mode, route, r#"A<tspan class="reverse">BC</tspan>D"#);
        let reordered = render(mode, route, "ACBD");
        assert_eq!(scoped.data(), reordered.data(), "{mode}");
    }
}

/// A scope's bidi controls do not change the source range of ::first-letter.
#[test]
fn svg_text_path_bidi_override_keeps_first_letter_in_logical_order() {
    for scope in ["textPath", "text"] {
        let pm = render_html(&format!(r##"<!doctype html><style>
            body {{ margin: 0 }} svg {{ display: block }}
            text {{ font: 26px monospace }}
            text::first-letter {{ fill: red }}
            {scope} {{ direction: rtl; unicode-bidi: bidi-override }}
            </style><svg width="220" height="170">
                <defs><path id="route" d="M 32 70 H 205"/></defs>
                <text><textPath href="#route">ABCD</textPath></text>
            </svg>"##), 220, 170);
        let red = |x| (38..75).any(|y| {
            let (r, g, b, _) = rgb(&pm, x, y);
            r > g.saturating_add(80) && r > b.saturating_add(80)
        });
        assert!(!(32..75).any(red), "{scope}");
        assert!((76..102).any(red), "{scope}");
    }
}

/// All-upright text keeps the source order even with declared RTL direction.
#[test]
fn upright_svg_text_path_uses_ltr_order_for_mixed_direction_characters() {
    let render = |contents: &str| {
        render_html(&format!(r#"<!doctype html><style>
            body {{ margin: 0 }} svg {{ display: block }}
            text {{ font: 24px sans-serif; writing-mode: vertical-rl;
                text-orientation: upright; dominant-baseline: central }}
            </style><svg width="220" height="170">{contents}</svg>"#), 220, 170)
    };
    let path = render(r##"<defs><path id="route" d="M 100 28 V 146"/></defs>
        <text style="direction:rtl"><textPath href="#route">AאבD</textPath></text>"##);
    let expected = render(r#"<text x="100" y="28">A</text><text x="100" y="52">א</text>
        <text x="100" y="76">ב</text><text x="100" y="100">D</text>"#);
    assert!(has_ink(&expected, 85, 120, 80, 114));
    assert_eq!(path.data(), expected.data());
}

/// SVG 2 §11.4.1: pre-formatted text (no inline size) starts a new line
/// at each preserved line break.
#[test]
fn preformatted_svg_text_breaks_at_preserved_newlines() {
    let (pm, _) = wrapped_svg_ink("<svg width=\"300\" height=\"300\"><text id=\"t\" x=\"10\" y=\"30\" style=\"white-space:pre-line;font:16px sans-serif;line-height:20px\">aaa\nbbb</text></svg>");
    assert!(has_ink(&pm, 10, 60, 18, 32) && has_ink(&pm, 10, 60, 38, 52), "two lines");
    assert!(!has_ink(&pm, 60, 300, 0, 300), "the second word is not on the first line");
}

/// SVG 2 §13.4: `context-fill` in a `<use>` instance paints with the
/// `<use>`'s fill resolved against the `<use>`'s box, the instance's
/// geometry (font-relative lengths in the instance's font), not the
/// original element's.
#[test]
fn context_fill_in_a_use_instance_takes_the_instance_box() {
    let (pm, _) = wrapped_svg_ink(r##"<svg width="300" height="300"><defs style="font-size:16px">
        <linearGradient id="g"><stop offset="0.5" stop-color="lime"/><stop offset="0.5" stop-color="blue"/></linearGradient>
        <rect id="r" width="10em" height="100" fill="context-fill"/></defs>
        <use id="t" href="#r" fill="url(#g)" style="font-size:8px"/></svg>"##);
    let (r, g, b, _) = rgb(&pm, 20, 50);
    assert!(g > 200 && r < 40 && b < 40, "left half lime {:?}", (r, g, b));
    let (r, g, b, _) = rgb(&pm, 60, 50);
    assert!(b > 200 && r < 40 && g < 40, "right half of the 80px instance blue {:?}", (r, g, b));
}

/// SVG 2 §11.7.2/§11.8.2: a `<tspan>`'s absolute `x`/`y` in vertical text
/// are user-space coordinates (WPT svg `text-inline-size-201-ref` group 1:
/// a `tb-rl` `<text>` positioned only by its tspans drew off-canvas).
#[test]
fn vertical_tspan_positions_are_user_space_coordinates() {
    let (pm, _) = wrapped_svg_ink(r##"<svg width="300" height="300"><text id="t" style="writing-mode:tb-rl;font:16px sans-serif"><tspan x="100" y="20">abc</tspan><tspan x="200" y="150">def</tspan></text></svg>"##);
    assert!(has_ink(&pm, 90, 110, 20, 60), "first tspan runs down from (100, 20)");
    assert!(has_ink(&pm, 190, 210, 150, 190), "second tspan runs down from (200, 150)");
    assert!(!has_ink(&pm, 0, 80, 0, 300), "nothing left of the columns");
}

/// SVG 2 §5.13: `currentTranslate` pans a standalone SVG document's root
/// (WPT css-masking `mask-nested-clip-path-panning-001`); an inline `<svg>`
/// in HTML has no current view.
#[test]
fn current_translate_pans_a_standalone_svg_document() {
    let markup = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect x="100" width="50" height="50" fill="lime"/></svg>"##;
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_svg_document_with_base(markup, "file:///t.svg", 200.0, 100.0);
    let root = doc.document_element().unwrap();
    assert!(doc.set_svg_current_translate(root, -75.0, 0.0));
    renderer.layout_engine().layout(&mut doc, 200.0);
    let mut pm = Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let (r, g, b, _) = rgb(&pm, 40, 25);
    assert!(g > 200 && r < 40 && b < 40, "panned left by 75 {:?}", (r, g, b));
    assert!(rgb(&pm, 120, 25).1 > 200 && rgb(&pm, 120, 25).0 > 200, "old place is empty");
    let mut html = renderer.load_html("<svg id=s width=10 height=10></svg>", 100.0);
    let svg = html.get_element_by_id("s").unwrap();
    assert!(!html.set_svg_current_translate(svg, 5.0, 5.0));
}

/// css-writing-modes-4 §5.1: `text-orientation: upright` stands Latin
/// letters upright in vertical SVG text, each in a 1em cell; `mixed`
/// keeps them sideways at their horizontal advance.
#[test]
fn upright_text_orientation_stands_latin_upright_in_vertical_svg_text() {
    let svg = |orientation: &str| format!(r##"<svg width="300" height="300"><text id="t" x="100" y="20" style="writing-mode:vertical-rl;text-orientation:{orientation};font:16px sans-serif">TTTT</text></svg>"##);
    let (upright, _) = wrapped_svg_ink(&svg("upright"));
    let (mixed, _) = wrapped_svg_ink(&svg("mixed"));
    assert!(has_ink(&upright, 90, 110, 70, 84), "four 16px cells reach y 84");
    assert!(!has_ink(&mixed, 90, 110, 70, 84), "sideways Latin is shorter");
}

#[test]
fn svg_text_path_geometry_uses_positioned_glyph_cells() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(r##"<!doctype html><style>
        body { margin: 0 }
        svg { display: block }
        text { font: 12px monospace }
        </style><svg width="240" height="160" viewBox="0 0 120 80">
            <defs><path id="track" d="M5 40H110"/></defs>
            <text id="plain" x="30" y="40">AB</text>
            <g id="path-group"><text id="on-path" fill="none">
                <textPath href="#track" startOffset="25">AB</textPath></text></g>
        </svg>"##, 240.0, 160.0);
    let plain = doc.get_element_by_id("plain").unwrap();
    let on_path = doc.get_element_by_id("on-path").unwrap();
    let track = doc.get_element_by_id("track").unwrap();
    let group = doc.get_element_by_id("path-group").unwrap();
    let equal = |actual: crate::types::Rect, expected: crate::types::Rect| {
        for (a, b) in [(actual.x, expected.x), (actual.y, expected.y),
            (actual.w, expected.w), (actual.h, expected.h)]
        {
            assert!((a - b).abs() < 0.02, "actual {actual:?}, expected {expected:?}");
        }
    };
    let cell = doc.svg_get_bbox(plain);
    let client = doc.get_bounding_client_rect(plain).unwrap();
    let path_cell = doc.svg_get_bbox(on_path);
    let path_client = doc.get_bounding_client_rect(on_path);
    assert!(cell.w > 10.0 && cell.h > 0.0);
    equal(path_cell, cell);
    equal(path_client.unwrap(), client);
    equal(doc.svg_get_stroke_bbox(on_path), cell);
    equal(doc.svg_get_bbox(group), cell);
    equal(doc.get_bounding_client_rect(group).unwrap(), client);

    doc.set_attribute(track, "transform", "translate(8 5)");
    renderer.layout_engine().layout(&mut doc, 240.0);
    equal(doc.svg_get_bbox(on_path), crate::types::Rect::new(cell.x + 8.0, cell.y + 5.0, cell.w, cell.h));
    equal(doc.get_bounding_client_rect(on_path).unwrap(),
        crate::types::Rect::new(client.x + 16.0, client.y + 10.0, client.w, client.h));
}

/// Inherited visited color affects SVG currentColor paint while DOM
/// geometry and computed color keep their ordinary values.
#[test]
fn svg_current_color_uses_the_visited_link_paint_variant_only() {
    let mut renderer = Renderer::new();
    let mut render_link = |href: &str| {
        let markup = format!(r#"<!doctype html><style>
            body {{ margin: 0; background: white }}
            a {{ color: red; display: block }}
            a:visited {{ color: green }}
            .alpha {{ color: rgba(255, 0, 0, 0.5) }}
            a:visited .alpha {{ color: rgba(0, 128, 0, 0.25) }}
            div {{ box-sizing: border-box; width: 40px; height: 40px; border: 20px solid currentColor }}
            svg {{ display: block }}
            </style><a href="{href}"><div></div><svg width="240" height="40">
                <defs><pattern id="ordinary" patternUnits="userSpaceOnUse" width="40" height="40">
                    <rect width="40" height="40" fill="currentColor"/>
                </pattern></defs>
                <rect id="inherited" width="40" height="40" fill="currentColor"/>
                <rect x="40" width="40" height="40" style="color:blue" fill="currentColor"/>
                <rect x="80" width="40" height="40" class="alpha" fill="currentColor"/>
                <rect x="120" width="40" height="40" fill="rgba(0, 128, 0, 0.5)"/>
                <g style="filter: opacity(1)">
                    <rect x="160" width="40" height="40" fill="currentColor"/>
                </g>
                <rect x="200" width="40" height="40" fill="url(#ordinary)"/>
            </svg></a>"#);
        let mut doc = renderer.load_html_with_base(&markup, "http://example.test/page.html", 240.0, 80.0);
        let mut pixmap = Pixmap::new(240, 80).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let id = doc.get_element_by_id("inherited").unwrap();
        let colors = [20, 60, 100, 140, 180, 220].map(|x| rgb(&pixmap, x, 60));
        let html_color = rgb(&pixmap, 10, 10);
        (html_color, colors, doc.computed_style_property_current(id, "color"),
            doc.get_bounding_client_rect(id))
    };
    let red = (255, 0, 0, 255);
    let green = (0, 128, 0, 255);
    let blue = (0, 0, 255, 255);
    let (ordinary_html, unvisited, ordinary_color, ordinary_bounds) = render_link("other.html");
    let (visited_html, visited, visited_color, visited_bounds) = render_link("");
    assert_eq!(ordinary_html, red);
    assert_eq!(visited_html, green, "the HTML control must paint with the visited color");
    assert_eq!(unvisited[..2], [red, blue]);
    assert_eq!(visited[..2], [green, blue], "direct fill uses the visited color through inheritance");
    assert_ne!(unvisited[2], unvisited[3]);
    assert_eq!(visited[2], unvisited[3], "a local visited color keeps ordinary alpha");
    assert_eq!(visited[3], unvisited[3], "an explicit fill keeps its ordinary color");
    assert_eq!(unvisited[4..], [red, red]);
    assert_eq!(visited[4..], unvisited[4..], "filter and pattern sources use ordinary color");
    assert_eq!(visited_color, ordinary_color);
    assert_eq!(visited_bounds, ordinary_bounds);
}

/// SVG 2 §5.13: `currentScale` zooms a standalone SVG document's root
/// (WPT svg/struct `currentScale`); an inline `<svg>` keeps scale 1.
#[test]
fn current_scale_zooms_a_standalone_svg_document() {
    let markup = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><rect width="200" height="200" fill="lime"/></svg>"##;
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_svg_document_with_base(markup, "file:///t.svg", 200.0, 200.0);
    let root = doc.document_element().unwrap();
    assert!(doc.set_svg_current_scale(root, 0.5));
    assert_eq!(doc.svg_current_scale(root), 0.5);
    renderer.layout_engine().layout(&mut doc, 200.0);
    let mut pm = Pixmap::new(200, 200).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    assert!(rgb(&pm, 50, 50).1 > 200 && rgb(&pm, 50, 50).0 < 40, "inside the half-size square");
    assert!(rgb(&pm, 150, 150).0 > 200, "outside it is empty");
    let mut html = renderer.load_html("<svg id=s width=10 height=10></svg>", 100.0);
    let svg = html.get_element_by_id("s").unwrap();
    assert!(!html.set_svg_current_scale(svg, 2.0));
    assert_eq!(html.svg_current_scale(svg), 1.0);
}

/// SVG 1.1 §15.3: a `<filter>` without primitives uses those of the filter
/// its `href` names, `href` over `xlink:href` (WPT svg/linking
/// `href-filter-element`); href whitespace is stripped (URL §4.4).
#[test]
fn filter_href_template_and_url_whitespace() {
    // A standalone SVG document, as the WPT tests are.
    let markup = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100" height="100">
        <filter id="none"><feFlood flood-color="blue"/></filter>
        <filter id="lime"><feFlood flood-color="lime"/></filter>
        <filter id="c" href=" #lime " xlink:href="#none"/>
        <rect width="50" height="50" fill="red" filter="url(#c)"/>
        <rect id="r" y="50" width="50" height="50" fill="red"/><use x="50" href=" #r "/></svg>"##;
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_svg_document_with_base(markup, "file:///t.svg", 100.0, 100.0);
    renderer.layout_engine().layout(&mut doc, 100.0);
    let mut pm = Pixmap::new(100, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let (r, g, b, _) = rgb(&pm, 25, 25);
    assert!(g > 200 && r < 40 && b < 40, "href template {:?}", (r, g, b));
    let (r, g, _, _) = rgb(&pm, 75, 75);
    assert!(r > 200 && g < 40, "a ` #r ` href names #r {:?}", (r, g));
}

/// SMIL 3 §3.6.4: a `<stop>`'s animated `stop-color` overrides the cascaded
/// value (WPT svg/animations `stop-animation-01`).
#[test]
fn animated_stop_color_overrides_the_cascade() {
    let svg = r##"<svg width="100" height="100" style="--n:100"><linearGradient id="g"><stop stop-color="red"><set attributeName="stop-color" to="lime" fill="freeze"/></stop></linearGradient>
        <rect id="t" width="50" height="50" fill="url(#g)"/></svg>"##;
    let (pm, _) = wrapped_svg_ink(svg);
    let (r, g, _, _) = rgb(&pm, 25, 25);
    assert!(g > 200 && r < 40, "animated stop {:?}", (r, g));
}
