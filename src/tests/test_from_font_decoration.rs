use super::*;
use crate::renderer::display_list::{DecorationThicknessSource, PaintCmd};
use crate::renderer::display_list_builder::build_display_list_full_with_font_system;

fn metric_oracle(fonts: &mut cosmic_text::FontSystem, family: &str) -> Option<f32> {
    let family = resolve_css_family(fonts, family);
    let id = fonts.db().query(&fontdb::Query { families: &[family.as_family()],
        weight: Weight::NORMAL, style: CTextStyle::Normal, stretch: Stretch::Normal })?;
    let font = fonts.get_font(id, Weight::NORMAL)?;
    let metrics = font.metrics();
    let width = metrics.underline?.thickness;
    (metrics.units_per_em != 0 && width.is_finite() && width > 0.0)
        .then(|| width / f32::from(metrics.units_per_em))
}

fn ratio(fonts: &mut cosmic_text::FontSystem, family: &str) -> Option<f32> {
    font_underline_thickness_ratio(fonts, family, Weight::NORMAL, CTextStyle::Normal, Stretch::Normal)
}

#[test]
fn from_font_decoration_metric_cache_reuses_faces_and_refreshes_unavailable_identity() {
    let _restore = capture_font_metric_environment().install();
    FONT_UNDERLINE_RATIOS.with(|cache| cache.borrow_mut().clear());
    FONT_UNDERLINE_FACE_READS.with(|reads| reads.set(0));
    let mut empty = cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), fontdb::Database::new());
    assert_eq!(ratio(&mut empty, "Rune Cache Fixture"), None);
    assert_eq!(ratio(&mut empty, "Rune Cache Fixture"), None);
    let source = cache_test_font_system(false);
    let mut face = source.db().faces().next().unwrap().clone();
    face.id = fontdb::ID::dummy();
    empty.db_mut().push_face_info(face);
    let expected = metric_oracle(&mut empty, "Rune Cache Fixture").expect("fixture underline metric");
    for _ in 0..12 { assert_eq!(ratio(&mut empty, "Missing, Rune Cache Fixture"), Some(expected)); }
    assert_eq!(FONT_UNDERLINE_FACE_READS.with(|reads| reads.get()), 1);
    set_font_metric_override("Rune Cache Fixture", FontMetricOverride {
        size_adjust: Some(1.5), ..Default::default() });
    assert_eq!(ratio(&mut empty, "Missing, Rune Cache Fixture"), Some(expected), "normalized width excludes size-adjust");
    assert_eq!(FONT_UNDERLINE_FACE_READS.with(|reads| reads.get()), 2, "metric revision refreshes the identity");
    let mut style = ComputedStyle::default();
    style.font.font_family = "Rune Cache Fixture".into();
    style.box_.text_decoration.underline = true;
    style.rare_mut().text_decoration_from_font = true;
    let before = style.clone();
    let mut engine = LayoutEngine::new();
    engine.font_system = Some(&mut empty);
    let used = decoration_paint_style(&engine, &style, 20.0);
    assert_eq!(used.box_.text_decoration_thickness, CssLength::Px(expected * 20.0 * 1.5));
    assert_eq!(style, before, "paint preparation must not replace the computed keyword");
    let ordinary = ComputedStyle::default();
    assert!(matches!(decoration_paint_style(&engine, &ordinary, 20.0), std::borrow::Cow::Borrowed(_)));
}

fn record(renderer: &mut crate::Renderer, doc: &crate::Document) -> Vec<PaintCmd> {
    build_display_list_full_with_font_system(&doc.root, 500.0, 200.0, 0.0, 0.0,
        0, 0, &Default::default(), "", Some(&mut renderer.font_system)).commands
}

#[test]
fn from_font_decoration_owner_width_survives_descendant_font_and_thickness_changes() {
    for display in ["block", "flex", "grid"] {
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        let expected = metric_oracle(&mut renderer.font_system, "Rune Cache Fixture").unwrap() * 40.0;
        let html = format!("<!doctype html><style>body{{margin:0;background:white}}\
            #owner{{display:{display};font:40px/80px 'Rune Cache Fixture';text-decoration:underline from-font red;\
            text-decoration-skip-ink:none}}span{{font-size:70px;text-decoration-thickness:17px}}</style>\
            <div id=owner><span id=child>Large</span></div>");
        let mut doc = renderer.load_html_vp(&html, 500.0, 200.0);
        let child = doc.get_element_by_id("child").unwrap();
        assert_eq!(doc.computed_style_property_current(child, "text-decoration-thickness"), "17px");
        assert_eq!(doc.computed_style_property_current(doc.get_element_by_id("owner").unwrap(),
            "text-decoration-thickness"), "from-font");
        let commands = record(&mut renderer, &doc);
        let decoration = commands.iter().find_map(|command| match command {
            PaintCmd::Text { text, decoration, .. } if text.contains("Large") => Some(decoration), _ => None,
        }).expect("descendant text command");
        assert!((decoration.thickness - expected).abs() < 0.0001,
            "owner width, not child font/17px: display={display}, {decoration:?}, expected={expected}");
        assert_eq!(decoration.thickness_source, DecorationThicknessSource::OwnerFont);
        for dpr in [1.0, 2.0] {
            let mut actual = tiny_skia::Pixmap::new((500.0 * dpr) as u32, (200.0 * dpr) as u32).unwrap();
            renderer.render(&mut doc, &mut actual, dpr);
            let reference = html.replace("underline from-font red", &format!("underline {}px red", (expected * dpr).round().max(1.0) / dpr))
                .replace("text-decoration-thickness:17px", "text-decoration-thickness:auto");
            let mut fresh = crate::Renderer::from_font_system(cache_test_font_system(false));
            let mut reference = fresh.load_html_vp(&reference, 500.0, 200.0);
            let mut pixels = tiny_skia::Pixmap::new(actual.width(), actual.height()).unwrap();
            fresh.render(&mut reference, &mut pixels, dpr);
            assert!(actual.data() == pixels.data(), "owner/reference pixels: {display}, DPR={dpr}, first differing byte={:?}",
                actual.data().iter().zip(pixels.data()).position(|(a,b)| a != b));
        }
    }
}

#[test]
fn from_font_decoration_font_arrival_replaces_owner_paint_width_and_keeps_keyword() {
    let _restore = capture_font_metric_environment().install();
    set_font_metric_override("Incoming Underline", FontMetricOverride { size_adjust: Some(1.75), ..Default::default() });
    let mut renderer = Box::new(crate::Renderer::from_font_system(cache_test_font_system(false)));
    let html = "<!doctype html><style>#owner{font:40px/70px 'Incoming Underline','Rune Cache Fixture';\
        text-decoration:underline from-font red}span{font-size:60px}</style><p id=owner><span>Arrival</span></p>";
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(html), 500.0, 200.0);
    frame.engine.font_system = Some(&mut renderer.font_system);
    frame.update_frame();
    let width = |commands: Vec<PaintCmd>| commands.into_iter().find_map(|command| match command {
        PaintCmd::Text { text, decoration, .. } if text.contains("Arrival") => Some(decoration.thickness), _ => None,
    }).expect("arrival text");
    let initial = width(record(&mut renderer, &frame.doc));
    let mut face = renderer.font_system.db().faces().next().unwrap().clone();
    face.id = fontdb::ID::dummy();
    face.families = vec![("Incoming Underline".into(), fontdb::Language::English_UnitedStates)];
    renderer.font_system.db_mut().push_face_info(face);
    frame.doc.mark_font_usage_changed();
    frame.commit_font_change();
    frame.update_frame();
    let arrived = width(record(&mut renderer, &frame.doc));
    assert!((arrived - initial * 1.75).abs() < 0.0001, "{initial} -> {arrived}");
    assert_eq!(width(record(&mut renderer, &frame.doc)), arrived, "warm retained layout preserves owner metric");
    let owner = frame.doc.get_element_by_id("owner").unwrap();
    assert_eq!(frame.doc.computed_style_property_current(owner, "text-decoration-thickness"), "from-font");
}

#[test]
fn from_font_decoration_control_replay_matches_device_pixel_metric_oracle_dpr1_dpr2() {
    use crate::renderer::display_list_replay::replay_commands_with_scroll;
    let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
    let ratio = metric_oracle(&mut renderer.font_system, "Rune Cache Fixture").unwrap();
    // Select a sub-CSS-pixel metric whose DPR2 result exposes premature clamping.
    let font_px = 0.75 / ratio;
    let doc = renderer.load_html_vp(&format!("<!doctype html><style>body{{margin:0;background:white}}\
        input{{appearance:none;width:220px;height:65px;font:{font_px}px/40px 'Rune Cache Fixture';\
        text-decoration:underline from-font red;text-decoration-skip-ink:none}}</style><input value=Control>"), 500.0, 200.0);
    let commands = record(&mut renderer, &doc);
    assert!(commands.iter().any(|command| matches!(command, PaintCmd::FormElement { value_typography: Some(style), .. }
        if style.decoration.thickness_source == DecorationThicknessSource::FirstAvailableFont)));
    for dpr in [1.0, 2.0] {
        let mut expected = commands.clone();
        for command in &mut expected {
            if let PaintCmd::FormElement { value_typography: Some(style), .. } = command {
                style.decoration.thickness = (ratio * font_px * dpr).round().max(1.0) / dpr;
                style.decoration.thickness_source = DecorationThicknessSource::Length;
            }
        }
        let mut actual = tiny_skia::Pixmap::new((500.0 * dpr) as u32, (200.0 * dpr) as u32).unwrap();
        let mut reference = tiny_skia::Pixmap::new(actual.width(), actual.height()).unwrap();
        let mut glyphs = cosmic_text::SwashCache::new();
        replay_commands_with_scroll(&commands, &mut actual, dpr, &mut renderer.font_system, &mut glyphs, 0.0, 0.0);
        replay_commands_with_scroll(&expected, &mut reference, dpr, &mut renderer.font_system, &mut glyphs, 0.0, 0.0);
        assert!(actual.data() == reference.data(), "control metric oracle DPR={dpr}, first differing byte={:?}",
            actual.data().iter().zip(reference.data()).position(|(a,b)| a != b));
        assert!(actual.pixels().iter().any(|pixel| pixel.red() > 150 && pixel.green() < 80 && pixel.blue() < 80),
            "the control must actually paint its red underline");
    }
}
