use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

struct ReleaseWorker(Option<mpsc::Sender<()>>);

impl Drop for ReleaseWorker {
    fn drop(&mut self) {
        if let Some(sender) = self.0.take() {
            let _ = sender.send(());
        }
    }
}

fn assert_pixels(pixels: &Pixmap, expected: [u8; 4]) {
    for (index, pixel) in pixels.data().chunks_exact(4).enumerate() {
        assert_eq!(pixel, expected, "pixel ({}, {})", index % pixels.width() as usize,
            index / pixels.width() as usize);
    }
}

#[test]
fn canvas_publication_body_and_css_ready_together_precedes_paused_geometry() {
    let mut view = BrowserView::new(100.0, 50.0, PageLoadOptions::default());
    view.renderer = Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false),
    );
    view.set_background_geometry_preparation(true);
    view.navigation_paint_started = Some(Instant::now());
    view.feed_streaming_chunk("https://example.test/",
        "<!doctype html><html><head><style>html{background:white;width:100px;height:260px}\
         body{margin:0;width:100px;height:260px}\
         #first{display:block;width:100px;height:60px;background:blue}\
         #tail{height:200px;overflow:hidden}</style></head>\
         <body><div id=first></div><div id=tail></div></body></html>");
    assert!(view.stream_paint_ready);
    assert_eq!(view.stream_canvas_color, None, "no preceding head-only publication");
    let frame = view.stream_frame.as_mut().unwrap();
    let image = frame.doc.get_element_by_id("first").unwrap();
    let node = frame.doc.find_webcore_mut(image).unwrap();
    node.bg_image_width = 1;
    node.bg_image_height = 1;
    node.bg_image_data = Some(Arc::new(vec![0, 0, 255, 255]));
    let (css_tx, css_rx) = mpsc::channel();
    frame.set_resource_wake(Some(Arc::new(move || { let _ = css_tx.send(()); })));
    view.update_streamed_frame_before_paint();
    css_rx.recv_timeout(Duration::from_secs(5)).expect("initial cascade completion");

    // Pause the geometry worker at its visible handoff, not for an estimated
    // duration. The drop guard also releases it if an assertion fails.
    let (announced, announcement) = mpsc::channel();
    let (resume, resumed) = mpsc::channel();
    let release = ReleaseWorker(Some(resume));
    let resumed = Mutex::new(resumed);
    let once = AtomicBool::new(false);
    view.stream_frame.as_mut().unwrap().set_resource_wake(Some(Arc::new(move || {
        if !once.swap(true, Ordering::AcqRel) {
            let _ = announced.send(());
            let _ = resumed.lock().unwrap().recv();
        }
    })));
    assert!(view.update_streamed_frame_before_paint(), "canvas publication must request redraw");
    announcement.recv_timeout(Duration::from_secs(5)).expect("visible geometry handoff");
    assert_eq!(view.stream_canvas_color, Some(crate::Color::WHITE));
    assert!(!view.stream_layout_committed);
    assert!(view.geometry_preparation_pending());
    let generation = view.stream_frame.as_ref().unwrap().doc.layout_generation;
    let layout_calls = view.stream_frame.as_ref().unwrap().engine.layout_call_count();
    view.update_streamed_frame_before_paint();
    assert!(view.stream_frame.as_ref().unwrap().visible_geometry_checkpoint().is_some(),
        "the fixture must pause at a visible checkpoint, not at completed geometry: {}",
        crate::layout::preparation::tests::checkpoint_admission_trace(
            &view.stream_frame.as_ref().unwrap().doc.root));

    // Invalidate only checkpoint paint, not geometry. The old blue pixels
    // must never be replayed; the canonical canvas remains available.
    view.stream_frame.as_mut().unwrap().doc.find_webcore_mut(image).unwrap()
        .bg_image_data = Some(Arc::new(vec![255, 0, 0, 255]));
    view.update_streamed_frame_before_paint();
    assert_eq!(view.stream_frame.as_ref().unwrap().doc.layout_generation, generation,
        "pixel replacement must not consume completed geometry during the checkpoint pause");
    assert!(!view.stream_layout_committed);
    let mut pixels = Pixmap::new(100, 50).unwrap();
    view.paint_into(&mut pixels, 0, 0, 1.0);
    assert_eq!(view.stream_frame.as_ref().unwrap().doc.layout_generation, generation,
        "paint must still be checkpoint/canvas-only while the geometry worker is paused");
    assert!(!view.stream_layout_committed);
    assert_pixels(&pixels, [255, 255, 255, 255]);
    assert!(view.checkpoint_paint.is_none());
    assert!(view.navigation_paint_started.is_some(), "canvas alone is not content paint");
    assert!(!view.stream_layout_committed);
    assert!(view.geometry_preparation_pending());
    assert_eq!(view.stream_frame.as_ref().unwrap().doc.layout_generation, generation);
    assert_eq!(view.stream_frame.as_ref().unwrap().engine.layout_call_count(), layout_calls);
    drop(release);
}

#[test]
fn canvas_publication_known_transparent_head_uses_correct_canvas_base() {
    for embedded in [false, true] {
        let mut view = BrowserView::new(100.0, 50.0, PageLoadOptions::default());
        view.embedded_depth = usize::from(embedded);
        view.feed_streaming_chunk("https://example.test/", "<!doctype html><html><head>");
        assert!(!view.stream_paint_ready);
        assert!(view.update_streamed_frame_before_paint(), "known transparent canvas is a publication");
        assert_eq!(view.stream_canvas_color, Some(crate::Color::TRANSPARENT));
        assert!(!view.stream_layout_committed);
        let generation = view.stream_frame.as_ref().unwrap().doc.layout_generation;
        let mut pixels = Pixmap::new(100, 50).unwrap();
        pixels.fill(tiny_skia::Color::from_rgba8(0, 255, 0, 255));
        view.paint_into(&mut pixels, 0, 0, 1.0);
        assert_pixels(&pixels, if embedded { [0, 0, 0, 0] } else { [255, 255, 255, 255] });
        assert_eq!(view.stream_frame.as_ref().unwrap().doc.layout_generation, generation);
        assert!(!view.stream_paint_ready && !view.stream_layout_committed);
        assert!(!view.update_streamed_frame_before_paint(), "unchanged canvas must not keep requesting redraw");
    }
}

#[test]
fn canvas_publication_actually_unknown_canvas_keeps_dark_placeholder() {
    let mut view = BrowserView::new(100.0, 50.0, PageLoadOptions::default());
    view.stream_frame = Some(EngineFrame::new_preparsed_streaming(
        100.0, 50.0, "https://example.test/",
    ));
    view.navigation_paint_started = Some(Instant::now());
    assert_eq!(view.stream_canvas_color, None);
    let mut pixels = Pixmap::new(100, 50).unwrap();
    view.paint_into(&mut pixels, 0, 0, 1.0);
    assert_pixels(&pixels, [26, 26, 29, 255]);
    assert!(view.navigation_paint_started.is_some());
    assert_eq!(view.stream_frame.as_ref().unwrap().doc.layout_generation, 0);
    assert!(!view.stream_layout_committed);
}
