use crate::Renderer;
use crate::types::{Document, Rect};

fn border_rect(document: &Document, id: &str) -> Rect {
    document.get_node(document.get_element_by_id(id).unwrap()).unwrap().layout.border_rect
}

fn assert_close(actual: f32, expected: f32, context: &str) {
    assert!((actual - expected).abs() < 0.1,
        "{context}: actual={actual}, expected={expected}");
}

// Writing Modes 3, sideways typesetting: reuse horizontal composition and
// metrics, with its inline advance mapped onto the physical vertical axis.
#[test]
fn vertical_inline_geometry_maps_latin_advance_and_line_height_to_physical_axes() {
    for mode in ["vertical-rl", "vertical-lr"] {
        for orientation in ["mixed", "sideways"] {
            let html = format!(
                "<style>body{{margin:0;font:16px/24px Arial,sans-serif}}\
                 .row{{display:flex;align-items:flex-start;gap:12px}}\
                 #vertical{{writing-mode:{mode};text-orientation:{orientation}}}\
                 #next{{width:10px;height:10px}}</style>\
                 <div class=row><div id=horizontal>Font</div></div>\
                 <div class=row id=row><div id=vertical>Font</div><div id=next></div></div>\
                 <div id=after></div>"
            );
            let mut renderer = Renderer::new();
            let document = renderer.load_html_vp(&html, 800.0, 600.0);
            let horizontal = border_rect(&document, "horizontal");
            let vertical = border_rect(&document, "vertical");
            let row = border_rect(&document, "row");
            let next = border_rect(&document, "next");
            let after = border_rect(&document, "after");
            assert_close(vertical.w, horizontal.h, "physical block extent");
            assert_close(vertical.h, horizontal.w, "physical inline extent");
            assert_close(next.x, vertical.right() + 12.0, "following flex sibling");
            assert_close(row.h, vertical.h, "flex cross-size");
            assert_close(after.y, row.bottom(), "following block");
        }
    }
}

#[test]
fn vertical_inline_geometry_forced_break_adds_a_column_not_a_physical_row() {
    for mode in ["vertical-rl", "vertical-lr"] {
        let html = format!(
            "<style>body{{margin:0;font:16px/24px Arial,sans-serif}}\
             .row{{display:flex;align-items:flex-start}}\
             #vertical{{writing-mode:{mode};text-orientation:sideways}}</style>\
             <div class=row><div id=horizontal>Font</div></div>\
             <div class=row><div id=vertical>Font<br>Font</div></div>"
        );
        let mut renderer = Renderer::new();
        let document = renderer.load_html_vp(&html, 800.0, 600.0);
        let horizontal = border_rect(&document, "horizontal");
        let vertical = border_rect(&document, "vertical");
        assert_close(vertical.w, horizontal.h * 2.0, "two column block extent");
        assert_close(vertical.h, horizontal.w, "one column inline extent");
    }
}

#[test]
fn vertical_inline_geometry_logical_viewport_font_keeps_its_resolved_font_size() {
    let html = "<style>body{margin:0;font-family:Arial,sans-serif}\
        .row{display:flex;align-items:flex-start}\
        #horizontal{font-size:16.32px;line-height:1.2}\
        #vertical{writing-mode:vertical-rl;font-size:2vi;line-height:1.2}</style>\
        <div class=row><div id=horizontal>Font</div></div>\
        <div class=row><div id=vertical>Font</div></div>";
    let mut renderer = Renderer::new();
    let document = renderer.load_html_vp(html, 1280.0, 816.0);
    let horizontal = border_rect(&document, "horizontal");
    let vertical = border_rect(&document, "vertical");
    assert_close(vertical.w, horizontal.h, "logical viewport line height");
    assert_close(vertical.h, horizontal.w, "logical viewport advance");
}

#[test]
fn vertical_inline_geometry_definite_height_wraps_into_physical_columns() {
    for mode in ["vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
        let html = format!("<style>body{{margin:0;font:16px/24px Arial,sans-serif}}\
            .row{{display:flex;align-items:flex-start}}#horizontal{{width:48px}}\
            #vertical{{writing-mode:{mode};height:48px}}</style>\
            <div class=row><div id=horizontal>Font Font Font</div></div>\
            <div class=row><div id=vertical>Font Font Font</div></div>");
        let mut renderer = Renderer::new();
        let document = renderer.load_html_vp(&html, 800.0, 600.0);
        let horizontal = border_rect(&document, "horizontal");
        let vertical = border_rect(&document, "vertical");
        assert_close(vertical.w, horizontal.h, "wrapped physical block extent");
        assert_close(vertical.h, 48.0, "definite physical inline extent");
    }
}

#[test]
fn vertical_inline_geometry_line_transform_and_inverse_agree_with_physical_rects() {
    use crate::types::{InlineFlowGeometry, WritingMode};
    for mode in [WritingMode::VerticalRL, WritingMode::VerticalLR,
        WritingMode::SidewaysRL, WritingMode::SidewaysLR]
    {
        let geometry = InlineFlowGeometry {
            writing_mode: mode, logical_content: Rect::new(3.0, 5.0, 80.0, 40.0),
        };
        let content = Rect::new(120.0, 210.0, 40.0, 80.0);
        for line in [Rect::new(3.0, 5.0, 60.0, 20.0), Rect::new(3.0, 25.0, 80.0, 20.0)] {
            let physical = geometry.physical_rect(content, line);
            let [a, b, c, d, e, f] = geometry.line_paint_transform(content, line);
            let points = [(line.x, line.y), (line.right(), line.y),
                (line.x, line.bottom()), (line.right(), line.bottom())];
            let mapped = points.map(|(x, y)| (a * x + c * y + e, b * x + d * y + f));
            assert_close(mapped.iter().map(|point| point.0).fold(f32::INFINITY, f32::min), physical.x, "paint left");
            assert_close(mapped.iter().map(|point| point.1).fold(f32::INFINITY, f32::min), physical.y, "paint top");
            assert_close(mapped.iter().map(|point| point.0).fold(f32::NEG_INFINITY, f32::max), physical.right(), "paint right");
            assert_close(mapped.iter().map(|point| point.1).fold(f32::NEG_INFINITY, f32::max), physical.bottom(), "paint bottom");
            for (original, physical) in points.into_iter().zip(mapped) {
                let logical = geometry.logical_point_in_line(content, line, physical.0, physical.1);
                assert_close(logical.0, original.0, "inverse inline coordinate");
                assert_close(logical.1, original.1, "inverse block coordinate");
            }
        }
    }
}

#[test]
fn vertical_inline_geometry_subtree_translation_does_not_translate_logical_lines_twice() {
    let mut renderer = Renderer::new();
    let mut document = renderer.load_html_vp(
        "<style>body{margin:0;font:16px/24px Arial,sans-serif}.row{display:flex;align-items:flex-start}\
         #vertical{writing-mode:vertical-lr}</style><div class=row><div id=vertical>Font<br>Font</div></div>",
        800.0, 600.0);
    let id = document.get_element_by_id("vertical").unwrap();
    let node = document.find_webcore_mut(id).unwrap();
    assert!(node.layout.inline_flow_geometry().is_some());
    let logical: Vec<_> = node.layout.line_cache.iter().map(|line| (line.x, line.y)).collect();
    let physical: Vec<_> = node.layout.line_cache.iter().map(|line| node.layout.physical_line_rect(line)).collect();
    crate::layout::shift_rects(node, 27.0, 41.0);
    for ((line, logical), physical) in node.layout.line_cache.iter().zip(logical).zip(physical) {
        assert_eq!((line.x, line.y), logical, "logical shaping coordinates are box-local");
        let moved = node.layout.physical_line_rect(line);
        assert_close(moved.x, physical.x + 27.0, "translated line x");
        assert_close(moved.y, physical.y + 41.0, "translated line y");
    }
}

fn fixture_renderer() -> Renderer {
    Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false))
}

fn paint(document: &mut Document, renderer: &mut Renderer, scale: f32) -> tiny_skia::Pixmap {
    document.editor.caret_visible = false;
    let mut pixels = tiny_skia::Pixmap::new((200.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
    renderer.invalidate_display_list();
    renderer.render(document, &mut pixels, scale);
    pixels
}

#[test]
fn vertical_inline_geometry_paint_matches_rotated_horizontal_text_without_reshaping() {
    for scale in [1.0, 2.0] {
        for mode in ["vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
            for columns in [1, 2] {
                let mut renderer = fixture_renderer();
                renderer.set_scale(scale);
                let common = "body{margin:0;font:16px/24px 'Rune Cache Fixture'}\
                    .text{position:absolute;text-decoration:underline}";
                let text = if columns == 1 { "Font" } else { "Font<br>Font" };
                let html = format!("<style>{common}#vertical{{left:20px;top:20px;writing-mode:{mode}}}</style>\
                    <div id=vertical class=text>{text}</div>");
                let mut document = renderer.load_html_vp(&html, 200.0, 180.0);
                let node = document.get_node(document.get_element_by_id("vertical").unwrap()).unwrap();
                assert!(node.layout.inline_flow_geometry().is_some());
                assert_eq!(node.layout.line_cache.len(), columns);
                let mut reference = format!("<style>{common}.text{{width:max-content;height:24px;transform-origin:0 0}}</style>");
                for line in &node.layout.line_cache {
                    let rect = node.layout.physical_line_rect(line);
                    let (x, y, degrees) = if mode == "sideways-lr" {
                        (rect.x, rect.bottom(), -90)
                    } else { (rect.right(), rect.y, 90) };
                    reference.push_str(&format!("<div class=text style='left:{x}px;top:{y}px;transform:rotate({degrees}deg)'>Font</div>"));
                }
                let actual = paint(&mut document, &mut renderer, scale);
                let mut reference_renderer = fixture_renderer();
                reference_renderer.set_scale(scale);
                let mut reference_document = reference_renderer.load_html_vp(&reference, 200.0, 180.0);
                let expected = paint(&mut reference_document, &mut reference_renderer, scale);
                assert!(actual.data() == expected.data(),
                    "{mode}, {columns} columns, scale={scale}: sideways text/decorations must match ordinary rotated horizontal composition");
                assert!(actual.data().chunks_exact(4).any(|pixel| pixel[..3] != [255, 255, 255]),
                    "the comparison must contain visible glyphs");
            }
        }
    }
}

#[test]
fn vertical_inline_geometry_gradient_and_selection_use_the_same_line_transform() {
    for scale in [1.0, 2.0] {
        for (gradient, rotated) in [
            ("linear-gradient(90deg,red,blue)", "linear-gradient(0deg,red,blue)"),
            ("radial-gradient(ellipse,red,blue)", "radial-gradient(ellipse,red,blue)"),
            ("conic-gradient(from 0deg,red,blue)", "conic-gradient(from 270deg,red,blue)"),
        ] {
            for selected in [false, true] {
                let mut renderer = fixture_renderer();
                renderer.set_scale(scale);
                let common = "body{margin:0;font:16px/24px 'Rune Cache Fixture'}\
                    #text{position:absolute;background-clip:text;color:transparent}";
                let html = format!("<style>{common}#text{{left:20px;top:20px;writing-mode:vertical-rl;background-image:{gradient}}}</style><div id=text>Font</div>");
                let mut document = renderer.load_html_vp(&html, 200.0, 180.0);
                let id = document.get_element_by_id("text").unwrap();
                let node = document.get_node(id).unwrap();
                assert!(node.layout.inline_flow_geometry().is_some());
                let rect = node.layout.content_rect;
                let reference = format!("<style>{common}#text{{left:{}px;top:{}px;width:max-content;height:24px;transform-origin:0 0;transform:rotate(90deg);background-image:{rotated}}}</style><div id=text>Font</div>", rect.right(), rect.y);
                if selected {
                    document.editor.set_caret_from_hit(id, 0, false);
                    document.editor.set_caret_from_hit(id, "Font".len(), true);
                }
                let actual = paint(&mut document, &mut renderer, scale);
                let mut reference_renderer = fixture_renderer();
                reference_renderer.set_scale(scale);
                let mut reference_document = reference_renderer.load_html_vp(&reference, 200.0, 180.0);
                if selected {
                    let id = reference_document.get_element_by_id("text").unwrap();
                    reference_document.editor.set_caret_from_hit(id, 0, false);
                    reference_document.editor.set_caret_from_hit(id, "Font".len(), true);
                }
                let expected = paint(&mut reference_document, &mut reference_renderer, scale);
                assert!(actual.data() == expected.data(),
                    "gradient={gradient}, selected={selected}, scale={scale}: owner background must remain physical while glyphs and selection rotate");
            }
        }
    }
}

#[test]
fn vertical_inline_geometry_retained_css_animation_does_not_replace_internal_rotation() {
    use crate::renderer::display_list::PaintCmd;
    use crate::renderer::{display_list_builder, display_list_replay};
    use std::collections::HashMap;

    for scale in [1.0, 2.0] {
        let mut renderer = fixture_renderer();
        renderer.set_scale(scale);
        let document = renderer.load_html_vp(
            "<style>body{margin:0;font:16px/24px 'Rune Cache Fixture';background:white}\
             #text{position:absolute;left:20px;top:20px;writing-mode:vertical-rl;\
             transform-origin:0 0;transform:translateX(0);text-decoration:underline}</style>\
             <div id=text>Font<br>Font</div>", 200.0, 180.0);
        let id = document.get_element_by_id("text").unwrap();
        let retained = display_list_builder::build_display_list(&document.root, 200.0, 180.0);
        assert_eq!(retained.commands.iter().filter(|command| matches!(command,
            PaintCmd::PushTransform { node_id, .. } if *node_id == id)).count(), 1,
            "only the outer CSS transform is an animation slot");
        assert_eq!(retained.commands.iter().filter(|command| matches!(command,
            PaintCmd::PushTransform { node_id: 0, .. })).count(), 2,
            "both columns retain anonymous internal rotations");
        let mut cache = cosmic_text::SwashCache::new();
        // Reuse one recorded list as CSS animation samples change. The oracle
        // substitutes only the outer style command, not the formatting maps.
        for sample in [[1.0, 0.0, 0.0, 1.0, 35.0, 11.0],
            [0.0, 1.0, -1.0, 0.0, 130.0, 0.0],
            [1.25, 0.0, 0.0, 0.75, 7.0, 19.0]]
        {
            let mut reference = retained.clone();
            for command in &mut reference.commands {
                if let PaintCmd::PushTransform { node_id, transform } = command
                    && *node_id == id { *transform = sample; }
            }
            let mut actual = tiny_skia::Pixmap::new((200.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
            let mut expected = actual.clone();
            display_list_replay::replay_with_scroll_and_transform_overrides(&retained,
                &mut actual, scale, &mut renderer.font_system, &mut cache,
                0.0, 0.0, &HashMap::from([(id, sample)]));
            display_list_replay::replay_with_text(&reference, &mut expected, scale,
                &mut renderer.font_system, &mut cache);
            assert!(actual.data() == expected.data(),
                "scale={scale}, sample={sample:?}: an animated owner must not replace its line rotations");
        }
    }
}

#[test]
fn vertical_inline_geometry_warm_layout_resize_and_hover_keep_the_mapping_and_pixels() {
    use crate::layout::{Constraints, perf};
    struct RestorePerf(bool);
    impl Drop for RestorePerf {
        fn drop(&mut self) { if !self.0 { perf::disable(); } }
    }
    let _restore = RestorePerf(perf::is_enabled());
    perf::enable();
    let html = "<style>body{margin:0;background:white;font:16px/24px 'Rune Cache Fixture'}\
        #vertical{margin:20px;width:24px;writing-mode:vertical-rl}\
        #vertical:hover{color:blue}</style><div id=vertical>Font</div>";
    for scale in [1.0, 2.0] {
        let mut renderer = fixture_renderer();
        renderer.set_scale(scale);
        let mut document = renderer.load_html_vp(html, 200.0, 180.0);
        document.editor.caret_visible = false;
        let id = document.get_element_by_id("vertical").unwrap();
        let mut actual = tiny_skia::Pixmap::new((200.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
        for (width, hovered) in [(200.0, false), (200.0, false), (140.0, false),
            (140.0, true), (260.0, true), (200.0, false)]
        {
            let point = if hovered { (24.0, 24.0) } else { (190.0, 170.0) };
            document.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            renderer.layout_engine().layout(&mut document, width);
            let node = document.find_webcore_mut(id).unwrap();
            assert!(node.layout.inline_flow_geometry().is_some(), "mapping after resize/hover");
            assert!(!node.layout.layout_dirty && !node.has_dirty_layout_descendant);
            let mut constraints = Constraints::new(node.layout.last_containing_width,
                node.layout.margin_rect.x, node.layout.margin_rect.y, 16.0, 16.0);
            constraints.available_height = node.layout.last_containing_height;
            constraints.forced_width = node.layout.last_forced_width;
            constraints.forced_height = node.layout.last_forced_height;
            constraints.force_independent_formatting_context = node.layout.last_independent_formatting_context;
            constraints.table_cell_measurement = node.layout.last_table_cell_measurement;
            let before = perf::counters();
            renderer.layout_engine().layout_box(node, &constraints);
            let after = perf::counters();
            assert_eq!(after.layout_skipped, before.layout_skipped + 1,
                "exercise the unchanged layout fast path, not a rebuilding oracle");
            assert_eq!(after.layout_calls, before.layout_calls);
            assert!(node.layout.inline_flow_geometry().is_some(), "cached layout must retain its rotation");
            assert_eq!(node.style.color, if hovered { crate::types::Color::rgb(0, 0, 255) }
                else { crate::types::Color::BLACK });
            renderer.render(&mut document, &mut actual, scale);

            let mut cold_renderer = fixture_renderer();
            cold_renderer.set_scale(scale);
            let mut cold = cold_renderer.load_html_vp(html, width, 180.0);
            cold.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            cold_renderer.layout_engine().layout(&mut cold, width);
            let expected = paint(&mut cold, &mut cold_renderer, scale);
            assert!(actual.data() == expected.data(),
                "width={width}, hovered={hovered}, scale={scale}: warm style/geometry paint differs from cold layout");
        }
    }
}

#[test]
fn vertical_inline_geometry_caret_hit_and_selection_roundtrip_through_editor() {
    use crate::dom::HtmlEventType;
    use crate::layout::hit_test::{get_caret_x, offset_to_point, point_to_hit_scrolled};
    for mode in ["vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
        for direction in ["ltr", "rtl"] {
            let mut renderer = fixture_renderer();
            let html = format!("<style>body{{margin:0;width:400px;height:400px;font:16px/24px 'Rune Cache Fixture'}}\
                #edit{{position:absolute;left:40px;top:40px;writing-mode:{mode};direction:{direction}}}</style>\
                <div id=edit contenteditable=true>Font<br>Font</div>");
            let mut document = renderer.load_html_vp(&html, 200.0, 180.0);
            document.scroll_x = 5.0;
            document.scroll_y = 7.0;
            let id = document.get_element_by_id("edit").unwrap();
            let node = document.get_node(id).unwrap();
            let mapping = node.layout.inline_flow_geometry().expect("supported direct flow");
            let flat = crate::layout::inline_layout::collect_flat_text(node);
            let mut endpoints = Vec::new();
            for line in &node.layout.line_cache {
                let rect = Rect::new(line.x, line.y, line.width, line.height);
                for local in [1, 2, 3] {
                    let offset = line.text_start + local;
                    let inline_x = get_caret_x(&flat, &node.layout.inline_runs, line, offset);
                    let point = mapping.physical_point_in_line(node.layout.content_rect,
                        rect, inline_x, line.y + line.height / 2.0);
                    let hit = point_to_hit_scrolled(&document.root, point, (5.0, 7.0), 0).unwrap();
                    assert_eq!((hit.node_id, hit.local_offset), (id, offset), "{mode}/{direction}: hit roundtrip");
                    let anchor = offset_to_point(&document.root, id, offset, 5.0, 7.0).unwrap();
                    let expected = node.layout.caret_segment(line, inline_x, line.height)[0];
                    assert_close(anchor.0, expected.0 - 5.0, "scrolled caret x");
                    assert_close(anchor.1, expected.1 - 7.0, "scrolled caret y");
                    endpoints.push((point, offset));
                }
            }
            let (start, start_offset) = endpoints[0];
            let (end, end_offset) = *endpoints.last().unwrap();
            document.process_mouse_event(HtmlEventType::MouseDown, start, 0);
            document.process_mouse_event(HtmlEventType::MouseMove, end, 0);
            document.process_mouse_event(HtmlEventType::MouseUp, end, 0);
            assert_eq!(document.editor.caret_info(), Some((id, end_offset)), "{mode}/{direction}: general editable caret");
            assert_eq!(document.editor.selection_segments(&document.root), vec![(id, start_offset, end_offset)],
                "{mode}/{direction}: general editor drag follows logical source order");
        }
    }
}

#[test]
fn vertical_inline_geometry_caret_br_boundary_and_descendant_offsets_share_owner() {
    use crate::layout::hit_test::{caret_layout_owner, caret_line_for_offset, get_caret_x, offset_to_point};
    for mode in ["horizontal-tb", "vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
        for display in ["block", "inline-block"] {
            let mut renderer = fixture_renderer();
            let html = format!("<style>body{{margin:0;font:16px/24px 'Rune Cache Fixture'}}\
                #edit{{display:{display};position:absolute;left:40px;top:40px;writing-mode:{mode}}}</style>\
                <div id=edit contenteditable=true>Font<br>Font</div>");
            let document = renderer.load_html_vp(&html, 200.0, 180.0);
            let id = document.get_element_by_id("edit").unwrap();
            let node = document.get_node(id).unwrap();
            assert_eq!(node.layout.line_cache.len(), 2);
            let second = &node.layout.line_cache[1];
            let boundary = second.text_start;
            assert_eq!(boundary, node.layout.line_cache[0].text_start + node.layout.line_cache[0].text_length);
            assert!(std::ptr::eq(caret_line_for_offset(&node.layout.line_cache, boundary).unwrap(), second),
                "point lookup and paint use the same downstream BR boundary");
            let flat = crate::layout::inline_layout::collect_flat_text(node);
            let x = get_caret_x(&flat, &node.layout.inline_runs, second, boundary);
            let expected = node.layout.caret_segment(second, x, second.height)[0];
            assert_eq!(offset_to_point(&document.root, id, boundary, 0.0, 0.0), Some(expected));
            let child = node.effective_children().iter().filter(|child| child.is_text_node()).last().unwrap();
            let (owner, offset) = caret_layout_owner(&document.root, child.node_id, 1).unwrap();
            assert!(std::ptr::eq(owner, node), "the paragraph owns descendant glyph geometry");
            assert_eq!(offset, second.text_start + 1);
            assert_eq!(offset_to_point(&document.root, child.node_id, 1, 5.0, 7.0),
                offset_to_point(&document.root, id, second.text_start + 1, 5.0, 7.0));
        }
    }
}

#[test]
fn vertical_inline_geometry_caret_pixels_follow_the_physical_line_cross_axis() {
    for scale in [1.0, 2.0] {
        for mode in ["horizontal-tb", "vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
            let mut renderer = fixture_renderer();
            renderer.set_scale(scale);
            let html = format!("<style>body{{margin:0;width:400px;height:400px;background:white;font:16px/24px 'Rune Cache Fixture'}}\
                #edit{{position:absolute;left:40px;top:40px;writing-mode:{mode};caret-color:red}}</style>\
                <div id=edit contenteditable=true>Font<br>Font</div>");
            let mut document = renderer.load_html_vp(&html, 200.0, 180.0);
            document.scroll_x = 5.0;
            document.scroll_y = 7.0;
            let id = document.get_element_by_id("edit").unwrap();
            let node = document.get_node(id).unwrap();
            let line = &node.layout.line_cache[1];
            let offset = line.text_start + 2;
            let flat = crate::layout::inline_layout::collect_flat_text(node);
            let x = crate::layout::hit_test::get_caret_x(&flat, &node.layout.inline_runs, line, offset);
            let segment = node.layout.caret_segment(line, x, line.height);
            if mode == "horizontal-tb" {
                assert_eq!(segment[0].0, segment[1].0);
                assert!(segment[0].1 != segment[1].1, "ordinary caret remains vertical");
            } else {
                assert_eq!(segment[0].1, segment[1].1);
                assert!(segment[0].0 != segment[1].0, "sideways text needs a horizontal caret");
            }
            let child = node.effective_children().iter().filter(|child| child.is_text_node()).last().unwrap().node_id;
            let before = paint(&mut document, &mut renderer, scale);
            let mut expected = before.clone();
            let mut path = tiny_skia::PathBuilder::new();
            path.move_to(segment[0].0 - document.scroll_x, segment[0].1 - document.scroll_y);
            path.line_to(segment[1].0 - document.scroll_x, segment[1].1 - document.scroll_y);
            let mut stroke = tiny_skia::Stroke::default();
            stroke.width = Renderer::TEXT_CARET_STROKE_WIDTH;
            let mut ink = tiny_skia::Paint::default();
            ink.set_color_rgba8(255, 0, 0, 255);
            expected.stroke_path(&path.finish().unwrap(), &ink, &stroke,
                tiny_skia::Transform::from_scale(scale, scale), None);
            assert!(expected.data() != before.data(), "caret oracle must change visible pixels");
            for (target, local) in [(id, offset), (child, 2)] {
                document.editor.set_caret_from_hit(target, local, false);
                let mut actual = before.clone();
                renderer.render(&mut document, &mut actual, scale);
                assert!(actual.data() == expected.data(),
                    "{mode}, scale={scale}, target={target}: actual general-editor caret stroke must match its shared segment");
            }
        }
    }
}

#[test]
fn vertical_inline_geometry_caret_owner_keeps_independent_text_boxes() {
    for display in ["inline-block", "block"] {
        let mut renderer = fixture_renderer();
        let html = format!("<style>body{{margin:0;font:16px/24px 'Rune Cache Fixture'}}\
            #independent{{display:{display}}}</style>\
            <div id=host>Before<span id=independent contenteditable=true>Font</span>After</div>");
        let document = renderer.load_html_vp(&html, 200.0, 180.0);
        let id = document.get_element_by_id("independent").unwrap();
        let independent = document.get_node(id).unwrap();
        assert!(!independent.layout.line_cache.is_empty());
        let child = independent.effective_children().iter().find(|node| node.is_text_node()).unwrap();
        for target in [id, child.node_id] {
            let (owner, offset) = crate::layout::hit_test::caret_layout_owner(&document.root, target, 1).unwrap();
            assert!(std::ptr::eq(owner, independent), "an enclosing paragraph cannot own atomic/block child glyphs");
            assert_eq!(offset, 1);
        }
    }
}

fn empty_editing_source(mode: &str, editable: &str, dimensions: &str, typography: &str) -> String {
    format!("<style>html{{font-size:20px}}body{{margin:0;font:24px/normal 'Rune Cache Fixture';background:white}}\
        #row{{display:flex;align-items:flex-start;margin:40px}}\
        .box{{writing-mode:{mode};{typography}}}#edit{{{dimensions};caret-color:red}}</style>\
        <div id=row><div id=edit class=box contenteditable='{editable}'></div>\
        <div id=disabled class=box contenteditable=false></div><div id=plain class=box></div></div>")
}

#[test]
fn vertical_inline_geometry_empty_editing_host_strut_does_not_size_ordinary_empty_boxes() {
    for mode in ["horizontal-tb", "vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
        for editable in ["true", "", "plaintext-only", "false"] {
            for dimensions in ["", "width:17px;height:13px"] {
                let mut renderer = fixture_renderer();
                let html = empty_editing_source(mode, editable, dimensions, "font-size:1.5em;line-height:normal");
                let document = renderer.load_html_vp(&html, 260.0, 200.0);
                let id = document.get_element_by_id("edit").unwrap();
                let node = document.get_node(id).unwrap();
                let active = editable != "false";
                assert_eq!(crate::dom::is_in_contenteditable_by_id(&document.root, id), active);
                assert_eq!(node.layout.line_cache.len(), usize::from(active), "{mode}, editable={editable}");
                if active {
                    let root_font = renderer.layout_engine().root_font_px;
                    assert_eq!(root_font, 20.0);
                    let font = node.style.font_size_px(root_font, root_font);
                    assert_eq!(font, 36.0, "resolved inherited font size, not an initial-size guess");
                    let strut = crate::layout::inline_layout::strut_line_height(
                        renderer.layout_engine(), node, font, root_font, 0.0);
                    let line = &node.layout.line_cache[0];
                    assert_close(line.height, strut, "empty editable font strut");
                    assert_eq!(line.text_length, 0);
                    assert_eq!(node.layout.inline_flow_geometry().is_some(), mode != "horizontal-tb");
                    if dimensions.is_empty() {
                        let rect = node.layout.content_rect;
                        if mode == "horizontal-tb" {
                            assert_close(rect.h, strut, "auto horizontal editing block extent");
                        } else {
                            assert_close(rect.w, strut, "auto vertical editing block extent");
                            assert_eq!(rect.h, 0.0, "an empty line has no invented inline advance");
                        }
                    }
                } else {
                    assert!(node.layout.inline_flow_geometry().is_none());
                    if dimensions.is_empty() { assert_eq!(node.layout.content_rect.h, 0.0); }
                }
                if !dimensions.is_empty() {
                    assert_close(node.layout.content_rect.w, 17.0, "definite CSS width");
                    assert_close(node.layout.content_rect.h, 13.0, "definite CSS height must not grow to the strut");
                }
                for neighbor in ["disabled", "plain"] {
                    let node = document.get_node(document.get_element_by_id(neighbor).unwrap()).unwrap();
                    assert!(node.layout.line_cache.is_empty(), "{neighbor} must not get an editing line");
                    assert!(node.layout.inline_flow_geometry().is_none());
                    assert_eq!(node.layout.content_rect.h, 0.0, "ordinary empty divs do not reserve font height");
                }
            }
        }
    }
}

#[test]
fn vertical_inline_geometry_empty_editing_host_caret_uses_actual_font_and_line_context() {
    for scale in [1.0, 2.0] {
        for mode in ["horizontal-tb", "vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
            for typography in ["font-size:1.5em;line-height:normal", "font-size:2rem;line-height:1.75"] {
                let mut renderer = fixture_renderer();
                renderer.set_scale(scale);
                let mut html = empty_editing_source(mode, "true", "width:17px;height:13px", typography);
                html.push_str("<style>#row{margin:100px 40px 0 100px}</style>");
                let mut document = renderer.load_html_vp(&html, 260.0, 240.0);
                let id = document.get_element_by_id("edit").unwrap();
                let node = document.get_node(id).unwrap();
                let root_font = renderer.layout_engine().root_font_px;
                let font = node.style.font_size_px(root_font, root_font);
                assert_eq!(font, if typography.contains("2rem") { 40.0 } else { 36.0 });
                let line = &node.layout.line_cache[0];
                let segment = node.layout.caret_segment(line, line.x, line.height.max(font));
                if mode == "horizontal-tb" { assert_eq!(segment[0].0, segment[1].0); }
                else { assert_eq!(segment[0].1, segment[1].1); }
                assert!(segment[0] != segment[1]);
                document.editor.set_caret_from_hit(id, 0, false);
                document.editor.caret_visible = false;
                let mut before = tiny_skia::Pixmap::new((260.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
                renderer.render(&mut document, &mut before, scale);
                let mut expected = before.clone();
                let mut path = tiny_skia::PathBuilder::new();
                path.move_to(segment[0].0, segment[0].1);
                path.line_to(segment[1].0, segment[1].1);
                let mut stroke = tiny_skia::Stroke::default();
                stroke.width = Renderer::TEXT_CARET_STROKE_WIDTH;
                let mut ink = tiny_skia::Paint::default();
                ink.set_color_rgba8(255, 0, 0, 255);
                expected.stroke_path(&path.finish().unwrap(), &ink, &stroke,
                    tiny_skia::Transform::from_scale(scale, scale), None);
                assert!(before.data() != expected.data(), "empty caret oracle must be visible");
                document.editor.caret_visible = true;
                let mut actual = before.clone();
                renderer.render(&mut document, &mut actual, scale);
                assert!(actual.data() == expected.data(), "{mode}, {typography}, scale={scale}: empty caret context");
            }
        }
    }
}

#[test]
fn vertical_inline_geometry_empty_editing_host_warm_editability_toggle_and_resize_match_cold() {
    for scale in [1.0, 2.0] {
        for mode in ["horizontal-tb", "vertical-rl", "vertical-lr"] {
            let mut renderer = fixture_renderer();
            renderer.set_scale(scale);
            let html = empty_editing_source(mode, "false", "", "font-size:1.5em;line-height:normal");
            let mut document = renderer.load_html_vp(&html, 260.0, 200.0);
            let id = document.get_element_by_id("edit").unwrap();
            let mut actual = tiny_skia::Pixmap::new((260.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
            for (editable, width) in [("false", 260.0), ("true", 260.0), ("true", 180.0),
                ("false", 180.0), ("", 320.0), ("plaintext-only", 260.0), ("false", 260.0)]
            {
                document.set_attribute(id, "contenteditable", editable);
                renderer.layout_engine().layout(&mut document, width);
                document.editor.set_caret_from_hit(id, 0, false);
                let active = editable != "false";
                let node = document.get_node(id).unwrap();
                assert_eq!(node.layout.line_cache.len(), usize::from(active), "warm {mode}, {editable}");
                assert_eq!(node.layout.inline_flow_geometry().is_some(), active && mode != "horizontal-tb");
                renderer.render(&mut document, &mut actual, scale);

                let mut cold_renderer = fixture_renderer();
                cold_renderer.set_scale(scale);
                let html = empty_editing_source(mode, editable, "", "font-size:1.5em;line-height:normal");
                let mut cold = cold_renderer.load_html_vp(&html, width, 200.0);
                let cold_id = cold.get_element_by_id("edit").unwrap();
                cold.editor.set_caret_from_hit(cold_id, 0, false);
                let mut expected = tiny_skia::Pixmap::new((260.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
                cold_renderer.render(&mut cold, &mut expected, scale);
                for name in ["edit", "disabled", "plain"] {
                    let warm = document.get_node(document.get_element_by_id(name).unwrap()).unwrap();
                    let cold = cold.get_node(cold.get_element_by_id(name).unwrap()).unwrap();
                    assert_eq!(warm.layout.content_rect, cold.layout.content_rect, "{mode}, {editable}, {name}: warm geometry");
                    assert_eq!(warm.layout.line_cache.len(), cold.layout.line_cache.len());
                }
                assert!(actual.data() == expected.data(), "{mode}, editable={editable}, width={width}, scale={scale}: warm empty caret pixels");
            }
        }
    }
}

fn ordinary_empty_source(tag: &str, display: &str, dimensions: &str,
    editable: Option<&str>, inherited: bool) -> String
{
    let attribute = editable.map_or_else(String::new, |value| format!(" contenteditable='{value}'"));
    format!("<style>body{{margin:0;font:24px/36px 'Rune Cache Fixture'}}\
        #target{{display:{display};margin:0;padding:0;border:0;font:inherit;{dimensions}}}\
        #after{{height:3px}}</style><div contenteditable='{inherited}'>\
        <{tag} id=target{attribute}></{tag}><div id=after></div></div>")
}

#[test]
fn vertical_inline_geometry_ordinary_empty_boxes_have_no_tag_placeholder() {
    for tag in ["div", "p", "h1", "h2", "pre", "blockquote"] {
        for display in ["block", "inline-block"] {
            for inherited in [false, true] {
                for dimensions in ["", "width:17px;height:13px"] {
                    let mut renderer = fixture_renderer();
                    let html = ordinary_empty_source(tag, display, dimensions, None, inherited);
                    let document = renderer.load_html_vp(&html, 260.0, 200.0);
                    let id = document.get_element_by_id("target").unwrap();
                    let node = document.get_node(id).unwrap();
                    assert_eq!(crate::dom::is_in_contenteditable_by_id(&document.root, id), inherited);
                    assert!(node.layout.line_cache.is_empty(), "{tag}, {display}, inherited={inherited}: no phantom line");
                    assert_close(node.layout.content_rect.h, if dimensions.is_empty() { 0.0 } else { 13.0 },
                        "ordinary empty box keeps CSS height, not a tag strut");
                    if !dimensions.is_empty() {
                        assert_close(node.layout.content_rect.w, 17.0, "ordinary definite width");
                    }
                }
            }
        }
    }
}

#[test]
fn vertical_inline_geometry_ordinary_empty_boxes_warm_host_toggle_matches_cold() {
    for tag in ["div", "p", "h1", "h2"] {
        for display in ["block", "inline-block"] {
            for dimensions in ["", "width:17px;height:13px"] {
                let mut renderer = fixture_renderer();
                let html = ordinary_empty_source(tag, display, dimensions, None, true);
                let mut document = renderer.load_html_vp(&html, 260.0, 200.0);
                let id = document.get_element_by_id("target").unwrap();
                for (editable, width) in [(None, 260.0), (Some("true"), 260.0),
                    (Some("false"), 180.0), (None, 180.0), (Some("plaintext-only"), 320.0),
                    (Some("invalid"), 260.0), (Some(""), 260.0), (None, 260.0)]
                {
                    if let Some(value) = editable { document.set_attribute(id, "contenteditable", value); }
                    else { document.remove_attribute(id, "contenteditable"); }
                    renderer.layout_engine().layout(&mut document, width);
                    let node = document.get_node(id).unwrap();
                    let explicit_host = matches!(editable, Some("true" | "" | "plaintext-only"));
                    assert_eq!(node.layout.line_cache.len(), usize::from(explicit_host),
                        "{tag}, {display}, {editable:?}: only explicit hosts retain the existing strut");
                    if !explicit_host || !dimensions.is_empty() {
                        assert_close(node.layout.content_rect.h, if dimensions.is_empty() { 0.0 } else { 13.0 },
                            "warm ordinary or definite box height");
                    }
                    let mut cold_renderer = fixture_renderer();
                    let html = ordinary_empty_source(tag, display, dimensions, editable, true);
                    let cold = cold_renderer.load_html_vp(&html, width, 200.0);
                    for name in ["target", "after"] {
                        let warm = document.get_node(document.get_element_by_id(name).unwrap()).unwrap();
                        let cold = cold.get_node(cold.get_element_by_id(name).unwrap()).unwrap();
                        assert_eq!(warm.layout.content_rect, cold.layout.content_rect,
                            "{tag}, {display}, {editable:?}, width={width}, {name}: warm geometry");
                        assert_eq!(warm.layout.line_cache.len(), cold.layout.line_cache.len());
                    }
                }
            }
        }
    }
}
