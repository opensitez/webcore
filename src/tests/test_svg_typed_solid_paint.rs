use super::*;

#[test]
fn svg_typed_solid_paint_color_only_keeps_legacy_url_and_applies_opacity() {
    use crate::css::{fill_stroke, properties::PropertyId};

    let mut style = crate::types::ComputedStyle::default();
    style.text.color = Color::rgb(0, 0, 255);
    assert!(fill_stroke::apply(&mut style, PropertyId::FillColor, "currentcolor"));
    assert!(fill_stroke::apply(&mut style, PropertyId::FillOpacity, "0.5"));
    let mut source = Some(PaintSource::Url("green".into(), Some(Color::rgb(255, 0, 0)), 1.0));
    apply_typed_svg_paint(&mut source, &style, fill_stroke::Target::Fill, style.text.color);
    match source {
        Some(PaintSource::Url(id, Some(fallback), _)) => {
            assert_eq!(id, "green");
            assert_eq!(fallback, Color::rgba(0, 0, 255, 128));
        }
        _ => panic!("color-only bridge replaced legacy URL or lost its fallback"),
    }
}

fn scene(css: &str) -> String {
    format!("<!doctype html><style>body{{margin:0}}\
        svg{{font:48px 'Rune Cache Fixture';{css}}}</style>\
        <svg id=icon width=240 height=80 viewBox='0 0 240 80'>\
        <defs><linearGradient id=green><stop stop-color='#008000'/><stop offset='1' stop-color='#008000'/></linearGradient></defs>\
        <rect x=5 y=5 width=40 height=60/>\
        <text x=60 y=55>OUR</text></svg>")
}

fn assert_color(pixels: &Pixmap, scale: f32, expected: Color, text_expected: Color, stroke: bool) {
    let x = if stroke { 5.0 } else { 20.0 };
    let sample = pixels.pixel((x * scale) as u32, (25.0 * scale) as u32).unwrap();
    assert_eq!((sample.red(), sample.green(), sample.blue(), sample.alpha()),
        (expected.r, expected.g, expected.b, 255), "shape paint at DPR {scale}");
    let mut text_ink = 0;
    for y in 0..(75.0 * scale) as u32 {
        for x in (60.0 * scale) as u32..(235.0 * scale) as u32 {
            let pixel = pixels.pixel(x, y).unwrap();
            if (pixel.red(), pixel.green(), pixel.blue(), pixel.alpha())
                == (text_expected.r, text_expected.g, text_expected.b, 255) { text_ink += 1; }
        }
    }
    assert!(text_ink > 10, "native SVG text needs real colored ink, DPR {scale}");
}

#[test]
fn svg_typed_solid_paint_fill_and_stroke_keyframes_reach_shape_and_text_pixels() {
    for scale in [1.0, 2.0] {
        for stroke in [false, true] {
            let property = if stroke { "stroke" } else { "fill" };
            let source = scene(&format!("{} {property}:red;animation:colorize 1s linear forwards",
                if stroke { "fill:none;stroke-width:3px;" } else { "" }));
            let source = format!("{source}<style>@keyframes colorize{{to{{{property}:blue}}}}</style>");
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut document = renderer.load_html_vp(&source, 240.0, 80.0);
            let start = document.active_animations[0].start_time;
            let mut pixels = Pixmap::new((240.0 * scale) as u32, (80.0 * scale) as u32).unwrap();
            for (millis, expected) in [(0, Color::rgb(255, 0, 0)),
                (500, Color::rgb(128, 0, 128)), (1000, Color::rgb(0, 0, 255))] {
                document.tick_animations(start + std::time::Duration::from_millis(millis));
                renderer.invalidate_display_list();
                renderer.render(&mut document, &mut pixels, scale);
                assert_color(&pixels, scale, expected, expected, stroke);
            }
        }
    }
}

#[test]
fn svg_typed_solid_paint_opacity_updates_warm_rasters_and_returns_exactly() {
    for scale in [1.0, 2.0] {
        for stroke in [false, true] {
            let css = if stroke { "fill:none;stroke:red;stroke-width:3px" } else { "fill:red" };
            let property = if stroke { "stroke-opacity" } else { "fill-opacity" };
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut document = renderer.load_html_vp(&scene(css), 240.0, 80.0);
            let id = document.get_element_by_id("icon").unwrap();
            let original = document.get_box_by_id(id).unwrap().style.clone();
            let mut pixels = Pixmap::new((240.0 * scale) as u32, (80.0 * scale) as u32).unwrap();
            let mut first = None;
            for (opacity, background) in [(".25", 191), (".75", 64), (".25", 191)] {
                document.animation_overrides.insert(id, vec![(property.into(), opacity.into())]);
                renderer.invalidate_display_list();
                renderer.render(&mut document, &mut pixels, scale);
                let expected = Color::rgb(255, background, background);
                assert_color(&pixels, scale, expected, expected, stroke);
                if let Some(first) = &first {
                    if opacity == ".25" { assert!(pixels.data() == first, "return to the original alpha"); }
                } else { first = Some(pixels.data().to_vec()); }
                assert!(std::sync::Arc::ptr_eq(&original, &document.get_box_by_id(id).unwrap().style));
            }
        }
    }
}

#[test]
fn svg_typed_solid_paint_defaults_current_color_and_url_servers_remain_distinct() {
    for scale in [1.0, 2.0] {
        let blue = Color::rgb(0, 0, 255);
        let red = Color::rgb(255, 0, 0);
        let green = Color::rgb(0, 128, 0);
        // SVG 2 §13.3: text paints with a server like a shape does
        // (`paint_text_with_servers`); a missing server uses the fallback.
        for (css, expected, text_expected, stroke) in [
            ("color:blue", Color::BLACK, Color::BLACK, false),
            ("color:blue;fill-image:none", Color::BLACK, Color::BLACK, false),
            ("color:blue;fill-color:currentcolor", blue, blue, false),
            ("fill-color:red", red, red, false),
            ("fill:url(#green) red;fill-color:blue", green, green, false),
            ("fill:url(#missing) red;fill-color:blue", blue, blue, false),
            ("fill:url(#green) red;fill-image:none", red, red, false),
            ("fill:none;stroke:url(#green) red;stroke-color:blue;stroke-width:3px", green, green, true),
            ("fill:none;stroke:url(#missing) red;stroke-color:blue;stroke-width:3px", blue, blue, true),
        ] {
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut document = renderer.load_html_vp(&scene(css), 240.0, 80.0);
            let mut pixels = Pixmap::new((240.0 * scale) as u32, (80.0 * scale) as u32).unwrap();
            renderer.render(&mut document, &mut pixels, scale);
            assert_color(&pixels, scale, expected, text_expected, stroke);
        }
    }
}
