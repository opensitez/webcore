use crate::renderer::display_list::{DisplayList, PaintCmd};
use crate::renderer::display_list_builder::{build_display_list, build_display_list_full};
use crate::renderer::display_list_replay::{
    replay, replay_with_scroll, replay_with_scroll_and_transform_overrides,
};
use crate::types::*;
use std::collections::HashMap;

const CSS: &str = include_str!("../../examples/html/aws_spinner.css");
const SIZE: f32 = 64.0;
const BACKGROUND: Color = Color::rgb(17, 27, 38);

fn border_colors(style: &ComputedStyle) -> [Color; 4] {
    [
        style.border.border_top_color,
        style.border.border_right_color,
        style.border.border_bottom_color,
        style.border.border_left_color,
    ]
}

#[test]
fn aws_spinner_currentcolor_shorthand_compiled_expansion_preserves_transparent_sides() {
    let current = Color::rgb(12, 34, 56);
    let transparent = Color::TRANSPARENT;
    for (value, expected) in [
        ("currentcolor", [current; 4]),
        (
            "currentcolor transparent",
            [current, transparent, current, transparent],
        ),
        (
            "transparent currentcolor transparent",
            [transparent, current, transparent, current],
        ),
        (
            "currentcolor transparent transparent currentcolor",
            [current, transparent, transparent, current],
        ),
    ] {
        for compiled in [false, true] {
            let mut style = ComputedStyle::default();
            if compiled {
                let mut rule = crate::css::CssRule::default();
                rule.declarations
                    .insert("border-color".into(), value.into());
                rule.compile_declarations();
                assert_eq!(rule.compiled_decls.len(), 1);
                let (id, parsed) = &rule.compiled_decls[0];
                assert!(
                    matches!(parsed, CssValue::Raw(_)),
                    "shorthand must retain expansion"
                );
                crate::css::apply_css_value(&mut style, *id, parsed);
            } else {
                crate::css::apply_property(&mut style, "border-color", value);
            }
            crate::css::apply_property(&mut style, "color", "rgb(12,34,56)");
            crate::css::finalize_current_color(&mut style);
            assert_eq!(
                border_colors(&style),
                expected,
                "{value}, compiled={compiled}"
            );
        }
    }
}

#[test]
fn aws_spinner_currentcolor_longhand_override_preserves_other_pending_properties() {
    let mut style = ComputedStyle::default();
    for (property, value) in [
        ("outline-color", "currentcolor"),
        (
            "border-color",
            "currentcolor transparent transparent currentcolor",
        ),
        ("border-top-color", "transparent"),
        ("border-bottom-color", "currentcolor"),
        ("color", "rgb(12,34,56)"),
    ] {
        crate::css::apply_property(&mut style, property, value);
    }
    crate::css::finalize_current_color(&mut style);
    let current = Color::rgb(12, 34, 56);
    assert_eq!(
        border_colors(&style),
        [Color::TRANSPARENT, Color::TRANSPARENT, current, current]
    );
    assert_eq!(style.border.outline_color, current);
}

#[test]
fn aws_spinner_pseudo_currentcolor_sample_and_restore_preserve_transparent_sides() {
    let (mut doc, ids) = seed();
    let canonical = [
        Color::WHITE,
        Color::TRANSPARENT,
        Color::TRANSPARENT,
        Color::WHITE,
    ];
    for angle in [0, 45, 120] {
        let mut overrides = samples(ids, [angle as f32; 3]);
        for id in &ids[1..] {
            overrides.get_mut(id).unwrap().extend([
                (
                    "border-color".into(),
                    "currentcolor transparent transparent currentcolor".into(),
                ),
                ("color".into(), "rgb(12,34,56)".into()),
            ]);
        }
        let restore = crate::css::apply_animation_overrides_scoped(&mut doc.root, &overrides);
        let spinner = crate::dom::query_selector(&doc.root, "#spinner").unwrap();
        for half in &spinner.children {
            let current = Color::rgb(12, 34, 56);
            assert_eq!(
                border_colors(&half.children[0].style),
                [current, Color::TRANSPARENT, Color::TRANSPARENT, current]
            );
        }
        crate::css::restore_animation_overrides(&mut doc.root, restore);
        let spinner = crate::dom::query_selector(&doc.root, "#spinner").unwrap();
        for half in &spinner.children {
            assert_eq!(border_colors(&half.children[0].style), canonical);
        }
    }
}

fn seed() -> (crate::Document, [u32; 3]) {
    let source = format!(
        "<!doctype html><style>{CSS}html,body{{margin:0;width:64px;height:64px;background:#111b26;color:white}}.awsm-ik-loader-container{{position:absolute;left:24px;top:24px;animation:none!important;transform:rotate(0deg)}}.awsm-ik-loader-container .loader-circle:after{{animation:none!important;transform:rotate(0deg)}}</style><span id=spinner class=awsm-ik-loader-container><span class='loader-circle loader-circle-left'></span><span class='loader-circle loader-circle-right'></span></span>"
    );
    let doc = crate::Renderer::new().load_html_vp(&source, SIZE, SIZE);
    let spinner = crate::dom::query_selector(&doc.root, "#spinner").unwrap();
    let ids = [
        spinner.node_id,
        spinner.children[0].children[0].node_id,
        spinner.children[1].children[0].node_id,
    ];
    (doc, ids)
}

fn samples(ids: [u32; 3], angles: [f32; 3]) -> HashMap<u32, Vec<(String, String)>> {
    ids.into_iter()
        .zip(angles)
        .map(|(id, angle)| {
            (
                id,
                vec![("transform".into(), format!("rotate({angle}deg)"))],
            )
        })
        .collect()
}

fn apply_samples(node: &mut WebCore, samples: &HashMap<u32, Vec<(String, String)>>) {
    if let Some(properties) = samples.get(&node.node_id) {
        for (property, value) in properties {
            crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style), property, value);
        }
    }
    for child in &mut node.children {
        apply_samples(child, samples);
    }
}

fn pixels(list: &DisplayList, scale: f32) -> tiny_skia::Pixmap {
    let mut pixels = tiny_skia::Pixmap::new((SIZE * scale) as u32, (SIZE * scale) as u32).unwrap();
    pixels.fill(tiny_skia::Color::from_rgba8(17, 27, 38, 255));
    replay(list, &mut pixels, scale);
    pixels
}

fn rotation(angle: f32) -> [f32; 6] {
    // Match the recorder's floating-point evaluation order. Near half turns,
    // equivalent regrouping can put an antialiased clip on a different raster edge.
    // Quarter turns are exact, as in the recorder's `rotate()`
    // (`quarter_turn_sin_cos`, Blink's snapping).
    let (s, c) = crate::types::quarter_turn_sin_cos(angle)
        .unwrap_or_else(|| { let radians = angle * std::f32::consts::PI / 180.0; (radians.sin(), radians.cos()) });
    [
        c,
        s,
        -s,
        c,
        34.0 - (c * 34.0 + -s * 34.0),
        34.0 - (s * 34.0 + c * 34.0),
    ]
}

fn oracle(angles: [f32; 3]) -> DisplayList {
    let mut list = DisplayList::new();
    list.push(PaintCmd::FillRect {
        rect: Rect::new(0.0, 0.0, SIZE, SIZE),
        color: BACKGROUND,
        radius: [0.0; 4],
        radius_y: [0.0; 4],
    });
    list.push(PaintCmd::PushTransform {
        node_id: 1,
        transform: rotation(angles[0]),
    });
    for (index, angle) in angles[1..].iter().enumerate() {
        list.push(PaintCmd::PushClip {
            rect: Rect::new(26.0 + index as f32 * 8.0, 26.0, 8.0, 16.0),
            radius: [0.0; 4],
            radius_y: [0.0; 4],
        });
        list.push(PaintCmd::PushTransform {
            node_id: index as u32 + 2,
            transform: rotation(*angle),
        });
        list.push(PaintCmd::Border {
            rect: Rect::new(26.0, 26.0, 16.0, 16.0),
            widths: [2.0; 4],
            colors: [
                Color::WHITE,
                Color::TRANSPARENT,
                Color::TRANSPARENT,
                Color::WHITE,
            ],
            styles: [1; 4],
            radii: [8.0; 4],
            radii_y: [8.0; 4],
            opacity: 1.0,
        });
        list.push(PaintCmd::PopTransform);
        list.push(PaintCmd::PopClip);
    }
    list.push(PaintCmd::PopTransform);
    list
}

#[test]
fn aws_spinner_geometry_border_colors_and_clip_scope() {
    let (doc, ids) = seed();
    let spinner = crate::dom::query_selector(&doc.root, "#spinner").unwrap();
    assert_eq!(
        spinner.layout.border_rect,
        Rect::new(24.0, 24.0, 20.0, 20.0)
    );
    for (index, half) in spinner.children.iter().enumerate() {
        assert_eq!(
            half.layout.padding_rect,
            Rect::new(26.0 + index as f32 * 8.0, 26.0, 8.0, 16.0)
        );
        assert_eq!(
            half.children[0].layout.border_rect,
            Rect::new(26.0, 26.0, 16.0, 16.0)
        );
    }
    let list = build_display_list(&doc.root, SIZE, SIZE);
    let mut transforms = Vec::new();
    let mut clips = Vec::new();
    let mut halves = 0;
    let mut arcs = 0;
    for command in &list.commands {
        match command {
            PaintCmd::PushTransform { node_id, .. } => transforms.push(*node_id),
            PaintCmd::PopTransform => {
                transforms.pop();
            }
            PaintCmd::PushClip { rect, .. } => {
                if rect.w == 8.0 && rect.h == 16.0 {
                    assert!(
                        transforms.contains(&ids[0]),
                        "half clip must rotate with parent"
                    );
                    assert!(
                        !transforms.contains(&ids[1]) && !transforms.contains(&ids[2]),
                        "half clip must not rotate with its arc"
                    );
                    halves += 1;
                }
                clips.push(*rect);
            }
            PaintCmd::PopClip => {
                clips.pop();
            }
            PaintCmd::Border { colors, widths, .. } if widths == &[2.0; 4] => {
                assert_eq!(
                    *colors,
                    [
                        Color::WHITE,
                        Color::TRANSPARENT,
                        Color::TRANSPARENT,
                        Color::WHITE
                    ]
                );
                assert!(transforms.contains(&ids[1]) || transforms.contains(&ids[2]));
                assert!(
                    clips.iter().any(|rect| rect.w == 8.0 && rect.h == 16.0),
                    "deferred transformed pseudo must retain its half clip"
                );
                arcs += 1;
            }
            _ => {}
        }
    }
    assert_eq!((halves, arcs), (2, 2));
}

#[test]
fn aws_spinner_canonical_and_retained_transforms_match_clipped_oracle_dpr1_dpr2() {
    let (doc, ids) = seed();
    let retained = build_display_list(&doc.root, SIZE, SIZE);
    let mut fonts = cosmic_text::FontSystem::new();
    let mut swash = cosmic_text::SwashCache::new();
    for scale in [1.0, 2.0] {
        for angles in [
            [0.0, 0.0, 90.0],
            [45.0, 60.0, 30.0],
            [90.0, 120.0, -30.0],
            [180.0, 30.0, 60.0],
            [270.0, 90.0, 0.0],
        ] {
            let samples = samples(ids, angles);
            let matrices =
                crate::renderer::animation_transform_matrices(&doc.root, &samples, SIZE, SIZE);
            assert_eq!(matrices.len(), 3);
            for (id, angle) in ids.into_iter().zip(angles) {
                assert_eq!(
                    matrices[&id],
                    rotation(angle),
                    "oracle and CSS matrices must agree before testing independent clip order"
                );
            }
            let mut canonical = doc.root.clone();
            apply_samples(&mut canonical, &samples);
            let expected = pixels(&build_display_list(&canonical, SIZE, SIZE), scale);
            let mut actual =
                tiny_skia::Pixmap::new((SIZE * scale) as u32, (SIZE * scale) as u32).unwrap();
            actual.fill(tiny_skia::Color::from_rgba8(17, 27, 38, 255));
            replay_with_scroll_and_transform_overrides(
                &retained,
                &mut actual,
                scale,
                &mut fonts,
                &mut swash,
                0.0,
                0.0,
                &matrices,
            );
            assert_eq!(
                actual.data(),
                expected.data(),
                "retained transform/clip mismatch: {angles:?}, DPR={scale}"
            );
            let reference = pixels(&oracle(angles), scale);
            // Independently constructed command order catches common recording
            // errors even when canonical and retained paths share that error.
            let max_error = expected
                .data()
                .iter()
                .zip(reference.data())
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            assert!(
                max_error <= 1,
                "CSS recording differs from clipped arc oracle: {angles:?}, DPR={scale}, error={max_error}"
            );
            if angles == [0.0, 0.0, 90.0] {
                for (x, y) in [(34.0, 34.0), (34.0, 40.0), (24.0, 34.0)] {
                    let p = actual
                        .pixel((x * scale) as u32, (y * scale) as u32)
                        .unwrap();
                    assert_eq!(
                        (p.red(), p.green(), p.blue()),
                        (17, 27, 38),
                        "spinner center/gap/outside became a full ring: ({x},{y}), DPR={scale}"
                    );
                }
                let white = actual
                    .pixel((27.0 * scale) as u32, (34.0 * scale) as u32)
                    .unwrap();
                assert!(
                    white.red() > 200 && white.green() > 200 && white.blue() > 200,
                    "arc must actually paint, DPR={scale}"
                );
            }
        }
    }
}

fn scrolling_seed(position: &str) -> (crate::Document, [u32; 3]) {
    let source = format!(
        "<!doctype html><style>{CSS}html,body{{margin:0;background:#111b26;color:white}}#host{{position:{position};top:8px;width:200px;height:40px}}.awsm-ik-loader-container{{position:absolute;left:140px;top:10px;animation:none!important;transform:rotate(0deg)}}.awsm-ik-loader-container .loader-circle:after{{animation:none!important;transform:rotate(0deg)}}</style><div style='height:200px'></div><header id=host><span id=spinner class=awsm-ik-loader-container><span class='loader-circle loader-circle-left'></span><span class='loader-circle loader-circle-right'></span></span></header><div style='height:900px'></div>"
    );
    let doc = crate::Renderer::new().load_html_vp(&source, 200.0, 120.0);
    let spinner = crate::dom::query_selector(&doc.root, "#spinner").unwrap();
    let ids = [
        spinner.node_id,
        spinner.children[0].children[0].node_id,
        spinner.children[1].children[0].node_id,
    ];
    (doc, ids)
}

fn scroll_list(root: &WebCore, scroll: f32) -> DisplayList {
    build_display_list_full(
        root,
        200.0,
        120.0,
        0.0,
        scroll,
        0,
        0,
        &std::collections::HashSet::new(),
        "",
    )
}

#[test]
fn aws_spinner_fixed_sticky_scroll_retained_origins_match_canonical_dpr1_dpr2() {
    let mut fonts = cosmic_text::FontSystem::new();
    let mut swash = cosmic_text::SwashCache::new();
    for position in ["fixed", "sticky"] {
        let (mut doc, ids) = scrolling_seed(position);
        for scale in [1.0, 2.0] {
            for scroll in [0.0, 220.0, 500.0, 220.0, 0.0] {
                doc.scroll_y = scroll;
                let retained = scroll_list(&doc.root, scroll);
                for angles in [[0.0, 0.0, 90.0], [45.0, 60.0, 30.0], [90.0, 120.0, -30.0]] {
                    let samples = samples(ids, angles);
                    let matrices = crate::renderer::animation_transform_matrices_for_document(
                        &doc, &samples, 200.0, 120.0,
                    );
                    let mut canonical = doc.root.clone();
                    apply_samples(&mut canonical, &samples);
                    let mut expected =
                        tiny_skia::Pixmap::new((200.0 * scale) as u32, (120.0 * scale) as u32)
                            .unwrap();
                    expected.fill(tiny_skia::Color::from_rgba8(17, 27, 38, 255));
                    let mut actual = expected.clone();
                    replay_with_scroll(
                        &scroll_list(&canonical, scroll),
                        &mut expected,
                        scale,
                        &mut fonts,
                        &mut swash,
                        0.0,
                        scroll,
                    );
                    replay_with_scroll_and_transform_overrides(
                        &retained,
                        &mut actual,
                        scale,
                        &mut fonts,
                        &mut swash,
                        0.0,
                        scroll,
                        &matrices,
                    );
                    let context = format!(
                        "position={position}, scroll={scroll}, angles={angles:?}, DPR={scale}"
                    );
                    if position == "fixed" || scroll >= 200.0 {
                        assert!(
                            expected
                                .data()
                                .chunks_exact(4)
                                .any(|p| p[0] > 200 && p[1] > 200 && p[2] > 200),
                            "canonical visible header spinner must paint: {context}"
                        );
                    }
                    assert_eq!(
                        actual.data(),
                        expected.data(),
                        "retained rotation must use the recorded sticky/fixed paint origin: {context}"
                    );
                }
            }
        }
    }
}

#[test]
fn aws_spinner_fixed_sticky_paint_damage_is_visible_after_document_scroll() {
    for position in ["fixed", "sticky"] {
        let (mut doc, ids) = scrolling_seed(position);
        doc.scroll_y = 500.0;
        doc.animation_overrides = samples(ids, [45.0, 60.0, 30.0]);
        let mut renderer = crate::Renderer::new();
        assert!(
            renderer
                .invalidate_animation_paint_damage(&doc, 200.0, 120.0)
                .0,
            "visible {position} header animation must invalidate paint even though its layout box is offscreen"
        );
    }
}

#[test]
fn aws_spinner_fixed_sticky_document_bounds_follow_cold_warm_scroll() {
    for position in ["fixed", "sticky"] {
        let (mut doc, ids) = scrolling_seed(position);
        doc.animation_overrides = samples(ids, [0.0; 3]);
        for scroll in [500.0, 220.0, 0.0, 500.0] {
            doc.scroll_y = scroll;
            for _warm in 0..2 {
                let bounds = crate::renderer::animation_override_rects_for_document(
                    &doc,
                    &doc.animation_overrides,
                    200.0,
                    120.0,
                );
                let spinner = bounds.iter().find(|(id, _)| *id == ids[0]).unwrap().1;
                let expected_y = if position == "fixed" {
                    scroll + 18.0
                } else {
                    210.0_f32.max(scroll + 18.0)
                };
                assert_eq!(
                    spinner,
                    Rect::new(108.0, expected_y - 32.0, 84.0, 84.0),
                    "{position}, scroll={scroll}"
                );
                for id in &ids[1..] {
                    let pseudo = bounds.iter().find(|(owner, _)| owner == id).unwrap().1;
                    assert_eq!(pseudo, Rect::new(110.0, expected_y - 30.0, 80.0, 80.0));
                }
            }
        }
    }
}

#[test]
fn aws_spinner_document_bounds_include_nested_scroll_and_ancestor_transform() {
    let source = "<!doctype html><style>html,body{margin:0}#scroll{position:relative;overflow:auto;width:180px;height:100px}#host{width:500px;height:500px;transform:translate(60px,70px)}#target{position:absolute;left:100px;top:80px;width:20px;height:20px}</style><div id=scroll><div id=host><div id=target></div></div></div>";
    let mut doc = crate::Renderer::new().load_html_vp(source, 200.0, 120.0);
    let scroller = doc.get_element_by_id("scroll").unwrap();
    let target = doc.get_element_by_id("target").unwrap();
    let node = doc.get_box_by_id_mut(scroller).unwrap();
    node.layout.scroll_left = 17.0;
    node.layout.scroll_top = 30.0;
    doc.scroll_y = 500.0;
    let overrides = HashMap::from([(target, vec![("transform".into(), "rotate(0deg)".into())])]);
    let bounds =
        crate::renderer::animation_override_rects_for_document(&doc, &overrides, 200.0, 120.0);
    let rect = bounds.iter().find(|(id, _)| *id == target).unwrap().1;
    // Document scrolling is not subtracted from ordinary flow damage. The
    // nested scroll is, and the ancestor's transform then moves its paint.
    assert!(rect.x <= 143.0 && rect.right() >= 163.0, "{rect:?}");
    assert!(rect.y <= 120.0 && rect.bottom() >= 140.0, "{rect:?}");
    assert!(
        rect.bottom() < 500.0,
        "ordinary flow must not acquire fixed projection"
    );
}

#[test]
fn aws_spinner_nested_scroll_captured_fixed_matrices_match_canonical_dpr1_dpr2() {
    let mut fonts = cosmic_text::FontSystem::new();
    let mut swash = cosmic_text::SwashCache::new();
    for position in ["absolute", "fixed"] {
        let source = format!(
            "<!doctype html><style>{CSS}html,body{{margin:0;background:#111b26;color:white}}#scroll{{position:relative;overflow:auto;width:180px;height:100px}}#host{{position:relative;width:400px;height:500px;transform:translate(10px,5px)}}.awsm-ik-loader-container{{position:{position};left:90px;top:60px;animation:none!important;transform:rotate(0deg)}}.awsm-ik-loader-container .loader-circle:after{{animation:none!important;transform:rotate(0deg)}}</style><div id=scroll><div id=host><span id=spinner class=awsm-ik-loader-container><span class='loader-circle loader-circle-left'></span><span class='loader-circle loader-circle-right'></span></span></div></div>"
        );
        let mut doc = crate::Renderer::new().load_html_vp(&source, 200.0, 120.0);
        let scroller = doc.get_element_by_id("scroll").unwrap();
        let spinner = crate::dom::query_selector(&doc.root, "#spinner").unwrap();
        if position == "fixed" {
            assert!(spinner.layout.fixed_captured);
        }
        let ids = [
            spinner.node_id,
            spinner.children[0].children[0].node_id,
            spinner.children[1].children[0].node_id,
        ];
        for (x, y) in [(0.0, 0.0), (17.0, 30.0), (17.25, 30.25), (0.0, 0.0)] {
            let node = doc.get_box_by_id_mut(scroller).unwrap();
            node.layout.scroll_left = x;
            node.layout.scroll_top = y;
            let retained = scroll_list(&doc.root, 0.0);
            let overrides = samples(ids, [45.0, 60.0, 30.0]);
            let matrices = crate::renderer::animation_transform_matrices_for_document(
                &doc, &overrides, 200.0, 120.0,
            );
            let mut canonical = doc.root.clone();
            apply_samples(&mut canonical, &overrides);
            for scale in [1.0, 2.0] {
                let mut expected =
                    tiny_skia::Pixmap::new((200.0 * scale) as u32, (120.0 * scale) as u32).unwrap();
                expected.fill(tiny_skia::Color::from_rgba8(17, 27, 38, 255));
                let mut actual = expected.clone();
                replay_with_scroll(
                    &scroll_list(&canonical, 0.0),
                    &mut expected,
                    scale,
                    &mut fonts,
                    &mut swash,
                    0.0,
                    0.0,
                );
                replay_with_scroll_and_transform_overrides(
                    &retained,
                    &mut actual,
                    scale,
                    &mut fonts,
                    &mut swash,
                    0.0,
                    0.0,
                    &matrices,
                );
                assert_eq!(
                    actual.data(),
                    expected.data(),
                    "position={position}, nested scroll=({x},{y}), DPR={scale}"
                );
                assert!(
                    actual
                        .data()
                        .chunks_exact(4)
                        .any(|pixel| pixel[0] > 200 && pixel[1] > 200 && pixel[2] > 200)
                );
            }
        }
    }
}

#[test]
fn aws_spinner_fixed_sticky_sampled_damage_requests_a_frame_after_scroll() {
    for position in ["fixed", "sticky"] {
        let (mut doc, ids) = scrolling_seed(position);
        doc.scroll_y = 500.0;
        doc.animation_overrides = samples(ids, [45.0, 60.0, 30.0]);
        let sample = crate::types::animation_runtime::AnimationSample {
            changed: true,
            changed_owners: ids.into_iter().map(|id| (id, true)).collect(),
        };
        let damage = crate::renderer::sampled_animation_paint_damage(
            &doc,
            Vec::new(),
            &sample,
            200.0,
            120.0,
        );
        assert_eq!(damage.len(), 3);
        let mut renderer = crate::Renderer::new();
        assert!(
            renderer
                .invalidate_sampled_animation_paint_damage(&damage, &doc, 200.0, 120.0)
                .0,
            "actual sampled animation damage must keep the visible {position} header repainting"
        );
    }
}

#[test]
fn aws_spinner_fixed_sticky_renderer_scroll_samples_match_cold_dpr1_dpr2() {
    for position in ["fixed", "sticky"] {
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                let (mut doc, ids) = scrolling_seed(position);
                let mut renderer = crate::Renderer::new();
                renderer.use_tiles = tiled;
                renderer.set_retained_pictures_native(false);
                renderer.set_retained_pictures_software(false);
                let mut actual =
                    tiny_skia::Pixmap::new((200.0 * scale) as u32, (120.0 * scale) as u32).unwrap();
                for (scroll, angles) in [
                    (0.0, [0.0, 0.0, 90.0]),
                    (500.0, [45.0, 60.0, 30.0]),
                    (500.0, [90.0, 120.0, -30.0]),
                    (500.25, [180.0, 30.0, 60.0]),
                    (220.0, [270.0, 90.0, 0.0]),
                    (0.0, [0.0, 0.0, 90.0]),
                ] {
                    doc.scroll_y = scroll;
                    doc.animation_overrides = samples(ids, angles);
                    renderer.invalidate_animation_paint_damage(&doc, 200.0, 120.0);
                    renderer.render(&mut doc, &mut actual, scale);
                    let mut cold = crate::Renderer::new();
                    cold.use_tiles = tiled;
                    cold.set_retained_pictures_native(false);
                    cold.set_retained_pictures_software(false);
                    let mut reference_doc = doc.clone();
                    let mut expected = actual.clone();
                    cold.render(&mut reference_doc, &mut expected, scale);
                    assert_eq!(
                        actual.data(),
                        expected.data(),
                        "position={position}, scroll={scroll}, angles={angles:?}, DPR={scale}, tiled={tiled}"
                    );
                    if position == "fixed" || scroll >= 200.0 {
                        assert!(
                            actual
                                .data()
                                .chunks_exact(4)
                                .any(|pixel| pixel[0] > 200 && pixel[1] > 200 && pixel[2] > 200),
                            "visible inner arcs must survive scrolling and sampling"
                        );
                    }
                }
            }
        }
    }
}
