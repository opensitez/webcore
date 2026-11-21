use crate::renderer::display_list::{PaintCmd, TextDecoration};
use crate::renderer::display_list_builder::build_display_list_full_with_font_system;
use crate::types::Color;

const BLOCK_DECORATION_FIXTURE: &str = include_str!("../../examples/html/hover_block_decoration.html");

fn cached_text_decorations(renderer: &crate::Renderer) -> Vec<(String, f32, f32, TextDecoration)> {
    // Read the actual retained commands through the existing test-only hook;
    // recording a new list here would hide a stale command-cache failure.
    renderer.dynamic_bitmap_commands_for_test().commands.into_iter().filter_map(|command| match command {
        PaintCmd::Text { text, x, y, decoration, .. } => Some((text, x, y, decoration)),
        _ => None,
    }).collect()
}

fn first_pixel_difference(actual: &tiny_skia::Pixmap, expected: &tiny_skia::Pixmap)
    -> Option<(u32, u32, [u8; 4], [u8; 4])>
{
    assert_eq!((actual.width(), actual.height()), (expected.width(), expected.height()));
    actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4)).enumerate()
        .find(|(_, (a, b))| a != b)
        .map(|(index, (a, b))| ((index % actual.width() as usize) as u32,
            (index / actual.width() as usize) as u32, a.try_into().unwrap(), b.try_into().unwrap()))
}

fn assert_retained_decoration_pixels(
    actual: &tiny_skia::Pixmap, expected: &tiny_skia::Pixmap,
    previous: &[(String, f32, f32, TextDecoration)],
    renderer: &crate::Renderer, fresh_renderer: &crate::Renderer, context: &str,
) {
    if let Some((x, y, actual_pixel, expected_pixel)) = first_pixel_difference(actual, expected) {
        let retained = renderer.dynamic_bitmap_commands_for_test();
        let fresh = fresh_renderer.dynamic_bitmap_commands_for_test();
        let command_difference = retained.commands.iter().zip(&fresh.commands)
            .position(|(a, b)| a != b)
            .or_else(|| (retained.commands.len() != fresh.commands.len())
                .then_some(retained.commands.len().min(fresh.commands.len())));
        let differing_commands = command_difference.map(|index|
            (index, retained.commands.get(index), fresh.commands.get(index)));
        panic!("{context}: first differing device pixel ({x},{y}), actual={actual_pixel:?}, expected={expected_pixel:?}; \
            first command difference={differing_commands:?}; old retained text={previous:?}; new retained text={:?}; fresh text={:?}",
            cached_text_decorations(renderer), cached_text_decorations(fresh_renderer));
    }
}

#[test]
fn box_decoration_block_descendant_hover_leave_matches_fresh_pixels_dpr_1_2() {
    use crate::dom::HtmlEventType;
    for display in ["flex", "grid", "block", "inline-block"] {
        let html = BLOCK_DECORATION_FIXTURE.replace(".pill { display: flex;",
            &format!(".pill {{ display: {display};"))
            .replace("sans-serif", "'Rune Cache Fixture'");
        for dpr in [1, 2] {
            let mut renderer = Box::new(crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false)));
            let doc = renderer.load_html_vp(&html, 640.0, 160.0);
            let mut frame = crate::frame::EngineFrame::new(doc, 640.0, 160.0);
            // Keep frame layout and paint on the same stable font owner.
            frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
            frame.set_device_pixel_ratio(dpr as f32);
            frame.update_frame();
            let mut actual = tiny_skia::Pixmap::new(640 * dpr, 160 * dpr).unwrap();
            renderer.render(&mut frame.doc, &mut actual, dpr as f32);
            let initial = actual.clone();
            let initial_commands = renderer.dynamic_bitmap_commands_for_test();
            // Document-level events exercise pointer focus and active state;
            // this harness does not consume the link's navigation request.
            for (target, event) in [
                ("film", HtmlEventType::MouseMove),
                ("film", HtmlEventType::MouseDown),
                ("film", HtmlEventType::MouseUp),
                ("science", HtmlEventType::MouseMove),
                ("off", HtmlEventType::MouseMove),
                ("film", HtmlEventType::MouseMove),
                ("science", HtmlEventType::MouseMove),
                ("off", HtmlEventType::MouseMove),
                // Pointer leave does not blur a clicked link. Restore focus
                // through real input before comparing with the unfocused frame.
                ("off", HtmlEventType::MouseDown),
                ("off", HtmlEventType::MouseUp),
            ] {
                let previous = cached_text_decorations(&renderer);
                let id = frame.doc.get_element_by_id(target).unwrap();
                let rect = frame.doc.get_node(id).unwrap().layout.border_rect;
                frame.doc.process_mouse_event(event, (rect.x + 4.0, rect.y + 4.0), 0);
                let update = frame.update_frame_detailed();
                if update.rebuild_display_list { renderer.invalidate_display_list(); }
                else if update.paint_only_display_list_rebuild { renderer.invalidate_paint_only_display_list(); }
                for name in ["film", "science"] {
                    let node = frame.doc.get_node(frame.doc.get_element_by_id(name).unwrap()).unwrap();
                    let expected = node.style.box_.text_decoration.underline;
                    let mut runs = 0;
                    crate::Document::walk_all(node, &mut |child| {
                        for run in &child.layout.inline_runs {
                            if run.length > 0 {
                                assert_eq!(run.style.box_.text_decoration.underline, expected,
                                    "stale block run: {display}, {target}, {event:?}, {name}");
                                runs += 1;
                            }
                        }
                    });
                    assert!(runs > 0, "fixture must retain block-child text runs");
                }
                renderer.render(&mut frame.doc, &mut actual, dpr as f32);
                let mut fresh_renderer = Box::new(crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false)));
                let mut fresh = fresh_renderer.load_html_vp(&html, 640.0, 160.0);
                fresh.hovered_box = frame.doc.hovered_box;
                fresh.focused_box = frame.doc.focused_box;
                fresh.keyboard_focus = frame.doc.keyboard_focus;
                fresh.active_box = frame.doc.active_box;
                fresh.visited_urls.clone_from(&frame.doc.visited_urls);
                fresh.style_dirty = true;
                crate::css::cascade::mark_layout_subtree_dirty(&mut fresh.root);
                let mut fresh_frame = crate::frame::EngineFrame::new(fresh, 640.0, 160.0);
                fresh_frame.engine.font_system = Some(&mut fresh_renderer.font_system as *mut _);
                fresh_frame.set_device_pixel_ratio(dpr as f32);
                fresh_frame.update_frame();
                let mut expected = tiny_skia::Pixmap::new(640 * dpr, 160 * dpr).unwrap();
                fresh_renderer.render(&mut fresh_frame.doc, &mut expected, dpr as f32);
                assert_retained_decoration_pixels(&actual, &expected, &previous, &renderer, &fresh_renderer,
                    &format!("retained/fresh decoration pixels: {display}, DPR={dpr}, {target}, {event:?}"));
            }
            assert_eq!(frame.doc.focused_box, 0, "off-link click must blur Film");
            assert_eq!(frame.doc.active_box, 0, "off-link release must clear active state");
            let final_commands = renderer.dynamic_bitmap_commands_for_test();
            let command_difference = initial_commands.commands.iter().zip(&final_commands.commands)
                .position(|(a, b)| a != b)
                .or_else(|| (initial_commands.commands.len() != final_commands.commands.len())
                    .then_some(initial_commands.commands.len().min(final_commands.commands.len())));
            let differing_commands = command_difference.map(|index|
                (index, initial_commands.commands.get(index), final_commands.commands.get(index)));
            assert!(actual.data() == initial.data(),
                "leave and blur restore initial pixels: {display}, DPR={dpr}, first difference={:?}, \
                    first initial/final command difference={differing_commands:?}",
                first_pixel_difference(&actual, &initial));
        }
    }
}

fn painted_decoration(renderer: &mut crate::Renderer, doc: &crate::Document, text: &str) -> TextDecoration {
    let list = build_display_list_full_with_font_system(&doc.root, 400.0, 160.0,
        0.0, 0.0, doc.hovered_box, 0, &Default::default(), "", Some(&mut renderer.font_system as *mut _));
    list.commands.into_iter().find_map(|command| match command {
        PaintCmd::Text { text: painted, decoration, font_weight, .. } if painted == text => {
            assert_eq!(font_weight, 400);
            Some(decoration)
        }
        _ => None,
    }).expect("painted text")
}

#[test]
fn box_decoration_source_hover_color_style_thickness_matches_fresh_pixels_dpr_1_2() {
    for (case, hover_rule) in [
        ("currentColor", "color:red"),
        ("style", "text-decoration-style:wavy"),
        ("thickness", "text-decoration-thickness:4px"),
    ] {
        let html = format!("<!doctype html><style>html{{scrollbar-width:none}}\
            body{{margin:0;background:white;font:400 20px/32px 'Rune Cache Fixture'}}\
            #source{{display:flex;width:240px;padding:8px;color:blue;\
            text-decoration:underline;text-decoration-style:solid;\
            text-decoration-thickness:2px;text-underline-offset:4px}}\
            #source:hover{{{hover_rule}}}\
            #child{{margin:0;color:black;text-decoration:none;\
            text-decoration-style:solid;text-decoration-thickness:auto}}\
            </style><div id=source><p id=child>Black text</p></div>");
        for dpr in [1, 2] {
            let mut renderer = Box::new(crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false)));
            let doc = renderer.load_html_vp(&html, 400.0, 160.0);
            let mut frame = crate::frame::EngineFrame::new(doc, 400.0, 160.0);
            frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
            frame.set_device_pixel_ratio(dpr as f32);
            frame.update_frame();
            let child_id = frame.doc.get_element_by_id("child").unwrap();
            let child_style = frame.doc.get_node(child_id).unwrap().style.clone();
            let mut actual = tiny_skia::Pixmap::new(400 * dpr, 160 * dpr).unwrap();
            renderer.render(&mut frame.doc, &mut actual, dpr as f32);
            let initial = actual.clone();
            for hovering in [true, false, true, false] {
                let previous = cached_text_decorations(&renderer);
                let point = if hovering { (12.0, 12.0) } else { (350.0, 120.0) };
                frame.doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
                let update = frame.update_frame_detailed();
                if update.rebuild_display_list { renderer.invalidate_display_list(); }
                else if update.paint_only_display_list_rebuild { renderer.invalidate_paint_only_display_list(); }
                let child = frame.doc.get_node(child_id).unwrap();
                assert_eq!(&*child.style, &*child_style,
                    "child computed style must stay unchanged: {case}, hover={hovering}");
                assert_eq!(child.style.text.color, Color::BLACK);
                assert!(!child.style.box_.text_decoration.underline);
                let decoration = painted_decoration(&mut renderer, &frame.doc, "Black text");
                assert!(decoration.underline, "ancestor remains decorated");
                assert_eq!(decoration.color, if hovering && case == "currentColor" {
                    Color::rgb(255, 0, 0)
                } else { Color::rgb(0, 0, 255) }, "{case}, hover={hovering}");
                assert_eq!(decoration.style, if hovering && case == "style" { 4 } else { 0 });
                assert_eq!(decoration.thickness, if hovering && case == "thickness" { 4.0 } else { 2.0 });
                renderer.render(&mut frame.doc, &mut actual, dpr as f32);

                let mut fresh_renderer = Box::new(crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false)));
                let mut fresh = fresh_renderer.load_html_vp(&html, 400.0, 160.0);
                fresh.hovered_box = frame.doc.hovered_box;
                fresh.style_dirty = true;
                crate::css::cascade::mark_layout_subtree_dirty(&mut fresh.root);
                let mut fresh_frame = crate::frame::EngineFrame::new(fresh, 400.0, 160.0);
                fresh_frame.engine.font_system = Some(&mut fresh_renderer.font_system as *mut _);
                fresh_frame.set_device_pixel_ratio(dpr as f32);
                fresh_frame.update_frame();
                let mut expected = tiny_skia::Pixmap::new(400 * dpr, 160 * dpr).unwrap();
                fresh_renderer.render(&mut fresh_frame.doc, &mut expected, dpr as f32);
                assert_retained_decoration_pixels(&actual, &expected, &previous, &renderer, &fresh_renderer,
                    &format!("retained/fresh source decoration: {case}, DPR={dpr}, hover={hovering}"));
                if hovering {
                    assert!(actual.data() != initial.data(), "must paint source change: {case}, DPR={dpr}");
                } else {
                    assert!(actual.data() == initial.data(),
                        "leave restores initial: {case}, DPR={dpr}, first difference={:?}",
                        first_pixel_difference(&actual, &initial));
                }
            }
        }
    }
}

#[test]
fn box_decoration_reaches_anonymous_flex_and_grid_text_without_css_inheritance() {
    for display in ["flex", "inline-flex", "grid", "inline-grid"] {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&format!("<style>body{{margin:0}}#link{{display:{display};width:160px;font:400 19.6px/30px sans-serif;color:rgb(11,57,162);text-decoration:underline;text-decoration-thickness:from-font;text-underline-offset:3.92px}}</style><a id=link href='/'>Home</a>"), 400.0);
        let link = doc.get_node(doc.get_element_by_id("link").unwrap()).unwrap();
        assert!(link.style.box_.text_decoration.underline);
        let text = link.children.iter().find(|child| child.is_text_node()).unwrap();
        assert!(!text.style.box_.text_decoration.underline, "decoration is not CSS inheritance");
        let decoration = painted_decoration(&mut renderer, &doc, "Home");
        assert!(decoration.underline, "display={display}");
        assert_eq!(decoration.color, Color::rgb(11,57,162));
        assert_eq!(decoration.underline_offset, Some(3.92));
    }
}

#[test]
fn box_decoration_retained_hover_enter_exit_updates_anonymous_flex_text() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0;background:white}#link{display:flex;width:160px;font:400 19.6px/30px sans-serif;color:rgb(11,57,162);text-decoration:none;text-underline-offset:3.92px}#link:hover{text-decoration:underline;text-decoration-thickness:from-font;background:white}</style><a id=link href='/'>Home</a>", 400.0);
    let mut frame = crate::frame::EngineFrame::new(doc, 400.0, 160.0);
    frame.update_frame();
    let mut pixels = tiny_skia::Pixmap::new(400,160).unwrap();
    renderer.render(&mut frame.doc, &mut pixels, 1.0);
    let initial = pixels.clone();
    assert!(!painted_decoration(&mut renderer, &frame.doc, "Home").underline);
    for hovering in [true, false, true, false] {
        let point = if hovering { (8.0, 15.0) } else { (300.0, 100.0) };
        frame.doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
        let update = frame.update_frame_detailed();
        if update.rebuild_display_list { renderer.invalidate_display_list(); }
        else if update.paint_only_display_list_rebuild { renderer.invalidate_paint_only_display_list(); }
        let decoration = painted_decoration(&mut renderer, &frame.doc, "Home");
        assert_eq!(decoration.underline, hovering, "hover={hovering}");
        renderer.render(&mut frame.doc, &mut pixels, 1.0);
        if hovering {
            assert_ne!(pixels.data(), initial.data(), "retained hover must paint the underline");
        } else {
            assert_eq!(pixels.data(), initial.data(), "hover exit must remove the retained underline");
        }
    }
}

#[test]
fn box_decoration_stops_at_atomic_and_out_of_flow_descendants_not_flex_items() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<style>body{margin:0;font:400 20px/30px sans-serif}#host{display:flex;text-decoration:underline;color:blue}#flow{display:block}.atomic{display:inline-block}.atomic-flex{display:inline-flex}.absolute{position:absolute;top:80px}.fixed{position:fixed;top:110px}.float{float:left}.own{display:inline-block;text-decoration:underline;color:red}</style><div id=host><div id=flow>Flow<span class=atomic>Atomic</span><span class=atomic-flex>AtomicFlex</span><span class=absolute>Absolute</span><span class=fixed>Fixed</span><span class=float>Float</span><span class=own>Own</span></div><span class=atomic>Item</span><span class=float>FloatItem</span></div>", 400.0);
    for text in ["Flow", "Item", "FloatItem"] {
        assert!(painted_decoration(&mut renderer, &doc, text).underline, "in-flow {text}");
    }
    for text in ["Atomic", "AtomicFlex", "Absolute", "Fixed", "Float"] {
        assert!(!painted_decoration(&mut renderer, &doc, text).underline, "excluded {text}");
    }
    let own = painted_decoration(&mut renderer, &doc, "Own");
    assert!(own.underline);
    assert_eq!(own.color, Color::rgb(255,0,0));
}
