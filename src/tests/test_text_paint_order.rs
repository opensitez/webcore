use super::*;

fn paint(
    fonts: &mut FontSystem, glyphs: &mut SwashCache, scale: f32, text: &str,
    stroke_first: bool, selected: bool, stroke: bool, fill: Color,
) -> Pixmap {
    let mut pixels = Pixmap::new((360.0 * scale) as u32, (110.0 * scale) as u32).unwrap();
    let rects = [Rect::new(50.25 * scale, 0.0, 90.0 * scale, 100.0 * scale)];
    draw_text_cmd_with_gradient(&mut pixels, fonts, glyphs, scale, 8.25, 10.5,
        text, "sans-serif", 48.0, 700, 0, 100.0, 70.0, &fill,
        &Default::default(), 0.0, 0.0, false, None, None,
        selected.then_some(TextPaintSelection { rects: &rects, foreground: Color::rgb(255, 255, 0) }),
        None, None, FontSynthesis::default(), stroke.then_some(TextStrokePaint {
            width: 4.0, color: Color::rgb(255, 0, 0), stroke_first, layers: None, opacity: 1.0,
        }));
    pixels
}

#[test]
fn text_paint_order_stroke_first_preserves_fill_without_changing_coverage() {
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    let mut glyphs = SwashCache::new();
    for scale in [1.0, 1.5, 2.0] {
        let fill_first = paint(&mut fonts, &mut glyphs, scale, "OUR", false, false, true, Color::rgb(0, 0, 255));
        let stroke_first = paint(&mut fonts, &mut glyphs, scale, "OUR", true, false, true, Color::rgb(0, 0, 255));
        let blue = |pixels: &Pixmap| pixels.pixels().iter()
            .filter(|pixel| pixel.blue() > 180 && pixel.red() < 30).count();
        assert!(blue(&stroke_first) > blue(&fill_first), "fill must cover the inner stroke at DPR {scale}");
        assert!(fill_first.pixels().iter().zip(stroke_first.pixels())
            .all(|(a, b)| a.alpha() == b.alpha()), "paint order must preserve union coverage at DPR {scale}");
    }
}

#[test]
fn text_paint_order_highlight_suppresses_originating_stroke_only_in_selected_region() {
    let mut fonts = FontSystem::new();
    let mut glyphs = SwashCache::new();
    for text in ["OUTLINE", "office", "مرحبا بالعالم"] {
        for scale in [1.0, 1.5, 2.0] {
            for stroke_first in [false, true] {
                let actual = paint(&mut fonts, &mut glyphs, scale, text, stroke_first, true, true, Color::TRANSPARENT);
                let selected = paint(&mut fonts, &mut glyphs, scale, text, stroke_first, true, false, Color::TRANSPARENT);
                let original = paint(&mut fonts, &mut glyphs, scale, text, stroke_first, false, true, Color::TRANSPARENT);
                let selection = Rect::new(50.25 * scale, 0.0, 90.0 * scale, 100.0 * scale);
                for (index, (actual, (selected, original))) in actual.pixels().iter()
                    .zip(selected.pixels().iter().zip(original.pixels())).enumerate()
                {
                    let x = (index % (360.0 * scale) as usize) as f32 + 0.5;
                    let y = (index / (360.0 * scale) as usize) as f32 + 0.5;
                    let expected = if selection.contains(x, y) { selected } else { original };
                    assert_eq!(actual, expected, "{text:?}, DPR {scale}, stroke-first={stroke_first}, ({x},{y})");
                }
            }
        }
    }
}

#[test]
fn text_paint_order_selected_stroke_local_surface_matches_full_surface() {
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    let mut glyphs = SwashCache::new();
    for scale in [1.0, 1.5, 2.0] {
        for stroke_first in [false, true] {
            let full = paint(&mut fonts, &mut glyphs, scale, "office OUR", stroke_first,
                true, true, Color::rgb(0, 0, 255));
            let origin = (41, 11);
            let mut local = Pixmap::new((170.0 * scale) as u32, (85.0 * scale) as u32).unwrap();
            let rects = [Rect::new(50.25 * scale - origin.0 as f32,
                -origin.1 as f32, 90.0 * scale, 100.0 * scale)];
            draw_text_cmd_on_surface(&mut local, &mut fonts, &mut glyphs, scale,
                8.25, 10.5, "office OUR", "sans-serif", 48.0, 700, 0, 100.0, 70.0,
                &Color::rgb(0, 0, 255), &Default::default(), 0.0, 0.0, false,
                None, None, Some(TextPaintSelection { rects: &rects,
                    foreground: Color::rgb(255, 255, 0) }), None, origin, None,
                FontSynthesis::default(), Some(TextStrokePaint {
                    width: 4.0, color: Color::rgb(255, 0, 0), stroke_first, layers: None, opacity: 1.0,
                }));
            for (index, actual) in local.pixels().iter().enumerate() {
                let x = index % local.width() as usize + origin.0 as usize;
                let y = index / local.width() as usize + origin.1 as usize;
                assert_eq!(actual, &full.pixels()[y * full.width() as usize + x],
                    "DPR {scale}, stroke-first={stroke_first}, ({x},{y})");
            }
        }
    }
}

#[test]
fn text_paint_order_translucent_stroke_seam_with_clip_and_selection() {
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    let mut glyphs = SwashCache::new();
    let text = "OUR ".repeat(12);
    for scale in [1.0, 1.5, 2.0] {
        for stroke_first in [false, true] {
            let mut render = |width: f32, height: f32, origin: (i32, i32)| {
                let mut pixels = Pixmap::new((width * scale) as u32, (height * scale) as u32).unwrap();
                let mut mask = tiny_skia::Mask::new(pixels.width(), pixels.height()).unwrap();
                let path = tiny_skia::PathBuilder::from_rect(tiny_skia::Rect::from_xywh(
                    490.75 * scale, 0.0, 579.5 * scale, 110.0 * scale).unwrap());
                mask.fill_path(&path, tiny_skia::FillRule::Winding, true,
                    Transform::from_translate(-origin.0 as f32, -origin.1 as f32));
                let rects = [Rect::new(500.25 * scale - origin.0 as f32,
                    -origin.1 as f32, 140.0 * scale, 100.0 * scale)];
                draw_text_cmd_on_surface(&mut pixels, &mut fonts, &mut glyphs, scale,
                    8.25, 10.5, &text, "sans-serif", 48.0, 700, 0, 100.0, 70.0,
                    &Color::rgba(0, 0, 255, 180), &Default::default(), 0.0, 0.0, false,
                    Some(&mask), None, Some(TextPaintSelection { rects: &rects,
                        foreground: Color::rgba(255, 255, 0, 160) }), None, origin, None,
                    FontSynthesis::default(), Some(TextStrokePaint {
                        width: 4.0, color: Color::rgba(255, 0, 0, 128), stroke_first, layers: None, opacity: 1.0,
                    }));
                pixels
            };
            let full = render(1600.0, 110.0, (0, 0));
            let origin = ((495.0 * scale) as i32, 11);
            let local = render(650.0, 85.0, origin);
            assert!(local.pixels().iter().any(|pixel| pixel.alpha() > 0));
            for (index, actual) in local.pixels().iter().enumerate() {
                let x = index % local.width() as usize + origin.0 as usize;
                let y = index / local.width() as usize + origin.1 as usize;
                assert_eq!(actual, &full.pixels()[y * full.width() as usize + x],
                    "DPR {scale}, stroke-first={stroke_first}, ({x},{y})");
            }
        }
    }
}
