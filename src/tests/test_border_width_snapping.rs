//! css-values-4 §"snap a length as a line width": `border-*-width`,
//! `outline-width` and `column-rule-width` compute to whole device pixels
//! (css-backgrounds-3 §border-width), so layout and paint agree with
//! Chrome 154 (`$S/p3d/bw.html` at device scale 1 and 2).

use crate::html::parse_html;
use crate::layout::LayoutEngine;

#[test]
fn snap_as_line_width_follows_css_values_4() {
    use crate::css::apply::snap_as_line_width;
    for (px, dpr, expected) in [(7.5, 1.0, 7.0), (1.5, 1.0, 1.0), (0.5, 1.0, 1.0), (0.2, 1.0, 1.0),
        (1.9, 1.0, 1.0), (2.25, 1.0, 2.0), (0.0, 1.0, 0.0), (3.0, 1.0, 3.0),
        (7.5, 2.0, 7.5), (0.2, 2.0, 0.5), (1.9, 2.0, 1.5), (0.75, 2.0, 0.5), (2.25, 2.0, 2.0)] {
        assert_eq!(snap_as_line_width(px, dpr), expected, "{px}px at {dpr}x");
    }
}

#[test]
fn border_outline_and_rule_widths_compute_to_device_pixels_like_chrome() {
    for (width, expected, offset_width) in [("7.5px", "7px", 114.0), ("1.5px", "1px", 102.0),
        ("0.5px", "1px", 102.0), ("0.2px", "1px", 102.0), ("1.9px", "1px", 102.0),
        ("2.25px", "2px", 104.0), ("calc(1.5px + 0.2em)", "3px", 106.0), ("0.05em", "1px", 102.0)] {
        let mut doc = parse_html(&format!("<div id=b style='border:{width} solid;width:100px;outline:{width} solid;\
            columns:2;column-rule:{width} solid;font-size:10px'></div>"));
        LayoutEngine::new().layout(&mut doc, 800.0);
        let id = doc.get_element_by_id("b").unwrap();
        for property in ["border-top-width", "border-left-width", "outline-width", "column-rule-width"] {
            assert_eq!(doc.computed_style_property(id, property), expected, "{property} for {width}");
        }
        let r = doc.get_bounding_client_rect(id).unwrap();
        assert_eq!(r.w, offset_width, "border box for {width}");
    }
}

#[test]
fn border_widths_snap_to_half_pixels_at_device_scale_two() {
    // Chrome 154 at --force-device-scale-factor=2.
    for (width, expected) in [("7.5px", "7.5px"), ("0.2px", "0.5px"), ("1.9px", "1.5px"), ("0.75px", "0.5px")] {
        let mut doc = parse_html(&format!("<div id=b style='border:{width} solid;width:100px;height:10px'></div>"));
        doc.device_pixel_ratio = 2.0;
        let mut engine = LayoutEngine::new();
        engine.scale = 2.0;
        engine.layout(&mut doc, 400.0);
        let id = doc.get_element_by_id("b").unwrap();
        assert_eq!(doc.computed_style_property(id, "border-top-width"), expected, "{width} at 2x");
    }
}

#[test]
fn snapped_borders_paint_whole_device_pixels() {
    // `border: 1.5px solid` at 1x paints one crisp black pixel row, not a
    // full row plus a half-covered one.
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>body{margin:0}</style><div style='margin:10px;border:1.5px solid #000;\
        width:50px;height:20px'></div>", 200.0);
    let mut pm = tiny_skia::Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let at = |y: u32| { let p = pm.pixel(30, y).unwrap(); (p.red(), p.alpha()) };
    assert_eq!(at(10), (0, 255), "the border row");
    let below = pm.pixel(30, 11).unwrap();
    assert!(below.alpha() == 0 || below.red() > 250, "no half-covered second row: {below:?}");
}

/// Widths that need font metrics or a query container resolve in layout,
/// and snap there as line widths too: `2.5cqw` of a 100px container is
/// 2px, and a `1.3ex` border is whole pixels whatever the measured `ex`.
#[test]
fn metric_and_container_line_widths_snap_in_layout() {
    let mut doc = parse_html("<div style='container-type:inline-size;width:100px'>\
        <div id=c style='border:2.5cqw solid;width:50px'></div></div>\
        <div id=x style='border:1.3ex solid;width:100px;font-size:10px'></div>");
    LayoutEngine::new().layout(&mut doc, 800.0);
    let c = doc.get_element_by_id("c").unwrap();
    assert_eq!(doc.get_bounding_client_rect(c).unwrap().w, 54.0);
    let x = doc.get_element_by_id("x").unwrap();
    let side = (doc.get_bounding_client_rect(x).unwrap().w - 100.0) / 2.0;
    assert!(side >= 1.0 && side.fract() == 0.0, "1.3ex border side {side}");
}
