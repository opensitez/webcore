use super::*;
use crate::frame::inset_animation_work_tests::Clock;
use std::time::{Duration, Instant};

thread_local! {
    static FONT_REFRESH_GUARD_WORK: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
}

pub(super) fn record_font_refresh_guard(index: usize) {
    FONT_REFRESH_GUARD_WORK.with(|slot| {
        let mut work = slot.get(); work[index] += 1; slot.set(work);
    });
}

fn font_refresh_guard_work<T>(f: impl FnOnce() -> T) -> (T, [usize; 2]) {
    struct Restore([usize; 2]);
    impl Drop for Restore {
        fn drop(&mut self) { FONT_REFRESH_GUARD_WORK.with(|slot| slot.set(self.0)); }
    }
    let _restore = Restore(FONT_REFRESH_GUARD_WORK.with(|slot| slot.replace([0; 2])));
    let result = f();
    (result, FONT_REFRESH_GUARD_WORK.with(Cell::get))
}

#[test]
fn ready_font_receiver_gate_skips_deferred_only_guard_but_retains_live_receivers() {
    fn attempt(engine: &mut LayoutEngine, doc: &Document,
        prepared: &PreparedLayoutStyles<'_>, old_gate: bool,
    ) -> bool {
        // Same short-circuit decision as Frame; old gate is the work oracle.
        let pending = if old_gate { engine.has_pending_fonts() }
            else { engine.has_font_result_receivers() };
        pending && engine.can_refresh_owner_font_context(doc, prepared)
            && engine.poll_ready_fonts_budgeted(32, Duration::ZERO)
    }
    fn nodes(node: &WebCore) -> usize { 1 + node.children.iter().map(nodes).sum::<usize>() }
    let _clock = Clock::at(Instant::now());
    let mut fonts = inline_layout::cache_test_font_system(false);
    let (mut doc, mut engine) = fixture(&mut fonts, 320.0, 1.0);
    doc.stylesheet.parse_and_add_author("@keyframes guard{from{border-spacing:1ch}to{border-spacing:3ch}}#animated{animation:guard 2s linear -.5s both paused}");
    doc.stylesheet.rebuild_index();
    crate::css::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None, 16.0, 320.0, 240.0, 0, false);
    let inputs = engine.prepare_owner_layout_inputs(&mut doc, 320.0, OwnerLayoutMode::FullCascade, None).unwrap();
    let prepared = engine.sample_owner_layout_inputs(&mut doc, inputs, false);
    assert!(prepared.initial_font_context_applied && !prepared.animation_restore.is_empty());
    assert!(engine.pending_fonts.is_empty());
    let n = nodes(&doc.root);
    assert!(n > 10, "guard-work fixture must be nontrivial");
    let deferred = crate::css::FontFaceDecl { family: "ReceiverGateDeferred".into(),
        src: format!("local('{}')", fonts.db().faces().next().unwrap().post_script_name), ..Default::default() };
    engine.deferred_font_demands.push_back((deferred, "https://example.test/".into(), false));
    let queue = engine.deferred_font_demands.clone();
    let before = snapshot(&doc);
    let scope = inline_layout::font_paint_cache_scope(&fonts);
    let (old_changed, old_work) = font_refresh_guard_work(|| attempt(&mut engine, &doc, &prepared, true));
    assert!(!old_changed);
    assert_eq!(old_work, [1, n], "old gate performs the actual full guard traversal");
    let (changed, work) = font_refresh_guard_work(|| attempt(&mut engine, &doc, &prepared, false));
    assert!(!changed);
    assert_eq!(work, [0, 0], "deferred-only queue must skip guard entry and tree work");
    assert!(engine.has_pending_fonts() && !engine.has_font_result_receivers());
    assert_eq!(engine.deferred_font_demands, queue);
    assert_eq!(inline_layout::font_paint_cache_scope(&fonts), scope);
    assert_eq!(snapshot(&doc), before);
    assert!(engine.font_task_handles.is_empty());

    // Empty is not completed: do not suppress a live receiver merely because
    // nothing was ready on an earlier poll. Disconnect cleanup is also retained.
    let (tx, rx) = std::sync::mpsc::channel::<PendingFontResult>();
    engine.pending_fonts.push(rx);
    assert!(engine.has_font_result_receivers());
    let (changed, work) = font_refresh_guard_work(|| attempt(&mut engine, &doc, &prepared, false));
    assert!(!changed); assert_eq!(work, [1, n]);
    assert_eq!(engine.pending_fonts.len(), 1);
    assert_eq!(engine.deferred_font_demands, queue);
    drop(tx);
    let (changed, work) = font_refresh_guard_work(|| attempt(&mut engine, &doc, &prepared, false));
    assert!(!changed); assert_eq!(work, [1, n]);
    assert!(!engine.has_font_result_receivers() && engine.has_pending_fonts());
    assert_eq!(engine.deferred_font_demands, queue);

    // A delivered result still installs through the unchanged processor; it
    // does not start deferred demand. Ordinary polling later advances that queue.
    engine.queue_ready_font_for_test(face(), BYTES.to_vec());
    let (changed, work) = font_refresh_guard_work(|| attempt(&mut engine, &doc, &prepared, false));
    assert!(changed); assert_eq!(work, [1, n]);
    assert!(has_family(&fonts, FAMILY));
    assert_eq!(engine.deferred_font_demands, queue);
    crate::frame::mark_font_layout_dirty(&mut doc.root);
    engine.finish_owner_prepared_layout(&mut doc, prepared, true);
    assert!(engine.poll_pending_fonts_budgeted(32, Duration::ZERO));
    assert!(has_family(&fonts, "ReceiverGateDeferred"));
    assert!(engine.deferred_font_demands.is_empty());
}

#[test]
fn ready_font_hover_veto_completes_skipped_demand_when_new_local_source_becomes_available() {
    let _clock = Clock::at(Instant::now());
    let mut validation = fontdb::Database::new(); validation.load_font_data(BYTES.to_vec());
    let local = validation.faces().next().unwrap().post_script_name.clone();
    for arrival in [None, Some(false), Some(true)] {
        let mut fonts = inline_layout::cache_test_font_system(false);
        assert!(!fonts.db().faces().any(|face| face.post_script_name == local));
        let source = format!("<!doctype html><style>html{{scrollbar-width:none}}body{{margin:0;\
            font:18px/24px '{FAMILY}','Rune Cache Fixture'}}#probe{{width:180px;color:red}}\
            #probe:hover{{color:blue}}</style><p id=probe>Hover font demand fi 123</p>");
        let mut doc = crate::parse_html(&source); doc.reevaluate_stylesheet_media(320.0, 240.0);
        let desired = crate::css::FontFaceDecl { family: FAMILY.into(),
            src: format!("local('{local}'),url({URL})"), size_adjust: Some("170%".into()), ..Default::default() };
        doc.stylesheet.font_faces.push(desired.clone());
        let mut engine = LayoutEngine::new(); engine.font_system = Some(&mut fonts); engine.viewport_h = 240.0;
        // Existing fallback request, without any network in this fixture.
        engine.scheduled_remote_font_bindings.insert((URL.into(), desired.clone()));
        FONT_DEMAND_VISITS.with(|count| count.set(0));
        engine.layout(&mut doc, 320.0);
        let baseline_demand_visits = FONT_DEMAND_VISITS.with(Cell::get);
        assert!(baseline_demand_visits > 0);
        assert!(!has_family(&fonts, FAMILY));
        assert!(!engine.scheduled_local_font_bindings.contains(&(local.clone(), desired.clone())));
        let hint = HoverGeometrySnapshot::capture_for_native(&doc.root).unwrap();
        doc.hovered_box = doc.get_element_by_id("probe").unwrap(); doc.hover_changed = true;
        FONT_DEMAND_VISITS.with(|count| count.set(0));
        let inputs = engine.prepare_owner_layout_inputs(&mut doc, 320.0,
            OwnerLayoutMode::Styles, Some(&hint)).unwrap();
        assert!(inputs.hover_reuses_geometry);
        assert_eq!(FONT_DEMAND_VISITS.with(Cell::get), 0, "real demand was skipped for reuse");
        engine.reset_layout_call_count();
        if let Some(late) = arrival {
            if !late {
                engine.queue_ready_font_for_test(crate::css::FontFaceDecl {
                    family: "ArrivingOtherFace".into(), ..Default::default() }, BYTES.to_vec());
                assert!(engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
                crate::frame::mark_font_layout_dirty(&mut doc.root);
            }
            let prepared = engine.sample_owner_layout_inputs(&mut doc, inputs, !late);
            let before_late = FONT_DEMAND_VISITS.with(Cell::get);
            if late {
                assert_eq!(before_late, 0);
                engine.queue_ready_font_for_test(crate::css::FontFaceDecl {
                    family: "ArrivingOtherFace".into(), ..Default::default() }, BYTES.to_vec());
                assert!(engine.can_refresh_owner_font_context(&doc, &prepared));
                assert!(engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
                crate::frame::mark_font_layout_dirty(&mut doc.root);
            }
            engine.finish_owner_prepared_layout(&mut doc, prepared, late);
            let visits = FONT_DEMAND_VISITS.with(Cell::get);
            assert_eq!(visits, baseline_demand_visits, "exactly one formerly skipped collection must occur");
            if !late { assert_eq!(visits, before_late, "no repeated late collection"); }
            assert!(has_family(&fonts, FAMILY), "newly available local source must bind the referenced CSS family");
            assert!(engine.scheduled_local_font_bindings.contains(&(local.clone(), desired.clone())));
            assert!(engine.layout_call_count() > 0 && !engine.last_layout_was_hover_noop);
            // Independent font-data oracle: a family-name alias alone cannot
            // satisfy the declared 170% size adjustment for actual ch metrics.
            let raw = swash::FontRef::from_index(BYTES, 0).unwrap();
            let glyph = raw.charmap().map('0'); assert_ne!(glyph, 0);
            let units = f32::from(raw.metrics(&[]).units_per_em); assert!(units > 0.0);
            let unadjusted = raw.glyph_metrics(&[]).advance_width(glyph) / units;
            let expected = unadjusted * 1.7;
            let probe = doc.find_webcore(doc.get_element_by_id("probe").unwrap()).unwrap();
            let ratios = inline_layout::font_relative_ratios(&mut fonts, &probe.style);
            let actual = ratios.ch.expect("fixture has a real zero advance");
            let tolerance = 8.0 * f32::EPSILON * expected.abs().max(1.0);
            assert!((actual - expected).abs() <= tolerance, "loaded CSS face metric: {actual} vs {expected}");
            assert!((actual - unadjusted).abs() > 0.1 * unadjusted,
                "the desired CSS descriptor, not the unrelated arrived face, must supply metrics");
            let font_px = probe.style.font_size_px(doc.root_font_px(), doc.root_font_px());
            let ch = engine.res_len_for_style(&probe.style,
                &CssLength::FontRelative(1.0, FontRelativeUnit::Ch), font_px, 0.0, doc.root_font_px());
            assert!((ch - expected * font_px).abs() <= tolerance * font_px.max(1.0));
        } else {
            let prepared = engine.sample_owner_layout_inputs(&mut doc, inputs, false);
            engine.finish_owner_prepared_layout(&mut doc, prepared, false);
            assert_eq!(FONT_DEMAND_VISITS.with(Cell::get), 0, "no install means no extra demand traversal");
            assert_eq!(engine.layout_call_count(), 0);
            assert!(!engine.last_layout_was_hover_noop && !has_family(&fonts, FAMILY),
                "the color changed, so this is paint reuse, not a genuine no-op");
        }
        assert!(engine.font_task_handles.is_empty());
        assert_eq!(engine.fonts_in_flight.load(std::sync::atomic::Ordering::SeqCst), 0);
    }
}

#[test]
fn ready_font_owner_hover_borrowed_proof_is_vetoed_by_early_and_late_install() {
    let now = Instant::now(); let _clock = Clock::at(now);
    for late in [false, true] {
        let mut renderer = Box::new(crate::Renderer::from_font_system(inline_layout::cache_test_font_system(false)));
        let source = format!("<!doctype html><style>html{{scrollbar-width:none}}body{{margin:0;background:white;\
            font:18px/24px '{FAMILY}','Rune Cache Fixture'}}#probe{{width:180px;color:red}}#probe:hover{{color:blue}}</style>\
            <p id=probe>Borrowed hover caret words fi 123</p>");
        let mut doc = crate::parse_html(&source); doc.reevaluate_stylesheet_media(320.0, 240.0);
        let mut engine = LayoutEngine::new(); engine.font_system = Some(&mut renderer.font_system); engine.viewport_h = 240.0;
        engine.layout(&mut doc, 320.0);
        let mut reference = doc.clone(); let mut canonical = LayoutEngine::new();
        canonical.font_system = Some(&mut renderer.font_system); canonical.viewport_h = 240.0;
        canonical.layout(&mut reference, 320.0);
        let id = doc.get_element_by_id("probe").unwrap();
        let hint = HoverGeometrySnapshot::capture_for_native(&doc.root).unwrap();
        doc.hovered_box = id; doc.hover_changed = true;
        let inputs = engine.prepare_owner_layout_inputs(&mut doc, 320.0,
            OwnerLayoutMode::Styles, Some(&hint)).unwrap();
        assert!(inputs.hover_reuses_geometry, "must capture a genuine old-metric hover reuse proof");
        assert!(matches!(&inputs.hover_geometry, Some(std::borrow::Cow::Borrowed(saved)) if std::ptr::eq(*saved, &hint)));
        engine.reset_layout_call_count();
        let prepared = if late {
            engine.sample_owner_layout_inputs(&mut doc, inputs, false)
        } else {
            engine.queue_ready_font_for_test(face(), BYTES.to_vec());
            assert!(engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
            crate::frame::mark_font_layout_dirty(&mut doc.root);
            let prepared = engine.sample_owner_layout_inputs(&mut doc, inputs, true);
            assert!(!prepared.hover_reuses_geometry);
            prepared
        };
        if late {
            assert!(prepared.hover_reuses_geometry);
            engine.queue_ready_font_for_test(face(), BYTES.to_vec());
            assert!(engine.can_refresh_owner_font_context(&doc, &prepared));
            assert!(engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
            crate::frame::mark_font_layout_dirty(&mut doc.root);
        }
        engine.finish_owner_prepared_layout(&mut doc, prepared, late);
        assert!(engine.layout_call_count() > 0 && !engine.last_layout_was_hover_noop,
            "new fonts cannot publish native-only/ordinary-hover paint from old geometry");
        reference.hovered_box = id; reference.hover_changed = true;
        crate::frame::mark_font_layout_dirty(&mut reference.root);
        canonical.layout(&mut reference, 320.0);
        assert_eq!(snapshot(&doc), snapshot(&reference));
    }
}

#[test]
fn ready_font_owner_geometry_only_preserves_no_runtime_contract_and_consumes_ready_font() {
    let now = Instant::now(); let _clock = Clock::at(now);
    let mut fonts = inline_layout::cache_test_font_system(false);
    let (mut doc, mut engine) = fixture(&mut fonts, 320.0, 1.0);
    engine.layout_after_full_cascade(&mut doc, 320.0);
    let mut reference = doc.clone(); let mut canonical = LayoutEngine::new();
    canonical.font_system = Some(&mut fonts); canonical.viewport_h = 240.0;
    canonical.layout_after_full_cascade(&mut reference, 320.0);
    let sample_time = doc.animation_sample_time;
    let overrides = doc.animation_overrides.clone();
    let states = format!("{:?}", doc.active_animations);
    doc.style_dirty = true; reference.style_dirty = true;
    FONT_DEMAND_VISITS.with(|count| count.set(0));
    let inputs = engine.prepare_owner_layout_inputs(&mut doc, 320.0,
        OwnerLayoutMode::GeometryOnly, None).unwrap();
    let prepared = engine.sample_owner_layout_inputs(&mut doc, inputs, false);
    assert!(prepared.geometry_only && !prepared.initial_font_context_applied);
    engine.queue_ready_font_for_test(face(), BYTES.to_vec());
    assert!(engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
    crate::frame::mark_font_layout_dirty(&mut doc.root);
    engine.finish_owner_prepared_layout(&mut doc, prepared, true);
    assert_eq!(FONT_DEMAND_VISITS.with(Cell::get), 0);
    assert_eq!(doc.animation_sample_time, sample_time);
    assert_eq!(doc.animation_overrides, overrides);
    assert_eq!(format!("{:?}", doc.active_animations), states);
    assert!(doc.style_dirty, "geometry-only entry must not consume/recompute CSS");
    crate::frame::mark_font_layout_dirty(&mut reference.root);
    canonical.layout_no_cascade(&mut reference, 320.0);
    assert_eq!(snapshot(&doc), snapshot(&reference));
}

#[test]
fn ready_font_owner_settled_style_pass_uses_ready_ninth_result_without_recascade() {
    let now = Instant::now(); let _clock = Clock::at(now);
    let mut fonts = inline_layout::cache_test_font_system(false);
    let (mut doc, mut engine) = fixture(&mut fonts, 320.0, 1.0);
    engine.layout_after_full_cascade(&mut doc, 320.0);
    let generation = doc.layout_generation;
    for index in 0..10 {
        let face = if index == 8 { face() } else { crate::css::FontFaceDecl {
            family: format!("OwnerPrefix{index}"), ..Default::default() } };
        engine.queue_ready_font_for_test(face, BYTES.to_vec());
    }
    assert!(engine.poll_pending_fonts_budgeted(8, Duration::ZERO));
    assert!(!has_family(&fonts, FAMILY));
    crate::frame::mark_font_layout_dirty(&mut doc.root);
    let inputs = engine.prepare_owner_layout_inputs(&mut doc, 320.0, OwnerLayoutMode::Styles, None).unwrap();
    assert!(!inputs.did_cascade && !inputs.fresh_base_cascade);
    assert!(engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
    assert!(has_family(&fonts, FAMILY));
    crate::frame::mark_font_layout_dirty(&mut doc.root);
    engine.reset_layout_call_count();
    let (_, counts) = resize_provenance_counts::measure(|| engine.finish_owner_layout_inputs(&mut doc, inputs, true));
    assert_eq!(counts, [0; 3]);
    assert!(engine.layout_call_count() > 0);
    assert_eq!(doc.layout_generation, generation.wrapping_add(1));
}

#[test]
fn ready_font_post_runtime_drain_keeps_sample_events_and_matches_preinstalled_metrics() {
    let now = Instant::now(); let _clock = Clock::at(now);
    for contextual in [false, true] { for width in [240.0, 480.0] { for scale in [1.0, 2.0] {
        let mut renderer = Box::new(crate::Renderer::from_font_system(inline_layout::cache_test_font_system(false)));
        renderer.use_tiles = false;
        let (mut actual, mut engine) = fixture(&mut renderer.font_system, width, scale);
        let (mut reference, mut canonical) = fixture(&mut renderer.font_system, width, scale);
        if contextual {
            for doc in [&mut actual, &mut reference] {
                doc.stylesheet.parse_and_add_author("@keyframes context{from{border-spacing:calc(1ch + 2px);stroke-width:1ch}to{border-spacing:calc(3ch + 4px);stroke-width:3ch}}#animated{animation:context 2s linear -.5s both paused}");
                doc.stylesheet.rebuild_index();
                crate::css::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None, 16.0, width, 240.0, 0, false);
            }
        }
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        for (label, doc) in [("actual", &mut actual), ("reference", &mut reference)] {
            let id = doc.get_element_by_id("animated").unwrap(); let events = events.clone();
            doc.add_event_listener(id, "animationstart", Box::new(move |_, _| {
                events.lock().unwrap().push(label); }), Default::default());
        }
        FONT_DEMAND_VISITS.with(|count| count.set(0));
        let inputs = engine.prepare_owner_layout_inputs(&mut actual, width, OwnerLayoutMode::FullCascade, None).unwrap();
        let visits = FONT_DEMAND_VISITS.with(Cell::get); assert!(visits > 10);
        assert!(!engine.poll_ready_fonts_budgeted(32, Duration::ZERO), "early checkpoint misses");
        let prepared = engine.sample_owner_layout_inputs(&mut actual, inputs, false);
        assert_eq!(actual.animation_sample_time, Some(now));
        assert_eq!(*events.lock().unwrap(), vec!["actual"]);
        assert!(!prepared.animation_restore.is_empty());
        assert_eq!(prepared.initial_font_context_applied, contextual);
        let overrides = actual.animation_overrides.clone();
        assert!(!overrides.is_empty());
        assert!(engine.can_refresh_owner_font_context(&actual, &prepared));
        assert!(!has_family(&renderer.font_system, FAMILY));
        assert_eq!(engine.layout_call_count(), 0);
        engine.queue_ready_font_for_test(face(), BYTES.to_vec());
        assert!(engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
        assert!(has_family(&renderer.font_system, FAMILY));
        crate::frame::mark_font_layout_dirty(&mut actual.root);
        let (_, counts) = resize_provenance_counts::measure(||
            engine.finish_owner_prepared_layout(&mut actual, prepared, true));
        assert_eq!(counts, [0; 3]);
        assert_eq!(FONT_DEMAND_VISITS.with(Cell::get), visits);
        assert_eq!(actual.animation_overrides, overrides, "never re-tick/reinterpolate overrides");
        assert_eq!(actual.animation_sample_time, Some(now));
        assert_eq!(*events.lock().unwrap(), vec!["actual"]);
        crate::frame::mark_font_layout_dirty(&mut reference.root);
        canonical.layout_after_full_cascade(&mut reference, width);
        assert_eq!(*events.lock().unwrap(), vec!["actual", "reference"]);
        assert_eq!(actual.animation_overrides, reference.animation_overrides,
            "mixed-unit sample has the same canonical values with fonts installed before sampling");
        assert_eq!(snapshot(&actual), snapshot(&reference));
        let mut carets = 0;
        Document::walk_all(&actual.root, &mut |node| {
            carets += node.layout.line_cache.iter().map(|line| line.char_x.len()).sum::<usize>();
        });
        assert!(carets > 20);
        let mut a = tiny_skia::Pixmap::new((width * scale) as u32, (240.0 * scale) as u32).unwrap();
        let mut b = a.clone();
        renderer.invalidate_display_list(); renderer.render(&mut actual, &mut a, scale);
        renderer.invalidate_display_list(); renderer.render(&mut reference, &mut b, scale);
        assert_eq!(a.data(), b.data(), "context={contextual} width={width} DPR={scale}");
        assert!(a.data().chunks_exact(4).any(|p| p[3] != 0 && p[0] < 200));
    }}}
}

#[test]
fn ready_font_post_runtime_refresh_refuses_ambiguous_restore_without_touching_styles() {
    let _clock = Clock::at(Instant::now());
    for contextual in [false, true] {
        let mut fonts = inline_layout::cache_test_font_system(false);
        let (mut doc, mut engine) = fixture(&mut fonts, 320.0, 1.0);
        if contextual {
            doc.stylesheet.parse_and_add_author("@keyframes context{from{border-spacing:1ch}to{border-spacing:3ch}}#animated{animation:context 2s linear -.5s both paused}");
            doc.stylesheet.rebuild_index();
            crate::css::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None, 16.0, 320.0, 240.0, 0, false);
        }
        let inputs = engine.prepare_owner_layout_inputs(&mut doc, 320.0, OwnerLayoutMode::FullCascade, None).unwrap();
        let prepared = engine.sample_owner_layout_inputs(&mut doc, inputs, false);
        let id = prepared.animation_restore[0].0;
        let mut duplicate = WebCore::new("div"); duplicate.node_id = id;
        duplicate.style = std::sync::Arc::new(ComputedStyle::default());
        doc.root.children.push(duplicate);
        let before = snapshot(&doc);
        assert_eq!(engine.can_refresh_owner_font_context(&doc, &prepared), !contextual,
            "non-contextual scopes need no restore at all; contextual duplicate must not drain");
        assert_eq!(snapshot(&doc), before, "eligibility cannot mutate base or sampled style");
    }
}

#[test]
fn ready_font_post_runtime_empty_receiver_finishes_same_sample_without_waiting() {
    let now = Instant::now(); let _clock = Clock::at(now);
    let mut fonts = inline_layout::cache_test_font_system(false);
    let (mut doc, mut engine) = fixture(&mut fonts, 320.0, 1.0);
    let inputs = engine.prepare_owner_layout_inputs(&mut doc, 320.0, OwnerLayoutMode::FullCascade, None).unwrap();
    let prepared = engine.sample_owner_layout_inputs(&mut doc, inputs, false);
    let overrides = doc.animation_overrides.clone();
    let (_tx, rx) = std::sync::mpsc::channel::<PendingFontResult>(); engine.pending_fonts.push(rx);
    assert!(!engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
    engine.finish_owner_prepared_layout(&mut doc, prepared, false);
    assert_eq!(doc.animation_sample_time, Some(now));
    assert_eq!(doc.animation_overrides, overrides);
    assert!(engine.layout_call_count() > 0 && !has_family(&fonts, FAMILY));
    assert_eq!(engine.pending_fonts.len(), 1);
}

#[test]
fn ready_font_post_runtime_source_callback_matches_one_apply_after_same_historical_sample() {
    let now = Instant::now(); let _clock = Clock::at(now);
    let mut renderer = Box::new(crate::Renderer::from_font_system(inline_layout::cache_test_font_system(false)));
    renderer.use_tiles = false;
    let (mut actual, mut engine) = fixture(&mut renderer.font_system, 320.0, 1.0);
    let (mut reference, mut canonical) = fixture(&mut renderer.font_system, 320.0, 1.0);
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    for (label, doc) in [("actual", &mut actual), ("reference", &mut reference)] {
        doc.stylesheet.parse_and_add_author("@keyframes context{from{border-spacing:1ch}to{border-spacing:3ch}}#animated{animation:context 2s linear -.5s both paused}");
        doc.stylesheet.rebuild_index();
        crate::css::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None, 16.0, 320.0, 240.0, 0, false);
        let id = doc.get_element_by_id("animated").unwrap();
        let metric = doc.get_element_by_id("metric").unwrap(); let events = events.clone();
        doc.add_event_listener(id, "animationstart", Box::new(move |_, doc| {
            doc.set_style_property(metric, "width", "11ch");
            doc.set_text_content(metric, "Historical callback source words");
            events.lock().unwrap().push(label);
        }), Default::default());
    }
    let a = engine.prepare_owner_layout_inputs(&mut actual, 320.0, OwnerLayoutMode::FullCascade, None).unwrap();
    let a = engine.sample_owner_layout_inputs(&mut actual, a, false);
    let b = canonical.prepare_owner_layout_inputs(&mut reference, 320.0, OwnerLayoutMode::FullCascade, None).unwrap();
    let mut b = canonical.sample_owner_layout_inputs(&mut reference, b, false);
    assert_eq!(*events.lock().unwrap(), vec!["actual", "reference"]);
    assert!(!has_family(&renderer.font_system, FAMILY), "both callbacks really predate font installation");
    assert!(actual.style_dirty && reference.style_dirty);
    assert!(a.initial_font_context_applied && b.initial_font_context_applied);
    let overrides = actual.animation_overrides.clone();
    assert_eq!(overrides, reference.animation_overrides);
    engine.queue_ready_font_for_test(face(), BYTES.to_vec());
    assert!(engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
    assert!(engine.can_refresh_owner_font_context(&actual, &a));
    crate::frame::mark_font_layout_dirty(&mut actual.root);
    engine.finish_owner_prepared_layout(&mut actual, a, true);

    // Producer oracle: close the original scope, reapply the saved map with
    // the new FS, then finish geometry, without invoking any timeline method.
    crate::fonts::sync_css_face_order(&mut renderer.font_system, &reference.stylesheet.font_faces);
    crate::frame::mark_font_layout_dirty(&mut reference.root);
    crate::css::restore_animation_overrides(&mut reference.root, std::mem::take(&mut b.animation_restore));
    let root_font = reference.root_font_px();
    b.animation_restore = crate::css::apply_animation_overrides_scoped_with_context(
        &mut reference.root, &reference.animation_overrides, Some(&mut renderer.font_system),
        [320.0, 240.0], root_font);
    canonical.finish_prepared_layout(&mut reference, b);
    assert_eq!(*events.lock().unwrap(), vec!["actual", "reference"], "no callback replay");
    assert_eq!(actual.animation_sample_time, Some(now));
    assert_eq!(actual.animation_overrides, overrides);
    assert_eq!(snapshot(&actual), snapshot(&reference));
    assert_eq!(actual.style_dirty, reference.style_dirty);
    let metric = actual.get_element_by_id("metric").unwrap();
    assert_eq!(actual.get_style_property(metric, "width").as_deref(), Some("11ch"));
    assert!(actual.text_content(metric).contains("Historical callback"));
    let mut a = tiny_skia::Pixmap::new(320, 240).unwrap(); let mut b = a.clone();
    renderer.invalidate_display_list(); renderer.render(&mut actual, &mut a, 1.0);
    renderer.invalidate_display_list(); renderer.render(&mut reference, &mut b, 1.0);
    assert_eq!(a.data(), b.data());
}

const FAMILY: &str = "ReadyContinuationFace";
const URL: &str = "https://example.test/ready-continuation.ttf";
const BYTES: &[u8] = include_bytes!("../tests/fixtures/fonts/VeraMono.ttf");

fn face() -> crate::css::FontFaceDecl {
    crate::css::FontFaceDecl { family: FAMILY.into(), src: format!("url({URL})"),
        size_adjust: Some("120%".into()), ascent_override: Some("90%".into()), ..Default::default() }
}

fn fixture(fonts: &mut cosmic_text::FontSystem, width: f32, scale: f32) -> (Document, LayoutEngine) {
    let mut doc = crate::parse_html(&format!("<!doctype html><style>\
        html{{scrollbar-width:none}}body{{margin:0;background:white;color:black;\
        font:18px/24px '{FAMILY}','Rune Cache Fixture'}}p{{margin:0;width:80%}}\
        #metric{{width:12ch;height:2ex}}#grid{{display:grid;grid-template-columns:1fr 1fr}}\
        #flex{{display:flex;flex-wrap:wrap}}input,select{{font:inherit}}\
        @keyframes grow{{from{{width:5ch}}to{{width:15ch}}}}\
        #animated{{height:20px;background:red;animation:grow 2s linear -.5s both paused}}\
        </style><p>Caret fi 123 ordinary wrapping words</p><div id=grid><div id=flex>\
        <span>Mixed abc</span><span dir=rtl>&#x5D0;&#x5D1;&#x5D2; 123</span></div><table><tr><td>Table words</td></tr></table></div>\
        <input value='Control label'><select><option>Selection</option></select>\
        <div id=metric></div><div id=animated></div>"));
    doc.reevaluate_stylesheet_media(width, 240.0);
    doc.stylesheet.font_faces.push(face());
    crate::css::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None, 16.0, width, 240.0, 0, false);
    let mut engine = LayoutEngine::new();
    engine.font_system = Some(fonts);
    engine.viewport_w = width; engine.viewport_h = 240.0; engine.scale = scale;
    engine.font_request_started.insert(face(), Instant::now());
    engine.scheduled_remote_font_bindings.insert((URL.into(), face()));
    (doc, engine)
}

fn has_family(fonts: &cosmic_text::FontSystem, family: &str) -> bool {
    fonts.db().faces().any(|face| face.families.iter().any(|(name, _)| name == family))
}

fn snapshot(doc: &Document) -> Vec<String> {
    let mut out = Vec::new();
    Document::walk_all(&doc.root, &mut |node| {
        let l = &node.layout;
        out.push(format!("{:?}", (&node.tag, &node.text, &node.attributes, &node.style,
            (l.content_rect, l.padding_rect, l.border_rect, l.margin_rect, l.baseline),
            (l.scroll_width, l.scroll_height, l.abs_static_x, l.abs_static_y),
            (&l.box_fragments, &l.inline_runs))));
        for line in &l.line_cache {
            out.push(format!("{:?}", ((line.text_start, line.text_length),
                (line.x, line.y, line.width, line.height, line.ascent, line.descent),
                (&line.char_x, &line.visual_segments))));
        }
    });
    out
}

#[test]
fn ready_font_continuation_before_runtime_matches_normal_install_without_recascade() {
    let now = Instant::now(); let _clock = Clock::at(now);
    for width in [240.0, 480.0] { for scale in [1.0, 2.0] {
        let mut renderer = Box::new(crate::Renderer::from_font_system(inline_layout::cache_test_font_system(false)));
        renderer.use_tiles = false;
        let (mut actual, mut engine) = fixture(&mut renderer.font_system, width, scale);
        let (mut reference, mut canonical) = fixture(&mut renderer.font_system, width, scale);
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        for (label, doc) in [("actual", &mut actual), ("reference", &mut reference)] {
            let id = doc.get_element_by_id("animated").unwrap();
            let events = events.clone();
            doc.add_event_listener(id, "animationstart", Box::new(move |_, _| {
                events.lock().unwrap().push(label); }), Default::default());
        }
        assert!(!engine.poll_pending_fonts_budgeted(32, Duration::ZERO));
        FONT_DEMAND_VISITS.with(|count| count.set(0));
        let inputs = engine.prepare_owner_layout_inputs(&mut actual, width, OwnerLayoutMode::FullCascade, None).unwrap();
        let demand_visits = FONT_DEMAND_VISITS.with(Cell::get);
        assert!(demand_visits > 10);
        assert!(actual.animation_sample_time.is_none());
        assert!(events.lock().unwrap().is_empty());
        engine.queue_ready_font_for_test(face(), BYTES.to_vec());
        assert!(engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
        assert!(has_family(&renderer.font_system, FAMILY));
        assert_eq!(engine.layout_call_count(), 0);
        assert!(!actual.style_dirty && engine.last_cascade_vw == width);
        crate::frame::mark_font_layout_dirty(&mut actual.root);
        let (_, counts) = resize_provenance_counts::measure(|| engine.finish_owner_layout_inputs(&mut actual, inputs, true));
        assert_eq!(counts, [0; 3], "resume performs no new CSS preparation");
        assert_eq!(FONT_DEMAND_VISITS.with(Cell::get), demand_visits, "no repeated font-demand walk");
        crate::frame::mark_font_layout_dirty(&mut reference.root);
        canonical.layout_after_full_cascade(&mut reference, width);
        assert_eq!(snapshot(&actual), snapshot(&reference));
        assert_eq!(actual.animation_sample_time, Some(now));
        assert_eq!(actual.animation_overrides, reference.animation_overrides);
        assert_eq!(*events.lock().unwrap(), vec!["actual", "reference"]);
        let mut carets = 0;
        Document::walk_all(&actual.root, &mut |node| {
            for line in &node.layout.line_cache { carets += line.char_x.len(); }
        });
        assert!(carets > 20);
        let id = actual.get_element_by_id("metric").unwrap();
        assert!(actual.find_webcore(id).unwrap().layout.content_rect.w > 50.0);
        let mut a = tiny_skia::Pixmap::new((width * scale) as u32, (240.0 * scale) as u32).unwrap();
        let mut b = a.clone();
        renderer.invalidate_display_list(); renderer.render(&mut actual, &mut a, scale);
        renderer.invalidate_display_list(); renderer.render(&mut reference, &mut b, scale);
        assert_eq!(a.data(), b.data(), "width={width} scale={scale}");
        assert!(a.data().chunks_exact(4).any(|p| p[3] != 0 && p[0] < 200));
    }}
}

#[test]
fn ready_font_continuation_distinguishes_fallback_metrics_and_counts_whole_transaction() {
    fn metrics(doc: &Document) -> [f32; 3] {
        let metric = doc.find_webcore(doc.get_element_by_id("metric").unwrap()).unwrap();
        let animated = doc.find_webcore(doc.get_element_by_id("animated").unwrap()).unwrap();
        [metric.layout.content_rect.w, metric.layout.content_rect.h, animated.layout.content_rect.w]
    }
    let now = Instant::now();
    let _clock = Clock::at(now);
    for width in [240.0, 480.0] { for scale in [1.0, 2.0] {
        let mut renderer = Box::new(crate::Renderer::from_font_system(inline_layout::cache_test_font_system(false)));
        renderer.use_tiles = false;
        assert!(!has_family(&renderer.font_system, FAMILY));
        assert!(has_family(&renderer.font_system, "Rune Cache Fixture"));
        let (mut fallback, mut old_engine) = fixture(&mut renderer.font_system, width, scale);
        let (mut actual, mut engine) = fixture(&mut renderer.font_system, width, scale);
        let (mut reference, mut canonical) = fixture(&mut renderer.font_system, width, scale);

        // A real canonical layout with only the old fallback installed. Record
        // numeric results NOW, before any owner can install the adjusted face.
        old_engine.layout_after_full_cascade(&mut fallback, width);
        assert!(!has_family(&renderer.font_system, FAMILY));
        let old_metrics = metrics(&fallback);
        assert!(old_metrics.iter().all(|value| value.is_finite() && *value > 0.0));
        assert_eq!(fallback.animation_sample_time, Some(now));

        // Count the ENTIRE prepare/checkpoint/resume transaction, not only the
        // zero-work resume tail. Fixture construction/cascade is shared setup.
        let (_, late_counts) = resize_provenance_counts::measure(|| {
            assert!(!has_family(&renderer.font_system, FAMILY));
            let inputs = engine.prepare_owner_layout_inputs(&mut actual, width, OwnerLayoutMode::FullCascade, None).unwrap();
            assert_eq!(engine.layout_call_count(), 0);
            assert!(actual.animation_sample_time.is_none());
            assert!(!has_family(&renderer.font_system, FAMILY));
            engine.queue_ready_font_for_test(face(), BYTES.to_vec());
            assert!(engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
            assert!(has_family(&renderer.font_system, FAMILY));
            crate::frame::mark_font_layout_dirty(&mut actual.root);
            engine.finish_owner_layout_inputs(&mut actual, inputs, true);
        });

        // Same-owner reference avoids unrelated cross-FontSystem glyph IDs.
        // Crucially the adjusted family exists BEFORE normal preparation starts.
        assert!(has_family(&renderer.font_system, FAMILY));
        assert!(canonical.last_cascade_vw.is_nan());
        assert!(reference.animation_sample_time.is_none());
        let (_, normal_counts) = resize_provenance_counts::measure(|| {
            crate::frame::mark_font_layout_dirty(&mut reference.root);
            canonical.layout_after_full_cascade(&mut reference, width);
        });
        assert_eq!(normal_counts, [1, 0, 0], "one full preparation, not a vacuous zero oracle");
        assert_eq!(late_counts, normal_counts,
            "whole late prepare+resume has exactly normal CSS preparation decisions");
        assert_eq!(snapshot(&actual), snapshot(&reference));
        assert_eq!(actual.animation_sample_time, Some(now));
        assert_eq!(actual.animation_overrides, reference.animation_overrides);
        let installed_metrics = metrics(&reference);
        assert_eq!(metrics(&actual), installed_metrics);
        assert!(installed_metrics.iter().all(|value| value.is_finite() && *value > 0.0));
        for (index, label) in ["12ch width", "2ex height", "paused animated ch width"].into_iter().enumerate() {
            assert_ne!(old_metrics[index].to_bits(), installed_metrics[index].to_bits(),
                "size-adjusted installed font must change actual {label}: width={width} scale={scale}");
        }
    }}
}

#[test]
fn ready_font_continuation_empty_receiver_proceeds_and_later_result_remains_live() {
    let _clock = Clock::at(Instant::now());
    let mut fonts = inline_layout::cache_test_font_system(false);
    let (mut doc, mut engine) = fixture(&mut fonts, 320.0, 1.0);
    let (tx, rx) = std::sync::mpsc::channel(); engine.pending_fonts.push(rx);
    let inputs = engine.prepare_owner_layout_inputs(&mut doc, 320.0, OwnerLayoutMode::FullCascade, None).unwrap();
    assert!(!engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
    engine.finish_owner_layout_inputs(&mut doc, inputs, false);
    assert!(engine.layout_call_count() > 0 && !has_family(&fonts, FAMILY));
    assert_eq!(engine.pending_fonts.len(), 1);
    let now = Instant::now();
    tx.send(PendingFontResult { faces: vec![face()], url: URL.into(),
        bytes: Some(std::sync::Arc::new(BYTES.to_vec())), prepared_faces: None,
        requested_at: now, completed_at: now }).unwrap();
    assert!(engine.poll_pending_fonts_budgeted(32, Duration::ZERO));
    assert!(has_family(&fonts, FAMILY));
}

fn failed(engine: &mut LayoutEngine, face: crate::css::FontFaceDecl, at: Instant) {
    engine.font_request_started.insert(face.clone(), at);
    engine.font_request_pages.insert(URL.into(), "https://example.test/".into());
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(PendingFontResult { faces: vec![face], url: URL.into(), bytes: None,
        prepared_faces: None, requested_at: at, completed_at: at }).unwrap();
    drop(tx); engine.pending_fonts.push(rx);
}

#[test]
fn ready_font_retry_expiry_is_rechecked_at_normal_poll_and_demand_boundary() {
    for (display, limit) in [("optional", Duration::from_millis(101)),
        ("fallback", Duration::from_millis(3001))] {
        for via_demand in [false, true] {
            let start = Instant::now(); let clock = Clock::at(start);
            let mut fonts = inline_layout::cache_test_font_system(false);
            let mut engine = LayoutEngine::new(); engine.font_system = Some(&mut fonts);
            let mut retry = face(); retry.display = Some(display.into());
            retry.src = format!("url({URL}),local('{}')",
                fonts.db().faces().next().unwrap().post_script_name);
            failed(&mut engine, retry.clone(), start);
            assert!(!engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
            assert_eq!(engine.deferred_font_demands.len(), 1);
            assert!(engine.deferred_font_demands.front().unwrap().2);
            assert!(!has_family(&fonts, FAMILY));
            clock.set(start + limit);
            if via_demand { engine.load_font_faces(&[retry], "https://example.test/", ""); }
            else { assert!(!engine.poll_pending_fonts_budgeted(32, Duration::ZERO)); }
            assert!(!has_family(&fonts, FAMILY), "expired {display} retry cannot install local alias");
            assert!(engine.deferred_font_demands.is_empty() && engine.font_task_handles.is_empty());
        }
    }
}

#[test]
fn ready_font_retry_uses_existing_queue_but_ordinary_deferred_demand_keeps_policy() {
    let start = Instant::now(); let clock = Clock::at(start);
    let mut fonts = inline_layout::cache_test_font_system(false);
    let mut engine = LayoutEngine::new(); engine.font_system = Some(&mut fonts);
    let mut retry = face(); retry.display = Some("optional".into());
    retry.src = format!("url({URL}),local('{}')",
        fonts.db().faces().next().unwrap().post_script_name);
    failed(&mut engine, retry.clone(), start);
    assert!(!engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
    assert!(engine.font_task_handles.is_empty());
    assert!(engine.poll_pending_fonts_budgeted(32, Duration::ZERO), "unexpired normal retry installs via canonical loader");
    assert!(has_family(&fonts, FAMILY));

    let ordinary = crate::css::FontFaceDecl { family: "OrdinaryDeferredFace".into(), ..retry };
    engine.font_request_started.insert(ordinary.clone(), start);
    engine.deferred_font_demands.push_back((ordinary, "https://example.test/".into(), false));
    clock.set(start + Duration::from_secs(4));
    assert!(engine.poll_pending_fonts_budgeted(32, Duration::ZERO));
    assert!(has_family(&fonts, "OrdinaryDeferredFace"), "new policy applies only to deferred retries");
}

#[test]
fn ready_font_prepared_metadata_current_binding_display_and_navigation_guards() {
    let mut fonts = inline_layout::cache_test_font_system(false);
    let mut engine = LayoutEngine::new(); engine.font_system = Some(&mut fonts);
    let mut validation = fontdb::Database::new(); validation.load_font_data(BYTES.to_vec());
    let prepared: Vec<_> = validation.faces().cloned().collect(); assert!(!prepared.is_empty());
    let current = crate::css::FontFaceDecl { family: "LatestReadyBinding".into(), ..face() };
    engine.pending_font_bindings.insert(URL.into(), vec![current]);
    let now = Instant::now(); let (tx, rx) = std::sync::mpsc::channel();
    tx.send(PendingFontResult { faces: vec![face()], url: URL.into(),
        bytes: Some(std::sync::Arc::new(b"notfont".to_vec())), prepared_faces: Some(prepared),
        requested_at: now, completed_at: now }).unwrap(); drop(tx); engine.pending_fonts.push(rx);
    assert!(engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
    assert!(has_family(&fonts, "LatestReadyBinding") && !has_family(&fonts, FAMILY));
    let expired = crate::css::FontFaceDecl { display: Some("optional".into()), ..face() };
    let (tx, rx) = std::sync::mpsc::channel();
    tx.send(PendingFontResult { faces: vec![expired], url: "https://example.test/expired".into(),
        bytes: Some(std::sync::Arc::new(BYTES.to_vec())), prepared_faces: None,
        requested_at: now, completed_at: now + Duration::from_millis(101) }).unwrap();
    drop(tx); engine.pending_fonts.push(rx);
    assert!(!engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
    engine.queue_ready_font_for_test(face(), BYTES.to_vec()); engine.reset_document_font_requests();
    assert!(!engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
    assert!(!has_family(&fonts, FAMILY));
}

#[test]
fn ready_font_result_limit_does_not_prioritize_or_start_more_work() {
    let mut fonts = inline_layout::cache_test_font_system(false);
    let mut engine = LayoutEngine::new(); engine.font_system = Some(&mut fonts);
    for index in 0..10 { engine.queue_ready_font_for_test(crate::css::FontFaceDecl {
        family: format!("ReadyLimit{index}"), ..Default::default() }, BYTES.to_vec()); }
    assert!(engine.poll_ready_fonts_budgeted(8, Duration::ZERO));
    assert!(has_family(&fonts, "ReadyLimit7") && !has_family(&fonts, "ReadyLimit8"));
    assert!(engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
    assert!(has_family(&fonts, "ReadyLimit9"));
    assert!(engine.font_task_handles.is_empty());
}

#[test]
fn ready_font_late_install_resynchronizes_duplicate_family_authored_order() {
    fn run(late: bool, post_runtime: bool) -> Vec<String> {
        let mut fonts = inline_layout::cache_test_font_system(false);
        let (mut doc, mut engine) = fixture(&mut fonts, 320.0, 1.0);
        let first = crate::css::FontFaceDecl { src: "url(https://example.test/first.ttf)".into(),
            feature_settings: Some("\"liga\" 0".into()), ..face() };
        let last = crate::css::FontFaceDecl { src: "url(https://example.test/last.ttf)".into(),
            feature_settings: Some("\"liga\" 1".into()), ..face() };
        doc.stylesheet.font_faces = vec![first.clone(), last.clone()];
        for (url, face) in [("https://example.test/first.ttf", &first),
            ("https://example.test/last.ttf", &last)] {
            engine.font_request_started.insert(face.clone(), Instant::now());
            engine.scheduled_remote_font_bindings.insert((url.into(), face.clone()));
        }
        let mut inputs = late.then(|| engine.prepare_owner_layout_inputs(&mut doc, 320.0, OwnerLayoutMode::FullCascade, None).unwrap());
        let prepared = post_runtime.then(|| engine.sample_owner_layout_inputs(
            &mut doc, inputs.take().unwrap(), false));
        let now = Instant::now(); let (tx, rx) = std::sync::mpsc::channel();
        // Arrival order is the opposite of authored order.
        for (url, face) in [("https://example.test/last.ttf", last),
            ("https://example.test/first.ttf", first)] {
            tx.send(PendingFontResult { faces: vec![face], url: url.into(),
                bytes: Some(std::sync::Arc::new(BYTES.to_vec())), prepared_faces: None,
                requested_at: now, completed_at: now }).unwrap();
        }
        drop(tx); engine.pending_fonts.push(rx);
        if late { assert!(engine.poll_ready_fonts_budgeted(32, Duration::ZERO)); }
        else { assert!(engine.poll_pending_fonts_budgeted(32, Duration::ZERO)); }
        crate::frame::mark_font_layout_dirty(&mut doc.root);
        if let Some(prepared) = prepared {
            assert!(engine.can_refresh_owner_font_context(&doc, &prepared));
            engine.finish_owner_prepared_layout(&mut doc, prepared, true);
        } else {
            let inputs = inputs.unwrap_or_else(|| engine.prepare_owner_layout_inputs(&mut doc, 320.0, OwnerLayoutMode::FullCascade, None).unwrap());
            engine.finish_owner_layout_inputs(&mut doc, inputs, late);
        }
        let attrs = cosmic_text::Attrs::new().family(cosmic_text::Family::Name(FAMILY));
        let faces = crate::fonts::matching_family_faces(&mut fonts, &attrs);
        assert_eq!(faces.len(), 2, "both authored duplicate-family registrations must participate");
        let result: Vec<_> = faces.iter().map(|face| {
            let mut attrs = cosmic_text::Attrs::new();
            face.apply_feature_defaults(&mut attrs);
            format!("{:?}", attrs.font_features)
        }).collect();
        assert_ne!(result[0], result[1], "fixture must distinguish declaration precedence");
        result
    }
    let _clock = Clock::at(Instant::now());
    let expected = run(false, false);
    assert_eq!(run(true, false), expected);
    assert_eq!(run(true, true), expected);
}

#[test]
fn ready_font_continuation_source_mutating_runtime_callback_matches_normal_install() {
    type Trace = std::sync::Arc<std::sync::Mutex<Vec<(String, String, u64, bool)>>>;
    fn attach(doc: &mut Document) -> Trace {
        let trace = Trace::default();
        let animated = doc.get_element_by_id("animated").unwrap();
        let metric = doc.get_element_by_id("metric").unwrap();
        for name in ["animationstart", "animationiteration", "animationend"] {
            let trace = trace.clone();
            doc.add_event_listener(animated, name, Box::new(move |event, doc| {
                if event.event_type == "animationstart" {
                    // Mutate source through DOM/CSSOM, not a prepared style or raw tree.
                    assert!(doc.get_element_by_id("callback-added").is_none(),
                        "the mutating callback must execute exactly once");
                    doc.set_style_property(metric, "width", "11ch");
                    doc.set_text_content(metric, "Callback caret fi 123 wrapping words ");
                    let child = doc.create_element("span");
                    doc.set_attribute(child, "id", "callback-added");
                    doc.set_style_property(child, "font-family", FAMILY);
                    doc.set_text_content(child, "added glyphs 456");
                    doc.append_child(metric, child);
                    assert!(doc.style_dirty, "canonical mutation must request later CSS work");
                }
                trace.lock().unwrap().push((event.event_type.clone(),
                    event.animation_name.clone(), event.elapsed_time.to_bits(), doc.style_dirty));
            }), Default::default());
        }
        trace
    }
    fn dirty(doc: &Document) -> ((bool, bool, bool, bool), Vec<(bool, bool, bool)>) {
        let mut nodes = Vec::new();
        Document::walk_all(&doc.root, &mut |node| {
            nodes.push((node.layout.layout_dirty, node.layout.intrinsic_dirty,
                node.has_dirty_layout_descendant));
        });
        ((doc.style_dirty, doc.hover_changed, doc.native_state_dirty,
            doc.needs_animation_frame), nodes)
    }
    let now = Instant::now();
    let _clock = Clock::at(now);
    for width in [240.0, 480.0] { for scale in [1.0, 2.0] {
        // Same owner avoids unrelated font/shape-key identity differences.
        let mut renderer = Box::new(crate::Renderer::from_font_system(
            inline_layout::cache_test_font_system(false)));
        renderer.use_tiles = false;
        let (mut actual, mut engine) = fixture(&mut renderer.font_system, width, scale);
        let (mut reference, mut canonical) = fixture(&mut renderer.font_system, width, scale);
        let actual_trace = attach(&mut actual);
        let reference_trace = attach(&mut reference);
        assert!(!engine.poll_pending_fonts_budgeted(32, Duration::ZERO));
        FONT_DEMAND_VISITS.with(|count| count.set(0));
        let inputs = engine.prepare_owner_layout_inputs(&mut actual, width, OwnerLayoutMode::FullCascade, None).unwrap();
        let demand_visits = FONT_DEMAND_VISITS.with(Cell::get);
        assert!(demand_visits > 10);
        assert!(actual_trace.lock().unwrap().is_empty());
        assert!(actual.animation_sample_time.is_none());
        assert_eq!(engine.layout_call_count(), 0);
        assert!(!has_family(&renderer.font_system, FAMILY));
        engine.queue_ready_font_for_test(face(), BYTES.to_vec());
        assert!(engine.poll_ready_fonts_budgeted(32, Duration::ZERO));
        assert!(has_family(&renderer.font_system, FAMILY));
        assert!(actual_trace.lock().unwrap().is_empty(), "installation cannot run callback");
        crate::frame::mark_font_layout_dirty(&mut actual.root);
        let (_, counts) = resize_provenance_counts::measure(||
            engine.finish_owner_layout_inputs(&mut actual, inputs, true));
        assert_eq!(counts, [0; 3], "callback must not restart CSS preparation in continuation");
        assert_eq!(FONT_DEMAND_VISITS.with(Cell::get), demand_visits);

        // Normal pre-install reference: identical installed owner environment is
        // already present before its demand/runtime/geometry preparation begins.
        crate::frame::mark_font_layout_dirty(&mut reference.root);
        canonical.layout_after_full_cascade(&mut reference, width);
        assert_eq!(*actual_trace.lock().unwrap(), *reference_trace.lock().unwrap());
        let trace = actual_trace.lock().unwrap();
        assert_eq!(trace.len(), 1, "one start event, no replay or duplicate mutation");
        assert_eq!(trace[0].0, "animationstart");
        assert_eq!(trace[0].1, "grow");
        assert!(trace[0].3, "observe dirty source inside the real callback");
        drop(trace);
        assert_eq!(actual.animation_sample_time, Some(now));
        assert_eq!(actual.animation_sample_time, reference.animation_sample_time);
        assert_eq!(actual.animation_overrides, reference.animation_overrides);
        assert_eq!(actual.layout_generation, reference.layout_generation);
        assert_eq!(snapshot(&actual), snapshot(&reference), "callback geometry/carets/styles");
        assert_eq!(dirty(&actual), dirty(&reference), "retain canonical dirty-flag semantics");
        for doc in [&actual, &reference] {
            let metric = doc.get_element_by_id("metric").unwrap();
            let added = doc.get_element_by_id("callback-added").unwrap();
            assert_eq!(doc.get_style_property(metric, "width").as_deref(), Some("11ch"));
            assert_eq!(doc.text_content(added), "added glyphs 456");
            assert!(doc.text_content(metric).contains("Callback caret fi 123"));
            let mut caret_positions = 0;
            // Newly inserted text may require a later canonical cascade; do
            // not invent one or require its style to resolve in this callback.
            Document::walk_all(&doc.root, &mut |node| {
                caret_positions += node.layout.line_cache.iter().map(|line| line.char_x.len()).sum::<usize>();
            });
            assert!(caret_positions > 20, "exact caret comparison must contain real shaped text");
        }
        let mut a = tiny_skia::Pixmap::new((width * scale) as u32, (240.0 * scale) as u32).unwrap();
        let mut b = a.clone();
        renderer.invalidate_display_list();
        renderer.render(&mut actual, &mut a, scale);
        renderer.invalidate_display_list();
        renderer.render(&mut reference, &mut b, scale);
        assert_eq!(a.data(), b.data(), "callback pixels width={width}, scale={scale}");
        assert!(a.data().chunks_exact(4).any(|p| p[3] != 0 && p[0] < 200));
        assert_eq!(dirty(&actual), dirty(&reference), "render must preserve parity too");
        assert_eq!(actual_trace.lock().unwrap().len(), 1);
        assert_eq!(reference_trace.lock().unwrap().len(), 1);
    }}
}
