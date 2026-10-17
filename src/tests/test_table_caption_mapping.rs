use super::*;

fn close(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 0.01, "{actual} != {expected}");
}

fn node<'a>(doc: &'a Document, id: &str) -> &'a WebCore {
    doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap()
}

#[test]
fn table_caption_mapping_all_axes_use_wrapper_context() {
    use PhysicalSide::*;
    // Logical 1 #caption-side and Writing Modes 4 #logical-to-physical.
    for (mode, block, line_left, ltr_inline, rtl_inline) in [
        (WritingMode::HorizontalTB, Top, Left, Left, Right),
        (WritingMode::VerticalRL, Right, Top, Top, Bottom),
        (WritingMode::VerticalLR, Left, Top, Top, Bottom),
        (WritingMode::SidewaysRL, Right, Top, Top, Bottom),
        (WritingMode::SidewaysLR, Left, Bottom, Bottom, Top),
    ] {
        for (direction, inline) in [(Direction::LTR, ltr_inline), (Direction::RTL, rtl_inline)] {
            let mut wrapper = ComputedStyle::default();
            wrapper.writing_mode = mode;
            wrapper.direction = direction;
            for (side, expected) in [
                (CaptionSide::Top, block), (CaptionSide::BlockStart, block),
                (CaptionSide::Bottom, opposite(block)), (CaptionSide::BlockEnd, opposite(block)),
                (CaptionSide::Left, line_left), (CaptionSide::Right, opposite(line_left)),
                (CaptionSide::InlineStart, inline), (CaptionSide::InlineEnd, opposite(inline)),
            ] {
                assert_eq!(caption_physical_side(side, &wrapper), expected, "{mode:?}/{direction:?}/{side:?}");
            }
        }
    }
}

fn source(direction: &str, caption_direction: &str, side: &str) -> String {
    format!("<!doctype html><style>body{{margin:0}}\
        table{{width:80px;table-layout:fixed;border-spacing:0;direction:{direction}}}\
        td{{padding:0;border:0;height:20px;font-size:0;line-height:0}}\
        caption{{caption-side:{side};direction:{caption_direction};writing-mode:horizontal-tb;\
        width:20px;height:10px;padding:0;margin:0}}</style>\
        <table id=table><caption id=caption></caption><tr><td id=cell></td></tr></table>")
}

#[test]
fn table_caption_mapping_horizontal_reservation_matches_placement() {
    for direction in ["ltr", "rtl"] {
        for caption_direction in ["ltr", "rtl"] {
            for (side, physical) in [
                ("top", PhysicalSide::Top), ("block-start", PhysicalSide::Top),
                ("bottom", PhysicalSide::Bottom), ("block-end", PhysicalSide::Bottom),
                ("left", PhysicalSide::Left), ("right", PhysicalSide::Right),
                ("inline-start", if direction == "rtl" { PhysicalSide::Right } else { PhysicalSide::Left }),
                ("inline-end", if direction == "rtl" { PhysicalSide::Left } else { PhysicalSide::Right }),
            ] {
                let mut doc = crate::parse_html(&source(direction, caption_direction, side));
                LayoutEngine::new().layout(&mut doc, 300.0);
                let table = node(&doc, "table");
                let caption = node(&doc, "caption").layout.border_rect;
                let grid = table.layout.box_fragments[0];
                close(grid.w, 80.0);
                close(grid.h, 20.0);
                close(caption.w, 20.0);
                close(caption.h, 10.0);
                match physical {
                    PhysicalSide::Left => {
                        close(caption.right(), grid.x);
                        close(table.layout.border_rect.w, 100.0);
                    }
                    PhysicalSide::Right => {
                        close(caption.x, grid.right());
                        close(table.layout.border_rect.w, 100.0);
                    }
                    PhysicalSide::Top => {
                        close(caption.bottom(), grid.y);
                        close(table.layout.border_rect.h, 30.0);
                    }
                    PhysicalSide::Bottom => {
                        close(caption.y, grid.bottom());
                        close(table.layout.border_rect.h, 30.0);
                    }
                }
            }
        }
    }
}

#[test]
fn table_caption_mapping_intrinsic_classification_uses_mapped_physical_axis() {
    let doc = crate::tests::harness::parse_and_layout("<!doctype html><style>\
        table{border-spacing:0}td{width:10px;padding:0}caption{writing-mode:horizontal-tb}\
        </style><table id=table><caption><img width=30 height=10> <img width=30 height=10></caption>\
        <tr><td></td></tr></table>", 300.0);
    let original = node(&doc, "table");
    let caption_index = original.children.iter().position(|child| child.used_display() == Display::TableCaption).unwrap();
    let engine = LayoutEngine::new();
    let measure = |mode, direction, side| {
        let mut table = original.clone();
        let style = std::sync::Arc::make_mut(&mut table.style);
        style.writing_mode = mode;
        style.direction = direction;
        std::sync::Arc::make_mut(&mut table.children[caption_index].style).caption_side = side;
        (intrinsic_min_content_width(&engine, &table, 16.0, 16.0),
            intrinsic_max_content_width(&engine, &table, 16.0, 16.0))
    };
    let top = measure(WritingMode::HorizontalTB, Direction::LTR, CaptionSide::Top);
    let left = measure(WritingMode::HorizontalTB, Direction::LTR, CaptionSide::Left);
    assert!(left.1 > top.1, "side captions use max-content rather than CAPMIN");
    for mode in [WritingMode::HorizontalTB, WritingMode::VerticalRL, WritingMode::VerticalLR,
        WritingMode::SidewaysRL, WritingMode::SidewaysLR] {
        for direction in [Direction::LTR, Direction::RTL] {
            let mut wrapper = ComputedStyle::default();
            wrapper.writing_mode = mode;
            wrapper.direction = direction;
            for side in [CaptionSide::Top, CaptionSide::Bottom, CaptionSide::Left, CaptionSide::Right,
                CaptionSide::BlockStart, CaptionSide::BlockEnd, CaptionSide::InlineStart, CaptionSide::InlineEnd] {
                let expected = match caption_physical_side(side, &wrapper) {
                    PhysicalSide::Top | PhysicalSide::Bottom => top,
                    PhysicalSide::Left | PhysicalSide::Right => left,
                };
                assert_eq!(measure(mode, direction, side), expected, "{mode:?}/{direction:?}/{side:?}");
            }
        }
    }
}

#[test]
fn table_caption_mapping_direction_mutation_resize_matches_cold() {
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source("ltr", "rtl", "inline-start")), 300.0, 200.0);
    frame.update_frame();
    let table_id = frame.doc.get_element_by_id("table").unwrap();
    frame.doc.set_attribute(table_id, "style", "direction:rtl");
    frame.update_frame();
    frame.set_viewport(500.0, 200.0);
    frame.update_frame();
    let mut cold = crate::parse_html(&source("ltr", "rtl", "inline-start"));
    let cold_id = cold.get_element_by_id("table").unwrap();
    cold.set_attribute(cold_id, "style", "direction:rtl");
    LayoutEngine::new().layout(&mut cold, 500.0);
    for id in ["table", "caption", "cell"] {
        assert_eq!(node(&frame.doc, id).layout.border_rect, node(&cold, id).layout.border_rect, "{id}");
    }
    let table = node(&frame.doc, "table");
    close(node(&frame.doc, "caption").layout.border_rect.x, table.layout.box_fragments[0].right());
    let styles: Vec<_> = ["table", "caption", "cell"].map(|id| node(&frame.doc, id).style.clone()).into();
    frame.engine.layout_no_cascade(&mut frame.doc, 500.0);
    for (id, style) in ["table", "caption", "cell"].into_iter().zip(styles) {
        assert!(std::sync::Arc::ptr_eq(&style, &node(&frame.doc, id).style), "{id}");
    }
}

fn control_source(mode: &str, direction: &str, side: &str) -> String {
    let opposite = if direction == "ltr" { "rtl" } else { "ltr" };
    format!("<!doctype html><style>body{{margin:0}}table{{writing-mode:{mode};direction:{direction};border-spacing:0}}\
        td{{width:180px;height:60px;padding:0;border:0;font-size:0;line-height:0}}\
        caption{{caption-side:{side};direction:{opposite};width:40px;height:40px;margin:0;padding:0}}\
        </style><table id=table><caption id=caption></caption><tr><td id=cell></td></tr></table>")
}

#[test]
fn table_caption_mapping_top_bottom_match_twenty_chrome_controls() {
    // Parent-observed Chrome controls: top/bottom are supported. Caption
    // direction is opposite the table in every case. This does not establish
    // vertical table-track conformance or support for logical caption syntax.
    for mode in ["horizontal-tb", "vertical-rl", "vertical-lr", "sideways-rl", "sideways-lr"] {
        for direction in ["ltr", "rtl"] {
            for side in ["top", "bottom"] {
                let mut doc = crate::parse_html(&control_source(mode, direction, side));
                LayoutEngine::new().layout(&mut doc, 400.0);
                let caption = node(&doc, "caption").layout.border_rect;
                let cell = node(&doc, "cell").layout.border_rect;
                close(cell.w, 180.0);
                close(cell.h, 60.0);
                close(caption.w, 40.0);
                close(caption.h, 40.0);
                let (dx, dy) = if mode == "horizontal-tb" {
                    (if direction == "ltr" { 0.0 } else { 140.0 },
                        if side == "top" { -40.0 } else { 60.0 })
                } else {
                    let right_start = matches!(mode, "vertical-rl" | "sideways-rl");
                    let right = (side == "top") == right_start;
                    let bottom_start = (mode == "sideways-lr") == (direction == "ltr");
                    (if right { 180.0 } else { -40.0 }, if bottom_start { 20.0 } else { 0.0 })
                };
                close(caption.x - cell.x, dx);
                close(caption.y - cell.y, dy);
            }
        }
    }
}

#[test]
fn table_caption_mapping_inline_alignment_preserves_sizes_and_used_margins() {
    for mode in [WritingMode::HorizontalTB, WritingMode::VerticalRL, WritingMode::SidewaysLR] {
        for direction in [Direction::LTR, Direction::RTL] {
            for autos in [(false, false), (true, false), (false, true), (true, true)] {
                let mut doc = crate::parse_html("<div id=caption></div>");
                let id = doc.get_element_by_id("caption").unwrap();
                let caption = doc.find_webcore_mut(id).unwrap();
                let style = std::sync::Arc::make_mut(&mut caption.style);
                let before = if autos.0 { CssLength::Auto } else { CssLength::Px(5.0) };
                let after = if autos.1 { CssLength::Auto } else { CssLength::Px(7.0) };
                let horizontal = inline_axis_is_horizontal(mode);
                if horizontal { style.margin_left = before; style.margin_right = after; }
                else { style.margin_top = before; style.margin_bottom = after; }
                caption.layout.border_rect = Rect::new(10.0, 20.0, 40.0, 40.0);
                caption.layout.content_rect = caption.layout.border_rect;
                caption.layout.padding_rect = caption.layout.border_rect;
                caption.layout.resolved_margin_left = 5.0;
                caption.layout.resolved_margin_right = 7.0;
                caption.layout.resolved_margin_top = 5.0;
                caption.layout.resolved_margin_bottom = 7.0;
                caption.layout.margin_rect = Rect::new(5.0, 15.0, 52.0, 52.0);
                let mut wrapper = ComputedStyle::default();
                wrapper.writing_mode = mode;
                wrapper.direction = direction;
                let available = Rect::new(100.0, 200.0, 180.0, 60.0);
                align_caption_inline(caption, &wrapper, available);
                close(caption.layout.border_rect.w, 40.0);
                close(caption.layout.border_rect.h, 40.0);
                let (margin_low, margin_high, border_low, size, used_before, used_after, low, extent) = if horizontal {
                    (caption.layout.margin_rect.x, caption.layout.margin_rect.right(), caption.layout.border_rect.x,
                        caption.layout.border_rect.w, caption.layout.resolved_margin_left,
                        caption.layout.resolved_margin_right, available.x, available.w)
                } else {
                    (caption.layout.margin_rect.y, caption.layout.margin_rect.bottom(), caption.layout.border_rect.y,
                        caption.layout.border_rect.h, caption.layout.resolved_margin_top,
                        caption.layout.resolved_margin_bottom, available.y, available.h)
                };
                close(border_low - margin_low, used_before);
                close(margin_high - border_low - size, used_after);
                if !autos.0 { close(used_before, 5.0); }
                if !autos.1 { close(used_after, 7.0); }
                if autos.0 || autos.1 {
                    close(margin_low, low);
                    close(margin_high, low + extent);
                    if autos.0 && autos.1 { close(used_before, used_after); }
                } else if matches!(inline_start_side(mode, direction), PhysicalSide::Left | PhysicalSide::Top) {
                    close(margin_low, low);
                } else { close(margin_high, low + extent); }
            }
        }
    }
}

#[test]
fn table_caption_mapping_mode_mutation_matches_cold_top_bottom_controls() {
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&control_source("horizontal-tb", "ltr", "top")), 400.0, 300.0);
    frame.update_frame();
    let table = frame.doc.get_element_by_id("table").unwrap();
    let caption = frame.doc.get_element_by_id("caption").unwrap();
    for (mode, direction, side) in [("sideways-lr", "ltr", "top"), ("vertical-rl", "rtl", "bottom"),
        ("horizontal-tb", "rtl", "top")] {
        frame.doc.set_attribute(table, "style", &format!("writing-mode:{mode};direction:{direction}"));
        let opposite = if direction == "ltr" { "rtl" } else { "ltr" };
        frame.doc.set_attribute(caption, "style", &format!("caption-side:{side};direction:{opposite}"));
        frame.update_frame();
        let mut cold = crate::parse_html(&control_source(mode, direction, side));
        LayoutEngine::new().layout(&mut cold, 400.0);
        for id in ["table", "caption", "cell"] {
            assert_eq!(node(&frame.doc, id).layout.border_rect, node(&cold, id).layout.border_rect, "{mode}/{direction}/{side}/{id}");
        }
    }
}

#[test]
fn table_caption_mapping_auto_margins_keep_measured_width_constraints() {
    for direction in ["ltr", "rtl"] {
        let mut doc = crate::parse_html(&format!("<!doctype html><style>body{{margin:0}}\
            table{{width:180px;table-layout:fixed;border-spacing:0;direction:{direction}}}\
            td{{height:60px;padding:0}}caption{{caption-side:top;width:100px;min-width:30px;max-width:40px;\
            height:40px;margin-left:auto;margin-right:auto}}</style>\
            <table id=table><caption id=caption></caption><tr><td></td></tr></table>"));
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 400.0);
        let grid = node(&doc, "table").layout.box_fragments[0];
        let caption = node(&doc, "caption");
        close(caption.layout.border_rect.w, 40.0);
        close(caption.layout.margin_rect.x, grid.x);
        close(caption.layout.margin_rect.right(), grid.right());
        close(caption.layout.resolved_margin_left, caption.layout.resolved_margin_right);
        let first = caption.layout.border_rect;
        engine.layout_no_cascade(&mut doc, 400.0);
        assert_eq!(node(&doc, "caption").layout.border_rect, first);
    }
}

#[test]
fn table_caption_multiple_block_axis_matches_twenty_chrome_controls() {
    // Parent's visible Chrome capture of this exact permanent fixture supplies
    // these relative offsets, including both unequal caption widths and order.
    let mut doc = crate::parse_html(include_str!("../../examples/html/table_multiple_caption_axes.html"));
    LayoutEngine::new().layout(&mut doc, 1000.0);
    for mode in ["htb", "vrl", "vlr", "srl", "slr"] {
        for direction in ["ltr", "rtl"] {
            for side in ["top", "bottom"] {
                let prefix = format!("multi-{mode}-{direction}-{side}");
                let cell = node(&doc, &format!("{prefix}-cell")).layout.border_rect;
                let a = node(&doc, &format!("{prefix}-caption-a")).layout.border_rect;
                let b = node(&doc, &format!("{prefix}-caption-b")).layout.border_rect;
                let table = node(&doc, &format!("{prefix}-table"));
                close(cell.w, 180.0);
                close(cell.h, 60.0);
                close(a.w, 20.0);
                close(b.w, 30.0);
                close(a.h, 20.0);
                close(b.h, 20.0);
                let (ax, ay, bx, by) = if mode == "htb" {
                    let (ax, bx) = if direction == "ltr" { (0.0, 0.0) } else { (160.0, 150.0) };
                    if side == "top" { (ax, -40.0, bx, -20.0) } else { (ax, 60.0, bx, 80.0) }
                } else {
                    let y = if (mode == "slr") == (direction == "ltr") { 40.0 } else { 0.0 };
                    let (ax, bx) = if matches!(mode, "vrl" | "srl") {
                        if side == "top" { (210.0, 180.0) } else { (-20.0, -50.0) }
                    } else if side == "top" { (-50.0, -30.0) } else { (180.0, 200.0) };
                    (ax, y, bx, y)
                };
                close(a.x - cell.x, ax);
                close(a.y - cell.y, ay);
                close(b.x - cell.x, bx);
                close(b.y - cell.y, by);
                close(table.layout.border_rect.w, if mode == "htb" { 180.0 } else { 230.0 });
                close(table.layout.border_rect.h, if mode == "htb" { 100.0 } else { 60.0 });
                assert_eq!(table.layout.box_fragments[0], cell, "{prefix}: grid stays separate from wrapper");
            }
        }
    }
}

fn multiple_source(mode: &str, direction: &str, side: &str) -> String {
    let opposite = if direction == "ltr" { "rtl" } else { "ltr" };
    format!("<!doctype html><style>body{{margin:0}}\
        table{{width:180px;table-layout:fixed;border-spacing:0;writing-mode:{mode};direction:{direction}}}\
        caption{{caption-side:{side};direction:{opposite};height:20px;padding:0;margin:0}}\
        #a{{width:20px}}#b{{width:30px}}td{{width:180px;height:60px;padding:0;font-size:0;line-height:0}}\
        </style><table id=table><caption id=a></caption><caption id=b></caption><tr><td id=cell></td></tr></table>")
}

#[test]
fn table_caption_multiple_inline_side_keeps_y_stack() {
    // Chrome rejects these keywords; this protects existing native inline-side
    // behavior rather than claiming browser parity for unsupported syntax.
    for direction in ["ltr", "rtl"] {
        for side in ["inline-start", "inline-end"] {
            let mut doc = crate::parse_html(&multiple_source("horizontal-tb", direction, side));
            LayoutEngine::new().layout(&mut doc, 400.0);
            let a = node(&doc, "a").layout.border_rect;
            let b = node(&doc, "b").layout.border_rect;
            close(b.y, a.bottom());
            close(node(&doc, "table").layout.border_rect.w, 210.0);
            close(node(&doc, "table").layout.box_fragments[0].w, 180.0);
        }
    }
}

#[test]
fn table_caption_multiple_mode_mutation_resize_matches_cold() {
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&multiple_source("horizontal-tb", "ltr", "top")), 400.0, 300.0);
    frame.update_frame();
    let table = frame.doc.get_element_by_id("table").unwrap();
    let a = frame.doc.get_element_by_id("a").unwrap();
    let b = frame.doc.get_element_by_id("b").unwrap();
    for (mode, direction, side) in [("vertical-rl", "rtl", "top"), ("vertical-lr", "ltr", "bottom"),
        ("sideways-lr", "ltr", "top"), ("horizontal-tb", "rtl", "bottom")] {
        frame.doc.set_attribute(table, "style", &format!("writing-mode:{mode};direction:{direction}"));
        let opposite = if direction == "ltr" { "rtl" } else { "ltr" };
        for id in [a, b] {
            frame.doc.set_attribute(id, "style", &format!("caption-side:{side};direction:{opposite}"));
        }
        frame.update_frame();
        frame.set_viewport(500.0, 300.0);
        frame.update_frame();
        let mut cold = crate::parse_html(&multiple_source(mode, direction, side));
        LayoutEngine::new().layout(&mut cold, 500.0);
        for id in ["table", "a", "b", "cell"] {
            assert_eq!(node(&frame.doc, id).layout.border_rect, node(&cold, id).layout.border_rect, "{mode}/{direction}/{side}/{id}");
        }
        assert_eq!(node(&frame.doc, "table").layout.box_fragments, node(&cold, "table").layout.box_fragments);
        let styles: Vec<_> = ["table", "a", "b", "cell"].map(|id| node(&frame.doc, id).style.clone()).into();
        frame.engine.layout_no_cascade(&mut frame.doc, 500.0);
        for (id, style) in ["table", "a", "b", "cell"].into_iter().zip(styles) {
            assert!(std::sync::Arc::ptr_eq(&style, &node(&frame.doc, id).style), "{id}: no canonical style mutation");
        }
    }
}
