use super::EngineFrame;
use std::time::{Duration, Instant};

const HTML: &str = "<!doctype html><style>body{margin:0}#p{width:50vw;height:20px;font-size:2vw}\
    #p:hover{height:24px}#p:focus{height:28px}</style><body><div id=p tabindex=0></div>";

fn fixture(width: f32) -> EngineFrame {
    let mut frame = EngineFrame::new(crate::parse_html(HTML), width, 200.0);
    frame.update_frame();
    assert!(!frame.needs_style && !frame.needs_layout);
    assert!(!frame.doc.has_dirty_layout());
    assert!(frame.first_paint_done && frame.body_geometry_committed
        && !frame.initial_body_cascade_pending,
        "fixture must have a settled published body: {}", frame.page_reuse_idle_diagnostic());
    let id = frame.doc.get_element_by_id("p").unwrap();
    assert_ne!(frame.doc.find_webcore(id).unwrap().style.rare().viewport_style_axes & 1, 0,
        "font-size:2vw must carry a width-dependent cascade input");
    frame.set_geometry_preparation_enabled(true);
    assert!(frame.settled_resize_environment());
    frame
}

fn rect(frame: &EngineFrame) -> crate::types::Rect {
    let id = frame.doc.get_element_by_id("p").unwrap();
    frame.doc.find_webcore(id).unwrap().layout.border_rect
}

fn start(frame: &mut EngineFrame, width: f32) {
    let previous = frame.viewport();
    let before = frame.page_reuse_idle_diagnostic();
    let environment_before = frame.settled_resize_environment();
    let dependency = super::resize_preparation::has_viewport_style_dependency(
        &frame.doc.root, previous.0, previous.1, width, 200.0);
    assert!(dependency, "fixture must require cascade work, not just width:50vw geometry");
    frame.set_viewport(width, 200.0);
    assert!(
        frame.settled_resize_request,
        "fixture must enter the new resize lane: previous={previous:?} target=({width},200) \
         dependency={dependency} environment_before={environment_before} environment_after={} \
         resize_style_request={} hovered={} focused={} active={} before={before} after={}",
        frame.settled_resize_environment(), frame.resize_style_request,
        frame.doc.hovered_box, frame.doc.focused_box, frame.doc.active_box,
        frame.page_reuse_idle_diagnostic()
    );
    assert_eq!(frame.prepare_settled_resize(), None);
    assert!(frame.settled_resize_preparation.is_some());
    assert!(
        frame.geometry_preparation.is_none(),
        "not the old geometry-only lane"
    );
}

fn finish(frame: &mut EngineFrame) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        frame.update_frame_detailed();
        assert!(
            frame.geometry_preparation.is_none(),
            "must stay in the new lane or sync fallback"
        );
        if frame.settled_resize_preparation.is_none()
            && !frame.settled_resize_request
            && !frame.needs_style
            && !frame.needs_layout
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "resize orchestration failed to settle"
        );
        std::thread::yield_now();
    }
}

#[test]
fn resize_orchestration_pending_independent_paint_is_consumed_once() {
    let mut frame = fixture(320.0);
    let old = rect(&frame);
    let generation = frame.doc.layout_generation;
    start(&mut frame, 400.0);
    frame.needs_paint = false;
    frame.mark_paint_dirty();
    assert!(frame.needs_visible_render());
    assert!(frame.needs_immediate_update());
    let first = frame.update_frame_detailed();
    assert!(first.changed);
    assert!(!first.rebuild_display_list);
    assert!(!frame.needs_paint);
    assert!(frame.settled_resize_preparation.is_some());
    assert_eq!(rect(&frame), old);
    assert_eq!(frame.doc.layout_generation, generation);

    // Cascade and receipt each yield, even if their worker already finished.
    let second = frame.update_frame_detailed();
    assert!(
        !second.changed,
        "pending style/layout must not recreate paint damage"
    );
    assert!(!second.rebuild_display_list);
    assert!(!frame.needs_visible_render());
    assert_eq!(rect(&frame), old);
    assert_eq!(frame.doc.layout_generation, generation);
    finish(&mut frame);
    assert_eq!(rect(&frame), rect(&fixture(400.0)));
}

#[test]
fn resize_orchestration_burst_presents_completed_size_then_current_viewport() {
    let mut frame = fixture(320.0);
    let old = rect(&frame);
    let generation = frame.doc.layout_generation;
    start(&mut frame, 400.0);
    let epoch = frame.settled_resize_epoch;
    for width in [440.0, 360.0, 420.0] {
        frame.set_viewport(width, 200.0);
        assert_eq!(frame.viewport_w, width);
        assert_eq!(frame.settled_resize_epoch, epoch);
        assert_eq!(rect(&frame), old);
        assert_eq!(frame.doc.layout_generation, generation);
    }
    finish(&mut frame);
    assert_eq!(frame.engine.viewport_w, 420.0);
    assert_eq!(rect(&frame), rect(&fixture(420.0)));
    assert_eq!(
        frame.doc.layout_generation,
        generation + 2,
        "the in-flight 400px result publishes, then the latest viewport commits"
    );
}

#[test]
fn resize_orchestration_focus_and_hover_retire_then_allow_restart() {
    for focus in [false, true] {
        let mut frame = fixture(320.0);
        start(&mut frame, 400.0);
        frame.set_viewport(440.0, 200.0);
        let epoch = frame.settled_resize_epoch;
        let id = frame.doc.get_element_by_id("p").unwrap();
        if focus {
            frame.focus(id);
        } else {
            frame.mouse_move(1.0, 1.0);
        }
        assert!(frame.settled_resize_epoch > epoch);
        assert!(frame.settled_resize_preparation.as_ref().unwrap().retired());
        assert!(frame.needs_visible_render());
        finish(&mut frame);
        let mut cold = fixture(440.0);
        let cold_id = cold.doc.get_element_by_id("p").unwrap();
        if focus {
            cold.focus(cold_id);
        } else {
            cold.mouse_move(1.0, 1.0);
        }
        cold.update_frame();
        assert_eq!(rect(&frame), rect(&cold));
        assert!(
            !frame.settled_resize_request,
            "retired burst must not restart itself"
        );

        if focus {
            frame.blur();
        } else {
            frame.mouse_move(-100.0, -100.0);
        }
        frame.update_frame();
        assert!(frame.settled_resize_environment());
        start(&mut frame, 480.0);
        finish(&mut frame);
        assert_eq!(rect(&frame), rect(&fixture(480.0)));
        let generation = frame.doc.layout_generation;
        for _ in 0..4 {
            frame.update_frame_detailed();
        }
        assert_eq!(frame.doc.layout_generation, generation);
        assert!(!frame.settled_resize_request && frame.settled_resize_preparation.is_none());
    }
}

fn stable_hover_fixture(width: f32) -> EngineFrame {
    let mut frame = fixture(width);
    frame.mouse_move(1.0, 1.0);
    frame.update_frame_detailed();
    let id = frame.doc.get_element_by_id("p").unwrap();
    assert_eq!(frame.doc.hovered_box, id);
    assert!(!frame.doc.hover_changed && !frame.doc.native_state_dirty);
    assert_eq!((frame.doc.focused_box, frame.doc.active_box), (0, 0));
    assert!(!frame.needs_style && !frame.needs_layout);
    assert!(!frame.doc.has_dirty_layout());
    assert!(frame.settled_resize_environment());
    assert_eq!(rect(&frame).h, 24.0, "the hover rule must actually match");
    frame
}

fn assert_css_geometry_equal(actual: &crate::types::WebCore, expected: &crate::types::WebCore) {
    assert_eq!(actual.tag, expected.tag);
    assert_eq!(actual.text, expected.text);
    assert_eq!(actual.style, expected.style, "CSS for {}", actual.tag);
    assert_eq!(actual.layout.border_rect, expected.layout.border_rect, "border for {}", actual.tag);
    assert_eq!(actual.layout.content_rect, expected.layout.content_rect, "content for {}", actual.tag);
    assert_eq!(actual.children.len(), expected.children.len());
    for (actual, expected) in actual.children.iter().zip(&expected.children) {
        assert_css_geometry_equal(actual, expected);
    }
}

#[test]
fn resize_orchestration_stable_hover_uses_worker_and_matches_cold_css_geometry() {
    let mut frame = stable_hover_fixture(320.0);
    let generation = frame.doc.layout_generation;
    let old = rect(&frame);
    let id = frame.doc.get_element_by_id("p").unwrap();
    let style = frame.doc.find_webcore(id).unwrap().style.clone();
    start(&mut frame, 400.0);
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut updates = 0;
    while frame.settled_resize_preparation.is_some() || frame.settled_resize_request {
        frame.engine.reset_layout_call_count();
        frame.update_frame_detailed();
        updates += 1;
        assert_eq!(frame.engine.layout_call_count(), 0,
            "pending and committed resize must not fall back to owner layout");
        assert!(frame.geometry_preparation.is_none(), "must use the joint resize lane");
        assert_eq!(frame.doc.hovered_box, id);
        if frame.settled_resize_preparation.is_some() {
            assert_eq!(frame.doc.layout_generation, generation);
            assert_eq!(rect(&frame), old);
            assert!(std::sync::Arc::ptr_eq(&style, &frame.doc.find_webcore(id).unwrap().style));
        }
        assert!(Instant::now() < deadline, "hovered resize worker did not settle");
        std::thread::yield_now();
    }
    assert!(updates >= 3, "cascade receipt and geometry launch must yield separately");
    assert!(!frame.needs_style && !frame.needs_layout);
    assert_eq!(frame.doc.layout_generation, generation.wrapping_add(1));
    let cold = stable_hover_fixture(400.0);
    assert_css_geometry_equal(&frame.doc.root, &cold.doc.root);
}

#[test]
fn resize_orchestration_second_hover_retires_stable_hover_snapshot() {
    let mut frame = stable_hover_fixture(320.0);
    let generation = frame.doc.layout_generation;
    let old = rect(&frame);
    start(&mut frame, 400.0);
    let epoch = frame.settled_resize_epoch;
    frame.mouse_move(-100.0, -100.0);
    assert_eq!(frame.doc.hovered_box, 0);
    assert!(frame.doc.hover_changed);
    assert!(frame.settled_resize_epoch > epoch);
    assert!(frame.settled_resize_preparation.as_ref().unwrap().retired());
    assert!(!frame.settled_resize_request);
    assert!(frame.visible_geometry_checkpoint().is_none());
    assert_eq!(frame.doc.layout_generation, generation);
    assert_eq!(rect(&frame), old, "retirement cannot publish the stale hovered target");
    finish(&mut frame);
    assert_eq!(frame.doc.layout_generation, generation.wrapping_add(1));
    assert!(!frame.doc.hover_changed);
    assert!(!frame.settled_resize_request && frame.settled_resize_preparation.is_none());
    assert_css_geometry_equal(&frame.doc.root, &fixture(400.0).doc.root);
    assert_eq!(rect(&frame).h, 20.0, "the stale hover height must not survive");
}

const MEDIA_HTML: &str = "<!doctype html><style>body{margin:0}#p{width:100px;height:20px;color:red}\
    @media (min-width:360px){#p{width:200px;color:green}}</style><body><div id=p></div>";

fn media_fixture(width: f32) -> EngineFrame {
    let mut frame = EngineFrame::new(crate::parse_html(MEDIA_HTML), width, 200.0);
    frame.update_frame();
    assert!(!frame.needs_style && !frame.needs_layout && !frame.doc.has_dirty_layout());
    frame
}

#[test]
fn resize_orchestration_rule_media_flip_without_viewport_units_uses_worker_lane() {
    let mut frame = media_fixture(320.0);
    frame.set_geometry_preparation_enabled(true);
    assert!(frame.settled_resize_environment());
    assert!(!super::resize_preparation::has_viewport_style_dependency(
        &frame.doc.root, 320.0, 200.0, 400.0, 200.0), "only a rule media outcome changes");
    assert!(frame.doc.stylesheet.media_outcomes_changed((320.0, 200.0), (400.0, 200.0)));
    frame.set_viewport(400.0, 200.0);
    assert!(!frame.doc.style_dirty, "the preserved aggregate leaves no style_dirty signal");
    assert!(frame.settled_resize_request,
        "a rule media flip must enter the worker lane: {}", frame.page_reuse_idle_diagnostic());
    let (_, paths) = crate::layout::resize_provenance_counts::measure(|| finish(&mut frame));
    assert_eq!(paths[0], 0, "the owner must not run a full cascade: {paths:?}");
    let cold = media_fixture(400.0);
    let id = frame.doc.get_element_by_id("p").unwrap();
    let cold_id = cold.doc.get_element_by_id("p").unwrap();
    let (live, expected) = (frame.doc.find_webcore(id).unwrap(), cold.doc.find_webcore(cold_id).unwrap());
    assert_eq!(live.layout.border_rect, expected.layout.border_rect);
    assert_eq!(live.layout.border_rect.w, 200.0);
    assert_eq!(live.style.text.color, expected.style.text.color);
}

/// While a drag keeps changing the size, each completed transaction publishes
/// its exact geometry without owner layout, and the latest size is prepared
/// next on the worker.
#[test]
fn resize_orchestration_drag_publishes_completed_size_then_prepares_latest() {
    let mut frame = fixture(320.0);
    start(&mut frame, 400.0);
    frame.set_viewport(440.0, 200.0);
    let generation = frame.doc.layout_generation;
    let deadline = Instant::now() + Duration::from_secs(10);
    while frame.doc.layout_generation == generation {
        frame.update_frame_detailed();
        assert!(Instant::now() < deadline, "the in-flight transaction never published");
        std::thread::yield_now();
    }
    assert_eq!(rect(&frame), rect(&fixture(400.0)), "the published geometry is the exact 400px layout");
    assert_eq!(frame.engine.layout_call_count(), 0, "publication runs no owner layout");
    assert!(frame.settled_resize_request, "the latest size is queued");
    frame.update_frame_detailed();
    assert!(frame.settled_resize_preparation.is_some(), "the latest size prepares on the worker");
    assert_eq!(frame.engine.layout_call_count(), 0);
    finish(&mut frame);
    assert_eq!(rect(&frame), rect(&fixture(440.0)));
}

const MEDIA_FLIP_HTML: &str = "<!doctype html><style>\
    body{margin:0;font:16px/20px sans-serif}\
    .box{width:100px;height:20px;background:red;color:black}\
    @media (max-width:1000px){.box{width:200px;height:30px;color:blue}.wrap p{font-size:20px}#hide{display:none}}\
    @media (min-width:800px){.wrap{padding:10px}}\
    .wrap>p span{font-weight:bold}\
    .cq{container-type:inline-size;width:50%}\
    @container (min-width:300px){.inner{height:40px}}\
    </style><div class=wrap><p>Text <span>bold</span></p><div class=box id=a></div>\
    <div id=hide>Hidden below 1000px</div></div><div class=cq><div class=inner>X</div></div>";

/// Flipped rules that style pseudo-elements, set `content` or sit inside a
/// container query restyle their originating elements.
const MEDIA_FLIP_PSEUDO_HTML: &str = "<!doctype html><style>\
    body{margin:0;font:16px/20px sans-serif}\
    .tag::before{content:'a';color:black}\
    @media (max-width:1000px){.tag::before{content:'narrow';color:red;display:inline-block;width:60px}\
        .tag{content:normal;padding-left:4px}}\
    @media (min-width:800px){.tag::after{content:'wide';font-weight:bold}}\
    .cq{container-type:inline-size;width:50%}\
    @media (max-width:1000px){@container (min-width:300px){.inner{height:40px;color:green}}}\
    </style><p class=tag>One</p><p class=tag>Two</p><div class=cq><div class=inner>X</div></div>";

fn media_flip_frame(width: f32) -> EngineFrame {
    media_flip_frame_of(MEDIA_FLIP_HTML, width)
}

fn media_flip_frame_of(html: &str, width: f32) -> EngineFrame {
    let mut frame = EngineFrame::new(crate::parse_html(html), width, 600.0);
    frame.update_frame();
    frame
}

fn styles_and_boxes(frame: &EngineFrame) -> Vec<(u32, String, crate::types::ComputedStyle, crate::types::Rect)> {
    let mut out = Vec::new();
    crate::Document::walk_all(&frame.doc.root, &mut |node| {
        if node.node_id != 0 && !node.is_text_node() {
            out.push((node.node_id, node.tag.clone(), node.style.as_ref().clone(), node.layout.border_rect));
        }
    });
    out
}

/// A resize that flips media rules restyles only their subjects through the
/// incremental cascade, and the result equals a cold layout at the new size.
#[test]
fn resize_media_flip_restyles_subjects_incrementally_and_matches_cold() {
    assert_media_flip_restyles_subjects_incrementally(MEDIA_FLIP_HTML);
    assert_media_flip_restyles_subjects_incrementally(MEDIA_FLIP_PSEUDO_HTML);
}

fn assert_media_flip_restyles_subjects_incrementally(html: &str) {
    let mut frame = media_flip_frame_of(html, 1200.0);
    // (width, crosses a media breakpoint from the previous width)
    for (width, flips) in [(900.0, true), (700.0, true), (1100.0, true), (1200.0, false), (950.0, true)] {
        let ((), counts) = crate::layout::resize_provenance_counts::measure(|| {
            frame.set_viewport(width, 600.0);
            frame.update_frame();
        });
        assert_eq!(counts[0], 0, "no full cascade at {width}: {counts:?}");
        assert_eq!(counts[1] >= 1, flips, "incremental cascade exactly when media flips, at {width}: {counts:?}");
        let actual = styles_and_boxes(&frame);
        let expected = styles_and_boxes(&media_flip_frame_of(html, width));
        assert_eq!(actual.len(), expected.len());
        for (a, e) in actual.iter().zip(&expected) {
            assert_eq!((a.1.as_str(), &a.3), (e.1.as_str(), &e.3), "box of {} at {width}", a.1);
            assert!(a.2 == e.2, "computed style of {} #{} differs at {width}", a.1, a.0);
        }
    }
}

/// Listeners do not refuse the incremental media-flip lane: a resize listener
/// that reads a flipped property flushes and sees the new media outcome.
#[test]
fn resize_media_flip_with_listeners_stays_incremental_and_reads_new_styles() {
    use std::sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}};
    let mut frame = media_flip_frame_of(MEDIA_FLIP_HTML, 1200.0);
    let id = frame.doc.get_element_by_id("a").unwrap();
    frame.doc.add_event_listener(id, "click", Box::new(|_, _| {}), crate::dom::events::ListenerOptions::default());
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    frame.doc.add_event_listener(crate::dom::events::WINDOW_TARGET, "resize",
        Box::new(move |_, _| { counted.fetch_add(1, Ordering::Relaxed); }), crate::dom::events::ListenerOptions::default());
    for (index, width) in [900.0, 1100.0, 700.0].into_iter().enumerate() {
        assert_eq!(frame.resize_owner_styles_refusal(false), None, "owner styles clean before {width}");
        let ((), counts) = crate::layout::resize_provenance_counts::measure(|| {
            frame.set_viewport(width, 600.0);
            frame.update_frame();
        });
        assert_eq!(calls.load(Ordering::Relaxed), index + 1);
        assert_eq!(counts[0], 0, "no full cascade at {width}: {counts:?}");
        assert!(counts[1] >= 1, "incremental cascade at {width}: {counts:?}");
        let actual = styles_and_boxes(&frame);
        let expected = styles_and_boxes(&media_flip_frame_of(MEDIA_FLIP_HTML, width));
        assert_eq!(actual.len(), expected.len());
        for (a, e) in actual.iter().zip(&expected) {
            assert_eq!((a.1.as_str(), &a.3), (e.1.as_str(), &e.3), "box of {} at {width}", a.1);
            assert!(a.2 == e.2, "computed style of {} #{} differs at {width}", a.1, a.0);
        }
    }
    let observed = Arc::new(Mutex::new(Vec::new()));
    let seen = observed.clone();
    frame.doc.add_event_listener(crate::dom::events::WINDOW_TARGET, "resize", Box::new(move |_, doc| {
        seen.lock().unwrap().push(doc.computed_style_property(id, "width"));
    }), crate::dom::events::ListenerOptions::default());
    for width in [1200.0, 900.0] {
        frame.set_viewport(width, 600.0);
        frame.update_frame();
    }
    assert_eq!(*observed.lock().unwrap(), ["100px".to_string(), "200px".to_string()], "listener reads the flipped width");
}

/// Layout dirt present before the resize (an image that arrived after the last
/// layout) is geometry, not styles: the media flip still restyles only its
/// subjects, and the dirty box is laid out with the rest.
#[test]
fn resize_media_flip_with_prior_layout_dirt_stays_incremental() {
    let mut frame = media_flip_frame_of(MEDIA_FLIP_HTML, 1200.0);
    let id = frame.doc.get_element_by_id("a").unwrap();
    for width in [900.0, 1100.0, 700.0] {
        crate::dom::mark_layout_dirty(frame.doc.get_box_by_id_mut(id).unwrap());
        assert!(crate::dom::propagate_dirty_to_root(&mut frame.doc.root, id));
        assert!(frame.doc.has_dirty_layout());
        assert_eq!(frame.resize_owner_styles_refusal(false), None, "owner styles clean before {width}");
        let ((), counts) = crate::layout::resize_provenance_counts::measure(|| {
            frame.set_viewport(width, 600.0);
            frame.update_frame();
        });
        assert_eq!(counts[0], 0, "no full cascade at {width}: {counts:?}");
        assert!(counts[1] >= 1, "incremental cascade at {width}: {counts:?}");
        assert!(!frame.doc.has_dirty_layout());
        let actual = styles_and_boxes(&frame);
        let expected = styles_and_boxes(&media_flip_frame_of(MEDIA_FLIP_HTML, width));
        assert_eq!(actual.len(), expected.len());
        for (a, e) in actual.iter().zip(&expected) {
            assert_eq!((a.1.as_str(), &a.3), (e.1.as_str(), &e.3), "box of {} at {width}", a.1);
            assert!(a.2 == e.2, "computed style of {} #{} differs at {width}", a.1, a.0);
        }
    }
}

fn long_block_html() -> String {
    let mut html = String::from("<!doctype html><style>body{margin:0;font:16px/20px sans-serif}\
        section{padding:4px 8px;margin:6px 0;background:#eef}h2{margin:4px 0;font-size:20px}</style><body><main>");
    for index in 0..60 {
        html.push_str(&format!("<section id=s{index}><h2>Part {index}</h2><p>Paragraph {index} has enough words \
            to wrap across several lines at narrow widths, so its height depends on the viewport width.</p></section>"));
    }
    html.push_str("</main></body>");
    html
}

fn viewport_first_frame(html: &str, width: f32, enabled: bool) -> EngineFrame {
    let mut frame = EngineFrame::empty(width, 300.0);
    frame.set_viewport_first_layout(enabled);
    frame.start_streaming("https://viewport-first.test/");
    frame.feed_html_chunk(html.as_bytes());
    frame.finish_loading();
    frame.update_frame();
    if !enabled { settle_viewport_first(&mut frame); }
    frame
}

fn settle_viewport_first(frame: &mut EngineFrame) -> usize {
    let mut passes = 0;
    while frame.doc.has_dirty_layout() {
        passes += 1;
        assert!(passes < 40, "viewport-first passes must converge");
        frame.update_frame();
    }
    passes
}

fn assert_visible_boxes_match(actual: &EngineFrame, cold: &EngineFrame, context: &str) {
    let viewport = crate::types::Rect::new(0.0, actual.doc.scroll_y, actual.viewport_w, actual.viewport_h);
    let cold_boxes = styles_and_boxes(cold);
    let actual_boxes = styles_and_boxes(actual);
    assert_eq!(actual_boxes.len(), cold_boxes.len());
    for (a, e) in actual_boxes.iter().zip(&cold_boxes) {
        // Containers end where deferred content starts, below the viewport;
        // every on-screen box must match within the viewport.
        let clip = |r: crate::types::Rect| {
            let top = r.y.max(viewport.y);
            (r.x, top, r.w, r.bottom().min(viewport.bottom()) - top)
        };
        let r = e.3;
        if r.y < viewport.bottom() && r.bottom() > viewport.y {
            assert_eq!(clip(a.3), clip(r), "{context}: on-screen box of {} #{}", a.1, a.0);
        }
    }
}

/// The first viewport-first pass lays out what is on screen exactly as a full
/// layout would; later passes finish the document to the full layout.
#[test]
fn viewport_first_layout_matches_cold_on_screen_then_completes_exactly() {
    let html = long_block_html();
    let mut frame = viewport_first_frame(&html, 400.0, true);
    let cold = viewport_first_frame(&html, 400.0, false);
    assert!(frame.doc.has_dirty_layout(), "content below the cutoff waits for a later pass");
    assert_visible_boxes_match(&frame, &cold, "first load");
    assert!(settle_viewport_first(&mut frame) >= 1);
    let (actual, expected) = (styles_and_boxes(&frame), styles_and_boxes(&cold));
    for (a, e) in actual.iter().zip(&expected) { assert_eq!(a.3, e.3, "final box of {} #{}", a.1, a.0); }

    // A narrowing resize lays out the viewport first, then the rest.
    frame.set_viewport(330.0, 300.0);
    frame.update_frame();
    let cold = viewport_first_frame(&html, 330.0, false);
    assert!(frame.doc.has_dirty_layout(), "resize defers content below the cutoff");
    assert_visible_boxes_match(&frame, &cold, "resize");
    settle_viewport_first(&mut frame);
    let (actual, expected) = (styles_and_boxes(&frame), styles_and_boxes(&cold));
    for (a, e) in actual.iter().zip(&expected) { assert_eq!(a.3, e.3, "final resized box of {} #{}", a.1, a.0); }
}

/// A resize while viewport-first bands are still pending keeps clean styles:
/// a media flip restyles its subjects incrementally, not the whole document.
#[test]
fn viewport_first_pending_bands_keep_media_flip_resize_incremental() {
    let mut html = String::from("<!doctype html><style>body{margin:0;font:16px/20px sans-serif}\
        section{padding:4px;margin:6px 0}@media (max-width:380px){section{color:blue}}</style><body><main>");
    for index in 0..60 { html.push_str(&format!("<section>Section {index} with enough text to wrap.</section>")); }
    html.push_str("</main></body>");
    let mut frame = viewport_first_frame(&html, 400.0, true);
    assert!(frame.doc.has_dirty_layout() && frame.progressive_band.is_some(), "bands pending");
    let ((), counts) = crate::layout::resize_provenance_counts::measure(|| {
        frame.set_viewport(360.0, 300.0);
        frame.update_frame();
    });
    assert_eq!(counts[0], 0, "no full cascade: {counts:?}");
    settle_viewport_first(&mut frame);
    let cold = viewport_first_frame(&html, 360.0, false);
    for (a, e) in styles_and_boxes(&frame).iter().zip(&styles_and_boxes(&cold)) {
        assert_eq!(a.3, e.3, "box of {} #{}", a.1, a.0);
        assert!(a.2 == e.2, "style of {} #{}", a.1, a.0);
    }
}

const BREAKPOINT_TRANSITION_HTML: &str = "<!doctype html><style>body{margin:0}\
    .b{padding:40px 100px;height:20px;transition:padding .4s linear}\
    @media (max-width:1200px){.b{padding:32px 30px}}</style><body><div class=b id=b></div>";

fn breakpoint_transitions(frame: &EngineFrame) -> Vec<(String, String, String)> {
    let id = frame.doc.get_element_by_id("b").unwrap();
    let mut states: Vec<_> = frame.doc.transition_states.get(&id).into_iter().flatten()
        .map(|state| (state.property.clone(), state.from_value.clone(), state.to_value.clone()))
        .collect();
    states.sort();
    states
}

/// A resize across a media breakpoint changes a transitioned property, so
/// CSS Transitions starts a transition from the before-change value, on the
/// owner lane and on the settled worker lane alike.
#[test]
fn resize_across_breakpoint_starts_transition_on_every_lane() {
    let expected: Vec<(String, String, String)> = [
        ("padding-bottom", "40px", "32px"), ("padding-left", "100px", "30px"),
        ("padding-right", "100px", "30px"), ("padding-top", "40px", "32px"),
    ].iter().map(|(p, f, t)| (p.to_string(), f.to_string(), t.to_string())).collect();
    let mut rects = Vec::new();
    for worker in [false, true] {
        let mut frame = EngineFrame::new(crate::parse_html(BREAKPOINT_TRANSITION_HTML), 1280.0, 600.0);
        frame.update_frame();
        frame.set_geometry_preparation_enabled(worker);
        assert!(breakpoint_transitions(&frame).is_empty());
        let prepared_before = crate::layout::resize_provenance_counts::prepared();
        let ((), counts) = crate::layout::resize_provenance_counts::measure(|| {
            frame.set_viewport(1100.0, 600.0);
            if worker {
                assert!(frame.settled_resize_request, "the worker lane must be exercised");
            }
            finish(&mut frame);
        });
        assert_eq!(breakpoint_transitions(&frame), expected, "worker lane: {worker}");
        // Frame 0 shows the start values on both lanes. The worker's private
        // document lays out the transitions' first sample, so the owner
        // neither restyles nor lays out.
        let prepared = crate::layout::resize_provenance_counts::prepared() - prepared_before;
        if worker {
            assert_eq!((counts, prepared), ([0, 0, 0], 0), "worker lane");
        } else {
            assert!(counts[0] + counts[1] >= 1 && prepared == 0, "owner lane: {counts:?}");
        }
        let id = frame.doc.get_element_by_id("b").unwrap();
        rects.push(frame.doc.find_webcore(id).unwrap().layout.border_rect);
    }
    assert_eq!(rects[0], rects[1], "both lanes publish the same first transition frame");
    assert_eq!(rects[1].h, 100.0, "the first frame lays out the start padding");
}

/// Viewport terms are computed lengths at each style change event. Pure
/// percentages still depend on layout rather than the transition history.
#[test]
fn viewport_only_resize_resamples_length_transitions_on_every_lane() {
    let html = "<!doctype html><style>body{margin:0}\
        #b{width:20vh;height:10px;padding-left:calc(10% + 5vh);\
        transition:width .4s linear,padding-left .4s linear}</style><div id=b></div>";
    let settle = |frame: &mut EngineFrame| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while frame.geometry_preparation.is_some()
            || frame.settled_resize_preparation.is_some()
            || frame.settled_resize_request
            || frame.needs_style
            || frame.needs_layout
        {
            frame.update_frame_detailed();
            assert!(Instant::now() < deadline, "viewport resize failed to settle");
            std::thread::yield_now();
        }
    };
    for (worker, media) in [(false, false), (true, false), (true, true)] {
        let mut page = html.to_owned();
        if media {
            // An unrelated media flip lets the resize preparation path
            // sample the same transitions with an unchanged target style.
            page.push_str("<style>@media (min-height: 120px) {body{background:lime}}</style>");
        }
        let mut frame = EngineFrame::new(crate::parse_html(&page), 600.0, 100.0);
        frame.update_frame();
        frame.set_geometry_preparation_enabled(worker);
        let id = frame.doc.get_element_by_id("b").unwrap();
        assert_eq!(frame.doc.prev_styles[&id]["width"], "20px");

        // Only the containing-block basis of the padding changes here.
        // Neither transitioned computed value changes.
        frame.set_viewport(620.0, 100.0);
        settle(&mut frame);
        assert!(breakpoint_transitions(&frame).is_empty(), "worker lane: {worker}");

        frame.set_viewport(620.0, 150.0);
        if media {
            assert!(frame.settled_resize_request);
        }
        settle(&mut frame);
        let transitions = breakpoint_transitions(&frame);
        assert_eq!(transitions.len(), 2, "worker: {worker}, media flip: {media}, {transitions:?}");
        assert_eq!(transitions[1], ("width".into(), "20px".into(), "30px".into()));
        let (property, from, to) = &transitions[0];
        assert_eq!(property, "padding-left");
        let from = crate::css::parse_length(from);
        let to = crate::css::parse_length(to);
        assert!(from.has_percentage() && to.has_percentage());
        assert!((from.resolve(16.0, 620.0, 16.0) - 67.0).abs() < 0.01);
        assert!((to.resolve(16.0, 620.0, 16.0) - 69.5).abs() < 0.01);
    }
}

const PAINT_BREAKPOINT_TRANSITION_HTML: &str = "<!doctype html><style>body{margin:0}\
    .b{padding:40px 100px;height:20px;background-color:rgb(200,0,0);color:rgb(0,0,0);opacity:1;\
    transition:background-color .4s linear,color .4s linear,opacity .4s linear}\
    @media (max-width:1200px){.b{padding:32px 30px;background-color:rgb(0,0,200);color:rgb(0,90,0);\
    opacity:.5}}</style><body><div class=b id=b>text</div>";

/// Transitions that start only on paint properties leave the after-change
/// geometry exact, so the settled worker publishes it and its sync starts the
/// same transitions the owner lane starts, from the before-change values.
#[test]
fn resize_across_breakpoint_with_paint_only_transitions_stays_on_the_worker_lane() {
    let mut results = Vec::new();
    for worker in [false, true] {
        let mut frame = EngineFrame::new(crate::parse_html(PAINT_BREAKPOINT_TRANSITION_HTML), 1280.0, 600.0);
        frame.update_frame();
        frame.set_geometry_preparation_enabled(worker);
        let id = frame.doc.get_element_by_id("b").unwrap();
        let prepared_before = crate::layout::resize_provenance_counts::prepared();
        let ((), counts) = crate::layout::resize_provenance_counts::measure(|| {
            frame.set_viewport(1100.0, 600.0);
            if worker {
                assert!(frame.settled_resize_request, "the worker lane must be exercised");
            }
            finish(&mut frame);
        });
        let prepared = crate::layout::resize_provenance_counts::prepared() - prepared_before;
        if worker {
            assert_eq!(counts[0], 0, "the worker cascade is published, not redone: {counts:?}");
            assert_eq!(prepared, 0, "no owner layout of a prepared cascade: {counts:?}");
        }
        let node = frame.doc.find_webcore(id).unwrap();
        results.push((breakpoint_transitions(&frame), node.layout.border_rect, node.style.clone()));
    }
    let expected: Vec<(String, String, String)> = [
        ("background-color", "rgba(200,0,0,1.0000)", "rgba(0,0,200,1.0000)"),
        ("color", "rgba(0,0,0,1.0000)", "rgba(0,90,0,1.0000)"), ("opacity", "1", "0.5"),
    ].iter().map(|(p, f, t)| (p.to_string(), f.to_string(), t.to_string())).collect();
    assert_eq!(results[0].0, expected, "owner lane");
    assert_eq!(results[1].0, results[0].0, "both lanes start the same transitions");
    assert_eq!(results[1].1, results[0].1, "both lanes publish the same geometry");
    assert!(results[1].2 == results[0].2, "both lanes publish the same styles");
}

const UNSELECTED_TRANSITION_HTML: &str = "<!doctype html><style>body{margin:0}\
    #p{padding:2vw;font-size:2vw;height:20px;opacity:1;transition:opacity .4s linear}\
    #p.faded{opacity:.5}</style><body><div id=p></div>";

/// A viewport change of properties no `transition-property` selects starts no
/// transition, so the settled worker lane publishes without an owner cascade;
/// its history refresh keeps later transitions starting from current values.
#[test]
fn resize_of_unselected_transition_properties_stays_on_the_worker_lane() {
    let mut frame = EngineFrame::new(crate::parse_html(UNSELECTED_TRANSITION_HTML), 320.0, 200.0);
    frame.update_frame();
    frame.set_geometry_preparation_enabled(true);
    let id = frame.doc.get_element_by_id("p").unwrap();
    let ((), counts) = crate::layout::resize_provenance_counts::measure(|| {
        start(&mut frame, 400.0);
        finish(&mut frame);
    });
    assert_eq!(counts[0], 0, "the worker cascade is published, not redone: {counts:?}");
    assert!(frame.doc.transition_states.is_empty());
    let cold = {
        let mut cold = EngineFrame::new(crate::parse_html(UNSELECTED_TRANSITION_HTML), 400.0, 200.0);
        cold.update_frame();
        cold
    };
    let cold_id = cold.doc.get_element_by_id("p").unwrap();
    let node = frame.doc.find_webcore(id).unwrap();
    let cold_node = cold.doc.find_webcore(cold_id).unwrap();
    assert!(node.style == cold_node.style);
    assert_eq!(node.layout.border_rect, cold_node.layout.border_rect);

    frame.doc.set_attribute(id, "class", "faded");
    frame.update_frame();
    let states: Vec<_> = frame.doc.transition_states[&id].iter()
        .map(|state| (state.property.as_str(), state.from_value.as_str(), state.to_value.as_str()))
        .collect();
    assert_eq!(states, [("opacity", "1", "0.5")]);
}

const VARIABLE_FLIP_HTML: &str = "<!doctype html><style>\
    :root{--gap:4px;--tone:rgb(200,0,0);--size:16px}\
    @media (max-width:1000px){:root{--gap:8px;--tone:rgb(0,0,200)}@keyframes narrow{to{opacity:.5}}}\
    .chain{--derived:calc(var(--gap) * 2)}\
    .uses{padding:var(--gap);color:var(--tone)}\
    .chain .leaf{margin:var(--derived)}\
    .icon::before{content:'x';color:var(--tone)}\
    .plain{border:1px solid black;font-size:var(--size)}\
    </style><body><div class=plain><section><p class=uses>text</p>\
    <div class=chain><span class=leaf>leaf</span></div></section></div>\
    <div style='width:var(--gap);height:10px'>inline</div><span class=icon>i</span>\
    <div id=quiet><b id=deep>bold</b></div></body>";

const REGISTERED_FLIP_HTML: &str = "<!doctype html><style>\
    @property --gap{syntax:'<length>';inherits:true;initial-value:0px}\
    @property --tone{syntax:'<color>';inherits:true;initial-value:black}\
    @property --pad{syntax:'<length>';inherits:false;initial-value:2px}\
    @property --wide{syntax:'<length>';inherits:true;initial-value:1vw}\
    :root{--gap:4px;--tone:rgb(200,0,0)}\
    @media (max-width:1000px){:root{--gap:0.5em;--tone:rgb(0,0,200)}.big{font-size:24px}}\
    .chain{--derived:calc(var(--gap) * 2)}\
    .uses{padding:var(--gap);color:var(--tone);margin-left:var(--wide)}\
    .chain .leaf{margin:var(--derived)}\
    .em{--pad:1em;padding-left:var(--pad)}\
    .reset{border-left:var(--pad) solid var(--tone)}\
    .icon::before{content:'x';color:var(--tone)}\
    </style><body><div class=big><p class=em>em<span class=reset>r</span></p>\
    <p class=uses>text</p><i class=reset>i</i></div>\
    <div class=chain><span class=leaf>leaf</span></div><span class=icon>i</span>\
    <div id=quiet><b id=deep>bold</b></div></body>";

/// `@property` registrations compute declared values (`em`, viewport units,
/// colors) and reset non-inherited ones on every element; a custom-property
/// media flip still restyles incrementally and equals a cold layout.
#[test]
fn resize_registered_property_flip_restyles_incrementally_and_matches_cold() {
    let registered_frame = |width: f32| {
        let mut frame = EngineFrame::new(crate::parse_html(REGISTERED_FLIP_HTML), width, 600.0);
        frame.update_frame();
        frame
    };
    let mut frame = registered_frame(1200.0);
    assert_eq!(crate::css::media_flip_variables_refusal(&frame.doc, (1200.0, 600.0), (900.0, 600.0)), None);
    for width in [900.0, 1100.0, 800.0, 950.0, 1200.0] {
        let ((), counts) = crate::layout::resize_provenance_counts::measure(|| {
            frame.set_viewport(width, 600.0);
            frame.update_frame();
        });
        assert_eq!(counts[0], 0, "no full cascade at {width}: {counts:?}");
        assert!(counts[1] >= 1, "incremental cascade at {width}: {counts:?}");
        let cold = registered_frame(width);
        let actual = styles_and_boxes(&frame);
        let expected = styles_and_boxes(&cold);
        assert_eq!(actual.len(), expected.len());
        for (a, e) in actual.iter().zip(&expected) {
            assert_eq!((a.1.as_str(), &a.3), (e.1.as_str(), &e.3), "box of {} at {width}", a.1);
            assert!(a.2 == e.2, "computed style of {} #{} differs at {width}", a.1, a.0);
        }
        let deep = frame.doc.get_element_by_id("deep").unwrap();
        let wide = frame.doc.find_webcore(deep).unwrap().style.custom_props.get("--wide").cloned();
        assert_eq!(wide, Some(format!("{}px", width / 100.0)), "registered viewport initial value at {width}");
    }
}

const ANIMATED_RESIZE_HTML: &str = "<!doctype html><style>\
    :root{--shift:10px}@media (max-width:1000px){:root{--shift:30px}.card{font-size:22px}}\
    @keyframes slide{from{margin-left:0}to{margin-left:calc(var(--shift) + 10vw)}}\
    @keyframes grow{from{width:10em}to{width:20vw}}\
    @keyframes tint{from{color:red}to{color:blue}}\
    .slide{animation:slide 10s linear -5s paused}\
    .grow{animation:grow 10s linear -2s paused;height:5vh}\
    .card{padding:1vw}.card p{animation:tint 4s linear -1s paused}\
    </style><body><div class=card><p>t</p><div class=slide>s</div></div>\
    <section class=grow>g</section><div class=card><span class=grow>i</span></div></body>";

/// Running CSS animations sample keyframes against the current viewport and
/// variable scope, so a resize keeps the incremental owner cascade; styles,
/// animated boxes and the animation set equal a cold layout at each size.
#[test]
fn resize_with_running_animations_restyles_incrementally_and_matches_cold() {
    let animated_frame = |width: f32| {
        let mut frame = EngineFrame::new(crate::parse_html(ANIMATED_RESIZE_HTML), width, 600.0);
        frame.update_frame();
        frame
    };
    let mut frame = animated_frame(1200.0);
    assert_eq!(frame.doc.active_animations.len(), 4);
    for (width, height) in [(1180.0, 600.0), (900.0, 600.0), (880.0, 500.0), (1200.0, 600.0)] {
        assert_eq!(frame.resize_owner_styles_refusal(false), None, "owner styles clean before {width}");
        let ((), counts) = crate::layout::resize_provenance_counts::measure(|| {
            frame.set_viewport(width, height);
            frame.update_frame();
        });
        assert_eq!(counts[0], 0, "no full cascade at {width}x{height}: {counts:?}");
        let mut cold = EngineFrame::new(crate::parse_html(ANIMATED_RESIZE_HTML), width, height);
        cold.update_frame();
        assert_eq!(frame.doc.active_animations.len(), cold.doc.active_animations.len());
        let actual = styles_and_boxes(&frame);
        let expected = styles_and_boxes(&cold);
        assert_eq!(actual.len(), expected.len());
        for (a, e) in actual.iter().zip(&expected) {
            assert_eq!((a.1.as_str(), &a.3), (e.1.as_str(), &e.3), "box of {} at {width}x{height}", a.1);
            assert!(a.2 == e.2, "computed style of {} #{} differs at {width}x{height}", a.1, a.0);
        }
    }
}

fn variable_flip_frame(width: f32) -> EngineFrame {
    let mut frame = EngineFrame::new(crate::parse_html(VARIABLE_FLIP_HTML), width, 600.0);
    frame.update_frame();
    frame
}

/// A resize that flips `:root` custom properties restyles only the elements
/// that use or declare them; every other element takes the new variables.
/// Styles (variables included), boxes and the computed variable on a
/// non-referencing descendant equal a cold layout at each size.
#[test]
fn resize_variable_flip_refreshes_variables_incrementally_and_matches_cold() {
    let mut frame = variable_flip_frame(1200.0);
    for width in [900.0, 1100.0, 800.0, 1200.0] {
        let ((), counts) = crate::layout::resize_provenance_counts::measure(|| {
            frame.set_viewport(width, 600.0);
            frame.update_frame();
        });
        assert_eq!(counts[0], 0, "no full cascade at {width}: {counts:?}");
        assert!(counts[1] >= 1, "incremental cascade at {width}: {counts:?}");
        let cold = variable_flip_frame(width);
        let actual = styles_and_boxes(&frame);
        let expected = styles_and_boxes(&cold);
        assert_eq!(actual.len(), expected.len());
        for (a, e) in actual.iter().zip(&expected) {
            assert_eq!((a.1.as_str(), &a.3), (e.1.as_str(), &e.3), "box of {} at {width}", a.1);
            assert!(a.2 == e.2, "computed style of {} #{} differs at {width}", a.1, a.0);
        }
        let deep = frame.doc.get_element_by_id("deep").unwrap();
        let tone = frame.doc.find_webcore(deep).unwrap().style.custom_props.get("--tone").cloned();
        assert_eq!(tone.as_deref(), Some(if width <= 1000.0 { "rgb(0,0,200)" } else { "rgb(200,0,0)" }),
            "a non-referencing descendant reads the new variable at {width}");
    }
}

/// The same local variable flip takes the settled lane when it admits the
/// resize: the owner neither cascades nor lays out, and the result equals a
/// cold layout.
#[test]
fn resize_variable_flip_prefers_the_settled_lane_and_matches_cold() {
    let html = format!("<!doctype html><style>:root{{--gap:4px}}\
        @media (max-width:1000px){{:root{{--gap:8px}}}}.uses{{padding:var(--gap)}}</style>\
        <body><p class=uses>text</p>{}</body>", "<i>plain</i>".repeat(60));
    let local_frame = |width: f32| {
        let mut frame = EngineFrame::new(crate::parse_html(&html), width, 600.0);
        frame.update_frame();
        frame
    };
    let mut owner = local_frame(1200.0);
    assert_eq!(crate::css::media_flip_variables_refusal(&owner.doc, (1200.0, 600.0), (900.0, 600.0)), None);
    assert!(owner.variable_flip_is_local((1200.0, 600.0), (900.0, 600.0)),
        "the fixture's flip restyles few enough elements for the owner lane");
    let mut frame = local_frame(1200.0);
    frame.set_geometry_preparation_enabled(true);
    for width in [900.0, 1100.0] {
        assert!(frame.settled_resize_environment());
        frame.set_viewport(width, 600.0);
        assert!(frame.settled_resize_request,
            "a local variable flip enters the settled lane at {width}: {}", frame.page_reuse_idle_diagnostic());
        let ((), counts) = crate::layout::resize_provenance_counts::measure(|| finish(&mut frame));
        assert_eq!(counts[..2], [0, 0], "no owner cascade at {width}: {counts:?}");
        let cold = local_frame(width);
        let actual = styles_and_boxes(&frame);
        let expected = styles_and_boxes(&cold);
        assert_eq!(actual.len(), expected.len());
        for (a, e) in actual.iter().zip(&expected) {
            assert_eq!((a.1.as_str(), &a.3), (e.1.as_str(), &e.3), "box of {} at {width}", a.1);
            assert!(a.2 == e.2, "computed style of {} #{} differs at {width}", a.1, a.0);
        }
    }
}

/// Keyframes defined only inside a media block take effect through animation
/// sync after an incremental media-flip restyle, without a full cascade.
#[test]
fn resize_keyframes_flip_starts_animation_without_full_cascade() {
    let html = "<!doctype html><style>.a{width:10px;height:10px;animation:grow 1s linear}\
        @media (max-width:1000px){@keyframes grow{to{width:50px}}.b{color:red}}</style>\
        <div class=a></div><p class=b>t</p>";
    let mut frame = EngineFrame::new(crate::parse_html(html), 1200.0, 600.0);
    frame.update_frame();
    assert!(frame.doc.active_animations.is_empty());
    let ((), counts) = crate::layout::resize_provenance_counts::measure(|| {
        frame.set_viewport(900.0, 600.0);
        frame.update_frame();
    });
    assert_eq!(counts[0], 0, "no full cascade: {counts:?}");
    assert_eq!(frame.doc.active_animations.len(), 1, "the newly defined keyframes animate");
}


const CONTAINER_REUSE_HTML: &str = "<!doctype html><style>body{margin:0;font:16px/20px sans-serif}\
    #panel{container-type:inline-size;width:400px}.card{padding:4px}\
    @container (min-width:300px){.card{padding:12px;color:rgb(0,0,200)}}</style>\
    <div id=panel><div class=card>card</div></div><p id=text>short</p>";

/// A geometry-only relayout that leaves every size container, state, font
/// and style input unchanged reuses the last container settlement; the
/// result equals a cold layout.
#[test]
fn geometry_only_relayout_reuses_unchanged_container_settlement() {
    let mut frame = EngineFrame::new(crate::parse_html(CONTAINER_REUSE_HTML), 800.0, 600.0);
    frame.update_frame();
    let before = crate::layout::CONTAINER_SETTLEMENT_REUSES.with(std::cell::Cell::get);
    let ((), counts) = crate::layout::resize_provenance_counts::measure(|| {
        // A relayout with no style change, as a resource arrival requests.
        let root = frame.doc.root.node_id;
        frame.doc.root.layout.layout_dirty = true;
        frame.doc.propagate_dirty_layout(root);
        frame.engine.layout(&mut frame.doc, 800.0);
    });
    assert_eq!(counts, [0, 0, 1], "a geometry-only pass");
    assert_eq!(crate::layout::CONTAINER_SETTLEMENT_REUSES.with(std::cell::Cell::get), before + 1,
        "the settlement is reused: {}", frame.engine.settlement_reuse_diagnostic(&frame.doc));
    let mut cold = EngineFrame::new(crate::parse_html(CONTAINER_REUSE_HTML), 800.0, 600.0);
    cold.update_frame();
    let (actual, expected) = (styles_and_boxes(&frame), styles_and_boxes(&cold));
    assert_eq!(actual.len(), expected.len());
    for (a, e) in actual.iter().zip(&expected) {
        assert_eq!((a.1.as_str(), &a.3), (e.1.as_str(), &e.3), "box of {}", a.1);
        assert!(a.2 == e.2, "computed style of {} differs", a.1);
    }
}

fn animated_container_frame(style_query: bool) -> (EngineFrame, std::time::Instant) {
    let extra = "#text{animation:grow 1s linear infinite}\
        @keyframes grow{from{padding-left:0}to{padding-left:40px}}";
    let query = if style_query { "@container style(--tone:dark){.card{margin-left:1px}}" } else { "" };
    let html = CONTAINER_REUSE_HTML.replace("</style>", &format!("{extra}{query}</style>"));
    let mut frame = EngineFrame::new(crate::parse_html(&html), 800.0, 600.0);
    frame.update_frame();
    assert_eq!(frame.doc.active_animations.len(), 1);
    (frame, std::time::Instant::now())
}

/// Lays out one tick; settlement inputs identify the document by address, so
/// the frame stays in place from here on.
fn tick_and_layout(frame: &mut EngineFrame, at: std::time::Instant) {
    frame.doc.tick_animations(at);
    frame.engine.layout(&mut frame.doc, 800.0);
}

/// A running animation whose values leave every size container unchanged
/// reuses the settlement on each tick; container-applied styles survive and
/// the animated value is laid out.
#[test]
fn animation_tick_reuses_unchanged_size_container_settlement() {
    let (mut frame, start) = animated_container_frame(false);
    tick_and_layout(&mut frame, start + std::time::Duration::from_millis(300));
    let before = crate::layout::CONTAINER_SETTLEMENT_REUSES.with(std::cell::Cell::get);
    tick_and_layout(&mut frame, start + std::time::Duration::from_millis(600));
    assert_eq!(crate::layout::CONTAINER_SETTLEMENT_REUSES.with(std::cell::Cell::get), before + 1,
        "the settlement is reused: {}", frame.engine.settlement_reuse_diagnostic(&frame.doc));
    let card = crate::dom::query_selector(&frame.doc.root, ".card").unwrap();
    assert_eq!(card.layout.content_rect.x - card.layout.border_rect.x, 12.0, "container-applied padding");
    let id = frame.doc.get_element_by_id("text").unwrap();
    let sampled = frame.doc.animation_overrides_for(id).unwrap().iter()
        .find(|(name, _)| name.as_str() == "padding-left")
        .and_then(|(_, value)| value.trim_end_matches("px").parse::<f32>().ok()).unwrap();
    let text = frame.doc.find_webcore(id).unwrap();
    let padding = text.layout.content_rect.x - text.layout.border_rect.x;
    assert!(sampled > 0.0 && (padding - sampled).abs() < 0.01, "animated padding {sampled} laid out as {padding}");
}

/// Style queries read computed values, so an animation keeps settling them.
#[test]
fn animation_tick_resettles_container_style_queries() {
    let (mut frame, start) = animated_container_frame(true);
    tick_and_layout(&mut frame, start + std::time::Duration::from_millis(300));
    let before = crate::layout::CONTAINER_SETTLEMENT_REUSES.with(std::cell::Cell::get);
    tick_and_layout(&mut frame, start + std::time::Duration::from_millis(600));
    assert_eq!(crate::layout::CONTAINER_SETTLEMENT_REUSES.with(std::cell::Cell::get), before);

}

/// An `inline-size` container that only grows taller (here its text wraps
/// onto more lines) answers every query as before: the settlement is reused
/// and the result equals a cold layout of the taller content.
#[test]
fn inline_size_container_height_change_reuses_container_settlement() {
    let long = "card text that is long enough to wrap onto several lines inside the panel width";
    let mut frame = EngineFrame::new(crate::parse_html(CONTAINER_REUSE_HTML), 800.0, 600.0);
    frame.update_frame();
    let card = crate::dom::query_selector(&frame.doc.root, ".card").unwrap().node_id;
    let before = crate::layout::CONTAINER_SETTLEMENT_REUSES.with(std::cell::Cell::get);
    let node = frame.doc.find_webcore_mut(card).unwrap();
    node.children[0].text = long.into();
    node.layout.layout_dirty = true;
    frame.doc.propagate_dirty_layout(card);
    frame.engine.layout(&mut frame.doc, 800.0);
    assert_eq!(crate::layout::CONTAINER_SETTLEMENT_REUSES.with(std::cell::Cell::get), before + 1);
    let mut cold = EngineFrame::new(crate::parse_html(&CONTAINER_REUSE_HTML.replace(">card<", &format!(">{long}<"))), 800.0, 600.0);
    cold.update_frame();
    let (actual, expected) = (styles_and_boxes(&frame), styles_and_boxes(&cold));
    assert_eq!(actual.len(), expected.len());
    for (a, e) in actual.iter().zip(&expected) {
        assert_eq!((a.1.as_str(), &a.3), (e.1.as_str(), &e.3), "box of {}", a.1);
        assert!(a.2 == e.2, "computed style of {} differs", a.1);
    }
}

const HELD_IMAGE_HTML: &str = "<!doctype html><style>body{margin:0}#p{width:100px;height:20px;color:red}\
    @media (min-width:360px){#p{width:200px;color:green}}</style><body><div id=p></div>\
    <img id=im src='memory:resize-held-image'><div id=after>after</div>";

/// A settled frame whose image fetch is still in flight: the decoded result
/// is already queued in the frame's image channel but not yet installed.
fn held_image_frame(width: f32) -> EngineFrame {
    use crate::types::{PendingImageResult, PendingImageTarget};
    let mut frame = EngineFrame::new(crate::parse_html(HELD_IMAGE_HTML), width, 200.0);
    let id = frame.doc.get_element_by_id("im").unwrap();
    let url = frame.doc.find_webcore(id).unwrap().resolved_src.clone();
    frame.scheduled_images.insert(format!("{:?}:#{id}:{url}", PendingImageTarget::Element));
    frame.update_frame();
    assert!(!frame.needs_style && !frame.needs_layout && !frame.doc.has_dirty_layout());
    assert!(frame.doc.find_webcore(id).unwrap().image_data.is_none() && frame.doc.image_load_errors.is_empty());
    let tx = frame.ensure_image_sender();
    frame.doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
    tx.send(PendingImageResult::Loaded { node_id: id, path: vec![], target: PendingImageTarget::Element,
        url, decoded: crate::html::DecodedImage::Raster(std::sync::Arc::new(vec![9; 4 * 30 * 50]), 30, 50) }).unwrap();
    frame.doc.images_in_flight.store(0, std::sync::atomic::Ordering::SeqCst);
    frame
}

/// An image arriving during a settled resize waits for the worker's
/// transaction instead of refusing or staling it, then installs and relays
/// out to the same result as a cold layout with the image present.
#[test]
fn resize_with_image_in_flight_stays_on_worker_lane_and_installs_after() {
    let mut frame = held_image_frame(320.0);
    frame.set_geometry_preparation_enabled(true);
    assert!(frame.doc.pending_images.is_some());
    frame.set_viewport(400.0, 200.0);
    assert!(frame.settled_resize_request,
        "an in-flight image must not refuse the worker lane: {}", frame.page_reuse_idle_diagnostic());
    let image = frame.doc.get_element_by_id("im").unwrap();
    let (mut job_seen, mut job_started) = (false, false);
    let deadline = Instant::now() + Duration::from_secs(10);
    let (_, paths) = crate::layout::resize_provenance_counts::measure(|| loop {
        let live_job = frame.settled_resize_request
            || frame.settled_resize_preparation.as_ref().is_some_and(|job| !job.retired());
        assert!(!frame.settled_resize_preparation.as_ref().is_some_and(|job| job.retired()),
            "the in-flight image must not retire the transaction");
        if live_job {
            job_seen = true;
            assert!(frame.doc.find_webcore(image).unwrap().image_data.is_none(),
                "the image installs only after the transaction");
        }
        frame.update_frame_detailed();
        job_started |= frame.settled_resize_preparation.as_ref().is_some_and(|job| !job.retired());
        if !frame.settled_resize_request && frame.settled_resize_preparation.is_none()
            && !frame.needs_style && !frame.needs_layout && frame.doc.pending_images.is_none()
            && !frame.has_pending_style_or_resource_commit()
        { break; }
        assert!(Instant::now() < deadline, "resize with an in-flight image failed to settle");
        std::thread::yield_now();
    });
    assert!(job_seen && job_started, "the worker transaction must run");
    assert_eq!(paths[..2], [0, 0], "the owner must not restyle: {paths:?}");
    assert!(frame.doc.find_webcore(image).unwrap().image_data.is_some());
    let mut cold = held_image_frame(400.0);
    for _ in 0..100 {
        if cold.doc.pending_images.is_none() && !cold.needs_layout
            && !cold.has_pending_style_or_resource_commit() { break; }
        cold.update_frame();
    }
    assert!(cold.doc.find_webcore(cold.doc.get_element_by_id("im").unwrap()).unwrap().image_data.is_some());
    let (actual, expected) = (styles_and_boxes(&frame), styles_and_boxes(&cold));
    assert_eq!(actual.len(), expected.len());
    for (a, e) in actual.iter().zip(&expected) {
        assert_eq!((a.1.as_str(), &a.3), (e.1.as_str(), &e.3), "box of {}", a.1);
        assert!(a.2 == e.2, "computed style of {} differs", a.1);
    }
    let after = |frame: &EngineFrame| frame.doc.find_webcore(frame.doc.get_element_by_id("after").unwrap())
        .unwrap().layout.border_rect.y;
    assert_eq!(after(&frame), after(&cold));
    assert!(after(&frame) >= 70.0, "the image's intrinsic height must be laid out");
}
