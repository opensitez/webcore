//! Deterministic canonical baseline only; no candidate geometry optimization.
use super::*;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub(crate) type Work = BTreeMap<(&'static str, u32), usize>;
thread_local! {
    static NOW: Cell<Option<Instant>> = const { Cell::new(None) };
    static WORK: RefCell<Option<Work>> = const { RefCell::new(None) };
}

pub(crate) fn now() -> Option<Instant> { NOW.with(Cell::get) }
pub(crate) fn table_trace(
    stage: &str, node: &WebCore, constraints: Option<&crate::layout::Constraints>,
    extra: impl FnOnce() -> serde_json::Value,
) {
    if !matches!(node.tag.as_str(), "table" | "td" | "th")
        || !WORK.with(|slot| slot.borrow().is_some())
        || std::env::var_os("WEBCORE_TEST_TABLE_REUSE_TRACE").is_none()
    { return; }
    let l = &node.layout;
    let current = constraints.map(|c| serde_json::json!({
        "width": c.available_width, "height": c.available_height,
        "forced_width": c.forced_width, "forced_height": c.forced_height,
        "independent": c.force_independent_formatting_context,
        "cell_measurement": c.table_cell_measurement,
        "origin": [c.x, c.y],
    }));
    eprintln!("table_reuse {}", serde_json::json!({
        "stage": stage, "id": node.node_id, "tag": node.tag,
        "address": format!("{:p}", node),
        "dirty": [l.layout_dirty, l.intrinsic_dirty,
            node.has_dirty_descendant, node.has_dirty_layout_descendant],
        "intrinsic_bits": l.cached_intrinsic_w.get().to_bits(),
        "style_auto": [node.style.box_.width.is_auto(), node.style.box_.height.is_auto()],
        "last": {
            "width": l.last_containing_width, "height": l.last_containing_height,
            "forced_width": l.last_forced_width, "forced_height": l.last_forced_height,
            "independent": l.last_independent_formatting_context,
            "cell_measurement": l.last_table_cell_measurement,
            "style_auto": [l.last_width_was_auto, l.last_height_was_auto],
        },
        "current": current,
        "rect_bits": ([l.content_rect, l.border_rect, l.margin_rect].map(bits)),
        "extra": extra(),
    }));
}

fn table_trace_sample(label: &str) {
    if std::env::var_os("WEBCORE_TEST_TABLE_REUSE_TRACE").is_some() {
        eprintln!("table_reuse_sample {}", serde_json::json!({"label": label}));
    }
}

pub(crate) fn record(kind: &'static str, id: u32) {
    WORK.with(|slot| {
        if let Some(work) = slot.borrow_mut().as_mut() {
            *work.entry((kind, id)).or_default() += 1;
        }
    });
}
pub(crate) struct Clock(Option<Instant>);
impl Clock {
    pub(crate) fn at(now: Instant) -> Self { Self(NOW.with(|slot| slot.replace(Some(now)))) }
    pub(crate) fn set(&self, now: Instant) { NOW.with(|slot| slot.set(Some(now))); }
}
impl Drop for Clock {
    fn drop(&mut self) { NOW.with(|slot| slot.set(self.0)); }
}
pub(crate) fn measure<T>(run: impl FnOnce() -> T) -> (T, Work) {
    struct Restore(Option<Work>);
    impl Drop for Restore {
        fn drop(&mut self) { WORK.with(|slot| *slot.borrow_mut() = self.0.take()); }
    }
    let _restore = Restore(WORK.with(|slot| slot.borrow_mut().replace(Work::new())));
    let value = run();
    (value, WORK.with(|slot| slot.borrow_mut().take().unwrap()))
}
fn count(work: &Work, kind: &str) -> usize {
    work.iter().filter(|((name, _), _)| *name == kind).map(|(_, n)| n).sum()
}

fn source(position: &str, overflow: &str) -> String {
    format!(r#"<!doctype html><style>
    body{{margin:0;background:white;color:black;font:16px/20px 'Rune Cache Fixture'}}
    #dot{{position:relative;width:80px;height:24px}}
    #dot::before{{content:'';position:absolute;width:12px;height:12px;
      background:#ff0000;animation:dot 3s linear infinite}}
    @keyframes dot{{0%{{opacity:1;transform:scale(1)}}15%{{opacity:.5;transform:scale(.2)}}30%,to{{opacity:1;transform:scale(1)}}}}
    #grid{{display:grid;grid-template-columns:75% 25%;width:100%}}
    #column{{display:flex;flex-direction:column;min-width:0}}
    p{{margin:0}}#spacer{{height:1200px}}
    #clip{{position:relative;overflow:{overflow};width:75%;height:24px;background:#eeeeee}}
    #clip::before{{content:'';display:block;position:{position};width:32px;height:10px;
      background:#1234ee;left:-100%;animation:shine 1.6s linear infinite}}
    @keyframes shine{{0%{{left:-32px}}40%,to{{left:100%}}}}
    table{{width:100%;border-collapse:collapse}}td{{border:1px solid black}}
    #tail{{height:400px}}
    </style><div id=dot></div><a id=link href='/oracle'>Fixed link</a>
    <main id=grid><section id=column><p>Office ffi stable source</p><div id=spacer></div>
    <div id=clip></div><p id=after>Flow after shimmer</p><div id=tail></div></section>
    <table id=table><tbody><tr><td>One</td><td>42</td></tr><tr><td>Two</td><td>17</td></tr></tbody></table></main>"#)
}

fn bits(rect: Rect) -> [u32; 4] {
    [rect.x, rect.y, rect.w, rect.h].map(f32::to_bits)
}
fn geometry(doc: &Document) -> Vec<String> {
    let mut out = Vec::new();
    Document::walk_all(&doc.root, &mut |node| {
        let l = &node.layout;
        // Include base styles, source ownership and historical static positions;
        // generation is checked separately because forced oracle always lays out.
        out.push(format!("{:?}", (node.node_id, &node.tag, &node.text, &node.attributes,
            format!("{:?}", node.style),
            [l.content_rect, l.padding_rect, l.border_rect, l.margin_rect].map(bits),
            [l.baseline, l.scroll_width, l.scroll_height,
                l.collapsed_margin_top, l.collapsed_margin_bottom].map(f32::to_bits),
            [l.abs_static_x, l.abs_static_y].map(|v| v.map(f32::to_bits)),
            l.box_fragments.iter().copied().map(bits).collect::<Vec<_>>())));
        for line in &l.line_cache {
            out.push(format!("{:?}", ((line.text_start, line.text_length,
                line.has_clamped_continuation),
                [line.x, line.y, line.width, line.height, line.ascent, line.descent,
                    line.extra_space_per_word, line.text_x_offset].map(f32::to_bits),
                line.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                line.visual_segments.iter().map(|s| (s.logical_start, s.length,
                    s.level, s.x.to_bits(), s.width.to_bits())).collect::<Vec<_>>())));
        }
    });
    out
}

fn parents(node: &WebCore, parent: u32, out: &mut BTreeMap<u32, String>) {
    out.insert(node.node_id, format!("{} id={:?} parent={parent}",
        node.tag, node.attributes.get("id")));
    for child in &node.children { parents(child, node.node_id, out); }
    if let Some(shadow) = &node.shadow_root {
        for child in &shadow.children { parents(child, node.node_id, out); }
    }
}
fn report(label: &str, doc: &Document, work: &Work) {
    let mut labels = BTreeMap::new();
    parents(&doc.root, 0, &mut labels);
    let mut entries: Vec<_> = work.iter().map(|(&(kind, id), &n)|
        (kind, n, id, labels.get(&id).cloned().unwrap_or_default())).collect();
    entries.sort_by_key(|(kind, n, id, _)| (*kind, std::cmp::Reverse(*n), *id));
    let mut totals = BTreeMap::<&str, usize>::new();
    for (&(kind, _), &visits) in work { *totals.entry(kind).or_default() += visits; }
    eprintln!("inset_work {}", serde_json::json!({
        "label": label, "totals": totals, "owners": entries,
    }));
}

fn pixels(renderer: &mut crate::Renderer, doc: &Document, width: f32,
    scroll: f32, scale: f32) -> Vec<u8> {
    let mut observation = doc.clone();
    observation.scroll_y = scroll;
    let mut image = tiny_skia::Pixmap::new((width * scale) as u32,
        (240.0 * scale) as u32).unwrap();
    renderer.invalidate_display_list();
    renderer.render_in_viewport(&mut observation, &mut image, scale, Some((width, 240.0)));
    image.data().to_vec()
}

#[test]
#[ignore = "manual deterministic canonical inset work baseline; exact oracle, no timing thresholds"]
fn inset_animation_engine_frame_canonical_work_geometry_pixels_hits() {
    let start = Instant::now();
    let clock = Clock::at(start);
    for scale in [1.0, 2.0] {
        for position in ["relative", "absolute"] {
            for overflow in ["hidden", "visible"] {
                // Box pins the single font owner across both engines and all paints.
                let mut renderer = Box::new(crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false)));
                renderer.use_tiles = false;
                clock.set(start);
                let html = source(position, overflow);
                let mut frame = EngineFrame::empty(640.0, 240.0);
                frame.engine.font_system = Some(&mut renderer.font_system);
                frame.engine.scale = scale;
                frame.doc.device_pixel_ratio = scale;
                frame.load_html(&html);
                frame.set_device_pixel_ratio(scale);
                frame.update_frame_detailed();
                let mut oracle = EngineFrame::empty(640.0, 240.0);
                oracle.engine.font_system = Some(&mut renderer.font_system);
                oracle.engine.scale = scale;
                oracle.doc.device_pixel_ratio = scale;
                oracle.load_html(&html);
                oracle.set_device_pixel_ratio(scale);
                oracle.update_frame_detailed();
                // Share the exact initial styled/source state, not separately
                // allocated style/attribute maps with unrelated owner identity.
                oracle.doc = frame.doc.clone();
                assert_eq!(geometry(&frame.doc), geometry(&oracle.doc));
                assert!(!frame.geometry_preparation_enabled);
                let clip = frame.doc.get_element_by_id("clip").unwrap();
                let link = frame.doc.get_element_by_id("link").unwrap();
                assert!(frame.doc.get_bounding_client_rect(clip).unwrap().y > 1000.0);
                let mut shimmer = Vec::new();
                Document::walk_all(&frame.doc.root, &mut |node| {
                    if node.style.rare().animations.iter().any(|a| a.name == "shine") {
                        shimmer.push(node.node_id);
                    }
                });
                assert_eq!(shimmer.len(), 1, "real generated inset-animation owner required");
                assert_eq!(frame.doc.active_animations.len(), 2);
                let mut saw_blue = false;
                let mut saw_moving_work = false;
                for (step, ms) in [0u64, 160, 320, 639, 640, 641, 1280, 1600,
                    1760, 1920, 2240, 2880].into_iter().enumerate() {
                    clock.set(start + Duration::from_millis(ms));
                    let width = if step >= 8 { 480.0 } else { 640.0 };
                    if step == 8 { frame.resize(width, 240.0); oracle.resize(width, 240.0); }
                    frame.engine.reset_layout_call_count();
                    let generation = frame.doc.layout_generation;
                    table_trace_sample(&format!("frame {position}/{overflow} DPR={scale} step={step} ms={ms}"));
                    let (_, work) = measure(|| frame.update_frame_detailed());
                    assert_eq!(count(&work, "entry"), frame.engine.layout_call_count(),
                        "layout_box entries are not root passes");
                    if matches!(step, 1 | 2) {
                        assert!(count(&work, "entry") > 0, "moving inset must exercise baseline geometry");
                        assert_eq!(count(&work, "layout_no_cascade"), 1);
                    }
                    if matches!(step, 5 | 6) {
                        assert_eq!(count(&work, "entry"), 0,
                            "identical left samples on the plateau must stay paint-only");
                    }
                    if count(&work, "entry") > 0 {
                        assert_eq!(frame.doc.layout_generation, generation + 1);
                        assert_eq!(count(&work, "layout_no_cascade")
                            + count(&work, "layout_full_cascade")
                            + count(&work, "layout_incremental_cascade"), 1);
                        saw_moving_work |= step != 8;
                    } else { assert_eq!(frame.doc.layout_generation, generation); }
                    // Independent canonical oracle bypasses Frame's decision to
                    // skip layout on an unchanged sample. Runtime samples the SAME
                    // fixed instant through the test-only clock in LayoutEngine.
                    oracle.engine.reset_layout_call_count();
                    table_trace_sample(&format!("canonical {position}/{overflow} DPR={scale} step={step} ms={ms}"));
                    let (_, canonical) = measure(|| oracle.engine.layout(&mut oracle.doc, width));
                    assert!(count(&canonical, "entry") > 0);
                    assert_eq!(count(&canonical, "entry"), oracle.engine.layout_call_count());
                    assert_eq!(frame.doc.animation_overrides, oracle.doc.animation_overrides);
                    assert_eq!(frame.doc.animation_sample_time, Some(start + Duration::from_millis(ms)));
                    assert_eq!(frame.doc.animation_sample_time, oracle.doc.animation_sample_time);
                    assert_eq!(geometry(&frame.doc), geometry(&oracle.doc),
                        "{position}/{overflow} DPR={scale} step={step} ms={ms}");
                    assert_eq!(frame.doc.cached_scroll_height().to_bits(),
                        oracle.doc.cached_scroll_height().to_bits());
                    let scroll = (frame.doc.get_bounding_client_rect(clip).unwrap().y - 40.0).max(0.0);
                    for y in [0.0, scroll] {
                        for id in [clip, link, shimmer[0]] {
                            let mut a = frame.doc.clone(); a.scroll_y = y;
                            let mut b = oracle.doc.clone(); b.scroll_y = y;
                            assert_eq!(a.get_bounding_client_rect(id).map(bits),
                                b.get_bounding_client_rect(id).map(bits));
                        }
                        for (x, vy) in [(8.0, 8.0), (50.0, 30.0), (100.0, 45.0), (200.0, 50.0)] {
                            let point = (x, vy + y);
                            assert_eq!(crate::layout::hit_test::hit_test_box_at_scrolled(
                                &frame.doc.root, point, (0.0, y), 0),
                                crate::layout::hit_test::hit_test_box_at_scrolled(
                                &oracle.doc.root, point, (0.0, y), 0));
                        }
                        let a = pixels(&mut renderer, &frame.doc, width, y, scale);
                        let b = pixels(&mut renderer, &oracle.doc, width, y, scale);
                        assert_eq!(a, b, "exact pixels {position}/{overflow} DPR={scale} step={step} scroll={y}");
                        assert!(a.chunks_exact(4).any(|p| p[0] < 240));
                        saw_blue |= a.chunks_exact(4).any(|p| p == [18, 52, 238, 255]);
                    }
                    let r = frame.doc.get_bounding_client_rect(link).unwrap();
                    let point = (r.x + r.w / 2.0, r.y + r.h / 2.0);
                    let a = crate::layout::hit_test::hit_test_link(&frame.doc.root, point, 0);
                    let b = crate::layout::hit_test::hit_test_link(&oracle.doc.root, point, 0);
                    assert!(a.is_some(), "link hit oracle must not be vacuous");
                    assert_eq!(a, b);
                    report(&format!("frame {position}/{overflow} DPR={scale} step={step} ms={ms}"), &frame.doc, &work);
                    report(&format!("canonical {position}/{overflow} DPR={scale} step={step} ms={ms}"), &oracle.doc, &canonical);
                }
                assert!(saw_moving_work, "must measure the expensive canonical route before optimizing it");
                assert!(saw_blue, "target-scroll raster must actually include moving shimmer pixels");
            }
        }
    }
}
