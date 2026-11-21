use super::{DisplayList, PaintCmd};
use crate::renderer::display_list_builder::{
    build_display_list, build_form_element, control_typography, control_uses_font_metrics,
    control_uses_length_context, native_control_typography,
};
use crate::types::{Color, ComputedStyle, CssLength, FontRelativeMetrics, FontRelativeUnit};

fn file_paint_command() -> PaintCmd {
    let mut renderer = crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let doc = renderer.load_html_vp(r#"<!doctype html><style>
        input{font:48px/60px 'Rune Cache Fixture';color:blue;appearance:none;
            -webkit-text-fill-color:transparent}
        </style><input id=file type=file>"#, 1000.0, 160.0);
    let node = doc.get_node(doc.query_selector("#file").unwrap()).unwrap();
    let mut list = DisplayList::new();
    build_form_element(node, &mut list, 0.0, 0.0, doc.root_font_px(),
        Some(&mut renderer.font_system), &doc.root.style);
    list.commands.remove(0)
}

#[test]
fn control_text_paint_transport_stroke_bounds_require_visible_resolved_stroke() {
    use crate::renderer::display_list_replay::cmd_bounds;
    let base = file_paint_command();
    assert!(cmd_bounds(&base).is_some());
    for slot in 0..3 {
        for (width, explicit, current, unbounded) in [
            (4.0, None, Color::BLACK, true),
            (4.0, None, Color::TRANSPARENT, false),
            (4.0, Some(Color::BLACK), Color::TRANSPARENT, true),
            (4.0, Some(Color::TRANSPARENT), Color::BLACK, false),
            (0.0, Some(Color::BLACK), Color::BLACK, false),
            (-1.0, Some(Color::BLACK), Color::BLACK, false),
            (f32::INFINITY, Some(Color::BLACK), Color::BLACK, false),
            (f32::NAN, Some(Color::BLACK), Color::BLACK, false),
        ] {
            let mut command = base.clone();
            let PaintCmd::FormElement { color, placeholder_color, file_button_color,
                value_typography, placeholder_typography, file_button_typography, .. } = &mut command
                else { unreachable!() };
            *color = current;
            *placeholder_color = current;
            *file_button_color = current;
            *placeholder_typography = value_typography.as_deref().cloned();
            let typography = match slot {
                0 => value_typography.as_deref_mut().unwrap(),
                1 => placeholder_typography.as_mut().unwrap(),
                _ => file_button_typography.as_deref_mut().unwrap(),
            };
            typography.text_stroke_width = width;
            typography.text_stroke_color = explicit;
            assert_eq!(cmd_bounds(&command).is_none(), unbounded,
                "slot={slot}, width={width}, explicit={explicit:?}, current={current:?}");
            for gauge in ["progress", "meter"] {
                let mut gauge_command = command.clone();
                let PaintCmd::FormElement { tag, .. } = &mut gauge_command else { unreachable!() };
                *tag = gauge.into();
                assert!(cmd_bounds(&gauge_command).is_some());
            }
        }
    }
    let mut fallback = base.clone();
    let PaintCmd::FormElement { color, placeholder_color, value_typography: Some(value),
        placeholder_typography, .. } = &mut fallback else { unreachable!() };
    *color = Color::TRANSPARENT;
    *placeholder_color = Color::BLACK;
    *placeholder_typography = None;
    value.text_stroke_width = 4.0;
    value.text_stroke_color = None;
    assert!(cmd_bounds(&fallback).is_none(), "placeholder uses value typography with its own currentColor");
}

#[test]
fn control_text_paint_transport_file_stroke_viewport_crop_matches_canonical_dpr_1_2() {
    use crate::renderer::display_list_replay::{replay_with_scroll_clip, replay_with_text};
    use crate::types::Rect;
    for scale in [1.0, 2.0] {
        // The first case exceeds full-replay cull slack; the second exceeds
        // regional-replay slack. In both, only label stroke enters the crop.
        for (x, width, clipped, opacity) in [
            (660.0, 1400.0, false, false), (230.0, 260.0, true, false),
            (660.0, 1400.0, false, true), (230.0, 260.0, true, true),
        ] {
            let mut command = file_paint_command();
            let PaintCmd::FormElement { rect, file_button_typography: Some(button), .. } = &mut command
                else { unreachable!() };
            *rect = Rect::new(x, 35.0, 300.0, 60.0);
            button.text_stroke_width = width;
            button.text_stroke_color = None;
            let mut list = DisplayList::new();
            if opacity { list.push(PaintCmd::PushOpacity { alpha: 0.5 }); }
            list.push(command);
            if opacity { list.push(PaintCmd::PopOpacity); }
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            let mut glyphs = cosmic_text::SwashCache::new();
            let mut canonical = tiny_skia::Pixmap::new((1000.0 * scale) as u32,
                (160.0 * scale) as u32).unwrap();
            replay_with_text(&list, &mut canonical, scale, &mut fonts, &mut glyphs);
            let mut cropped = tiny_skia::Pixmap::new((128.0 * scale) as u32,
                (128.0 * scale) as u32).unwrap();
            if clipped {
                replay_with_scroll_clip(&list, &mut cropped, scale, &mut fonts, &mut glyphs,
                    0.0, 0.0, Rect::new(0.0, 0.0, 128.0, 128.0));
            } else {
                replay_with_text(&list, &mut cropped, scale, &mut fonts, &mut glyphs);
            }
            let row_bytes = cropped.width() as usize * 4;
            let mut visible = 0;
            for (row, actual) in cropped.data().chunks_exact(row_bytes).enumerate() {
                let offset = row * canonical.width() as usize * 4;
                let expected = &canonical.data()[offset..offset + row_bytes];
                visible += expected.chunks_exact(4).filter(|pixel| pixel[3] != 0).count();
                assert_eq!(actual, expected,
                    "DPR={scale}, clipped={clipped}, opacity={opacity}, row={row}");
            }
            assert!(visible > 0,
                "oracle must include offscreen label stroke, DPR={scale}, clipped={clipped}, opacity={opacity}");
        }
    }
}

#[test]
fn control_text_paint_transport_order_only_changes_retained_identity() {
    use crate::types::{PaintOrder, PaintPhase};
    let mut base = file_paint_command();
    let PaintCmd::FormElement { value_typography, placeholder_typography,
        file_button_typography, .. } = &mut base else { unreachable!() };
    *placeholder_typography = value_typography.as_deref().cloned();
    let stroke_first = PaintOrder::from_specified(&[PaintPhase::Stroke, PaintPhase::Fill]).unwrap();
    for typography in [value_typography.as_deref_mut().unwrap(),
        placeholder_typography.as_mut().unwrap(), file_button_typography.as_deref_mut().unwrap()] {
        typography.paint_order = PaintOrder::NORMAL;
    }
    for slot in 0..3 {
        let mut changed = base.clone();
        let PaintCmd::FormElement { value_typography, placeholder_typography,
            file_button_typography, .. } = &mut changed else { unreachable!() };
        let typography = match slot {
            0 => value_typography.as_deref_mut().unwrap(),
            1 => placeholder_typography.as_mut().unwrap(),
            _ => file_button_typography.as_deref_mut().unwrap(),
        };
        typography.paint_order = stroke_first;
        assert_ne!(base, changed, "order-only change must invalidate slot {slot}");
        let PaintCmd::FormElement { value_typography, placeholder_typography,
            file_button_typography, .. } = &mut changed else { unreachable!() };
        match slot {
            0 => value_typography.as_deref_mut().unwrap(),
            1 => placeholder_typography.as_mut().unwrap(),
            _ => file_button_typography.as_deref_mut().unwrap(),
        }.paint_order = PaintOrder::NORMAL;
        assert_eq!(base, changed, "no other typography/geometry field may change");
    }
}

#[test]
fn control_text_paint_transport_defaults_preserve_current_color() {
    let typography = control_typography(&ComputedStyle::default(), 16.0, 16.0);
    assert_eq!(typography.text_fill_color, None);
    assert_eq!(typography.text_stroke_color, None);
    assert_eq!(typography.text_stroke_width, 0.0);
    assert!(!typography.paint_order.stroke_before_fill());
}

#[test]
fn control_text_paint_transport_file_button_has_independent_paint_and_metrics() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_vp(r#"<!doctype html><style>
        html{font-size:16px}
        input{font-size:20px;color:green;-webkit-text-fill-color:red;
            -webkit-text-stroke:2px blue;paint-order:normal}
        #pseudo::file-selector-button{font-size:24px;color:purple;
            -webkit-text-fill-color:transparent;-webkit-text-stroke:3px currentColor;
            paint-order:stroke fill}
        </style><input id=pseudo type=file><input id=fallback type=file><input id=ordinary>"#,
        640.0, 480.0);
    for selector in ["#pseudo", "#fallback", "#ordinary"] {
        let node = doc.get_node(doc.query_selector(selector).unwrap()).unwrap();
        let mut list = DisplayList::new();
        build_form_element(node, &mut list, 0.0, 0.0, doc.root_font_px(),
            Some(&mut renderer.font_system), &doc.root.style);
        let PaintCmd::FormElement { value_typography: Some(value), file_button_typography,
            file_button_font_size, file_button_font_weight, file_button_font_family,
            file_button_color, .. } = &list.commands[0] else { panic!("missing control"); };
        assert_eq!(value.text_fill_color, Some(Color::rgb(255, 0, 0)));
        assert_eq!(value.text_stroke_width, 2.0);
        assert!(!value.paint_order.stroke_before_fill());
        if selector == "#ordinary" {
            assert!(file_button_typography.is_none());
            continue;
        }
        let button = file_button_typography.as_ref().unwrap();
        assert_eq!(button.font_size, *file_button_font_size);
        assert_eq!(button.font_weight, *file_button_font_weight);
        assert_eq!(&button.font_family, file_button_font_family);
        if selector == "#pseudo" {
            assert_eq!(button.font_size, 24.0);
            assert_eq!(*file_button_color, Color::rgb(128, 0, 128));
            assert_eq!(button.text_fill_color, Some(Color::TRANSPARENT));
            assert_eq!(button.text_stroke_color, None);
            assert_eq!(button.text_stroke_width, 3.0);
            assert!(button.paint_order.stroke_before_fill());
        } else {
            assert_eq!(button.font_size, 20.0);
            assert_eq!(button.text_fill_color, value.text_fill_color);
            assert_eq!(button.text_stroke_color, value.text_stroke_color);
            assert_eq!(button.text_stroke_width, value.text_stroke_width);
        }
        let mut changed = list.commands[0].clone();
        let PaintCmd::FormElement { file_button_typography: Some(typography), .. } = &mut changed
            else { unreachable!() };
        typography.text_stroke_width += 1.0;
        assert_ne!(list.commands[0], changed);
    }
}

#[test]
fn control_text_paint_transport_file_button_context_is_retained() {
    let mut style = ComputedStyle::default();
    assert!(!control_uses_length_context(&style));
    let mut button = ComputedStyle::default();
    button.rare_mut().text_stroke_width = CssLength::Cqi(1.0);
    style.file_selector_button_style = Some(std::sync::Arc::new(button));
    assert!(control_uses_length_context(&style));
}

fn fallback_marker_node(kind: crate::types::ListStyleType) -> crate::types::WebCore {
    let mut node = crate::types::WebCore::new("li");
    let style = std::sync::Arc::make_mut(&mut node.style);
    style.box_.display = crate::types::Display::ListItem;
    style.text.list_style_type = kind;
    style.font.font_size = CssLength::Px(20.0);
    style.text.color = Color::rgb(0, 128, 0);
    node.layout.content_rect = crate::types::Rect::new(100.0, 50.0, 180.0, 30.0);
    node.layout.padding_rect = node.layout.content_rect;
    node.layout.border_rect = node.layout.content_rect;
    node
}

#[test]
fn fallback_marker_text_paint_transport_preserves_positions_and_bidi_scopes() {
    use crate::types::{Direction, ListStyleType};
    for (kind, text, direction) in [
        (ListStyleType::Decimal, "", Direction::LTR),
        (ListStyleType::Decimal, "abc \u{627}\u{628}\u{62c} 123", Direction::RTL),
        (ListStyleType::DisclosureOpen, "", Direction::LTR),
    ] {
        let mut node = fallback_marker_node(kind);
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.marker_content = text.into();
        style.text.direction = direction;
        let plain = build_display_list(&node, 400.0, 200.0);
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.rare_mut().text_fill_color = Some(Color::TRANSPARENT);
        style.rare_mut().text_stroke_width = CssLength::Px(2.0);
        style.rare_mut().text_stroke_color = None;
        crate::css::apply_property(style, "paint-order", "stroke fill");
        let painted = build_display_list(&node, 400.0, 200.0);
        let marker_geometry = |list: &DisplayList| list.commands.iter().filter_map(|cmd| {
            if let PaintCmd::ListMarker { marker_type: 3, x, y, font_size, text, .. } = cmd {
                Some((*x, *y, *font_size, text.clone()))
            } else { None }
        }).collect::<Vec<_>>();
        assert!(!marker_geometry(&plain).is_empty());
        assert_eq!(marker_geometry(&plain), marker_geometry(&painted));
        let mut depth = 0;
        let mut scopes = 0;
        for command in &painted.commands {
            match command {
                PaintCmd::PushTextStroke { width, color, stroke_first } => {
                    assert_eq!(*width, 2.0);
                    assert_eq!(*color, Color::rgb(0, 128, 0));
                    assert!(*stroke_first);
                    assert_eq!(depth, 0);
                    depth += 1;
                    scopes += 1;
                }
                PaintCmd::ListMarker { marker_type: 3, color, .. } => {
                    assert_eq!(depth, 1);
                    assert_eq!(*color, Color::TRANSPARENT);
                }
                PaintCmd::PopTextStroke => { depth -= 1; assert_eq!(depth, 0); }
                _ => {}
            }
        }
        assert_eq!(depth, 0);
        assert_eq!(scopes, 1);
    }
}

#[test]
fn geometric_bullets_ignore_text_stroke_and_take_text_fill_color() {
    use crate::types::ListStyleType;
    for kind in [ListStyleType::Disc, ListStyleType::Circle, ListStyleType::Square] {
        let mut node = fallback_marker_node(kind);
        let plain = build_display_list(&node, 400.0, 200.0);
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.rare_mut().text_stroke_width = CssLength::Px(10.0);
        style.rare_mut().text_stroke_color = Some(Color::WHITE);
        let painted = build_display_list(&node, 400.0, 200.0);
        assert_eq!(plain.commands, painted.commands);
        assert!(painted.commands.iter().any(|cmd| matches!(cmd,
            PaintCmd::ListMarker { marker_type: 0..=2, .. })));
        // Symbols are glyphs in Chrome: `-webkit-text-fill-color` paints them
        // (WPT `css-lists/marker-webkit-text-fill-color`, Chrome 156 green).
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.rare_mut().text_fill_color = Some(Color::rgb(0, 128, 0));
        let filled = build_display_list(&node, 400.0, 200.0);
        assert!(filled.commands.iter().any(|cmd| matches!(cmd,
            PaintCmd::ListMarker { marker_type: 0..=2, color, .. } if *color == Color::rgb(0, 128, 0))), "{kind:?}");
    }
}

#[test]
fn fallback_marker_text_paint_transport_does_not_change_image_markers() {
    use base64::Engine;
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(2, 3, image::Rgba([255, 0, 0, 255]))
        .write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let source = format!("data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes.into_inner()));
    // Paint only looks image inputs up (`images::paint_image_ready`); stand in
    // for the resource worker that decodes them (`lib::push_paint_inputs`).
    crate::cached_decoded_image_result(&source, None).unwrap();
    let mut node = fallback_marker_node(crate::types::ListStyleType::Decimal);
    std::sync::Arc::make_mut(&mut node.style).text.list_style_image = source;
    let plain = build_display_list(&node, 400.0, 200.0);
    let style = std::sync::Arc::make_mut(&mut node.style);
    style.rare_mut().text_fill_color = Some(Color::TRANSPARENT);
    style.rare_mut().text_stroke_width = CssLength::Px(10.0);
    style.rare_mut().text_stroke_color = Some(Color::WHITE);
    let painted = build_display_list(&node, 400.0, 200.0);
    assert_eq!(plain.commands, painted.commands);
    assert!(painted.commands.iter().any(|cmd| matches!(cmd,
        PaintCmd::ListMarker { marker_type: 4, image: Some(_), .. })));
}

#[test]
fn fallback_marker_text_paint_transport_uses_marker_pseudo_current_color() {
    let mut node = fallback_marker_node(crate::types::ListStyleType::Decimal);
    let style = std::sync::Arc::make_mut(&mut node.style);
    style.rare_mut().text_fill_color = Some(Color::rgb(255, 0, 0));
    style.rare_mut().text_stroke_width = CssLength::Px(3.0);
    style.rare_mut().text_stroke_color = None;
    // Model inherited compatibility paint, not declarations on ::marker.
    let mut marker = style.clone();
    marker.text.color = Color::rgb(0, 0, 255);
    style.marker_style = Some(std::sync::Arc::new(marker));
    let painted = build_display_list(&node, 400.0, 200.0);
    assert!(painted.commands.iter().any(|cmd| matches!(cmd,
        PaintCmd::PushTextStroke { width, color, .. }
            if *width == 3.0 && *color == Color::rgb(0, 0, 255))));
    assert!(painted.commands.iter().any(|cmd| matches!(cmd,
        PaintCmd::ListMarker { marker_type: 3, color, .. }
            if *color == Color::rgb(255, 0, 0))));
}

#[test]
fn control_text_paint_transport_values_and_placeholder_remain_separate() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html_vp(r#"<!doctype html><style>
        input,textarea,select,button{color:green;-webkit-text-fill-color:red;
            -webkit-text-stroke:2px blue}
        ::placeholder{color:gray;-webkit-text-fill-color:transparent;
            -webkit-text-stroke:3px currentColor}
        </style><input value=value placeholder=hint><textarea placeholder=hint>value</textarea>
        <select><option selected>value</option></select><button>value</button>"#, 640.0, 480.0);
    let list = build_display_list(&doc.root, 640.0, 480.0);
    let mut controls = Vec::new();
    for command in &list.commands {
        let PaintCmd::FormElement { tag, color, placeholder_color, value_typography,
            placeholder_typography, .. } = command else { continue; };
        controls.push(tag.as_str());
        assert_eq!(*color, Color::rgb(0, 128, 0));
        let value = value_typography.as_ref().unwrap();
        assert_eq!(value.text_fill_color, Some(Color::rgb(255, 0, 0)));
        assert_eq!(value.text_stroke_color, Some(Color::rgb(0, 0, 255)));
        assert_eq!(value.text_stroke_width, 2.0);
        if matches!(tag.as_str(), "input" | "textarea") {
            let placeholder = placeholder_typography.as_ref().unwrap();
            assert_eq!(*placeholder_color, Color::rgb(128, 128, 128));
            assert_eq!(placeholder.text_fill_color, Some(Color::TRANSPARENT));
            assert_eq!(placeholder.text_stroke_color, None);
            assert_eq!(placeholder.text_stroke_width, 3.0);
        }
    }
    assert_eq!(controls, ["input", "textarea", "select", "button"]);
}

#[test]
fn control_text_paint_transport_width_uses_metrics_and_saved_context() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp("<input id=field>", 800.0, 400.0);
    let id = doc.query_selector("#field").unwrap();
    let node = crate::dom::find_box_mut(&mut doc.root, id).unwrap();
    node.layout.control_length_context = Some(Box::new(crate::types::ControlLengthContext {
        viewport: [800.0, 400.0],
        query: crate::types::QueryContainerSizes { inline: Some(300.0), ..Default::default() },
    }));
    let mut style = ComputedStyle::default();
    style.font.font_size = CssLength::Px(20.0);
    let mut metrics = FontRelativeMetrics::default();
    metrics.current.ch = Some(0.6);
    metrics.root.ch = Some(0.7);
    for (length, expected, font_metrics, context) in [
        (CssLength::Em(0.1), 2.0, false, false),
        (CssLength::Rem(0.25), 4.0, false, false),
        (CssLength::FontRelative(0.5, FontRelativeUnit::Ch), 6.0, true, false),
        (CssLength::FontRelative(0.5, FontRelativeUnit::Rch), 5.6, true, false),
        (CssLength::Vw(1.0), 8.0, false, true),
        (CssLength::Cqi(1.0), 3.0, false, true),
        (CssLength::Max(Box::new(vec![CssLength::Vw(1.0), CssLength::Cqi(3.0)])),
            9.0, false, true),
        (CssLength::Px(-2.0), 0.0, false, false),
    ] {
        style.rare_mut().text_stroke_width = length;
        assert_eq!(control_uses_font_metrics(&style), font_metrics);
        assert_eq!(control_uses_length_context(&style), context);
        let typography = native_control_typography(node, &style, 16.0, 16.0, 200.0, &metrics);
        assert!((typography.text_stroke_width - expected).abs() < 0.001);
    }
    let mut placeholder = ComputedStyle::default();
    placeholder.rare_mut().text_stroke_width = CssLength::Vh(1.0);
    style.placeholder_style = Some(std::sync::Arc::new(placeholder));
    assert!(control_uses_length_context(&style));
}

#[test]
fn control_text_paint_transport_keeps_selection_colors_and_retained_equality() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(r#"<!doctype html><style>
        input{color:green;-webkit-text-fill-color:red;-webkit-text-stroke:2px blue}
        input::selection{color:white;background-color:black}
        </style><input id=field value=abcd>"#, 640.0, 480.0);
    let id = doc.query_selector("#field").unwrap();
    let node = crate::dom::find_box_mut(&mut doc.root, id).unwrap();
    node.input_cursor = 3;
    node.input_sel_anchor = 1;
    let node = doc.get_node(id).unwrap();
    let mut list = DisplayList::new();
    build_form_element(node, &mut list, 0.0, 0.0, doc.root_font_px(),
        Some(&mut renderer.font_system), &doc.root.style);
    let command = &list.commands[0];
    let PaintCmd::FormElement { color, text_selection: Some(selection), .. } = command
        else { panic!("missing control selection"); };
    assert_eq!(*color, Color::rgb(0, 128, 0));
    assert_eq!(selection.range, 1..3);
    assert_eq!(selection.foreground, Color::rgb(255, 255, 255));
    assert_eq!(selection.background, Color::rgb(0, 0, 0));
    for field in 0..3 {
        let mut changed = command.clone();
        let PaintCmd::FormElement { value_typography: Some(typography), .. } = &mut changed
            else { unreachable!() };
        match field {
            0 => typography.text_fill_color = None,
            1 => typography.text_stroke_color = None,
            _ => typography.text_stroke_width = 4.0,
        }
        assert_ne!(command, &changed);
    }
}
