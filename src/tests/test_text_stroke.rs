use super::*;

#[test]
fn text_stroke_paints_hollow_glyph_outlines_at_both_device_scales() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    for scale in [1.0, 2.0] {
        let doc = renderer.load_html_vp("<style>body{margin:0;background:black}\
            #word{font:700 64px/80px sans-serif;color:black;-webkit-text-stroke:1px white}\
            </style><div id=word>OUR</div>", 320.0, 120.0);
        let list = build_display_list_full_with_font_system(&doc.root, 320.0, 120.0,
            0.0, 0.0, 0, 0, &Default::default(), "", Some(&mut renderer.font_system as *mut _));
        assert!(list.commands.iter().any(|cmd| matches!(cmd,
            PaintCmd::PushTextStroke { width, color, .. } if *width == 1.0 && *color == Color::WHITE)));
        let mut pixels = tiny_skia::Pixmap::new((320.0 * scale) as u32, (120.0 * scale) as u32).unwrap();
        super::super::display_list_replay::replay_with_scroll(&list, &mut pixels, scale,
            &mut renderer.font_system, &mut renderer.swash_cache, 0.0, 0.0);
        let white = pixels.pixels().iter().filter(|pixel| pixel.red() > 180).count();
        assert!(white > 100, "outlined black-on-black glyphs must remain visible at DPR {scale}");
        let mut plain = list.clone();
        plain.commands.retain(|cmd| !matches!(cmd,
            PaintCmd::PushTextStroke { .. } | PaintCmd::PopTextStroke));
        let mut reference = pixels.clone();
        reference.fill(tiny_skia::Color::TRANSPARENT);
        super::super::display_list_replay::replay_with_scroll(&plain, &mut reference, scale,
            &mut renderer.font_system, &mut renderer.swash_cache, 0.0, 0.0);
        assert!(reference.pixels().iter().all(|pixel| pixel.red() == 0),
            "stroke must be the only visible contribution");
    }
}

#[test]
fn text_stroke_fill_inheritance_and_transformed_scope_survive_recording() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_vp(include_str!("../../examples/html/text_stroke.html"), 640.0, 480.0);
    let list = build_display_list_full_with_font_system(&doc.root, 640.0, 480.0,
        0.0, 0.0, 0, 0, &Default::default(), "", Some(&mut renderer.font_system as *mut _));
    let mut depth = 0;
    let mut outlined = Vec::new();
    for command in &list.commands {
        match command {
            PaintCmd::PushTextStroke { width, .. } => { assert!(*width > 0.0); depth += 1; }
            PaintCmd::PopTextStroke => { assert!(depth > 0); depth -= 1; }
            PaintCmd::Text { text, color, .. } if depth != 0 => {
                if text == "HOLLOW" { assert_eq!(color.a, 0); }
                outlined.push(text.as_str());
            }
            _ => {}
        }
    }
    assert_eq!(depth, 0);
    for expected in ["OUR", "HOLLOW", "OUTLINE", "Inherited"] {
        assert!(outlined.contains(&expected), "missing stroke scope for {expected}");
    }
}

#[test]
fn text_stroke_shadow_records_the_stroked_silhouette() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let doc = renderer.load_html_vp("<style>body{margin:0;background:white}\
        #word{font:700 40px/60px sans-serif;color:transparent;\
        -webkit-text-stroke:4px black;text-shadow:0 70px red}\
        </style><div id=word>OUR</div>", 320.0, 180.0);
    let list = build_display_list_full_with_font_system(&doc.root, 320.0, 180.0,
        0.0, 0.0, 0, 0, &Default::default(), "", Some(&mut renderer.font_system as *mut _));
    let mut scope = None;
    let mut found = false;
    for command in &list.commands {
        match command {
            PaintCmd::PushTextStroke { width, .. } => scope = Some(*width),
            PaintCmd::PopTextStroke => scope = None,
            PaintCmd::TextShadow { .. } => { assert_eq!(scope, Some(4.0)); found = true; }
            _ => {}
        }
    }
    assert!(found);
    for scale in [1.0, 2.0] {
        let paint = |commands: &DisplayList, renderer: &mut crate::Renderer| {
            let mut pixels = tiny_skia::Pixmap::new((320.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
            super::super::display_list_replay::replay_with_scroll(commands, &mut pixels, scale,
                &mut renderer.font_system, &mut renderer.swash_cache, 0.0, 0.0);
            pixels.pixels().iter().filter(|p| p.red() > 128 && p.green() < 128).count()
        };
        let stroked = paint(&list, &mut renderer);
        let mut plain = list.clone();
        plain.commands.retain(|command| !matches!(command,
            PaintCmd::PushTextStroke { .. } | PaintCmd::PopTextStroke));
        assert!(stroked > paint(&plain, &mut renderer), "shadow must include stroke at DPR {scale}");
    }
}
