use super::*;
use std::{cell::RefCell, rc::Rc, time::{Duration, Instant}};

#[test]
fn ready_font_frame_settled_style_fallback_consumes_early_or_late_in_same_turn() {
    let now = Instant::now(); let _clock = inset_animation_work_tests::Clock::at(now);
    for late in [false, true] {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut frame = fixture(&mut fonts, true);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !frame.has_committed_body_layout() {
            frame.update_frame_detailed();
            assert!(Instant::now() < deadline); std::thread::yield_now();
        }
        assert!(!fonts.db().faces().any(|face| face.families.iter().any(|(name, _)| name == FAMILY)));
        let observations = Rc::new(RefCell::new(Vec::new())); let seen = observations.clone();
        let _hook = HookScope::new(move |frame, before| {
            if before != late { ready(frame); }
            seen.borrow_mut().push(before);
        });
        let generation = frame.doc.layout_generation;
        frame.needs_style = true; frame.needs_layout = true;
        frame.update_frame_detailed();
        assert_eq!(*observations.borrow(), vec![true, false], "settled owner path enters the SAME continuation");
        assert!(fonts.db().faces().any(|face| face.families.iter().any(|(name, _)| name == FAMILY)));
        assert!(frame.engine.layout_call_count() > 0 && !frame.engine.last_layout_was_hover_noop);
        assert_eq!(frame.doc.layout_generation, generation.wrapping_add(1));
        assert!(!frame.geometry_font_commit_pending && !frame.pending_resource_relayout);
        assert!(!frame.needs_style && !frame.needs_layout);
        let generation = frame.doc.layout_generation;
        frame.update_frame_detailed();
        assert_eq!(frame.doc.layout_generation, generation);
    }
}

#[test]
fn ready_font_frame_post_runtime_checkpoint_consumes_after_early_miss_in_same_turn() {
    let now = Instant::now(); let _clock = inset_animation_work_tests::Clock::at(now);
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    let mut frame = fixture(&mut fonts, true);
    let observations = Rc::new(RefCell::new(Vec::new())); let seen = observations.clone();
    let _hook = HookScope::new(move |frame, before| {
        assert_eq!(frame.engine.layout_call_count(), 0);
        assert!(!frame.geometry_font_commit_pending);
        if !before {
            // This existing hook is AFTER the early drain, BEFORE the one
            // canonical runtime sample. Only the final drain can see this face.
            assert!(!frame.engine.has_pending_fonts());
            ready(frame);
        }
        seen.borrow_mut().push(before);
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !frame.has_committed_body_layout() {
        frame.update_frame_detailed();
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(*observations.borrow(), vec![true, false]);
    assert!(fonts.db().faces().any(|face| face.families.iter().any(|(name, _)| name == FAMILY)));
    assert_eq!(frame.doc.animation_sample_time, Some(now));
    assert!(!frame.geometry_font_commit_pending && !frame.pending_resource_relayout);
    assert!(!frame.needs_style && !frame.needs_layout);
    assert!(frame.last_resource_relayout.is_some());
    let generation = frame.doc.layout_generation;
    frame.update_frame_detailed();
    assert_eq!(frame.doc.layout_generation, generation, "late result cannot leave another font relayout");
}

type Hook = Box<dyn FnMut(&mut EngineFrame, bool)>;
thread_local! { static HOOK: RefCell<Option<Hook>> = RefCell::new(None); }
pub(super) fn checkpoint(frame: &mut EngineFrame, before: bool) {
    let hook = HOOK.with(|slot| slot.borrow_mut().take());
    if let Some(mut hook) = hook {
        hook(frame, before);
        HOOK.with(|slot| *slot.borrow_mut() = Some(hook));
    }
}
struct HookScope(Option<Hook>);
impl HookScope {
    fn new(hook: impl FnMut(&mut EngineFrame, bool) + 'static) -> Self {
        Self(HOOK.with(|slot| slot.borrow_mut().replace(Box::new(hook))))
    }
}
impl Drop for HookScope { fn drop(&mut self) { HOOK.with(|slot| *slot.borrow_mut() = self.0.take()); } }

const FAMILY: &str = "FrameReadyContinuation";
const BYTES: &[u8] = include_bytes!("fixtures/fonts/VeraMono.ttf");
fn ready(frame: &mut EngineFrame) {
    frame.engine.queue_ready_font_for_test(crate::css::FontFaceDecl {
        family: FAMILY.into(), size_adjust: Some("120%".into()), ..Default::default()
    }, BYTES.to_vec());
}
fn fixture(fonts: &mut cosmic_text::FontSystem, animated: bool) -> EngineFrame {
    let mut frame = EngineFrame::new(crate::parse_html(&format!(
        "<!doctype html><style>body{{margin:0;background:white}}#probe{{font:18px/24px '{FAMILY}','Rune Cache Fixture';\
        width:180px;{}}}@keyframes fade{{from{{opacity:.5}}to{{opacity:1}}}}</style>\
        <p id=probe>First caret geometry uses installed metrics</p>",
        if animated { "animation:fade 1s linear -.5s both paused" } else { "" })), 320.0, 200.0);
    frame.engine.font_system = Some(fonts);
    frame.doc.reevaluate_stylesheet_media(320.0, 200.0);
    frame.set_initial_cascade_preparation_enabled(true);
    frame.set_geometry_preparation_enabled(true);
    frame.request_initial_body_cascade();
    frame
}

#[test]
fn ready_font_frame_late_install_fenced_and_consumed_without_second_layout() {
    let now = Instant::now(); let _clock = inset_animation_work_tests::Clock::at(now);
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    let mut frame = fixture(&mut fonts, true);
    let observations = Rc::new(RefCell::new(Vec::new()));
    let seen = observations.clone();
    let _hook = HookScope::new(move |frame, before| {
        assert_eq!(frame.engine.layout_call_count(), 0);
        assert!(!frame.doc.style_dirty && frame.doc.viewport_w == frame.viewport_w);
        if before {
            assert!(!frame.engine.has_pending_fonts(), "ordinary batch had no queued face");
            ready(frame);
        } else {
            assert!(frame.geometry_font_commit_pending && frame.pending_resource_relayout);
            assert!(!frame.has_committed_body_layout());
            assert!(frame.update_committed_pixel_paint().is_empty());
            assert!(frame.visible_geometry_checkpoint().is_none());
        }
        seen.borrow_mut().push((before, frame.doc.animation_sample_time));
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !frame.has_committed_body_layout() {
        frame.update_frame_detailed();
        assert!(Instant::now() < deadline, "initial canonical fixture must finish");
        std::thread::yield_now();
    }
    assert_eq!(observations.borrow().len(), 2, "checkpoint used once, after actual worker decline");
    assert_eq!(observations.borrow()[0].1, observations.borrow()[1].1,
        "ready drain does not sample runtime");
    assert!(fonts.db().faces().any(|face| face.families.iter().any(|(name, _)| name == FAMILY)));
    assert!(!frame.geometry_font_commit_pending && !frame.pending_resource_relayout);
    assert!(!frame.pending_resource_restyle && !frame.pending_resource_targeted_restyle);
    assert!(!frame.needs_layout && !frame.needs_style && !frame.doc.style_dirty);
    assert_eq!(frame.doc.animation_sample_time, Some(now));
    assert!(frame.last_resource_relayout.is_some());
    let mut carets = 0;
    Document::walk_all(&frame.doc.root, &mut |node| {
        for line in &node.layout.line_cache { carets += line.char_x.len(); }
    });
    assert!(carets > 10);
    let generation = frame.doc.layout_generation;
    frame.update_frame_detailed();
    assert_eq!(frame.doc.layout_generation, generation, "no leftover font batch relayout");
    assert!(!frame.geometry_font_commit_pending && !frame.pending_resource_relayout);
}

#[test]
fn ready_font_shared_commit_still_retires_worker_and_navigation_drops_receipt() {
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    let mut frame = fixture(&mut fonts, false);
    crate::css::apply_cascade_vp(&mut frame.doc.root, &frame.doc.stylesheet, None,
        16.0, 320.0, 200.0, 0, false);
    let job = frame.start_initial_geometry_preparation().expect("unchanged static initial admission");
    let cancelled = job.cancellation_probe();
    frame.geometry_preparation = Some(job);
    frame.initial_geometry_epoch = Some(frame.initial_cascade_epoch);
    ready(&mut frame);
    assert!(frame.engine.poll_pending_fonts_budgeted(32, Duration::ZERO));
    frame.note_installed_font_resources();
    assert!(cancelled());
    assert!(frame.geometry_font_commit_pending && frame.needs_layout);
    assert!(frame.update_committed_pixel_paint().is_empty());
    assert!(frame.visible_geometry_checkpoint().is_none());

    frame.engine.queue_ready_font_for_test(crate::css::FontFaceDecl {
        family: "StaleReadyNavigationFace".into(), ..Default::default()
    }, BYTES.to_vec());
    frame.load_html("<p>Replacement</p>");
    assert!(!frame.engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
    assert!(!fonts.db().faces().any(|face| face.families.iter().any(|(name, _)| name == "StaleReadyNavigationFace")));
}

fn gate_frame(source: &str, scale: f32) -> (EngineFrame, Box<crate::Renderer>) {
    let mut renderer = Box::new(crate::Renderer::from_font_system(
        crate::layout::inline_layout::cache_test_font_system(false)));
    renderer.use_tiles = false;
    let mut frame = EngineFrame::new(crate::parse_html(source), 320.0, 120.0);
    frame.engine.font_system = Some(&mut renderer.font_system);
    frame.set_device_pixel_ratio(scale);
    frame.update_frame();
    (frame, renderer)
}

fn gate_pixels(frame: &mut EngineFrame, renderer: &mut crate::Renderer, scale: f32) -> Vec<u8> {
    let mut pixels = tiny_skia::Pixmap::new((320.0 * scale) as u32, (120.0 * scale) as u32).unwrap();
    renderer.invalidate_display_list();
    renderer.render_in_viewport(&mut frame.doc, &mut pixels, scale, Some((320.0, 120.0)));
    assert!(pixels.data().chunks_exact(4).any(|p| p[3] != 0 && p[0] < 200));
    pixels.data().to_vec()
}

fn gate_snapshot(doc: &Document) -> Vec<String> {
    let mut nodes = Vec::new();
    Document::walk_all(&doc.root, &mut |node| {
        let l = &node.layout;
        nodes.push(format!("{:?}", (&node.tag, &node.text, &node.attributes, &node.style,
            (l.content_rect, l.padding_rect, l.border_rect, l.margin_rect, l.baseline),
            (l.scroll_width, l.scroll_height), (&l.box_fragments, &l.inline_runs))));
        for line in &l.line_cache {
            nodes.push(format!("{:?}", ((line.text_start, line.text_length),
                (line.x, line.y, line.width, line.height, line.ascent, line.descent),
                (&line.char_x, &line.visual_segments))));
        }
    });
    nodes
}

fn gate_metric(frame: &EngineFrame) -> f32 {
    let id = frame.doc.get_element_by_id("metric").unwrap();
    frame.doc.get_node(id).unwrap().layout.content_rect.w
}

fn gate_no_font_batch(frame: &EngineFrame) {
    assert!(!frame.geometry_font_commit_pending && !frame.pending_resource_relayout);
    assert!(!frame.pending_resource_restyle && !frame.pending_resource_targeted_restyle);
    assert!(!frame.needs_layout && !frame.needs_style);
}

#[test]
fn ready_font_frame_native_and_ordinary_deltas_are_vetoed_after_either_install() {
    let _clock = inset_animation_work_tests::Clock::at(Instant::now());
    for native in [false, true] { for scale in [1.0, 2.0] {
        // The no-font control must actually take the paint-delta path, not an
        // unrelated geometry fallback that would make the veto assertions vacuous.
        for arrival in [None, Some(false), Some(true)] {
            let target = if native {
                "<input type=button id=probe value=Go><input id=peer value=Stay>"
            } else { "<div id=probe><p>Alpha caret words</p><p style='color:blue'>Beta</p></div>" };
            let rules = if native {
                "input{display:block;width:100px;height:24px;outline:none;background:white;border:2px solid black}\
                 #probe:hover{background:#20b060;border-color:red;outline:1px solid blue}"
            } else {
                "#probe{isolation:isolate;width:140px;height:64px;border:2px solid black;background:white;color:black}\
                 #probe:hover{background:#20b060;border-color:red;color:#703090}p{margin:0}"
            };
            let source = format!("<!doctype html><style>html{{scrollbar-width:none}}\
                body{{margin:0;background:white;font:18px/24px '{FAMILY}','Rune Cache Fixture'}}\
                input{{font:inherit}}#metric{{width:10ch;height:8px;background:black}}{rules}</style>\
                {target}<div id=metric></div>");
            let (mut frame, mut renderer) = gate_frame(&source, scale);
            let _ = gate_pixels(&mut frame, &mut renderer, scale);
            let old_metric = gate_metric(&frame);
            assert!(!renderer.font_system.db().faces().any(|face|
                face.families.iter().any(|(name, _)| name == FAMILY)));
            // Warm the independent wrapper reference BEFORE font injection or
            // hover, including the same initial render/visited-style history.
            let mut reference = EngineFrame::new(crate::parse_html(&source), 320.0, 120.0);
            reference.engine.font_system = Some(&mut renderer.font_system);
            reference.set_device_pixel_ratio(scale);
            reference.update_frame();
            let _ = gate_pixels(&mut reference, &mut renderer, scale);
            assert_eq!(gate_snapshot(&frame.doc), gate_snapshot(&reference.doc));
            assert_eq!(frame.doc.layout_generation, reference.doc.layout_generation);
            let observations = Rc::new(RefCell::new(Vec::new()));
            let seen = observations.clone();
            let _hook = HookScope::new(move |frame, before| {
                if arrival.is_some_and(|late| before != late) { ready(frame); }
                seen.borrow_mut().push(before);
            });
            let id = frame.doc.get_element_by_id("probe").unwrap();
            let rect = frame.doc.get_node(id).unwrap().layout.border_rect;
            // Ordinary fixture hits the owning div border, not its text child.
            frame.mouse_move(rect.x + 1.0, rect.y + 1.0);
            assert_eq!(frame.doc.hovered_box, id);
            reference.mouse_move(rect.x + 1.0, rect.y + 1.0);
            assert_eq!(reference.doc.hovered_box, reference.doc.get_element_by_id("probe").unwrap());
            let reference_hint = NativeStatePaintSnapshot::capture(&reference.doc.root);
            let generation = frame.doc.layout_generation;
            let update = frame.update_frame_detailed();
            assert_eq!(*observations.borrow(), vec![true, false]);
            if arrival.is_none() {
                assert_eq!(frame.engine.layout_call_count(), 0);
                assert!(!update.rebuild_display_list);
                assert_eq!(update.native_control_hover_delta.is_some(), native);
                assert_eq!(update.ordinary_hover_paint_delta.is_some(), !native);
                assert_eq!(gate_metric(&frame).to_bits(), old_metric.to_bits());
            } else {
                assert!(frame.engine.layout_call_count() > 0);
                assert!(!frame.engine.last_layout_was_hover_noop && !update.hover_paint_unchanged);
                assert!(update.rebuild_display_list);
                assert!(update.native_control_hover_delta.is_none());
                assert!(update.native_control_state_paints.is_none());
                assert!(update.ordinary_hover_paint_delta.is_none());
                assert_ne!(gate_metric(&frame).to_bits(), old_metric.to_bits(),
                    "the newly installed 120% face must change real cold metrics");
                assert_eq!(frame.doc.layout_generation, generation.wrapping_add(1));
                gate_no_font_batch(&frame);
                assert!(frame.last_resource_relayout.is_some());
            }
            // Use the pre-existing synchronous wrapper, not the new owner
            // continuation. Real font arrival canonically dirties warm geometry;
            // no-arrival retains the exact incremental/visited-style history.
            if arrival.is_some() { mark_font_layout_dirty(&mut reference.doc.root); }
            reference.engine.reset_layout_call_count();
            reference.engine.layout_with_native_paint_snapshot(&mut reference.doc, 320.0,
                reference_hint.as_ref().and_then(NativeStatePaintSnapshot::layout_hint));
            assert_eq!(reference.engine.layout_call_count() > 0, arrival.is_some());
            assert_eq!(frame.doc.layout_generation, reference.doc.layout_generation);
            assert_eq!(gate_snapshot(&frame.doc), gate_snapshot(&reference.doc));
            let actual = gate_pixels(&mut frame, &mut renderer, scale);
            let expected = gate_pixels(&mut reference, &mut renderer, scale);
            assert_eq!(actual, expected, "native={native} arrival={arrival:?} DPR={scale}");
            drop(_hook);
            let generation = frame.doc.layout_generation;
            frame.update_frame_detailed();
            assert_eq!(frame.doc.layout_generation, generation, "no leftover font layout");
        }
    }}
}

#[test]
fn ready_font_frame_genuine_hover_noop_keeps_geometry_and_skips_extra_checkpoint() {
    let now = Instant::now();
    let clock = inset_animation_work_tests::Clock::at(now);
    let source = format!("<style>body{{margin:0;background:white;font:18px/24px '{FAMILY}','Rune Cache Fixture'}}\
        .row{{display:flex;width:160px;height:30px}}.row:hover{{background:blue}}\
        .row span{{display:block;width:80px;height:30px}}</style>\
        <div class=row><span id=a>Alpha</span><span id=b>Beta</span></div>");
    for pending in [false, true] {
        clock.set(now);
        let (mut frame, mut renderer) = gate_frame(&source, 1.0);
        let a = frame.doc.get_element_by_id("a").unwrap();
        let rect = frame.doc.get_node(a).unwrap().layout.border_rect;
        frame.mouse_move(rect.x + 2.0, rect.y + 2.0);
        frame.update_frame_detailed();
        let before_pixels = gate_pixels(&mut frame, &mut renderer, 1.0);
        let generation = frame.doc.layout_generation;
        let sample_time = frame.doc.animation_sample_time;
        let faces = renderer.font_system.db().len();
        let observations = Rc::new(RefCell::new(Vec::new()));
        let seen = observations.clone();
        let _hook = HookScope::new(move |_, before| seen.borrow_mut().push(before));
        if pending { ready(&mut frame); }
        let b = frame.doc.get_element_by_id("b").unwrap();
        let rect = frame.doc.get_node(b).unwrap().layout.border_rect;
        frame.mouse_move(rect.x + 2.0, rect.y + 2.0);
        assert_eq!(frame.doc.hovered_box, b);
        clock.set(now + Duration::from_millis(200));
        let update = frame.update_frame_detailed_with_visible_input_priority();
        assert!(frame.engine.last_layout_was_hover_noop && update.hover_paint_unchanged);
        assert_eq!(frame.engine.layout_call_count(), 0);
        assert_eq!(frame.doc.layout_generation, generation);
        assert_eq!(frame.doc.animation_sample_time, sample_time);
        assert!(!update.changed && !update.rebuild_display_list);
        assert!(observations.borrow().is_empty(), "None producer must not enter either checkpoint");
        assert_eq!(renderer.font_system.db().len(), faces);
        assert_eq!(frame.engine.has_pending_fonts(), pending);
        assert!(!frame.geometry_font_commit_pending && !frame.pending_resource_relayout);
        assert_eq!(gate_pixels(&mut frame, &mut renderer, 1.0), before_pixels);
        if pending {
            // An untouched queued completion remains live for ordinary polling.
            frame.last_resource_relayout = None;
            frame.update_frame_detailed();
            assert!(renderer.font_system.db().faces().any(|face|
                face.families.iter().any(|(name, _)| name == FAMILY)));
            assert!(frame.engine.layout_call_count() > 0);
            gate_no_font_batch(&frame);
        }
    }
}

#[test]
fn ready_font_frame_geometry_only_consumes_ready_result_with_exact_cold_pixels_and_cleanup() {
    let now = Instant::now(); let clock = inset_animation_work_tests::Clock::at(now);
    for scale in [1.0, 2.0] {
        clock.set(now);
        let source = format!("<!doctype html><style>html{{scrollbar-width:none}}body{{margin:0;\
            background:white;font:18px/24px '{FAMILY}','Rune Cache Fixture'}}\
            p{{margin:0;width:180px}}#metric{{width:10ch;height:8px;background:black}}</style>\
            <p>First caret geometry uses installed metrics</p><div id=metric></div>");
        let (mut frame, mut renderer) = gate_frame(&source, scale);
        let _ = gate_pixels(&mut frame, &mut renderer, scale);
        let old_metric = gate_metric(&frame);
        let generation = frame.doc.layout_generation;
        let sample_time = frame.doc.animation_sample_time;
        let overrides = frame.doc.animation_overrides.clone();
        ready(&mut frame);
        frame.needs_style = false;
        frame.needs_layout = true;
        assert!(!frame.doc.style_dirty);
        let observations = Rc::new(RefCell::new(Vec::new()));
        let seen = observations.clone();
        let _hook = HookScope::new(move |_, before| seen.borrow_mut().push(before));
        // Existing priority admits explicit layout but skips ordinary resource
        // polling: the final owner drain is the ONLY installer in this turn.
        clock.set(now + Duration::from_millis(250));
        let update = frame.update_frame_detailed_with_visible_input_priority();
        assert!(observations.borrow().is_empty(), "GeometryOnly has no style/early checkpoint");
        assert!(renderer.font_system.db().faces().any(|face|
            face.families.iter().any(|(name, _)| name == FAMILY)));
        assert_eq!(frame.doc.animation_sample_time, sample_time,
            "advanced Clock distinguishes an accidental runtime sample");
        assert_eq!(frame.doc.animation_overrides, overrides);
        assert!(frame.engine.layout_call_count() > 0 && update.rebuild_display_list);
        assert!(!update.hover_paint_unchanged && !frame.engine.last_layout_was_hover_noop);
        assert_eq!(frame.doc.layout_generation, generation.wrapping_add(1));
        assert_ne!(gate_metric(&frame).to_bits(), old_metric.to_bits());
        gate_no_font_batch(&frame);
        assert!(frame.last_resource_relayout.is_some());
        let mut reference = EngineFrame::new(crate::parse_html(&source), 320.0, 120.0);
        reference.engine.font_system = Some(&mut renderer.font_system);
        reference.set_device_pixel_ratio(scale);
        reference.update_frame();
        assert_eq!(gate_snapshot(&frame.doc), gate_snapshot(&reference.doc));
        assert_eq!(gate_pixels(&mut frame, &mut renderer, scale),
            gate_pixels(&mut reference, &mut renderer, scale));
        let mut carets = 0;
        Document::walk_all(&frame.doc.root, &mut |node| {
            carets += node.layout.line_cache.iter().map(|line| line.char_x.len()).sum::<usize>();
        });
        assert!(carets > 10);
        drop(_hook);
        let generation = frame.doc.layout_generation;
        frame.update_frame_detailed();
        assert_eq!(frame.doc.layout_generation, generation);
        gate_no_font_batch(&frame);
    }
}
