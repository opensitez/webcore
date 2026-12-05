use webcore::browser::BrowserDocument;
use webcore::dom::HtmlEventType;
use webcore::{BrowserView, PageLoadOptions};

#[test]
fn anonymous_label_selection_paints_without_relayout() {
    let handle = BrowserDocument::new(webcore::parse_html(
        "<style>body{margin:0}label,input{display:block}</style><label id=l>UTF-16 length limit<input value=ab></label>",
    ));
    let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
    view.attach_document(handle.clone());
    let mut pixels = tiny_skia::Pixmap::new(400, 240).unwrap();
    view.paint_into(&mut pixels, 0, 0, 1.0);
    let id = handle.read().get_element_by_id("l").unwrap();
    let line = handle
        .read()
        .get_node(id)
        .unwrap()
        .children
        .iter()
        .find(|child| !child.layout.line_cache.is_empty())
        .unwrap()
        .layout
        .line_cache[0]
        .clone();
    let first = (line.x + 1.0, line.y + line.height / 2.0);
    let last = (line.x + line.width - 1.0, first.1);
    // Commit label activation/focus before measuring selection-only repaint.
    view.handle_mouse_button(HtmlEventType::MouseDown, first.0, first.1, 0);
    view.handle_mouse_button(HtmlEventType::MouseUp, first.0, first.1, 0);
    view.handle_mouse_move(first.0, first.1);
    view.paint_into(&mut pixels, 0, 0, 1.0);
    let generation = handle.read().layout_generation;
    let selected_pixels = |pixels: &tiny_skia::Pixmap| {
        let mut count = 0;
        for y in line.y.max(0.0) as u32..(line.y + line.height).min(240.0) as u32 {
            for x in line.x.max(0.0) as u32..(line.x + line.width).min(400.0) as u32 {
                let at = ((y * pixels.width() + x) * 4) as usize;
                let p = &pixels.data()[at..at + 4];
                if p[2] > p[0].saturating_add(40) && p[1] > p[0] {
                    count += 1;
                }
            }
        }
        count
    };
    let before = selected_pixels(&pixels);
    view.handle_mouse_button(HtmlEventType::MouseDown, first.0, first.1, 0);
    view.handle_mouse_move(last.0, last.1);
    view.handle_mouse_button(HtmlEventType::MouseUp, last.0, last.1, 0);
    view.paint_into(&mut pixels, 0, 0, 1.0);
    assert_eq!(handle.read().editor.caret_box, Some(id));
    assert!(handle.read().editor.has_selection());
    assert!(selected_pixels(&pixels) > before + 20);
    assert_eq!(handle.read().layout_generation, generation);
}

#[test]
fn readonly_document_can_extend_selection_without_becoming_editable() {
    let mut doc = webcore::parse_html("<p id=p>abcd</p>");
    let id = doc.get_element_by_id("p").unwrap();
    doc.editor.set_caret_from_hit(id, 1, false);
    assert!(doc.editor.handle_key_event_with_modifiers(
        &mut doc.root,
        HtmlEventType::KeyDown,
        39,
        None,
        false,
        true
    ));
    assert_eq!((doc.editor.sel_start, doc.editor.sel_end), (1, 2));
    assert!(!doc.editor.handle_key_event_with_modifiers(
        &mut doc.root,
        HtmlEventType::KeyDown,
        0,
        Some('x'),
        false,
        false
    ));
    assert_eq!(
        webcore::layout::inline_layout::collect_flat_text(doc.get_node(id).unwrap()),
        "abcd"
    );
}

#[test]
fn readonly_textarea_drag_retains_anchor_through_release() {
    for direction in ["ltr", "rtl"] {
        for scale in [1.0, 2.0] {
            let handle = BrowserDocument::new(webcore::parse_html(&format!(
                "<textarea id=t readonly style='direction:{direction};width:240px;height:100px'>abcdefgh\nabcdefgh</textarea>"
            )));
            let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
            view.attach_document(handle.clone());
            let mut pixels =
                tiny_skia::Pixmap::new((400.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
            view.paint_into(&mut pixels, 0, 0, scale);
            let id = handle.read().get_element_by_id("t").unwrap();
            let rect = handle.read().get_node(id).unwrap().layout.content_rect;
            let x = if direction == "rtl" {
                rect.x + rect.w - 5.0
            } else {
                rect.x + 5.0
            };
            view.handle_mouse_button(HtmlEventType::MouseDown, x, rect.y + 5.0, 0);
            let anchor = handle.read().get_node(id).unwrap().input_sel_anchor;
            view.handle_mouse_move(x, rect.y + 30.0);
            let cursor = handle.read().get_node(id).unwrap().input_cursor;
            assert_ne!(cursor, anchor, "{direction} at {scale}x");
            view.handle_mouse_button(HtmlEventType::MouseUp, x, rect.y + 30.0, 0);
            let doc = handle.read();
            let input = doc.get_node(id).unwrap();
            assert_eq!(
                (input.input_cursor, input.input_sel_anchor),
                (cursor, anchor)
            );
            assert_eq!(webcore::types::input_value(input), "abcdefgh\nabcdefgh");
        }
    }
}

#[test]
fn editable_arrow_does_not_dirty_or_relink_document_arena() {
    let mut doc = webcore::parse_html("<div id=e contenteditable>text</div><p>unchanged</p>");
    let id = doc.get_element_by_id("e").unwrap();
    doc.focused_box = id;
    doc.editor.set_caret_from_hit(id, 0, false);
    let root = webcore::dom::arena::NodeId(doc.root.node_id);
    doc.arena.get_mut(root).dirty = webcore::dom::arena::DirtyFlags::NONE;
    let children: Vec<_> = doc.arena.children(root).collect();
    assert!(doc.process_key_event(HtmlEventType::KeyDown, 39, None, false, false, false, false));
    assert!(doc.arena.get(root).dirty.is_empty());
    assert_eq!(doc.arena.children(root).collect::<Vec<_>>(), children);
    assert_eq!(doc.editor.caret_local, 1);
}

#[test]
fn editable_horizontal_navigation_extends_by_complete_graphemes() {
    let value = "a\u{65}\u{301}\u{1f469}\u{200d}\u{1f4bb}z";
    let mut doc = webcore::parse_html(&format!("<div id=e contenteditable>{value}</div>"));
    let id = doc.get_element_by_id("e").unwrap();
    doc.focused_box = id;
    doc.editor.set_caret_from_hit(id, 0, false);
    for expected in [1, 4, 15, 16] {
        doc.process_key_event(HtmlEventType::KeyDown, 39, None, false, true, false, false);
        assert_eq!(doc.editor.caret_local, expected);
        assert_eq!((doc.editor.sel_start, doc.editor.sel_end), (0, expected));
    }
    doc.process_key_event(HtmlEventType::KeyDown, 37, None, false, false, false, false);
    assert_eq!(doc.editor.caret_local, 0);
    assert!(!doc.editor.has_selection());
}

#[test]
fn native_horizontal_navigation_keeps_grapheme_clusters_intact() {
    for tag in ["input", "textarea"] {
        let value = "a\u{65}\u{301}\u{1f469}\u{200d}\u{1f4bb}z";
        let markup = if tag == "input" {
            format!("<input id=t value='{value}'>")
        } else {
            format!("<textarea id=t>{value}</textarea>")
        };
        let mut doc = webcore::parse_html(&markup);
        let id = doc.get_element_by_id("t").unwrap();
        doc.focused_box = id;
        for expected in [1, 3, 6, 7] {
            doc.process_key_event(HtmlEventType::KeyDown, 39, None, false, false, false, false);
            assert_eq!(doc.get_node(id).unwrap().input_cursor, expected, "{tag}");
        }
        for expected in [6, 3, 1, 0] {
            doc.process_key_event(HtmlEventType::KeyDown, 37, None, false, true, false, false);
            let input = doc.get_node(id).unwrap();
            assert_eq!(input.input_cursor, expected, "{tag}");
            assert_eq!(input.input_sel_anchor, 7);
        }
    }
}

#[test]
fn readonly_typing_preserves_native_selection_and_value() {
    let mut doc = webcore::parse_html("<textarea id=t readonly>abcd</textarea>");
    let id = doc.get_element_by_id("t").unwrap();
    doc.focused_box = id;
    {
        let input = doc.get_box_by_id_mut(id).unwrap();
        input.input_cursor = 3;
        input.input_sel_anchor = 1;
    }
    for (key, ch) in [(0, Some('x')), (8, None), (46, None), (13, None)] {
        doc.process_key_event(HtmlEventType::KeyDown, key, ch, false, false, false, false);
        let input = doc.get_node(id).unwrap();
        assert_eq!((input.input_cursor, input.input_sel_anchor), (3, 1));
        assert_eq!(webcore::input_value(input), "abcd");
    }
}

#[test]
fn maxlength_integer_grammar_and_applicable_input_states() {
    for (markup, expected) in [
        ("<input id=t maxlength='  +1 trailing'>", "x"),
        ("<input id=t maxlength=-1>", "xy"),
        ("<input id=t type=number maxlength=0>", "12"),
        ("<input id=t type=TEXT maxlength=0>", ""),
    ] {
        let mut doc = webcore::parse_html(markup);
        let id = doc.get_element_by_id("t").unwrap();
        doc.focused_box = id;
        for ch in if markup.contains("number") {
            "12"
        } else {
            "xy"
        }
        .chars()
        {
            doc.process_key_event(
                HtmlEventType::KeyDown,
                0,
                Some(ch),
                false,
                false,
                false,
                false,
            );
        }
        assert_eq!(
            webcore::input_value(doc.get_node(id).unwrap()),
            expected,
            "{markup}"
        );
    }
}

#[test]
fn maxlength_uses_utf16_and_replacement_commits_selection_deletion() {
    for markup in [
        "<input id=t maxlength=2 value=ab>",
        "<textarea id=t maxlength=2>ab</textarea>",
    ] {
        let mut doc = webcore::parse_html(markup);
        let id = doc.get_element_by_id("t").unwrap();
        doc.focused_box = id;
        {
            let input = doc.get_box_by_id_mut(id).unwrap();
            input.input_cursor = 2;
            input.input_sel_anchor = 1;
            input.input_sel_direction = webcore::types::SelectionDirection::Forward;
        }
        doc.process_key_event(
            HtmlEventType::KeyDown,
            0,
            Some('\u{1f642}'),
            false,
            false,
            false,
            false,
        );
        let input = doc.get_node(id).unwrap();
        assert_eq!(webcore::input_value(input), "a");
        assert_eq!((input.input_cursor, input.input_sel_anchor), (1, 1));
        doc.process_key_event(
            HtmlEventType::KeyDown,
            65,
            Some('a'),
            true,
            false,
            false,
            false,
        );
        doc.process_key_event(
            HtmlEventType::KeyDown,
            0,
            Some('\u{1f642}'),
            false,
            false,
            false,
            false,
        );
        assert_eq!(webcore::input_value(doc.get_node(id).unwrap()), "\u{1f642}");
        doc.process_key_event(
            HtmlEventType::KeyDown,
            0,
            Some('x'),
            false,
            false,
            false,
            false,
        );
        assert_eq!(webcore::input_value(doc.get_node(id).unwrap()), "\u{1f642}");
    }
}

#[test]
fn native_button_press_paints_ua_feedback_and_preserves_author_override() {
    for authored in [false, true] {
        let style = if authored {
            "background:#abcdef;border:1px solid #222"
        } else {
            ""
        };
        let handle = BrowserDocument::new(webcore::parse_html(&format!(
            "<body style='margin:0'><button id=b style='{style}'>Press</button><input id=i type=button value=Input></body>"
        )));
        let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
        view.attach_document(handle.clone());
        let mut pixels = tiny_skia::Pixmap::new(400, 240).unwrap();
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let id = handle.read().get_element_by_id("b").unwrap();
        let input = handle.read().get_element_by_id("i").unwrap();
        assert_eq!(
            handle.read().get_node(input).unwrap().style.box_.vertical_align,
            webcore::types::VerticalAlign::Baseline
        );
        let rect = handle.read().get_node(id).unwrap().layout.border_rect;
        let at = (((rect.y + 3.0) as u32 * pixels.width() + (rect.x + 3.0) as u32) * 4) as usize;
        let before = pixels.data()[at..at + 4].to_vec();
        view.handle_mouse_button(
            HtmlEventType::MouseDown,
            rect.x + rect.w / 2.0,
            rect.y + rect.h / 2.0,
            0,
        );
        view.paint_into(&mut pixels, 0, 0, 1.0);
        let pressed = pixels.data()[at..at + 4].to_vec();
        if authored {
            assert_eq!(
                pressed, before,
                "author background must beat UA active background"
            );
        } else {
            assert_ne!(pressed, before, "UA button must paint its pressed state");
        }
        view.handle_mouse_button(
            HtmlEventType::MouseUp,
            rect.x + rect.w / 2.0,
            rect.y + rect.h / 2.0,
            0,
        );
        view.paint_into(&mut pixels, 0, 0, 1.0);
        assert_eq!(
            &pixels.data()[at..at + 4],
            before.as_slice(),
            "release restores unpressed paint"
        );
    }
}

#[test]
fn textarea_vertical_navigation_preserves_visual_column_and_shift_anchor() {
    for scale in [1.0, 2.0] {
        let handle = BrowserDocument::new(webcore::parse_html(
            "<body style='margin:0'><textarea id=t readonly style='width:240px;height:30px;font:20px/30px monospace'>abcdefgh\nx\nabcdefgh</textarea></body>",
        ));
        let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
        view.attach_document(handle.clone());
        let mut pixels =
            tiny_skia::Pixmap::new((400.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
        view.paint_into(&mut pixels, 0, 0, scale);
        let id = handle.read().get_element_by_id("t").unwrap();
        {
            let mut doc = handle.write();
            doc.focused_box = id;
            let node = doc.get_box_by_id_mut(id).unwrap();
            node.input_cursor = 7;
            node.input_sel_anchor = 7;
        }
        let generation = handle.read().layout_generation;
        for (key, expected) in [(40, 10), (40, 18), (38, 10), (38, 7)] {
            assert!(view.handle_key(HtmlEventType::KeyDown, key, None, false, true, false, false));
            let doc = handle.read();
            let node = doc.get_node(id).unwrap();
            assert_eq!(node.input_cursor, expected, "preferred column at {scale}x");
            assert_eq!(node.input_sel_anchor, 7);
            assert_eq!(doc.layout_generation, generation);
        }
        assert!(view.handle_key(HtmlEventType::KeyDown, 40, None, false, false, false, false));
        // The caret is revealed by the frame that presents the keystroke.
        view.paint_into(&mut pixels, 0, 0, scale);
        let doc = handle.read();
        let node = doc.get_node(id).unwrap();
        assert_eq!((node.input_cursor, node.input_sel_anchor), (10, 10));
        assert!(node.layout.scroll_top > 0.0);
        assert_eq!(webcore::input_value(node), "abcdefgh\nx\nabcdefgh");
    }
}

#[test]
fn textarea_vertical_navigation_uses_pixels_not_character_columns() {
    let handle = BrowserDocument::new(webcore::parse_html(
        "<textarea id=t style='width:300px;font:20px/30px sans-serif'>iiiiiiii\nWWWWWWWW</textarea>",
    ));
    let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
    view.attach_document(handle.clone());
    let id = handle.read().get_element_by_id("t").unwrap();
    {
        let mut doc = handle.write();
        doc.focused_box = id;
        let node = doc.get_box_by_id_mut(id).unwrap();
        node.input_cursor = 7;
        node.input_sel_anchor = 7;
    }
    assert!(view.handle_key(HtmlEventType::KeyDown, 40, None, false, false, false, false));
    let next = handle.read().get_node(id).unwrap().input_cursor;
    assert!(
        (10..15).contains(&next),
        "narrow characters should land near the beginning of the wide line: {next}"
    );
    assert!(view.handle_key(HtmlEventType::KeyDown, 38, None, false, false, false, false));
    assert_eq!(handle.read().get_node(id).unwrap().input_cursor, 7);
}

#[test]
fn textarea_vertical_navigation_respects_prevent_default() {
    let handle = BrowserDocument::new(webcore::parse_html("<textarea id=t>abc\ndef</textarea>"));
    let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
    view.attach_document(handle.clone());
    let id = handle.read().get_element_by_id("t").unwrap();
    {
        let mut doc = handle.write();
        doc.focused_box = id;
        doc.add_event_listener(
            id,
            "keydown",
            Box::new(|event, _| event.prevent_default()),
            webcore::dom::events::ListenerOptions::capture(false),
        );
    }
    view.handle_key(HtmlEventType::KeyDown, 40, None, false, false, false, false);
    assert_eq!(handle.read().get_node(id).unwrap().input_cursor, 0);
}

#[test]
fn repeated_listbox_clicks_update_selection_before_one_frame_layout() {
    let handle = BrowserDocument::new(webcore::parse_html(
        "<body style='margin:0'><select id=s multiple size=4><option>A</option><option>B</option><option>C</option><option>D</option></select></body>",
    ));
    let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
    view.attach_document(handle.clone());
    let id = handle.read().get_element_by_id("s").unwrap();
    let rect = handle.read().get_node(id).unwrap().layout.content_rect;
    let initial = webcore::ComputedStyle::INITIAL_FONT_SIZE_PX;
    let row_height = webcore::html::forms::list_box_row_height(
        handle
            .read()
            .get_node(id)
            .unwrap()
            .style
            .font_size_px(initial, initial),
    );
    let generation = handle.read().layout_generation;
    for index in [0, 3, 1, 2, 0] {
        let y = rect.y + webcore::html::forms::LIST_BOX_PADDING + row_height * (index as f32 + 0.5);
        for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
            view.handle_mouse_button(kind, rect.x + 5.0, y, 0);
        }
        let doc = handle.read();
        let options = webcore::html::forms::list_of_options(doc.get_node(id).unwrap());
        assert_eq!(
            options.iter().position(|option| option.selectedness),
            Some(index)
        );
        assert_eq!(
            options.iter().filter(|option| option.selectedness).count(),
            1
        );
        assert_eq!(
            doc.layout_generation, generation,
            "input handlers must not run layout"
        );
    }
    let mut pixels = tiny_skia::Pixmap::new(400, 240).unwrap();
    view.paint_into(&mut pixels, 0, 0, 1.0);
    assert!(handle.read().layout_generation > generation);
    assert!(!handle.read().style_dirty);
}

#[test]
fn single_line_keyboard_reveals_caret_without_page_scroll_or_relayout() {
    for scale in [1.0, 2.0] {
        let handle = BrowserDocument::new(webcore::parse_html(
            "<body style='margin:0'><input id=t value='abcdefghijklmnopqrstuvwxyz' style='width:80px;font:20px/24px monospace'></body>",
        ));
        let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
        view.attach_document(handle.clone());
        let mut pixels =
            tiny_skia::Pixmap::new((400.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
        view.paint_into(&mut pixels, 0, 0, scale);
        let id = handle.read().get_element_by_id("t").unwrap();
        handle.write().focused_box = id;
        let generation = handle.read().layout_generation;
        assert!(view.handle_key(HtmlEventType::KeyDown, 35, None, false, false, false, false));
        // The caret is revealed by the frame that presents the keystroke.
        view.paint_into(&mut pixels, 0, 0, scale);
        {
            let doc = handle.read();
            assert!(doc.get_node(id).unwrap().layout.scroll_left > 0.0);
            assert_eq!((doc.scroll_x, doc.scroll_y), (0.0, 0.0));
        }
        assert_eq!(handle.read().layout_generation, generation);
        assert!(view.handle_key(HtmlEventType::KeyDown, 36, None, false, false, false, false));
        view.paint_into(&mut pixels, 0, 0, scale);
        assert_eq!(handle.read().get_node(id).unwrap().layout.scroll_left, 0.0);
        assert_eq!(handle.read().layout_generation, generation);
    }
}

#[test]
fn focused_native_scroll_refreshes_retained_value_without_layout() {
    let handle = BrowserDocument::new(webcore::parse_html(
        "<body style='margin:0'><textarea id=t style='width:180px;height:24px;font:20px/24px monospace'>MMMMMM\niiii</textarea></body>",
    ));
    let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
    view.attach_document(handle.clone());
    let id = handle.read().get_element_by_id("t").unwrap();
    handle.write().focused_box = id;
    let mut pixels = tiny_skia::Pixmap::new(400, 240).unwrap();
    view.paint_into(&mut pixels, 0, 0, 1.0);
    let generation = handle.read().layout_generation;
    let rect = handle.read().get_node(id).unwrap().layout.content_rect;
    // Exclude caret and scrollbar overlays: only retained value glyphs count.
    let value_pixels = |pixels: &tiny_skia::Pixmap| {
        let mut result = Vec::new();
        for y in (rect.y as u32 + 4)..(rect.y as u32 + 20) {
            for x in (rect.x as u32 + 8)..(rect.x as u32 + 60) {
                let at = ((y * pixels.width() + x) * 4) as usize;
                result.extend_from_slice(&pixels.data()[at..at + 4]);
            }
        }
        result
    };
    let before = value_pixels(&pixels);
    handle
        .write()
        .get_box_by_id_mut(id)
        .unwrap()
        .layout
        .scroll_top = 24.0;
    view.paint_into(&mut pixels, 0, 0, 1.0);
    assert!(
        value_pixels(&pixels) != before,
        "retained text must reflect inner scroll"
    );
    assert_eq!(handle.read().layout_generation, generation);
}

#[test]
fn multiple_listbox_modifier_navigation_preserves_selection_until_space() {
    let mut doc = webcore::parse_html(
        "<select id=s multiple size=4><option selected>A</option><option disabled>B</option><option>C</option><option>D</option></select>",
    );
    let id = doc.get_element_by_id("s").unwrap();
    doc.focused_box = id;
    let selected = |doc: &webcore::Document| {
        doc.query_selector_all("#s option:checked")
            .into_iter()
            .map(|id| doc.text_content(id))
            .collect::<Vec<_>>()
    };
    for meta in [false, true] {
        doc.process_key_event(HtmlEventType::KeyDown, 36, None, false, false, false, false);
        doc.process_key_event(HtmlEventType::KeyDown, 40, None, !meta, false, false, meta);
        assert_eq!(selected(&doc), vec!["A"]);
        doc.process_key_event(HtmlEventType::KeyDown, 32, None, !meta, false, false, meta);
        assert_eq!(selected(&doc), vec!["A", "C"]);
        doc.process_key_event(HtmlEventType::KeyDown, 32, None, !meta, false, false, meta);
        assert_eq!(selected(&doc), vec!["A"]);
    }
}

#[test]
fn multiple_listbox_keyboard_keeps_initial_reverse_range_anchor() {
    let mut doc = webcore::parse_html(
        "<select id=s multiple size=4><option>A</option><option>B</option><option>C</option><option selected>D</option></select>",
    );
    let id = doc.get_element_by_id("s").unwrap();
    doc.focused_box = id;
    for expected in [vec!["C", "D"], vec!["B", "C", "D"]] {
        doc.process_key_event(HtmlEventType::KeyDown, 38, None, false, true, false, false);
        let selected: Vec<_> = doc
            .query_selector_all("#s option:checked")
            .into_iter()
            .map(|id| doc.text_content(id))
            .collect();
        assert_eq!(selected, expected);
    }
}

#[test]
fn multiple_listbox_keyboard_extends_shrinks_and_reveals_enabled_rows() {
    let handle = BrowserDocument::new(webcore::parse_html(
        "<select id=s multiple size=2><option>A</option><option disabled>B</option><option>C</option><option>D</option><option>E</option></select>",
    ));
    let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
    view.attach_document(handle.clone());
    let mut pixels = tiny_skia::Pixmap::new(400, 240).unwrap();
    view.paint_into(&mut pixels, 0, 0, 1.0);
    let id = handle.read().get_element_by_id("s").unwrap();
    handle.write().focused_box = id;
    let selected = || {
        let doc = handle.read();
        doc.query_selector_all("#s option:checked")
            .into_iter()
            .map(|id| doc.get_node(id).unwrap().text_content())
            .collect::<Vec<_>>()
    };
    for (code, shift, expected) in [
        (40, false, vec!["A"]),
        (40, true, vec!["A", "C"]),
        (40, true, vec!["A", "C", "D"]),
        (38, true, vec!["A", "C"]),
        (35, false, vec!["E"]),
    ] {
        view.handle_key(
            HtmlEventType::KeyDown,
            code,
            None,
            false,
            shift,
            false,
            false,
        );
        assert_eq!(selected(), expected, "key={code}, shift={shift}");
    }
    assert!(handle.read().get_node(id).unwrap().layout.scroll_top > 0.0);
    assert_eq!(handle.read().scroll_y, 0.0);
    view.handle_key(
        HtmlEventType::KeyDown,
        65,
        Some('a'),
        false,
        false,
        false,
        true,
    );
    assert_eq!(
        selected(),
        vec!["A", "C", "D", "E"],
        "Command+A selects enabled options"
    );
    view.handle_key(HtmlEventType::KeyDown, 36, None, false, false, false, false);
    assert_eq!(selected(), vec!["A"]);
    assert_eq!(handle.read().get_node(id).unwrap().layout.scroll_top, 0.0);
}

#[test]
fn inspector_key_modifiers_extend_native_selection() {
    let handle = BrowserDocument::new(webcore::parse_html("<input id=t value=abcd>"));
    let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
    view.attach_document(handle.clone());
    let mut pixels = tiny_skia::Pixmap::new(400, 240).unwrap();
    view.paint_into(&mut pixels, 0, 0, 1.0);
    let id = handle.read().get_element_by_id("t").unwrap();
    {
        let mut doc = handle.write();
        doc.focused_box = id;
        let node = doc.get_box_by_id_mut(id).unwrap();
        node.input_sel_anchor = 4;
        node.input_cursor = 4;
    }
    let response =
        webcore::inspection::command(&mut view, r#"{"cmd":"key","key":"ArrowLeft","shift":true}"#);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&response).unwrap()["ok"],
        true
    );
    let doc = handle.read();
    let node = doc.get_node(id).unwrap();
    assert_eq!((node.input_sel_anchor, node.input_cursor), (4, 3));
}

#[test]
fn inspector_selector_click_uses_scrolled_viewport() {
    let handle = BrowserDocument::new(webcore::parse_html(
        "<body style='margin:0'><div style='height:300px'></div><input id=t value=abcd><div style='height:500px'></div></body>",
    ));
    let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
    view.attach_document(handle.clone());
    let mut pixels = tiny_skia::Pixmap::new(400, 240).unwrap();
    view.paint_into(&mut pixels, 0, 0, 1.0);
    handle.write().scroll_y = 250.0;
    view.paint_into(&mut pixels, 0, 0, 1.0);
    let id = handle.read().get_element_by_id("t").unwrap();
    let response = webcore::inspection::command(&mut view, r##"{"cmd":"click","selector":"#t"}"##);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&response).unwrap()["ok"],
        true
    );
    let doc = handle.read();
    assert_eq!(
        doc.focused_box,
        id,
        "response={response}, scroll={}, content={:?}, client={:?}",
        doc.scroll_y,
        doc.get_node(id).unwrap().layout.content_rect,
        doc.get_bounding_client_rect(id)
    );
}

#[test]
fn selection_repaints_retained_control_without_relayout() {
    let handle = BrowserDocument::new(webcore::parse_html(
        "<style>input::selection{background:#00ff00;color:red}</style><input id=t value=abcd>",
    ));
    let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
    view.attach_document(handle.clone());
    let id = handle.read().get_element_by_id("t").unwrap();
    handle.write().focused_box = id;
    let mut pixels = tiny_skia::Pixmap::new(400, 240).unwrap();
    view.paint_into(&mut pixels, 0, 0, 1.0);
    let generation = handle.read().layout_generation;
    let green = |pixels: &tiny_skia::Pixmap| {
        pixels
            .data()
            .chunks_exact(4)
            .filter(|px| *px == [0, 255, 0, 255])
            .count()
    };
    assert_eq!(green(&pixels), 0);
    assert!(view.handle_key(
        HtmlEventType::KeyDown,
        65,
        Some('a'),
        true,
        false,
        false,
        false
    ));
    view.paint_into(&mut pixels, 0, 0, 1.0);
    assert!(
        green(&pixels) > 0,
        "selection must update retained control paint"
    );
    assert_eq!(handle.read().layout_generation, generation);
    assert!(view.handle_key(HtmlEventType::KeyDown, 39, None, false, false, false, false));
    view.paint_into(&mut pixels, 0, 0, 1.0);
    assert_eq!(
        green(&pixels),
        0,
        "collapsed selection must erase highlight"
    );
    assert_eq!(handle.read().layout_generation, generation);
}

#[test]
fn edited_table_reflows_after_enter_and_selection_replacement() {
    let mut renderer = webcore::Renderer::new();
    let mut doc = renderer.load_html(
        "<div contenteditable=true><table style='width:200px'><tr id=row><td id=cell>One</td><td>Two</td></tr></table><p id=after>After</p></div>",
        400.0,
    );
    let cell_id = doc.get_element_by_id("cell").unwrap();
    let row_id = doc.get_element_by_id("row").unwrap();
    let before = doc.get_node(row_id).unwrap().layout.border_rect.h;
    let line = doc.get_node(cell_id).unwrap().layout.line_cache[0].clone();
    doc.editor.handle_mouse_event(
        &doc.root,
        HtmlEventType::MouseDown,
        (line.x + 2.0, line.y + line.height / 2.0),
        0,
    );
    for _ in 0..6 {
        assert!(doc.process_key_event(
            HtmlEventType::KeyDown,
            13,
            None,
            false,
            false,
            false,
            false
        ));
    }
    renderer.layout_engine().layout_no_cascade(&mut doc, 400.0);
    assert!(doc.get_node(row_id).unwrap().layout.border_rect.h > before);
    let cell = doc.get_node(cell_id).unwrap();
    for line in &cell.layout.line_cache {
        assert!(line.y + line.height <= cell.layout.padding_rect.bottom() + 1.0);
    }
    doc.editor.sel_start = 0;
    doc.editor.sel_end = 2;
    assert!(doc.process_key_event(
        HtmlEventType::KeyDown,
        'X' as u32,
        Some('X'),
        false,
        false,
        false,
        false
    ));
    renderer.layout_engine().layout_no_cascade(&mut doc, 400.0);
    let cell = doc.get_node(cell_id).unwrap();
    assert!(doc.get_node(row_id).unwrap().layout.border_rect.h >= cell.layout.border_rect.h);
}

#[test]
fn edited_auto_table_updates_intrinsic_column_width() {
    let mut renderer = webcore::Renderer::new();
    let mut doc = renderer.load_html(
        "<div contenteditable=true><table id=table><tr><td id=cell>One</td><td>Two</td></tr></table></div>",
        900.0,
    );
    let cell_id = doc.get_element_by_id("cell").unwrap();
    let table_id = doc.get_element_by_id("table").unwrap();
    let before = doc.get_node(table_id).unwrap().layout.border_rect.w;
    let line = doc.get_node(cell_id).unwrap().layout.line_cache[0].clone();
    doc.editor.handle_mouse_event(
        &doc.root,
        HtmlEventType::MouseDown,
        (line.x + 1.0, line.y + line.height / 2.0),
        0,
    );
    for ch in "WideUnbreakableEditedContent".chars() {
        assert!(doc.process_key_event(
            HtmlEventType::KeyDown,
            ch as u32,
            Some(ch),
            false,
            false,
            false,
            false
        ));
    }
    renderer.layout_engine().layout_no_cascade(&mut doc, 900.0);
    let table = doc.get_node(table_id).unwrap();
    let cell = doc.get_node(cell_id).unwrap();
    assert!(table.layout.border_rect.w > before);
    for line in &cell.layout.line_cache {
        assert!(line.x + line.width <= cell.layout.content_rect.right() + 1.0);
    }
}

#[test]
fn empty_editable_enter_retains_line_start_state() {
    let mut renderer = webcore::Renderer::new();
    let mut doc = renderer.load_html("<div id=e contenteditable=true></div>", 400.0);
    doc.editor.caret_box = doc.get_element_by_id("e");
    doc.editor.insert_br(&mut doc.root);
    assert!(doc.editor.caret_at_line_start);
}

#[test]
fn rtl_editable_click_roundtrips_shaped_boundaries() {
    let mut renderer = webcore::Renderer::new();
    let doc = renderer.load_html("<div id=e contenteditable=true dir=rtl style='width:250px;font:20px/30px sans-serif'>مرحبا بالعالم</div>", 400.0);
    let node = doc.get_node(doc.get_element_by_id("e").unwrap()).unwrap();
    let line = &node.layout.line_cache[0];
    assert!(!line.char_x.is_empty());
    let text = webcore::layout::inline_layout::collect_flat_text(node);
    for offset in [0, text.len()] {
        let x =
            webcore::layout::hit_test::get_caret_x(&text, &node.layout.inline_runs, line, offset);
        assert_eq!(
            webcore::layout::hit_test::get_offset_from_x(&text, &node.layout.inline_runs, line, x),
            offset
        );
    }
}

#[test]
fn textarea_enter_scrolls_to_caret_and_shift_click_keeps_anchor() {
    let handle = BrowserDocument::new(webcore::parse_html(
        "<body style='margin:0'><textarea id=t style='width:250px;height:60px;font:20px/30px sans-serif'>abc\ndef</textarea></body>",
    ));
    let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
    view.attach_document(handle.clone());
    let mut pixels = tiny_skia::Pixmap::new(800, 480).unwrap();
    view.paint_into(&mut pixels, 0, 0, 2.0);
    let id = handle.read().get_element_by_id("t").unwrap();
    let rect = handle.read().get_node(id).unwrap().layout.content_rect;
    for (y, shift) in [(rect.y + 15.0, false), (rect.y + 45.0, true)] {
        for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
            view.handle_mouse_button_with_modifiers(
                kind,
                rect.x + 1.0,
                y,
                0,
                false,
                shift,
                false,
                false,
            );
        }
    }
    {
        let doc = handle.read();
        let node = doc.get_node(id).unwrap();
        assert_eq!((node.input_sel_anchor, node.input_cursor), (0, 4));
    }
    for _ in 0..6 {
        assert!(view.handle_key(HtmlEventType::KeyDown, 13, None, false, false, false, false));
    }
    // The caret is revealed by the frame that presents the keystrokes.
    view.paint_into(&mut pixels, 0, 0, 2.0);
    let doc = handle.read();
    assert!(doc.get_node(id).unwrap().layout.scroll_top > 0.0);
    assert_eq!(doc.scroll_y, 0.0);
}

#[test]
fn keyboard_selection_and_enter_replace_selected_text() {
    let handle = BrowserDocument::new(webcore::parse_html(
        "<textarea id=t maxlength=7>abc\ndef</textarea>",
    ));
    let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
    view.attach_document(handle.clone());
    let id = handle.read().get_element_by_id("t").unwrap();
    {
        let mut doc = handle.write();
        doc.focused_box = id;
        let node = doc.get_box_by_id_mut(id).unwrap();
        node.input_cursor = 7;
        node.input_sel_anchor = 7;
    }
    for _ in 0..3 {
        assert!(view.handle_key(HtmlEventType::KeyDown, 37, None, false, true, false, false));
    }
    {
        let doc = handle.read();
        let node = doc.get_node(id).unwrap();
        assert_eq!((node.input_sel_anchor, node.input_cursor), (7, 4));
    }
    assert!(view.handle_key(HtmlEventType::KeyDown, 13, None, false, false, false, false));
    let doc = handle.read();
    let node = doc.get_node(id).unwrap();
    assert_eq!(node.value_state.as_deref(), Some("abc\n\n"));
    assert_eq!((node.input_sel_anchor, node.input_cursor), (5, 5));
}

#[test]
fn pointer_caret_uses_multiline_and_rtl_shaping() {
    for scale in [1.0, 2.0] {
        let handle = BrowserDocument::new(webcore::parse_html(
            "<body style='margin:0'><textarea id=t style='display:block;width:250px;height:100px;font:20px/30px sans-serif'>abc\ndef</textarea><input id=r dir=rtl value='مرحبا بالعالم' style='display:block;width:250px;height:40px;font:20px/30px sans-serif'></body>",
        ));
        let mut view = BrowserView::new(400.0, 240.0, PageLoadOptions::default());
        view.attach_document(handle.clone());
        let mut pixels =
            tiny_skia::Pixmap::new((400.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
        view.paint_into(&mut pixels, 0, 0, scale);
        for (name, expected) in [("t", 4), ("r", 0)] {
            let id = handle.read().get_element_by_id(name).unwrap();
            let rect = handle.read().get_node(id).unwrap().layout.content_rect;
            let point = if name == "t" {
                (rect.x + 1.0, rect.y + 45.0)
            } else {
                (rect.right() - 1.0, rect.y + rect.h / 2.0)
            };
            for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                view.handle_mouse_button(kind, point.0, point.1, 0);
                assert_eq!(
                    handle.read().get_node(id).unwrap().input_cursor,
                    expected,
                    "caret must be positioned on {kind:?}, not delayed until release"
                );
            }
            assert_eq!(
                handle.read().get_node(id).unwrap().input_cursor,
                expected,
                "{name} at {scale}x"
            );
        }
    }
}
