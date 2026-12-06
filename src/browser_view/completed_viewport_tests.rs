use super::*;

#[test]
fn streamed_nested_flex_delayed_image_metadata_matches_initially_loaded_geometry() {
    const TRANSPORT_TIMEOUT: Duration = Duration::from_secs(30);

    struct ImageResponse {
        url: String,
        release: std::sync::mpsc::Sender<()>,
        requested: std::sync::mpsc::Receiver<()>,
        completed: std::sync::mpsc::Receiver<Result<(), String>>,
        terminal: Arc<Mutex<Option<Result<(), String>>>>,
        stage: Arc<Mutex<&'static str>>,
        stopped: Arc<std::sync::atomic::AtomicBool>,
        worker: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for ImageResponse {
        fn drop(&mut self) {
            self.stopped.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = self.release.send(());
            if let Some(worker) = self.worker.take() { worker.join().unwrap(); }
        }
    }

    fn image_response(svg: bool) -> ImageResponse {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/mark", listener.local_addr().unwrap());
        let (release, ready) = std::sync::mpsc::channel();
        let (request_tx, requested) = std::sync::mpsc::channel();
        let (complete_tx, completed) = std::sync::mpsc::channel();
        let terminal = Arc::new(Mutex::new(None));
        let worker_terminal = terminal.clone();
        let stage = Arc::new(Mutex::new("accepting"));
        let worker_stage = stage.clone();
        let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_stopped = stopped.clone();
        let worker = std::thread::spawn(move || {
            let result = (|| -> Result<(), String> {
                let (mut stream, peer) = loop {
                    if worker_stopped.load(std::sync::atomic::Ordering::SeqCst) { return Ok(()); }
                    match listener.accept() {
                        Ok(connection) => break connection,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        Err(error) => return Err(format!("accept: {error}")),
                    }
                };
                *worker_stage.lock().unwrap() = "reading request";
                stream.set_nonblocking(false).map_err(|e| e.to_string())?;
                stream.set_read_timeout(Some(TRANSPORT_TIMEOUT)).map_err(|e| e.to_string())?;
                stream.set_write_timeout(Some(TRANSPORT_TIMEOUT)).map_err(|e| e.to_string())?;
                // Consume complete GET headers before closing the connection;
                // a single read can leave unread bytes and cause a TCP reset.
                let mut request = Vec::new();
                let mut chunk = [0; 4096];
                let read_failure = |reason: String, request: &[u8]| format!(
                    "{reason}; peer={peer} received_bytes={} prefix={:?}",
                    request.len(), String::from_utf8_lossy(&request[..request.len().min(256)]));
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    let count = stream.read(&mut chunk)
                        .map_err(|e| read_failure(format!("read request: {e}; kind={:?}", e.kind()), &request))?;
                    if count == 0 {
                        return Err(read_failure("EOF before request headers".into(), &request));
                    }
                    request.extend_from_slice(&chunk[..count]);
                    if request.len() > 65536 {
                        return Err(read_failure("oversized request headers".into(), &request));
                    }
                }
                *worker_stage.lock().unwrap() = "waiting for release";
                let _ = request_tx.send(());
                ready.recv().map_err(|e| format!("release: {e}"))?;
                *worker_stage.lock().unwrap() = "writing response";
                let (mime, bytes) = if svg {
                    ("image/svg+xml", svg_markup().as_bytes().to_vec())
                } else {
                    let mut pixels = Pixmap::new(240, 50).unwrap();
                    pixels.fill(tiny_skia::Color::from_rgba8(255, 0, 0, 255));
                    ("image/png", pixels.encode_png().map_err(|e| e.to_string())?)
                };
                let header = format!("HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len());
                stream.write_all(header.as_bytes()).and_then(|_| stream.write_all(&bytes))
                    .and_then(|_| stream.flush()).map_err(|e| format!("write response: {e}"))?;
                stream.shutdown(std::net::Shutdown::Write).map_err(|e| format!("close response: {e}"))?;
                drop(stream);
                *worker_stage.lock().unwrap() = "response closed";
                Ok(())
            })();
            *worker_terminal.lock().unwrap() = Some(result.clone());
            let _ = complete_tx.send(result);
        });
        ImageResponse { url, release, requested, completed, terminal, stage, stopped, worker: Some(worker) }
    }

    fn svg_markup() -> &'static str {
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 240 49.64'><rect width='240' height='49.64' fill='red'/></svg>"
    }

    fn make_view(eager: bool, svg: bool) -> (Box<BrowserView>, u32, ImageResponse) {
        let response = image_response(svg);
        let mut view = Box::new(BrowserView::new(320.0, 160.0, PageLoadOptions::default()));
        view.renderer = Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        view.stream_frame = Some(EngineFrame::empty(320.0, 160.0));
        let base = "https://delayed-flex-metadata.test/";
        view.stream_frame.as_mut().unwrap().start_streaming(base);
        view.feed_streaming_chunk(base, &format!(
            "<!doctype html><style>\
             html,body{{margin:0;width:100%}}body{{position:relative;overflow-x:hidden;background:white}}\
             #row{{display:flex;height:32px}}#mark{{width:fit-content;overflow:hidden;position:relative}}\
             #mark,#mark picture{{display:flex;align-items:center;height:32px}}\
             #mark picture{{width:auto}}#mark img{{display:block;width:auto;height:32px;max-height:32px;max-width:150px;object-fit:contain}}\
             #content{{margin:0;height:16px;background:#19b969}}\
             </style><body><header id=row><a id=mark><picture id=picture>\
             <img id=image alt=Mark src='{}' width=50 height=240></picture></a></header><main id=content></main></body>", response.url));
        let frame = view.stream_frame.as_mut().unwrap();
        frame.finish_loading();
        let id = frame.doc.get_element_by_id("image").unwrap();
        if eager {
            // Initialize the same authored source before installing eager
            // pixels; later discovery must not discard them as a new source.
            let image = frame.doc.find_webcore_mut(id).unwrap();
            crate::html::resolve_img_source_for_device_pixel_ratio(image, base, 320.0, 160.0, 1.0);
            crate::html::set_decoded_image_on_node(image, decoded_image(svg));
            response.release.send(()).unwrap();
        }
        (view, id, response)
    }

    fn decoded_image(svg: bool) -> crate::html::DecodedImage {
        if svg {
            crate::html::DecodedImage::Svg(
                svg_markup().into(),
                240.0, 49.64,
            )
        } else {
            crate::html::DecodedImage::Raster(Arc::new(vec![255, 0, 0, 255].repeat(240 * 50)), 240, 50)
        }
    }

    fn geometry(view: &BrowserView) -> Vec<crate::types::Rect> {
        let doc = view.document().unwrap();
        ["row", "mark", "picture", "image", "content"].iter().map(|name|
            doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap().layout.border_rect)
            .collect()
    }

    fn failure_state(view: &BrowserView, id: u32, response: &ImageResponse) -> String {
        let doc = view.document().unwrap();
        let image = doc.get_node(id).unwrap();
        format!("stage={} transport={:?} generation={} pending_images={} in_flight={} dimensions={}x{} raster={} svg={} failed={} source={} style_dirty={} layout_dirty={} errors={:?}",
            *response.stage.lock().unwrap(), *response.terminal.lock().unwrap(),
            doc.layout_generation, doc.pending_images.is_some(),
            doc.images_in_flight.load(std::sync::atomic::Ordering::SeqCst), image.image_width, image.image_height,
            image.image_data.is_some(), image.svg_document.is_some(), image.image_load_failed,
            image.resolved_src, doc.style_dirty, doc.has_dirty_layout(), doc.image_load_errors)
    }

    for svg in [false, true] {
        let (mut delayed, id, response) = make_view(false, svg);
        assert_eq!(delayed.document().unwrap().get_node(id).unwrap().resolved_src, response.url,
            "picture fallback must be selected before the first geometry pass: svg={svg}");
        assert_eq!(delayed.document().unwrap().layout_generation, 0);
        assert!(delayed.update_streamed_frame_before_paint());
        assert_eq!(delayed.document().unwrap().get_node(id).unwrap().resolved_src, response.url,
            "the first frame update must discover the authored image source: svg={svg}");
        assert!(delayed.stream_paint_ready && delayed.stream_layout_committed,
            "pending image metadata must not withhold the initial body: svg={svg} paint_ready={} committed={} frame={} transport={}",
            delayed.stream_paint_ready, delayed.stream_layout_committed,
            delayed.stream_frame.as_ref().unwrap().page_reuse_idle_diagnostic(),
            failure_state(&delayed, id, &response));
        let generation = delayed.document().unwrap().layout_generation;
        assert!(generation > 0);
        assert!(!delayed.document().unwrap().has_dirty_layout(),
            "source discovery must not redirty completed geometry: svg={svg}");
        assert_eq!((delayed.document().unwrap().get_node(id).unwrap().image_width,
            delayed.document().unwrap().get_node(id).unwrap().image_height), (0, 0));
        let before = geometry(&delayed);
        assert!(before[3].w > 0.0 && before[3].h > 0.0,
            "markup dimensions must reserve initial image geometry: {before:?}");
        let mut initial_pixels = Pixmap::new(320, 160).unwrap();
        delayed.paint_into(&mut initial_pixels, 0, 0, 1.0);
        let marker = initial_pixels.pixel(8, 40).unwrap();
        assert_eq!((marker.red(), marker.green(), marker.blue(), marker.alpha()), (25, 185, 105, 255),
            "initial content must paint before image completion: svg={svg}");
        assert!(delayed.document().unwrap().pending_images.is_some());
        // Admission may queue behind another test's resource workers. Keep
        // driving the owner until the held server acknowledges request start.
        let requested_by = Instant::now() + TRANSPORT_TIMEOUT;
        loop {
            match response.requested.try_recv() {
                Ok(()) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) =>
                    panic!("image request disconnected: svg={svg}; {}", failure_state(&delayed, id, &response)),
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
            assert!(Instant::now() < requested_by,
                "image request not received: svg={svg}; {}", failure_state(&delayed, id, &response));
            delayed.last_stream_frame_update = Some(Instant::now() - Duration::from_secs(1));
            delayed.drive_headless_idle();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(delayed.document().unwrap().images_in_flight.load(std::sync::atomic::Ordering::SeqCst) > 0);
        response.release.send(()).unwrap();
        let transport = response.completed.recv_timeout(TRANSPORT_TIMEOUT).unwrap_or_else(|error|
            panic!("image response not completed: svg={svg} {error}; {}", failure_state(&delayed, id, &response)));
        assert!(transport.is_ok(), "image transport failed: svg={svg} {transport:?}; {}",
            failure_state(&delayed, id, &response));
        let mut publication_requested = false;
        let mut updates = 0;
        while {
            let doc = delayed.document().unwrap();
            let image = doc.get_node(id).unwrap();
            doc.layout_generation == generation || doc.pending_images.is_some()
                || (image.image_data.is_none() && image.svg_document.is_none())
        } {
            // Bound owner work, not elapsed time including unrelated tests'
            // scheduling pauses. The server has already acknowledged EOF.
            assert!(updates < 2000, "image completion must commit geometry: svg={svg}; {}",
                failure_state(&delayed, id, &response));
            updates += 1;
            delayed.last_stream_frame_update = Some(Instant::now() - Duration::from_secs(1));
            publication_requested |= delayed.drive_headless_idle();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(publication_requested, "image completion must request publication: svg={svg}");
        assert!(delayed.document().unwrap().layout_generation > generation,
            "changed intrinsic ratio must commit new geometry: svg={svg}");
        assert_eq!(delayed.document().unwrap().get_node(id).unwrap().resolved_src, response.url);
        assert_eq!((delayed.document().unwrap().get_node(id).unwrap().image_width,
            delayed.document().unwrap().get_node(id).unwrap().image_height), (240, 50),
            "the authored response must supply decoded metadata: svg={svg}");
        let after = geometry(&delayed);
        assert!((after[3].w - 150.0).abs() < 0.1 && (after[3].h - 32.0).abs() < 0.1,
            "decoded ratio must respect the CSS image cap: svg={svg} before={before:?} after={after:?}");
        for index in [1, 2] {
            assert!((after[index].w - after[3].w).abs() < 0.1,
                "enclosing flex width must not retain the reversed markup ratio or uncapped natural width: svg={svg} before={before:?} after={after:?}");
        }
        assert!(crate::types::Document::scroll_height(&delayed.document().unwrap().root) <= 160.1,
            "metadata arrival must not manufacture a tall document: svg={svg} after={after:?}");

        let (mut eager, eager_id, _eager_response) = make_view(true, svg);
        assert!(eager.update_streamed_frame_before_paint());
        assert!(eager.stream_paint_ready && eager.stream_layout_committed);
        assert_eq!(eager.document().unwrap().get_node(eager_id).unwrap().resolved_src, _eager_response.url);
        assert!(eager.document().unwrap().get_node(eager_id).unwrap().image_width > 0);
        let expected = geometry(&eager);
        for (actual, expected) in after.iter().zip(&expected) {
            for (a, e) in [(actual.x, expected.x), (actual.y, expected.y),
                (actual.w, expected.w), (actual.h, expected.h)] {
                assert!((a - e).abs() < 0.1,
                    "delayed and initial metadata must converge: svg={svg} delayed={after:?} eager={expected:?}");
            }
        }
        let mut actual_pixels = Pixmap::new(320, 160).unwrap();
        let mut expected_pixels = Pixmap::new(320, 160).unwrap();
        delayed.paint_into(&mut actual_pixels, 0, 0, 1.0);
        eager.paint_into(&mut expected_pixels, 0, 0, 1.0);
        assert_pixels(&actual_pixels, &expected_pixels);
        assert_ne!(actual_pixels.data(), initial_pixels.data(),
            "new geometry/pixels must replace the initial publication: svg={svg}");
    }
}

fn fixture(scale: f32) -> Box<BrowserView> {
    fixture_with_extra(scale, "")
}

fn fixture_with_extra(scale: f32, extra: &str) -> Box<BrowserView> {
    // FontCacheScope authenticates the database address. Capture only after
    // placing the view at the same stable address used by subsequent paints.
    let mut view = Box::new(BrowserView::new(96.0, 64.0, PageLoadOptions::default()));
    view.renderer = Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    view.stream_frame = Some(EngineFrame::empty(96.0, 64.0));
    let base = "https://completed-viewport.test/";
    view.stream_frame.as_mut().unwrap().start_streaming(base);
    view.feed_streaming_chunk(base,
        &format!("<!doctype html><style>body{{margin:0;background:white}}#content{{width:60px;height:22px;background:#19b969;color:#102030;border:2px solid red}}#fixed{{position:fixed;right:2px;top:2px;width:5px;height:5px;background:blue}}</style><body><div id=content>Text</div><div id=fixed></div>{extra}"));
    view.stream_frame.as_mut().unwrap().finish_loading();
    view.stream_frame.as_mut().unwrap().set_device_pixel_ratio(scale);
    assert!(view.update_streamed_frame_before_paint());
    assert!(view.stream_layout_committed);
    if !extra.is_empty() {
        // Inline srcdoc delivery is owner-local. Exercise real discovery and
        // load completion rather than seeding child readiness/visibility.
        for _ in 0..8 { view.update_embedded_views(); }
        view.update_streamed_frame_before_paint();
        assert!(!view.embedded_work_deferred);
        assert!(view.embedded_views.values().all(|child| !child.load_event_pending));
    }
    let mut target = target(scale);
    view.paint_into(&mut target, 3, 4, scale);
    assert!(view.completed_viewport_paint.is_some(),
        "completed private offset paint must establish reuse proof");
    view
}

#[test]
fn readiness_image_presence_idle_decisions_four_walks_to_two_exact() {
    // A live image anywhere opens the presence gate, so the walks run.
    let _live = crate::images::LiveAnimatedImage::default();
    let view = fixture(1.0);
    let frame = view.stream_frame.as_ref().unwrap();
    crate::Document::take_animated_presence_visits_for_test();
    frame.doc.has_visible_animated_images(frame.doc.scroll_y, view.height);
    let one = crate::Document::take_animated_presence_visits_for_test();
    assert!(one > 0);
    let deadline = view.next_frame_deadline;
    let actual = (frame.needs_idle_update(), view.stream_idle_state());
    let actual_visits = crate::Document::take_animated_presence_visits_for_test();
    let expected = crate::frame::with_readiness_image_reuse_disabled_for_test(||
        (frame.needs_idle_update(), view.stream_idle_state()));
    let expected_visits = crate::Document::take_animated_presence_visits_for_test();
    assert_eq!(actual, expected);
    assert_eq!(actual, (false, (false, false)));
    assert_eq!(actual_visits, one * 2);
    assert_eq!(expected_visits, one * 4);
    assert_eq!(view.next_frame_deadline, deadline);
    let stamp = view.completed_viewport_stamp(1.0).unwrap();
    let current = view.completed_viewport_current(stamp, CompletedViewportSource::Backing);
    let actual_visits = crate::Document::take_animated_presence_visits_for_test();
    let old = crate::frame::with_readiness_image_reuse_disabled_for_test(||
        view.completed_viewport_current(stamp, CompletedViewportSource::Backing));
    assert!(current == old && current == view.completed_viewport_paint);
    assert_eq!(actual_visits, one);
    assert_eq!(crate::Document::take_animated_presence_visits_for_test(), one * 2);
}

fn assert_reusable(view: &BrowserView, scale: f32) {
    let previous = view.completed_viewport_paint.expect("completed paint proof");
    assert!(view.completed_viewport_owner_ready(), "owner readiness changed");
    let stamp = view.completed_viewport_stamp(scale).expect("current owner stamp");
    assert!(stamp == previous.stamp, "geometry/load/input stamp changed");
    assert_eq!(view.completed_viewport_fonts(), previous.fonts,
        "font resource signature or database/environment scope changed");
    let frame = view.stream_frame.as_ref().unwrap();
    assert!(!frame.doc.style_dirty && !frame.doc.native_state_dirty && !frame.doc.hover_changed,
        "document style/native/hover work pending");
    assert!(view.renderer.completed_viewport_reusable(&frame.doc, scale, view.width, view.height),
        "renderer rejected its completed viewport");
    assert!(!frame.needs_idle_update(), "Frame has pending work");
    assert!(view.completed_viewport_current(stamp, previous.source) == Some(previous), "completed proof mismatch");
}

const HIDDEN_FRAME: &str = "<iframe id=child style='position:absolute;left:10px;top:30px;width:24px;height:18px;border:0;visibility:hidden' srcdoc='&lt;body id=inside style=background:red&gt;Hidden'></iframe>";
const VISIBLE_FRAME: &str = "<iframe id=child style='position:absolute;left:10px;top:30px;width:24px;height:18px;border:0' srcdoc='&lt;body id=inside style=margin:0;background:red&gt;&lt;div style=height:18px&gt;&lt;/div&gt;'></iframe>";
const VISIBLE_FOCUS_FRAME: &str = "<iframe id=child style='position:absolute;left:10px;top:30px;width:24px;height:18px;border:0' srcdoc='&lt;body id=inside style=margin:0;background:red&gt;&lt;div id=focus tabindex=0 style=height:18px&gt;&lt;/div&gt;'></iframe>";

#[test]
fn completed_viewport_reuse_visible_child_ack_recovers_missing_publication_once() {
    for scale in [1.0, 2.0] {
        let mut view = fixture_with_extra(scale, VISIBLE_FRAME);
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        let child_paints = view.embedded_views[&id].view.completed_viewport_renderer_paints;
        view.embedded_views.get_mut(&id).unwrap().view.request_visible_input_presentation();
        let mut actual = target(scale);
        view.paint_into(&mut actual, 3, 4, scale);
        assert_eq!(view.embedded_views[&id].view.completed_viewport_renderer_paints, child_paints + 1);
        assert!(view.embedded_views[&id].published_paint.is_none());
        assert!(!view.embedded_views[&id].dirty);
        let previous_pixels = view.document().unwrap().get_node(id).unwrap().image_data.clone().unwrap();
        for _ in 0..3 {
            view.paint_into(&mut actual, 3, 4, scale);
            assert!(view.embedded_views[&id].published_paint.is_none());
            assert_eq!(view.embedded_views[&id].view.completed_viewport_renderer_paints, child_paints + 1,
                "pending input cannot force an uncertified repaint loop");
            assert_pixels(&actual, &cold_pixels(&view, scale, 3, 4));
        }
        let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
        let token = child.visible_input_presentation_token().expect("actual completed child presentation");
        assert!(child.acknowledge_visible_input_presentation(token));
        assert!(child.visible_input_presentation.is_none());
        assert!(view.embedded_views[&id].published_paint.is_none());
        assert!(!view.embedded_views[&id].dirty, "ack must not seed child paint dirtiness");
        view.paint_into(&mut actual, 3, 4, scale);
        assert_eq!(view.embedded_views[&id].view.completed_viewport_renderer_paints, child_paints + 2);
        assert!(view.embedded_views[&id].published_paint.is_some_and(|proof|
            proof.source == CompletedViewportSource::Direct));
        assert!(!Arc::ptr_eq(&previous_pixels,
            view.document().unwrap().get_node(id).unwrap().image_data.as_ref().unwrap()));
        assert_pixels(&actual, &cold_pixels(&view, scale, 3, 4));
        assert_reusable(&view, scale);
        let parent_paints = view.completed_viewport_renderer_paints;
        view.paint_into(&mut actual, 3, 4, scale);
        assert_eq!(view.completed_viewport_reuses, 1);
        assert_eq!(view.completed_viewport_renderer_paints, parent_paints);
        assert_eq!(view.embedded_views[&id].view.completed_viewport_renderer_paints, child_paints + 2);
    }
}

#[test]
fn completed_viewport_reuse_visible_child_blur_recovers_without_focused_repaint_loop() {
    let mut view = fixture_with_extra(1.0, VISIBLE_FOCUS_FRAME);
    let id = view.document().unwrap().get_element_by_id("child").unwrap();
    let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
    {
        let mut doc = child.document_mut().unwrap();
        let focus = doc.get_element_by_id("focus").unwrap();
        assert!(doc.set_focus_target(focus, false));
    }
    child.queue_interaction_layout();
    child.update_streamed_frame_before_paint();
    let mut actual = target(1.0);
    view.paint_into(&mut actual, 3, 4, 1.0);
    assert!(view.embedded_views[&id].published_paint.is_none());
    assert!(!view.embedded_views[&id].dirty);
    let child_paints = view.embedded_views[&id].view.completed_viewport_renderer_paints;
    let previous_pixels = view.document().unwrap().get_node(id).unwrap().image_data.clone().unwrap();
    for _ in 0..3 {
        view.paint_into(&mut actual, 3, 4, 1.0);
        assert_eq!(view.embedded_views[&id].view.completed_viewport_renderer_paints, child_paints,
            "focused child cannot force an uncertified repaint loop");
        assert!(view.embedded_views[&id].published_paint.is_none());
        assert_pixels(&actual, &cold_pixels(&view, 1.0, 3, 4));
    }
    let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
    assert!(child.document_mut().unwrap().set_focus_target(0, false));
    child.queue_interaction_layout();
    child.update_streamed_frame_before_paint();
    let stamp = child.completed_viewport_stamp(1.0).expect("blurred owner ready");
    assert!(child.completed_viewport_current(stamp, CompletedViewportSource::Direct).is_some(),
        "blur fixture must exercise eligibility recovery without pending render damage");
    assert!(view.embedded_views[&id].published_paint.is_none());
    assert!(!view.embedded_views[&id].dirty, "blur must not seed child paint dirtiness");
    view.paint_into(&mut actual, 3, 4, 1.0);
    assert_eq!(view.embedded_views[&id].view.completed_viewport_renderer_paints, child_paints + 1);
    assert!(view.embedded_views[&id].published_paint.is_some());
    assert!(!Arc::ptr_eq(&previous_pixels,
        view.document().unwrap().get_node(id).unwrap().image_data.as_ref().unwrap()));
    assert_pixels(&actual, &cold_pixels(&view, 1.0, 3, 4));
    assert_reusable(&view, 1.0);
    let parent_paints = view.completed_viewport_renderer_paints;
    view.paint_into(&mut actual, 3, 4, 1.0);
    assert_eq!(view.completed_viewport_reuses, 1);
    assert_eq!(view.completed_viewport_renderer_paints, parent_paints);
    assert_eq!(view.embedded_views[&id].view.completed_viewport_renderer_paints, child_paints + 1);
}

#[test]
fn completed_viewport_reuse_visible_child_uses_direct_publication_without_more_renders() {
    for scale in [1.0, 2.0] {
        let mut view = fixture_with_extra(scale, VISIBLE_FRAME);
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        let child = &view.embedded_views[&id];
        assert!(child.visible && !child.dirty);
        assert!(child.published_paint.is_some_and(|proof|
            proof.source == CompletedViewportSource::Direct));
        let child_paints = child.view.completed_viewport_renderer_paints;
        let parent_paints = view.completed_viewport_renderer_paints;
        let pixels = view.document().unwrap().get_node(id).unwrap().image_data.clone().unwrap();
        let backing = view.viewport_pixmap.as_ref().unwrap().data().as_ptr();
        for step in 1..=3 {
            let expected = cold_pixels(&view, scale, 3, 4);
            let mut actual = target(scale);
            assert_reusable(&view, scale);
            view.paint_into(&mut actual, 3, 4, scale);
            assert_eq!(view.completed_viewport_reuses, step);
            assert_eq!(view.completed_viewport_renderer_paints, parent_paints);
            assert_eq!(view.embedded_views[&id].view.completed_viewport_renderer_paints, child_paints);
            assert!(Arc::ptr_eq(&pixels, view.document().unwrap().get_node(id).unwrap().image_data.as_ref().unwrap()));
            assert_eq!(view.viewport_pixmap.as_ref().unwrap().data().as_ptr(), backing);
            assert_pixels(&actual, &expected);
        }
    }
}

#[test]
fn completed_viewport_reuse_visible_child_invalidations_require_new_bitmap_publication() {
    for case in 0..9 {
        let mut view = fixture_with_extra(1.0, VISIBLE_FRAME);
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        let previous_pixels = view.document().unwrap().get_node(id).unwrap().image_data.clone().unwrap();
        let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
        match case {
            0 => { drop(child.document_mut().unwrap()); }
            1 => {
                let mut doc = child.document_mut().unwrap();
                let body = doc.get_element_by_id("inside").unwrap();
                doc.set_attribute(body, "style", "margin:0;background:blue");
            }
            2 => {
                let replacement = crate::layout::inline_layout::cache_test_font_system(false);
                let (_, renderer) = child.document_and_renderer_current_mut().unwrap();
                renderer.font_system = replacement;
            }
            3 => child.request_visible_input_presentation(),
            4 => child.document_mut().unwrap().scroll_y = 1.0,
            5 => {
                let mut state = crate::video::MediaElementState::default();
                state.paused = false;
                state.ended = false;
                child.document_mut().unwrap().media_states.insert(42, state);
            }
            6 => child.document_mut().unwrap().needs_animation_frame = true,
            7 => {
                // Same inputs, but a new direct render not installed in the
                // parent must not impersonate the earlier publication.
                let previous = child.completed_viewport_paint.unwrap();
                let mut direct = Pixmap::new(child.width.ceil() as u32, child.height.ceil() as u32).unwrap();
                child.paint_into(&mut direct, 0, 0, 1.0);
                assert!(child.completed_viewport_paint.is_some_and(|proof|
                    proof.stamp.publication != previous.stamp.publication));
            }
            _ => {
                let previous = child.completed_viewport_fonts();
                let count = child.renderer.font_system.db().len();
                child.renderer.font_system.db_mut().set_serif_family("Changed Child Font Environment");
                assert_eq!(child.renderer.font_system.db().len(), count);
                assert_ne!(child.completed_viewport_fonts(), previous);
                assert!(child.completed_viewport_paint.is_some(),
                    "exercise live font validation without clearing the published proof");
            }
        }
        assert!(!view.reuse_completed_viewport(&mut target(1.0), 3, 4, 1.0), "case={case}");
        // Clearing a transient blocker alone cannot authenticate a new bitmap:
        // a real direct child paint must supply the replacement publication.
        let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
        child.reset_visible_input_presentation();
        {
            let mut doc = child.document_mut().unwrap();
            doc.media_states.clear();
            doc.needs_animation_frame = false;
        }
        child.queue_interaction_layout();
        child.update_streamed_frame_before_paint();
        assert!(!view.reuse_completed_viewport(&mut target(1.0), 3, 4, 1.0), "before publication case={case}");
        let mut actual = target(1.0);
        view.paint_into(&mut actual, 3, 4, 1.0);
        assert_eq!(view.completed_viewport_reuses, 0);
        let current_pixels = view.document().unwrap().get_node(id).unwrap().image_data.clone().unwrap();
        assert!(!Arc::ptr_eq(&previous_pixels, &current_pixels), "case={case}");
        assert_pixels(&actual, &cold_pixels(&view, 1.0, 3, 4));
        assert_reusable(&view, 1.0);
        view.paint_into(&mut actual, 3, 4, 1.0);
        assert_eq!(view.completed_viewport_reuses, 1, "case={case}");
    }
}

#[test]
fn completed_viewport_reuse_visible_child_font_fence_refreshes_through_parent_paint() {
    let mut view = fixture_with_extra(1.0, VISIBLE_FRAME);
    let id = view.document().unwrap().get_element_by_id("child").unwrap();
    let previous_pixels = view.document().unwrap().get_node(id).unwrap().image_data.clone().unwrap();
    let child = view.embedded_views.get_mut(&id).unwrap();
    let previous = child.published_paint.unwrap();
    let child_paints = child.view.completed_viewport_renderer_paints;
    assert!(!child.dirty);
    // Model a font environment change after bitmap publication, without raw
    // DOM exposure, input or scheduler flags masking the font-fence failure.
    child.view.renderer.font_system.db_mut().set_serif_family("Changed Published Child Font");
    assert!(child.view.completed_viewport_paint == Some(previous));
    assert_ne!(child.view.completed_viewport_fonts(), previous.fonts);
    assert!(!view.reuse_completed_viewport(&mut target(1.0), 3, 4, 1.0));
    assert!(!view.embedded_views[&id].dirty, "refresh must be performed by the host paint path");
    let mut actual = target(1.0);
    view.paint_into(&mut actual, 3, 4, 1.0);
    let child = &view.embedded_views[&id];
    assert_eq!(child.view.completed_viewport_renderer_paints, child_paints + 1);
    assert!(!child.dirty);
    let current = child.published_paint.expect("fresh authenticated child publication");
    assert!(child.view.completed_viewport_paint == Some(current));
    assert_ne!(current.stamp.publication, previous.stamp.publication);
    assert_eq!(current.fonts, child.view.completed_viewport_fonts());
    assert!(!Arc::ptr_eq(&previous_pixels,
        view.document().unwrap().get_node(id).unwrap().image_data.as_ref().unwrap()));
    assert_pixels(&actual, &cold_pixels(&view, 1.0, 3, 4));
    assert_reusable(&view, 1.0);
    let parent_paints = view.completed_viewport_renderer_paints;
    view.paint_into(&mut actual, 3, 4, 1.0);
    assert_eq!(view.completed_viewport_reuses, 1);
    assert_eq!(view.completed_viewport_renderer_paints, parent_paints);
    assert_eq!(view.embedded_views[&id].view.completed_viewport_renderer_paints, child_paints + 1);
}

#[test]
fn completed_viewport_reuse_hidden_child_mutation_preserves_cold_pixels_and_child_work() {
    for scale in [1.0, 2.0] {
        let mut view = fixture_with_extra(scale, HIDDEN_FRAME);
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        assert_eq!(view.embedded_views.len(), 1);
        assert!(!view.embedded_views[&id].visible);
        let child_paints = view.embedded_views[&id].view.completed_viewport_renderer_paints;
        let child = &mut view.embedded_views.get_mut(&id).unwrap().view;
        {
            let mut doc = child.document_mut().unwrap();
            let body = doc.get_element_by_id("inside").unwrap();
            doc.set_attribute(body, "style", "background:blue");
        }
        view.embedded_views.get_mut(&id).unwrap().dirty = true;
        let paints = view.completed_viewport_renderer_paints;
        let expected = cold_pixels(&view, scale, 3, 4);
        let mut actual = target(scale);
        assert_reusable(&view, scale);
        view.paint_into(&mut actual, 3, 4, scale);
        assert_eq!(view.completed_viewport_reuses, 1);
        assert_eq!(view.completed_viewport_renderer_paints, paints);
        assert_eq!(view.embedded_views[&id].view.completed_viewport_renderer_paints, child_paints);
        assert!(view.embedded_views[&id].dirty, "hidden child work is not consumed by parent blit");
        assert_pixels(&actual, &expected);
    }
}

#[test]
fn completed_viewport_reuse_hidden_to_visible_child_falls_back_with_exact_pixels() {
    let mut view = fixture_with_extra(1.0, HIDDEN_FRAME);
    let id = view.document().unwrap().get_element_by_id("child").unwrap();
    let mut initial = target(1.0);
    assert_reusable(&view, 1.0);
    view.paint_into(&mut initial, 3, 4, 1.0);
    assert_eq!(view.completed_viewport_reuses, 1);
    {
        let mut doc = view.document_mut().unwrap();
        doc.set_attribute(id, "style",
            "position:absolute;left:10px;top:30px;width:24px;height:18px;border:0;visibility:visible");
    }
    assert!(view.completed_viewport_paint.is_none());
    view.queue_interaction_layout();
    view.relayout();
    view.update_embedded_views();
    let mut actual = target(1.0);
    let reused = view.completed_viewport_reuses;
    view.paint_into(&mut actual, 3, 4, 1.0);
    assert!(view.embedded_views[&id].visible);
    assert_eq!(view.completed_viewport_reuses, reused);
    assert!(view.completed_viewport_paint.is_some_and(|proof|
        proof.source == CompletedViewportSource::Backing));
    let expected = cold_pixels(&view, 1.0, 3, 4);
    assert_pixels(&actual, &expected);
    let offset = ((4 + 35) * actual.width() as usize + 3 + 15) * 4;
    assert_eq!(&actual.data()[offset..offset + 4], &[255, 0, 0, 255],
        "visible child must actually paint its red canvas");
}

#[test]
fn completed_viewport_reuse_hidden_child_pending_work_preserves_visible_pixels() {
    for case in 0..4 {
        let mut view = fixture_with_extra(1.0, HIDDEN_FRAME);
        let id = view.document().unwrap().get_element_by_id("child").unwrap();
        let child = view.embedded_views.get_mut(&id).unwrap();
        match case {
            0 => child.load_event_pending = true,
            1 => child.view.request_visible_input_presentation(),
            2 => child.view.embedded_work_deferred = true,
            _ => child.visible = true,
        }
        let mut pixels = target(1.0);
        assert_eq!(view.reuse_completed_viewport(&mut pixels, 3, 4, 1.0), case < 3,
            "hidden pending work is not visible damage; a visible child still needs a publication, case={case}");
        if case < 3 {
            assert_pixels(&pixels, &cold_pixels(&view, 1.0, 3, 4));
        }
    }
}

fn target(scale: f32) -> Pixmap {
    let mut target = Pixmap::new((96.0 * scale).ceil() as u32 + 12,
        (64.0 * scale).ceil() as u32 + 12).unwrap();
    target.fill(tiny_skia::Color::from_rgba8(71, 83, 97, 255));
    target
}

fn cold_pixels(view: &BrowserView, scale: f32, x: i32, y: i32) -> Pixmap {
    let mut renderer = Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    renderer.zoom = view.renderer.zoom;
    let mut doc = view.stream_frame.as_ref().unwrap().doc.clone();
    let mut backing = Pixmap::new((96.0 * scale).ceil() as u32,
        (64.0 * scale).ceil() as u32).unwrap();
    renderer.render_in_viewport(&mut doc, &mut backing, scale, Some((view.width, view.height)));
    let mut pixels = target(scale);
    blit_viewport_from_backing(&backing, &mut pixels, x, y, 0, backing.width(), backing.height());
    pixels
}

fn assert_pixels(actual: &Pixmap, expected: &Pixmap) {
    assert_eq!((actual.width(), actual.height()), (expected.width(), expected.height()));
    if let Some(index) = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
        .position(|(a, b)| a != b) {
        let offset = index * 4;
        panic!("first pixel difference ({},{}): {:?} != {:?}",
            index % actual.width() as usize, index / actual.width() as usize,
            &actual.data()[offset..offset + 4], &expected.data()[offset..offset + 4]);
    }
}

#[test]
fn completed_viewport_reuse_prepared_navigation_eof_retains_receiver_without_pending_work() {
    let mut view = Box::new(BrowserView::new(96.0, 64.0, PageLoadOptions::default()));
    view.renderer = Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    let url = "https://completed-viewport.test/prepared";
    let html = "<!doctype html><style>body{margin:0;background:white}p{color:red}</style><body><p id=ready>Prepared EOF</p>";
    let mut parser = crate::StreamingParser::new(url);
    let mut mutations = parser.feed_str(html);
    mutations.extend(parser.finish());
    let (tx, rx) = mpsc::sync_channel::<ParsedPageLoadEvent>(1);
    tx.send(ParsedPageLoadEvent::Complete {
        url: url.into(), source_bytes: html.len(), mutations,
    }).unwrap();
    view.adopt_prepared_navigation(PreparedBrowserNavigation {
        url: url.into(), options: PageLoadOptions::default(),
        rx: rx.into(), profile_started: None,
    }, None);
    assert!(view.loading && view.prepared_rx.is_some());
    assert!(!view.completed_viewport_owner_ready());
    assert!(view.poll());
    assert!(!view.loading && !view.html_parse_backlog);
    assert!(view.deferred_load_result.is_none());
    assert!(view.prepared_rx.is_some(), "EOF must not discard the parsed receiver");
    assert_eq!(view.streamed_html_len, html.len());
    assert!(view.document().unwrap().get_element_by_id("ready").is_some());
    let mut first = target(1.0);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        view.poll();
        view.update_streamed_frame_before_paint();
        view.paint_into(&mut first, 3, 4, 1.0);
        if view.stream_layout_committed && view.completed_viewport_paint.is_some() { break; }
        assert!(Instant::now() < deadline,
            "prepared EOF did not reach completed owner paint: committed={} needs_layout={} inline_css={} frame_pending={}",
            view.stream_layout_committed, view.stream_needs_layout,
            view.stream_frame.as_ref().unwrap().doc.has_pending_async_inline_stylesheets(),
            view.stream_frame.as_ref().unwrap().needs_idle_update());
        std::thread::yield_now();
    }
    assert!(view.completed_viewport_paint.is_some());
    assert!(view.prepared_rx.is_some());
    let paints = view.completed_viewport_renderer_paints;
    let backing = view.viewport_pixmap.as_ref().unwrap().data().as_ptr();
    let mut repeated = target(1.0);
    assert_reusable(&view, 1.0);
    view.paint_into(&mut repeated, 3, 4, 1.0);
    assert_eq!(view.completed_viewport_reuses, 1);
    assert_eq!(view.completed_viewport_renderer_paints, paints);
    assert_eq!(view.viewport_pixmap.as_ref().unwrap().data().as_ptr(), backing);
    assert_pixels(&repeated, &first);
    assert_pixels(&repeated, &cold_pixels(&view, 1.0, 3, 4));
    // Keep the sender connected through the assertions: EOF state, not a
    // disconnected/removed receiver, is the authority for readiness.
    drop(tx);
}

#[test]
fn completed_viewport_reuse_matches_cold_pixels_without_render_or_allocation() {
    for scale in [1.0, 1.5, 2.0] {
        let mut view = fixture(scale);
        let backing = view.viewport_pixmap.as_ref().unwrap().data().as_ptr();
        let paints = view.completed_viewport_renderer_paints;
        for (x, y) in [(3, 4), (5, 2), (0, 0)] {
            let expected = cold_pixels(&view, scale, x, y);
            let mut actual = target(scale);
            let before = view.completed_viewport_reuses;
            assert_reusable(&view, scale);
            view.paint_into(&mut actual, x, y, scale);
            assert_eq!(view.completed_viewport_reuses, before + 1);
            assert_eq!(view.completed_viewport_renderer_paints, paints);
            assert_eq!(view.viewport_pixmap.as_ref().unwrap().data().as_ptr(), backing);
            assert_pixels(&actual, &expected);
        }
    }
}

const RESIZE_REUSE_HTML: &str = "<!doctype html><style>body{margin:0;background:white}\
    #left{width:50%;height:20px;background:red}\
    #fixed{position:fixed;right:2px;top:2px;width:5px;height:5px;background:blue}\
    #late{display:block;width:8px;height:8px}</style>\
    <body><div id=left></div><div id=fixed></div><img id=late src='memory:resize-reuse-late' width=8 height=8>\
    <input id=control type=checkbox></body>";

const RESIZE_REUSE_LATE_URL: &str = "memory:resize-reuse-late";

fn resize_reuse_pixels(scale: f32) -> Pixmap {
    Pixmap::new((120.0 * scale) as u32 + 12, (64.0 * scale) as u32 + 12).unwrap()
}

fn resize_reuse_image(node: &mut crate::types::WebCore, color: tiny_skia::Color) {
    let mut image = Pixmap::new(8, 8).unwrap();
    image.fill(color);
    crate::html::set_decoded_image_on_node(node,
        crate::html::DecodedImage::Raster(Arc::new(image.data().to_vec()), 8, 8));
}

fn resize_reuse_view(width: f32, scale: f32) -> Box<BrowserView> {
    let mut view = Box::new(BrowserView::new(width, 64.0, PageLoadOptions::default()));
    view.renderer = Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false));
    view.stream_frame = Some(EngineFrame::empty(width, 64.0));
    // The authored source resolves from the decoded cache, so the ordinary
    // request path installs the pixels without a fetch.
    let mut green = Pixmap::new(8, 8).unwrap();
    green.fill(tiny_skia::Color::from_rgba8(0, 180, 0, 255));
    let pixels = Arc::new(green.data().to_vec());
    let loader = move |_: &str| Ok(crate::html::DecodedImage::Raster(pixels.clone(), 8, 8));
    assert!(crate::cached_decoded_image_result(RESIZE_REUSE_LATE_URL, Some(&loader)).is_ok());
    let base = "https://resize-reuse.test/";
    view.stream_frame.as_mut().unwrap().start_streaming(base);
    view.feed_streaming_chunk(base, RESIZE_REUSE_HTML);
    let frame = view.stream_frame.as_mut().unwrap();
    frame.finish_loading();
    frame.set_device_pixel_ratio(scale);
    view.update_streamed_frame_before_paint();
    let frame = view.stream_frame.as_ref().unwrap();
    let late = frame.doc.find_webcore(frame.doc.get_element_by_id("late").unwrap()).unwrap();
    assert!(late.image_data.is_some() && !late.image_load_failed, "late image pixels missing");
    assert_eq!(frame.doc.images_in_flight.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(frame.doc.pending_images.is_none());
    view.paint_into(&mut resize_reuse_pixels(scale), 3, 4, scale);
    assert!(view.completed_viewport_paint.is_some(),
        "pre-resize publication missing: {}", view.page_reuse_diagnostic(scale));
    view
}

fn resize_reuse_pending(scale: f32) -> (Box<BrowserView>, std::sync::mpsc::Receiver<()>) {
    let mut view = resize_reuse_view(96.0, scale);
    let old_key = view.completed_viewport_presentation_key(scale).unwrap();
    let paints = view.completed_viewport_renderer_paints;
    view.set_background_geometry_preparation(true);
    let (tx, rx) = std::sync::mpsc::channel();
    view.stream_frame.as_mut().unwrap().set_resource_wake(Some(Arc::new(move || {
        let _ = tx.send(());
    })));
    view.resize(120.0, 64.0);
    assert!(view.geometry_preparation_pending());
    assert!(view.completed_viewport_paint.is_none(), "never revive the pre-resize bitmap");
    assert!(view.completed_viewport_presentation_key(scale).is_none());
    view.paint_into(&mut resize_reuse_pixels(scale), 3, 4, scale);
    assert_eq!(view.completed_viewport_renderer_paints, paints + 1,
        "new destination requires a fresh exposure paint");
    assert!(view.completed_viewport_presentation_key(scale).is_some_and(|key| key != old_key));
    (view, rx)
}

#[test]
fn completed_viewport_prepared_resize_reuses_old_pixels_then_commits_cold_dpr_1_2() {
    for scale in [1.0, 2.0] {
        let (mut view, rx) = resize_reuse_pending(scale);
        let generation = view.stream_frame.as_ref().unwrap().doc.layout_generation;
        let fixed = view.stream_frame.as_ref().unwrap().doc.get_element_by_id("fixed").unwrap();
        let old_hit = view.stream_frame.as_ref().unwrap().doc.pointer_hit((90.0, 3.0), 0);
        assert_eq!(old_hit, Some(fixed));
        let old_key = view.completed_viewport_presentation_key(scale).unwrap();
        let paints = view.completed_viewport_renderer_paints;
        let mut exposure = resize_reuse_pixels(scale);
        assert!(view.reuse_completed_viewport(&mut exposure, 3, 4, scale));
        // Independent renderer of a frozen old-geometry snapshot, not new layout.
        let mut old_doc = view.stream_frame.as_ref().unwrap().doc.clone();
        let mut renderer = Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let mut backing = Pixmap::new((120.0 * scale) as u32, (64.0 * scale) as u32).unwrap();
        renderer.render_in_viewport(&mut old_doc, &mut backing, scale, Some((120.0, 64.0)));
        let mut expected = resize_reuse_pixels(scale);
        blit_viewport_from_backing(&backing, &mut expected, 3, 4, 0, backing.width(), backing.height());
        assert_pixels(&exposure, &expected);
        let reuses = view.completed_viewport_reuses;
        for _ in 0..12 {
            assert_eq!(view.stream_idle_state(), (true, false));
            assert!(view.stream_frame.as_ref().unwrap().needs_idle_update());
            let mut pixels = resize_reuse_pixels(scale);
            view.paint_into(&mut pixels, 3, 4, scale);
            assert_pixels(&pixels, &exposure);
            assert!(view.completed_viewport_presentation_key(scale) == Some(old_key));
            assert_eq!(view.stream_frame.as_ref().unwrap().doc.pointer_hit((90.0, 3.0), 0), old_hit);
        }
        assert_eq!(view.completed_viewport_reuses, reuses + 12);
        assert_eq!(view.completed_viewport_renderer_paints, paints);
        rx.recv_timeout(Duration::from_secs(5)).expect("resize worker did not complete");
        view.last_stream_frame_update = Some(Instant::now() - Duration::from_secs(1));
        assert!(view.drive_idle_for_test());
        assert!(!view.geometry_preparation_pending());
        assert_eq!(view.stream_frame.as_ref().unwrap().doc.layout_generation, generation + 1);
        assert!(view.completed_viewport_paint.is_none(), "commit revokes before republishing pixels");
        assert!(view.completed_viewport_presentation_key(scale).is_none());
        assert_eq!(view.stream_frame.as_ref().unwrap().doc.pointer_hit((114.0, 3.0), 0), Some(fixed));
        let mut committed = resize_reuse_pixels(scale);
        view.paint_into(&mut committed, 3, 4, scale);
        assert_eq!(view.completed_viewport_renderer_paints, paints + 1);
        assert_ne!(committed.data(), exposure.data());
        let mut cold = resize_reuse_view(120.0, scale);
        let mut cold_pixels = resize_reuse_pixels(scale);
        cold.paint_into(&mut cold_pixels, 3, 4, scale);
        assert_pixels(&committed, &cold_pixels);
        assert!(view.completed_viewport_presentation_key(scale).is_some_and(|key| key != old_key));
    }
}

#[test]
fn page_reuse_diagnostic_distinguishes_pending_resize_idle_from_page_damage() {
    for scale in [1.0, 2.0] {
        let (mut view, _rx) = resize_reuse_pending(scale);
        let previous = view.completed_viewport_paint;
        let serial = view.completed_viewport_serial;
        let pixels = view.viewport_pixmap.as_ref().unwrap().data().to_vec();
        let paints = view.completed_viewport_renderer_paints;
        let key = view.completed_viewport_presentation_key(scale).unwrap();
        let report = view.page_reuse_diagnostic(scale);
        assert_eq!(report["eligible"], true);
        assert_eq!(report["frame_idle_pending"], true, "scheduler still owes worker polling");
        assert_eq!(report["frame_completed_viewport_work_pending"], false);
        assert!(report["first_reason"].is_null());
        assert!(report["publication_candidate_reason"].is_null());
        assert!(view.completed_viewport_paint == previous);
        assert_eq!(view.completed_viewport_serial, serial);
        assert_eq!(view.completed_viewport_renderer_paints, paints);
        assert_eq!(view.viewport_pixmap.as_ref().unwrap().data(), pixels);
        assert!(view.completed_viewport_presentation_key(scale) == Some(key));

        view.stream_frame.as_mut().unwrap().mark_paint_dirty();
        let report = view.page_reuse_diagnostic(scale);
        assert_eq!(report["eligible"], false);
        assert_eq!(report["frame_idle_pending"], true);
        assert_eq!(report["frame_completed_viewport_work_pending"], true);
        assert_eq!(report["first_reason"], "frame_completed_viewport_work_pending");
        assert_eq!(report["publication_candidate_reason"], "frame_completed_viewport_work_pending");
        assert!(view.completed_viewport_paint == previous, "diagnosis must not revoke publication");
        assert_eq!(view.completed_viewport_serial, serial);
        assert_eq!(view.completed_viewport_renderer_paints, paints);
        assert_eq!(view.viewport_pixmap.as_ref().unwrap().data(), pixels);
    }
}

#[test]
fn completed_viewport_prepared_resize_rejects_access_source_font_and_input() {
    for case in 0..10 {
        let (mut view, _rx) = resize_reuse_pending(1.0);
        match case {
            0 => { view.document_mut().unwrap().root.text.push_str("raw"); }
            1 => { view.document_and_renderer_current_mut().unwrap().0.root.children.clear(); }
            2 => {
                let frame = view.stream_frame.as_mut().unwrap();
                frame.doc.stylesheet.parse_and_add_author("#left{width:117px}");
                assert!(!frame.doc.style_dirty);
            }
            3 => { view.renderer.font_system = crate::layout::inline_layout::cache_test_font_system(false); }
            4 => view.request_visible_input_presentation(),
            5 => view.stream_frame.as_mut().unwrap().mark_paint_dirty(),
            6 => view.stream_frame.as_mut().unwrap().doc.native_state_dirty = true,
            7 => {
                let doc = &mut view.stream_frame.as_mut().unwrap().doc;
                let id = doc.get_element_by_id("left").unwrap();
                Arc::make_mut(&mut doc.find_webcore_mut(id).unwrap().style).box_.width = crate::types::CssLength::Px(117.0);
            }
            8 => { view.stream_frame.as_mut().unwrap().doc.root.layout.content_rect.w += 1.0; }
            _ => {
                let doc = &mut view.stream_frame.as_mut().unwrap().doc;
                let body = doc.query_selector("body").unwrap();
                let children = &mut doc.find_webcore_mut(body).unwrap().children;
                let before: Vec<_> = children.iter().map(|node| node.node_id).collect();
                assert!(before.len() > 1);
                children.reverse();
                assert_ne!(children.iter().map(|node| node.node_id).collect::<Vec<_>>(), before);
            }
        }
        assert!(view.completed_viewport_presentation_key(1.0).is_none(), "case={case}");
        let reuses = view.completed_viewport_reuses;
        assert!(!view.reuse_completed_viewport(&mut resize_reuse_pixels(1.0), 3, 4, 1.0), "case={case}");
        assert_eq!(view.completed_viewport_reuses, reuses);
        if case == 2 {
            view.paint_into(&mut resize_reuse_pixels(1.0), 3, 4, 1.0);
            assert!(view.completed_viewport_paint.is_none(),
                "fresh paint cannot publish a proof against stale effective CSS");
        }
    }
}

#[test]
fn completed_viewport_prepared_resize_late_pixel_resource_repaints_same_geometry() {
    let (mut view, _rx) = resize_reuse_pending(1.0);
    let generation = view.stream_frame.as_ref().unwrap().doc.layout_generation;
    let mut old = resize_reuse_pixels(1.0);
    view.paint_into(&mut old, 3, 4, 1.0);
    let frame = view.stream_frame.as_mut().unwrap();
    let id = frame.doc.get_element_by_id("late").unwrap();
    let node = frame.doc.find_webcore_mut(id).unwrap();
    let rect = node.layout.border_rect;
    resize_reuse_image(node, tiny_skia::Color::from_rgba8(180, 0, 180, 255));
    // Same-size payload replacement alone is NOT authenticated by NodeInput.
    assert!(!frame.completed_viewport_work_pending());
    assert!(view.renderer.invalidate_resource_paint_rects(&[rect]), "real visible producer damage");
    assert!(view.completed_viewport_presentation_key(1.0).is_none());
    let paints = view.completed_viewport_renderer_paints;
    let mut fresh = resize_reuse_pixels(1.0);
    view.paint_into(&mut fresh, 3, 4, 1.0);
    assert_eq!(view.completed_viewport_renderer_paints, paints + 1);
    assert_ne!(fresh.data(), old.data());
    assert_eq!(view.stream_frame.as_ref().unwrap().doc.layout_generation, generation);
    assert!(view.geometry_preparation_pending());
    assert!(view.completed_viewport_presentation_key(1.0).is_some());
    let mut repeated = resize_reuse_pixels(1.0);
    view.paint_into(&mut repeated, 3, 4, 1.0);
    assert_pixels(&fresh, &repeated);
    assert_eq!(view.completed_viewport_renderer_paints, paints + 1);
}

#[test]
fn completed_viewport_prepared_resize_native_control_damage_rejects_receipt_only_reuse() {
    let (mut view, _rx) = resize_reuse_pending(1.0);
    let frame = view.stream_frame.as_ref().unwrap();
    let id = frame.doc.get_element_by_id("control").unwrap();
    let node = frame.doc.get_node(id).unwrap();
    let change = crate::renderer::NativeControlStatePaint {
        node_id: id, before: node.style.clone(),
        border_rect: node.layout.border_rect, content_rect: node.layout.content_rect,
    };
    assert!(!frame.completed_viewport_work_pending());
    assert!(view.renderer.invalidate_native_control_state_paints(&frame.doc, &[change]));
    assert!(view.completed_viewport_presentation_key(1.0).is_none());
    let paints = view.completed_viewport_renderer_paints;
    view.paint_into(&mut resize_reuse_pixels(1.0), 3, 4, 1.0);
    assert_eq!(view.completed_viewport_renderer_paints, paints + 1);
    assert!(view.completed_viewport_presentation_key(1.0).is_some());
}

#[test]
fn completed_viewport_reuse_rejects_changed_stamps_and_renderer_damage() {
    for case in 0..9 {
        let mut view = fixture(1.0);
        let mut pixels = target(1.0);
        match case {
            0 => view.load_id += 1,
            1 => view.stream_frame.as_mut().unwrap().doc.layout_generation += 1,
            2 => view.width += 1.0,
            3 => view.renderer.zoom = 1.25,
            4 => view.stream_frame.as_mut().unwrap().doc.scroll_y = 1.0,
            5 => view.stream_frame.as_mut().unwrap().doc.viewport_w += 1.0,
            6 => view.stream_frame.as_mut().unwrap().doc.hovered_box = 1,
            7 => view.stream_frame.as_mut().unwrap().doc.active_box = 1,
            _ => view.renderer.invalidate_display_list(),
        }
        assert!(!view.reuse_completed_viewport(&mut pixels, 3, 4, 1.0), "case={case}");
        assert_eq!(view.completed_viewport_reuses, 0);
    }
    let mut view = fixture(1.0);
    assert!(!view.reuse_completed_viewport(&mut target(2.0), 3, 4, 2.0));
}

#[test]
fn completed_viewport_reuse_rejects_same_count_font_replacement() {
    let mut view = fixture(1.0);
    let previous = view.completed_viewport_paint.unwrap();
    let replacement = crate::layout::inline_layout::cache_test_font_system(false);
    assert_eq!(view.renderer.font_system.db().len(), replacement.db().len());
    view.renderer.font_system = replacement;
    assert_ne!(view.completed_viewport_fonts(), previous.fonts);
    assert!(!view.reuse_completed_viewport(&mut target(1.0), 3, 4, 1.0));
    let expected = cold_pixels(&view, 1.0, 3, 4);
    let mut actual = target(1.0);
    view.paint_into(&mut actual, 3, 4, 1.0);
    assert_eq!(view.completed_viewport_reuses, 0);
    assert_pixels(&actual, &expected);
}

#[test]
fn completed_viewport_reuse_invalidates_mutable_exposure_and_backing_without_allocation() {
    for case in 0..4 {
        let mut view = fixture(1.0);
        let backing = view.viewport_pixmap.as_ref().unwrap().data().as_ptr();
        match case {
            0 => { drop(view.document_mut().unwrap()); }
            1 => { drop(view.document_and_renderer_current_mut().unwrap()); }
            2 => { drop(view.document_and_renderer_mut().unwrap()); }
            _ => view.invalidate_backing(),
        }
        assert!(view.completed_viewport_paint.is_none(), "case={case}");
        assert_eq!(view.viewport_pixmap.as_ref().unwrap().data().as_ptr(), backing);
        assert!(!view.reuse_completed_viewport(&mut target(1.0), 3, 4, 1.0));
    }
}

#[test]
fn completed_viewport_reuse_rejects_pending_input_animation_dirty_and_retained_modes() {
    for case in 0..12 {
        let mut view = fixture(1.0);
        match case {
            0 => view.request_visible_input_presentation(),
            1 => view.stream_needs_layout = true,
            2 => view.native_caret_reveal_pending = true,
            3 => view.stream_frame.as_mut().unwrap().doc.needs_animation_frame = true,
            4 => view.stream_frame.as_mut().unwrap().doc.style_dirty = true,
            5 => view.stream_frame.as_mut().unwrap().doc.native_state_dirty = true,
            6 => view.stream_frame.as_mut().unwrap().doc.root.layout.layout_dirty = true,
            7 => view.stream_frame.as_mut().unwrap().doc.focused_box = 1,
            8 => view.set_retained_scroll_native(true),
            9 => view.set_retained_pictures_native(true),
            10 => view.set_retained_pictures_software(true),
            _ => view.embedded_work_deferred = true,
        }
        assert!(!view.reuse_completed_viewport(&mut target(1.0), 3, 4, 1.0), "case={case}");
        assert_eq!(view.completed_viewport_reuses, 0);
    }
}

#[test]
fn completed_viewport_reuse_rejects_shared_cropped_placeholder_and_direct_fallback() {
    let mut view = fixture(1.0);
    let frame = view.stream_frame.take().unwrap();
    view.doc = Some(crate::browser::BrowserDocument::new(frame.doc));
    assert!(!view.reuse_completed_viewport(&mut target(1.0), 3, 4, 1.0));
    let mut view = fixture(1.0);
    assert!(!view.reuse_completed_viewport(&mut target(1.0), -1, 4, 1.0));
    assert!(!view.reuse_completed_viewport(&mut target(1.0), 500, 4, 1.0));
    let mut cropped = Pixmap::new(32, 32).unwrap();
    view.paint_into(&mut cropped, 3, 4, 1.0);
    assert!(view.completed_viewport_paint.is_none());
    let mut view = fixture(1.0);
    view.stream_paint_ready = false;
    view.stream_layout_committed = false;
    view.paint_into(&mut target(1.0), 3, 4, 1.0);
    assert!(view.completed_viewport_paint.is_none());
    let mut view = fixture(1.0);
    view.invalidate_backing();
    let mut direct = Pixmap::new(96, 64).unwrap();
    view.paint_into(&mut direct, 0, 0, 1.0);
    assert!(view.completed_viewport_paint.is_some_and(|proof|
        proof.source == CompletedViewportSource::Direct));
    assert!(!view.reuse_completed_viewport(&mut target(1.0), 3, 4, 1.0),
        "direct proof must not certify old scratch pixels");
}
