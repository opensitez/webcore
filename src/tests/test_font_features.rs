use crate::layout::hit_test::get_caret_x;
use crate::layout::inline_layout::{
    cache_test_font_system, collect_flat_text, measure_text_width_fs_attrs_features,
};
use crate::renderer::display_list::{DisplayList, PaintCmd};
use crate::renderer::display_list_builder::build_display_list_full_with_font_system;
use crate::{Document, Renderer};

const TEXT: &str = "office AVAVAV";
const ON: &str = "'kern' on, 'liga' on";
const OFF: &str = "'kern' off, 'liga' off";
const FACES: &str = r#"
    @font-face { font-family:FeatureOff; src:local('Roboto-Regular');
        font-feature-settings:'kern' off,'liga' off; }
    @font-face { font-family:FeatureOn; src:local('Roboto-Regular');
        font-feature-settings:'kern' on,'liga' on; }
    html { overflow:hidden; }
    body { margin:0; background:white; color:black; }
    #target { display:block; margin:0; padding:0; border:0; width:580px;
        height:96px; font-size:40px; line-height:48px; white-space:pre;
        background:white; color:black; caret-color:cyan; }
"#;

fn renderer(scale: f32) -> Renderer {
    let mut renderer = Renderer::from_font_system(cache_test_font_system(false));
    renderer.set_scale(scale);
    renderer
}

#[test]
fn variant_features_match_low_level_requests_in_text_controls_and_carets() {
    for scale in [1.0, 2.0] {
        for kind in ["text", "input", "textarea", "placeholder"] {
            for (variant, explicit, reference) in [
                ("font-variant-ligatures:common-ligatures", "normal", "'liga' 1,'clig' 1"),
                ("font-variant-ligatures:none", "normal", "'liga' 0,'clig' 0,'dlig' 0,'hlig' 0,'calt' 0"),
                ("font-variant-numeric:oldstyle-nums tabular-nums slashed-zero", "normal", "'onum' 1,'tnum' 1,'zero' 1"),
                ("font-variant-east-asian:jis04 full-width ruby", "normal", "'jp04' 1,'fwid' 1,'ruby' 1"),
                ("font-variant-ligatures:none", "'liga' 1", "'liga' 1,'clig' 0,'dlig' 0,'hlig' 0,'calt' 0"),
                ("font-variant-caps:small-caps", "normal", "'smcp' 1"),
                ("font-variant-caps:all-small-caps", "normal", "'smcp' 1,'c2sc' 1"),
                ("font-variant-caps:petite-caps", "normal", "'pcap' 1"),
                ("font-variant-caps:all-petite-caps", "normal", "'pcap' 1,'c2pc' 1"),
                ("font-variant-caps:unicase", "normal", "'unic' 1"),
                ("font-variant-caps:titling-caps", "normal", "'titl' 1"),
                ("font-variant-position:sub", "normal", "'subs' 1"),
                ("font-variant-position:super", "normal", "'sups' 1"),
                ("font-variant:all-small-caps super", "'smcp' 0,'sups' 0", "'c2sc' 1,'smcp' 0,'sups' 0"),
            ] {
                let paint = |variant: &str, explicit: &str| {
                    let mut renderer = renderer(scale);
                    let mut doc = renderer.load_html_vp(&format!(
                        "<style>{FACES}#target{{font-family:FeatureOff;font-synthesis:none;{variant};font-feature-settings:{explicit}}}</style>{}",
                        markup(kind)), 600.0, 180.0);
                    if matches!(kind, "input" | "textarea") {
                        let id = doc.get_element_by_id("target").unwrap();
                        doc.focused_box = id;
                        assert!(doc.set_selection_range(id, TEXT.len() as u32, TEXT.len() as u32, None));
                    }
                    let mut pixels = tiny_skia::Pixmap::new((600.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
                    renderer.render(&mut doc, &mut pixels, scale);
                    pixels
                };
                assert_eq!(paint(variant, explicit).data(), paint("", reference).data(),
                    "{kind} at {scale}: {variant} / {explicit}");
            }
        }
    }
}

#[test]
fn streamed_variant_rules_refresh_inherited_shapes_without_changing_node_ids() {
    let mut fonts = cache_test_font_system(false);
    let mut frame = crate::frame::EngineFrame::empty(600.0, 180.0);
    frame.start_streaming("https://variant.test/");
    frame.engine.font_system = Some(&mut fonts);
    frame.feed_html_chunk(format!("<style>{FACES}#host{{font-family:FeatureOff}}</style><div id=host>{}</div>", markup("text")).as_bytes());
    frame.update_frame();
    let id = frame.doc.get_element_by_id("target").unwrap();
    let initial = geometry(&frame.doc, "target");
    let mut reference_rules = String::new();
    for (css, tags) in [
        ("#host{font-variant-ligatures:common-ligatures}", vec![("clig", 1), ("liga", 1)]),
        ("#host{font-feature-settings:'liga' 0}", vec![("clig", 1), ("liga", 0)]),
        ("#host{font-variant:all-small-caps super;font-feature-settings:normal}", vec![("c2sc", 1), ("smcp", 1), ("sups", 1)]),
        ("#host{font-variant:all-petite-caps sub}", vec![("c2pc", 1), ("pcap", 1), ("subs", 1)]),
        ("#host{font-variant:normal}", vec![]),
        ("#host{font-variant-ligatures:normal;font-feature-settings:normal}", vec![]),
    ] {
        frame.feed_html_chunk(format!("<style>{css}</style>").as_bytes());
        frame.update_frame();
        assert_eq!(frame.doc.get_element_by_id("target"), Some(id));
        let node = frame.doc.get_node(id).unwrap();
        // `Wcap`/`Wpos` are the private caps/position-request markers for per-face synthesis.
        let actual: Vec<_> = node.style.shaping_font_features().into_iter().flat_map(|features|
            features.features.clone()).filter(|feature| !matches!(feature.tag.as_bytes(), b"Wcap" | b"Wpos"))
            .map(|feature| (String::from_utf8_lossy(feature.tag.as_bytes()).into_owned(), feature.value)).collect();
        let expected: Vec<_> = tags.into_iter().map(|(tag, value)| (tag.to_string(), value)).collect();
        assert_eq!(actual, expected);
        reference_rules.push_str(css);
        let mut reference_renderer = renderer(1.0);
        let reference = reference_renderer.load_html_vp(&format!(
            "<style>{FACES}#host{{font-family:FeatureOff}}{reference_rules}</style><div id=host>{}</div>",
            markup("text")), 600.0, 180.0);
        let reference_geometry = geometry(&reference, "target");
        let streamed_geometry = geometry(&frame.doc, "target");
        assert!((streamed_geometry.0 - reference_geometry.0).abs() < 0.05);
        assert_eq!(streamed_geometry.1.len(), reference_geometry.1.len());
        for (streamed, cold) in streamed_geometry.1.iter().zip(&reference_geometry.1) {
            assert!((streamed - cold).abs() < 0.05, "stale variant caret after {css}");
        }
    }
    assert_eq!(geometry(&frame.doc, "target"), initial);
}

fn markup(kind: &str) -> String {
    match kind {
        "text" => format!("<div id=target>{TEXT}</div>"),
        "input" => format!("<input id=target value='{TEXT}'>"),
        "textarea" => format!("<textarea id=target>{TEXT}</textarea>"),
        "placeholder" => format!("<input id=target placeholder='{TEXT}'>"),
        _ => unreachable!(),
    }
}

fn scene(kind: &str, family: &str, settings: &str, scale: f32) -> tiny_skia::Pixmap {
    let mut renderer = renderer(scale);
    let mut doc = renderer.load_html_vp(
        &format!("<style>{FACES}#target{{font-family:{family};font-feature-settings:{settings}}}</style>{}", markup(kind)),
        600.0, 180.0,
    );
    if matches!(kind, "input" | "textarea") {
        let id = doc.get_element_by_id("target").unwrap();
        doc.focused_box = id;
        assert!(doc.set_selection_range(id, TEXT.len() as u32, TEXT.len() as u32, None));
    }
    let mut pixels =
        tiny_skia::Pixmap::new((600.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
    renderer.render(&mut doc, &mut pixels, scale);
    pixels
}

fn caret_x(pixels: &tiny_skia::Pixmap, scale: f32) -> f32 {
    (0..pixels.height())
        .find_map(|y| {
            (0..pixels.width()).find(|&x| {
                let p = pixels.pixel(x, y).unwrap();
                p.alpha() > 200 && p.red() < 30 && p.green() > 200 && p.blue() > 200
            })
        })
        .expect("focused control paints its caret") as f32
        / scale
}

fn display_list(renderer: &mut Renderer, doc: &Document) -> DisplayList {
    build_display_list_full_with_font_system(
        &doc.root,
        600.0,
        180.0,
        0.0,
        0.0,
        0,
        0,
        &std::collections::HashSet::new(),
        "",
        Some(&mut renderer.font_system),
    )
}

fn geometry(doc: &Document, id: &str) -> (f32, Vec<f32>) {
    let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
    let line = &node.layout.line_cache[0];
    let flat = collect_flat_text(node);
    let carets = (0..=TEXT.len())
        .map(|offset| {
            get_caret_x(
                &flat,
                &node.layout.inline_runs,
                line,
                line.text_start + offset,
            ) - line.x
        })
        .collect();
    (line.width, carets)
}

#[test]
fn element_features_override_face_defaults_in_text_controls_and_placeholders() {
    for scale in [1.0, 2.0] {
        for kind in ["text", "input", "textarea", "placeholder"] {
            let disabled = scene(kind, "FeatureOff", "normal", scale);
            let enabled = scene(kind, "FeatureOn", "normal", scale);
            assert_ne!(
                disabled.data(),
                enabled.data(),
                "fixture must discriminate {kind} features at {scale}"
            );
            let explicit_on = scene(kind, "FeatureOff", ON, scale);
            assert_eq!(
                explicit_on.data(),
                enabled.data(),
                "element settings override disabled face: {kind}/{scale}"
            );
            let explicit_off = scene(kind, "FeatureOn", OFF, scale);
            assert_eq!(
                explicit_off.data(),
                disabled.data(),
                "element settings override enabled face: {kind}/{scale}"
            );
            if matches!(kind, "input" | "textarea") {
                assert!(
                    (caret_x(&enabled, scale) - caret_x(&disabled, scale)).abs() > 1.0,
                    "native caret must track the feature-dependent advance: {kind}/{scale}"
                );
            }
        }
    }
}

#[test]
fn inherited_and_placeholder_specific_features_reach_paint_commands() {
    let mut renderer = renderer(1.0);
    let doc = renderer.load_html_vp(
        &format!(
            r#"<style>{FACES}
        #parent{{font-family:FeatureOff;font-feature-settings:{ON}}}
        #target{{height:48px}}
        input,textarea{{display:block;height:40px;padding:0;border:0;
            font-family:inherit;font-feature-settings:inherit;font-size:40px}}
        #placeholder::placeholder{{font-feature-settings:{OFF}}}
        </style><div id=parent><div id=target>{TEXT}</div>
        <input value='{TEXT}'><textarea>{TEXT}</textarea>
        <input id=placeholder placeholder='{TEXT}'></div>"#
        ),
        600.0,
        180.0,
    );
    let target = doc
        .get_node(doc.get_element_by_id("target").unwrap())
        .unwrap();
    let expected = target
        .style
        .shaping_font_features()
        .expect("inherited explicit features");
    let list = display_list(&mut renderer, &doc);
    let mut text_count = 0;
    let mut value_count = 0;
    let mut placeholder_count = 0;
    for command in &list.commands {
        match command {
            PaintCmd::Text {
                text,
                font_features,
                ..
            } if text == TEXT => {
                assert_eq!(font_features.as_deref(), Some(expected.as_ref()));
                text_count += 1;
            }
            PaintCmd::FormElement {
                value,
                value_typography,
                placeholder,
                placeholder_typography,
                ..
            } => {
                if value == TEXT {
                    assert_eq!(
                        value_typography.as_ref().unwrap().font_features.as_deref(),
                        Some(expected.as_ref())
                    );
                    value_count += 1;
                }
                if placeholder == TEXT {
                    let features = placeholder_typography
                        .as_ref()
                        .unwrap()
                        .font_features
                        .as_ref()
                        .unwrap();
                    assert_eq!(features.features.len(), 2);
                    assert!(features.features.iter().all(|feature| feature.value == 0));
                    placeholder_count += 1;
                }
            }
            _ => {}
        }
    }
    assert!(text_count > 0);
    assert_eq!(value_count, 2);
    assert_eq!(placeholder_count, 1);
}

#[test]
fn feature_measurement_cache_and_inline_carets_match_face_override() {
    for scale in [1.0, 2.0] {
        let mut renderer = renderer(scale);
        let doc = renderer.load_html_vp(
            &format!(
                r#"<style>{FACES}
            .row{{font:40px/48px FeatureOff;white-space:pre}}
            #on{{font-feature-settings:{ON}}}#reference{{font-family:FeatureOn}}
            </style><div id=off class=row>{TEXT}</div><div id=on class=row>{TEXT}</div>
            <div id=reference class=row>{TEXT}</div>"#
            ),
            600.0,
            180.0,
        );
        let off = geometry(&doc, "off");
        let on = geometry(&doc, "on");
        let reference = geometry(&doc, "reference");
        assert!(
            (on.0 - off.0).abs() > 1.0,
            "fixture must distinguish feature widths"
        );
        assert!((on.0 - reference.0).abs() < 0.05);
        for (actual, expected) in on.1.iter().zip(&reference.1) {
            assert!(
                (actual - expected).abs() < 0.05,
                "feature-aware caret at {scale}: {on:?} vs {reference:?}"
            );
        }
        let node = doc.get_node(doc.get_element_by_id("on").unwrap()).unwrap();
        let features = node.style.shaping_font_features().unwrap();
        // Alternate identical measurement keys except for the explicit features.
        for explicit in [None, Some(features.as_ref()), None, Some(features.as_ref())] {
            let width = measure_text_width_fs_attrs_features(
                &mut renderer.font_system,
                TEXT,
                40.0,
                cosmic_text::Weight::NORMAL,
                cosmic_text::Style::Normal,
                scale,
                "FeatureOff",
                cosmic_text::Stretch::Normal,
                explicit, None,
            );
            let expected = if explicit.is_some() { on.0 } else { off.0 };
            assert!(
                (width - expected).abs() < 0.05,
                "measurement cache must include explicit features: {width} vs {expected}"
            );
        }
    }
}

#[test]
fn content_sized_input_placeholder_uses_pseudo_features_and_font_size() {
    for scale in [1.0, 2.0] {
        let mut renderer = renderer(scale);
        let doc = renderer.load_html_vp(&format!(r#"<style>{FACES}
            input{{display:block;width:auto;field-sizing:content;padding:0;border:0;
                font:12px/48px FeatureOff;letter-spacing:0;word-spacing:0}}
            input::placeholder{{font-size:40px}}
            #override::placeholder{{font-feature-settings:{ON}}}
            #reference{{font-family:FeatureOn}}
            </style><input id=disabled placeholder='{TEXT}'>
            <input id=override placeholder='{TEXT}'>
            <input id=reference placeholder='{TEXT}'>"#), 600.0, 180.0);
        let width = |id| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.content_rect.w;
        let disabled = width("disabled");
        let overridden = width("override");
        let reference = width("reference");
        assert!((overridden - disabled).abs() > 1.0,
            "content sizing must distinguish explicit placeholder features at scale {scale}");
        assert!((overridden - reference).abs() < 0.05,
            "placeholder override must match enabled face defaults: {overridden} vs {reference}");
        let measured = measure_text_width_fs_attrs_features(
            &mut renderer.font_system, TEXT, 40.0, cosmic_text::Weight::NORMAL,
            cosmic_text::Style::Normal, scale, "FeatureOn", cosmic_text::Stretch::Normal, None, None,
        );
        // Content sizing uses the unrounded advance, as Chrome 155 does.
        assert!((reference - measured).abs() < 0.05,
            "empty input must measure the 40px placeholder, not its 12px value font: {reference} vs {measured}");
    }
}

#[test]
fn streamed_feature_rules_refresh_retained_widths_carets_and_paint() {
    let mut fonts = cache_test_font_system(false);
    let mut frame = crate::frame::EngineFrame::empty(600.0, 180.0);
    frame.start_streaming("https://example.test/");
    frame.engine.font_system = Some(&mut fonts);
    frame.feed_html_chunk(
        format!(
            "<style>{FACES}#target,input,textarea{{font-family:FeatureOff}}\
             #target{{height:48px}}input,textarea{{display:block;height:40px;\
             padding:0;border:0;font-size:40px;line-height:48px}}</style>\
             {}<input value='{TEXT}'><textarea>{TEXT}</textarea><input placeholder='{TEXT}'>",
            markup("text"),
        )
        .as_bytes(),
    );
    frame.update_frame();
    let id = frame.doc.get_element_by_id("target").unwrap();
    let disabled = geometry(&frame.doc, "target");
    let mut enabled = None;
    for (settings, explicit) in [(ON, true), ("normal", false), (ON, true)] {
        frame.feed_html_chunk(
            format!("<style>#target,input,textarea{{font-feature-settings:{settings}}}</style>")
                .as_bytes(),
        );
        frame.update_frame();
        assert_eq!(frame.doc.get_element_by_id("target"), Some(id));
        let current = geometry(&frame.doc, "target");
        if explicit {
            assert!(
                (current.0 - disabled.0).abs() > 1.0,
                "streamed override must invalidate width"
            );
            if let Some(previous) = &enabled {
                assert_eq!(&current, previous);
            }
            enabled = Some(current);
        } else {
            assert_eq!(
                current, disabled,
                "normal restores face defaults and caret geometry"
            );
        }
        let list = build_display_list_full_with_font_system(
            &frame.doc.root,
            600.0,
            180.0,
            0.0,
            0.0,
            0,
            0,
            &std::collections::HashSet::new(),
            "",
            Some(&mut fonts),
        );
        let mut painted = 0;
        let mut values = 0;
        let mut placeholders = 0;
        for command in &list.commands {
            if let PaintCmd::Text {
                text,
                font_features,
                ..
            } = command
                && text == TEXT
            {
                assert_eq!(font_features.is_some(), explicit);
                painted += 1;
            }
            if let PaintCmd::FormElement {
                value,
                value_typography,
                placeholder,
                placeholder_typography,
                ..
            } = command
            {
                if value == TEXT {
                    assert_eq!(
                        value_typography.as_ref().unwrap().font_features.is_some(),
                        explicit
                    );
                    values += 1;
                }
                if placeholder == TEXT {
                    assert_eq!(
                        placeholder_typography
                            .as_ref()
                            .unwrap()
                            .font_features
                            .is_some(),
                        explicit
                    );
                    placeholders += 1;
                }
            }
        }
        assert!(painted > 0);
        assert_eq!(values, 2);
        assert_eq!(placeholders, 1);
    }
}
