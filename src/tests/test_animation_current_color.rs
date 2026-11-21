use super::*;

fn fixture(animations: &str, rules: &str) -> (crate::Renderer, Document, u32) {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let document = renderer.load_html_vp(&format!("<!doctype html><style>\
        body{{margin:0;color:green}}#owner{{color:red;animation:{animations}}}\
        @keyframes colorize{{from{{color:red}}to{{color:blue}}}}\
        @keyframes paint{{from{{fill-color:currentcolor}}to{{fill-color:white}}}}\
        {rules}</style><div id=owner>OUR</div>"), 400.0, 140.0);
    let id = document.get_element_by_id("owner").unwrap();
    (renderer, document, id)
}

fn paint_color(document: &Document, id: u32, property: &str) -> Color {
    let value = &document.animation_overrides[&id].iter()
        .find(|(name, _)| name == property).unwrap().1;
    if property != "color" && crate::css::syntax::keyword_eq(value, "currentcolor") {
        // Backwards fill may retain an exact symbolic endpoint.
        paint_color(document, id, "color")
    } else { crate::css::parse_color(value).unwrap() }
}

#[test]
fn animation_current_color_same_effect_and_disjoint_effect_order_use_final_color() {
    for animation in ["colorize 1s linear,paint 1s linear", "paint 1s linear,colorize 1s linear",
        "together 1s linear"] {
        let (_, mut document, id) = fixture(animation,
            "@keyframes together{from{fill-color:currentcolor;color:red}to{color:blue;fill-color:white}}");
        let start = document.active_animations[0].start_time;
        document.tick_animations(start + std::time::Duration::from_millis(500));
        assert_eq!(paint_color(&document, id, "color"), Color::rgb(128, 0, 128));
        assert_eq!(paint_color(&document, id, "fill-color"), Color::rgb(192, 128, 192));
    }
}

#[test]
fn animation_current_color_prepass_is_read_only_and_color_free_effects_skip_it() {
    let (_, document, id) = fixture("colorize 1s linear,paint 1s linear", "");
    let start = document.active_animations[0].start_time;
    let original = document.get_box_by_id(id).unwrap().style.clone();
    let before = format!("{:?}", document.active_animations);
    let overrides_before = document.animation_overrides.clone();
    let now = start + std::time::Duration::from_millis(500);
    let samples = frame_colors(&document, now);
    assert_eq!(samples[&id], Color::rgb(128, 0, 128));
    assert_eq!(samples, frame_colors(&document, now));
    assert_eq!(before, format!("{:?}", document.active_animations));
    assert_eq!(document.animation_overrides, overrides_before);
    assert!(std::sync::Arc::ptr_eq(&original, &document.get_box_by_id(id).unwrap().style));
    let (_, document, _) = fixture("paint 1s linear", "");
    assert!(frame_colors(&document, now).is_empty());
}

fn align_starts(document: &mut Document) -> std::time::Instant {
    let start = document.active_animations[0].start_time;
    for state in &mut document.active_animations { state.start_time = start; }
    start
}

#[test]
fn animation_current_color_timing_phases_share_the_effective_frame_color() {
    for (animation, milliseconds, color, paint) in [
        ("together 1s linear 1s backwards", 500, Color::rgb(255, 0, 0), Color::rgb(255, 0, 0)),
        ("together 1s linear 1s reverse backwards", 500, Color::rgb(0, 0, 255), Color::rgb(255, 255, 255)),
        ("together 1s linear 1.25 forwards", 1500, Color::rgb(191, 0, 64), Color::rgb(207, 64, 112)),
        ("together 1s linear reverse", 750, Color::rgb(191, 0, 64), Color::rgb(207, 64, 112)),
        ("together 1s linear forwards", 1500, Color::rgb(0, 0, 255), Color::rgb(255, 255, 255)),
    ] {
        let (_, mut document, id) = fixture(animation,
            "@keyframes together{from{color:red;fill-color:currentcolor}to{color:blue;fill-color:white}}");
        let start = align_starts(&mut document);
        let now = start + std::time::Duration::from_millis(milliseconds);
        let original = document.get_box_by_id(id).unwrap().style.clone();
        assert_eq!(frame_colors(&document, now)[&id], color, "{animation}");
        document.tick_animations(now);
        assert_eq!(paint_color(&document, id, "color"), color, "{animation}");
        assert_eq!(paint_color(&document, id, "fill-color"), paint, "{animation}");
        assert!(std::sync::Arc::ptr_eq(&original, &document.get_box_by_id(id).unwrap().style));
        if animation.contains("forwards") {
            let later = now + std::time::Duration::from_secs(3);
            assert_eq!(frame_colors(&document, later)[&id], color, "finished effect: {animation}");
            document.tick_animations(later);
            assert_eq!(paint_color(&document, id, "fill-color"), paint, "finished effect: {animation}");
        }
    }
}

#[test]
fn animation_current_color_paused_effects_use_paused_time_not_wall_time() {
    let (_, mut document, id) = fixture("colorize 1s linear,paint 1s linear", "");
    let start = align_starts(&mut document);
    for state in &mut document.active_animations {
        state.animation.play_state_paused = true;
        state.paused_at = Some(start + std::time::Duration::from_millis(500));
    }
    for milliseconds in [2000, 8000] {
        let now = start + std::time::Duration::from_millis(milliseconds);
        assert_eq!(frame_colors(&document, now)[&id], Color::rgb(128, 0, 128));
        document.tick_animations(now);
        assert_eq!(paint_color(&document, id, "fill-color"), Color::rgb(192, 128, 192));
    }
}

fn color_transition(start: std::time::Instant) -> TransitionState {
    let from = color_to_rgba(Color::rgb(255, 255, 0));
    let to = color_to_rgba(Color::rgb(0, 255, 255));
    TransitionState {
        property: "color".into(), from_value: from.clone(), to_value: to,
        reversing_adjusted_start_value: from, reversing_shortening_factor: 1.0,
        start_time: start, duration_ms: 1000.0, delay_ms: 0.0,
        timing_fn: EasingFn::Linear, allow_discrete: false, start_event_fired: false, sampled_to_value: None, custom: None,
    }
}

#[test]
fn animation_current_color_transition_wins_over_color_animations_for_paint() {
    let (_, mut document, id) = fixture("colorize 1s linear,paint 1s linear", "");
    let start = align_starts(&mut document);
    document.transition_states.insert(id, vec![color_transition(start)]);
    let now = start + std::time::Duration::from_millis(500);
    assert_eq!(frame_colors(&document, now)[&id], Color::rgb(128, 255, 128));
    document.tick_animations(now);
    assert_eq!(paint_color(&document, id, "color"), Color::rgb(128, 255, 128));
    assert_eq!(paint_color(&document, id, "fill-color"), Color::rgb(192, 255, 192));
}

#[test]
fn animation_current_color_inherits_animated_parent_but_respects_child_local_color() {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let mut document = renderer.load_html_vp("<!doctype html><style>\
        #parent{color:red;animation:colorize 1s linear}\
        span{animation:paint 1s linear}#local{color:blue}\
        @keyframes colorize{from{color:red}to{color:blue}}\
        @keyframes paint{from{fill-color:currentcolor}to{fill-color:white}}\
        </style><div id=parent><span id=inherited>OUR</span><span id=local>OUR</span></div>",
        400.0, 140.0);
    let inherited = document.get_element_by_id("inherited").unwrap();
    let local = document.get_element_by_id("local").unwrap();
    let originals = [inherited, local].map(|id| document.get_box_by_id(id).unwrap().style.clone());
    let start = align_starts(&mut document);
    let now = start + std::time::Duration::from_millis(500);
    let colors = frame_colors(&document, now);
    assert_eq!(colors[&inherited], Color::rgb(128, 0, 128));
    assert_eq!(colors[&local], Color::rgb(0, 0, 255));
    document.tick_animations(now);
    assert_eq!(paint_color(&document, inherited, "fill-color"), Color::rgb(192, 128, 192));
    assert_eq!(paint_color(&document, local, "fill-color"), Color::rgb(128, 128, 255));
    for (id, original) in [inherited, local].into_iter().zip(originals) {
        assert!(std::sync::Arc::ptr_eq(&original, &document.get_box_by_id(id).unwrap().style));
    }
}

#[test]
fn animation_current_color_sparse_endpoints_keep_symbolic_underlying_paint() {
    for (animation, rules, expected) in [
        ("colorize 1s linear,sparse 1s linear",
            "@keyframes sparse{to{fill-color:white}}", Color::rgb(192, 128, 192)),
        ("sparse 1s linear,colorize 1s linear",
            "@keyframes sparse{from{fill-color:white}}", Color::rgb(192, 128, 192)),
        ("sparsecolor 1s linear,paint 1s linear",
            "@keyframes sparsecolor{to{color:blue}}", Color::rgb(192, 128, 192)),
    ] {
        let (_, mut document, id) = fixture(animation, rules);
        let start = align_starts(&mut document);
        let now = start + std::time::Duration::from_millis(500);
        assert_eq!(frame_colors(&document, now)[&id], Color::rgb(128, 0, 128));
        document.tick_animations(now);
        assert_eq!(paint_color(&document, id, "fill-color"), expected, "{animation}");
    }
}

#[test]
fn animation_current_color_prefixed_paint_nonmidpoint_weights_use_frame_color() {
    for property in ["-webkit-text-fill-color", "-webkit-text-stroke-color"] {
        for animation in ["colorize 1s linear,prefix 1s linear", "prefix 1s linear,colorize 1s linear"] {
            for (milliseconds, color, expected) in [
                (250, Color::rgb(191, 0, 64), Color::rgb(207, 64, 112)),
                (750, Color::rgb(64, 0, 191), Color::rgb(207, 191, 239)),
            ] {
                let rules = format!("@keyframes prefix{{from{{{property}:currentcolor}}to{{{property}:white}}}}");
                let (_, mut document, id) = fixture(animation, &rules);
                let start = align_starts(&mut document);
                let now = start + std::time::Duration::from_millis(milliseconds);
                assert_eq!(frame_colors(&document, now)[&id], color);
                document.tick_animations(now);
                assert_eq!(paint_color(&document, id, property), expected, "{property}, {animation}, {milliseconds}ms");
            }
        }
    }
}

#[test]
fn animation_current_color_prefixed_transparent_endpoints_mix_premultiplied() {
    for property in ["-webkit-text-fill-color", "-webkit-text-stroke-color"] {
        for (from, to, milliseconds, expected) in [
            ("transparent", "currentcolor", 250, Color::rgba(191, 0, 64, 64)),
            ("currentcolor", "transparent", 750, Color::rgba(64, 0, 191, 64)),
        ] {
            let rules = format!("@keyframes prefix{{from{{{property}:{from}}}to{{{property}:{to}}}}}");
            let (_, mut document, id) = fixture("colorize 1s linear,prefix 1s linear", &rules);
            let start = align_starts(&mut document);
            document.tick_animations(start + std::time::Duration::from_millis(milliseconds));
            assert_eq!(paint_color(&document, id, property), expected, "{property}, {from} -> {to}");
        }
    }
}

#[test]
fn animation_current_color_sampled_glyph_pixels_match_static_reference() {
    for scale in [1.0, 2.0] {
        for (property, geometry) in [
            ("fill-color", ""),
            ("-webkit-text-fill-color", ""),
            ("stroke-color", "fill-color:transparent;stroke-width:3px;"),
            ("-webkit-text-stroke-color", "-webkit-text-fill-color:transparent;-webkit-text-stroke-width:3px;"),
        ] {
            let scene = |paint: &str, keyframes: &str| format!("<!doctype html>\
                <style>body{{margin:0}}#owner{{font:700 48px/64px 'Rune Cache Fixture';\
                color:red;{geometry}{paint}}}{keyframes}</style>\
                <div id=owner><span>OUR</span></div>");
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let source = scene("animation:colorize 1s linear,paint 1s linear;",
                &format!("@keyframes colorize{{from{{color:red}}to{{color:blue}}}}\
                    @keyframes paint{{from{{{property}:currentcolor}}to{{{property}:white}}}}"));
            let mut document = renderer.load_html_vp(&source, 400.0, 140.0);
            let id = document.get_element_by_id("owner").unwrap();
            let original = document.get_box_by_id(id).unwrap().style.clone();
            let generation = document.layout_generation;
            let start = align_starts(&mut document);
            let mut pixels = tiny_skia::Pixmap::new((400.0 * scale) as u32,
                (140.0 * scale) as u32).unwrap();
            let mut first = None;
            for (milliseconds, expected) in [
                (250, Color::rgb(207, 64, 112)),
                (750, Color::rgb(207, 191, 239)),
                (250, Color::rgb(207, 64, 112)),
            ] {
                document.tick_animations(start + std::time::Duration::from_millis(milliseconds));
                // Isolate sampling and glyph transport from regional damage admission.
                renderer.invalidate_display_list();
                renderer.render(&mut document, &mut pixels, scale);
                let mut reference = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let mut reference_doc = reference.load_html_vp(&scene(
                    &format!("{property}:{};", color_to_rgba(expected)), ""), 400.0, 140.0);
                let mut expected_pixels = tiny_skia::Pixmap::new(pixels.width(), pixels.height()).unwrap();
                reference.render(&mut reference_doc, &mut expected_pixels, scale);
                assert!(pixels.data() == expected_pixels.data(),
                    "{property} at {milliseconds}ms, DPR {scale}");
                assert!(pixels.pixels().iter().any(|pixel|
                    pixel.red() == expected.r && pixel.green() == expected.g && pixel.blue() == expected.b),
                    "nonempty sampled glyph ink: {property}, DPR {scale}");
                if milliseconds == 250 {
                    if let Some(first) = &first { assert!(pixels.data() == first); }
                    else { first = Some(pixels.data().to_vec()); }
                }
                assert!(std::sync::Arc::ptr_eq(&original, &document.get_box_by_id(id).unwrap().style));
                assert_eq!(document.layout_generation, generation);
            }
        }
    }
}
