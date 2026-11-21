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
         upright: false, };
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
                // Vertical typographic mode places underlines against the em
                // box (css-text-decor-4 §2.7), not as rotated horizontal text
                // does; `vertical_decorations_follow_text_underline_position_sides`
                // covers it. The sideways modes keep the rotated underline.
                let decoration = if mode.starts_with("sideways") { "underline" } else { "none" };
                let common = format!("body{{margin:0;font:16px/24px 'Rune Cache Fixture'}}\
                    .text{{position:absolute;text-decoration:{decoration}}}");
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
            assert_eq!(node.style.text.color, if hovered { crate::types::Color::rgb(0, 0, 255) }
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
            // The bar spans the font's content area (css caret row, Chrome 155).
            let span = renderer.caret_content_span(&node.style.clone(), Some(line.ascent), line.height, 16.0);
            let segment = Renderer::caret_span_segment(segment, span);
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
            // Paint puts a vertical bar's edge on a whole device pixel.
            let snapped = Renderer::snap_caret_bar(segment.map(|(x, y)| (x - document.scroll_x, y - document.scroll_y)), scale);
            let mut path = tiny_skia::PathBuilder::new();
            path.move_to(snapped[0].0, snapped[0].1);
            path.line_to(snapped[1].0, snapped[1].1);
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
                // The bar spans the font's content area (css caret row, Chrome 155).
                let span = renderer.caret_content_span(&node.style.clone(), Some(line.ascent),
                    line.height.max(font), font);
                let segment = Renderer::caret_span_segment(segment, span);
                if mode == "horizontal-tb" { assert_eq!(segment[0].0, segment[1].0); }
                else { assert_eq!(segment[0].1, segment[1].1); }
                assert!(segment[0] != segment[1]);
                document.editor.set_caret_from_hit(id, 0, false);
                document.editor.caret_visible = false;
                let mut before = tiny_skia::Pixmap::new((260.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
                renderer.render(&mut document, &mut before, scale);
                let mut expected = before.clone();
                // Paint puts a vertical bar's edge on a whole device pixel.
                let snapped = Renderer::snap_caret_bar(segment, scale);
                let mut path = tiny_skia::PathBuilder::new();
                path.move_to(snapped[0].0, snapped[0].1);
                path.line_to(snapped[1].0, snapped[1].1);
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

// css-sizing-3 §3.2 in a vertical flow: a keyword `height` sizes the inline
// axis from the vertical content, so a `height: max-content` span stays a
// column (WPT css-ruby `ruby-overhang-spaces-vertical-*`).
#[test]
fn keyword_heights_size_a_vertical_inline_axis() {
    let mut renderer = Renderer::new();
    let document = renderer.load_html_vp("<style>body{margin:0;font:20px/30px sans-serif}\
        span{writing-mode:vertical-lr}</style><body lang=ja>\
        <div><span id=auto>あいう</span></div>\
        <div><span id=max style=height:max-content>あいう</span></div>\
        <div style=height:200px><span id=min style=height:min-content>あ い う</span></div>", 800.0, 600.0);
    let (auto, max, min) = (border_rect(&document, "auto"), border_rect(&document, "max"), border_rect(&document, "min"));
    assert_close(max.w, auto.w, "max-content column width");
    assert_close(max.h, 60.0, "max-content inline size");
    assert!(min.h < 30.0 && min.w > max.w, "min-content wraps into columns: {min:?}");
}

#[test]
fn a_keyword_width_is_an_auto_vertical_block_size() {
    // css-sizing-3: an intrinsic block size of a block container is its
    // content's; the vertical box keeps its logical flow (WPT css-ruby
    // `ruby-overhang-spaces-vertical-002`: `width: max-content` spans).
    let mut renderer = Renderer::new();
    let document = renderer.load_html_vp("<style>body{margin:0;font:20px/30px sans-serif}\
        span{writing-mode:vertical-lr}</style><body lang=ja>\
        <div><span id=auto>あいう</span></div>\
        <div><span id=max style=width:max-content>あいう</span></div>", 800.0, 600.0);
    let (auto, max) = (border_rect(&document, "auto"), border_rect(&document, "max"));
    assert_close(max.w, auto.w, "one column wide");
    assert_close(max.h, auto.h, "same inline size");
}

/// css-pseudo-4 §3.1: a selection over vertical text paints the
/// `::selection` background behind the selected glyphs, in a floated
/// vertical-rl box as in a plain one (WPT css-pseudo `active-selection-031`:
/// six floated vertical "Selected Text" divs selected by script).
#[test]
fn a_selection_paints_its_background_over_vertical_text() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(r#"<!doctype html><style>
        body { margin: 0; background: white; }
        div > div { color: red; float: left; font: 25px/1 sans-serif; margin-left: 16px; writing-mode: vertical-rl; }
        div::selection { background-color: rgb(255, 255, 0); color: rgb(0, 128, 0); }
        </style><div id=test><div id=a>Selected</div><div id=b class=vlr style="writing-mode:vertical-lr">Text</div></div>"#, 400.0);
    let test = doc.get_element_by_id("test").unwrap();
    let range = doc.create_range();
    assert!(doc.range_select_node_contents(range, test));
    doc.selection_add_range(range);
    let segments = doc.editor.selection_segments(&doc.root);
    let (a, b) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("b").unwrap());
    assert_eq!(segments, vec![(a, 0, 8), (b, 0, 4)], "both vertical floats are selected");
    doc.editor.caret_visible = false;
    let mut pixmap = tiny_skia::Pixmap::new(400, 300).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    for id in ["a", "b"] {
        let rect = border_rect(&doc, id);
        // A pixel inside the first glyph's column: the selection background
        // (yellow) or the selected text colour (green), never red or white.
        let (x, y) = ((rect.x + rect.w / 2.0).round() as u32, (rect.y + 12.0).round() as u32);
        // (or a blend of the two at a glyph edge).
        let pixel = pixmap.pixel(x, y).unwrap();
        let red = pixel.red() > 200 && pixel.green() < 100;
        let white = pixel.red() > 240 && pixel.green() > 240 && pixel.blue() > 240;
        assert!(!red && !white && pixel.green() > 100 && pixel.blue() < 80, "#{id} at ({x}, {y}): {pixel:?}");
    }
}

/// CSS 2.1 §9.5 in a vertical-lr flow (WPT css-writing-modes
/// `float-contiguous-vlr-007`): a same-mode block holding only floats shares
/// the body's float context, so its left floats start past the paragraph's
/// float along the inline axis and wrap to the next block position when the
/// box's inline size runs out.
#[test]
fn vertical_lr_floats_of_a_float_only_block_follow_the_preceding_paragraphs_float() {
    let html = "<!DOCTYPE html><style>html{writing-mode:vertical-lr}body{margin:8px}\
        div{height:299px}p{margin:0}.f{float:left;width:100px;height:100px;display:block}\
        .p{float:left;width:297px;height:35px;display:block}</style>\
        <p><span class=p id=p></span></p>\
        <div><span class=f id=a></span><span class=f id=b></span><span class=f id=c></span>\
        <span class=f id=d></span></div>";
    let mut renderer = Renderer::new();
    let document = renderer.load_html_vp(html, 800.0, 600.0);
    let p = border_rect(&document, "p");
    assert_close(p.y, 8.0, "paragraph float top");
    let expect = |id: &str, dx: f32, dy: f32| {
        let r = border_rect(&document, id);
        assert_close(r.x - p.x, dx, &format!("#{id} x"));
        assert_close(r.y, dy, &format!("#{id} y"));
    };
    expect("a", 0.0, 43.0);
    expect("b", 0.0, 143.0);
    expect("c", 100.0, 43.0);
    expect("d", 100.0, 143.0);
}

/// A turned (vertical) line's glyphs sit on whole device pixels along both
/// axes, as horizontal glyphs do along x (`whole_pixel_glyph_offset`): a
/// vertical-rl Ahem glyph in a box at `margin-left: 40.4px` fills columns
/// 40..60 like the box's pixel-snapped background would, and a run split by
/// an inline box at a fractional inline offset (0.6px) keeps every glyph
/// edge on a pixel row, so no column or row is left half covered (css-grid
/// `grid-baseline-align-cycles-001`, css-writing-modes
/// `line-box-height-vlr-003`: split runs against a single-run reference).
#[test]
fn turned_glyphs_snap_to_whole_pixels_along_both_axes() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Renderer::from_font_system(fonts);
    let mut doc = renderer.load_html_vp("<!doctype html><style>body{margin:0;background:white}\
        div{margin-left:40.4px;writing-mode:vertical-rl;font:20px/1 Ahem;color:black;height:200px}\
        #s{margin-top:0.6px}</style><div>XX<span id=s>X</span>X</div>", 400.0, 300.0);
    doc.editor.caret_visible = false;
    let mut pixmap = tiny_skia::Pixmap::new(400, 300).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let value = |x: u32, y: u32| pixmap.pixel(x, y).unwrap().demultiply().red();
    // The glyph column: 40..60 at every row of the four glyphs.
    for y in [10u32, 30, 50, 70] {
        assert_eq!(value(39, y), 255, "column 39 at row {y} is white");
        assert_eq!(value(60, y), 255, "column 60 at row {y} is white");
        assert_eq!((value(40, y), value(59, y)), (0, 0), "columns 40 and 59 at row {y} are black");
    }
    // Rows: "XX" fills 0..40; the span's glyph at 40.6 starts on row 41, the
    // last glyph at 60.6 on row 61 and ends at 81, with no half-covered row.
    for y in 0..90u32 {
        let v = value(50, y);
        assert!(v == 0 || v == 255, "row {y} at column 50 is {v}, neither black nor white");
    }
    assert_eq!((value(50, 39), value(50, 40), value(50, 41)), (0, 255, 0), "the split run starts on row 41");
    assert_eq!((value(50, 80), value(50, 81)), (0, 255), "the last glyph ends at row 81");
}

/// A `sideways-lr` line runs bottom to top, so an inline box split over two
/// lines keeps its inline-start edge (border, padding) at the bottom of its
/// first fragment and its inline-end edge at the top of its last one; the
/// other vertical modes keep them at the top and bottom (WPT
/// css-writing-modes `border-slice-001`, Chrome 157: the `A` fragment of a
/// 5px-bordered `A<br>B` span is bordered below, the `B` fragment above).
#[test]
fn sideways_lr_inline_fragments_slice_their_edges_bottom_to_top() {
    for (mode, flipped) in [("sideways-lr", true), ("vertical-lr", false), ("vertical-rl", false), ("sideways-rl", false)] {
        let doc = super::harness::parse_and_layout(&format!(r#"<!doctype html><style>body{{margin:0}}
            #c{{writing-mode:{mode};font:20px/1 monospace;height:60px;width:100px}}
            span{{border:5px solid fuchsia}}</style>
            <div id=c><span id=s>A<br>B</span></div>"#), 800.0);
        let span = crate::dom::query_selector(&doc.root, "#s").unwrap();
        let layout = &span.layout;
        assert_eq!((layout.vertical_inline_edges, layout.vertical_inline_edges_flipped), (true, flipped), "{mode}: edge flags");
        assert_eq!(layout.box_fragments.len(), 2, "{mode}: two fragments");
        let first = layout.box_fragments[0];
        let last = layout.box_fragments[1];
        let first_border = layout.inline_fragment_border_rect(first, 0, false);
        let last_border = layout.inline_fragment_border_rect(last, 1, false);
        // The inline-start border belongs to the first fragment only, on
        // its start side; the inline-end border to the last, on its end side.
        assert!((first_border.h - first.h - 5.0).abs() < 0.01 && (last_border.h - last.h - 5.0).abs() < 0.01,
            "{mode}: one closed edge per fragment: {first_border:?} from {first:?}, {last_border:?} from {last:?}");
        let (first_top_closed, last_top_closed) = (first_border.y < first.y - 0.01, last_border.y < last.y - 0.01);
        assert_eq!((first_top_closed, last_top_closed), (!flipped, flipped),
            "{mode}: first fragment closed at the top: {first_top_closed}, last: {last_top_closed}");
        // Both fragments stay inside the 60px inline extent.
        for border in [first_border, last_border] {
            assert!(border.y >= -0.01 && border.bottom() <= 60.01, "{mode}: fragment border {border:?} inside the line");
        }
    }
}

/// Upright glyphs of runs whose line height leaves an odd leading stand in
/// their cells as exactly as the others: replay floors the half-leading
/// (`half_leading`), which would move a turned glyph half a pixel along the
/// line and round it one pixel early (WPT css-writing-modes
/// `central-baseline-alignment-002`: a 30px `O` at `line-height: 1.5` after
/// a 60px and a 120px upright Ahem glyph starts 180px below the first).
#[test]
fn upright_glyphs_with_odd_leading_stand_on_their_cells() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Renderer::from_font_system(fonts);
    let mut doc = renderer.load_html_vp("<!doctype html><style>body{margin:0;background:white}\
        div{color:black;font:60px/1.5 Ahem;height:4em;text-orientation:upright;writing-mode:vertical-rl}\
        #b{font-size:2em}#o{font-size:.5em}</style><div>A<span id=b>B</span><span id=o>O</span></div>", 400.0, 300.0);
    doc.editor.caret_visible = false;
    let mut pixmap = tiny_skia::Pixmap::new(400, 300).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let x = (0..400u32).rev().find(|&x| pixmap.pixel(x, 5).unwrap().demultiply().red() < 128).expect("A's column");
    // The column through the middle of the line, where all three glyphs stand.
    let column = x - 29;
    let ink: Vec<u32> = (0..300u32).filter(|&y| pixmap.pixel(column, y).unwrap().demultiply().red() < 128).collect();
    assert_eq!((ink.first().copied(), ink.last().copied(), ink.len()), (Some(0), Some(209), 210),
        "A 0..60, B 60..180 and O 180..210 along the column");
}
