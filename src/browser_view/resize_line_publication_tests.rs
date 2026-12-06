use super::*;

const HTML: &str = "<!doctype html><style>html{scrollbar-width:none}\
    body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}\
    p{margin:0;padding:8px;color:#172938}#tail{height:1200px}</style><body><p id=paragraph>\
    Published paragraphs retain their original line breaks while a new viewport is measured. \
    Ordinary words provide enough text to wrap across several visible lines. \
    The next sentence adds more neutral content with stable font metrics and spacing. \
    A pending background result must not turn this paragraph into one long unwrapped line. \
    Scrolling still presents the previously committed text until the new geometry is admitted. \
    Once the result arrives the paragraph uses the new width and matches a fresh layout.\
    </p><div id=tail></div></body>";

fn settled(width: u32, scale: u32) -> (Box<BrowserView>, Pixmap) {
    let mut view = Box::new(BrowserView::new(width as f32, 200.0, PageLoadOptions::default()));
    view.renderer = Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
    let base = "https://resize-lines.test/";
    view.stream_frame = Some(EngineFrame::empty(width as f32, 200.0));
    view.stream_frame.as_mut().unwrap().start_streaming(base);
    view.feed_streaming_chunk(base, HTML);
    view.update_streamed_frame_before_paint();
    let mut pixels = Pixmap::new(width * scale, 200 * scale).unwrap();
    view.paint_into(&mut pixels, 0, 0, scale as f32);
    view.handle_mouse_move(20.0, 30.0);
    view.update_streamed_frame_before_paint();
    view.paint_into(&mut pixels, 0, 0, scale as f32);
    assert!(view.stream_layout_committed && !view.stream_content_uncommitted());
    assert!(!view.geometry_preparation_pending());
    (view, pixels)
}

#[derive(Debug, PartialEq)]
struct PublishedLines {
    boxes: [crate::types::Rect; 4],
    baseline: u32,
    lines: Vec<(usize, usize, [u32; 8], Option<[u32; 2]>, Vec<u32>)>,
    run_metrics: Vec<(usize, usize, Vec<usize>, Option<[u32; 5]>)>,
}

fn published_lines(view: &BrowserView) -> PublishedLines {
    let frame = view.stream_frame.as_ref().unwrap();
    let id = frame.doc.get_element_by_id("paragraph").unwrap();
    let layout = &frame.doc.get_node(id).unwrap().layout;
    PublishedLines {
        boxes: [layout.content_rect, layout.padding_rect, layout.border_rect, layout.margin_rect],
        baseline: layout.baseline.to_bits(),
        lines: layout.line_cache.iter().map(|line| (
            line.text_start, line.text_length,
            [line.x, line.y, line.width, line.height, line.ascent, line.descent,
                line.extra_space_per_word, line.text_x_offset].map(f32::to_bits),
            line.strut.map(|strut| [strut.ascent.to_bits(), strut.height.to_bits()]),
            line.char_x.iter().map(|value| value.to_bits()).collect(),
        )).collect(),
        run_metrics: layout.inline_runs.iter().map(|run| (
            run.text_offset, run.length, run.path.clone(), run.metrics.map(|metrics|
                [metrics.font_size, metrics.ascent, metrics.line_height, metrics.letter_spacing,
                    metrics.word_spacing].map(f32::to_bits)),
        )).collect(),
    }
}

fn assert_pixels(actual: &Pixmap, expected: &Pixmap, width: u32, context: &str) {
    assert_eq!(actual.height(), expected.height());
    assert!(width <= actual.width() && width <= expected.width());
    for y in 0..actual.height() {
        for x in 0..width {
            let a = actual.pixel(x, y).unwrap();
            let b = expected.pixel(x, y).unwrap();
            assert_eq!(a, b, "{context}: first differing pixel ({x},{y})");
        }
    }
}

#[test]
fn browser_view_prepared_resize_keeps_published_paragraph_lines_and_pixels_dpr_1_2() {
    for scale in [1, 2] {
        let (mut view, mut old_pixels) = settled(320, scale);
        // Independent old-width scroll pixels, captured before starting any job.
        assert!(view.scroll_to(0.0, 20.0));
        view.paint_into(&mut old_pixels, 0, 0, scale as f32);
        let old_scroll_pixels = old_pixels.clone();
        assert!(view.scroll_to(0.0, 0.0));
        view.paint_into(&mut old_pixels, 0, 0, scale as f32);
        let old_lines = published_lines(&view);
        assert!(old_lines.lines.len() >= 3, "fixture must genuinely wrap");
        let frame = view.stream_frame.as_ref().unwrap();
        let generation = frame.doc.layout_generation;
        let serial = frame.doc.scroll_action_serial.get(&0).copied().unwrap_or(0);

        view.set_background_geometry_preparation(true);
        let (wake_tx, wake_rx) = mpsc::channel();
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = wakes.clone();
        view.stream_frame.as_mut().unwrap().set_resource_wake(Some(Arc::new(move || {
            observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _ = wake_tx.send(());
        })));
        let (_, paths) = crate::layout::resize_provenance_counts::measure(|| view.resize(400.0, 200.0));
        assert_eq!(paths, [0, 0, 1], "must launch the actual prepared-resize path");
        assert!(view.geometry_preparation_pending() && view.stream_layout_committed);
        assert!(!view.stream_content_uncommitted());
        assert_eq!(published_lines(&view), old_lines,
            "resize dirtiness must retain published lines before any worker poll");

        // A cached old command list could hide empty line_cache/raw-text fallback.
        // Force recording from the live pending tree under real wheel priority.
        view.renderer.invalidate_display_list();
        view.invalidate_backing();
        assert!(view.renderer.display_list_dirty_for_test());
        assert!(view.handle_wheel(0.0, 20.0));
        assert!(view.scroll_priority_frame && view.scroll_presentation_pending());
        assert!(view.drive_idle_for_test());
        let mut pixels = Pixmap::new(400 * scale, 200 * scale).unwrap();
        view.paint_into(&mut pixels, 0, 0, scale as f32);
        assert!(!view.scroll_priority_frame && !view.scroll_presentation_pending());
        assert!(view.geometry_preparation_pending(), "scroll paint must not collect the resize result");
        assert!(!view.renderer.display_list_dirty_for_test(), "fresh pending-tree recording must execute");
        assert_eq!(published_lines(&view), old_lines);
        let frame = view.stream_frame.as_ref().unwrap();
        assert_eq!(frame.doc.layout_generation, generation);
        assert_eq!(frame.engine.layout_call_count(), 0, "pending paint must not repair geometry synchronously");
        assert_eq!(frame.doc.scroll_y, 20.0);
        assert_eq!(frame.doc.scroll_action_serial.get(&0), Some(&(serial + 1)));
        assert_pixels(&pixels, &old_scroll_pixels, 320 * scale, "pending old wrapping");
        for y in 0..pixels.height() {
            for x in 320 * scale..pixels.width() {
                assert_eq!(pixels.pixel(x, y).unwrap(), tiny_skia::Color::WHITE.premultiply().to_color_u8(),
                    "pending paragraph must not spill unwrapped text into newly exposed width ({x},{y})");
            }
        }

        wake_rx.recv_timeout(Duration::from_secs(5)).expect("prepared resize did not finish");
        let deadline = Instant::now() + Duration::from_secs(5);
        while view.geometry_preparation_pending() {
            assert!(Instant::now() < deadline, "resize result was not admitted");
            view.last_stream_frame_update = Some(Instant::now() - Duration::from_secs(1));
            view.drive_idle_for_test();
            if view.geometry_preparation_pending() { std::thread::sleep(Duration::from_millis(1)); }
        }
        assert_eq!(view.stream_frame.as_ref().unwrap().doc.layout_generation, generation + 1);
        assert_eq!(view.stream_frame.as_ref().unwrap().engine.layout_call_count(), 0);
        assert_eq!(wakes.load(std::sync::atomic::Ordering::SeqCst), 1, "no replacement worker");
        view.paint_into(&mut pixels, 0, 0, scale as f32);
        let (mut cold, mut cold_pixels) = settled(400, scale);
        assert!(cold.scroll_to(0.0, 20.0));
        cold.paint_into(&mut cold_pixels, 0, 0, scale as f32);
        let final_lines = published_lines(&view);
        assert!(final_lines.lines.len() < old_lines.lines.len(), "new viewport must actually change wrapping");
        assert_eq!(final_lines, published_lines(&cold), "cold target-width geometry/metrics oracle");
        assert_pixels(&pixels, &cold_pixels, pixels.width(), "cold target-width RGBA oracle");
    }
}
