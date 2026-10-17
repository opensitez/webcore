use super::*;

const BASE: &str = "https://input-priority.test/";

fn fixture() -> (BrowserView, u32, Pixmap) {
    let mut view = BrowserView::new(320.0, 240.0, PageLoadOptions::default());
    view.renderer = Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false),
    );
    view.stream_frame = Some(EngineFrame::empty(320.0, 240.0));
    view.stream_frame.as_mut().unwrap().start_streaming(BASE);
    view.feed_streaming_chunk(BASE,
        "<!doctype html><style>body{margin:0;background:white}input{width:100px;height:24px;outline:none}</style><body><input id=edit value=a><img id=motion width=2 height=2>");
    view.stream_frame.as_mut().unwrap().finish_loading();
    assert!(view.update_streamed_frame_before_paint());
    assert!(view.stream_layout_committed);
    let doc = &mut view.stream_frame.as_mut().unwrap().doc;
    let edit = doc.get_element_by_id("edit").unwrap();
    assert!(doc.set_focus_target(edit, false));
    let node = doc.find_webcore_mut(edit).unwrap();
    node.input_cursor = 1;
    node.input_sel_anchor = 1;
    let mut pixels = Pixmap::new(320, 240).unwrap();
    view.paint_into(&mut pixels, 0, 0, 1.0);
    assert!(view.visible_input_presentation.is_none());
    (view, edit, pixels)
}

fn key(view: &mut BrowserView, character: char) {
    assert!(view.handle_key(HtmlEventType::KeyDown, character as u32, Some(character),
        false, false, false, false));
    assert!(view.visible_input_presentation.is_some());
}

fn queue_html(view: &mut BrowserView) -> usize {
    let before = view.streamed_html_len;
    view.tx.send(BrowserViewLoadResult::HtmlChunk {
        load_id: view.load_id,
        url: BASE.to_string(),
        html: "<p id=late>Background delivery</p>".to_string(),
    }).unwrap();
    before
}

#[test]
fn visible_input_priority_repeated_keys_do_not_extend_deadline() {
    let (mut view, edit, _) = fixture();
    key(&mut view, 'b');
    let first = view.visible_input_presentation.unwrap();
    // Inject a deadline rather than depending on test execution speed.
    let deadline = Instant::now() + Duration::from_secs(60);
    view.visible_input_presentation.as_mut().unwrap().deadline = deadline;
    for character in ['c', 'd', 'e'] {
        key(&mut view, character);
        assert_eq!(view.visible_input_presentation.unwrap().deadline, deadline);
    }
    assert_ne!(view.visible_input_presentation.unwrap().serial, first.serial);
    assert!(view.visible_input_priority_at(deadline - Duration::from_nanos(1)));
    assert!(!view.visible_input_priority_at(deadline));
    assert!(!view.visible_input_priority_at(deadline + Duration::from_nanos(1)));
    assert_eq!(crate::types::input_value(view.active_doc().unwrap().get_node(edit).unwrap()), "abcde");
    assert!(view.visible_input_presentation_token().is_none());
    assert!(!view.acknowledge_visible_input_presentation(first.serial));
    let expired = Instant::now();
    view.visible_input_presentation.as_mut().unwrap().deadline = expired;
    let before = queue_html(&mut view);
    for character in ['f', 'g', 'h'] {
        key(&mut view, character);
        assert_eq!(view.visible_input_presentation.unwrap().deadline, expired);
    }
    view.drive_headless_idle();
    assert!(view.streamed_html_len > before, "continuous keys cannot postpone background delivery");
    assert!(view.visible_input_presentation.is_none());
}

#[test]
fn visible_input_priority_external_headless_bursts_retire_and_resume_delivery() {
    let (mut view, _, mut pixels) = fixture();
    for character in ['b', 'c'] {
        key(&mut view, character);
        let serial = view.visible_input_presentation.unwrap().serial;
        view.visible_input_presentation.as_mut().unwrap().deadline =
            Instant::now() + Duration::from_secs(60);
        view.paint_into(&mut pixels, 0, 0, 1.0);
        assert_eq!(view.visible_input_presentation_token(), Some(serial));
        // Public embedders need not call the native App acknowledgement API.
        view.visible_input_presentation.as_mut().unwrap().deadline = Instant::now();
        let before = queue_html(&mut view);
        view.drive_headless_idle();
        assert!(view.streamed_html_len > before);
        assert!(view.visible_input_presentation.is_none());
        assert!(view.visible_input_presentation_token().is_none());
        assert!(!view.acknowledge_visible_input_presentation(serial));
    }
    key(&mut view, 'd');
    let deadline = view.visible_input_presentation.unwrap().deadline;
    assert!(view.visible_input_priority_at(deadline - Duration::from_nanos(1)));
}

#[test]
fn visible_input_priority_clipped_paint_cannot_ack_and_success_allows_background_turn() {
    let (mut view, _, mut pixels) = fixture();
    key(&mut view, 'b');
    view.visible_input_presentation.as_mut().unwrap().deadline =
        Instant::now() + Duration::from_secs(60);
    let serial = view.visible_input_presentation.unwrap().serial;
    let before = queue_html(&mut view);
    view.drive_headless_idle();
    assert_eq!(view.streamed_html_len, before);
    assert!(view.visible_input_presentation_token().is_none(), "layout is not presentation");
    for (x, y) in [(320, 0), (-1, 0), (1, 0), (0, 240)] {
        view.paint_into(&mut pixels, x, y, 1.0);
        assert!(view.visible_input_presentation_token().is_none(), "destination {x},{y}");
        assert!(!view.acknowledge_visible_input_presentation(serial));
        assert_eq!(view.visible_input_presentation.unwrap().serial, serial);
    }
    view.paint_into(&mut pixels, 0, 0, 1.0);
    assert_eq!(view.visible_input_presentation_token(), Some(serial));
    assert!(!view.acknowledge_visible_input_presentation(serial.wrapping_add(1)));
    assert!(view.acknowledge_visible_input_presentation(serial));
    assert!(!view.acknowledge_visible_input_presentation(serial));
    // Even another immediate key must permit the owed background turn.
    key(&mut view, 'c');
    assert!(!view.visible_input_priority_at(Instant::now()));
    view.drive_headless_idle();
    assert!(view.streamed_html_len > before);
    assert!(!view.input_background_turn_due);
}

#[test]
fn visible_input_priority_defers_optional_gif_then_catches_up() {
    let (mut view, edit, mut pixels) = fixture();
    let doc = &mut view.stream_frame.as_mut().unwrap().doc;
    let id = doc.get_element_by_id("motion").unwrap();
    let frames: Vec<_> = [[220, 20, 40, 255], [30, 80, 230, 255]].into_iter()
        .map(|color| crate::html::AnimatedImageFrame {
            pixels: Arc::new(color.repeat(4)), duration_ms: 60_000,
        }).collect();
    let first = frames[0].pixels.clone();
    let second = frames[1].pixels.clone();
    let node = doc.find_webcore_mut(id).unwrap();
    node.image_data = Some(first.clone());
    node.image_width = 2;
    node.image_height = 2;
    node.image_data_width = 2;
    node.image_data_height = 2;
    node.animated_image = Some(crate::html::AnimatedImage {
        intrinsic_width: 2, intrinsic_height: 2, width: 2, height: 2,
        frames, source_bytes: None, fully_decoded: true, pending_decode: None,
    });
    view.renderer.invalidate_display_list();
    view.paint_into(&mut pixels, 0, 0, 1.0);
    view.stream_frame.as_mut().unwrap().doc.find_webcore_mut(id).unwrap()
        .animated_image_last_tick = Some(Instant::now() - Duration::from_secs(61));
    key(&mut view, 'b');
    view.visible_input_presentation.as_mut().unwrap().deadline =
        Instant::now() + Duration::from_secs(60);
    view.last_stream_frame_update = None;
    view.drive_headless_idle();
    view.paint_into(&mut pixels, 0, 0, 1.0);
    let doc = view.active_doc().unwrap();
    assert_eq!(crate::types::input_value(doc.get_node(edit).unwrap()), "ab");
    assert_eq!(doc.get_node(id).unwrap().image_data.as_ref().unwrap().as_ref(), first.as_ref());
    drop(doc);
    let token = view.visible_input_presentation_token().expect("current control presentation");
    assert!(view.acknowledge_visible_input_presentation(token));
    view.last_stream_frame_update = None;
    view.drive_headless_idle();
    assert_eq!(view.active_doc().unwrap().get_node(id).unwrap().image_data.as_ref().unwrap().as_ref(), second.as_ref());
}
