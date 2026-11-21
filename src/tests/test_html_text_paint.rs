use super::*;

fn render(css: &str, scale: f32) -> (tiny_skia::Pixmap, DisplayList) {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let html = format!("<!doctype html><style>body{{margin:0}}\
        #text{{font:700 48px/64px 'Rune Cache Fixture';color:blue;{css}}}\
        </style><div id=text>OUR</div>");
    let doc = renderer.load_html_vp(&html, 400.0, 140.0);
    let list = build_display_list_full_with_font_system(&doc.root, 400.0, 140.0,
        0.0, 0.0, 0, 0, &Default::default(), "", Some(&mut renderer.font_system as *mut _));
    let mut pixels = tiny_skia::Pixmap::new((400.0 * scale) as u32, (140.0 * scale) as u32).unwrap();
    super::super::display_list_replay::replay_with_scroll(&list, &mut pixels, scale,
        &mut renderer.font_system, &mut renderer.swash_cache, 0.0, 0.0);
    (pixels, list)
}

#[test]
fn html_glyph_paint_animation_samples_reach_retained_pixels_without_style_drift() {
    for scale in [1.0, 2.0] {
        let mut renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let mut doc = renderer.load_html_vp("<!doctype html><style>body{margin:0}\
            #text{font:700 48px/64px 'Rune Cache Fixture';fill-color:transparent;\
            stroke-color:red;stroke-width:3px;stroke-dasharray:6px 4px}\
            </style><div id=text>OUR</div>", 400.0, 140.0);
        let id = doc.get_element_by_id("text").unwrap();
        let original = doc.get_box_by_id(id).unwrap().style.clone();
        let generation = doc.layout_generation;
        let mut pixels = tiny_skia::Pixmap::new((400.0 * scale) as u32,
            (140.0 * scale) as u32).unwrap();
        let mut frames = Vec::new();
        for (color, offset) in [("red", "0px"), ("blue", "-3px"), ("red", "0px")] {
            doc.animation_overrides.insert(id, vec![
                ("stroke-color".into(), color.into()),
                ("stroke-dashoffset".into(), offset.into()),
            ]);
            renderer.invalidate_display_list();
            renderer.render(&mut doc, &mut pixels, scale);
            let commands = &renderer.cached_display_list.as_ref().expect("recorded frame").commands;
            assert!(commands.iter().any(|command| matches!(command, PaintCmd::PushGlyphPaint { .. })),
                "frame must retain the sampled glyph paint: {commands:?}");
            let expected_color = crate::css::parse_color(color).unwrap();
            assert!(commands.iter().any(|command| matches!(command,
                PaintCmd::PushGlyphPaint { paint } if paint.strokes.as_ref().is_some_and(|layers|
                    layers.iter().any(|layer| layer.color == expected_color)))),
                "recorded glyph paint must reflect {color}: {commands:?}");
            assert!(commands.iter().any(|command| matches!(command,
                PaintCmd::Text { text, .. } if text == "OUR")), "recorded frame must contain OUR: {commands:?}");
            let mut direct = tiny_skia::Pixmap::new(pixels.width(), pixels.height()).unwrap();
            direct.fill(tiny_skia::Color::WHITE);
            super::super::display_list_replay::replay_with_scroll(
                renderer.cached_display_list.as_ref().unwrap(), &mut direct, scale,
                &mut renderer.font_system, &mut renderer.swash_cache, 0.0, 0.0);
            assert!(direct.pixels().iter().any(|pixel| pixel.red() != 255 || pixel.green() != 255
                || pixel.blue() != 255), "recorded frame must replay visible ink: {commands:?}");
            assert!(pixels.data() == direct.data(), "retained pixels must match direct replay at DPR {scale}");
            assert!(pixels.pixels().iter().any(|pixel| pixel.red() != 255 || pixel.green() != 255
                || pixel.blue() != 255), "sampled frame must contain visible ink");
            frames.push(pixels.data().to_vec());
            assert!(std::sync::Arc::ptr_eq(&original, &doc.get_box_by_id(id).unwrap().style));
            assert_eq!(doc.layout_generation, generation);
        }
        assert!(frames[0] != frames[1], "sampled paint must change pixels at DPR {scale}");
        assert!(frames[0] == frames[2], "returning samples must not retain prior ink at DPR {scale}");
    }
}

#[test]
fn html_glyph_paint_animation_preserves_first_line_and_letter_local_paint() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let mut doc = renderer.load_html_vp("<!doctype html><style>body{margin:0}\
        #text{width:140px;font:700 48px/64px 'Rune Cache Fixture';fill-color:transparent;\
        stroke-color:red;stroke-width:3px}\
        #text::first-line{stroke-color:green}#text::first-letter{stroke-color:blue}\
        </style><div id=text>OUR OUR OUR</div>", 400.0, 260.0);
    let id = doc.get_element_by_id("text").unwrap();
    let original = doc.get_box_by_id(id).unwrap().style.clone();
    doc.animation_overrides.insert(id, vec![("stroke-color".into(), "white".into())]);
    let mut pixels = tiny_skia::Pixmap::new(400, 260).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let commands = &renderer.cached_display_list.as_ref().unwrap().commands;
    let colors: Vec<_> = commands.iter().filter_map(|command| match command {
        PaintCmd::PushGlyphPaint { paint } => paint.strokes.as_ref(), _ => None,
    }).flat_map(|layers| layers.iter().map(|layer| layer.color)).collect();
    for color in [Color::rgb(0, 0, 255), Color::rgb(0, 128, 0), Color::WHITE] {
        assert!(colors.contains(&color), "missing {color:?}: {colors:?}");
    }
    assert!(!colors.contains(&Color::rgb(255, 0, 0)), "stale layout paint: {colors:?}");
    assert!(std::sync::Arc::ptr_eq(&original, &doc.get_box_by_id(id).unwrap().style));
}

#[test]
fn html_glyph_paint_solid_channels_match_compatibility_and_preserve_default_fast_path() {
    for scale in [1.0, 2.0] {
        let (plain, list) = render("", scale);
        assert!(!list.commands.iter().any(|command| matches!(command, PaintCmd::PushGlyphPaint { .. })));
        for (unprefixed, compatibility) in [
            ("fill-color:red", "-webkit-text-fill-color:red"),
            ("fill-color:transparent;stroke-color:white;stroke-width:3px", "-webkit-text-fill-color:transparent;-webkit-text-stroke:3px white"),
            ("fill-color:blue;stroke-color:red;stroke-width:4px;paint-order:stroke fill", "-webkit-text-fill-color:blue;-webkit-text-stroke:4px red;paint-order:stroke fill"),
            ("fill-color:transparent;stroke-color:black;stroke-width:4px;text-shadow:0 20px 3px red", "-webkit-text-fill-color:transparent;-webkit-text-stroke:4px black;text-shadow:0 20px 3px red"),
            ("fill-color:transparent;stroke-color:red;stroke-width:3px;transform:rotate(10deg);transform-origin:left center", "-webkit-text-fill-color:transparent;-webkit-text-stroke:3px red;transform:rotate(10deg);transform-origin:left center"),
        ] {
            let (actual, list) = render(unprefixed, scale);
            let (expected, _) = render(compatibility, scale);
            assert_eq!(actual.data(), expected.data(), "{unprefixed}, DPR {scale}");
            assert_ne!(actual.data(), plain.data());
            if unprefixed.contains("stroke-color") {
                assert!(list.commands.iter().any(|command| matches!(command,
                    PaintCmd::PushGlyphPaint { paint } if !paint.pending_fill && !paint.pending_stroke)));
            } else {
                assert!(!list.commands.iter().any(|command| matches!(command, PaintCmd::PushGlyphPaint { .. })),
                    "a solid fill uses the existing text command without extra scopes");
            }
        }
    }
}

#[test]
fn html_glyph_paint_explicit_defaults_and_pending_sources_do_not_fall_back() {
    for scale in [1.0, 2.0] {
        for (css, reference) in [
            ("-webkit-text-fill-color:red;fill-image:none", "-webkit-text-fill-color:blue"),
            ("-webkit-text-fill-color:red;fill-color:transparent;-webkit-text-stroke:2px white", "-webkit-text-fill-color:transparent;-webkit-text-stroke:2px white"),
            ("-webkit-text-stroke:4px red;stroke-image:none", ""),
            ("-webkit-text-fill-color:red;fill-image:linear-gradient(red,blue)", "-webkit-text-fill-color:transparent"),
        ] {
            let (actual, _) = render(css, scale);
            let (expected, _) = render(reference, scale);
            assert_eq!(actual.data(), expected.data(), "{css}, DPR {scale}");
        }
        let (_, list) = render("fill-image:linear-gradient(red,blue)", scale);
        assert!(list.commands.iter().any(|command| matches!(command,
            PaintCmd::PushGlyphPaint { paint } if paint.pending_fill)));
    }
}

#[test]
fn html_glyph_paint_layered_stroke_opacity_is_applied_once() {
    for scale in [1.0, 1.5, 2.0] {
        let (pixels, list) = render("fill-color:transparent;stroke-color:red,blue;\
            stroke-width:2px,8px;stroke-opacity:.5", scale);
        let mut red = 0;
        let mut blue = 0;
        for pixel in pixels.pixels() {
            assert!(pixel.alpha() <= 128, "channel opacity must not compound layer coverage");
            if pixel.red() > 100 && pixel.blue() == 0 { red += 1; }
            if pixel.blue() > 100 && pixel.red() == 0 { blue += 1; }
        }
        assert!(red > 10 && blue > 10, "both widths/layers must paint at DPR {scale}");
        assert!(list.commands.iter().any(|command| matches!(command,
            PaintCmd::PushGlyphPaint { paint } if paint.strokes.as_ref().is_some_and(|s| s.len() == 2)
                && paint.stroke_opacity == 0.5)));
        let (fill, _) = render("fill-color:rgba(0,0,255,.5);fill-opacity:.5;opacity:.5", scale);
        assert!(fill.pixels().iter().any(|pixel| pixel.alpha() > 0));
        assert!(fill.pixels().iter().all(|pixel| pixel.alpha() <= 32));
    }
}

#[test]
fn html_glyph_paint_opacity_only_preserves_the_compatibility_source() {
    for scale in [1.0, 2.0] {
        let (fill, _) = render("-webkit-text-fill-color:red;fill-opacity:.5", scale);
        assert!(fill.pixels().iter().any(|pixel| pixel.red() > 100));
        assert!(fill.pixels().iter().all(|pixel| pixel.alpha() <= 127 && pixel.blue() == 0));
        let (stroke, _) = render("-webkit-text-fill-color:transparent;-webkit-text-stroke:3px red;stroke-opacity:.5", scale);
        assert!(stroke.pixels().iter().any(|pixel| pixel.red() > 100));
        assert!(stroke.pixels().iter().all(|pixel| pixel.alpha() <= 128 && pixel.blue() == 0));
    }
}

#[test]
fn html_glyph_paint_dash_normalization_offsets_and_caps_reach_pixels() {
    let base = "fill-color:transparent;stroke-color:red;stroke-width:3px;";
    for scale in [1.0, 1.5, 2.0] {
        let (solid, _) = render(base, scale);
        let (dashed, _) = render(&format!("{base}stroke-dasharray:3px 5px"), scale);
        assert_ne!(solid.data(), dashed.data());
        assert!(dashed.pixels().iter().any(|p| p.alpha() != 0));
        for (a, b) in [
            ("stroke-dasharray:0 0 0", "stroke-dasharray:none"),
            ("stroke-dasharray:3px", "stroke-dasharray:3px 3px"),
            ("stroke-dasharray:2px 3px 4px", "stroke-dasharray:2px 3px 4px 2px 3px 4px"),
            ("stroke-dasharray:3px 5px;stroke-dashoffset:-3px", "stroke-dasharray:3px 5px;stroke-dashoffset:5px"),
            ("stroke-dasharray:3px 5px;stroke-dashoffset:16px", "stroke-dasharray:3px 5px;stroke-dashoffset:0"),
        ] {
            let (actual, _) = render(&format!("{base}{a}"), scale);
            let (expected, _) = render(&format!("{base}{b}"), scale);
            assert_eq!(actual.data().iter().zip(expected.data()).position(|(a, b)| a != b),
                None, "DPR {scale}: {a} versus {b}");
        }
        let (butt, _) = render(&format!("{base}stroke-dasharray:0 6px;stroke-linecap:butt"), scale);
        let (round, _) = render(&format!("{base}stroke-dasharray:0 6px;stroke-linecap:round"), scale);
        assert!(butt.pixels().iter().all(|p| p.alpha() == 0));
        assert!(round.pixels().iter().any(|p| p.alpha() != 0));
    }
}

#[test]
fn html_glyph_paint_dash_patterns_share_memory_and_crop_independently() {
    for scale in [1.0, 1.5, 2.0] {
        let (full, list) = render("fill-color:transparent;stroke-color:red,blue;stroke-width:2px,6px;\
            stroke-dasharray:3px 5px;stroke-dashoffset:-2px;stroke-opacity:.5", scale);
        let paint = list.commands.iter().find_map(|command| match command {
            PaintCmd::PushGlyphPaint { paint } => Some(paint), _ => None,
        }).unwrap();
        let layers = paint.strokes.as_ref().unwrap();
        assert!(std::sync::Arc::ptr_eq(layers[0].dash.as_ref().unwrap(), layers[1].dash.as_ref().unwrap()));
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut glyphs = cosmic_text::SwashCache::new();
        let mut cropped = tiny_skia::Pixmap::new((55.0 * scale) as u32, full.height()).unwrap();
        super::super::display_list_replay::replay_with_scroll(&list, &mut cropped, scale,
            &mut fonts, &mut glyphs, 0.0, 0.0);
        for (row, actual) in cropped.data().chunks_exact(cropped.width() as usize * 4).enumerate() {
            let start = row * full.width() as usize * 4;
            assert_eq!(actual.iter().zip(&full.data()[start..start + actual.len()])
                .position(|(a, b)| a != b), None, "crop row {row}, DPR {scale}");
        }
        assert!(full.pixels().iter().all(|p| p.alpha() <= 128));
        let mut shared = DisplayList::new();
        shared.push(PaintCmd::PushGlyphPaint { paint: paint.clone() });
        let once = shared.memory_estimate().heap_bytes;
        shared.push(PaintCmd::PushGlyphPaint { paint: paint.clone() });
        assert_eq!(once, shared.memory_estimate().heap_bytes);
    }
}

#[test]
fn html_glyph_paint_recording_shares_values_and_releases_source_owners() {
    let mut style = ComputedStyle::default();
    crate::css::apply_property(&mut style, "fill-color", "currentColor");
    crate::css::apply_property(&mut style, "stroke-color", "red");
    crate::css::apply_property(&mut style, "stroke-width", "1%");
    let source = std::sync::Arc::downgrade(style.rare().fill_stroke.as_ref().unwrap());
    let first;
    {
        let _recording = super::super::glyph_paint_cache::Recording::begin();
        first = used_glyph_paint(&style, 24.0, 16.0, Some([400.0, 100.0])).unwrap();
        let repeated = used_glyph_paint(&style, 24.0, 16.0, Some([400.0, 100.0])).unwrap();
        assert!(std::sync::Arc::ptr_eq(&first, &repeated));
        let resized = used_glyph_paint(&style, 24.0, 16.0, Some([900.0, 100.0])).unwrap();
        assert!(!std::sync::Arc::ptr_eq(&first, &resized));
        assert_eq!(first.strokes.as_ref().unwrap()[0].geometry.width, 2.0);
        assert_eq!(resized.strokes.as_ref().unwrap()[0].geometry.width, 3.0);
        {
            let _nested = super::super::glyph_paint_cache::Recording::begin();
            let inner = used_glyph_paint(&style, 24.0, 16.0, Some([400.0, 100.0])).unwrap();
            assert!(!std::sync::Arc::ptr_eq(&first, &inner));
        }
        assert!(std::sync::Arc::ptr_eq(&first,
            &used_glyph_paint(&style, 24.0, 16.0, Some([400.0, 100.0])).unwrap()));
        style.text.color = Color::rgb(0, 0, 255);
        let changed = used_glyph_paint(&style, 24.0, 16.0, Some([400.0, 100.0])).unwrap();
        assert!(!std::sync::Arc::ptr_eq(&first, &changed));
        assert_eq!(changed.fill, Some(Color::rgb(0, 0, 255)));
    }
    let later = used_glyph_paint(&style, 24.0, 16.0, Some([400.0, 100.0])).unwrap();
    assert!(!std::sync::Arc::ptr_eq(&first, &later));
    drop(style);
    assert!(source.upgrade().is_none(), "recording cache must not pin a navigated document's CSS");
}

#[test]
fn html_glyph_paint_memory_estimate_deduplicates_shared_payloads() {
    let mut style = ComputedStyle::default();
    crate::css::apply_property(&mut style, "stroke-color", "red, blue");
    let paint = used_glyph_paint(&style, 24.0, 16.0, Some([400.0, 100.0])).unwrap();
    let mut list = DisplayList::new();
    list.push(PaintCmd::PushGlyphPaint { paint: paint.clone() });
    list.push(PaintCmd::PopGlyphPaint);
    let once = list.memory_estimate();
    list.push(PaintCmd::PushGlyphPaint { paint });
    list.push(PaintCmd::PopGlyphPaint);
    let twice = list.memory_estimate();
    assert!(once.heap_bytes >= std::mem::size_of::<super::super::display_list::GlyphPaint>()
        + 2 * std::mem::size_of::<super::super::display_list::GlyphStroke>());
    assert_eq!(once.heap_bytes, twice.heap_bytes);
    assert_eq!(twice.inline_command_bytes, once.inline_command_bytes * 2);
}

#[test]
fn html_glyph_paint_controls_and_pseudo_channels_keep_independent_payloads() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_vp("<!doctype html><style>\
        input{font:32px sans-serif;color:green;fill-color:blue;stroke-color:red;stroke-width:2px}\
        input::placeholder{fill-color:transparent;stroke-color:white}\
        input::file-selector-button{fill-color:yellow;stroke-image:none}\
        </style><input id=value value=Text><input id=placeholder placeholder=Hint><input id=file type=file>",
        800.0, 400.0);
    for selector in ["#value", "#placeholder", "#file"] {
        let node = doc.get_node(doc.query_selector(selector).unwrap()).unwrap();
        let mut list = DisplayList::new();
        build_form_element(node, &mut list, 0.0, 0.0, doc.root_font_px(),
            Some(&mut renderer.font_system), &doc.root.style);
        let PaintCmd::FormElement { value_typography: Some(value), placeholder_typography,
            file_button_typography, .. } = &list.commands[0] else { panic!("missing control payload"); };
        assert_eq!(value.glyph_paint.as_ref().unwrap().fill, Some(Color::rgb(0, 0, 255)));
        if selector == "#placeholder" {
            assert_eq!(placeholder_typography.as_ref().unwrap().glyph_paint.as_ref().unwrap().fill,
                Some(Color::TRANSPARENT));
        }
        if selector == "#file" {
            let paint = file_button_typography.as_ref().unwrap().glyph_paint.as_ref().unwrap();
            assert_eq!(paint.fill, Some(Color::rgb(255, 255, 0)));
            assert!(!paint.pending_stroke);
        }
    }
}
