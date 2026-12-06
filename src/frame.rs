//! Frame loop — the engine's self-contained update cycle.
//!
//! `EngineFrame` is the primary API for both **browser mode** and **app engine mode**.
//! The host should never need to call cascade/layout/paint manually — just feed
//! content and events, and the engine handles everything internally.
//!
//! ## Browser mode
//! ```ignore
//! let mut frame = EngineFrame::new(800.0, 600.0);
//! frame.load_html("<h1>Hello</h1>");
//! // ... on vsync:
//! if frame.update_frame() {
//!     renderer.render(&frame.doc, &mut pixmap, scale);
//! }
//! ```
//!
//! ## App engine mode
//! ```ignore
//! let mut frame = EngineFrame::new(800.0, 600.0);
//! frame.load_html("<div id='root'></div>");
//! let root = frame.query_selector("#root").unwrap();
//! frame.set_inner_html(root, "<button>Click me</button>");
//! // ... on vsync:
//! if frame.update_frame() {
//!     renderer.render(&frame.doc, &mut pixmap, scale);
//! }
//! ```
//!
//! ## Event handling
//! ```ignore
//! frame.mouse_move(x, y);       // hover tracking
//! frame.mouse_event(Click, pt, 0); // click
//! frame.scroll(0.0, -30.0);     // scroll
//! frame.resize(1024.0, 768.0);  // viewport change
//! frame.key_input("a");         // text input
//! ```
//!
//! The host only needs to:
//! 1. Create an EngineFrame
//! 2. Set content (load_html, DOM API, or navigate)
//! 3. Forward input events
//! 4. Call update_frame() on vsync — it returns true when pixels changed
//! 5. Paint using renderer.render() when update_frame() returns true

#[cfg(test)]
#[path = "tests/test_inset_animation_work.rs"]
pub(crate) mod inset_animation_work_tests;

/// The `replay` feature's frame clock (`replay_runner`): the test module's
/// override of the animation/font clock, without its work counters.
#[cfg(all(feature = "replay", not(test)))]
pub(crate) mod inset_animation_work_tests {
    use std::cell::Cell;
    use std::time::Instant;

    thread_local! {
        static NOW: Cell<Option<Instant>> = const { Cell::new(None) };
    }

    pub(crate) fn now() -> Option<Instant> { NOW.with(Cell::get) }

    pub(crate) struct Clock(Option<Instant>);

    impl Clock {
        pub(crate) fn at(now: Instant) -> Self { Self(NOW.with(|slot| slot.replace(Some(now)))) }

        pub(crate) fn set(&self, now: Instant) { NOW.with(|slot| slot.set(Some(now))); }
    }

    impl Drop for Clock {
        fn drop(&mut self) { NOW.with(|slot| slot.set(self.0)); }
    }
}

#[cfg(test)]
#[path = "tests/test_ready_font_continuation.rs"]
mod ready_font_continuation_tests;

use crate::layout::LayoutEngine;
use crate::types::{Document, Rect, WebCore};

mod resize_preparation;

#[cfg(test)]
mod resize_orchestration_tests;

#[cfg(test)]
mod image_background_tests;

const RESOURCE_POLL_BUDGET: std::time::Duration = std::time::Duration::from_millis(2);
const STYLESHEET_UPDATES_PER_FRAME: usize = 8;
const INITIAL_STYLESHEET_POLL_INTERVAL: std::time::Duration = crate::scheduling::ANIMATION_FRAME_INTERVAL;

fn retire_image_request_keys(
    scheduled: &mut std::collections::HashSet<String>,
    changed: &[u32],
    targets: &[&str],
) {
    if changed.is_empty() { return; }
    #[cfg(test)]
    if image_request_retirement_tests::legacy_enabled() {
        image_request_retirement_tests::original_retirement(scheduled, changed, targets);
        return;
    }
    // Keep the cheap small-batch path; large changes need only one lookup
    // per eligible key, not one prefix comparison per changed source.
    if changed.len() <= 4 {
        let prefixes: Vec<_> = changed.iter().flat_map(|id|
            targets.iter().map(move |target| format!("{target}:#{id}:"))).collect();
        scheduled.retain(|key| !prefixes.iter().any(|prefix| key.starts_with(prefix)));
        return;
    }
    // Strings preserve the original canonical decimal-prefix semantics even
    // for malformed/noncanonical keys, without parsing URL contents.
    let changed: std::collections::HashSet<String> = changed.iter().map(u32::to_string).collect();
    scheduled.retain(|key| {
        let Some((target, rest)) = key.split_once(":#") else { return true; };
        if !targets.contains(&target) { return true; }
        let Some((id, _)) = rest.split_once(':') else { return true; };
        #[cfg(test)]
        image_request_retirement_tests::note_lookup();
        !changed.contains(id)
    });
}

#[cfg(test)]
mod image_request_retirement_tests {
    use super::*;
    use std::collections::HashSet;

    thread_local! {
        static LEGACY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        static WORK: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
    }
    pub(super) fn legacy_enabled() -> bool { LEGACY.with(|flag| flag.get()) }
    pub(super) fn note_lookup() { WORK.with(|work| { let (old, new) = work.get(); work.set((old, new + 1)); }); }
    fn with_legacy<T>(legacy: bool, run: impl FnOnce() -> T) -> T {
        struct Restore(bool);
        impl Drop for Restore { fn drop(&mut self) { LEGACY.with(|flag| flag.set(self.0)); } }
        let _restore = Restore(LEGACY.with(|flag| flag.replace(legacy)));
        run()
    }

    pub(super) fn original_retirement(scheduled: &mut HashSet<String>, changed: &[u32], targets: &[&str]) {
        let prefixes: Vec<_> = changed.iter().flat_map(|id|
            targets.iter().map(move |target| format!("{target}:#{id}:"))).collect();
        scheduled.retain(|key| !prefixes.iter().any(|prefix| {
            WORK.with(|work| { let (old, new) = work.get(); work.set((old + 1, new)); });
            key.starts_with(prefix)
        }));
    }

    #[test]
    fn image_request_retirement_matches_original_prefixes_and_malformed_keys() {
        let keys: HashSet<String> = [
            "Element:#0:", "Element:#1:https://host/a:#2:b", "Element:#10:data:image/png;base64,abc",
            "ElementFallback:#1:a", "ContentImage:#1:a", "Background:#1:a", "SvgReference:#1:a",
            "Element:[1, 2]:a", "Element:#01:a", "Element:#+1:a", "Element:#1", "Element:##1:a",
            "Element:#4294967295:a", "Element:#4294967296:a", "Element:#2:a", "ContentImage:#2:a",
        ].into_iter().map(str::to_owned).collect();
        for changed in [vec![], vec![1], vec![0, 1], vec![1, 1, 2, u32::MAX],
            vec![0, 1, 2, 3, u32::MAX], vec![1, 1, 1, 1, 2, u32::MAX]] {
            for targets in [&["ContentImage"][..], &["Element", "ElementFallback"][..]] {
                let mut old = keys.clone();
                let mut new = keys.clone();
                original_retirement(&mut old, &changed, targets);
                with_legacy(false, || retire_image_request_keys(&mut new, &changed, targets));
                assert_eq!(new, old, "changed={changed:?} targets={targets:?}");
            }
        }
    }

    #[test]
    fn image_request_retirement_batch_replaces_quadratic_prefix_scan() {
        let changed: Vec<_> = (0..1024).collect();
        for targets in [&["ContentImage"][..], &["Element", "ElementFallback"][..]] {
            let keys: HashSet<_> = (1024..2048).map(|id| format!("{}:#{id}:pending.png", targets[0])).collect();
            let mut old = keys.clone();
            let mut new = keys;
            WORK.with(|work| work.set((0, 0)));
            original_retirement(&mut old, &changed, targets);
            with_legacy(false, || retire_image_request_keys(&mut new, &changed, targets));
            assert_eq!(new, old);
            assert_eq!(WORK.with(|work| work.get()), (1024 * 1024 * targets.len(), 1024));
        }
    }

    #[test]
    fn image_request_retirement_frame_density_roundtrip_matches_original_work_and_pixels() {
        let mut html = String::from("<style>body{margin:0;background:white}img{display:inline-block}</style><body>");
        for index in 0..8 {
            for density in [1_u32, 2] {
                let source = format!("memory:frame-retirement-{index}-{density}");
                let width = 2 + density;
                let pixels = std::sync::Arc::new([20, 40 + index as u8, 180, 255].repeat((width * 2) as usize));
                let loader = move |_: &str| -> Result<crate::html::DecodedImage, String> {
                    Ok(crate::html::DecodedImage::Raster(pixels.clone(), width, 2))
                };
                assert!(crate::cached_decoded_image_result(&source, Some(&loader)).is_ok());
            }
            html.push_str(&format!("<img id=i{index} src='memory:frame-retirement-{index}-1' srcset='memory:frame-retirement-{index}-1 1x, memory:frame-retirement-{index}-2 2x'>"));
        }
        let doc = crate::parse_html(&html);
        let run = |legacy| with_legacy(legacy, || {
            let mut frame = EngineFrame::new(doc.clone(), 160.0, 80.0);
            let mut renderer = crate::Renderer::new();
            let mut output = Vec::new();
            for density in [1.0_f32, 2.0, 1.0] {
                frame.set_device_pixel_ratio(density);
                frame.schedule_unscheduled_document_images();
                let poll = frame.doc.poll_pending_images_budgeted(usize::MAX, std::time::Duration::ZERO);
                assert!(poll.loaded_any && poll.needs_relayout, "intrinsic source changes must still install");
                // An explicit owner request consumes the already-installed batch
                // on both paths, independent of wall-clock coalescing deadlines.
                frame.mark_layout_dirty();
                let changed = frame.update_frame();
                let images: Vec<_> = (0..8).map(|index| {
                    let id = frame.doc.get_element_by_id(&format!("i{index}")).unwrap();
                    let node = frame.doc.find_webcore(id).unwrap();
                    assert!(node.resolved_src.ends_with(&format!("-{}", density as u32)));
                    assert!(node.image_data.is_some());
                    (node.resolved_src.clone(), node.image_width, node.image_height,
                        format!("{:?}", node.layout.border_rect), node.image_data.as_ref().unwrap().as_ref().clone())
                }).collect();
                let mut keys: Vec<_> = frame.scheduled_images.iter().cloned().collect();
                keys.sort();
                let flags = [frame.needs_style, frame.needs_layout, frame.needs_paint,
                    frame.pending_resource_relayout, frame.pending_resource_restyle,
                    frame.doc.has_dirty_layout()];
                let mut pixels = tiny_skia::Pixmap::new((160.0 * density) as u32, (80.0 * density) as u32).unwrap();
                renderer.render(&mut frame.doc, &mut pixels, density);
                output.push((keys, images, flags, changed, frame.doc.layout_generation,
                    frame.engine.layout_call_count(), frame.resource_discovery_calls, pixels.data().to_vec()));
            }
            output
        });
        assert_eq!(run(false), run(true));
    }
}

#[cfg(test)]
mod discovery_fusion_tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::sync::{Arc, Mutex};

    #[derive(Default, Debug)]
    struct Work {
        image_visits: usize,
        media_visits: usize,
        images: Vec<Vec<(u32, Vec<usize>, String, String)>>,
        media: Vec<Vec<u32>>,
    }
    thread_local! {
        static LEGACY: Cell<bool> = const { Cell::new(false) };
        static WORK: RefCell<Option<Work>> = const { RefCell::new(None) };
    }
    pub(super) fn legacy_enabled() -> bool { LEGACY.with(Cell::get) }
    pub(super) fn visit(image: bool) {
        WORK.with(|slot| if let Some(work) = slot.borrow_mut().as_mut() {
            if image { work.image_visits += 1; } else { work.media_visits += 1; }
        });
    }
    pub(super) fn images(requests: &[(u32, Vec<usize>, crate::types::PendingImageTarget, String)]) {
        WORK.with(|slot| if let Some(work) = slot.borrow_mut().as_mut() {
            work.images.push(requests.iter().map(|(id, path, target, url)|
                (*id, path.clone(), format!("{target:?}"), url.clone())).collect());
        });
    }
    pub(super) fn media(ids: &[u32]) {
        WORK.with(|slot| if let Some(work) = slot.borrow_mut().as_mut() { work.media.push(ids.to_vec()); });
    }
    fn measure<T>(legacy: bool, run: impl FnOnce() -> T) -> (T, Work) {
        struct Restore(bool, Option<Work>);
        impl Drop for Restore {
            fn drop(&mut self) {
                LEGACY.with(|flag| flag.set(self.0));
                WORK.with(|slot| { slot.replace(self.1.take()); });
            }
        }
        let _restore = Restore(LEGACY.with(|flag| flag.replace(legacy)),
            WORK.with(|slot| slot.replace(Some(Work::default()))));
        let result = run();
        let work = WORK.with(|slot| slot.take().unwrap());
        (result, work)
    }

    fn node(tag: &str, id: u32, children: Vec<WebCore>) -> WebCore {
        let mut node = WebCore::new(tag);
        node.node_id = id;
        node.children = children;
        node
    }
    fn shadow(host: &mut WebCore, children: Vec<WebCore>) {
        host.attach_shadow(crate::types::ShadowMode::Open, "");
        host.shadow_root.as_mut().unwrap().children = children;
    }
    fn cached_source() -> &'static str {
        let source = "memory:frame-discovery-fusion";
        let loader = |_: &str| -> Result<crate::html::DecodedImage, String> {
            Ok(crate::html::DecodedImage::Raster(Arc::new([30, 160, 80, 255].repeat(6)), 3, 2))
        };
        assert!(crate::cached_decoded_image_result(source, Some(&loader)).is_ok());
        source
    }
    fn image(id: u32, source: &str) -> WebCore {
        let mut image = node("img", id, vec![]);
        image.attributes.insert("src", source);
        image.resolved_src = source.into();
        image
    }
    fn nested_document() -> Document {
        let source = cached_source();
        let mut nested = node("div", 8, vec![node("audio", 9, vec![])]);
        shadow(&mut nested, vec![image(103, source), node("video", 10, vec![])]);
        let mut light = node("div", 2, vec![image(101, source), node("video", 3, vec![]),
            node("anonymous-block", 0, vec![node("audio", 4, vec![]), node("video", 3, vec![])])]);
        shadow(&mut light, vec![image(102, source), node("video", 7, vec![]), nested]);
        let mut hidden = node("video", 11, vec![]);
        Arc::make_mut(&mut hidden.style).box_.display = crate::types::Display::None;
        let mut shadow_host = node("div", 12, vec![node("audio", 13, vec![])]);
        shadow(&mut shadow_host, vec![node("video", 14, vec![])]);
        let mut root = node("div", 1, vec![light, hidden]);
        shadow(&mut root, vec![image(104, source), shadow_host, node("video", 15, vec![])]);
        let mut doc = Document::new();
        doc.root = root;
        doc.rebuild_node_index();
        doc
    }
    fn physical_count(root: &WebCore) -> usize {
        1 + root.children.iter().map(physical_count).sum::<usize>()
            + root.shadow_root.as_ref().map_or(0, |shadow|
                shadow.children.iter().map(physical_count).sum::<usize>())
    }
    fn tree_state(root: &WebCore) -> Vec<String> {
        fn walk(node: &WebCore, out: &mut Vec<String>) {
            out.push(format!("{:?}", (&node.tag, node.node_id, &node.resolved_src,
                node.image_width, node.image_height, &node.image_data, &node.style,
                node.layout.border_rect, node.layout.content_rect, node.layout.layout_dirty,
                node.has_dirty_layout_descendant, node.layout.paint_dirty)));
            for child in &node.children { walk(child, out); }
            if let Some(shadow) = &node.shadow_root { for child in &shadow.children { walk(child, out); } }
        }
        let mut state = Vec::new(); walk(root, &mut state); state
    }
    fn frame_flags(frame: &EngineFrame) -> [bool; 9] {
        [frame.needs_style, frame.needs_layout, frame.needs_paint,
            frame.pending_resource_relayout, frame.pending_resource_restyle,
            frame.pending_density_reselection, frame.first_paint_done,
            frame.video_update_pending.load(std::sync::atomic::Ordering::Acquire),
            frame.video_urgent_update_pending.load(std::sync::atomic::Ordering::Acquire)]
    }

    #[test]
    fn discovery_fusion_original_order_nested_shadows_wrappers_duplicate_ids_hidden_media() {
        let doc = nested_document();
        let count = physical_count(&doc.root);
        let run = |legacy| {
            let mut frame = EngineFrame::new(doc.clone(), 160.0, 80.0);
            let ((), work) = measure(legacy, || frame.schedule_unscheduled_document_resources());
            let mut keys: Vec<_> = frame.scheduled_images.iter().cloned().collect(); keys.sort();
            ((keys, tree_state(&frame.doc.root), frame_flags(&frame), frame.resource_discovery_calls,
                frame.doc.pending_images.is_some(), frame.scheduled_videos.len()), work)
        };
        let (new, fused) = run(false);
        let (old, original) = run(true);
        assert_eq!(new, old);
        assert_eq!(fused.images, original.images, "image paths and shadow-first request order");
        assert_eq!(fused.media, original.media, "media remains light-first, without deduplicating IDs");
        assert_eq!(fused.media, vec![vec![3, 4, 3, 7, 9, 10, 11, 13, 14, 15]]);
        assert_eq!(fused.images[0].iter().map(|request| request.0).collect::<Vec<_>>(),
            vec![104, 102, 103, 101]);
        assert_eq!((original.image_visits, original.media_visits), (count, count));
        assert_eq!((fused.image_visits, fused.media_visits), (count, 0));
    }

    #[test]
    fn discovery_fusion_media_free_page_removes_one_complete_walk() {
        let mut doc = Document::new();
        doc.root = node("div", 1, (2..4098).map(|id| node("p", id, vec![])).collect());
        let run = |legacy| {
            let mut frame = EngineFrame::new(doc.clone(), 160.0, 80.0);
            measure(legacy, || frame.schedule_unscheduled_document_resources()).1
        };
        let fused = run(false);
        let original = run(true);
        let count = physical_count(&doc.root);
        assert_eq!(fused.images, original.images);
        assert_eq!(fused.media, original.media);
        assert_eq!((original.image_visits, original.media_visits), (count, count));
        assert_eq!((fused.image_visits, fused.media_visits), (count, 0));
    }

    #[test]
    fn discovery_fusion_image_only_call_preserves_pending_media_and_flags() {
        let mut frame = EngineFrame::new(nested_document(), 160.0, 80.0);
        let (sender, receiver) = std::sync::mpsc::sync_channel(8);
        frame.video_tx = Some(sender);
        frame.video_rx = Some(receiver);
        assert!(frame.video_tx.as_ref().unwrap().send(PendingVideoUpdate::Frames {
            node_id: 11, frames: Vec::new(),
        }).is_ok());
        frame.video_update_pending.store(true, std::sync::atomic::Ordering::Release);
        frame.video_urgent_update_pending.store(true, std::sync::atomic::Ordering::Release);
        let flags = frame_flags(&frame);
        let ((), work) = measure(false, || frame.schedule_unscheduled_document_images());
        assert!(work.media.is_empty());
        assert_eq!(work.media_visits, 0);
        assert_eq!(frame.resource_discovery_calls, (1, 0));
        assert!(frame.scheduled_videos.is_empty() && frame.webm_playback.is_empty());
        assert!(frame.video_tx.is_some() && frame.video_rx.is_some());
        assert_eq!(frame_flags(&frame), flags);
        assert!(matches!(frame.video_rx.as_ref().unwrap().try_recv().unwrap(),
            PendingVideoUpdate::Frames { node_id: 11, frames } if frames.is_empty()));
    }

    #[test]
    fn discovery_fusion_original_frame_work_callbacks_pending_delivery_and_pixels() {
        struct Callbacks(Arc<Mutex<Vec<&'static str>>>);
        impl EngineCallbacks for Callbacks {
            fn on_first_paint(&mut self) { self.0.lock().unwrap().push("first"); }
            fn on_layout_complete(&mut self, _: f32) { self.0.lock().unwrap().push("layout"); }
            fn on_scroll_height_changed(&mut self, _: f32) { self.0.lock().unwrap().push("height"); }
        }
        let source = cached_source();
        let doc = crate::parse_html(&format!("<style>body{{margin:0;background:white}}img{{display:block}}video{{width:20px;height:10px}}</style><body><img src='{source}'><video src='memory:discovery-held.mp4' preload=none></video><audio src='memory:discovery-held.wav' preload=none></audio>"));
        let run = |legacy, scale, expired| {
            let mut renderer = Box::new(crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false)));
            let mut frame = EngineFrame::new(doc.clone(), 160.0, 80.0);
            frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
            frame.set_device_pixel_ratio(scale);
            let callbacks = Arc::new(Mutex::new(Vec::new()));
            frame.set_callbacks(Callbacks(callbacks.clone()));
            measure(legacy, || {
                frame.schedule_unscheduled_document_resources();
                assert!(callbacks.lock().unwrap().is_empty(), "discovery must not publish layout/paint callbacks");
                assert_eq!(frame.doc.images_in_flight.load(std::sync::atomic::Ordering::SeqCst), 0,
                    "ready cache delivery must not depend on resource worker timing");
                let mut snapshots = Vec::new();
                for turn in 0..2 {
                    let _expiry = crate::types::document_core::ImagePollExpiryTestScope::new(turn == 0 && expired);
                    let pending_before = frame.doc.pending_images.is_some();
                    assert_eq!(pending_before, turn == 0 || expired,
                        "DPR={scale} expired={expired} turn={turn}: receiver before poll");
                    let changed = frame.update_frame_detailed();
                    if turn == 0 { assert!(pending_before && changed.changed); }
                    assert_eq!(frame.doc.pending_images.is_some(), turn == 0 && expired,
                        "DPR={scale} expired={expired} turn={turn}: expiry retains the receiver; nonexpiring follow-up completes it");
                    let image = crate::dom::query_selector(&frame.doc.root, "img").unwrap();
                    assert!(image.image_data.is_some(), "the queued image must actually install");
                    assert_eq!((image.image_width, image.image_height), (3, 2));
                    let mut pixels = tiny_skia::Pixmap::new((160.0 * scale) as u32, (80.0 * scale) as u32).unwrap();
                    renderer.render(&mut frame.doc, &mut pixels, scale);
                    assert!(pixels.data().chunks_exact(4).any(|pixel| pixel == [30, 160, 80, 255]),
                        "parity must include the delivered image, not two blank viewports");
                    assert!(frame.scheduled_videos.is_empty() && frame.webm_playback.is_empty(), "preload=none must remain unscheduled");
                    let mut keys: Vec<_> = frame.scheduled_images.iter().cloned().collect(); keys.sort();
                    let callbacks = callbacks.lock().unwrap().clone();
                    snapshots.push((keys, pending_before, changed.changed, changed.rebuild_display_list,
                        frame_flags(&frame), frame.doc.pending_images.is_some(),
                        frame.doc.layout_generation, frame.engine.layout_call_count(),
                        frame.resource_discovery_calls, callbacks, tree_state(&frame.doc.root), pixels.data().to_vec()));
                }
                snapshots
            })
        };
        for scale in [1.0_f32, 2.0] {
            let mut expiry_witness = None;
            for expired in [false, true] {
                let (new, fused) = run(false, scale, expired);
                let (old, original) = run(true, scale, expired);
                assert_eq!(new.len(), 2);
                assert_eq!(old.len(), 2);
                for (turn, (new, old)) in new.iter().zip(&old).enumerate() {
                    macro_rules! same {
                        ($($field:tt),+) => { $(assert_eq!(new.$field, old.$field,
                            "DPR={scale} expired={expired} turn={turn} field={}", stringify!($field));)+ };
                    }
                    same!(0, 1, 2, 3, 4, 5, 6, 7, 8, 9);
                    assert_eq!(new.10.len(), old.10.len(), "DPR={scale} expired={expired} turn={turn} tree length");
                    for (index, (actual, expected)) in new.10.iter().zip(&old.10).enumerate() {
                        let mismatch = actual.bytes().zip(expected.bytes()).position(|(a, b)| a != b);
                        assert!(actual == expected, "DPR={scale} expired={expired} turn={turn} tree entry={index} first differing byte={mismatch:?}; lengths={} vs {}",
                            actual.len(), expected.len());
                    }
                    let mismatch = new.11.iter().zip(&old.11).position(|(a, b)| a != b);
                    assert!(new.11 == old.11, "DPR={scale} expired={expired} turn={turn} pixel byte={mismatch:?}; lengths={} vs {}",
                        new.11.len(), old.11.len());
                }
                // Negative control: mismatched expiry inputs reproduce field 5
                // divergence without changing the installed image's pixels.
                if let Some((pending, pixels)) = &expiry_witness {
                    assert_ne!(&new[0].5, pending, "DPR={scale}: expiry control must discriminate field 5");
                    assert_eq!(&new[0].11, pixels, "DPR={scale}: expiry control must preserve pixels");
                }
                expiry_witness = Some((new[0].5, new[0].11.clone()));
                assert_eq!(fused.images, original.images);
                assert_eq!(fused.media, original.media);
                assert_eq!(fused.media_visits, 0);
                assert!(original.media_visits > 0);
                assert_eq!(fused.image_visits, original.image_visits);
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct ReadyHtmlPostprocessing {
    invalidated: bool,
    svg_ids: std::collections::HashSet<u32>,
    svg_order: Vec<u32>,
    #[cfg(test)]
    pub(crate) materializations: usize,
    /// Map probes `collect_ready_svg_ancestors` made (one per call plus one
    /// per enclosing `<svg>`), independent of the path depth.
    #[cfg(test)]
    pub(crate) svg_ancestor_probes: usize,
    #[cfg(test)]
    pub(crate) invalidations: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameUpdatePriority {
    Normal,
    Scroll,
    VisibleInput,
}

impl FrameUpdatePriority {
    fn admits_resources(self) -> bool { self == Self::Normal }
    fn processes_style_layout(self) -> bool { self != Self::Scroll }
    fn samples_optional_animations(self) -> bool { self != Self::VisibleInput }
}

enum PendingVideoUpdate {
    Metadata {
        node_id: u32,
        metadata: crate::video::backend::MediaMetadata,
    },
    Frames {
        node_id: u32,
        frames: Vec<crate::video::backend::VideoFrame>,
    },
    WebmFrames {
        node_id: u32,
        generation: u64,
        frames: Vec<crate::video::backend::VideoFrame>,
    },
    ManagedFrames {
        node_id: u32,
        generation: u64,
        playback_identity: std::sync::Arc<crate::video::playback::Control>,
        frames: Vec<crate::video::backend::VideoFrame>,
    },
}

#[derive(Clone)]
pub struct MediaPresentationToken {
    pub node_id: u32,
    pub source: String,
    pub generation: u64,
    pub seek_revision: u64,
    pub pixels: std::sync::Arc<Vec<u8>>,
    pub external_video_overlay: bool,
    playback_identity: std::sync::Arc<crate::video::playback::Control>,
}

#[derive(Clone, Debug)]
pub struct MediaPresentationDiagnostics {
    pub startup_pending: bool,
    pub startup_preview_present: bool,
    pub startup_preview_seek_revision: Option<u64>,
    pub startup_preview_matches_selected: bool,
    pub startup_source_matches_current: bool,
    pub selected_has_pixels: bool,
    pub worker_current_time: Option<f32>,
    pub worker_generation: Option<u64>,
    pub worker_paused: Option<bool>,
    pub host_gating: bool,
    pub host_hidden: bool,
    pub presentation_background: bool,
}

fn try_send_webm_update(
    tx: &std::sync::mpsc::SyncSender<PendingVideoUpdate>,
    update: PendingVideoUpdate,
    generation: u64,
) -> Result<bool, std::sync::mpsc::TrySendError<PendingVideoUpdate>> {
    if matches!(&update, PendingVideoUpdate::WebmFrames { generation: old, .. }
        | PendingVideoUpdate::ManagedFrames { generation: old, .. }
        if *old != generation)
    {
        return Ok(false);
    }
    // Only the independent video worker retries a full presentation channel.
    tx.try_send(update).map(|()| true)
}

/// Callbacks the engine fires to notify the host of state changes.
/// The host implements this trait — the engine calls it, never the other way around.
///
/// All methods have default no-op implementations so the host only needs to
/// override what it cares about.
pub trait EngineCallbacks {
    /// First paint is ready (above-fold content laid out and display list built).
    fn on_first_paint(&mut self) {}
    /// Document fully loaded and laid out (all resources fetched).
    fn on_load_complete(&mut self) {}
    /// Document scroll extent changed — update scrollbar.
    fn on_scroll_height_changed(&mut self, _height: f32) {}
    /// Title changed (`<title>` element parsed or updated).
    fn on_title_changed(&mut self, _title: &str) {}
    /// Navigation requested (link clicked, form submitted).
    fn on_navigate(&mut self, _url: &str) {}
    /// Layout completed — for benchmarking / profiling.
    fn on_layout_complete(&mut self, _duration_ms: f32) {}
    /// Cursor style should change (pointer, text, default, etc.).
    fn on_cursor_changed(&mut self, _cursor: crate::types::CSSCursor) {}
}

#[cfg(test)]
pub(crate) mod resize_provenance_tests {
    use super::*;
    use crate::types::{Color, ComputedStyle, CssLength};
    use crate::layout::resize_provenance_counts::measure;
    use std::sync::Arc;

    thread_local! { static LEGACY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    pub(super) fn legacy_enabled() -> bool { LEGACY.with(|flag| flag.get()) }
    pub(crate) fn with_legacy<R>(old: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore { fn drop(&mut self) { LEGACY.with(|flag| flag.set(self.0)); } }
        let _restore = Restore(LEGACY.with(|flag| flag.replace(old)));
        run()
    }

    const BASE: &str = "<!doctype html><style>body{margin:0;background:white;font:16px/20px 'Arrived Font','Rune Cache Fixture'}#probe{width:65%;padding:3px;border:2px solid #345;background:#def}#probe:hover{border-color:red}#tail{height:350px;background:#abc}</style><div id=probe>Neutral wrapping words and text</div><div id=tail></div>";
    type Row = (String, String, Arc<ComputedStyle>, String, usize, usize);
    struct Output { rows: Vec<Row>, pixels: Vec<u8> }

    fn frame(doc: Document, scale: f32) -> (EngineFrame, Box<crate::Renderer>) {
        let mut renderer = Box::new(crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false)));
        let mut frame = EngineFrame::new(doc, 640.0, 320.0);
        frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
        frame.set_device_pixel_ratio(scale);
        frame.update_frame_detailed();
        assert!(frame.first_paint_done && frame.body_geometry_committed);
        assert!(!frame.needs_style && !frame.needs_layout && !frame.doc.style_dirty && !frame.doc.has_dirty_layout());
        assert!(!frame.engine.has_pending_fonts());
        (frame, renderer)
    }
    fn base(html: &str) -> (Document, Box<crate::Renderer>) {
        let (frame, renderer) = frame(crate::parse_html(html), 1.0);
        (frame.doc, renderer)
    }
    fn output(frame: &mut EngineFrame, renderer: &mut crate::Renderer, scale: f32) -> Output {
        fn rows(node: &WebCore, out: &mut Vec<Row>) {
            let mut layout = node.layout.clone();
            layout.inline_input_key = 0; // independent FontSystem identity, not geometry
            out.push((node.tag.to_string(), node.text.clone(), node.style.clone(), format!("{layout:?}"),
                node.children.len(), node.shadow_root.as_ref().map_or(0, |root| root.children.len())));
            if let Some(shadow) = &node.shadow_root { for child in &shadow.children { rows(child, out); } }
            for child in &node.children { rows(child, out); }
        }
        let mut state = Vec::new(); rows(&frame.doc.root, &mut state);
        let mut pixels = tiny_skia::Pixmap::new((frame.viewport_w * scale).ceil() as u32,
            (frame.viewport_h * scale).ceil() as u32).unwrap();
        renderer.invalidate_display_list();
        renderer.render_in_viewport(&mut frame.doc, &mut pixels, scale,
            Some((frame.viewport_w, frame.viewport_h)));
        assert!(pixels.pixels().iter().any(|pixel| pixel.red() < 240));
        Output { rows: state, pixels: pixels.data().to_vec() }
    }
    fn parity(actual: &Output, expected: &Output, label: &str) {
        assert_eq!(actual.rows.len(), expected.rows.len(), "{label}");
        for (index, (a, b)) in actual.rows.iter().zip(&expected.rows).enumerate() {
            assert_eq!((&a.0, &a.1, &a.2, a.4, a.5), (&b.0, &b.1, &b.2, b.4, b.5), "{label}: style/topology node {index}");
            if a.3 != b.3 {
                let at = a.3.chars().zip(b.3.chars()).take_while(|(a, b)| a == b).count();
                panic!("{label}: geometry node {index}: {:?} != {:?}",
                    a.3.chars().skip(at.saturating_sub(60)).take(180).collect::<String>(),
                    b.3.chars().skip(at.saturating_sub(60)).take(180).collect::<String>());
            }
        }
        assert!(actual.pixels == expected.pixels, "{label}: first pixel {:?}", actual.pixels.chunks_exact(4)
            .zip(expected.pixels.chunks_exact(4)).enumerate().find(|(_, (a, b))| a != b));
    }
    fn cold_output(doc: &Document, width: f32, height: f32, scale: f32) -> Output {
        let mut renderer = Box::new(crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false)));
        let mut frame = EngineFrame::new(doc.clone(), width, height);
        frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
        frame.set_device_pixel_ratio(scale);
        frame.update_frame_detailed();
        assert!(frame.first_paint_done && frame.body_geometry_committed);
        output(&mut frame, &mut renderer, scale)
    }
    fn sequence(doc: &Document, scale: f32, old: bool, sizes: &[(f32, f32)]) -> (Vec<Output>, Vec<[usize; 3]>) {
        with_legacy(old, || {
            let (mut frame, mut renderer) = frame(doc.clone(), scale);
            let mut outputs = Vec::new(); let mut counts = Vec::new();
            for &(width, height) in sizes {
                frame.set_viewport(width, height);
                assert!(frame.needs_style && frame.needs_layout, "Engine.layout must retain the canonical decision");
                let (_, count) = measure(|| frame.update_frame_detailed());
                assert!(!frame.doc.style_dirty && !frame.doc.has_dirty_layout());
                let actual = output(&mut frame, &mut renderer, scale);
                parity(&actual, &cold_output(doc, width, height, scale), "fresh engine at resized viewport");
                outputs.push(actual); counts.push(count);
            }
            (outputs, counts)
        })
    }

    #[test]
    fn resize_provenance_running_keyframes_restyle_incrementally_with_exact_dpr2_pixels() {
        for underlying in ["16px", "2vw"] {
            // A real running timeline with a stable step makes exact pixels
            // deterministic without sleeping or replacing the sampler/clock.
            let html = format!("<!doctype html><style>body{{margin:0;background:white;font-family:'Rune Cache Fixture'}}#probe{{width:30vw;height:12vh;font-size:{underlying};line-height:1.2;background:#def;animation:size 1000000s steps(1,end) infinite}}@keyframes size{{from{{width:20vw;height:10vh;font-size:3vw;transform:translateX(2vw)}}to{{width:40vw;height:20vh;font-size:5vw;transform:translateX(4vw)}}}}</style><div id=probe>Animated viewport font and dimensions<span> Inherited child</span></div>");
            let (doc, _fonts) = base(&html);
            assert!(!doc.active_animations.is_empty());
            assert!(!doc.animation_overrides.is_empty());
            let sizes = [(800.0, 400.0), (600.0, 300.0), (700.0, 350.0)];
            let (actual, counts) = sequence(&doc, 2.0, false, &sizes);
            let (expected, old_counts) = sequence(&doc, 2.0, true, &sizes);
            // Keyframes sample against the current viewport; the base cascade
            // keeps its clean styles where the legacy path recascades all.
            assert!(counts.iter().all(|count| count[0] == 0), "{counts:?}");
            assert!(old_counts.iter().all(|count| *count == [1, 0, 0]));
            for (a, b) in actual.iter().zip(&expected) { parity(a, b, "running viewport keyframes"); }
        }
    }

    #[test]
    fn resize_provenance_transient_transitions_keep_endpoints_and_exact_dpr2_pixels() {
        let html = "<!doctype html><style>body{margin:0;background:white;font-family:'Rune Cache Fixture'}#probe{width:20vw;height:10vh;font-size:16px;line-height:1.2;background:#def;transition:width 1000000s steps(1,end),height 1000000s steps(1,end),font-size 1000000s steps(1,end)}#probe.changed{width:40vw;height:20vh;font-size:3vw}</style><div id=probe>Transition viewport text<span> Child</span></div>";
        let (mut seed, _seed_fonts) = frame(crate::parse_html(html), 2.0);
        let id = seed.doc.get_element_by_id("probe").unwrap();
        seed.doc.get_box_by_id_mut(id).unwrap().attributes.insert("class", "changed");
        seed.mark_style_dirty(); seed.update_frame_detailed();
        assert!(!seed.doc.transition_states.get(&id).unwrap().is_empty());
        assert!(!seed.doc.style_dirty && !seed.doc.has_dirty_layout());
        let doc = seed.doc;
        let run = |old| with_legacy(old, || {
            let (mut frame, mut renderer) = frame(doc.clone(), 2.0);
            let mut results = Vec::new();
            for (width, height) in [(800.0, 400.0), (600.0, 300.0), (700.0, 350.0)] {
                assert!(!frame.doc.transition_states.is_empty());
                frame.set_viewport(width, height);
                assert!(frame.doc.style_dirty, "live transition must retain canonical cascade");
                let (_, counts) = measure(|| frame.update_frame_detailed());
                assert_eq!(counts, [1, 0, 0]);
                let mut states: Vec<_> = frame.doc.transition_states.iter().flat_map(|(&id, states)| {
                    states.iter().map(move |state| (id, state.property.clone(),
                        state.from_value.clone(), state.to_value.clone(),
                        state.reversing_adjusted_start_value.clone(),
                        state.reversing_shortening_factor.to_bits(), state.duration_ms.to_bits(),
                        state.delay_ms.to_bits(), format!("{:?}", state.timing_fn),
                        state.allow_discrete, state.start_event_fired))
                }).collect();
                states.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
                results.push((output(&mut frame, &mut renderer, 2.0), states,
                    frame.doc.prev_styles.clone(), frame.doc.animation_overrides.clone()));
            }
            results
        });
        let actual = run(false); let expected = run(true);
        for (a, b) in actual.iter().zip(&expected) {
            parity(&a.0, &b.0, "running CSS transitions");
            assert_eq!((&a.1, &a.2, &a.3), (&b.1, &b.2, &b.3),
                "transition endpoints/reversal/event flag/underlying/sample parity");
        }
    }

    #[test]
    fn resize_provenance_transient_override_and_pending_relayout_guard_clean_flags() {
        let (doc, _fonts) = base(BASE);
        for pending_resource in [false, true] {
            let run = |old| with_legacy(old, || {
                let (mut frame, mut renderer) = frame(doc.clone(), 2.0);
                assert!(!frame.needs_layout && !frame.needs_style && !frame.doc.style_dirty);
                assert!(!frame.doc.has_dirty_layout());
                if pending_resource {
                    frame.pending_resource_relayout = true;
                    frame.last_resource_relayout = Some(std::time::Instant::now());
                } else {
                    let id = frame.doc.get_element_by_id("probe").unwrap();
                    frame.doc.animation_overrides.insert(id, vec![("opacity".into(), ".5".into())]);
                    assert!(frame.doc.active_animations.is_empty() && frame.doc.transition_states.is_empty());
                }
                assert!(!frame.needs_layout, "pending ownership need not raise needs_layout yet");
                frame.set_viewport(800.0, 400.0);
                // Animation overrides wrap layout and are restored after it, so
                // they leave the base styles valid; pending resources do not.
                assert_eq!(frame.doc.style_dirty, pending_resource || old);
                let (_, counts) = measure(|| frame.update_frame_detailed());
                assert_eq!(counts[0], usize::from(pending_resource || old), "{counts:?}");
                assert!(!frame.pending_resource_relayout);
                let actual = output(&mut frame, &mut renderer, 2.0);
                if pending_resource {
                    let (_, next) = measure(|| frame.update_frame_detailed());
                    assert_eq!(next, [0, 0, 0], "resize consumes the resource batch without second layout");
                }
                actual
            });
            parity(&run(false), &run(true), "override/pending resource ownership guard");
        }
    }

    #[test]
    fn resize_provenance_transient_dormant_origin_retains_style_owner_and_full_parity() {
        let html = "<!doctype html><style>body{margin:0;background:white;font:16px 'Rune Cache Fixture'}#probe{margin:50px;width:100px;height:45px;background:#47a;transform:rotate(25deg);transform-origin:10vw 10vh;transition:transform-origin 1000000s steps(1,end)}</style><div id=probe>Origin</div>";
        let (doc, _fonts) = base(html);
        assert!(doc.active_animations.is_empty() && doc.transition_states.is_empty()
            && doc.animation_overrides.is_empty());
        let run = |old| with_legacy(old, || {
            let (mut frame, mut renderer) = frame(doc.clone(), 2.0);
            assert!(frame.doc.transition_states.is_empty());
            let id = frame.doc.get_element_by_id("probe").unwrap();
            let before = frame.doc.get_box_by_id(id).unwrap().style.clone();
            frame.set_viewport(800.0, 400.0);
            frame.update_frame_detailed();
            assert!(Arc::ptr_eq(&before, &frame.doc.get_box_by_id(id).unwrap().style),
                "equal computed values retain the same owner even after full cascade");
            let states: Vec<_> = frame.doc.transition_states.get(&id).into_iter().flatten()
                .map(|state| (state.property.clone(), state.from_value.clone(), state.to_value.clone())).collect();
            (output(&mut frame, &mut renderer, 2.0), states)
        });
        let old = run(true);
        assert!(old.1.is_empty(), "unchanged style owner does not start a transition");
        let actual = run(false);
        assert_eq!(actual.1, old.1, "dormant definition preserves the canonical state");
        parity(&actual.0, &old.0, "dormant viewport origin transition");
    }

    #[test]
    fn resize_provenance_same_band_removes_eight_full_cascades_with_exact_pixels() {
        let (doc, _baseline_fonts) = base(BASE);
        let sizes: Vec<_> = (1..=8).map(|n| (640.0 + n as f32 * 7.0, 320.0 + n as f32)).collect();
        for scale in [1.0, 2.0] {
            let (actual, counts) = sequence(&doc, scale, false, &sizes);
            let (expected, old_counts) = sequence(&doc, scale, true, &sizes);
            assert_eq!(counts.iter().map(|count| count[0]).sum::<usize>(), 0);
            assert_eq!(old_counts.iter().map(|count| count[0]).sum::<usize>(), 8);
            assert!(counts.iter().all(|count| *count == [0, 0, 1]));
            assert!(old_counts.iter().all(|count| *count == [1, 0, 0]));
            for (a, b) in actual.iter().zip(&expected) { parity(a, b, "same-band resize"); }
        }
    }

    #[test]
    fn resize_provenance_viewport_fonts_custom_properties_and_pseudos_are_incremental_exact() {
        let html = "<!doctype html><style>body{margin:0;background:white;font-family:'Rune Cache Fixture'}:root{--space:1vw}#probe{font-size:2vw;line-height:1.4;letter-spacing:.1vw;padding-left:var(--space);width:60%;background:#def}#probe::before{content:'Prefix ';font-size:3vw}#probe::after{content:' End';padding-left:1vh}</style><div id=probe>Neutral viewport dependent text</div>";
        let (doc, _baseline_fonts) = base(html);
        for scale in [1.0, 2.0] {
            let (actual, counts) = sequence(&doc, scale, false, &[(700.0, 350.0), (600.0, 300.0)]);
            let (expected, old_counts) = sequence(&doc, scale, true, &[(700.0, 350.0), (600.0, 300.0)]);
            assert!(counts.iter().all(|count| *count == [0, 1, 0]));
            assert!(old_counts.iter().all(|count| *count == [1, 0, 0]));
            for (a, b) in actual.iter().zip(&expected) { parity(a, b, "viewport-derived styles/pseudos"); }
            assert!(actual[0].rows.iter().any(|row| row.2.font.font_size == CssLength::Px(14.0)));
            assert!(actual[1].rows.iter().any(|row| row.2.font.font_size == CssLength::Px(12.0)));
            assert_ne!(actual[0].pixels, actual[1].pixels);
        }
    }

    #[test]
    fn resize_provenance_svg_hint_viewport_font_stroke_and_inheritance_are_exact() {
        let html = "<!doctype html><style>body{margin:0;background:white;font-family:'Rune Cache Fixture'}svg{display:block}text{fill:#234}path{fill:none;stroke:#235;stroke-width:3}</style><svg id=probe width=300 height=100 font-size='2vw' stroke-dasharray='2vw 1vh' stroke-dashoffset='1vh'><text x=4 y=28>Inherited viewport font</text><g font-size='150%'><text x=4 y=58>Relative child</text></g><path d='M4 80 L280 80'/></svg>";
        let (doc, _baseline_fonts) = base(html);
        let source = doc.get_box_by_id(doc.get_element_by_id("probe").unwrap()).unwrap();
        assert_eq!(source.style.rare().viewport_style_axes & 3, 3);
        for scale in [1.0, 2.0] {
            let sizes = [(800.0, 400.0), (600.0, 300.0), (700.0, 500.0)];
            let (actual, counts) = sequence(&doc, scale, false, &sizes);
            let (expected, old_counts) = sequence(&doc, scale, true, &sizes);
            assert!(counts.iter().all(|count| *count == [0, 1, 0]));
            assert!(old_counts.iter().all(|count| *count == [1, 0, 0]));
            for (index, (a, b)) in actual.iter().zip(&expected).enumerate() {
                parity(a, b, "SVG hint font/stroke/inheritance");
                let svg = a.rows.iter().find(|row| row.0 == "svg").unwrap();
                assert_eq!(svg.2.font.font_size, CssLength::Px(sizes[index].0 * 0.02));
                assert_eq!(svg.2.rare().svg_stroke_dashoffset, Some(CssLength::Px(sizes[index].1 * 0.01)));
                assert_eq!(svg.2.rare().svg_stroke_dasharray.as_deref(),
                    Some([CssLength::Px(sizes[index].0 * 0.02), CssLength::Px(sizes[index].1 * 0.01)].as_slice()));
            }
        }
    }

    #[test]
    fn resize_provenance_svg_hint_in_container_keeps_canonical_query_context() {
        let html = "<!doctype html><style>body{margin:0;background:white;font-family:'Rune Cache Fixture'}#scope{container-type:inline-size;container-name:panel;width:75%}.sized{font-size:4cqw}svg{display:block}text{fill:#234}@container panel (min-width:500px){svg{padding-left:7px}}</style><div id=scope><div class=sized><svg id=probe width=300 height=90 font-size='150%' stroke-dasharray='2vw 1vh' stroke-dashoffset='1vh'><text x=4 y=35>Query parent inherited font</text><g font-size='2em'><text x=4 y=75>Relative descendant</text></g></svg></div></div>";
        let (doc, _baseline_fonts) = base(html);
        for scale in [1.0, 2.0] {
            let sizes = [(800.0, 400.0), (600.0, 300.0), (720.0, 360.0)];
            let (actual, counts) = sequence(&doc, scale, false, &sizes);
            let (expected, old_counts) = sequence(&doc, scale, true, &sizes);
            assert_eq!(counts.iter().map(|count| count[0]).sum::<usize>(), 0);
            assert_eq!(old_counts.iter().map(|count| count[0]).sum::<usize>(), sizes.len());
            for (index, (a, b)) in actual.iter().zip(&expected).enumerate() {
                parity(a, b, "SVG hints with canonical CQ parent font context");
                let svg = a.rows.iter().find(|row| row.0 == "svg").unwrap();
                assert_eq!(svg.2.spacing.padding_left, if index == 1 { CssLength::Zero } else { CssLength::Px(7.0) });
            }
        }
    }

    #[test]
    fn resize_provenance_svg_hint_direct_container_axes_match_css_nearest_context() {
        for vertical in [false, true] { for unit in ["cqw", "cqh", "cqi", "cqb"] {
            let scene = |hint: bool| format!("<!doctype html><style>body{{margin:0;background:white;font-family:'Rune Cache Fixture'}}#outer{{container-type:size;width:80%;height:200px;writing-mode:{}}}#near{{container-type:inline-size;width:50%;height:80px}}svg{{display:block}}text{{fill:#234}}{}</style><div id=outer><div id=near><svg width=180 height=75><g id=probe class=hint {}><text x=3 y=20>Container hint text</text><g font-size='150%'><text x=3 y=50>Inherited relative text</text></g></g></svg></div></div>",
                if vertical { "vertical-rl" } else { "horizontal-tb" },
                if hint { String::new() } else { format!(".hint{{font-size:2{unit}}}") },
                if hint { format!("font-size='2{unit}'") } else { String::new() });
            let (hint_doc, _hint_fonts) = base(&scene(true));
            let (css_doc, _css_fonts) = base(&scene(false));
            let probe_font = |doc: &Document| doc.get_box_by_id(doc.get_element_by_id("probe").unwrap())
                .unwrap().style.font.font_size.clone();
            assert_eq!(probe_font(&hint_doc), probe_font(&css_doc), "initial {unit}/vertical{vertical}");
            for scale in [1.0, 2.0] {
                let sizes = [(800.0, 400.0), (600.0, 300.0), (700.0, 350.0)];
                let (actual, counts) = sequence(&hint_doc, scale, false, &sizes);
                let (old, old_counts) = sequence(&hint_doc, scale, true, &sizes);
                let (css, _) = sequence(&css_doc, scale, true, &sizes);
                assert_eq!(counts.iter().map(|count| count[0]).sum::<usize>(), 0);
                assert!(old_counts.iter().all(|count| *count == [1, 0, 0]));
                for (index, ((a, b), css)) in actual.iter().zip(&old).zip(&css).enumerate() {
                    parity(a, b, "direct SVG CQ hint vs canonical full cascade");
                    let first_group = |out: &Output| out.rows.iter().find(|row| row.0 == "g")
                        .unwrap().2.font.font_size.clone();
                    assert_eq!(first_group(a), first_group(css), "nearest context {unit}/vertical{vertical}/pass{index}");
                    assert!(a.pixels == css.pixels, "hint/CSS exact pixels {unit}/vertical{vertical}/DPR{scale}/pass{index}");
                }
            }
        } }
    }

    #[test]
    fn resize_provenance_svg_hint_container_vars_and_foreign_html_are_exact() {
        let html = "<!doctype html><style>body{margin:0;background:white;font:20px 'Rune Cache Fixture'}#outer{container-type:size;width:80%;height:200px;--size:2cqw}svg{display:block}text{fill:#234}</style><div id=outer><svg id=probe width=250 height=100 font-size='var(--size)'><text x=4 y=24>SVG inherited</text><foreignObject x=4 y=30 width=200 height=50><div font-size='2cqh'>HTML ignored hint<svg width=80 height=25 font-size='2cqi'><text x=2 y=20>SVG again</text></svg></div></foreignObject></svg></div>";
        let (doc, _fonts) = base(html);
        for scale in [1.0, 2.0] {
            let sizes = [(800.0, 400.0), (600.0, 300.0), (700.0, 350.0)];
            let (actual, counts) = sequence(&doc, scale, false, &sizes);
            let (expected, old_counts) = sequence(&doc, scale, true, &sizes);
            assert_eq!(counts.iter().map(|count| count[0]).sum::<usize>(), 0);
            assert!(old_counts.iter().all(|count| *count == [1, 0, 0]));
            for (a, b) in actual.iter().zip(&expected) { parity(a, b, "variable hint/foreignObject/nested SVG"); }
        }
    }

    #[test]
    fn resize_provenance_picture_percentage_hints_remain_layout_resolved() {
        let html = "<!doctype html><style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}picture{display:block;width:80%;background:#def}img{display:block;background:#579}#tail{height:30px;background:#abc}</style><picture><img id=probe width='50%' height=40></picture><div id=tail>After picture</div>";
        let (doc, _baseline_fonts) = base(html);
        assert_eq!(doc.get_box_by_id(doc.get_element_by_id("probe").unwrap()).unwrap().style.box_.width,
            CssLength::Percent(50.0));
        for scale in [1.0, 2.0] {
            let sizes = [(800.0, 400.0), (600.0, 300.0), (720.0, 360.0)];
            let (actual, counts) = sequence(&doc, scale, false, &sizes);
            let (expected, old_counts) = sequence(&doc, scale, true, &sizes);
            assert!(counts.iter().all(|count| *count == [0, 0, 1]));
            assert!(old_counts.iter().all(|count| *count == [1, 0, 0]));
            for (a, b) in actual.iter().zip(&expected) { parity(a, b, "picture percentage hint"); }
        }
    }

    #[test]
    fn resize_provenance_internal_media_and_global_at_rules_retain_full_cascade() {
        let html = "<!doctype html><style>body{margin:0;background:white;font-family:'Rune Cache Fixture'}@property --rank{syntax:'<integer>';inherits:false;initial-value:2}#probe{order:var(--rank);width:60%;height:40px;background:#def}@media(min-width:680px){@property --rank{syntax:'<integer>';inherits:false;initial-value:5}#probe{background:#fa9}}@media(min-height:340px){#probe{padding-top:9px}}</style><div id=probe>Media text</div>";
        let (doc, _baseline_fonts) = base(html);
        for scale in [1.0, 2.0] {
            let sizes = [(700.0, 350.0), (650.0, 330.0), (710.0, 360.0)];
            let (actual, counts) = sequence(&doc, scale, false, &sizes);
            let (expected, old_counts) = sequence(&doc, scale, true, &sizes);
            assert!(counts.iter().all(|count| *count == [1, 0, 0])); assert_eq!(counts, old_counts);
            for (a, b) in actual.iter().zip(&expected) { parity(a, b, "media and global at-rules"); }
            for (result, rank) in actual.iter().zip([5, 2, 5]) {
                assert!(result.rows.iter().any(|row| row.2.layout.order == rank));
            }
        }
    }

    #[test]
    fn resize_provenance_stylesheet_slot_membership_changes_keep_full_fallback() {
        let html = "<!doctype html><style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}#probe{width:60%;height:40px;background:#def}</style><style media='(min-width:680px)'>#probe{padding-left:17px;background:#fa9}</style><div id=probe>Slot threshold text</div>";
        let (doc, _baseline_fonts) = base(html);
        for scale in [1.0, 2.0] {
            let sizes = [(700.0, 350.0), (650.0, 330.0), (710.0, 360.0)];
            let (actual, counts) = sequence(&doc, scale, false, &sizes);
            let (expected, old_counts) = sequence(&doc, scale, true, &sizes);
            assert!(counts.iter().all(|count| *count == [1, 0, 0])); assert_eq!(counts, old_counts);
            for (a, b) in actual.iter().zip(&expected) { parity(a, b, "stylesheet slot membership"); }
            for (index, result) in actual.iter().enumerate() {
                assert_eq!(result.rows.iter().any(|row| row.2.spacing.padding_left == CssLength::Px(17.0)), index != 1);
            }
        }
    }

    #[test]
    fn resize_provenance_container_settlement_remains_canonical_at_active_thresholds() {
        let html = "<!doctype html><style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}#container{container-type:inline-size;container-name:panel;width:100%}#probe{height:30px;background:#def}@container panel (min-width:680px){#probe{padding:9px;background:#fda}}</style><div id=container><div id=probe>Container dependent</div></div>";
        let (doc, _baseline_fonts) = base(html);
        for scale in [1.0, 2.0] {
            let sizes = [(700.0, 350.0), (650.0, 330.0), (710.0, 360.0)];
            let (actual, counts) = sequence(&doc, scale, false, &sizes);
            let (expected, old_counts) = sequence(&doc, scale, true, &sizes);
            assert_eq!(counts.iter().map(|count| count[0]).sum::<usize>(), 0);
            assert_eq!(old_counts.iter().map(|count| count[0]).sum::<usize>(), 3);
            for (a, b) in actual.iter().zip(&expected) { parity(a, b, "canonical CQ settlement"); }
            for (index, result) in actual.iter().enumerate() {
                assert_eq!(result.rows.iter().any(|row| row.2.spacing.padding_left == CssLength::Px(9.0)), index != 1);
            }
        }
    }

    #[test]
    fn resize_provenance_preexisting_dirty_source_and_ready_font_keep_full_fallback() {
        let (doc, _baseline_fonts) = base(BASE);
        for scale in [1.0, 2.0] {
            for mode in 0..6 {
                let run = |old| with_legacy(old, || {
                    let (mut frame, mut renderer) = frame(doc.clone(), scale);
                    match mode {
                        0 => frame.doc.style_dirty = true,
                        1 => {
                            let id = frame.doc.get_element_by_id("probe").unwrap();
                            frame.doc.get_box_by_id_mut(id).unwrap().attributes.insert("style", "padding-left:17px");
                            frame.doc.style_dirty = true;
                        }
                        2 => frame.needs_style = true,
                        3 => frame.engine.queue_ready_font_for_test(crate::css::FontFaceDecl {
                            family: "Arrived Font".into(), ..Default::default()
                        }, include_bytes!("tests/fixtures/fonts/roboto-v20-latin-regular.eot").to_vec()),
                        4 => {
                            // Same-count aggregate mutation without a hash or
                            // document-wide dirty flag: exact indexed-source
                            // authentication must force the full path.
                            let rule = frame.doc.stylesheet.rules.iter_mut()
                                .find(|rule| rule.original_selector == "#probe").unwrap();
                            rule.declarations.insert("padding-left".into(), "19px".into());
                            assert!(!frame.doc.style_dirty);
                        }
                        _ => {
                            frame.doc.hovered_box = frame.doc.get_element_by_id("probe").unwrap();
                            frame.doc.hover_changed = true;
                        }
                    }
                    let face_count = renderer.font_system.db().len();
                    frame.set_viewport(660.0, 330.0);
                    assert!(frame.doc.style_dirty);
                    let (_, counts) = measure(|| frame.update_frame_detailed());
                    assert_eq!(counts, [1, 0, 0]);
                    if mode == 3 {
                        assert!(renderer.font_system.db().len() > face_count);
                        assert!(!frame.geometry_font_commit_pending && !frame.engine.has_pending_fonts());
                    }
                    let probe = frame.doc.get_box_by_id(frame.doc.get_element_by_id("probe").unwrap()).unwrap();
                    if mode == 1 { assert_eq!(probe.style.spacing.padding_left, CssLength::Px(17.0)); }
                    if mode == 4 { assert_eq!(probe.style.spacing.padding_left, CssLength::Px(19.0)); }
                    if mode == 5 { assert_eq!(probe.style.border.border_top_color, Color::rgb(255, 0, 0)); }
                    output(&mut frame, &mut renderer, scale)
                });
                parity(&run(false), &run(true), "preexisting dirty/font fallback");
            }
        }
    }

    #[test]
    fn set_viewport_reports_media_query_list_changes_after_resize() {
        let (doc, _baseline_fonts) = base(BASE);
        let (mut frame, _renderer) = frame(doc.clone(), 1.0);
        let list = frame.doc.match_media_list("(max-width: 640px)");
        let order = Arc::new(std::sync::Mutex::new(Vec::new()));
        for (target, kind) in [(crate::dom::events::WINDOW_TARGET, "resize"),
            (crate::dom::events::VISUAL_VIEWPORT_TARGET, "resize"), (list.target, "change")] {
            let order = order.clone();
            frame.doc.add_event_listener(target, kind, Box::new(move |event, _| {
                order.lock().unwrap().push((event.event_type.clone(), event.matches));
            }), crate::dom::events::ListenerOptions::default());
        }
        let before = frame.doc.media_query_list_matches(list.target).unwrap();
        frame.set_viewport(if before { 900.0 } else { 500.0 }, 330.0);
        // cssom-view-1 resize steps: Window, then VisualViewport, then media queries.
        assert_eq!(*order.lock().unwrap(), [("resize".to_string(), false), ("resize".to_string(), false),
            ("change".to_string(), !before)]);
    }

    #[test]
    fn resize_provenance_resize_callback_mutation_is_not_erased() {
        let (doc, _baseline_fonts) = base(BASE);
        for scale in [1.0, 2.0] {
            let run = |old| with_legacy(old, || {
                let (mut frame, mut renderer) = frame(doc.clone(), scale);
                let id = frame.doc.get_element_by_id("probe").unwrap();
                let called = Arc::new(std::sync::atomic::AtomicUsize::new(0)); let seen = called.clone();
                frame.doc.add_event_listener(crate::dom::events::WINDOW_TARGET, "resize", Box::new(move |_, doc| {
                    assert_eq!((doc.viewport_w, doc.viewport_h), (660.0, 330.0));
                    doc.get_box_by_id_mut(id).unwrap().attributes.insert("style", "padding-left:17px");
                    doc.style_dirty = true;
                    seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }), crate::dom::events::ListenerOptions::default());
                frame.set_viewport(660.0, 330.0);
                assert_eq!(called.load(std::sync::atomic::Ordering::Relaxed), 1);
                assert!(frame.doc.style_dirty);
                let (_, counts) = measure(|| frame.update_frame_detailed()); assert_eq!(counts, [1, 0, 0]);
                assert_eq!(frame.doc.get_box_by_id(id).unwrap().style.spacing.padding_left, CssLength::Px(17.0));
                output(&mut frame, &mut renderer, scale)
            });
            parity(&run(false), &run(true), "resize callback source mutation");
        }
    }

    #[test]
    fn resize_provenance_callback_computed_style_flush_uses_new_viewport() {
        let html = "<!doctype html><style>body{margin:0;background:white;font-family:'Rune Cache Fixture'}#probe{font-size:2vw;width:60%;background:#def}</style><div id=probe>Callback computed style text</div>";
        let (doc, _baseline_fonts) = base(html);
        for scale in [1.0, 2.0] {
            let run = |old| with_legacy(old, || {
                let (mut frame, mut renderer) = frame(doc.clone(), scale);
                let id = frame.doc.get_element_by_id("probe").unwrap();
                let observed = Arc::new(std::sync::Mutex::new(String::new())); let seen = observed.clone();
                frame.doc.add_event_listener(crate::dom::events::WINDOW_TARGET, "resize", Box::new(move |_, doc| {
                    *seen.lock().unwrap() = doc.computed_style_property(id, "font-size");
                }), crate::dom::events::ListenerOptions::default());
                let (_, counts) = measure(|| {
                    frame.set_viewport(660.0, 330.0);
                    frame.update_frame_detailed();
                });
                assert!(counts[0] >= 1, "callback's standalone query must flush dirty geometry canonically");
                assert_eq!(observed.lock().unwrap().as_str(), "13.2px");
                output(&mut frame, &mut renderer, scale)
            });
            parity(&run(false), &run(true), "callback computed-style flush");
        }
    }

    #[test]
    fn resize_provenance_shadow_equal_count_source_ambiguity_keeps_full_fallback() {
        let html = "<!doctype html><style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}</style><div id=host><template shadowrootmode=open><style>.s{color:red}</style><span class=s>Shadow text</span></template></div>";
        let (doc, _baseline_fonts) = base(html);
        for scale in [1.0, 2.0] {
            let run = |old| with_legacy(old, || {
                let (mut frame, mut renderer) = frame(doc.clone(), scale);
                let id = frame.doc.get_element_by_id("host").unwrap();
                let shadow = frame.doc.get_box_by_id_mut(id).unwrap().shadow_root.as_mut().unwrap();
                shadow.document_stylesheets = vec![crate::types::DocumentStylesheet::Inline {
                    css: ".s{color:blue}".into(), media: String::new(),
                }];
                // Root source/dirtiness remains unchanged; counts cannot prove
                // that this same-sized shadow replacement is equivalent.
                assert!(!frame.doc.style_dirty);
                frame.set_viewport(660.0, 330.0); assert!(frame.doc.style_dirty);
                let (_, counts) = measure(|| frame.update_frame_detailed()); assert_eq!(counts, [1, 0, 0]);
                let shadow = frame.doc.get_box_by_id(id).unwrap().shadow_root.as_ref().unwrap();
                assert!(shadow.children.iter().any(|node| node.style.text.color == Color::rgb(0, 0, 255)));
                output(&mut frame, &mut renderer, scale)
            });
            parity(&run(false), &run(true), "shadow same-count source fallback");
        }
    }

    #[test]
    fn resize_provenance_initial_body_stays_unpublished_until_canonical_update() {
        for scale in [1.0, 2.0] {
            let run = |old| with_legacy(old, || {
                let mut renderer = Box::new(crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false)));
                let mut frame = EngineFrame::new(crate::parse_html(BASE), 640.0, 320.0);
                frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
                frame.set_device_pixel_ratio(scale);
                let generation = frame.doc.layout_generation;
                frame.set_viewport(660.0, 330.0);
                assert!(!frame.first_paint_done && !frame.body_geometry_committed);
                assert!(frame.doc.style_dirty && frame.needs_style);
                assert_eq!(frame.doc.layout_generation, generation);
                let (_, counts) = measure(|| frame.update_frame_detailed()); assert_eq!(counts, [1, 0, 0]);
                assert!(frame.first_paint_done && frame.body_geometry_committed);
                output(&mut frame, &mut renderer, scale)
            });
            parity(&run(false), &run(true), "initial correct body publication");
        }
    }
}

/// No-op callbacks — used when host doesn't register any.
struct NoopCallbacks;
impl EngineCallbacks for NoopCallbacks {}

pub(crate) fn streamed_tree_can_paint(root: &WebCore) -> bool {
    root.tag.eq_ignore_ascii_case("body")
        || root.children.iter().any(|child| {
            child.tag.eq_ignore_ascii_case("body")
                || child.tag.eq_ignore_ascii_case("main")
        })
        || root.children.iter().any(streamed_tree_can_paint)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FrameUpdate {
    pub native_progress: crate::types::native_progress::NativeProgressTick,
    pub changed: bool,
    pub visible_geometry_ready: bool,
    pub scroll: crate::dom::api::SmoothScrollUpdate,
    pub rebuild_display_list: bool,
    pub paint_only_display_list_rebuild: bool,
    pub paint_rects: Vec<Rect>,
    pub animation_paint_damage: Option<Vec<crate::renderer::AnimationPaintDamage>>,
    pub pixel_updates: Vec<crate::renderer::CommittedPixelUpdate>,
    pub pixel_paint_rects: Vec<Rect>,
    pub pixel_updates_complete: bool,
    pub resource_paint_rects: Vec<Rect>,
    pub native_control_state_paints: Option<Vec<crate::renderer::NativeControlStatePaint>>,
    pub horizontal_input_scrolls: Vec<u32>,
    pub native_control_hover_delta: Option<NativeControlHoverDelta>,
    pub ordinary_hover_paint_delta: Option<OrdinaryHoverPaintDelta>,
    pub hover_paint_unchanged: bool,
    pub canvas_color: Option<crate::types::Color>,
}

/// Frame-only provenance for a complete geometry-neutral hover transition.
/// The address is compared, never dereferenced; moving the owner rejects reuse.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NativeControlHoverDelta {
    owner: usize,
    before_generation: u64,
    generation: u64,
    previous_hover: u32,
    hover: u32,
    active: u32,
    scroll: (f32, f32),
    changes: Vec<crate::renderer::NativeControlStatePaint>,
}

impl NativeControlHoverDelta {
    pub(crate) fn validated_changes(
        &self, doc: &Document, command_generation: u64, command_hover: u32,
    ) -> Option<&[crate::renderer::NativeControlStatePaint]> {
        (self.owner == doc as *const Document as usize
            && self.before_generation == command_generation
            && self.generation == doc.layout_generation
            && self.previous_hover == command_hover && self.hover == doc.hovered_box
            && self.active == doc.active_box && self.scroll == (doc.scroll_x, doc.scroll_y)
            && !doc.style_dirty && !doc.native_state_dirty && !doc.hover_changed
            && !doc.has_dirty_layout() && doc.animation_overrides.is_empty()
            && !self.changes.is_empty()).then_some(self.changes.as_slice())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OrdinaryHoverPaintDelta {
    owner: usize,
    before_generation: u64,
    generation: u64,
    previous_hover: u32,
    hover: u32,
    active: u32,
    scroll: (f32, f32),
    node_id: u32,
    before_styles: Vec<std::sync::Arc<crate::types::ComputedStyle>>,
}

impl OrdinaryHoverPaintDelta {
    pub(crate) fn validated_owner<'a>(&'a self, doc: &'a Document,
        command_generation: u64, command_hover: u32,
    ) -> Option<(&'a WebCore, &'a [std::sync::Arc<crate::types::ComputedStyle>])> {
        if self.owner != doc as *const Document as usize
            || self.before_generation != command_generation || self.generation != doc.layout_generation
            || self.previous_hover != command_hover || self.hover != doc.hovered_box
            || self.active != doc.active_box || self.scroll != (doc.scroll_x, doc.scroll_y)
            || doc.style_dirty || doc.native_state_dirty || doc.hover_changed
            || doc.has_dirty_layout() || !doc.animation_overrides.is_empty()
        { return None; }
        Some((doc.get_node(self.node_id)?, &self.before_styles))
    }
}

fn ordinary_hover_paint_candidate(doc: &Document) -> Option<u32> {
    let mut owner = None;
    for id in [doc.prev_hovered_box, doc.hovered_box] {
        if id == 0 { continue; }
        let path = doc.node_index.get(&id)?;
        let mut node = &doc.root;
        let mut candidate = None;
        for step in path {
            if !crate::renderer::ordinary_hover_context_supported(node)
                || !matches!(node.used_display(), crate::types::Display::Block | crate::types::Display::FlowRoot) {
                return None;
            }
            if crate::renderer::ordinary_hover_range_owner_supported(node) {
                candidate = Some(node.node_id);
            }
            node = node.children.get(*step as usize)?;
        }
        if node.node_id != id { return None; }
        if !crate::renderer::ordinary_hover_context_supported(node) { return None; }
        if crate::renderer::ordinary_hover_context_supported(node)
            && crate::renderer::ordinary_hover_range_owner_supported(node) {
            candidate = Some(id);
        }
        if let Some(candidate) = candidate {
            if owner.is_some_and(|owner| owner != candidate) { return None; }
            owner = Some(candidate);
        }
    }
    owner
}

struct NativeStatePaintSnapshot(crate::layout::HoverGeometrySnapshot);

struct RetainedVisibleGeometry {
    identity: crate::layout::preparation::GeometryJobIdentity,
    snapshot: crate::layout::preparation::VisibleGeometrySnapshot,
}

#[cfg(test)]
thread_local! {
    static NATIVE_STATE_PAINT_SNAPSHOTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static NATIVE_PAINT_CAPTURE_UNFUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn hover_native_control_paint_candidate(doc: &Document) -> bool {
    if doc.hovered_box == doc.prev_hovered_box { return false; }
    // Checked live endpoints cheaply reject non-control interactions. The
    // authenticated subset observes public same-count stylesheet edits; its
    // existing candidate index is only an admission hint, never the proof.
    let endpoints = [doc.prev_hovered_box, doc.hovered_box];
    if !endpoints.iter().any(|id| doc.get_node(*id).is_some_and(|node|
        matches!(node.tag.as_str(), "input" | "textarea" | "select"))) {
        return false;
    }
    let sheet = doc.stylesheet.cached_hover_state_subset();
    let mut candidates = Vec::new();
    endpoints.iter().any(|id| {
        let Some(node) = doc.get_node(*id) else { return false; };
        if !matches!(node.tag.as_str(), "input" | "textarea" | "select") { return false; }
        sheet.candidate_rules(&node.tag, node.attributes.get("id").map(String::as_str),
            node.attributes.get("class").map_or("", String::as_str).split_ascii_whitespace(),
            &mut candidates);
        candidates.iter().any(|index| sheet.rules[*index].selectors.iter().any(|selector| {
            use crate::css::SelectorPart;
            if !selector.valid || !crate::css::selector_parts_have_state(&selector.parts, "hover") {
                return false;
            }
            let start = selector.parts.iter().rposition(|part|
                matches!(part, SelectorPart::Combinator(_))).map_or(0, |index| index + 1);
            // Index fallback is intentionally broad. Only positive constraints
            // in the subject compound are necessary here; evaluating functions
            // or state/context pseudos without canonical context could reject
            // a real hover change. Leave those unconstrained for the full proof.
            let parts: Vec<_> = selector.parts[start..].iter().filter(|part|
                matches!(part, SelectorPart::Tag(_) | SelectorPart::Id(_)
                    | SelectorPart::Class(_) | SelectorPart::Attribute { .. }))
                .cloned().collect();
            parts.is_empty() || crate::css::CssSelector::new(parts).matches_box(node)
        }))
    })
}

impl NativeStatePaintSnapshot {
    fn layout_hint(&self) -> Option<&crate::layout::HoverGeometrySnapshot> {
        #[cfg(test)]
        if NATIVE_PAINT_CAPTURE_UNFUSED.with(std::cell::Cell::get) { return None; }
        Some(&self.0)
    }

    fn capture(root: &WebCore) -> Option<Self> {
        #[cfg(test)]
        NATIVE_STATE_PAINT_SNAPSHOTS.with(|count| count.set(count.get() + 1));
        crate::layout::HoverGeometrySnapshot::capture_for_native(root).map(Self)
    }

    fn control_changes(
        self,
        doc: &Document,
    ) -> Option<Vec<crate::renderer::NativeControlStatePaint>> {
        self.control_changes_with_hover(doc, None)
    }

    fn control_changes_with_hover(
        self, doc: &Document, hover: Option<[u32; 2]>,
    ) -> Option<Vec<crate::renderer::NativeControlStatePaint>> {
        let mut changes = Vec::new();
        // Compare the complete render tree, including anonymous id-zero boxes.
        // Matching traversal/arity/identity proves placement without DOM lookup
        // or retaining addresses across geometry rewrites.
        let mut nodes = vec![&doc.root];
        for entry in self.0.entries() {
            let (id, tag, before, border, content, children, text) = (
                entry.node_id, &entry.tag, &entry.style, entry.border_rect,
                entry.content_rect, entry.child_count, &entry.text);
            let node = nodes.pop()?;
            if node.node_id != id || &node.tag != tag || node.shadow_root.is_some()
                || node.layout.border_rect != border
                || node.layout.content_rect != content
                || node.children.len() != children
                || &node.text != text
            {
                return None;
            }
            nodes.extend(node.children.iter());
            let native_endpoint = hover.is_some_and(|ids| ids.contains(&id))
                && id != 0 && matches!(node.tag.as_str(), "input" | "textarea" | "select");
            if node.style.as_ref() == before.as_ref() && !native_endpoint {
                continue;
            }
            if !matches!(node.tag.as_str(), "input" | "textarea" | "select")
                // This proof is consumed only after layout reports zero calls;
                // its container/style-query reevaluation has already completed.
                || !node.style.reuses_geometry_from_with_paint_color(before)
            {
                return None;
            }
            changes.push(crate::renderer::NativeControlStatePaint {
                node_id: id,
                before: before.clone(),
                border_rect: border,
                content_rect: content,
            });
        }
        nodes.is_empty().then_some(changes)
    }

    fn ordinary_owner_styles(self, doc: &Document, owner: u32)
        -> Option<Vec<std::sync::Arc<crate::types::ComputedStyle>>> {
        let mut nodes = vec![(&doc.root, false)];
        let mut styles = Vec::new();
        let mut seen_owner = false;
        let mut changed = false;
        for entry in self.0.entries() {
            let (id, tag, before, border, content, children, text) = (
                entry.node_id, &entry.tag, &entry.style, entry.border_rect,
                entry.content_rect, entry.child_count, &entry.text);
            let (node, parent_owned) = nodes.pop()?;
            if node.node_id != id || &node.tag != tag || node.shadow_root.is_some()
                || node.layout.border_rect != border || node.layout.content_rect != content
                || node.children.len() != children || &node.text != text { return None; }
            if id == owner {
                if seen_owner { return None; }
                seen_owner = true;
            }
            let owned = parent_owned || id == owner;
            nodes.extend(node.children.iter().map(|child| (child, owned)));
            if !std::sync::Arc::ptr_eq(&node.style, before)
                && node.style.as_ref() != before.as_ref() {
                if !owned || !node.style.reuses_geometry_from_with_paint_color(before) { return None; }
                changed = true;
            }
            if owned { styles.push(before.clone()); }
        }
        (nodes.is_empty() && seen_owner && changed).then_some(styles)
    }
}

/// Sets `has_dirty_layout_descendant` on the strict ancestors of the node at
/// `path`, so `Document::has_dirty_layout` sees a node dirtied by path.
fn mark_layout_ancestors(root: &mut crate::types::WebCore, path: &[usize]) {
    let mut node = root;
    for &index in path {
        node.has_dirty_layout_descendant = true;
        let Some(child) = node.children.get_mut(index) else { return; };
        node = child;
    }
}

pub(crate) fn mark_font_layout_dirty(node: &mut crate::types::WebCore) {
    node.layout.layout_dirty = true;
    node.layout.line_cache.clear();
    node.layout.inline_runs.clear();
    for child in &mut node.children {
        mark_font_layout_dirty(child);
    }
    if let Some(shadow) = node.shadow_root.as_mut() {
        for child in &mut shadow.children {
            mark_font_layout_dirty(child);
        }
    }
}

#[derive(Clone, Copy)]
enum GeometryRetirement {
    Invalidated(crate::profile::Phase),
    Applied,
    Stale,
    Unsupported,
}

impl GeometryRetirement {
    fn phase(self, running: bool) -> crate::profile::Phase {
        use crate::profile::Phase;
        match self {
            Self::Applied => Phase::GeometryRetireAppliedCleanup,
            Self::Stale => Phase::GeometryRetireStaleCleanup,
            Self::Unsupported => Phase::GeometryRetireUnsupportedRecovery,
            Self::Invalidated(_) if running => Phase::GeometryRetireRunning,
            Self::Invalidated(_) => Phase::GeometryRetireCompleted,
        }
    }
}

#[cfg(test)]
thread_local! {
    static GEOMETRY_RETIREMENT_TEST: std::cell::RefCell<Option<(bool, Vec<crate::profile::Phase>, usize)>>
        = const { std::cell::RefCell::new(None) };
}

fn geometry_retirement_profiling() -> bool {
    #[cfg(test)]
    if let Some(enabled) = GEOMETRY_RETIREMENT_TEST.with(|test| test.borrow().as_ref().map(|t| t.0)) {
        return enabled;
    }
    crate::profile::is_enabled()
}

fn record_geometry_retirement(phase: crate::profile::Phase) {
    #[cfg(test)]
    if GEOMETRY_RETIREMENT_TEST.with(|test| {
        if let Some((_, phases, _)) = test.borrow_mut().as_mut() {
            phases.push(phase);
            true
        } else { false }
    }) { return; }
    crate::profile::record_count(phase, 1);
}

fn geometry_retirement_epoch() -> u64 {
    #[cfg(test)]
    if GEOMETRY_RETIREMENT_TEST.with(|test| {
        if let Some((_, _, calls)) = test.borrow_mut().as_mut() {
            *calls += 1;
            true
        } else { false }
    }) { return 0; }
    crate::profile::epoch()
}

#[cfg(test)]
thread_local! {
    static READINESS_IMAGE_REUSE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn with_readiness_image_reuse_disabled_for_test<T>(body: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) { READINESS_IMAGE_REUSE_DISABLED.with(|flag| flag.set(self.0)); }
    }
    let _restore = Restore(READINESS_IMAGE_REUSE_DISABLED.with(|flag| flag.replace(true)));
    body()
}

/// A single immutable readiness decision. Never retain across owner updates.
pub(crate) struct FrameReadiness<'a> {
    frame: &'a EngineFrame,
    animated_images: std::cell::Cell<Option<bool>>,
}

impl FrameReadiness<'_> {
    fn animated_images(&self) -> bool {
        #[cfg(test)]
        if READINESS_IMAGE_REUSE_DISABLED.with(|disabled| disabled.get()) {
            return self.frame.doc.has_visible_animated_images(
                self.frame.doc.scroll_y, self.frame.viewport_h);
        }
        if let Some(value) = self.animated_images.get() { return value; }
        let value = self.frame.doc.has_visible_animated_images(
            self.frame.doc.scroll_y, self.frame.viewport_h);
        self.animated_images.set(Some(value));
        value
    }

    pub(crate) fn needs_render(&self) -> bool {
        self.frame.needs_render_with_images(|| self.animated_images())
    }

    pub(crate) fn has_animations(&self) -> bool {
        self.frame.has_animations_with_images(|| self.animated_images())
    }

    fn needs_idle_update(&self) -> bool {
        self.needs_render() || self.frame.has_pending_style_or_resource_commit()
            || self.dirty_geometry_pending() || self.other_idle_work_pending()
    }

    fn dirty_geometry_pending(&self) -> bool {
        let frame = self.frame;
        frame.doc.has_dirty_layout()
            && !(frame.initial_cascade_preparation_enabled
                && frame.initial_body_cascade_pending && !frame.body_geometry_committed)
    }

    fn other_idle_work_pending(&self) -> bool {
        let frame = self.frame;
        frame.doc.pending_images.is_some()
            || frame.doc.pending_stylesheets.is_some()
            || !frame.pending_stylesheet_schedules.is_empty()
            || frame.doc.has_pending_async_inline_stylesheets()
            || frame.engine.has_pending_fonts()
            || self.has_animations()
            || frame.video_update_pending.load(std::sync::atomic::Ordering::Acquire)
            || frame.video_urgent_update_pending.load(std::sync::atomic::Ordering::Acquire)
            || frame.last_color_scheme_preference != crate::css::color_scheme_preference()
            || frame.last_forced_colors != crate::css::forced_colors()
    }

    fn completed_viewport_work_pending(&self) -> bool {
        let frame = self.frame;
        if frame.needs_render_excluding_geometry_with_images(|| self.animated_images())
            || frame.has_pending_style_or_resource_commit() || self.other_idle_work_pending()
            || frame.geometry_font_commit_pending || frame.pending_resource_targeted_restyle
        { return true; }
        if frame.geometry_preparation.is_none() && !self.dirty_geometry_pending() {
            return false;
        }
        // Only this existing receipt can exempt staged resize dirtiness. Never
        // retain the verdict: publication and every reuse validate live inputs.
        frame.geometry_preparation_retired
            || !frame.geometry_preparation.as_ref().is_some_and(|job|
                job.is_prepared_resize() && job.geometry_inputs_match(
                    &frame.doc, &frame.engine, frame.viewport_w, frame.viewport_h))
    }
}

/// The self-contained engine. Wraps Document + LayoutEngine into a frame-based
/// update cycle. The host feeds content and events; the engine handles
/// cascade, layout, and display list internally.
pub struct EngineFrame {
    pub doc: Document,
    pub engine: LayoutEngine,
    /// Whether any DOM mutation or style change occurred since last frame.
    needs_style: bool,
    // Only permits canonical preparation of a callback-free settled resize.
    resize_style_request: bool,
    settled_resize_request: bool,
    /// A settled worker cascade was published without its geometry; the next
    /// owner layout is the full-cascade continuation, not a restyle.
    settled_cascade_committed: bool,
    /// Per flipped rule set: whether its variable flip is local enough for the
    /// owner's incremental cascade (`variable_flip_is_local`).
    variable_flip_locality: std::collections::HashMap<(usize, Vec<usize>), bool>,
    settled_resize_preparation: Option<resize_preparation::ResizePreparation>,
    settled_resize_epoch: u64,
    /// Whether layout needs to run (set when style changes geometry-affecting properties).
    needs_layout: bool,
    /// Owner layout fills the viewport first and defers block flow below a
    /// cutoff to later passes.
    viewport_first_layout: bool,
    /// Cutoff of the last pass that deferred content; later passes extend it.
    progressive_band: Option<f32>,
    geometry_preparation_enabled: bool,
    visible_geometry_consumer_enabled: bool,
    geometry_preparation: Option<crate::layout::preparation::GeometryPreparation>,
    visible_geometry: Option<RetainedVisibleGeometry>,
    visible_geometry_ready_pending: bool,
    initial_geometry_epoch: Option<u64>,
    geometry_preparation_retired: bool,
    // Profile session and first known invalidation cause, never a validity proof.
    geometry_retirement_cause: Option<(u64, crate::profile::Phase)>,
    // Diagnostics only, never consulted for admission or queue readiness.
    geometry_image_poll_evidence: Option<(u64, crate::types::document_core::ImagePollEvidence)>,
    geometry_font_commit_pending: bool,
    initial_cascade_preparation_enabled: bool,
    initial_cascade_preparation: Option<crate::css::cascade_preparation::CascadePreparation>,
    initial_cascade_snapshot_started: Option<std::time::Instant>,
    #[cfg(test)]
    initial_launch_work: [usize; 2],
    initial_cascade_preparation_retired: bool,
    initial_body_cascade_pending: bool,
    initial_cascade_epoch: u64,
    /// Whether the display needs redrawing (set after any visible change).
    needs_paint: bool,
    /// Viewport dimensions.
    viewport_w: f32,
    viewport_h: f32,
    /// Last reported scroll height — used to detect changes for callback.
    last_scroll_height: f32,
    /// Whether initial content has been loaded (for on_first_paint).
    first_paint_done: bool,
    first_paint_notified: bool,
    /// A successful body layout, independent of the legacy head-canvas callback.
    body_geometry_committed: bool,
    native_progress: crate::types::native_progress::NativeProgressAnimations,
    /// Stateful HTML tokenizer/parser for progressive chunked loading.
    streaming_parser: Option<crate::html::streaming::StreamingParser>,
    html_stream_complete: bool,
    /// Parser paths are source-order cursors, not indices into the layout tree:
    /// layout may insert anonymous boxes between arriving HTML chunks.
    stream_node_ids: std::collections::HashMap<Vec<usize>, u32>,
    /// Streamed node id -> nearest `<svg>` ancestor-or-self id, and each
    /// streamed `<svg>` -> its nearest enclosing `<svg>`. Lets a mutation find
    /// its SVG ancestors without hashing every prefix of its path (that was
    /// O(depth²) per mutation: 9 s for 1000 nested blocks).
    stream_svg_scope: std::collections::HashMap<u32, u32>,
    stream_svg_outer: std::collections::HashMap<u32, u32>,
    /// Stylesheet results discovered while streaming HTML.
    stylesheet_tx: Option<std::sync::Arc<crate::css::publication::StylesheetPublication>>,
    last_initial_stylesheet_poll: Option<std::time::Instant>,
    initial_stylesheet_poll_producers: Option<usize>,
    #[cfg(test)]
    stylesheet_poll_drains: usize,
    scheduled_stylesheets: std::collections::HashSet<String>,
    pending_stylesheet_schedules: std::collections::VecDeque<(usize, String, String)>,
    image_tx: Option<std::sync::mpsc::SyncSender<crate::types::PendingImageResult>>,
    scheduled_images: std::collections::HashSet<String>,
    queued_image_tasks: Vec<(u32, crate::types::PendingImageTarget, String, crate::ResourceTaskHandle)>,
    image_priority_epoch: Option<(u64, [u32; 4])>,
    #[cfg(test)]
    resource_discovery_calls: (usize, usize),
    video_tx: Option<std::sync::mpsc::SyncSender<PendingVideoUpdate>>,
    video_rx: Option<std::sync::mpsc::Receiver<PendingVideoUpdate>>,
    video_update_pending: std::sync::Arc<std::sync::atomic::AtomicBool>,
    video_urgent_update_pending: std::sync::Arc<std::sync::atomic::AtomicBool>,
    scheduled_videos: std::collections::HashSet<(u32, String)>,
    webm_playback: std::collections::HashMap<(u32, String), crate::video::playback::Playback>,
    media_presentation_gating: bool,
    media_host_hidden: bool,
    pending_density_reselection: bool,
    cache_dir: Option<String>,
    resource_wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// Resource arrivals are bursty. Keep parsed CSS/images/fonts available
    /// immediately, but coalesce the expensive relayout/cascade work to the
    /// browser frame loop instead of doing it once per arriving fragment.
    pending_resource_relayout: bool,
    pending_resource_restyle: bool,
    pending_resource_targeted_restyle: bool,
    last_resource_relayout: Option<std::time::Instant>,
    last_animation_layout_values: std::collections::HashMap<u32, Vec<(String, String)>>,
    suspended_svg_scroll: Option<(f32, f32)>,
    visible_svg_animation_running: bool,
    last_color_scheme_preference: crate::css::ColorSchemePreference,
    last_forced_colors: bool,
    /// Host callbacks (boxed trait object).
    callbacks: Box<dyn EngineCallbacks>,
}

impl EngineFrame {
    /// Create from an existing Document.
    pub fn new(mut doc: Document, viewport_w: f32, viewport_h: f32) -> Self {
        doc.viewport_w = viewport_w;
        doc.viewport_h = viewport_h;
        if doc.preserve_stylesheet_document_order {
            doc.reevaluate_stylesheet_media(viewport_w, viewport_h);
        }
        let mut engine = LayoutEngine::new();
        engine.viewport_w = viewport_w;
        engine.viewport_h = viewport_h;
        Self {
            doc,
            engine,
            needs_style: true,
            resize_style_request: false,
            settled_resize_request: false,
            settled_cascade_committed: false,
            variable_flip_locality: std::collections::HashMap::new(),
            settled_resize_preparation: None,
            settled_resize_epoch: 0,
            needs_layout: true,
            viewport_first_layout: false,
            progressive_band: None,
            geometry_preparation_enabled: false,
            visible_geometry_consumer_enabled: false,
            geometry_preparation: None,
            visible_geometry: None,
            visible_geometry_ready_pending: false,
            initial_geometry_epoch: None,
            geometry_preparation_retired: false,
            geometry_retirement_cause: None,
            geometry_image_poll_evidence: None,
            geometry_font_commit_pending: false,
            initial_cascade_preparation_enabled: false,
            initial_cascade_preparation: None,
            initial_cascade_snapshot_started: None,
            #[cfg(test)]
            initial_launch_work: [0; 2],
            initial_cascade_preparation_retired: false,
            initial_body_cascade_pending: true,
            initial_cascade_epoch: 0,
            needs_paint: true,
            viewport_w,
            viewport_h,
            last_scroll_height: 0.0,
            first_paint_done: false,
            first_paint_notified: false,
            body_geometry_committed: false,
            native_progress: Default::default(),
            streaming_parser: None,
            html_stream_complete: true,
            stream_node_ids: std::collections::HashMap::new(),
            stream_svg_scope: std::collections::HashMap::new(),
            stream_svg_outer: std::collections::HashMap::new(),
            stylesheet_tx: None,
            last_initial_stylesheet_poll: None,
            initial_stylesheet_poll_producers: None,
            #[cfg(test)]
            stylesheet_poll_drains: 0,
            scheduled_stylesheets: std::collections::HashSet::new(),
            pending_stylesheet_schedules: std::collections::VecDeque::new(),
            image_tx: None,
            scheduled_images: std::collections::HashSet::new(),
            queued_image_tasks: Vec::new(),
            image_priority_epoch: None,
            #[cfg(test)]
            resource_discovery_calls: (0, 0),
            video_tx: None,
            video_rx: None,
            video_update_pending: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            video_urgent_update_pending: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
                false,
            )),
            scheduled_videos: std::collections::HashSet::new(),
            webm_playback: std::collections::HashMap::new(),
            pending_density_reselection: false,
            cache_dir: None,
            resource_wake: None,
            pending_resource_relayout: false,
            pending_resource_restyle: false,
            pending_resource_targeted_restyle: false,
            last_resource_relayout: None,
            last_animation_layout_values: std::collections::HashMap::new(),
            suspended_svg_scroll: None,
            visible_svg_animation_running: false,
            last_color_scheme_preference: crate::css::color_scheme_preference(),
            last_forced_colors: crate::css::forced_colors(),
            callbacks: Box::new(NoopCallbacks),
            media_presentation_gating: false,
            media_host_hidden: false,
        }
    }

    /// Create an empty engine — content is set via `load_html()` or DOM API.
    pub fn empty(viewport_w: f32, viewport_h: f32) -> Self {
        let doc = crate::html::parse_html("<html><head></head><body></body></html>");
        Self::new(doc, viewport_w, viewport_h)
    }

    /// Create streaming state for a worker-owned parser without cascading a
    /// disposable skeleton or constructing a second insertion cursor.
    pub(crate) fn new_preparsed_streaming(viewport_w: f32, viewport_h: f32, base_url: &str) -> Self {
        let mut frame = Self::new(Self::streaming_document(base_url), viewport_w, viewport_h);
        frame.reset_streaming_state(base_url, false);
        frame
    }

    /// Register host callbacks. The engine pushes events — the host never polls.
    pub fn set_callbacks(&mut self, callbacks: impl EngineCallbacks + 'static) {
        self.callbacks = Box::new(callbacks);
    }

    pub fn set_cache_dir(&mut self, cache_dir: Option<String>) {
        self.cache_dir = cache_dir.clone();
        self.engine.resource_cache_dir = cache_dir;
    }

    pub fn set_resource_wake(&mut self, wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>) {
        self.resource_wake = wake;
    }

    pub(crate) fn set_initial_cascade_preparation_enabled(&mut self, enabled: bool) {
        self.initial_cascade_preparation_enabled = enabled;
        if !enabled {
            self.retire_initial_cascade_preparation();
        }
    }

    pub(crate) fn initial_cascade_preparation_enabled(&self) -> bool {
        self.initial_cascade_preparation_enabled
    }

    pub(crate) fn initial_cascade_preparation_pending(&self) -> bool {
        self.initial_cascade_preparation.is_some()
            || (self.initial_geometry_epoch.is_some() && self.geometry_preparation.is_some())
    }

    pub(crate) fn has_committed_body_layout(&self) -> bool {
        self.body_geometry_committed && !self.initial_body_cascade_pending
            && !self.needs_style && !self.needs_layout
            && !self.doc.style_dirty && !self.doc.has_dirty_layout()
            && !self.geometry_font_commit_pending
            && !self.initial_cascade_preparation_pending()
    }

    /// The owner explicitly identifies the first body request, including after
    /// a head-canvas layout. Never reset the document's real geometry generation.
    pub(crate) fn request_initial_body_cascade(&mut self) {
        self.body_geometry_committed = false;
        self.initial_body_cascade_pending = true;
        self.native_progress.invalidate();
        self.mark_style_dirty();
    }

    fn invalidate_initial_cascade_request(&mut self) {
        self.retire_settled_resize();
        self.resize_style_request = false;
        #[cfg(test)]
        if self.initial_cascade_preparation.is_some() && !self.initial_cascade_preparation_retired {
            self.initial_launch_work[1] += 1;
        }
        self.initial_cascade_epoch = self.initial_cascade_epoch.wrapping_add(1);
        self.retire_initial_cascade_preparation();
    }

    fn initial_cascade_sync_barrier(&mut self) {
        self.count_initial_cascade_retirement(crate::profile::Phase::CascadePrepareRetireSyncBarrier);
        self.invalidate_initial_cascade_request();
        self.retire_initial_cascade_preparation();
        self.initial_body_cascade_pending = false;
    }

    fn count_initial_cascade_retirement(&self, reason: crate::profile::Phase) {
        if crate::profile::is_enabled() && !self.initial_cascade_preparation_retired
            && self.initial_cascade_preparation.as_ref().is_some_and(|job| !job.finished())
        {
            crate::profile::record_count(reason, 1);
        }
    }

    fn retire_initial_cascade_preparation(&mut self) {
        if let Some(job) = &mut self.initial_cascade_preparation {
            job.retire();
            self.initial_cascade_preparation_retired = true;
        }
        self.cleanup_initial_cascade_preparation();
    }

    fn cleanup_initial_cascade_preparation(&mut self) {
        if self.initial_cascade_preparation_retired
            && self.initial_cascade_preparation.as_ref().is_none_or(|job| !job.running())
        {
            self.initial_cascade_preparation = None;
            self.initial_cascade_preparation_retired = false;
        }
    }

    fn initial_cascade_worker_running(&self) -> bool {
        (!self.initial_cascade_preparation_retired
            && self.initial_cascade_preparation.as_ref().is_some_and(|job| job.running()))
            || (self.initial_geometry_epoch.is_some() && !self.geometry_preparation_retired
                && self.geometry_preparation.as_ref().is_some_and(|job| job.running()))
    }

    fn can_stage_initial_cascade(&self) -> bool {
        self.initial_cascade_preparation_enabled && self.initial_body_cascade_pending
            && (self.needs_style || self.doc.style_dirty || self.initial_cascade_preparation.is_some())
            && !self.doc.hover_changed && !self.doc.native_state_dirty
            && self.doc.hovered_box == 0 && self.doc.focused_box == 0
            // CSS preparation has no font-resource input and preserves live
            // payloads. The pending font fence remains until geometry commits.
            && self.doc.active_box == 0
            && self.geometry_preparation.is_none()
    }

    // None defers geometry/publication; true supplies a validated full cascade.
    #[cfg(test)]
    fn prepare_initial_cascade(&mut self) -> Option<bool> {
        self.prepare_initial_cascade_guarded(&mut || true)
    }

    fn prepare_initial_cascade_guarded(&mut self, allow_start: &mut dyn FnMut() -> bool) -> Option<bool> {
        use crate::css::cascade_preparation::{CascadePreparation, CascadeCommitPoll};
        self.cleanup_initial_cascade_preparation();
        if self.initial_cascade_preparation_retired {
            return None;
        }
        if let Some(job) = &mut self.initial_cascade_preparation {
            match job.poll_and_commit(&mut self.doc, self.viewport_w, self.viewport_h, self.initial_cascade_epoch) {
                CascadeCommitPoll::Pending => return None,
                CascadeCommitPoll::Applied => {
                    self.retire_initial_cascade_preparation();
                    return Some(true);
                }
                CascadeCommitPoll::Unsupported => {
                    self.retire_initial_cascade_preparation();
                    return Some(false);
                }
                CascadeCommitPoll::Stale | CascadeCommitPoll::Retired => {
                    self.retire_initial_cascade_preparation();
                    return None;
                }
            }
        }
        // Include publications that became ready during this owner turn, without
        // waiting for future arrivals or draining until quiet.
        self.poll_streamed_stylesheets();
        #[cfg(test)]
        tests::run_initial_css_post_drain(self);
        if self.has_owned_ready_stylesheets() {
            return None;
        }
        if self.initial_stylesheet_pending() || !self.can_stage_initial_cascade() {
            return None;
        }
        if !allow_start() { return None; }
        self.doc.flush_svg_structure();
        self.doc.flush_slot_assignments();
        // Head/partial geometry can leave authenticated generated/formatting
        // inputs. Classify both modes together instead of retrying topology.
        self.initial_cascade_preparation = CascadePreparation::start_initial_or_settled(
            &self.doc, self.viewport_w, self.viewport_h, self.initial_cascade_epoch,
            self.resource_wake.clone(),
        );
        if self.initial_cascade_preparation.is_some() {
            #[cfg(test)]
            { self.initial_launch_work[0] += 1; }
            self.initial_cascade_snapshot_started = Some(std::time::Instant::now());
            None
        } else { Some(false) }
    }

    #[cfg(test)]
    pub(crate) fn initial_launch_work_for_test(&self) -> [usize; 2] {
        self.initial_launch_work
    }

    pub(crate) fn initial_cascade_snapshot_started(&self) -> Option<std::time::Instant> {
        // Batching a replacement must not delay polling a valid cascade or its
        // geometry checkpoints. Retired workers continue cancellation privately.
        if (self.initial_cascade_preparation.is_some() && !self.initial_cascade_preparation_retired)
            || (self.geometry_preparation.is_some() && !self.geometry_preparation_retired)
        { return None; }
        self.initial_cascade_snapshot_started
    }

    pub(crate) fn set_geometry_preparation_enabled(&mut self, enabled: bool) {
        self.geometry_preparation_enabled = enabled;
        if !enabled { self.retire_settled_resize(); }
        if !enabled { self.resize_style_request = false; }
        if !enabled && self.geometry_preparation.is_some() {
            self.retire_geometry_preparation_with(GeometryRetirement::Invalidated(
                crate::profile::Phase::GeometryRetireCausePolicy));
            self.needs_layout = true;
        }
    }

    pub(crate) fn geometry_preparation_pending(&self) -> bool {
        self.geometry_preparation.is_some() || self.settled_resize_preparation.is_some()
    }

    pub(crate) fn set_visible_geometry_consumer_enabled(&mut self, enabled: bool) {
        if self.visible_geometry_consumer_enabled == enabled { return; }
        self.visible_geometry_consumer_enabled = enabled;
        if !enabled {
            if self.settled_resize_request || self.settled_resize_preparation.is_some() {
                self.retire_settled_resize();
                self.needs_layout = true;
            }
            self.visible_geometry = None;
            self.visible_geometry_ready_pending = false;
            if self.geometry_preparation.as_ref().is_some_and(|job| job.produces_visible_checkpoints()) {
                self.retire_geometry_preparation_with(GeometryRetirement::Invalidated(
                    crate::profile::Phase::GeometryRetireCausePolicy));
                self.needs_layout = true;
            }
        }
    }

    fn retire_geometry_preparation(&mut self) {
        self.retire_geometry_preparation_with(GeometryRetirement::Invalidated(
            crate::profile::Phase::GeometryRetireCauseAdmission));
    }

    fn note_geometry_invalidation(&mut self, cause: crate::profile::Phase) {
        self.retire_settled_resize();
        if !geometry_retirement_profiling() { return; }
        if self.geometry_preparation.is_none() || self.geometry_preparation_retired { return; }
        let epoch = geometry_retirement_epoch();
        if self.geometry_retirement_cause.is_none_or(|(previous, _)| previous != epoch) {
            self.geometry_retirement_cause = Some((epoch, cause));
        }
    }

    pub(crate) fn note_history_geometry_invalidation(&mut self) {
        self.note_geometry_invalidation(crate::profile::Phase::GeometryRetireCauseHistory);
    }

    fn retire_geometry_preparation_with(&mut self, outcome: GeometryRetirement) -> bool {
        if !matches!(outcome, GeometryRetirement::Applied) { self.retire_settled_resize(); }
        let prepared_resize = (!self.geometry_preparation_retired).then(||
            self.geometry_preparation.as_ref().filter(|job| job.is_prepared_resize())
                .map(|job| !self.doc.style_dirty && job.geometry_inputs_match(&self.doc, &self.engine,
                    self.viewport_w, self.viewport_h))).flatten();
        if prepared_resize == Some(false) {
            self.doc.style_dirty = true;
            self.needs_style = true;
            self.needs_layout = true;
        }
        self.resize_style_request = false;
        if geometry_retirement_profiling() {
            if !self.geometry_preparation_retired && let Some(job) = &self.geometry_preparation {
                record_geometry_retirement(outcome.phase(job.running()));
                // Cleanup after a successful poll is not cancellation, even if
                // the worker is still dropping its private environment.
                if !matches!(outcome, GeometryRetirement::Applied) {
                    let cause = self.geometry_retirement_cause
                        .filter(|(epoch, _)| *epoch == geometry_retirement_epoch()).map(|(_, cause)| cause)
                        .or(match outcome { GeometryRetirement::Invalidated(cause) => Some(cause), _ => None });
                    if let Some(cause) = cause { record_geometry_retirement(cause); }
                }
            }
            self.geometry_retirement_cause = None;
        }
        self.visible_geometry = None;
        self.visible_geometry_ready_pending = false;
        if let Some(job) = &mut self.geometry_preparation {
            job.retire();
        }
        self.geometry_preparation_retired = self.geometry_preparation.is_some();
        if self.geometry_preparation.as_ref().is_some_and(|job| !job.running()) {
            self.geometry_preparation = None;
            self.geometry_preparation_retired = false;
        }
        prepared_resize == Some(true)
    }

    /// Borrow only while this job's current source, resources and band validate.
    /// Recording can promote fonts; callers must revalidate before replay too.
    pub(crate) fn visible_geometry_checkpoint(&self) -> Option<(
        &crate::layout::preparation::GeometryJobIdentity,
        &crate::layout::preparation::VisibleGeometrySnapshot,
    )> {
        if self.settled_resize_preparation.is_some() {
            return self.settled_resize_visible_checkpoint();
        }
        if !self.visible_geometry_consumer_enabled || self.geometry_preparation_retired
            || self.initial_geometry_epoch.is_some_and(|epoch| epoch != self.initial_cascade_epoch)
        { return None; }
        let retained = self.visible_geometry.as_ref()?;
        let job = self.geometry_preparation.as_ref()?;
        if !job.matches_identity(&retained.identity)
            || job.validate_visible_checkpoint(&self.doc, &self.engine, &retained.snapshot,
                self.viewport_w, self.viewport_h).is_err()
        { return None; }
        Some((&retained.identity, &retained.snapshot))
    }

    /// Revalidate a cached paint's job token against the retained checkpoint.
    pub(crate) fn visible_geometry_checkpoint_for(
        &self, identity: &crate::layout::preparation::GeometryJobIdentity,
    ) -> Option<&crate::layout::preparation::VisibleGeometrySnapshot> {
        let (_, snapshot) = self.visible_geometry_checkpoint()?;
        if let Some(job) = &self.settled_resize_preparation {
            return job.matches_identity(identity).then_some(snapshot);
        }
        self.geometry_preparation.as_ref()?.matches_identity(identity).then_some(snapshot)
    }

    /// Acknowledge successful checkpoint replay, not completion of geometry.
    pub(crate) fn acknowledge_visible_geometry_paint(
        &mut self, identity: &crate::layout::preparation::GeometryJobIdentity,
    ) -> bool {
        if self.visible_geometry_checkpoint_for(identity).is_none() { return false; }
        self.notify_first_paint();
        true
    }

    fn notify_first_paint(&mut self) {
        if !self.first_paint_notified {
            self.first_paint_notified = true;
            self.callbacks.on_first_paint();
        }
    }

    fn poll_visible_geometry(&mut self) -> bool {
        if !self.visible_geometry_consumer_enabled { return true; }
        let Some(job) = self.geometry_preparation.as_mut() else { return true; };
        let result = job.poll_visible(&self.doc, &self.engine, self.viewport_w, self.viewport_h);
        match result {
            Ok(Some(snapshot)) => {
                self.visible_geometry = Some(RetainedVisibleGeometry { identity: job.identity(), snapshot });
                self.visible_geometry_ready_pending = true;
                self.needs_paint = true;
            }
            Ok(None) => {
                if self.visible_geometry.is_some() && self.visible_geometry_checkpoint().is_none() {
                    if self.geometry_preparation.as_ref().is_some_and(|job|
                        job.geometry_inputs_match(&self.doc, &self.engine, self.viewport_w, self.viewport_h))
                    {
                        self.visible_geometry = None;
                        self.visible_geometry_ready_pending = false;
                        return true;
                    }
                    self.retire_geometry_preparation_with(GeometryRetirement::Invalidated(
                        crate::profile::Phase::GeometryRetireCauseCheckpoint));
                    self.needs_layout = true;
                    return false;
                }
            }
            Err(_) => {
                // Old checkpoint pixels must not paint, but a raster-only
                // publication does not invalidate the worker's geometry.
                if self.geometry_preparation.as_ref().is_some_and(|job|
                    job.geometry_inputs_match(&self.doc, &self.engine, self.viewport_w, self.viewport_h))
                {
                    self.visible_geometry = None;
                    self.visible_geometry_ready_pending = false;
                    return true;
                }
                self.retire_geometry_preparation_with(GeometryRetirement::Invalidated(
                    crate::profile::Phase::GeometryRetireCauseCheckpoint));
                self.needs_layout = true;
                return false;
            }
        }
        true
    }

    fn can_stage_geometry_request(&self) -> bool {
        self.geometry_preparation_enabled
            && !self.settled_resize_request && self.settled_resize_preparation.is_none()
            && (self.first_paint_done || self.initial_geometry_epoch.is_some())
            && (self.initial_cascade_preparation.is_none()
                || (self.initial_geometry_epoch.is_some() && self.initial_cascade_preparation_retired))
            && self.initial_geometry_epoch.is_none_or(|epoch| epoch == self.initial_cascade_epoch)
            && (!self.needs_style || self.resize_style_request) && !self.doc.style_dirty
            && !self.doc.hover_changed && !self.doc.native_state_dirty
            && !self.pending_resource_restyle
            && (!self.geometry_font_commit_pending || self.initial_geometry_epoch.is_some())
    }

    fn geometry_cleanup_blocks_restart(&mut self, running: bool) -> bool {
        if !self.geometry_preparation_retired { return false; }
        if running { return true; }
        self.geometry_preparation = None;
        self.geometry_preparation_retired = false;
        false
    }

    fn report_initial_geometry_rejection(&mut self) {
        if crate::profile::is_enabled()
            && let Some(rejection) = self.engine.take_initial_geometry_rejection()
        {
            eprintln!(
                "[profile] initial geometry fallback: {:?}, node {:?}, rule {:?}",
                rejection.reason, rejection.node_id, rejection.rule_index,
            );
        }
    }

    fn start_initial_geometry_preparation(&mut self) -> Option<crate::layout::preparation::GeometryPreparation> {
        use crate::layout::preparation::GeometryPreparation;
        let start = if self.visible_geometry_consumer_enabled {
            GeometryPreparation::start_initial_after_full_cascade_with_visible
        } else { GeometryPreparation::start_initial_after_full_cascade };
        start(&mut self.doc, &mut self.engine, self.viewport_w, self.viewport_h, self.resource_wake.clone())
    }

    fn note_installed_font_resources(&mut self) {
        self.geometry_font_commit_pending = true;
        self.retire_geometry_preparation_with(GeometryRetirement::Invalidated(
            crate::profile::Phase::GeometryRetireCauseFonts));
        mark_font_layout_dirty(&mut self.doc.root);
        self.needs_layout = true;
    }

    fn finish_owner_geometry_with_ready_fonts(
        &mut self, mode: crate::layout::OwnerLayoutMode,
        native_hint: Option<&crate::layout::HoverGeometrySnapshot>,
    ) -> bool {
        let Some(inputs) = self.engine.prepare_owner_layout_inputs(
            &mut self.doc, self.viewport_w, mode, native_hint)
            else { return false; };
        let changed = if mode != crate::layout::OwnerLayoutMode::GeometryOnly {
            #[cfg(test)]
            ready_font_continuation_tests::checkpoint(self, true);
            let started = crate::profile::is_enabled().then(std::time::Instant::now);
            let changed = self.engine.poll_ready_fonts_budgeted(32, RESOURCE_POLL_BUDGET);
            if let Some(started) = started {
                crate::profile::record(crate::profile::Phase::FontInstall, started.elapsed());
            }
            changed
        } else { false };
        if changed {
            self.note_installed_font_resources();
            self.pending_resource_relayout = true;
        }
        #[cfg(test)]
        if mode != crate::layout::OwnerLayoutMode::GeometryOnly {
            ready_font_continuation_tests::checkpoint(self, false);
        }
        let prepared = self.engine.sample_owner_layout_inputs(&mut self.doc, inputs, changed);
        let late_changed = if self.engine.has_font_result_receivers() {
            let started = crate::profile::is_enabled().then(std::time::Instant::now);
            let changed = self.engine.can_refresh_owner_font_context(&self.doc, &prepared)
                && self.engine.poll_ready_fonts_budgeted(32, RESOURCE_POLL_BUDGET);
            if let Some(started) = started {
                crate::profile::record(crate::profile::Phase::FontInstall, started.elapsed());
            }
            changed
        } else { false };
        if late_changed {
            self.note_installed_font_resources();
            self.pending_resource_relayout = true;
        }
        let cutoff = self.viewport_first_cutoff();
        self.engine.begin_progressive_pass(&self.doc.root, cutoff);
        self.engine.finish_owner_prepared_layout(&mut self.doc, prepared, late_changed);
        self.progressive_band = self.engine.end_progressive_pass(&mut self.doc.root).then_some(cutoff);
        changed || late_changed
    }

    pub(crate) fn set_viewport_first_layout(&mut self, enabled: bool) {
        self.viewport_first_layout = enabled;
        if !enabled { self.progressive_band = None; }
    }

    /// Document y below which block flow may wait for a later pass: 1.5
    /// viewports past the scroll position, growing four viewports per pass
    /// while content stays deferred. Zero lays out everything: a fragment
    /// target can be anywhere, and a scrolled page keeps its scroll anchor.
    fn viewport_first_cutoff(&self) -> f32 {
        if !self.viewport_first_layout || self.doc.fragment_target_id() != 0 { return 0.0; }
        let visible = self.doc.scroll_y + self.viewport_h * 1.5;
        match self.progressive_band {
            Some(band) => (band + self.viewport_h * 4.0).max(visible),
            None if self.doc.scroll_y <= self.viewport_h => visible,
            None => 0.0,
        }
    }

    fn note_profile_image_poll(&mut self, evidence: Option<crate::types::document_core::ImagePollEvidence>) {
        if !crate::profile::is_enabled() { return; }
        let Some(evidence) = evidence else { return; };
        let epoch = crate::profile::epoch();
        match self.geometry_image_poll_evidence.as_mut() {
            Some((previous, aggregate)) if *previous == epoch => aggregate.merge(evidence),
            _ => self.geometry_image_poll_evidence = Some((epoch, evidence)),
        }
    }

    fn take_profile_image_poll(&mut self, epoch: u64)
        -> Option<crate::types::document_core::ImagePollEvidence> {
        self.geometry_image_poll_evidence.take().filter(|(previous, _)| *previous == epoch)
            .map(|(_, evidence)| evidence)
    }

    fn record_geometry_image_admission(&mut self) {
        if !crate::profile::is_enabled() { return; }
        if let Some(evidence) = self.take_profile_image_poll(crate::profile::epoch()) {
            evidence.record(true);
        } else {
            crate::profile::record_count(crate::profile::Phase::GeometryAdmissionNoImageObservation, 1);
        }
        if self.pending_resource_relayout {
            crate::profile::record_count(crate::profile::Phase::GeometryAdmissionResourceRelayout, 1);
        }
    }

    fn clear_profile_image_poll(&mut self) {
        if crate::profile::is_enabled() { self.geometry_image_poll_evidence = None; }
    }

    // None means deferred, true means committed, false requests synchronous fallback.
    fn prepare_requested_geometry(&mut self) -> Option<bool> {
        use crate::layout::preparation::{GeometryPreparation, PreparationPoll, ResizePreparationStart};
        let running = self.geometry_preparation.as_ref().is_some_and(|job| job.running());
        if self.geometry_cleanup_blocks_restart(running) { return None; }
        if !self.poll_visible_geometry() { return None; }
        if let Some(job) = &mut self.geometry_preparation {
            let prepared_resize = job.is_prepared_resize();
            let mut result = job.poll(&mut self.doc, &mut self.engine, self.viewport_w, self.viewport_h);
            if result == PreparationPoll::Unsupported {
                result = job.finish_staged_synchronously(
                    &mut self.doc, &mut self.engine, self.viewport_w, self.viewport_h);
            }
            match result {
                PreparationPoll::Pending => {
                    self.needs_layout = false;
                    return None;
                }
                PreparationPoll::Applied => {
                    self.retire_geometry_preparation_with(GeometryRetirement::Applied);
                    self.refresh_queued_image_priorities();
                    return Some(true);
                }
                PreparationPoll::Unsupported => {
                    self.retire_geometry_preparation_with(GeometryRetirement::Unsupported);
                    return Some(false);
                }
                PreparationPoll::Stale => {
                    self.retire_geometry_preparation_with(GeometryRetirement::Stale);
                    if prepared_resize {
                        // The resize guard also authenticates effective CSS.
                        // Rejection may precede any public dirty notification.
                        self.doc.style_dirty = true;
                        self.needs_style = true;
                    }
                    self.needs_layout = true;
                    return None;
                }
            }
        }
        if self.resize_style_request {
            match GeometryPreparation::start_prepared_resize(
                &mut self.doc, &mut self.engine, self.viewport_w, self.viewport_h,
                self.resource_wake.clone(),
            ) {
                ResizePreparationStart::Ineligible => {
                    self.resize_style_request = false;
                    return Some(false);
                }
                ResizePreparationStart::Completed => {
                    self.resize_style_request = false;
                    self.needs_style = false;
                    return Some(true);
                }
                ResizePreparationStart::Pending(job) => {
                    self.resize_style_request = false;
                    self.needs_style = false;
                    self.needs_layout = false;
                    self.geometry_retirement_cause = None;
                    self.geometry_preparation = Some(job);
                    self.record_geometry_image_admission();
                    return None;
                }
            }
        }
        self.geometry_retirement_cause = None;
        self.geometry_preparation = if self.initial_geometry_epoch.is_some() {
            self.start_initial_geometry_preparation()
        } else {
            let start = if self.visible_geometry_consumer_enabled {
                GeometryPreparation::start_with_visible
            } else { GeometryPreparation::start };
            start(
                &self.doc, &self.engine, self.viewport_w, self.viewport_h,
                self.resource_wake.clone(),
            )
        };
        if self.geometry_preparation.is_some() {
            self.record_geometry_image_admission();
            self.needs_layout = false;
            None
        } else {
            if self.initial_geometry_epoch.is_some() {
                self.report_initial_geometry_rejection();
            }
            Some(false)
        }
    }

    #[cfg(test)]
    pub(crate) fn has_resource_wake(&self) -> bool {
        self.resource_wake.is_some()
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Content loading — the host just says "here's HTML" or "navigate to URL"
    // ═══════════════════════════════════════════════════════════════════════════

    /// Load HTML content. Parses, fetches external CSS, cascades, and lays out.
    /// This is the primary way to set content in browser mode.
    pub fn load_html(&mut self, html: &str) {
        self.load_html_with_base(html, "");
    }

    /// Load HTML with a base URL for resolving relative links and resources.
    pub fn load_html_with_base(&mut self, html: &str, base_url: &str) {
        self.load_markup_with_base(html, base_url, crate::MarkupKind::Html, None);
    }

    /// Load a standalone SVG document (`image/svg+xml`): its outermost
    /// `<svg>` is the document element (`crate::load_svg_reusing`).
    pub fn load_svg_with_base(&mut self, markup: &str, base_url: &str) {
        self.load_markup_with_base(markup, base_url, crate::MarkupKind::Svg, None);
    }

    pub(crate) fn load_svg_from_navigation(&mut self, markup: &str, committed: &str, opaque: bool) {
        let paint = reqwest::Url::parse(committed).ok().filter(|url|
            matches!(url.scheme(), "http" | "https") && url.host_str().is_some()
        ).and_then(|url| {
            static CLIENT: std::sync::OnceLock<Option<crate::svg::paint_fetch::SvgPaintClient>> =
                std::sync::OnceLock::new();
            let client = CLIENT.get_or_init(|| crate::svg::paint_fetch::SvgPaintClient::new(|builder| builder).ok())
                .as_ref()?.clone();
            let origin = if opaque { "null".into() } else { url.origin().ascii_serialization() };
            Some(crate::svg::paint_fetch::SvgPaintNavigation {
                client, origin, wake: self.resource_wake.clone(),
            })
        });
        self.load_markup_with_base(markup, committed, crate::MarkupKind::Svg, paint);
    }

    fn load_markup_with_base(
        &mut self, html: &str, base_url: &str, markup: crate::MarkupKind,
        paint: Option<crate::svg::paint_fetch::SvgPaintNavigation>,
    ) {
        if !self.doc.fire_window_event("beforeunload") {
            return;
        }
        self.doc.svg_trigger_projected_tree_event("unload");
        self.doc.fire_window_event("unload");
        self.clear_profile_image_poll();
        self.engine.reset_document_font_requests();
        self.retire_geometry_preparation_with(GeometryRetirement::Invalidated(
            crate::profile::Phase::GeometryRetireCauseNavigation));
        self.invalidate_initial_cascade_request();
        self.retire_initial_cascade_preparation();
        self.initial_body_cascade_pending = true;
        self.initial_geometry_epoch = None;
        let cache_dir = self.cache_dir.clone();
        self.pending_stylesheet_schedules.clear();
        let wake = self.resource_wake.clone();
        let scheduler: crate::ResourceStylesheetScheduler = std::sync::Arc::new(
            move |url, media, subscriber| {
                crate::loading::schedule_resource_stylesheet_with_wake(
                    url, media, cache_dir.as_deref(), subscriber, wake.clone(),
                )
            },
        );
        self.doc = crate::prepare_html_for_frame_with_resource_scheduler(
            html,
            base_url,
            self.viewport_w,
            self.viewport_h,
            self.engine.component_registry.clone(),
            Some(scheduler),
            markup,
            paint,
        );
        self.html_stream_complete = true;
        self.stylesheet_tx = None;
        mark_font_layout_dirty(&mut self.doc.root);
        self.last_animation_layout_values.clear();
        self.suspended_svg_scroll = None;
        self.visible_svg_animation_running = false;
        self.video_tx = None;
        self.video_rx = None;
        self.video_update_pending = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.video_urgent_update_pending =
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.scheduled_videos.clear();
        self.webm_playback.clear();
        self.first_paint_done = false;
        self.first_paint_notified = false;
        self.body_geometry_committed = false;
        self.native_progress = Default::default();
        self.needs_style = true;
        self.needs_layout = true;
        self.needs_paint = true;
        self.engine.invalidate_cascade();
        // HTML §7.9: `DOMContentLoaded` once the document is parsed, then
        // `load` once it and its resources are ready. Both fired nowhere
        // before, so `window.onload` — the single most-used handler on the
        // web — never ran.
        self.doc.fire_window_event("DOMContentLoaded");
        self.doc.fire_window_event("load");
    }

    /// Set the full body HTML content (keeps existing <head> stylesheets).
    /// Lighter than load_html for app-style content updates.
    pub fn set_body_html(&mut self, html: &str) {
        if let Some(body_id) = self.doc.query_selector("body") {
            self.doc.set_inner_html(body_id, html);
            self.mark_style_dirty();
        }
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Frame update — the core of the engine
    // ═══════════════════════════════════════════════════════════════════════════

    /// Run one frame of the engine update cycle.
    /// Returns `true` if the screen needs redrawing.
    ///
    /// Call this on every vsync (60fps), or after any event/mutation.
    /// It does the **minimum work needed**:
    /// - Nothing changed → returns false immediately (0ms).
    /// - Only hover changed → incremental cascade + layout on ~10 nodes.
    /// - DOM was mutated → cascade + layout on dirty subtrees.
    /// - Viewport resized → full cascade + layout.
    /// - Only scrolled → returns true (repaint only, no layout).
    pub fn update_frame(&mut self) -> bool {
        self.update_frame_detailed().changed
    }

    pub(crate) fn update_frame_detailed(&mut self) -> FrameUpdate {
        self.update_frame_detailed_with_scroll_priority(false)
    }

    pub(crate) fn update_frame_detailed_with_scroll_priority(
        &mut self,
        scroll_priority: bool,
    ) -> FrameUpdate {
        self.update_frame_detailed_inner(if scroll_priority {
            FrameUpdatePriority::Scroll
        } else { FrameUpdatePriority::Normal }, false, &mut || true)
    }

    pub(crate) fn update_frame_detailed_with_visible_input_priority(&mut self) -> FrameUpdate {
        self.update_frame_detailed_inner(FrameUpdatePriority::VisibleInput, false, &mut || true)
    }

    pub(crate) fn update_stream_canvas_styles(&mut self) -> FrameUpdate {
        self.update_frame_detailed_inner(FrameUpdatePriority::Normal, true, &mut || true)
    }

    pub(crate) fn update_frame_with_initial_launch_guard(
        &mut self, allow_start: &mut dyn FnMut() -> bool,
    ) -> FrameUpdate {
        self.update_frame_detailed_inner(FrameUpdatePriority::Normal, false, allow_start)
    }

    /// Sample buffered pixels only. Leave resources, style, geometry, scroll
    /// and every pending full-update flag to the normal frame path.
    pub(crate) fn update_committed_pixel_paint(&mut self) -> Vec<crate::renderer::CommittedPixelUpdate> {
        if !self.first_paint_done || self.geometry_font_commit_pending { return Vec::new(); }
        let mut before = Vec::new();
        let mut aliases = std::collections::HashMap::new();
        let participation = crate::types::RenderedResourceParticipation::collect(&self.doc.root);
        Document::walk_all(&self.doc.root, &mut |node| {
            if let Some(image) = &node.content_image
                && let Some(pixels) = &image.image_data
            {
                *aliases.entry(std::sync::Arc::as_ptr(pixels) as usize).or_insert(0usize) += 1;
                before.push((node.node_id, pixels.clone(), node.style.clone(),
                    node.layout.content_rect, node.layout.border_rect,
                    [image.image_width, image.image_height, image.image_data_width, image.image_data_height],
                    node.attributes.clone(), image.source.to_string(), true));
            }
            if let Some(pixels) = &node.image_data {
                *aliases.entry(std::sync::Arc::as_ptr(pixels) as usize).or_insert(0usize) += 1;
                if participation.contains(node, true)
                    && (node.is_image_element() || (node.tag == "video" && !node.external_video_overlay)) {
                    before.push((node.node_id, pixels.clone(), node.style.clone(),
                        node.layout.content_rect, node.layout.border_rect,
                        [node.image_width, node.image_height, node.image_data_width, node.image_data_height],
                        node.attributes.clone(), node.resolved_src.clone(), false));
                }
            }
        });
        let now = std::time::Instant::now();
        let images = self.doc.tick_animated_images_in_viewport_detailed(now, self.doc.scroll_y, self.viewport_h);
        let (_, videos) = self.tick_streamed_media(now);
        self.needs_paint |= images.changed_any || videos.iter().any(|id|
            self.media_visible_in_band(*id, retained_paint_band(&self.doc, self.viewport_h)));
        before.into_iter().filter_map(|(id, old, style, content, border, sizes, attrs, source, content_image)| {
            let node = self.doc.find_webcore(id)?;
            let (new, current_sizes, current_source) = if content_image {
                let image = node.content_image.as_ref()?;
                (image.image_data.as_ref()?, [image.image_width, image.image_height,
                    image.image_data_width, image.image_data_height], image.source.as_ref())
            } else {
                if node.content_image.is_some() { return None; }
                (node.image_data.as_ref()?, [node.image_width, node.image_height,
                    node.image_data_width, node.image_data_height], node.resolved_src.as_str())
            };
            if std::sync::Arc::ptr_eq(&old, new)
                || aliases.get(&(std::sync::Arc::as_ptr(&old) as usize)) != Some(&1)
                || !std::sync::Arc::ptr_eq(&style, &node.style)
                || content != node.layout.content_rect || border != node.layout.border_rect
                || sizes != current_sizes
                || attrs != node.attributes || source != current_source
            { return None; }
            Some(crate::renderer::CommittedPixelUpdate {
                old, new: new.clone(), width: sizes[2], height: sizes[3],
            })
        }).collect()
    }

    fn update_frame_detailed_inner(
        &mut self,
        priority: FrameUpdatePriority,
        canvas_only: bool,
        allow_initial_start: &mut dyn FnMut() -> bool,
    ) -> FrameUpdate {
        let _profile_frame = crate::profile::span(crate::profile::Phase::FrameUpdate);
        if self.doc.style_dirty { self.native_progress.invalidate(); }
        // Deferred block flow continues on the next pass until none remains.
        if self.progressive_band.is_some() {
            if self.doc.has_dirty_layout() { self.needs_layout = true; } else { self.progressive_band = None; }
        }
        if !canvas_only && self.needs_initial_body_cascade() {
            self.needs_style = true;
            self.needs_layout = true;
        }
        // Collect a completed attempt before new resources can retire it.
        // Applied/stale/unsupported attempts all retire in this turn. Before
        // first paint, ready CSS still supersedes an obsolete geometry result;
        // do not publish that result just to replace it on the next turn.
        let collect_completed_geometry = priority == FrameUpdatePriority::Normal
            && !canvas_only && self.can_stage_geometry_request()
            && !self.geometry_preparation_retired
            && self.geometry_preparation.as_ref().is_some_and(|job| !job.running());
        let admits_resources = priority.admits_resources() && !collect_completed_geometry;
        let admits_stylesheets = priority.admits_resources()
            && (!collect_completed_geometry || !self.first_paint_done);
        let samples_optional_animations = priority.samples_optional_animations() && !collect_completed_geometry;
        let scroll_priority = priority == FrameUpdatePriority::Scroll;
        let scroll_update = if samples_optional_animations {
            self.doc.tick_smooth_scrolls(std::time::Instant::now())
        } else { Default::default() };
        // HTML §8.1.7.3: queued tasks run before the rendering steps.
        self.doc.run_queued_tasks();
        let mut horizontal_input_scrolls: Vec<_> = self.doc.pending_horizontal_input_scrolls().collect();
        let dispatched_scroll_events = self.doc.run_scroll_steps();
        horizontal_input_scrolls.extend(self.doc.pending_horizontal_input_scrolls());
        // Scrolling, focus and caret moves re-check content-visibility:auto
        // relevance; toggled boxes are dirty and lay out in this update.
        if self.doc.refresh_content_visibility_relevance() {
            self.needs_layout = true;
        }
        if dispatched_scroll_events != 0 || scroll_update.viewport_changed || scroll_update.element_changed {
            self.image_priority_epoch = None;
        }
        self.refresh_queued_image_priorities();
        let mut update = FrameUpdate {
            scroll: scroll_update,
            horizontal_input_scrolls,
            ..Default::default()
        };
        self.needs_paint |= !update.horizontal_input_scrolls.is_empty();
        if scroll_update.viewport_changed || scroll_update.element_changed {
            self.needs_paint = true;
            update.paint_only_display_list_rebuild = scroll_update.element_changed;
        }
        let mut paint_reason_recorded = false;
        let color_scheme_preference = crate::css::color_scheme_preference();
        if self.last_color_scheme_preference != color_scheme_preference
            || self.last_forced_colors != crate::css::forced_colors()
        {
            self.last_color_scheme_preference = color_scheme_preference;
            self.last_forced_colors = crate::css::forced_colors();
            self.doc
                .reevaluate_stylesheet_media(self.viewport_w, self.viewport_h);
            self.mark_style_dirty();
            self.engine.invalidate_cascade();
        }
        // HTML "update the rendering": evaluate media queries and report changes.
        if !self.doc.media_query_lists.is_empty() { self.doc.report_media_query_changes(); }
        let trace_frame = std::env::var_os("WEBCORE_TRACE_IDLE").is_some();
        let style_dirty_before_resource_poll = self.doc.style_dirty;
        let profile_resources = crate::profile::is_enabled();
        let resource_poll_start = (profile_resources || trace_frame).then(std::time::Instant::now);
        // 1. Poll for async stylesheets/images/fonts
        let now = std::time::Instant::now();
        #[cfg(test)]
        let now = inset_animation_work_tests::now().unwrap_or(now);
        self.sync_webm_playback_controls();
        let mut resource_requested_relayout = false;
        if admits_stylesheets {
            let stylesheet_changed = self.poll_streamed_stylesheets();
            if stylesheet_changed {
                resource_requested_relayout = true;
            }
        }
        if admits_resources {
            let image_poll_start = profile_resources.then(std::time::Instant::now);
            // Do not let a stream of intrinsic-size results starve a private
            // geometry or settled-resize job, requested or running: either
            // authenticates the live document, so an install would refuse or
            // stale it. Decoding continues
            // through the bounded queue; stylesheets above still publish
            // immediately. Collect the job, then consume all ready image
            // results as the next resource batch.
            let image_poll = if (!self.geometry_preparation_retired
                && self.geometry_preparation.is_some())
                || self.settled_resize_request
                || self.settled_resize_preparation.as_ref().is_some_and(|job| !job.retired())
            {
                crate::types::PendingImagePoll::default()
            } else {
                let (poll, evidence) = self.doc.poll_pending_images_budgeted_with_evidence(64, RESOURCE_POLL_BUDGET);
                self.note_profile_image_poll(evidence);
                poll
            };
            if self.doc.pending_images.is_none()
                && self.doc.images_in_flight.load(std::sync::atomic::Ordering::SeqCst) == 0
            {
                self.queued_image_tasks.clear();
            }
            if let Some(started) = image_poll_start {
                crate::profile::record(crate::profile::Phase::ImagePoll, started.elapsed());
            }
            if image_poll.loaded_any {
                self.prune_queued_image_tasks();
                if image_poll.needs_relayout {
                    // Intrinsic dimensions invalidate a running snapshot now,
                    // not only when its expensive geometry result is polled.
                    self.retire_geometry_preparation_with(GeometryRetirement::Invalidated(
                        crate::profile::Phase::GeometryRetireCauseIntrinsicImage));
                    resource_requested_relayout = true;
                } else {
                    update
                        .resource_paint_rects
                        .extend(image_poll.paint_rects.iter().copied());
                    // Display-list image commands capture the decoded buffer at
                    // build time. A fixed-size image that arrives inside the
                    // retained paint band needs fresh paint commands so the
                    // command points at the loaded pixels. Keep this as a
                    // paint-only clipped rebuild; a full display-list rebuild
                    // on every arriving image makes the UI thread freeze while
                    // pages are still loading.
                    if image_poll.paint_rects.iter().any(|rect| {
                        rect_intersects(*rect, retained_paint_band(&self.doc, self.viewport_h))
                    }) {
                        self.needs_paint = true;
                        paint_reason_recorded = true;
                        crate::profile::record(
                            crate::profile::Phase::FramePaintResource,
                            std::time::Duration::ZERO,
                        );
                        update.paint_only_display_list_rebuild = true;
                        update.paint_rects.extend(image_poll.paint_rects);
                    }
                }
            }
            let (_, media_relayout) = self.poll_media_updates(
                &mut update, 32, std::time::Duration::ZERO,
            );
            if media_relayout {
                self.retire_geometry_preparation_with(GeometryRetirement::Invalidated(
                    crate::profile::Phase::GeometryRetireCauseMedia));
            }
            resource_requested_relayout |= media_relayout;
            let font_demand_start = profile_resources.then(std::time::Instant::now);
            self.engine.prioritize_visible_font_tasks(&self.doc);
            if let Some(started) = font_demand_start {
                crate::profile::record(crate::profile::Phase::FontDemand, started.elapsed());
            }
            let font_batch_due = self.needs_style
                || self.needs_layout
                || self.doc.style_dirty
                || self.doc.hover_changed
                || self.last_resource_relayout.is_none_or(|last| {
                    now.saturating_duration_since(last) >= std::time::Duration::from_millis(32)
                });
            let font_install_start = profile_resources.then(std::time::Instant::now);
            let fonts_changed = font_batch_due
                && self
                    .engine
                    .poll_pending_fonts_budgeted(32, RESOURCE_POLL_BUDGET);
            if let Some(started) = font_install_start {
                crate::profile::record(crate::profile::Phase::FontInstall, started.elapsed());
            }
            if fonts_changed {
                self.note_installed_font_resources();
                resource_requested_relayout = true;
                // The renderer shares this font database. Commit geometry in
                // this update before animation/scroll paint can combine a new
                // face with old display-list origins or cleared inline runs.
            }
        }
        if resource_requested_relayout {
            self.pending_resource_relayout = true;
        }
        let resource_poll_elapsed = resource_poll_start.map(|started| started.elapsed());
        let resource_poll_ms = resource_poll_elapsed.map_or(0, |elapsed| elapsed.as_millis());
        if profile_resources && let Some(elapsed) = resource_poll_elapsed {
            crate::profile::record(crate::profile::Phase::ResourcePoll, elapsed);
        }
        let mut resource_batch_committed = false;
        if self.pending_resource_relayout && admits_stylesheets {
            let pending_resources = self.doc.pending_images.is_some()
                || self.doc.pending_stylesheets.is_some()
                || self.engine.has_pending_fonts();
            let elapsed = self
                .last_resource_relayout
                .map(|last| now.saturating_duration_since(last))
                .unwrap_or(std::time::Duration::from_millis(100));
            if canvas_only || !pending_resources || elapsed >= std::time::Duration::from_millis(32)
                || (!self.first_paint_done && self.pending_resource_restyle)
            {
                resource_batch_committed = true;
                if self.pending_resource_targeted_restyle {
                    self.doc.native_state_dirty = true;
                    self.doc.native_state_geometry_reusable = false;
                }
                self.needs_style |= self.pending_resource_restyle;
                self.needs_layout = true;
                let staged_geometry = self.can_stage_geometry_request();
                if !staged_geometry {
                    self.needs_paint = true;
                    paint_reason_recorded = true;
                    update.rebuild_display_list = true;
                    crate::profile::record(
                        crate::profile::Phase::FramePaintResource,
                        std::time::Duration::ZERO,
                    );
                    self.pending_resource_relayout = false;
                    self.pending_resource_restyle = false;
                    self.pending_resource_targeted_restyle = false;
                    self.last_resource_relayout = Some(now);
                }
            }
        }
        // Anchored boxes follow their anchor's scroll containers (§2.5).
        if !canvas_only && !self.doc.anchor_scroll_deps.is_empty() && crate::css::anchor::any_live() {
            for query in crate::layout::anchor_position::stale_scroll_queries(&self.doc, &self.doc.anchor_scroll_deps) {
                crate::dom::propagate_dirty_to_root(&mut self.doc.root, query);
            }
        }
        let dirty_layout_before = self.doc.has_dirty_layout();
        if self.doc.style_dirty {
            self.needs_style = true;
            self.needs_layout = true;
            if self.settled_resize_preparation.is_none() {
                self.needs_paint = true;
                paint_reason_recorded = true;
                crate::profile::record(
                    crate::profile::Phase::FramePaintResource,
                    std::time::Duration::ZERO,
                );
            }
        } else if dirty_layout_before && !self.pending_resource_relayout
            && (self.geometry_preparation.is_none() || self.geometry_preparation_retired)
        {
            // Resource installation can mark intrinsic image/font geometry dirty.
            // Keep those flags until the batch commits instead of bypassing its
            // deadline. Explicit layout/style requests below still run promptly.
            self.needs_layout = true;
            if self.settled_resize_preparation.is_none() && !self.can_stage_geometry_request() {
                self.needs_paint = true;
                paint_reason_recorded = true;
                crate::profile::record(
                    crate::profile::Phase::FramePaintResource,
                    std::time::Duration::ZERO,
                );
            }
        }

        if admits_resources {
            let (image_tick, pixel_updates, complete) = self.doc.tick_animated_images_with_pixels(
                now,
                self.doc.scroll_y,
                self.viewport_h,
                true,
            );
            update.pixel_updates.extend(pixel_updates);
            update.pixel_paint_rects = image_tick.paint_rects.clone();
            update.pixel_updates_complete = complete;
            if image_tick.changed_any {
                self.needs_paint = true;
                paint_reason_recorded = true;
                crate::profile::record(
                    crate::profile::Phase::FramePaintAnimatedImage,
                    std::time::Duration::ZERO,
                );
                if image_tick.paint_rects.is_empty() && update.pixel_updates.is_empty() {
                    update.rebuild_display_list = true;
                } else {
                    update.paint_only_display_list_rebuild = true;
                    update.paint_rects.extend(image_tick.paint_rects);
                }
            }
        }

        // 2. Check if hover changed (set by process_mouse_event)
        let independent_paint_before_hover = self.needs_paint;
        let independent_layout_before_hover = self.needs_style || self.needs_layout;
        let rebuild_before_hover = update.rebuild_display_list;
        // A no-op hover cannot discover new resources. Capture independent
        // work before the interaction/layout paths consume their dirty flags.
        let hover_discovery_unchanged = priority == FrameUpdatePriority::VisibleInput
            && self.doc.hover_changed
            && !self.doc.style_dirty && !self.doc.native_state_dirty
            && !dirty_layout_before && !style_dirty_before_resource_poll
            && !self.needs_style && !self.needs_layout
            && !independent_paint_before_hover && !rebuild_before_hover && !paint_reason_recorded
            && !self.pending_density_reselection
            && !self.pending_resource_relayout && !self.pending_resource_restyle
            && !self.pending_resource_targeted_restyle && !resource_requested_relayout
            && !resource_batch_committed && !self.geometry_font_commit_pending
            && !self.engine.has_pending_fonts()
            && self.doc.pending_images.is_none() && self.doc.pending_stylesheets.is_none()
            && self.pending_stylesheet_schedules.is_empty()
            && !self.doc.needs_animation_frame && self.doc.animation_overrides.is_empty()
            && !self.visible_svg_animation_running && self.suspended_svg_scroll.is_none()
            && !self.video_update_pending.load(std::sync::atomic::Ordering::Acquire)
            && !self.video_urgent_update_pending.load(std::sync::atomic::Ordering::Acquire);
        if self.doc.hover_changed || self.doc.native_state_dirty {
            self.needs_style = true;
            self.needs_layout = true;
            if self.settled_resize_preparation.as_ref().is_none_or(|job| job.input_update_pending()) {
                self.needs_paint = true;
                update.rebuild_display_list = true;
            }
        }

        if self
            .suspended_svg_scroll
            .is_some_and(|(x, y)| x != self.doc.scroll_x || y != self.doc.scroll_y)
        {
            self.doc.needs_animation_frame = true;
        }

        if !self.doc.timeline_scrolls.is_empty() && crate::types::timeline_scrolls_changed(&self.doc) {
            self.doc.needs_animation_frame = true;
        }

        // 3. Check for running animations
        let mut animation_needs_layout = false;
        if self.doc.needs_animation_frame && samples_optional_animations {
            let had_image_priority_transforms = self.image_priority_transform_samples_present();
            let previous_rects = {
                let _profile = crate::profile::span(crate::profile::Phase::FrameAnimationBounds);
                crate::renderer::animation_override_rects_for_document(
                &self.doc,
                &self.doc.animation_overrides,
                self.viewport_w,
                self.viewport_h,
                )
            };
            let sample = {
                let _profile = crate::profile::span(crate::profile::Phase::FrameCssAnimationSample);
                self.doc.tick_animations_with_changed_owners(now)
            };
            let overrides_changed = sample.changed;
            self.refresh_image_priorities_after_transform_sample(overrides_changed, had_image_priority_transforms);
            let damage = crate::renderer::sampled_animation_paint_damage(
                &self.doc, previous_rects, &sample, self.viewport_w, self.viewport_h);
            update.animation_paint_damage = Some(damage);
            let css_animations_running = self.doc.needs_animation_frame;
            let paint_band = retained_paint_band(&self.doc, self.viewport_h);
            let (svg_animations_running, visible_svg_animations_running, svg_damage) =
                {
                    let _profile = crate::profile::span(crate::profile::Phase::FrameSvgAnimationSample);
                    crate::svg::animation::tick_svg_document_animations_in_band(
                    &mut self.doc,
                    now,
                    Some(paint_band),
                    )
                };
            self.suspended_svg_scroll = (svg_animations_running && !visible_svg_animations_running)
                .then_some((self.doc.scroll_x, self.doc.scroll_y));
            self.visible_svg_animation_running = visible_svg_animations_running;
            let svg_changed = !svg_damage.is_empty();
            if svg_changed {
                update.paint_rects.extend(svg_damage);
                paint_reason_recorded = true;
                crate::profile::record(
                    crate::profile::Phase::FramePaintSvgAnimation,
                    std::time::Duration::ZERO,
                );
            }
            let (media_running, presented_video_ids, video_pixels, video_pixels_complete) = if scroll_priority {
                let (running, presented) = self.tick_streamed_media(now);
                (running, presented, Vec::new(), false)
            } else {
                self.tick_streamed_media_with_pixels(now)
            };
            let video_damage: Vec<_> = presented_video_ids
                .into_iter()
                .filter(|id| {
                    !self
                        .doc
                        .find_webcore(*id)
                        .is_some_and(|node| node.external_video_overlay)
                })
                .filter_map(|id| video_paint_rect(&self.doc, id, self.viewport_h))
                .collect();
            update.pixel_updates_complete &= video_pixels_complete;
            if !video_pixels.is_empty() {
                // Offscreen publications refresh captured payloads without
                // asking the consumer to paint the visible viewport.
                update.paint_only_display_list_rebuild = true;
                update.pixel_updates.extend(video_pixels);
            }
            update.pixel_paint_rects.extend(video_damage.iter().copied());
            update.paint_rects.extend(video_damage.iter().copied());
            if !video_damage.is_empty() {
                paint_reason_recorded = true;
                crate::profile::record(
                    crate::profile::Phase::FramePaintVideo,
                    std::time::Duration::ZERO,
                );
            }
            if visible_svg_animations_running {
                self.doc.needs_animation_frame = true;
            }
            let layout_values = crate::types::animation_runtime::layout_animation_values(
                &self.doc.animation_overrides,
                &self.doc,
            );
            animation_needs_layout = layout_values != self.last_animation_layout_values;
            self.last_animation_layout_values = layout_values;
            if animation_needs_layout {
                self.needs_style = true;
                self.needs_layout = true;
                self.needs_paint = true;
                update.rebuild_display_list = true;
                paint_reason_recorded = true;
                crate::profile::record(
                    crate::profile::Phase::FramePaintCssAnimation,
                    std::time::Duration::ZERO,
                );
            } else if overrides_changed
                || svg_changed
                || !video_damage.is_empty()
            {
                self.needs_paint = true;
                if overrides_changed {
                    paint_reason_recorded = true;
                    crate::profile::record(
                        crate::profile::Phase::FramePaintCssAnimation,
                        std::time::Duration::ZERO,
                    );
                }
                if svg_changed
                    || !video_damage.is_empty()
                    || overrides_changed
                {
                    update.paint_only_display_list_rebuild = true;
                }
            }
            self.doc.needs_animation_frame = css_animations_running
                || visible_svg_animations_running
                || media_running
                || !self.doc.smooth_scrolls.is_empty();
        }

        // 4. Style + Layout (batched — all mutations since last frame processed at once)
        self.cleanup_initial_cascade_preparation();
        let canvas_prepared = canvas_only && self.initial_cascade_preparation_enabled
            && !self.first_paint_done && {
                if !self.needs_style && !self.doc.style_dirty && !self.pending_resource_restyle {
                    true
                } else if let Some(canvas) = crate::css::cascade::prepare_canvas_root(
                    &mut self.doc, self.viewport_w, self.viewport_h)
                {
                    update.canvas_color = Some(crate::renderer::Renderer::canvas_background_color(&canvas)
                        .unwrap_or(crate::types::Color::TRANSPARENT));
                    true
                } else { false }
            };
        if canvas_prepared {
            // No body geometry exists to update yet. First-body admission will
            // request the full cascade and consume all installed resource inputs.
            self.needs_style = false;
            self.needs_layout = false;
            self.needs_paint = false;
            // There is no published body geometry to pair with a font commit.
            // The first body snapshot captures the current font environment.
            self.geometry_font_commit_pending = false;
            self.doc.style_dirty = false;
            self.pending_resource_relayout = false;
            self.pending_resource_restyle = false;
            self.pending_resource_targeted_restyle = false;
            update.rebuild_display_list = false;
            return update;
        }
        // This transaction publishes neither styles nor geometry until both are ready.
        let settled_resize_prepared = if self.settled_resize_request
            || self.settled_resize_preparation.is_some()
        {
            if animation_needs_layout { self.retire_settled_resize(); }
            if !priority.processes_style_layout() || canvas_only {
                self.yield_settled_resize_paint(&mut update);
                return update;
            }
            match self.prepare_settled_resize() {
                None => {
                    self.yield_settled_resize_paint(&mut update);
                    return update;
                }
                Some(applied) => applied,
            }
        } else { false };
        let running = self.geometry_preparation.as_ref().is_some_and(|job| job.running());
        let geometry_cleanup_pending = self.geometry_cleanup_blocks_restart(running);
        let stage_initial = !canvas_only && !animation_needs_layout
            && self.can_stage_initial_cascade();
        if !stage_initial && self.initial_cascade_preparation.is_some()
            && !self.initial_cascade_preparation_retired
        {
            self.count_initial_cascade_retirement(crate::profile::Phase::CascadePrepareRetireAdmission);
            self.invalidate_initial_cascade_request();
            self.retire_initial_cascade_preparation();
        }
        if self.doc.style_dirty || self.doc.hover_changed || self.doc.native_state_dirty
            || self.pending_resource_relayout || self.pending_resource_restyle
            || self.pending_resource_targeted_restyle || self.geometry_font_commit_pending
            || animation_needs_layout
        { self.resize_style_request = false; }
        let geometry_only = self.can_stage_geometry_request() && !animation_needs_layout;
        if !geometry_only && self.geometry_preparation.is_some()
            && !self.geometry_preparation_retired
        {
            self.retire_geometry_preparation();
            self.needs_layout = true;
        }
        let stage_initial = !canvas_only && !animation_needs_layout
            && self.can_stage_initial_cascade();
        // A late initial stylesheet retires private geometry. Keep the owner
        // responsive until cancellation finishes instead of duplicating layout.
        let geometry_cleanup_pending = geometry_cleanup_pending
            || (self.geometry_preparation_retired
                && self.geometry_preparation.as_ref().is_some_and(|job| job.running()));
        if geometry_cleanup_pending && priority == FrameUpdatePriority::Normal && !canvas_only
            && self.geometry_preparation_enabled && self.initial_cascade_preparation_enabled
            && self.initial_body_cascade_pending && !self.body_geometry_committed
            && !self.doc.hover_changed && !self.doc.native_state_dirty
            && self.doc.hovered_box == 0 && self.doc.focused_box == 0 && self.doc.active_box == 0
        {
            crate::profile::record_count(crate::profile::Phase::GeometryPrepareRetiredYield, 1);
            return update;
        }
        if priority.processes_style_layout() && (self.needs_style || self.needs_layout
            || (self.initial_cascade_preparation.is_some()
                && !self.initial_cascade_preparation_retired)
            || (self.geometry_preparation.is_some() && !self.geometry_preparation_retired))
        {
            let cascade_prepared = if stage_initial {
                match self.prepare_initial_cascade_guarded(allow_initial_start) {
                    Some(prepared) => prepared,
                    None => {
                        update.rebuild_display_list = false;
                        return update;
                    }
                }
            } else {
                false
            };
            self.engine.reset_layout_call_count();
            let geometry_prepared = if settled_resize_prepared {
                Some(true)
            } else if geometry_only {
                self.prepare_requested_geometry()
            } else {
                Some(false)
            };
            if let Some(geometry_prepared) = geometry_prepared {
                // The snapshot proves changes during cascade, not DOM/resource
                // mutations preceding capture. Independent global dirtiness must
                // retain its canonical record, even if native styles also change.
                // NativeStateChange::FullCascade shares style_dirty with arbitrary
                // DOM/CSSOM writes: it supplies no native-only provenance here.
                let hover_paint_clean = self.doc.hover_changed
                    && !self.doc.native_state_dirty && !dirty_layout_before
                    && !style_dirty_before_resource_poll && !independent_layout_before_hover
                    && !independent_paint_before_hover && !rebuild_before_hover && !paint_reason_recorded
                    && !self.pending_resource_restyle && !self.pending_resource_targeted_restyle
                    && !self.pending_density_reselection && !self.geometry_font_commit_pending
                    && !self.engine.has_pending_fonts() && !geometry_prepared
                    && self.doc.animation_overrides.is_empty()
                    && !self.doc.needs_animation_frame && !self.visible_svg_animation_running
                    && self.suspended_svg_scroll.is_none()
                    && !self.video_update_pending.load(std::sync::atomic::Ordering::Acquire)
                    && !self.video_urgent_update_pending.load(std::sync::atomic::Ordering::Acquire)
                    && !self.doc.style_dirty && !self.pending_resource_relayout
                    && !resource_batch_committed && !resource_requested_relayout
                    && !animation_needs_layout;
                let hover_native_paint = hover_paint_clean && hover_native_control_paint_candidate(&self.doc);
                let ordinary_owner = (hover_paint_clean && !hover_native_paint)
                    .then(|| ordinary_hover_paint_candidate(&self.doc)).flatten();
                let native_paint = ((self.doc.native_state_dirty || hover_native_paint || ordinary_owner.is_some())
                    && !self.doc.style_dirty
                    && !self.pending_resource_relayout
                    && !resource_batch_committed
                    && !resource_requested_relayout
                    && !animation_needs_layout)
                    .then(|| NativeStatePaintSnapshot::capture(&self.doc.root))
                    .flatten();
                let hover_before = (hover_native_paint || ordinary_owner.is_some()).then_some((
                    self.doc.layout_generation, self.doc.prev_hovered_box, self.doc.hovered_box,
                    self.doc.active_box, (self.doc.scroll_x, self.doc.scroll_y),
                ));
                // A DOM/viewport/interaction layout also consumes already-installed
                // resources. Fold their restyle into this pass and retire the batch,
                // rather than scheduling a second pass at its original deadline.
                let mut consumes_resource_batch =
                    self.pending_resource_relayout || resource_batch_committed;
                if self.pending_resource_targeted_restyle {
                    self.doc.native_state_dirty = true;
                    self.doc.native_state_geometry_reusable = false;
                }
                self.needs_style |= self.pending_resource_restyle;
                update.rebuild_display_list = true;
                let t0 = std::time::Instant::now();
                let style_requested = self.needs_style;
                if cascade_prepared {
                    update.canvas_color = Some(crate::renderer::Renderer::canvas_background_color(&self.doc.root)
                        .unwrap_or(crate::types::Color::TRANSPARENT));
                    // CSS-discovered resources can decode while geometry is prepared.
                    // Reselect sources before the worker captures its input snapshot.
                    self.schedule_unscheduled_document_images();
                    let initial_job = if self.geometry_preparation_enabled && self.geometry_preparation.is_none() {
                        let _prepare = crate::profile::span(crate::profile::Phase::InitialGeometryPrepare);
                        let job = self.start_initial_geometry_preparation();
                        if job.is_none() {
                            self.report_initial_geometry_rejection();
                        }
                        job
                    } else {
                        None
                    };
                    if let Some(job) = initial_job {
                        self.record_geometry_image_admission();
                        self.geometry_retirement_cause = None;
                        // The shared font database changed; paint waits for this job's geometry.
                        self.geometry_font_commit_pending |= job.installed_fonts();
                        self.geometry_preparation = Some(job);
                        self.initial_geometry_epoch = Some(self.initial_cascade_epoch);
                        self.needs_style = false;
                        self.needs_layout = false;
                        if consumes_resource_batch {
                            self.pending_resource_relayout = false;
                            self.pending_resource_restyle = false;
                            self.pending_resource_targeted_restyle = false;
                        }
                        if consumes_resource_batch || resource_requested_relayout {
                            self.last_resource_relayout = Some(std::time::Instant::now());
                        }
                        update.rebuild_display_list = false;
                        return update;
                    }
                    if self.finish_owner_geometry_with_ready_fonts(crate::layout::OwnerLayoutMode::FullCascade, None) {
                        resource_requested_relayout = true;
                        consumes_resource_batch = true;
                    }
                } else if geometry_prepared {
                    self.engine.last_layout_was_hover_noop = false;
                    self.engine.prioritize_visible_font_tasks(&self.doc);
                } else {
                    let mode = if std::mem::take(&mut self.settled_cascade_committed) {
                        crate::layout::OwnerLayoutMode::FullCascade
                    } else if self.needs_style { crate::layout::OwnerLayoutMode::Styles }
                        else { crate::layout::OwnerLayoutMode::GeometryOnly };
                    if self.finish_owner_geometry_with_ready_fonts(mode,
                        native_paint.as_ref().and_then(NativeStatePaintSnapshot::layout_hint)) {
                        resource_requested_relayout = true;
                        consumes_resource_batch = true;
                    }
                }
                // The synchronous owner and committed worker paths publish the
                // same canvas state as initial cascade preparation. A streaming
                // consumer must not retain an unknown/old canvas after styles commit.
                if update.canvas_color.is_none() && (style_requested || geometry_prepared) {
                    update.canvas_color = Some(crate::renderer::Renderer::canvas_background_color(&self.doc.root)
                        .unwrap_or(crate::types::Color::TRANSPARENT));
                }
                if self.engine.last_layout_was_hover_noop {
                    update.hover_paint_unchanged = true;
                    update.rebuild_display_list = rebuild_before_hover || paint_reason_recorded;
                    self.needs_paint = independent_paint_before_hover || paint_reason_recorded;
                }
                if self.engine.layout_call_count() == 0 && !self.engine.last_layout_was_hover_noop {
                    if let Some(owner) = ordinary_owner {
                        if let Some(before_styles) = native_paint.and_then(|snapshot|
                            snapshot.ordinary_owner_styles(&self.doc, owner))
                            && let Some((before_generation, previous_hover, hover, active, scroll)) = hover_before {
                            update.ordinary_hover_paint_delta = Some(OrdinaryHoverPaintDelta {
                                owner: &self.doc as *const Document as usize,
                                before_generation, generation: self.doc.layout_generation,
                                previous_hover, hover, active, scroll, node_id: owner, before_styles,
                            });
                            update.rebuild_display_list = false;
                        }
                    } else if let Some(changes) = native_paint.and_then(|snapshot|
                        snapshot.control_changes_with_hover(&self.doc,
                            hover_before.map(|(_, old, new, _, _)| [old, new]))) {
                    if let Some((before_generation, previous_hover, hover, active, scroll)) = hover_before {
                        update.native_control_hover_delta = Some(NativeControlHoverDelta {
                            owner: &self.doc as *const Document as usize,
                            before_generation, generation: self.doc.layout_generation,
                            previous_hover, hover, active, scroll, changes,
                        });
                    } else {
                        update.native_control_state_paints = Some(changes);
                    }
                    update.rebuild_display_list = false;
                    }
                }
                if !(hover_discovery_unchanged && self.engine.last_layout_was_hover_noop) {
                    self.schedule_unscheduled_document_resources();
                    self.pending_density_reselection = false;
                }
                self.refresh_queued_image_priorities();
                self.needs_style = false;
                self.needs_layout = false;
                self.geometry_font_commit_pending = false;
                self.resize_style_request = false;
                if !canvas_only {
                    self.initial_body_cascade_pending = false;
                    self.initial_geometry_epoch = None;
                    self.body_geometry_committed = true;
                }
                if consumes_resource_batch {
                    self.clear_profile_image_poll();
                    self.pending_resource_relayout = false;
                    self.pending_resource_restyle = false;
                    self.pending_resource_targeted_restyle = false;
                }
                if consumes_resource_batch || resource_requested_relayout {
                    self.last_resource_relayout = Some(std::time::Instant::now());
                }
                if !update.hover_paint_unchanged {
                    self.needs_paint = true;
                }
                if self.suspended_svg_scroll.is_some() {
                    self.doc.needs_animation_frame = true;
                }
                if trace_frame {
                    eprintln!(
                        "[webcore frame] layout={}ms resource_poll={}ms style={} dirty_style={} dirty_layout={} resource={} animation_layout={} dirty_after={}",
                        t0.elapsed().as_millis(),
                        resource_poll_ms,
                        style_requested,
                        style_dirty_before_resource_poll,
                        dirty_layout_before,
                        resource_requested_relayout,
                        animation_needs_layout,
                        self.doc.has_dirty_layout(),
                    );
                }

                // Notify host of layout completion
                let duration_ms = t0.elapsed().as_secs_f32() * 1000.0;
                self.callbacks.on_layout_complete(duration_ms);

                // Check if scroll height changed — notify host for scrollbar update
                let sh = crate::types::Document::scroll_height(&self.doc.root);
                if (sh - self.last_scroll_height).abs() > 1.0 {
                    self.last_scroll_height = sh;
                    self.callbacks.on_scroll_height_changed(sh);
                }

                // First paint callback
                if (!canvas_only || !self.initial_cascade_preparation_enabled)
                    && !self.first_paint_done
                {
                    self.first_paint_done = true;
                    self.notify_first_paint();
                }
            }
        }

        if self.pending_density_reselection {
            self.schedule_unscheduled_document_images();
            self.pending_density_reselection = false;
        }

        if !canvas_only && self.body_geometry_committed
            && !self.needs_style && !self.needs_layout && !self.doc.style_dirty
            && !self.initial_cascade_preparation_pending()
        {
            update.native_progress = self.sample_native_progress_at(now);
            self.needs_paint |= !update.native_progress.damage.is_empty();
        }

        // 5. Paint flag
        update.visible_geometry_ready = std::mem::take(&mut self.visible_geometry_ready_pending)
            && self.visible_geometry_consumer_enabled;
        if self.needs_paint {
            if !paint_reason_recorded {
                crate::profile::record(
                    crate::profile::Phase::FramePaintOther,
                    std::time::Duration::ZERO,
                );
            }
            self.needs_paint = false;
            update.changed = true;
            return update;
        }

        update
    }

    fn needs_initial_body_cascade(&self) -> bool {
        self.initial_cascade_preparation_enabled && self.initial_body_cascade_pending
            && self.initial_geometry_epoch.is_none()
            && self.initial_cascade_preparation.is_none() && self.geometry_preparation.is_none()
            && !self.initial_stylesheet_pending() && streamed_tree_can_paint(&self.doc.root)
    }

    /// Check if the engine needs a repaint without consuming the flag.
    pub fn needs_render(&self) -> bool {
        self.readiness().needs_render()
    }

    pub(crate) fn readiness(&self) -> FrameReadiness<'_> {
        FrameReadiness { frame: self, animated_images: std::cell::Cell::new(None) }
    }

    fn needs_render_with_images(&self, animated_images: impl Fn() -> bool) -> bool {
        self.geometry_preparation.is_some() || self.settled_resize_preparation.is_some()
            || self.needs_render_excluding_geometry_with_images(animated_images)
    }

    fn needs_render_excluding_geometry_with_images(&self, animated_images: impl Fn() -> bool) -> bool {
        (!self.initial_cascade_worker_running()
            && (self.needs_paint || self.needs_style || self.needs_layout))
            || self.initial_cascade_preparation.as_ref().is_some_and(|job| !job.running())
            || self.doc.has_pending_scroll_events()
            || self.doc.has_pending_tasks()
            || self.doc.has_user_scroll_end_deadline()
            || self.pending_density_reselection
            || self.needs_initial_body_cascade()
            || self.native_progress.deadline().is_some_and(|deadline| std::time::Instant::now() >= deadline)
            || self.doc.hover_changed
            || self.doc.needs_animation_frame
            || animated_images()
    }

    /// True when a frame already has visible work queued. Unlike
    /// `needs_render`, this deliberately does not treat a running CSS/SVG
    /// animation clock as paint damage by itself; `update_frame_detailed`
    /// samples animations and reports visible damage for the current frame.
    pub(crate) fn needs_visible_render(&self) -> bool {
        if let Some(job) = &self.settled_resize_preparation {
            return (self.needs_paint && !self.geometry_font_commit_pending)
                || (job.input_update_pending() && (self.doc.hover_changed
                    || self.doc.native_state_dirty || !self.settled_resize_environment()));
        }
        if self.initial_cascade_worker_running() { return false; }
        self.needs_paint || self.needs_style || self.doc.hover_changed
            || self.needs_initial_body_cascade()
            || (self.needs_layout && !self.can_stage_geometry_request())
    }

    pub(crate) fn needs_immediate_update(&self) -> bool {
        if let Some(job) = &self.settled_resize_preparation {
            return self.needs_visible_render() || !job.running()
                || self.doc.has_pending_scroll_events()
                || self.needs_immediate_media_update();
        }
        if self.initial_cascade_worker_running() {
            return self.doc.has_pending_scroll_events() || self.needs_immediate_media_update();
        }
        self.needs_style
            || self.needs_initial_body_cascade()
            || self.doc.has_pending_scroll_events()
            || self.doc.has_pending_tasks()
            || self.needs_layout
            || self.doc.hover_changed
            || self.needs_immediate_media_update()
    }

    pub(crate) fn needs_immediate_media_update(&self) -> bool {
        self.video_urgent_update_pending
            .load(std::sync::atomic::Ordering::Acquire)
            || (self.video_update_pending
                .load(std::sync::atomic::Ordering::Acquire)
                && self.has_visible_playing_video())
    }

    pub(crate) fn needs_idle_update(&self) -> bool {
        self.readiness().needs_idle_update()
    }

    pub(crate) fn completed_viewport_work_pending(&self) -> bool {
        self.readiness().completed_viewport_work_pending()
    }

    pub(crate) fn has_pending_style_or_resource_commit(&self) -> bool {
        self.doc.style_dirty || self.doc.native_state_dirty
            || self.pending_resource_relayout || self.pending_resource_restyle
    }

    /// Explicit page_reuse query only: do not use this allocating tree walk in
    /// paint, scheduling, or profiler polling paths.
    pub(crate) fn page_reuse_idle_diagnostic(&self) -> serde_json::Value {
        fn dirty_nodes(node: &crate::types::WebCore, path: &mut Vec<String>,
            first: &mut Option<serde_json::Value>, own: &mut Option<serde_json::Value>) {
            let direct = node.layout.layout_dirty;
            if direct || node.has_dirty_layout_descendant {
                let describe = || serde_json::json!({
                    "node_id": node.node_id, "tag": node.tag,
                    "id": node.attributes.get("id"), "path": path,
                    "layout_dirty": direct,
                    "has_dirty_layout_descendant": node.has_dirty_layout_descendant,
                    "intrinsic_dirty": node.layout.intrinsic_dirty,
                    "paint_dirty": node.layout.paint_dirty
                });
                if first.is_none() { *first = Some(describe()); }
                if direct && own.is_none() { *own = Some(describe()); }
            }
            if first.is_some() && own.is_some() { return; }
            for (index, child) in node.children.iter().enumerate() {
                path.push(format!("children[{index}]"));
                dirty_nodes(child, path, first, own);
                path.pop();
                if first.is_some() && own.is_some() { return; }
            }
            if let Some(shadow) = &node.shadow_root {
                for (index, child) in shadow.children.iter().enumerate() {
                    path.push(format!("shadow.children[{index}]"));
                    dirty_nodes(child, path, first, own);
                    path.pop();
                    if first.is_some() && own.is_some() { return; }
                }
            }
        }
        let job = |running: Option<bool>, retired: bool| serde_json::json!({
            "present": running.is_some(), "running": running,
            "retired": retired,
            "state": match running {
                None => "absent",
                Some(true) if retired => "retired_running",
                Some(false) if retired => "retired_completed",
                Some(true) => "running",
                Some(false) => "completed_uncollected",
            }
        });
        let mut first = None;
        let mut own = None;
        dirty_nodes(&self.doc.root, &mut Vec::new(), &mut first, &mut own);
        let settled_resize = serde_json::json!({
            "environment": self.settled_resize_environment(),
            "request": self.settled_resize_request,
            "job": job(self.settled_resize_preparation.as_ref().map(|j| j.running()),
                self.settled_resize_preparation.as_ref().is_some_and(|j| j.retired())),
            "event_listeners": !self.doc.event_targets.is_empty(),
            "html_stream_complete": self.html_stream_complete,
            "focused_box": self.doc.focused_box, "active_box": self.doc.active_box,
            "active_animations": self.doc.active_animations.len(),
            "transition_states": self.doc.transition_states.len(),
            "animation_overrides": self.doc.animation_overrides.len(),
            "visible_svg_animation_running": self.visible_svg_animation_running,
            "suspended_svg_scroll": self.suspended_svg_scroll.is_some(),
        });
        serde_json::json!({
            "needs_style": self.needs_style, "needs_layout": self.needs_layout,
            "needs_paint": self.needs_paint,
            "style_dirty": self.doc.style_dirty, "native_state_dirty": self.doc.native_state_dirty,
            "hover_changed": self.doc.hover_changed,
            "pending_resource_relayout": self.pending_resource_relayout,
            "pending_resource_restyle": self.pending_resource_restyle,
            "pending_resource_targeted_restyle": self.pending_resource_targeted_restyle,
            "pending_density_reselection": self.pending_density_reselection,
            "geometry_font_commit_pending": self.geometry_font_commit_pending,
            "pending_images": self.doc.pending_images.is_some(),
            "images_in_flight": self.doc.images_in_flight.load(std::sync::atomic::Ordering::Acquire),
            "pending_stylesheets": self.doc.pending_stylesheets.is_some(),
            "pending_stylesheet_schedules": self.pending_stylesheet_schedules.len(),
            "pending_inline_stylesheets": self.doc.has_pending_async_inline_stylesheets(),
            "pending_fonts": self.engine.has_pending_fonts(),
            "pending_scroll_events": self.doc.has_pending_scroll_events(),
            "needs_animation_frame": self.doc.needs_animation_frame,
            "visible_animated_images": self.doc.has_visible_animated_images(self.doc.scroll_y, self.viewport_h),
            "animations": self.has_animations(),
            "video_update_pending": self.video_update_pending.load(std::sync::atomic::Ordering::Acquire),
            "video_urgent_update_pending": self.video_urgent_update_pending.load(std::sync::atomic::Ordering::Acquire),
            "color_scheme_changed": self.last_color_scheme_preference != crate::css::color_scheme_preference(),
            "first_paint_done": self.first_paint_done,
            "body_geometry_committed": self.body_geometry_committed,
            "initial_body_cascade_pending": self.initial_body_cascade_pending,
            "needs_initial_body_cascade": self.needs_initial_body_cascade(),
            "initial_cascade_preparation_enabled": self.initial_cascade_preparation_enabled,
            "initial_cascade_worker_running": self.initial_cascade_worker_running(),
            "initial_cascade_epoch": self.initial_cascade_epoch,
            "initial_geometry_epoch": self.initial_geometry_epoch,
            "initial_cascade_job": job(self.initial_cascade_preparation.as_ref().map(|j| j.running()),
                self.initial_cascade_preparation_retired),
            "geometry_preparation_enabled": self.geometry_preparation_enabled,
            "geometry_job": job(self.geometry_preparation.as_ref().map(|j| j.running()),
                self.geometry_preparation_retired),
            "visible_geometry_present": self.visible_geometry.is_some(),
            "visible_geometry_ready_pending": self.visible_geometry_ready_pending,
            "settled_resize": settled_resize,
            "first_dirty_node": first, "first_layout_dirty_node": own
        })
    }

    #[cfg(test)]
    pub(crate) fn signal_video_update_for_test(&self) {
        self.video_update_pending
            .store(true, std::sync::atomic::Ordering::Release);
    }

    #[cfg(test)]
    pub(crate) fn signal_urgent_video_update_for_test(&self) {
        self.video_urgent_update_pending
            .store(true, std::sync::atomic::Ordering::Release);
    }

    fn has_visible_playing_video(&self) -> bool {
        let paint_band = retained_paint_band(&self.doc, self.viewport_h);
        self.doc.media_states.iter().any(|(&id, state)| {
            !state.paused && !state.ended && self.media_visible_in_band(id, paint_band)
        })
    }

    fn media_visible_in_band(&self, id: u32, paint_band: Rect) -> bool {
        crate::types::rendered_native_resource_rect(&self.doc.root, id, paint_band).is_some()
    }


    pub(crate) fn media_only_idle(&self) -> bool {
        if !self.doc.needs_animation_frame
            || self.native_progress.deadline().is_some()
            || self.visible_svg_animation_running
            || self
                .doc
                .active_animations
                .iter()
                .any(|state| !state.animation.play_state_paused)
            || !self.doc.transition_states.is_empty()
            || self
                .doc
                .has_visible_animated_images(self.doc.scroll_y, self.viewport_h)
        {
            return false;
        }
        let paint_band = retained_paint_band(&self.doc, self.viewport_h);
        let mut playing = false;
        for (&id, state) in &self.doc.media_states {
            if state.paused || state.ended {
                continue;
            }
            playing = true;
            if !state.pending_video_frames.is_empty() && self.media_visible_in_band(id, paint_band)
            {
                return false;
            }
        }
        playing
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Input events — host forwards raw events, engine handles everything
    // ═══════════════════════════════════════════════════════════════════════════

    #[cfg(test)]
    pub(crate) fn has_geometry_preparation(&self) -> bool { self.geometry_preparation.is_some() }

    /// The first reason the owner's styles cannot stay valid across a resize,
    /// or `None` when only flipped-media and viewport subjects need restyling.
    pub(crate) fn resize_owner_styles_refusal(&self, had_geometry: bool) -> Option<&'static str> {
        [
            (!self.doc.transition_states.is_empty(), "transitions"),
            (!self.first_paint_done || !self.body_geometry_committed, "before-first-paint"),
            (self.initial_body_cascade_pending || self.initial_cascade_preparation.is_some(), "initial-cascade"),
            (self.needs_style || self.doc.style_dirty, "style-dirty"),
            (self.doc.native_state_dirty || self.doc.hover_changed, "state-dirty"),
            (self.pending_resource_restyle || self.pending_resource_targeted_restyle
                || self.pending_resource_relayout, "pending-resource"),
            (self.geometry_font_commit_pending || self.engine.has_pending_fonts(), "pending-fonts"),
            (had_geometry, "prepared-geometry"),
        ].into_iter().find_map(|(refused, reason)| refused.then_some(reason))
    }

    /// Set the viewport size. Triggers re-cascade + re-layout on next frame.
    pub fn set_viewport(&mut self, w: f32, h: f32) {
        if w != self.viewport_w || h != self.viewport_h {
            if self.coalesce_settled_resize(w, h) { return; }
            let (previous_w, previous_h) = self.viewport();
            let had_geometry = self.geometry_preparation.is_some();
            self.note_geometry_invalidation(crate::profile::Phase::GeometryRetireCauseViewport);
            let prepared_resize_owner = self.retire_geometry_preparation_with(GeometryRetirement::Invalidated(
                crate::profile::Phase::GeometryRetireCauseViewport));
            let settled_clean_owner = self.doc.event_targets.is_empty()
                && self.first_paint_done && self.body_geometry_committed
                && !self.initial_body_cascade_pending
                && !self.needs_style && !self.needs_layout
                && !self.doc.style_dirty && !self.doc.native_state_dirty && !self.doc.hover_changed
                && self.doc.active_animations.is_empty() && self.doc.transition_states.is_empty()
                && self.doc.animation_overrides.is_empty()
                && ((!self.doc.has_dirty_layout() && !had_geometry)
                    || prepared_resize_owner)
                && self.initial_cascade_preparation.is_none()
                && !self.geometry_font_commit_pending && !self.engine.has_pending_fonts()
                && !self.pending_resource_relayout
                && !self.pending_resource_restyle && !self.pending_resource_targeted_restyle;
            #[cfg(test)]
            let settled_clean_owner = settled_clean_owner && !resize_provenance_tests::legacy_enabled();
            // Styles clean before the resize stay valid for unchanged rules; the
            // layout engine restyles only flipped-media and viewport subjects.
            let owner_styles_clean = self.resize_owner_styles_refusal(had_geometry).is_none();
            #[cfg(test)]
            let owner_styles_clean = owner_styles_clean && !resize_provenance_tests::legacy_enabled();
            let resize_style_request = settled_clean_owner;
            self.initial_cascade_sync_barrier();
            crate::css::cascade::mark_resize_layout_subjects(&mut self.doc.root);
            self.viewport_w = w;
            self.viewport_h = h;
            self.engine.viewport_w = w;
            self.engine.viewport_h = h;
            self.doc.reevaluate_stylesheet_media_on_resize_with_provenance(
                w, h, self.last_color_scheme_preference, settled_clean_owner || owner_styles_clean);
            // `window.onresize`. It resolved as a handler name and nothing ever
            // fired it, so a page that laid itself out on resize never ran.
            self.doc.fire_window_event("resize");
            self.doc.fire_visual_viewport_resize();
            self.doc.report_media_query_changes();
            self.resize_style_request = resize_style_request;
            // A preserved aggregate leaves `style_dirty` clear even when rule
            // media outcomes flip; those resizes still change computed styles.
            // Flipped custom properties restyle incrementally on the owner:
            // only users of the variables recascade, faster than the worker's
            // complete cascade of the document.
            // The owner's geometry after such a restyle stays on the owner: a
            // media flip makes private resize geometry ineligible. A settled
            // resize keeps both cascade and geometry off the owner instead.
            let variable_refusal = crate::css::media_flip_variables_refusal(
                &self.doc, (previous_w, previous_h), (w, h));
            let variable_capable = variable_refusal.is_none();
            let settled_admissible = settled_clean_owner && self.settled_resize_environment();
            let variable_incremental = owner_styles_clean && !self.doc.style_dirty && variable_capable
                && !settled_admissible
                && self.variable_flip_is_local((previous_w, previous_h), (w, h));
            if crate::profile::is_enabled() && !variable_incremental
                && !matches!(variable_refusal, Some("no-flipped-rules" | "no-flipped-variables"))
            {
                crate::profile::record_rejection("variable-resize", format!(
                    "refusal={variable_refusal:?} owner_styles_clean={owner_styles_clean} style_dirty={} settled={settled_admissible}",
                    self.doc.style_dirty));
            }
            self.settled_resize_request = settled_admissible
                && (self.doc.style_dirty
                    || self.doc.stylesheet.media_outcomes_changed((previous_w, previous_h), (w, h))
                    || resize_preparation::has_viewport_style_dependency(
                        &self.doc.root, previous_w, previous_h, w, h));
            self.needs_style = true; // media queries may change
            self.needs_layout = true;
            self.needs_paint = true;
            self.refresh_queued_image_priorities();
        }
    }

    /// Whether a custom-property media flip restyles few enough elements for
    /// the owner's incremental cascade to beat the worker's complete one. A
    /// flip that reaches much of the document (tokens on `:root` used by the
    /// page body) keeps the off-owner cascade, so the UI is not blocked.
    fn variable_flip_is_local(&mut self, previous: (f32, f32), current: (f32, f32)) -> bool {
        const MAX_RESTYLED_SHARE: usize = 5;
        // Either answer is exact; it only picks the faster lane. Probing costs a
        // subject match over the document, so each flipped rule set is probed once.
        let Some(flipped) = self.doc.stylesheet.flipped_media_rules(previous, current) else { return false; };
        let key = (self.doc.stylesheet.rules.len(), flipped);
        if let Some(&local) = self.variable_flip_locality.get(&key) { return local; }
        let local = self.probe_variable_flip_locality(previous, current, MAX_RESTYLED_SHARE);
        if self.variable_flip_locality.len() >= 64 { self.variable_flip_locality.clear(); }
        self.variable_flip_locality.insert(key, local);
        local
    }

    fn probe_variable_flip_locality(&mut self, previous: (f32, f32), current: (f32, f32),
        max_restyled_share: usize) -> bool
    {
        let marked = crate::css::mark_media_flip_subjects(&mut self.doc, previous, current).is_some();
        let (mut dirty, mut elements) = (0usize, 0usize);
        crate::Document::walk_all(&self.doc.root, &mut |node| if node.is_element() {
            elements += 1;
            dirty += usize::from(node.cascade_dirty);
        });
        crate::css::clear_cascade_dirty(&mut self.doc.root);
        crate::css::clear_descendant_dirty(&mut self.doc.root);
        marked && dirty * max_restyled_share <= elements
    }

    /// Alias for set_viewport.
    pub fn resize(&mut self, w: f32, h: f32) {
        self.set_viewport(w, h);
    }

    pub fn set_device_pixel_ratio(&mut self, ratio: f32) -> bool {
        if !ratio.is_finite() || ratio <= 0.0 || self.doc.device_pixel_ratio == ratio
        {
            return false;
        }
        self.note_geometry_invalidation(crate::profile::Phase::GeometryRetireCauseViewport);
        self.doc.apply_device_pixel_ratio(ratio, self.viewport_w, self.viewport_h);
        self.mark_style_dirty();
        self.engine.invalidate_cascade();
        self.scheduled_images.retain(|key| {
            !key.starts_with("Background:")
                && !key.starts_with("BackgroundLayer(")
                && !key.starts_with("Mask:")
                && !key.starts_with("MaskLayer(")
        });
        self.pending_density_reselection = true;
        true
    }

    /// Scroll by delta. No layout needed — just repaint with new offset.
    pub fn scroll(&mut self, dx: f32, dy: f32) {
        if self
            .doc
            .scroll_viewport_by_user(dx, dy, self.viewport_w, self.viewport_h)
        {
            self.needs_paint = true; // repaint only, no layout
            self.refresh_queued_image_priorities();
        }
    }

    /// Set scroll position absolutely.
    pub fn scroll_to(&mut self, x: f32, y: f32) {
        if self
            .doc
            .viewport_scroll_to(x, y, self.viewport_w, self.viewport_h)
        {
            self.needs_paint = true;
            self.refresh_queued_image_priorities();
        }
    }

    /// Mouse moved to document-space coordinates. Handles hover tracking.
    pub fn mouse_move(&mut self, doc_x: f32, doc_y: f32) {
        self.doc.track_pointer_hover((doc_x, doc_y));
        if self.doc.hover_changed { self.initial_cascade_sync_barrier(); }
    }

    /// Process a mouse event (click, mousedown, mouseup) and mark dirty if needed.
    pub fn mouse_event(
        &mut self,
        etype: crate::dom::HtmlEventType,
        doc_pt: (f32, f32),
        button: u8,
    ) -> bool {
        self.initial_cascade_sync_barrier();
        let redraw = self.doc.process_mouse_event(etype, doc_pt, button);
        if redraw {
            self.needs_paint = true;
            if self.doc.hover_changed {
                self.needs_style = true;
                self.needs_layout = true;
            }
        }
        redraw
    }

    /// Get the total scroll height of the document.
    pub fn scroll_height(&self) -> f32 {
        crate::types::Document::scroll_height(&self.doc.root)
    }

    /// Get the current scroll position.
    pub fn scroll_position(&self) -> (f32, f32) {
        (self.doc.scroll_x, self.doc.scroll_y)
    }

    /// Get the viewport dimensions.
    pub fn viewport(&self) -> (f32, f32) {
        (self.viewport_w, self.viewport_h)
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Dirty tracking — mark what changed
    // ═══════════════════════════════════════════════════════════════════════════

    /// Mark that the DOM or styles have changed and need re-cascade.
    pub fn mark_style_dirty(&mut self) {
        self.native_progress.invalidate();
        self.note_geometry_invalidation(crate::profile::Phase::GeometryRetireCauseGenericStyle);
        self.count_initial_cascade_retirement(crate::profile::Phase::CascadePrepareRetireStyleDirty);
        self.invalidate_initial_cascade_request();
        self.doc.style_dirty = true;
        self.needs_style = true;
        self.needs_layout = true;
        self.needs_paint = true;
    }

    /// Mark that layout needs to run (e.g. after text content change).
    pub fn mark_layout_dirty(&mut self) {
        self.note_geometry_invalidation(crate::profile::Phase::GeometryRetireCauseGenericLayout);
        self.initial_cascade_sync_barrier();
        self.needs_layout = true;
        if !self.can_stage_geometry_request() {
            self.needs_paint = true;
        }
    }

    /// Commit an externally installed font batch before another paint can use it.
    pub(crate) fn commit_font_change(&mut self) -> FrameUpdate {
        self.geometry_font_commit_pending = true;
        self.retire_geometry_preparation_with(GeometryRetirement::Invalidated(
            crate::profile::Phase::GeometryRetireCauseFonts));
        mark_font_layout_dirty(&mut self.doc.root);
        self.mark_layout_dirty();
        self.update_frame_detailed_with_scroll_priority(false)
    }

    /// Mark that the display needs redrawing (e.g. after cursor blink).
    pub fn mark_paint_dirty(&mut self) {
        self.needs_paint = true;
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // DOM API — mutations are queued, layout runs on next update_frame()
    // ═══════════════════════════════════════════════════════════════════════════

    /// Get the root element's node ID (the <html> element).
    pub fn root_id(&self) -> u32 {
        self.doc.root.node_id
    }

    /// Query for an element by CSS selector. Returns node ID if found.
    pub fn query_selector(&self, selector: &str) -> Option<u32> {
        self.doc.query_selector(selector)
    }

    /// Create an element and mark style dirty.
    pub fn create_element(&mut self, tag: &str) -> u32 {
        let id = self.doc.create_element(tag);
        self.mark_style_dirty();
        id
    }

    /// Create a text node and mark style dirty.
    pub fn create_text(&mut self, text: &str) -> u32 {
        let id = self.doc.create_text_node(text);
        self.mark_style_dirty();
        id
    }

    /// Append child and mark dirty.
    pub fn append_child(&mut self, parent: u32, child: u32) {
        self.doc.append_child(parent, child);
        self.mark_style_dirty();
    }

    /// Remove child and mark dirty.
    pub fn remove_child(&mut self, child: u32) {
        self.doc.remove_child(child);
        self.mark_style_dirty();
    }

    /// Set attribute and mark dirty.
    pub fn set_attribute(&mut self, id: u32, key: &str, val: &str) {
        self.doc.set_attribute(id, key, val);
        self.mark_style_dirty();
    }

    /// Toggle class and mark dirty.
    pub fn toggle_class(&mut self, id: u32, class: &str) -> bool {
        let result = self.doc.class_list_toggle(id, class);
        self.mark_style_dirty();
        result
    }

    /// Add a CSS class.
    pub fn add_class(&mut self, id: u32, class: &str) {
        if let Some(node) = self.doc.get_box_by_id_mut(id) {
            crate::dom::add_class(node, class);
            self.mark_style_dirty();
        }
    }

    /// Remove a CSS class.
    pub fn remove_class(&mut self, id: u32, class: &str) {
        if let Some(node) = self.doc.get_box_by_id_mut(id) {
            crate::dom::remove_class(node, class);
            self.mark_style_dirty();
        }
    }

    /// Set inline style property and mark dirty.
    pub fn set_style(&mut self, id: u32, prop: &str, val: &str) {
        self.doc.set_style_property(id, prop, val);
        self.mark_style_dirty();
    }

    /// Set text content and mark dirty.
    pub fn set_text_content(&mut self, id: u32, text: &str) {
        self.doc.set_text_content(id, text);
        self.mark_style_dirty();
    }

    /// Set inner HTML and mark dirty.
    pub fn set_inner_html(&mut self, id: u32, html: &str) {
        self.doc.set_inner_html(id, html);
        self.mark_style_dirty();
    }

    /// Add a CSS stylesheet (like injecting a <style> tag).
    pub fn add_stylesheet(&mut self, css: &str) {
        self.doc.add_streamed_inline_stylesheet(css.to_string(), String::new());
        self.mark_style_dirty();
        self.engine.invalidate_cascade();
    }

    /// Set a CSS variable on the root element.
    pub fn set_css_var(&mut self, name: &str, value: &str) {
        let style = std::sync::Arc::make_mut(&mut self.doc.root.style);
        std::sync::Arc::make_mut(&mut style.custom_props)
            .insert(name.to_string(), value.to_string());
        self.mark_style_dirty();
        self.engine.invalidate_cascade();
    }

    /// Apply a theme (set of CSS variables) on :root.
    pub fn set_theme(&mut self, vars: &[(&str, &str)]) {
        let style = std::sync::Arc::make_mut(&mut self.doc.root.style);
        let props = std::sync::Arc::make_mut(&mut style.custom_props);
        for &(name, value) in vars {
            props.insert(name.to_string(), value.to_string());
        }
        self.mark_style_dirty();
        self.engine.invalidate_cascade();
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Event API — host registers callbacks, engine dispatches
    // ═══════════════════════════════════════════════════════════════════════════

    /// Register an event listener on a node. Returns listener ID.
    pub fn on(
        &mut self,
        node_id: u32,
        event_type: &str,
        handler: crate::dom::events::EventHandler,
    ) -> u32 {
        self.doc
            .event_targets
            .add_event_listener(node_id, event_type, handler, false)
    }

    /// Register a capture-phase event listener. Returns listener ID.
    pub fn on_capture(
        &mut self,
        node_id: u32,
        event_type: &str,
        handler: crate::dom::events::EventHandler,
    ) -> u32 {
        self.doc
            .event_targets
            .add_event_listener(node_id, event_type, handler, true)
    }

    /// Remove an event listener by ID.
    pub fn off(&mut self, listener_id: u32) {
        self.doc.event_targets.remove_event_listener(listener_id);
    }

    /// Dispatch a DOM event through capture → target → bubble.
    pub fn dispatch_event(&mut self, event: &mut crate::dom::events::DomEvent) -> bool {
        self.doc.dispatch_dom_event(event)
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Query API — read computed state
    // ═══════════════════════════════════════════════════════════════════════════

    /// Get the computed bounding rectangle of an element (document coordinates).
    pub fn get_bounding_rect(&self, id: u32) -> Option<crate::types::Rect> {
        self.doc.get_node(id).map(|n| n.layout.border_rect)
    }

    /// Get the text content of an element.
    pub fn get_text_content(&self, id: u32) -> Option<String> {
        self.doc
            .get_node(id)
            .map(|n| crate::dom::get_text_content(n))
    }

    /// Get an attribute value.
    pub fn get_attribute(&self, id: u32, key: &str) -> Option<String> {
        self.doc
            .get_node(id)
            .and_then(|n| n.attributes.get(key).cloned())
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Focus & Keyboard — the engine handles tab order, focus events, key routing
    // ═══════════════════════════════════════════════════════════════════════════

    /// Move focus to the next focusable element (Tab).
    /// Returns true if focus changed.
    pub fn focus_next(&mut self) -> bool {
        let changed = self.doc.focus_next();
        if changed {
            self.initial_cascade_sync_barrier();
            self.needs_paint = true;
        }
        changed
    }

    /// Move focus to the previous focusable element (Shift+Tab).
    pub fn focus_prev(&mut self) -> bool {
        let changed = self.doc.focus_prev();
        if changed {
            self.initial_cascade_sync_barrier();
            self.needs_paint = true;
        }
        changed
    }

    /// Focus a specific element by node ID.
    pub fn focus(&mut self, node_id: u32) {
        if self.doc.focused_box != node_id {
            self.initial_cascade_sync_barrier();
            let change = crate::css::capture_native_state_change(
                &mut self.doc,
                crate::css::NativeSelectorState::Focus,
            );
            let old = self.doc.focused_box;
            self.doc.focused_box = node_id;
            self.doc.keyboard_focus = true;
            // Fire blur on old, focus on new
            if old != 0 {
                let mut e = crate::dom::HtmlEvent::new(crate::dom::HtmlEventType::Blur);
                e.target = old;
                e.related_target = node_id;
                self.doc.dispatch_input_event(e);
            }
            if node_id != 0 {
                let mut e = crate::dom::HtmlEvent::new(crate::dom::HtmlEventType::Focus);
                e.target = node_id;
                e.related_target = old;
                self.doc.dispatch_input_event(e);
            }
            crate::css::finish_native_state_change(&mut self.doc, change);
            self.needs_paint = true;
        }
    }

    /// Remove focus from the currently focused element.
    pub fn blur(&mut self) {
        self.focus(0);
    }

    /// Get the currently focused element's node ID (0 = none).
    pub fn focused(&self) -> u32 {
        self.doc.focused_box
    }

    /// Handle a keyboard event. Routes to the focused element.
    /// Returns true if the event was handled (consumed).
    pub fn key_down(&mut self, key: &str, modifiers: u8) -> bool {
        self.initial_cascade_sync_barrier();
        // Tab / Shift+Tab → focus navigation
        if key == "Tab" {
            let shift = modifiers & 1 != 0;
            return if shift {
                self.focus_prev()
            } else {
                self.focus_next()
            };
        }

        // Escape → blur
        if key == "Escape" {
            self.blur();
            return true;
        }

        // Enter/Space → activate focused element (click)
        if (key == "Enter" || key == " ") && self.doc.focused_box != 0 {
            let focused = self.doc.focused_box;
            let node = self.doc.get_node(focused);
            if let Some(n) = node {
                let pt = (n.layout.content_rect.x + 1.0, n.layout.content_rect.y + 1.0);
                self.doc
                    .process_mouse_event(crate::dom::HtmlEventType::Click, pt, 0);
                self.mark_style_dirty();
                return true;
            }
        }

        // Route to focused element's event handler
        if self.doc.focused_box != 0 {
            // Check if focused element is a custom component
            if let Some(node) = self.doc.get_node(self.doc.focused_box) {
                let tag = node.tag.clone();
                if let Some(component) = self.engine.component_registry.get_component(&tag) {
                    let event = crate::types::ComponentEvent::KeyDown {
                        key: key.to_string(),
                        modifiers,
                    };
                    if let Some(node_mut) = self.doc.get_box_by_id_mut(self.doc.focused_box) {
                        if component.handle_event(node_mut, &event) {
                            self.mark_paint_dirty();
                            return true;
                        }
                    }
                }
            }
        }

        false
    }

    /// Handle text input (from IME or direct typing).
    pub fn text_input(&mut self, text: &str) -> bool {
        if self.doc.focused_box != 0 {
            if let Some(node) = self.doc.get_node(self.doc.focused_box) {
                let tag = node.tag.clone();
                if let Some(component) = self.engine.component_registry.get_component(&tag) {
                    let event = crate::types::ComponentEvent::TextInput {
                        text: text.to_string(),
                    };
                    if let Some(node_mut) = self.doc.get_box_by_id_mut(self.doc.focused_box) {
                        if component.handle_event(node_mut, &event) {
                            self.mark_paint_dirty();
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Accessibility — the engine provides an a11y tree for screen readers
    // ═══════════════════════════════════════════════════════════════════════════

    /// Get accessibility announcements (from aria-live regions).
    /// Call after update_frame() to get pending announcements.
    pub fn take_announcements(&mut self) -> Vec<crate::types::Announcement> {
        self.doc.take_announcements()
    }

    /// Check if there are pending accessibility announcements.
    pub fn has_announcements(&self) -> bool {
        !self.doc.pending_announcements.is_empty()
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Animation API — programmatic animations + CSS transition integration
    // ═══════════════════════════════════════════════════════════════════════════

    /// Start a CSS transition on a property. The engine interpolates from the
    /// current value to the target over the given duration.
    ///
    /// For compositor properties (transform, opacity), this is GPU-only — no
    /// layout or repaint needed. For layout properties (width, height, margin),
    /// this triggers incremental relayout each frame.
    pub fn animate(
        &mut self,
        node_id: u32,
        property: &str,
        target_value: &str,
        duration_ms: f32,
        easing: crate::types::EasingFn,
    ) {
        // Check if this is a compositor-only property
        let is_compositor = matches!(property, "transform" | "opacity" | "filter");

        if let Some(node) = self.doc.get_box_by_id_mut(node_id) {
            // Get current value as string for interpolation start point
            let current = match property {
                "opacity" => format!("{}", node.style.effects.opacity),
                "transform" => node.style.effects.transform.clone(),
                _ => String::new(),
            };

            // Create a transition state
            let transition = crate::types::TransitionState {
                property: property.to_string(),
                from_value: current.clone(),
                to_value: target_value.to_string(),
                reversing_adjusted_start_value: current,
                reversing_shortening_factor: 1.0,
                start_time: std::time::Instant::now(),
                duration_ms,
                delay_ms: 0.0,
                timing_fn: easing,
                allow_discrete: false,
                start_event_fired: true, sampled_to_value: None, custom: None,
            };

            // Add to document's active transitions
            self.doc
                .transition_states
                .entry(node_id)
                .or_insert_with(Vec::new)
                .push(transition);

            self.doc.needs_animation_frame = true;
        }

        if is_compositor {
            self.mark_paint_dirty(); // compositor-only: just repaint
        } else {
            self.mark_style_dirty(); // layout property: full cascade + layout
        }
    }

    /// Check if any animations are currently running.
    pub fn has_animations(&self) -> bool {
        self.readiness().has_animations()
    }

    pub(crate) fn invalidate_native_progress_discovery(&mut self) {
        self.native_progress.invalidate();
    }

    pub(crate) fn native_progress_debug_snapshot(&self)
        -> crate::types::native_progress::NativeProgressDebugSnapshot
    {
        self.native_progress.debug_snapshot()
    }

    pub(crate) fn sample_native_progress_at(&mut self, now: std::time::Instant)
        -> crate::types::native_progress::NativeProgressTick
    {
        self.native_progress.sample(&self.doc, now, self.viewport_w, self.viewport_h)
    }

    fn has_animations_with_images(&self, animated_images: impl Fn() -> bool) -> bool {
        self.native_progress.deadline().is_some()
            || self.doc.needs_animation_frame
            || !self.doc.smooth_scrolls.is_empty()
            || self
                .doc
                .active_animations
                .iter()
                .any(|state| !state.animation.play_state_paused)
            || !self.doc.transition_states.is_empty()
            || animated_images()
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Streaming — progressive HTML loading for browser mode
    // ═══════════════════════════════════════════════════════════════════════════

    /// Start loading HTML progressively via streaming parser.
    /// Feed chunks with `feed_html_chunk()`, finalize with `finish_loading()`.
    pub fn start_streaming(&mut self, base_url: &str) {
        self.reset_streaming_document(base_url, true);
    }

    /// Reset an existing stream (including a redirected base URL) while the
    /// navigation worker continues to own parsing and EOF completion.
    pub(crate) fn start_preparsed_streaming(&mut self, base_url: &str) {
        self.reset_streaming_document(base_url, false);
    }

    fn streaming_document(base_url: &str) -> Document {
        let mut doc = crate::html::parse_html_with_hooks_defer_cascade(
            "<html></html>", base_url, |_, _| {},
        );
        doc.root.children.clear();
        // Preserve the parser's root/ID initialization, but discard its body in
        // both tree representations before source-order mutations arrive.
        crate::html::arena_wiring::rebuild_arena_from_tree(&mut doc.arena, &mut doc.root);
        doc.rebuild_node_index();
        doc
    }

    fn reset_streaming_document(&mut self, base_url: &str, local_parser: bool) {
        let device_pixel_ratio = self.doc.device_pixel_ratio;
        self.doc = Self::streaming_document(base_url);
        self.doc.device_pixel_ratio = device_pixel_ratio;
        self.reset_streaming_state(base_url, local_parser);
    }

    fn reset_streaming_state(&mut self, base_url: &str, local_parser: bool) {
        self.clear_profile_image_poll();
        self.initial_cascade_snapshot_started = None;
        self.retire_geometry_preparation_with(GeometryRetirement::Invalidated(
            crate::profile::Phase::GeometryRetireCauseNavigation));
        self.invalidate_initial_cascade_request();
        self.retire_initial_cascade_preparation();
        self.initial_body_cascade_pending = true;
        self.initial_geometry_epoch = None;
        self.engine.reset_document_font_requests();
        self.engine.invalidate_cascade();
        self.doc.viewport_w = self.viewport_w;
        self.doc.viewport_h = self.viewport_h;
        self.last_animation_layout_values.clear();
        self.suspended_svg_scroll = None;
        self.visible_svg_animation_running = false;
        self.video_update_pending = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.video_urgent_update_pending =
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.doc.base_url = base_url.to_string();
        self.doc.preserve_stylesheet_document_order = true;
        self.streaming_parser = local_parser.then(|| {
            let mut parser = crate::html::streaming::StreamingParser::new(base_url);
            parser.set_root_child_count(self.doc.root.children.len());
            parser
        });
        self.html_stream_complete = false;
        self.stream_node_ids.clear();
        self.stream_node_ids
            .insert(Vec::new(), self.doc.root.node_id);
        self.stream_svg_scope.clear();
        self.stream_svg_outer.clear();
        if self.doc.root.tag == "svg" {
            self.stream_svg_scope.insert(self.doc.root.node_id, self.doc.root.node_id);
        }
        self.stylesheet_tx = None;
        self.scheduled_stylesheets.clear();
        self.pending_stylesheet_schedules.clear();
        self.image_tx = None;
        self.scheduled_images.clear();
        self.queued_image_tasks.clear();
        self.image_priority_epoch = None;
        self.video_tx = None;
        self.video_rx = None;
        self.scheduled_videos.clear();
        self.webm_playback.clear();
        self.doc.pending_images = None;
        self.doc.images_in_flight = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        self.first_paint_done = false;
        self.first_paint_notified = false;
        self.body_geometry_committed = false;
        self.native_progress = Default::default();
        self.last_scroll_height = 0.0;
        self.geometry_font_commit_pending = false;
        self.pending_density_reselection = false;
        self.pending_resource_relayout = false;
        self.pending_resource_restyle = false;
        self.pending_resource_targeted_restyle = false;
        self.last_resource_relayout = None;
        self.needs_style = true;
        self.needs_layout = true;
        self.needs_paint = true;
    }

    fn apply_streamed_root_attributes(&mut self, attributes: &crate::dom::attrs::AttrMap) {
        self.note_geometry_invalidation(crate::profile::Phase::GeometryRetireCauseHtml);
        if let Some(root_id) = node_id_at_path(&self.doc.root, &[]) {
            for (name, value) in attributes {
                self.doc.set_attribute(root_id, name, value);
            }
        } else {
            for (name, value) in attributes {
                self.doc.root.attributes.insert(name.clone(), value.clone());
            }
        }
        self.mark_style_dirty();
        self.engine.invalidate_cascade();
    }

    fn ensure_stylesheet_sender(
        &mut self,
    ) -> std::sync::Arc<crate::css::publication::StylesheetPublication> {
        if let Some(tx) = &self.stylesheet_tx {
            return tx.clone();
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(0);
        let tx = crate::css::publication::StylesheetPublication::new(tx);
        self.last_initial_stylesheet_poll = None;
        self.initial_stylesheet_poll_producers = None;
        self.doc.pending_stylesheets = Some(rx);
        self.doc.stylesheet_publication = Some(std::sync::Arc::downgrade(&tx));
        self.stylesheet_tx = Some(tx.clone());
        tx
    }

    fn schedule_pending_inline_stylesheets(&mut self) {
        let requests = self.doc.take_inline_stylesheet_requests();
        if requests.is_empty() {
            return;
        }
        let tx = self.ensure_stylesheet_sender();
        for (slot, source, base, media) in requests {
            crate::schedule_inline_stylesheet(slot, source, base, media, tx.clone(), self.resource_wake.clone(), self.cache_dir.clone());
        }
    }

    /// Consume prepared CSS without performing a visual cascade or layout.
    pub(crate) fn defer_initial_style_until_ready(&mut self) -> bool {
        self.defer_initial_style_until_ready_at(std::time::Instant::now())
    }

    fn defer_initial_style_until_ready_at(&mut self, now: std::time::Instant) -> bool {
        if !self.initial_stylesheet_pending() { return false; }
        self.poll_streamed_stylesheets_if_due_at(now);
        self.initial_stylesheet_pending()
    }

    fn owned_stylesheet_publication(&self) -> Option<&std::sync::Arc<crate::css::publication::StylesheetPublication>> {
        self.stylesheet_tx.as_ref().filter(|tx|
            self.doc.stylesheet_publication.as_ref().is_some_and(|publication|
                std::sync::Weak::ptr_eq(publication, &std::sync::Arc::downgrade(tx))))
    }

    pub(crate) fn has_owned_ready_stylesheets(&self) -> bool {
        self.owned_stylesheet_publication().is_some_and(|publication| publication.has_ready())
    }

    pub(crate) fn poll_streamed_stylesheets_if_due_at(&mut self, now: std::time::Instant) -> bool {
        // A closed CSS pipeline is not an unauthenticated channel. Keep foreign
        // publications and receivers eager, including disconnected receivers.
        // Retired publication metadata may remain as a Weak; zero strong owners
        // cannot resurrect that publisher.
        if self.doc.pending_stylesheets.is_none()
            && self.doc.stylesheet_publication.as_ref().is_none_or(|publication|
                publication.strong_count() == 0)
            && self.stylesheet_tx.is_none()
            && self.pending_stylesheet_schedules.is_empty()
            && self.doc.async_inline_stylesheet_requests.is_empty()
            && !self.doc.has_pending_async_inline_stylesheets()
        {
            return false;
        }
        // Only the owned publication provides a non-consuming readiness probe.
        // Channels without the owned publication retain their eager drain.
        let owned = self.owned_stylesheet_publication();
        let producers = owned.map(std::sync::Arc::strong_count);
        let due = owned.is_none() || self.has_owned_ready_stylesheets()
            || producers != self.initial_stylesheet_poll_producers
            || self.last_initial_stylesheet_poll.is_none_or(|last|
                now.saturating_duration_since(last) >= INITIAL_STYLESHEET_POLL_INTERVAL);
        if due {
            let changed = self.poll_streamed_stylesheets();
            self.last_initial_stylesheet_poll = Some(now);
            self.initial_stylesheet_poll_producers = self.stylesheet_tx.as_ref()
                .map(std::sync::Arc::strong_count);
            return changed;
        }
        false
    }

    #[cfg(test)]
    pub(crate) fn stylesheet_poll_drain_count(&self) -> usize {
        self.stylesheet_poll_drains
    }

    #[cfg(test)]
    pub(crate) fn stylesheet_publication_for_test(&mut self) -> std::sync::Arc<crate::css::publication::StylesheetPublication> {
        self.ensure_stylesheet_sender()
    }

    fn initial_stylesheet_pending(&self) -> bool {
        // A later, smaller sheet must not admit an unstyled first frame while
        // the first applicable sheet is pending. Other resources keep streaming.
        for (slot, entry) in self.doc.document_stylesheets.iter().enumerate() {
            let media = match entry {
                crate::types::DocumentStylesheet::Inline { media, .. }
                | crate::types::DocumentStylesheet::Linked { media, .. } => media,
            };
            if !crate::css::evaluate_media_for_device_pixel_ratio(
                media, self.viewport_w, self.viewport_h, self.doc.device_pixel_ratio,
            ) { continue; }
            match entry {
                crate::types::DocumentStylesheet::Inline { css, .. } => {
                    if self.doc.inline_stylesheet_cache.get(&slot).is_some_and(|cached|
                        cached.base_url == self.doc.base_url
                            && (std::sync::Arc::ptr_eq(&cached.source, css)
                                || cached.source.as_ref() == css.as_ref()))
                    { return false; }
                    return self.doc.async_inline_stylesheet_slots.contains(&slot);
                }
                crate::types::DocumentStylesheet::Linked { href, .. } => {
                    let url = crate::html::resolve_url(href, &self.doc.base_url);
                    if self.doc.stylesheet_publication.as_ref().and_then(std::sync::Weak::upgrade)
                        .is_some_and(|publication| publication.is_pending(slot, &url))
                    { return true; }
                    if self.doc.loaded_stylesheet_slots.contains_key(&slot)
                        || self.doc.loaded_linked_stylesheets.contains_key(&url)
                    { return false; }
                    return self.doc.pending_stylesheets.is_some();
                }
            }
        }
        false
    }

    pub(crate) fn poll_streamed_stylesheets(&mut self) -> bool {
        let retry_started = std::time::Instant::now();
        for _ in 0..self.pending_stylesheet_schedules.len().min(STYLESHEET_UPDATES_PER_FRAME) {
            let (slot, url, media) = self.pending_stylesheet_schedules.pop_front().unwrap();
            if !self.submit_streamed_stylesheet(slot, &url, &media) {
                self.pending_stylesheet_schedules.push_back((slot, url, media));
            }
            if retry_started.elapsed() >= RESOURCE_POLL_BUDGET { break; }
        }
        self.schedule_pending_inline_stylesheets();
        let _poll = crate::profile::span(crate::profile::Phase::StylesheetPoll);
        let dirty = self.doc.style_dirty;
        let mut appended = None;
        let mut added = None;
        let mut queue_drained = false;
        #[cfg(test)]
        { self.stylesheet_poll_drains += 1; }
        let mut changed = self.doc.poll_pending_stylesheets_with_status(
            STYLESHEET_UPDATES_PER_FRAME, RESOURCE_POLL_BUDGET, &mut appended, &mut added, &mut queue_drained);
        if queue_drained && self.html_stream_complete && self.pending_stylesheet_schedules.is_empty()
            && !self.doc.has_pending_async_inline_stylesheets()
            && self.stylesheet_tx.as_ref().is_some_and(|tx|
                std::sync::Arc::strong_count(tx) == 1 && !tx.has_ready())
            && !self.initial_stylesheet_pending()
        {
            self.stylesheet_tx = None;
            // Observe actual disconnection rather than dropping a receiver that
            // an embedder may have replaced with a still-connected channel.
            #[cfg(test)]
            { self.stylesheet_poll_drains += 1; }
            if self.doc.poll_pending_stylesheets_with_status(1, std::time::Duration::ZERO,
                &mut None, &mut None, &mut false)
            {
                changed = true;
                added = None;
            }
        }
        if changed {
            // Resource dirtiness is coalesced by the frame's restyle throttle.
            self.count_initial_cascade_retirement(crate::profile::Phase::CascadePrepareRetireStylesheet);
            self.invalidate_initial_cascade_request();
            self.doc.style_dirty = dirty;
            if !dirty && self.first_paint_done && !self.needs_style
                && (!self.pending_resource_restyle || self.pending_resource_targeted_restyle)
                && let Some(range) = added
                && let Some(destinations_changed) =
                    crate::css::mark_added_stylesheet_subjects(&mut self.doc, range)
            {
                self.pending_resource_restyle |= destinations_changed;
                self.pending_resource_relayout |= destinations_changed;
                self.pending_resource_targeted_restyle |= destinations_changed;
                if destinations_changed {
                    self.note_geometry_invalidation(crate::profile::Phase::GeometryRetireCauseCss);
                }
                return destinations_changed;
            }
            self.note_geometry_invalidation(crate::profile::Phase::GeometryRetireCauseCss);
            self.engine.invalidate_cascade();
            self.pending_resource_restyle = true;
            self.pending_resource_relayout = true;
            self.pending_resource_targeted_restyle = false;
        }
        changed
    }

    fn schedule_streamed_stylesheet(&mut self, slot_idx: usize, url: String, media: String) {
        let scheduled_key = format!("{slot_idx}\n{url}");
        if !self.scheduled_stylesheets.insert(scheduled_key) {
            return;
        }
        if !self.submit_streamed_stylesheet(slot_idx, &url, &media) {
            self.pending_stylesheet_schedules.push_back((slot_idx, url, media));
        }
    }

    fn submit_streamed_stylesheet(&mut self, slot_idx: usize, url: &str, media: &str) -> bool {
        let tx = self.ensure_stylesheet_sender();
        tx.begin(slot_idx, url);
        let scheduled = crate::loading::schedule_resource_stylesheet_with_wake(
            url.to_owned(), media.to_owned(), self.cache_dir.as_deref(),
            Some((slot_idx, tx.clone())), self.resource_wake.clone(),
        );
        matches!(scheduled, crate::StylesheetSchedule::Ready
            | crate::StylesheetSchedule::Queued | crate::StylesheetSchedule::Joined)
    }

    fn ensure_image_sender(
        &mut self,
    ) -> std::sync::mpsc::SyncSender<crate::types::PendingImageResult> {
        if self.doc.pending_images.is_none() {
            self.image_tx = None;
        }
        if let Some(tx) = &self.image_tx {
            return tx.clone();
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(128);
        self.doc.pending_images = Some(rx);
        self.image_tx = Some(tx.clone());
        tx
    }

    fn schedule_streamed_image(
        &mut self,
        node_id: u32,
        path: Vec<usize>,
        target: crate::types::PendingImageTarget,
        url: String,
    ) {
        let node_id = if node_id != 0 {
            node_id
        } else {
            crate::types::find_node_by_path_mut(&mut self.doc.root, &path)
                .map(|node| node.node_id)
                .unwrap_or(0)
        };
        if url.is_empty() { return; }
        let ready_only = target == crate::types::PendingImageTarget::ElementFallback
            && !url.trim().starts_with("data:")
            && (if node_id != 0 { self.doc.find_webcore(node_id) }
                else { crate::types::find_node_by_path_mut(&mut self.doc.root, &path).map(|node| &*node) })
                .is_some_and(|node| node.resolved_src.trim().starts_with("data:")
                    && node.resolved_src != url
                    && !node.native_image_request_is_broken(&node.resolved_src));
        let key = if node_id != 0 {
            format!("{target:?}:#{node_id}:{url}")
        } else {
            format!("{target:?}:{path:?}:{url}")
        };
        // A local inline decode does not need a speculative external fallback.
        // Suppressed requests must remain discoverable after terminal failure.
        let ready = if ready_only {
            if self.scheduled_images.contains(&key) { return; }
            let ready = crate::cached_decoded_image_ready(&url);
            if ready.is_none() { return; }
            ready
        } else { None };
        // An image only the decoded-image cache holds (no node keeps its
        // pixels) that the collector asks for again after it loaded was
        // evicted from that bounded cache: request it again.
        if matches!(target, crate::types::PendingImageTarget::PaintInput
                | crate::types::PendingImageTarget::FirstLine | crate::types::PendingImageTarget::Cursor)
            && self.scheduled_images.contains(&key)
            && self.cache_only_image_evicted(node_id, target, &url)
        {
            self.scheduled_images.remove(&key);
        }
        if !self.scheduled_images.insert(key) {
            return;
        }
        // css-shapes-1 §6: a cross-origin `shape-outside` image needs its
        // own CORS-mode fetch, whatever the decoded-image cache holds from
        // no-cors loads of the same URL.
        if target == crate::types::PendingImageTarget::ShapeOutside
            && crate::loading::is_cross_origin(&url, &self.doc.base_url)
        {
            self.spawn_cors_shape_image_task(node_id, path, url);
            return;
        }
        let url_trimmed = url.trim();
        if url_trimmed.starts_with("data:")
            && matches!(
                target,
                crate::types::PendingImageTarget::Background
                    | crate::types::PendingImageTarget::BackgroundLayer(_)
                    | crate::types::PendingImageTarget::Mask
                    | crate::types::PendingImageTarget::MaskLayer(_)
            )
        {
            let base_url = self.doc.base_url.clone();
            match crate::cached_decoded_image_result(url_trimmed, None) {
                Ok(decoded) => {
                    if let Some(node) = if node_id != 0 {
                        self.doc.find_webcore_mut(node_id)
                    } else {
                        crate::types::find_node_by_path_mut(&mut self.doc.root, &path)
                    } {
                        match target {
                            crate::types::PendingImageTarget::Background => {
                                let _ = crate::html::set_decoded_bg_image_for_url_on_node(
                                    node, decoded, &url, &base_url,
                                );
                            }
                            crate::types::PendingImageTarget::BackgroundLayer(layer_index) => {
                                let _ = crate::html::set_decoded_bg_image_layer_for_url_on_node(
                                    node,
                                    layer_index,
                                    decoded,
                                    &url,
                                    &base_url,
                                );
                            }
                            crate::types::PendingImageTarget::Mask => {
                                let _ = crate::html::set_decoded_mask_image_for_url_on_node(
                                    node, decoded, &url, &base_url,
                                );
                            }
                            crate::types::PendingImageTarget::MaskLayer(layer_index) => {
                                let _ = crate::html::set_decoded_mask_image_layer_for_url_on_node(
                                    node,
                                    layer_index + 1,
                                    decoded,
                                    &url,
                                    &base_url,
                                );
                            }
                            _ => {}
                        }
                    }
                }
                Err(error) => self.doc.image_load_errors.push((path, target, url, error)),
            }
            return;
        }
        let tx = self.ensure_image_sender();
        if let Some(decoded) = ready.or_else(|| crate::cached_decoded_image_ready(&url)) {
            // Do not queue ready pixels behind network work, or block the UI
            // when the bounded completion channel already contains a full batch.
            match tx.try_send(crate::types::PendingImageResult::Loaded {
                node_id,
                path: path.clone(),
                target,
                url: url.clone(),
                decoded,
            }) {
                Ok(()) => {
                    if let Some(wake) = self.resource_wake.as_ref() {
                        wake();
                    }
                    return;
                }
                Err(std::sync::mpsc::TrySendError::Full(event)) => {
                    self.queue_ready_image_completion(node_id, target, url, event);
                    return;
                }
                Err(std::sync::mpsc::TrySendError::Disconnected(_)) => return,
            }
        }
        self.spawn_image_task(node_id, path, target, url);
    }

    /// Fetches and decodes one image off the owner. Every request decodes as
    /// soon as a worker takes it: an off-screen image queues at background
    /// priority (`selected_image_priority`), so on-screen work goes first and
    /// the rest of the page keeps decoding without waiting for a scroll.
    fn spawn_image_task(&mut self, node_id: u32, path: Vec<usize>,
        target: crate::types::PendingImageTarget, url: String,
    ) {
        let tx = self.ensure_image_sender();
        let in_flight = self.doc.images_in_flight.clone();
        let cache_dir = self.cache_dir.clone();
        let wake = self.resource_wake.clone();
        in_flight.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let priority = self.selected_image_priority(node_id);
        let task_url = url.clone();
        let queued_profile = crate::profile::is_enabled()
            .then(|| (crate::profile::epoch(), std::time::Instant::now()));
        let handle = crate::spawn_image_resource_task_with_priority(priority, move || {
            if let Some((epoch, queued)) = queued_profile {
                let elapsed = queued.elapsed();
                crate::profile::record_for(epoch, crate::profile::Phase::ImageQueueWait, elapsed);
                crate::profile::record_resource_for(epoch, "image-queue", &url, "admission", 0, elapsed);
            }
            let in_flight = crate::ResourceInFlightGuard(in_flight);
            let preview_tx = tx.clone();
            let preview_path = path.clone();
            let preview_wake = wake.clone();
            let loader = std::sync::Arc::new(move |src: &str| {
                if src.starts_with("data:") {
                    return crate::html::load_decoded_image_from_src(src, "")
                        .ok_or_else(|| "invalid image data URL".to_owned());
                }
                if src.starts_with("http://") || src.starts_with("https://") {
                    let dimensions_tx = preview_tx.clone();
                    let dimensions_path = preview_path.clone();
                    let dimensions_wake = preview_wake.clone();
                    let dimensions_url = src.to_string();
                    return crate::images::stream::fetch_decode_with_previews_cached(
                        src,
                        cache_dir.as_deref(),
                        move |width, height| {
                            if !matches!(target, crate::types::PendingImageTarget::Element
                                | crate::types::PendingImageTarget::ContentImage) { return; }
                            let _ =
                                dimensions_tx.send(crate::types::PendingImageResult::Dimensions {
                                    node_id,
                                    path: dimensions_path.clone(),
                                    target,
                                    url: dimensions_url.clone(),
                                    width,
                                    height,
                                });
                            if let Some(wake) = dimensions_wake.as_ref() {
                                wake();
                            }
                        },
                        |decoded| {
                            let _ = preview_tx.send(crate::types::PendingImageResult::Preview {
                                node_id,
                                path: preview_path.clone(),
                                target,
                                url: src.to_string(),
                                decoded,
                            });
                            if let Some(wake) = preview_wake.as_ref() {
                                wake();
                            }
                        },
                    );
                }
                if let Some(cache_dir) = cache_dir.as_deref() {
                    let bytes = crate::loading::cached_fetch_bytes_arc(src, &cache_dir)?;
                    return crate::images::stream::decode_cached_with_dimensions(bytes, |width, height| {
                        if !matches!(target, crate::types::PendingImageTarget::Element
                            | crate::types::PendingImageTarget::ContentImage) { return; }
                        let _ = preview_tx.send(crate::types::PendingImageResult::Dimensions {
                            node_id,
                            path: preview_path.clone(),
                            target,
                            url: src.to_string(),
                            width,
                            height,
                        });
                        if let Some(wake) = preview_wake.as_ref() {
                            wake();
                        }
                    });
                }
                crate::html::load_decoded_image_from_src(src, "")
                    .ok_or_else(|| format!("fetch or decode failed for {src}"))
            });
            let result = crate::cached_decoded_image_result(&url, Some(loader.as_ref()));
            let event = match result {
                Ok(decoded) => crate::types::PendingImageResult::Loaded {
                    node_id,
                    path,
                    target,
                    url,
                    decoded,
                },
                Err(error) => crate::types::PendingImageResult::Failed {
                    node_id,
                    path,
                    target,
                    url,
                    error,
                },
            };
            let _ = tx.send(event);
            drop(in_flight);
            if let Some(wake) = wake.as_ref() {
                wake();
            }
        });
        self.queued_image_tasks.push((node_id, target, task_url, handle));
        self.image_priority_epoch = None;
    }

    /// Fetches a cross-origin `shape-outside` image in CORS mode
    /// (`loading::fetch_bytes_cors`) and records whether the server allowed
    /// the document's origin (`images::cache::set_shape_image_cors`); only
    /// then do its pixels shape the float (css-shapes-1 §6). A refused
    /// response fails the load, and the float keeps its margin box.
    fn spawn_cors_shape_image_task(&mut self, node_id: u32, path: Vec<usize>, url: String) {
        let target = crate::types::PendingImageTarget::ShapeOutside;
        let tx = self.ensure_image_sender();
        let in_flight = self.doc.images_in_flight.clone();
        let wake = self.resource_wake.clone();
        let origin = crate::loading::http_origin(&self.doc.base_url).unwrap_or_else(|| "null".to_string());
        in_flight.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let priority = self.selected_image_priority(node_id);
        let task_url = url.clone();
        let handle = crate::spawn_image_resource_task_with_priority(priority, move || {
            let in_flight = crate::ResourceInFlightGuard(in_flight);
            let result = crate::loading::fetch_bytes_cors(&url, &origin).and_then(|bytes| {
                crate::images::stream::decode_cached_with_dimensions(std::sync::Arc::new(bytes), |_, _| {})
            }).map(|decoded| crate::images::svg_image_fragment(decoded, &url));
            crate::images::cache::set_shape_image_cors(&url, result.is_ok());
            let event = match result {
                Ok(decoded) => {
                    crate::images::cache::publish_decoded_image(&url, decoded.clone());
                    crate::types::PendingImageResult::Loaded { node_id, path, target, url, decoded }
                }
                Err(error) => crate::types::PendingImageResult::Failed { node_id, path, target, url, error },
            };
            let _ = tx.send(event);
            drop(in_flight);
            if let Some(wake) = wake.as_ref() {
                wake();
            }
        });
        self.queued_image_tasks.push((node_id, target, task_url, handle));
        self.image_priority_epoch = None;
    }

    // This delivery task owns its decoded payload. Cache eviction and channel
    // backpressure must never turn it into another fetch/decode operation.
    fn queue_ready_image_completion(&mut self, node_id: u32, target: crate::types::PendingImageTarget,
        url: String, event: crate::types::PendingImageResult) {
        let tx = self.ensure_image_sender();
        let in_flight = self.doc.images_in_flight.clone();
        let wake = self.resource_wake.clone();
        let priority = self.selected_image_priority(node_id);
        let queued_profile = crate::profile::is_enabled()
            .then(|| (crate::profile::epoch(), std::time::Instant::now()));
        let task_url = url.clone();
        in_flight.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let handle = crate::spawn_image_resource_task_with_priority(priority, move || {
            if let Some((epoch, queued)) = queued_profile {
                let elapsed = queued.elapsed();
                crate::profile::record_for(epoch, crate::profile::Phase::ImageQueueWait, elapsed);
                crate::profile::record_resource_for(epoch, "image-queue", &url, "admission", 0, elapsed);
            }
            let in_flight = crate::ResourceInFlightGuard(in_flight);
            let _ = tx.send(event);
            drop(in_flight);
            if let Some(wake) = wake.as_ref() { wake(); }
        });
        self.queued_image_tasks.push((node_id, target, task_url, handle));
        self.image_priority_epoch = None;
    }

    /// Whether a scheduled cache-only image is gone: not in the decoded-image
    /// cache, not queued or decoding, and not failed.
    fn cache_only_image_evicted(&self, node_id: u32, target: crate::types::PendingImageTarget, url: &str) -> bool {
        if crate::cached_decoded_image_ready(url).is_some() || crate::images::cache::decode_in_flight(url)
            || self.doc.image_load_errors.iter().any(|(_, failed, failed_url, _)| *failed == target && failed_url == url)
        {
            return false;
        }
        let handles: Vec<_> = self.queued_image_tasks.iter()
            .filter(|(id, queued, queued_url, _)| *id == node_id && *queued == target && queued_url == url)
            .map(|(_, _, _, handle)| handle).collect();
        !crate::queued_resource_tasks(&handles).into_iter().any(|queued| queued)
    }

    fn prune_queued_image_tasks(&mut self) {
        if self.queued_image_tasks.is_empty() { return; }
        let handles: Vec<_> = self.queued_image_tasks.iter().map(|(_, _, _, handle)| handle).collect();
        let queued = crate::queued_resource_tasks(&handles);
        let mut index = 0;
        self.queued_image_tasks.retain(|_| {
            let keep = queued[index];
            index += 1;
            keep
        });
    }

    fn refresh_queued_image_priorities(&mut self) -> usize {
        let epoch = (self.doc.layout_generation, [self.doc.scroll_x.to_bits(),
            self.doc.scroll_y.to_bits(), self.viewport_w.to_bits(), self.viewport_h.to_bits()]);
        if self.image_priority_epoch == Some(epoch) { return 0; }
        self.image_priority_epoch = Some(epoch);
        self.prune_queued_image_tasks();
        let mut priorities = std::collections::HashMap::new();
        for (id, _, _, _) in &self.queued_image_tasks {
            priorities.entry(*id).or_insert_with(|| self.selected_image_priority(*id));
        }
        let updates: Vec<_> = self.queued_image_tasks.iter()
            .map(|(id, _, _, handle)| (handle, priorities[id])).collect();
        crate::reprioritize_resource_tasks(&updates);
        priorities.len()
    }

    fn image_priority_transform_samples_present(&self) -> bool {
        !self.queued_image_tasks.is_empty() && self.doc.animation_overrides.values().any(|samples|
            samples.iter().any(|(property, _)|
                crate::types::animation_runtime::animation_property_is_transform(property)))
    }

    fn refresh_image_priorities_after_transform_sample(&mut self, changed: bool, had_transforms: bool) -> usize {
        if changed && (had_transforms || self.image_priority_transform_samples_present()) {
            self.image_priority_epoch = None;
            return self.refresh_queued_image_priorities();
        }
        0
    }

    fn selected_image_priority(&self, node_id: u32) -> crate::ResourceTaskPriority {
        let Some(rect) = self.doc.get_bounding_client_rect(node_id) else {
            return crate::ResourceTaskPriority::Background;
        };
        if rect.w <= 0.0 || rect.h <= 0.0
            || ![rect.x, rect.y, rect.w, rect.h].iter().all(|value| value.is_finite())
        {
            // Discovery precedes layout. Speculative images may start fetching,
            // but must not consume the worker reserved for proven visible work.
            // The layout/scroll epoch refresh promotes them once bounds exist.
            return crate::ResourceTaskPriority::Background;
        }
        let viewport = crate::types::Rect::new(0.0, 0.0, self.viewport_w, self.viewport_h);
        if rect_intersects(rect, viewport) {
            crate::ResourceTaskPriority::Visible
        } else {
            crate::ResourceTaskPriority::Background
        }
    }

    fn resolve_streamed_image_source(&mut self, path: &[usize]) {
        let base = self.doc.base_url.clone();
        if let Some(parent_path) = path.split_last().map(|(_, parent)| parent)
            && let Some(parent) =
                crate::types::find_node_by_path_mut(&mut self.doc.root, parent_path)
            && parent.tag == "picture"
        {
            let source_matched = crate::html::resolve_picture_source_for_device_pixel_ratio(
                parent, &base, self.viewport_w, self.viewport_h, self.doc.device_pixel_ratio,
            );
            for image in parent.children.iter_mut().filter(|child| child.tag == "img") {
                // Match the canonical picture walk: an unmatched source leaves
                // selection to img, before layout consumes its resource inputs.
                if !source_matched {
                    crate::html::resolve_img_source_for_device_pixel_ratio(
                        image, &base, self.viewport_w, self.viewport_h, self.doc.device_pixel_ratio,
                    );
                }
                crate::html::apply_replaced_dimension_attributes(image);
            }
            if parent.children.iter().any(|image| image.layout.layout_dirty) {
                parent.has_dirty_layout_descendant = true;
                mark_layout_ancestors(&mut self.doc.root, parent_path);
            }
            return;
        }
        if let Some(node) = crate::types::find_node_by_path_mut(&mut self.doc.root, path) {
            crate::html::resolve_img_source_for_device_pixel_ratio(
                node, &base, self.viewport_w, self.viewport_h, self.doc.device_pixel_ratio,
            );
            crate::html::apply_replaced_dimension_attributes(node);
            if node.layout.layout_dirty {
                mark_layout_ancestors(&mut self.doc.root, path);
            }
        }
    }

    pub(crate) fn stop_media_playback(&mut self) {
        self.webm_playback.clear();
        self.video_tx = None;
        self.video_rx = None;
        self.scheduled_videos.clear();
        self.video_update_pending
            .store(false, std::sync::atomic::Ordering::Release);
        self.video_urgent_update_pending
            .store(false, std::sync::atomic::Ordering::Release);
        for state in self.doc.media_states.values_mut() {
            state.pending_video_frames.clear();
        }
    }

    pub(crate) fn resume_media_playback(&mut self) {
        self.schedule_unscheduled_document_videos();
    }

    fn poll_media_updates(
        &mut self,
        update: &mut FrameUpdate,
        max_updates: usize,
        max_time: std::time::Duration,
    ) -> (bool, bool) {
        let Some(rx) = &self.video_rx else { return (false, false); };
        if max_updates == 0 { return (false, false); }
        let start = std::time::Instant::now();
        self.video_update_pending.store(false, std::sync::atomic::Ordering::Release);
        let urgent = self.video_urgent_update_pending.swap(false, std::sync::atomic::Ordering::AcqRel);
        let mut consumed = false;
        let mut resource_requested_relayout = false;
        for _ in 0..max_updates {
            if (!max_time.is_zero() && start.elapsed() >= max_time)
                || self.doc.media_states.values().any(|state|
                    !state.paused && state.pending_video_frames.len() >= 8)
            {
                // A blocked producer cannot send another notification. Keep the
                // current one until clocks or a subsequent bounded drain progress.
                self.video_update_pending.store(true, std::sync::atomic::Ordering::Release);
                if urgent {
                    self.video_urgent_update_pending.store(true, std::sync::atomic::Ordering::Release);
                }
                return (consumed, resource_requested_relayout);
            }
            let Ok(arrival) = rx.try_recv() else {
                return (consumed, resource_requested_relayout);
            };
            consumed = true;
            // Source changes can reuse generation zero; authenticate the producing transport first.
            let arrival = match arrival {
                PendingVideoUpdate::ManagedFrames { node_id, generation, playback_identity, frames } => {
                    let valid = self.doc.media_current_src(node_id).is_some_and(|source|
                        self.webm_playback.get(&(node_id, source)).is_some_and(|playback|
                            std::sync::Arc::ptr_eq(&playback.control, &playback_identity)
                                && playback.control.generation() == generation));
                    if !valid { continue; }
                    PendingVideoUpdate::WebmFrames { node_id, generation, frames }
                }
                other => other,
            };
            match arrival {
                PendingVideoUpdate::Metadata { node_id, metadata } => {
                    if self.doc.media_apply_metadata(node_id, metadata) {
                        if self.doc.tag_name(node_id) == Some("video") {
                            resource_requested_relayout = true;
                        } else if let Some(rect) = video_paint_rect(&self.doc, node_id, self.viewport_h) {
                            self.needs_paint = true;
                            update.paint_only_display_list_rebuild = true;
                            update.paint_rects.push(rect);
                        }
                    }
                }
                PendingVideoUpdate::Frames { node_id, frames } => {
                    let needs_first_frame = self.doc.find_webcore(node_id)
                        .is_some_and(|node| node.image_data.is_none())
                        || self.doc.media_states.get(&node_id).is_some_and(|state|
                            state.startup_presentation.as_ref().is_some_and(|startup|
                                startup.pending && startup.preview.is_none()));
                    if self.doc.media_queue_video_frames(node_id, frames) {
                        if needs_first_frame {
                            if let Some(rect) = video_paint_rect(&self.doc, node_id, self.viewport_h) {
                                self.needs_paint = true;
                                update.paint_only_display_list_rebuild = true;
                                update.paint_rects.push(rect);
                            }
                        }
                    }
                }
                PendingVideoUpdate::WebmFrames { node_id, generation, frames } => {
                    if self.webm_playback.iter().any(|((id, _), playback)|
                        *id == node_id && playback.control.generation() == generation)
                    {
                        let first = self.doc.find_webcore(node_id)
                            .is_some_and(|node| node.image_data.is_none())
                            || self.doc.media_states.get(&node_id).is_some_and(|state|
                                state.startup_presentation.as_ref().is_some_and(|startup|
                                    startup.pending && startup.preview.is_none()));
                        if self.doc.media_queue_video_frames(node_id, frames) && first {
                            if let Some(rect) = video_paint_rect(&self.doc, node_id, self.viewport_h) {
                                self.needs_paint = true;
                                update.paint_only_display_list_rebuild = true;
                                update.paint_rects.push(rect);
                            }
                        }
                    }
                }
                PendingVideoUpdate::ManagedFrames { .. } => unreachable!("authenticated above"),
            }
        }
        // Reaching the item bound is not proof that the channel is empty.
        self.video_update_pending.store(true, std::sync::atomic::Ordering::Release);
        if urgent {
            self.video_urgent_update_pending.store(true, std::sync::atomic::Ordering::Release);
        }
        (consumed, resource_requested_relayout)
    }

    fn tick_streamed_media(&mut self, now: std::time::Instant) -> (bool, Vec<u32>) {
        let _profile = crate::profile::span(crate::profile::Phase::FrameMediaTick);
        let external_media_clocks = self.sync_webm_playback_controls();
        self.doc.tick_media_with_external_clocks(now, &external_media_clocks)
    }

    fn tick_streamed_media_with_pixels(
        &mut self, now: std::time::Instant,
    ) -> (bool, Vec<u32>, Vec<crate::renderer::CommittedPixelUpdate>, bool) {
        let _profile = crate::profile::span(crate::profile::Phase::FrameMediaTick);
        let external_media_clocks = self.sync_webm_playback_controls();
        self.doc.tick_media_with_external_clocks_and_pixels(now, &external_media_clocks)
    }

    pub(crate) fn poll_hidden_media(
        &mut self,
        max_updates: usize,
        max_time: std::time::Duration,
    ) -> bool {
        // Scoped host policy must not become a permanent per-node background override.
        let previous_hidden = self.media_host_hidden;
        self.media_host_hidden = true;
        self.sync_webm_playback_controls();
        let mut update = FrameUpdate::default();
        let (consumed, relayout) = self.poll_media_updates(&mut update, max_updates, max_time);
        self.pending_resource_relayout |= relayout;
        let (_, presented) = self.tick_streamed_media(std::time::Instant::now());
        self.needs_paint |= !presented.is_empty();
        self.media_host_hidden = previous_hidden;
        consumed || relayout || !presented.is_empty()
    }

    pub(crate) fn needs_media_progress(&self) -> bool {
        self.video_update_pending.load(std::sync::atomic::Ordering::Acquire)
            || self.video_urgent_update_pending.load(std::sync::atomic::Ordering::Acquire)
            || self.doc.media_states.values().any(|state| !state.paused && !state.ended)
    }

    /// Opt in before scheduling foreground video. Hosts without acknowledgments stay ungated.
    pub fn set_media_presentation_gating(&mut self, enabled: bool) {
        if self.media_presentation_gating == enabled { return; }
        self.media_presentation_gating = enabled;
        self.sync_webm_playback_controls();
    }

    /// Explicit hidden/offscreen playback policy; unknown initial geometry is not background.
    pub fn set_media_presentation_background(&mut self, node_id: u32, background: bool) -> bool {
        if self.doc.tag_name(node_id) != Some("video") {
            return false;
        }
        self.doc.media_paused(node_id);
        self.doc.media_states.get_mut(&node_id).unwrap().presentation_background = background;
        self.sync_webm_playback_controls();
        true
    }

    fn prepare_media_presentation_gate(&mut self, node_id: u32, source: &str) {
        if self.doc.tag_name(node_id) != Some("video") {
            return;
        }
        self.doc.media_paused(node_id);
        let known_offscreen = self.first_paint_done && !self.needs_layout
            && self.doc.find_webcore(node_id).is_some_and(|node| {
                let rect = node.layout.border_rect;
                !node.layout.layout_dirty && rect.w > 0.0 && rect.h > 0.0
                    && !rect_intersects(rect, Rect::new(self.doc.scroll_x, self.doc.scroll_y,
                        self.viewport_w, self.viewport_h))
            });
        let state = self.doc.media_states.get_mut(&node_id).unwrap();
        let enabled = self.media_presentation_gating && !self.media_host_hidden
            && !state.presentation_background && !known_offscreen;
        if state.startup_presentation.as_ref().is_none_or(|startup| startup.source != source) {
            state.startup_presentation = Some(crate::video::StartupPresentation {
                source: source.to_owned(), pending: enabled, preview: None,
            });
        } else if !enabled && let Some(startup) = state.startup_presentation.as_mut() {
            if startup.pending {
                startup.pending = false;
                startup.preview = None;
                state.last_tick = Some(std::time::Instant::now());
            }
        }
    }

    /// Read-only, best-effort diagnostics; worker atomics may advance between field reads.
    pub fn media_presentation_diagnostics(&self, node_id: u32) -> Option<MediaPresentationDiagnostics> {
        let state = self.doc.media_states.get(&node_id)?;
        let source = self.doc.media_current_src(node_id);
        let startup = state.startup_presentation.as_ref();
        let preview = startup.and_then(|startup| startup.preview.as_ref());
        let selected = self.doc.find_webcore(node_id).and_then(|node| node.image_data.as_ref());
        let playback = source.as_ref().and_then(|source|
            self.webm_playback.get(&(node_id, source.clone())));
        Some(MediaPresentationDiagnostics {
            startup_pending: startup.is_some_and(|startup| startup.pending),
            startup_preview_present: preview.is_some(),
            startup_preview_seek_revision: preview.map(|(revision, _)| *revision),
            startup_preview_matches_selected: preview.zip(selected)
                .is_some_and(|((_, preview), selected)| std::sync::Arc::ptr_eq(preview, selected)),
            startup_source_matches_current: startup.zip(source.as_ref())
                .is_some_and(|(startup, source)| startup.source == *source),
            selected_has_pixels: selected.is_some(),
            worker_current_time: playback.map(|playback| playback.control.time()),
            worker_generation: playback.map(|playback| playback.control.generation()),
            worker_paused: playback.map(|playback| playback.control.paused()),
            host_gating: self.media_presentation_gating,
            host_hidden: self.media_host_hidden,
            presentation_background: state.presentation_background,
        })
    }

    /// Snapshot only selected visible pixels, never queued decoder frames. Arc clones are cheap.
    pub fn video_startup_presentation_tokens(&self) -> Vec<MediaPresentationToken> {
        let mut tokens = Vec::new();
        for ((node_id, source), playback) in &self.webm_playback {
            let Some(state) = self.doc.media_states.get(node_id) else { continue; };
            let Some(startup) = state.startup_presentation.as_ref().filter(|startup|
                startup.pending && startup.source == *source) else { continue; };
            let Some((revision, pixels)) = &startup.preview else { continue; };
            if *revision != state.seek_revision
                || self.doc.media_current_src(*node_id).as_ref() != Some(source)
            { continue; }
            let Some(node) = self.doc.find_webcore(*node_id) else { continue; };
            let rect = node.layout.border_rect;
            let viewport = Rect::new(self.doc.scroll_x, self.doc.scroll_y, self.viewport_w, self.viewport_h);
            if !self.media_startup_picture_visible(*node_id)
                || rect.w <= 0.0 || rect.h <= 0.0 || !rect_intersects(rect, viewport)
                || !node.image_data.as_ref().is_some_and(|selected| std::sync::Arc::ptr_eq(selected, pixels))
            { continue; }
            tokens.push(MediaPresentationToken {
                node_id: *node_id, source: source.clone(), generation: playback.control.generation(),
                seek_revision: *revision, pixels: pixels.clone(),
                external_video_overlay: node.external_video_overlay,
                playback_identity: playback.control.clone(),
            });
        }
        tokens
    }

    fn media_startup_picture_visible(&self, node_id: u32) -> bool {
        fn visible(node: &crate::types::WebCore, id: u32, ancestors_paint: bool) -> bool {
            let paints = ancestors_paint && node.used_display() != crate::types::Display::None
                && node.style.effects.opacity > 0.0 && !node.skips_contents();
            if node.node_id == id {
                return paints && node.style.text.visibility;
            }
            paints && node.effective_children().iter().any(|child| visible(child, id, paints))
        }
        visible(&self.doc.root, node_id, true)
    }

    /// Call only after successful host submission of this token's selected picture.
    pub fn acknowledge_video_startup_presentation(&mut self, token: &MediaPresentationToken) -> bool {
        self.sync_webm_playback_controls();
        if self.doc.media_current_src(token.node_id).as_ref() != Some(&token.source) {
            return false;
        }
        let key = (token.node_id, token.source.clone());
        let Some(playback) = self.webm_playback.get(&key) else { return false; };
        if playback.control.generation() != token.generation
            || !std::sync::Arc::ptr_eq(&playback.control, &token.playback_identity)
        { return false; }
        if !self.media_startup_picture_visible(token.node_id) { return false; }
        let Some(node) = self.doc.find_webcore(token.node_id) else { return false; };
        if !node.image_data.as_ref().is_some_and(|pixels| std::sync::Arc::ptr_eq(pixels, &token.pixels))
        {
            return false;
        }
        let Some(state) = self.doc.media_states.get_mut(&token.node_id) else { return false; };
        if state.paused || state.ended || state.seek_revision != token.seek_revision {
            return false;
        }
        let Some(startup) = state.startup_presentation.as_mut() else { return false; };
        if !startup.pending || startup.source != token.source
            || !startup.preview.as_ref().is_some_and(|(revision, pixels)|
                *revision == token.seek_revision && std::sync::Arc::ptr_eq(pixels, &token.pixels))
        { return false; }
        startup.pending = false;
        startup.preview = None;
        state.last_tick = Some(std::time::Instant::now());
        self.doc.needs_animation_frame = true;
        self.sync_webm_playback_controls();
        true
    }

    fn sync_webm_playback_controls(&mut self) -> Vec<(u32, f32)> {
        let mut clocks = Vec::new();
        let keys: Vec<_> = self.webm_playback.keys().cloned().collect();
        for key in keys {
            let (node_id, url) = &key;
            if self.doc.media_current_src(*node_id).as_ref() != Some(url) {
                self.webm_playback.remove(&key);
                self.scheduled_videos.remove(&key);
                continue;
            }
            let looping = self.doc.media_loop(*node_id) == Some(true);
            let is_video = self.doc.tag_name(*node_id) == Some("video");
            let visible = !is_video || (crate::types::native_resource_is_rendered(&self.doc.root, *node_id)
                && (!self.first_paint_done || self.needs_layout
                    || self.media_visible_in_band(*node_id, retained_paint_band(&self.doc, self.viewport_h))));
            self.prepare_media_presentation_gate(*node_id, url);
            if let Some(state) = self.doc.media_states.get_mut(node_id) {
                let playback = self.webm_playback.get_mut(&key).unwrap();
                playback.control.set_video_visible(visible && !self.media_host_hidden);
                let gated = state.startup_presentation.as_ref().is_some_and(|startup| startup.pending);
                if playback.update_with_presentation_gate(
                    state.current_time,
                    state.paused,
                    state.muted,
                    state.volume,
                    looping,
                    state.playback_rate,
                    state.seek_revision,
                    gated,
                ) {
                    state.pending_video_frames.clear();
                }
                let duration = if looping && is_video {
                    None
                } else {
                    state.duration
                };
                if !gated && let Some(time) = playback.synchronize_audio_time(duration, looping) {
                    state.current_time = time;
                    clocks.push((*node_id, time));
                }
            }
        }
        clocks
    }

    fn schedule_unscheduled_document_videos(&mut self) {
        fn collect(node: &crate::types::WebCore, ids: &mut Vec<u32>) {
            #[cfg(test)]
            discovery_fusion_tests::visit(false);
            if matches!(node.tag.as_str(), "video" | "audio") {
                ids.push(node.node_id);
            }
            for child in &node.children {
                collect(child, ids);
            }
            if let Some(shadow) = &node.shadow_root {
                for child in &shadow.children {
                    collect(child, ids);
                }
            }
        }

        let mut ids = Vec::new();
        collect(&self.doc.root, &mut ids);
        self.schedule_document_videos(ids);
    }

    fn schedule_document_videos(&mut self, ids: Vec<u32>) {
        #[cfg(test)]
        {
            self.resource_discovery_calls.1 += 1;
            discovery_fusion_tests::media(&ids);
        }
        for node_id in ids {
            let Some(url) = self.doc.media_current_src(node_id) else {
                continue;
            };
            let container = self.doc.find_webcore(node_id).and_then(|node|
                crate::video::source_container(node, &url, &self.doc.base_url));
            let is_y4m = container == Some(crate::video::SourceContainer::Y4m);
            let is_mp4 = container == Some(crate::video::SourceContainer::Mp4);
            let is_webm = container == Some(crate::video::SourceContainer::Webm);
            let is_hls = container == Some(crate::video::SourceContainer::Hls);
            let is_wav = container == Some(crate::video::SourceContainer::Wav);
            let managed_stream = is_webm || is_mp4 || is_hls || is_wav;
            if self.doc.tag_name(node_id) == Some("audio") && !managed_stream {
                continue;
            }
            if self.doc.media_autoplay(node_id) == Some(true)
                && self.doc.media_paused(node_id) == Some(true)
                && (!managed_stream || !self.scheduled_videos.contains(&(node_id, url.clone())))
            {
                self.doc.media_play(node_id);
            }
            let preload_media =
                managed_stream && self.doc.media_preload(node_id).as_deref() != Some("none");
            if (self.doc.media_paused(node_id) != Some(false) && !preload_media)
                || !(is_y4m || managed_stream)
                || !self.scheduled_videos.insert((node_id, url.clone()))
            {
                continue;
            }
            let tx = self
                .video_tx
                .get_or_insert_with(|| {
                    let (tx, rx) = std::sync::mpsc::sync_channel(8);
                    self.video_rx = Some(rx);
                    tx
                })
                .clone();
            let wake = self.resource_wake.clone();
            let pending = self.video_update_pending.clone();
            let urgent = self.video_urgent_update_pending.clone();
            let should_loop = self.doc.media_loop(node_id) == Some(true);
            if managed_stream {
                self.prepare_media_presentation_gate(node_id, &url);
                if let Some(state) = self.doc.media_states.get_mut(&node_id)
                    && let Some(startup) = state.startup_presentation.as_mut()
                    && startup.pending
                {
                    startup.preview = None;
                    state.pending_video_frames.clear();
                }
                let time = self
                    .doc
                    .media_states
                    .get(&node_id)
                    .map_or(0.0, |state| state.current_time);
                let (mut playback, pcm) = crate::video::playback::Playback::new(time);
                if let Some(state) = self.doc.media_states.get(&node_id) {
                    playback.update_with_presentation_gate(
                        time,
                        state.paused,
                        state.muted,
                        state.volume,
                        should_loop,
                        state.playback_rate,
                        state.seek_revision,
                        state.startup_presentation.as_ref().is_some_and(|startup| startup.pending),
                    );
                }
                let control = playback.control.clone();
                self.webm_playback.insert((node_id, url.clone()), playback);
                let cache_dir = self.cache_dir.clone();
                std::thread::spawn(move || {
                    let source = std::sync::OnceLock::new();
                    let open = || -> Option<Box<dyn std::io::Read + Send>> {
                        if url.starts_with("http://") || url.starts_with("https://") {
                            source.get_or_init(|| crate::loading::media_stream::MediaStream::start(
                                url.clone(), cache_dir.as_deref(), control.clone()))
                                .as_ref().ok()?.reader().ok()
                        } else {
                            crate::loading::local_resource_path(&url).ok()
                                .and_then(|path| std::fs::File::open(path).ok())
                                .map(|file| Box::new(file) as _)
                        }
                    };
                    let emit = |sample, stop: &std::sync::atomic::AtomicBool| {
                        let update = match sample {
                            crate::video::playback::VideoUpdate::Metadata(metadata) => {
                                PendingVideoUpdate::Metadata { node_id, metadata }
                            }
                            crate::video::playback::VideoUpdate::Frame { generation, frame } => {
                                PendingVideoUpdate::ManagedFrames {
                                    node_id,
                                    generation,
                                    playback_identity: control.clone(),
                                    frames: vec![frame],
                                }
                            }
                        };
                        let first = matches!(update, PendingVideoUpdate::Metadata { .. });
                        let mut update = update;
                        loop {
                            if control.cancelled()
                                || stop.load(std::sync::atomic::Ordering::Acquire)
                            {
                                return false;
                            }
                            match try_send_webm_update(&tx, update, control.generation()) {
                                Ok(true) => break,
                                Ok(false) => return true,
                                Err(std::sync::mpsc::TrySendError::Full(value)) => {
                                    update = value;
                                    std::thread::sleep(std::time::Duration::from_millis(5));
                                }
                                Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                                    return false;
                                }
                            }
                        }
                        pending.store(true, std::sync::atomic::Ordering::Release);
                        if first {
                            urgent.store(true, std::sync::atomic::Ordering::Release);
                        }
                        if let Some(wake) = &wake {
                            wake();
                        }
                        true
                    };
                    if is_hls {
                        crate::video::playback::decode_hls(control.clone(), pcm, &url, emit);
                    } else if is_mp4 {
                        crate::video::playback::decode_mp4_url(control.clone(), pcm, &url, emit);
                    } else if is_wav {
                        crate::video::playback::decode_wav(control.clone(), pcm, open, emit);
                    } else {
                        crate::video::playback::decode_webm(control.clone(), pcm, open, emit);
                    }
                });
                continue;
            }
            std::thread::spawn(move || {
                use std::io::Read;

                let trace_start = std::env::var_os("WEBCORE_TRACE_VIDEO_DELIVERY")
                    .map(|_| std::time::Instant::now());

                let open = || -> Option<Box<dyn Read + Send>> {
                    if url.starts_with("http://") || url.starts_with("https://") {
                        let response = crate::http_client().get(&url).send().ok()?;
                        response
                            .status()
                            .is_success()
                            .then(|| Box::new(response) as _)
                    } else {
                        std::fs::File::open(&url)
                            .ok()
                            .map(|file| Box::new(file) as _)
                    }
                };
                let mut metadata_sent = false;
                let mut first_frame_sent = false;
                let mut bytes = [0u8; 16 * 1024];
                let mut loop_start = 0.0_f32;
                loop {
                    let Some(mut reader) = open() else { return };
                    let mut decoder: Box<dyn crate::video::backend::StreamingVideoDecoder> =
                        if is_mp4 {
                            Box::new(crate::video::mp4_video::Mp4VideoDecoder::new())
                        } else if is_webm {
                            Box::new(crate::video::webm::WebmVideoDecoder::new())
                        } else {
                            Box::new(crate::video::y4m::Y4mStream::new())
                        };
                    let mut last_frame_time = None;
                    loop {
                        let count = match reader.read(&mut bytes) {
                            Ok(0) => break,
                            Ok(count) => count,
                            Err(_) => return,
                        };
                        let mut input = Some(&bytes[..count]);
                        loop {
                            let decode_start = trace_start.map(|_| std::time::Instant::now());
                            let frames = match decoder.push(input.take().unwrap_or(&[])) {
                                Ok(frames) => frames,
                                Err(error) => {
                                    if let Some(start) = trace_start {
                                        eprintln!(
                                            "video decode error node={node_id} wall={:.3}: {error:?}",
                                            start.elapsed().as_secs_f64()
                                        );
                                    }
                                    return;
                                }
                            };
                            let decode_elapsed = decode_start.map(|start| start.elapsed());
                            if frames.is_empty()
                                && let (Some(start), Some(elapsed)) = (trace_start, decode_elapsed)
                                && elapsed >= std::time::Duration::from_millis(100)
                            {
                                eprintln!(
                                    "video reference decode node={node_id} wall={:.3} decode_ms={:.3}",
                                    start.elapsed().as_secs_f64(),
                                    elapsed.as_secs_f64() * 1000.0
                                );
                            }
                            if !metadata_sent {
                                if let Some(metadata) = decoder.metadata() {
                                    if tx
                                        .send(PendingVideoUpdate::Metadata { node_id, metadata })
                                        .is_err()
                                    {
                                        return;
                                    }
                                    metadata_sent = true;
                                    pending.store(true, std::sync::atomic::Ordering::Release);
                                    urgent.store(true, std::sync::atomic::Ordering::Release);
                                    if let Some(wake) = &wake {
                                        wake();
                                    }
                                }
                            }
                            for mut frame in frames {
                                last_frame_time = Some(frame.timestamp);
                                frame.timestamp += loop_start;
                                let timestamp = frame.timestamp;
                                let send_start = trace_start.map(|_| std::time::Instant::now());
                                if tx
                                    .send(PendingVideoUpdate::Frames {
                                        node_id,
                                        frames: vec![frame],
                                    })
                                    .is_err()
                                {
                                    return;
                                }
                                if let (Some(start), Some(decode_elapsed), Some(send_start)) =
                                    (trace_start, decode_elapsed, send_start)
                                {
                                    eprintln!(
                                        "video delivery node={node_id} wall={:.3} pts={timestamp:.3} decode_ms={:.3} channel_ms={:.3}",
                                        start.elapsed().as_secs_f64(),
                                        decode_elapsed.as_secs_f64() * 1000.0,
                                        send_start.elapsed().as_secs_f64() * 1000.0
                                    );
                                }
                                if !first_frame_sent {
                                    first_frame_sent = true;
                                    urgent.store(true, std::sync::atomic::Ordering::Release);
                                }
                                if let Some(wake) = &wake {
                                    pending.store(true, std::sync::atomic::Ordering::Release);
                                    wake();
                                } else {
                                    pending.store(true, std::sync::atomic::Ordering::Release);
                                }
                            }
                            if !decoder.has_buffered_samples() {
                                break;
                            }
                        }
                    }
                    if decoder.finish().is_err() || !should_loop {
                        return;
                    }
                    let pass_duration = decoder
                        .metadata()
                        .and_then(|metadata| metadata.duration)
                        .filter(|duration| duration.is_finite() && *duration > 0.0)
                        .or_else(|| last_frame_time.map(|time| time + 1.0 / 30.0));
                    let Some(pass_duration) = pass_duration else {
                        return;
                    };
                    loop_start += pass_duration;
                }
            });
        }
    }

    fn schedule_unscheduled_document_images(&mut self) {
        self.schedule_document_images::<false>();
    }

    fn schedule_unscheduled_document_resources(&mut self) {
        #[cfg(test)]
        if discovery_fusion_tests::legacy_enabled() {
            self.schedule_unscheduled_document_images();
            self.schedule_unscheduled_document_videos();
            return;
        }
        let media = self.schedule_document_images::<true>();
        self.schedule_document_videos(media);
    }

    fn schedule_document_images<const MEDIA: bool>(&mut self) -> Vec<u32> {
        #[cfg(test)]
        { self.resource_discovery_calls.0 += 1; }
        let content_changed = crate::types::reconcile_content_images(&mut self.doc.root, &self.doc.base_url);
        retire_image_request_keys(&mut self.scheduled_images, &content_changed, &["ContentImage"]);
        // Cascade/layout may already have reconciled the lane. Retire obsolete
        // request keys independently so A -> B -> A can reuse the shared cache.
        self.scheduled_images.retain(|key| {
            let Some(rest) = key.strip_prefix("ContentImage:#") else { return true; };
            let Some((id, url)) = rest.split_once(':') else { return true; };
            let Ok(id) = id.parse::<u32>() else { return true; };
            self.doc.find_webcore(id).and_then(|node| node.content_image.as_ref())
                .is_some_and(|image| image.source.as_ref() == url)
        });
        let changed = crate::html::reselect_image_sources_for_device_pixel_ratio(
            &mut self.doc.root, &self.doc.base_url, self.viewport_w, self.viewport_h,
            self.doc.device_pixel_ratio,
        );
        retire_image_request_keys(&mut self.scheduled_images, &changed, &["Element", "ElementFallback"]);
        fn image_source_is_known(node: &crate::types::WebCore) -> bool {
            !node.resolved_src.is_empty() || crate::html::image_fallback_source(node).is_some()
        }

        fn node_can_paint_resource(node: &crate::types::WebCore) -> bool {
            if matches!(node.used_display(), crate::types::Display::None) || !node.style.text.visibility {
                return false;
            }
            let rect = node.layout.border_rect;
            let has_layout = node.layout.last_containing_width > 0.0
                || node.layout.content_rect.w > 0.0
                || node.layout.content_rect.h > 0.0
                || node.layout.margin_rect.w > 0.0
                || node.layout.margin_rect.h > 0.0;
            if !has_layout || (rect.w > 0.0 && rect.h > 0.0) {
                return true;
            }
            // Intrinsic dimensions are unknown until decoding starts. An auto-sized
            // image can have zero width and height after its first layout.
            node.content_image.as_ref().is_some_and(|image|
                image.status == crate::types::ContentImageStatus::Pending && !image.source.is_empty())
                || node.is_image_element()
                && image_source_is_known(node)
                && (rect.w > 0.0 || (node.image_width == 0 && node.image_height == 0))
        }

        fn collect<const MEDIA: bool>(
            node: &crate::types::WebCore,
            base_url: &str,
            viewport_w: f32,
            viewport_h: f32,
            device_pixel_ratio: f32,
            path: &mut Vec<usize>,
            out: &mut Vec<(u32, Vec<usize>, crate::types::PendingImageTarget, String)>,
            media: &mut Vec<u32>,
            canvas_source: Option<u32>,
        ) {
            #[cfg(test)]
            discovery_fusion_tests::visit(true);
            if MEDIA && matches!(node.tag.as_str(), "video" | "audio") {
                media.push(node.node_id);
            }
            let media_descendants_start = media.len();
            // css-backgrounds-3 §2.11.1/§2.11.2: the canvas background's
            // source paints the whole canvas whatever its box size, so a
            // zero-height root (an empty body) still needs its images (WPT
            // compositing `root-element-background-image-transparency-*`).
            let can_paint_resource = node_can_paint_resource(node)
                || (canvas_source == Some(node.node_id) && node.style.text.visibility);
            if let Some(image) = node.content_image.as_ref() {
                if can_paint_resource && image.status == crate::types::ContentImageStatus::Pending
                    && !image.source.is_empty()
                {
                    out.push((node.node_id, path.clone(), crate::types::PendingImageTarget::ContentImage,
                        image.source.to_string()));
                }
                if can_paint_resource && let Some(document) = &image.svg_document {
                    for url in document.pending_external_resources(image.source.as_ref()) {
                        out.push((node.node_id, path.clone(), crate::types::PendingImageTarget::SvgReference, url));
                    }
                }
            }
            if can_paint_resource
                && node.content_image.is_none()
                && let Some(document) = &node.svg_document
            {
                for url in document.pending_external_resources(base_url) {
                    out.push((node.node_id, path.clone(),
                        crate::types::PendingImageTarget::SvgReference, url));
                }
            }
            if can_paint_resource && node.is_image_element() {
                let needs_request = node.native_image_needs_request();
                let fallback = crate::html::image_fallback_source(node)
                    .map(|src| crate::html::resolve_url(src, base_url));
                if needs_request && !node.resolved_src.is_empty() {
                    out.push((
                        node.node_id,
                        path.clone(),
                        crate::types::PendingImageTarget::Element,
                        node.resolved_src.clone(),
                    ));
                } else if needs_request && let Some(srcset) = crate::html::image_srcset_source(node)
                    && let Some(candidate) = crate::html::parse_srcset_url_for(
                        srcset,
                        node.attributes.get("sizes").map(String::as_str),
                        viewport_w,
                        viewport_h,
                        device_pixel_ratio,
                    )
                {
                    out.push((
                        node.node_id,
                        path.clone(),
                        crate::types::PendingImageTarget::Element,
                        crate::html::resolve_url(&candidate, base_url),
                    ));
                }
                if let Some(url) = fallback
                    && (node.resolved_src.is_empty() || node.resolved_src != url)
                    && (needs_request || (node.image_data.is_none() && node.svg_document.is_none()))
                {
                    out.push((
                        node.node_id,
                        path.clone(),
                        crate::types::PendingImageTarget::ElementFallback,
                        url,
                    ));
                }
            } else if can_paint_resource
                && node.tag == "video"
                && node.image_data.is_none()
                && let Some(poster) = node.attributes.get("poster")
            {
                out.push((
                    node.node_id,
                    path.clone(),
                    crate::types::PendingImageTarget::Element,
                    crate::html::resolve_url(poster, base_url),
                ));
            }
            if can_paint_resource
                && (!node.has_background_image(None)
                    || node.style.rare().background_image_set_source.is_some())
                && !node.style.background.background_image_url.is_empty()
            {
                let selected = node.style.background_image_url_for_dpr(device_pixel_ratio);
                out.push((
                    node.node_id,
                    path.clone(),
                    crate::types::PendingImageTarget::Background,
                    crate::html::resolve_url(&selected, base_url),
                ));
            }
            for (layer_index, layer) in node
                .style
                .rare()
                .additional_background_layers
                .iter()
                .enumerate()
            {
                if layer.image_url.is_empty() {
                    continue;
                }
                let loaded = node.has_background_image(Some(layer_index));
                if can_paint_resource && (!loaded || layer.image_set_source.is_some()) {
                    let selected = layer.image_url_for_dpr(device_pixel_ratio);
                    out.push((
                        node.node_id,
                        path.clone(),
                        crate::types::PendingImageTarget::BackgroundLayer(layer_index),
                        crate::html::resolve_url(&selected, base_url),
                    ));
                }
            }
            if can_paint_resource
                && (node
                    .mask_images
                    .as_ref()
                    .and_then(|images| images.has_for_source(0, node.style.mask_source_key(0)?).then_some(()))
                    .is_none()
                    || node.style.rare().mask_image_set_source.is_some())
                && !node.style.rare().mask_image_url.is_empty()
            {
                let selected = node.style.mask_image_url_for_dpr(device_pixel_ratio);
                if node.style.rare().mask_image_set_source.is_some()
                    || crate::images::same_document_mask_fragment(&selected, base_url).is_none() {
                    out.push((
                    node.node_id,
                    path.clone(),
                    crate::types::PendingImageTarget::Mask,
                    crate::html::resolve_url(&selected, base_url),
                    ));
                }
            }
            crate::push_shape_outside_image(node, base_url, path, out);
            if can_paint_resource {
                crate::push_first_line_images(node, base_url, path, device_pixel_ratio, out);
                crate::push_paint_inputs(node, base_url, path, device_pixel_ratio, out);
            }
            crate::push_cursor_images(node, base_url, path, device_pixel_ratio, out);
            for (layer_index, layer) in node.style.rare().additional_mask_images.iter().enumerate()
            {
                if !can_paint_resource || layer.url.is_empty() {
                    continue;
                }
                let loaded = node
                    .mask_images
                    .as_ref()
                    .and_then(|images| {
                        images.has_for_source(
                            layer_index + 1,
                            node.style.mask_source_key(layer_index + 1)?,
                        ).then_some(())
                    })
                    .is_some();
                if !loaded || layer.image_set_source.is_some() {
                    let selected = layer.url_for_dpr(device_pixel_ratio);
                    if layer.image_set_source.is_some()
                        || crate::images::same_document_mask_fragment(&selected, base_url).is_none() {
                        out.push((
                        node.node_id,
                        path.clone(),
                        crate::types::PendingImageTarget::MaskLayer(layer_index),
                        crate::html::resolve_url(&selected, base_url),
                        ));
                    }
                }
            }
            if let Some(shadow) = node.shadow_root.as_ref() {
                for child in &shadow.children {
                    collect::<MEDIA>(
                        child,
                        base_url,
                        viewport_w,
                        viewport_h,
                        device_pixel_ratio,
                        path,
                        out,
                        media,
                        canvas_source,
                    );
                }
            }
            let shadow_media_end = media.len();
            for (idx, child) in node.children.iter().enumerate() {
                path.push(idx);
                collect::<MEDIA>(
                    child,
                    base_url,
                    viewport_w,
                    viewport_h,
                    device_pixel_ratio,
                    path,
                    out,
                    media,
                    canvas_source,
                );
                path.pop();
            }
            // Image requests stay shadow-first. Media's original enumeration
            // is light-first, so reorder IDs only, never resource delivery.
            if MEDIA {
                let shadow_count = shadow_media_end - media_descendants_start;
                if shadow_count != 0 && media.len() != shadow_media_end {
                    media[media_descendants_start..].rotate_left(shadow_count);
                }
            }
        }

        let mut requests = Vec::new();
        let mut media = Vec::new();
        collect::<MEDIA>(
            &self.doc.root,
            &self.doc.base_url,
            self.viewport_w,
            self.viewport_h,
            self.doc.device_pixel_ratio,
            &mut Vec::new(),
            &mut requests,
            &mut media,
            crate::renderer::Renderer::canvas_background_source(&self.doc.root).map(|source| source.node_id),
        );
        crate::collect_detached_element_images(&self.doc, &mut requests);
        #[cfg(test)]
        discovery_fusion_tests::images(&requests);
        for (node_id, path, target, url) in requests {
            self.schedule_streamed_image(node_id, path, target, url);
        }
        media
    }

    /// Feed a chunk of HTML to the streaming parser.
    /// Returns resource hints (URLs to fetch in parallel).
    pub fn feed_html_chunk(
        &mut self,
        chunk: &[u8],
    ) -> Vec<(String, crate::html::streaming::ResourceKind)> {
        let _profile_html = crate::profile::span(crate::profile::Phase::HtmlParse);
        self.html_stream_complete = false;

        let parser = self.streaming_parser.get_or_insert_with(|| {
            crate::html::streaming::StreamingParser::new(&self.doc.base_url)
        });
        let mutations = parser.feed(chunk);
        drop(_profile_html);

        self.apply_streamed_mutations(&mutations, false)
    }

    /// Apply the source-order batch before exposing its connected script ID.
    /// Continue with an empty chunk after the script's realm yields control.
    pub(crate) fn feed_html_until_script(
        &mut self,
        chunk: &str,
    ) -> (Vec<(String, crate::html::streaming::ResourceKind)>, Option<u32>) {
        let profile_html = crate::profile::span(crate::profile::Phase::HtmlParse);
        self.html_stream_complete = false;
        let parser = self.streaming_parser.get_or_insert_with(|| {
            crate::html::streaming::StreamingParser::new(&self.doc.base_url)
        });
        let (mutations, script_path) = parser.feed_until_html_script(chunk);
        drop(profile_html);
        let hints = self.apply_streamed_mutations(&mutations, false);
        let script = script_path.and_then(|path| self.stream_node_ids.get(&path).copied());
        (hints, script)
    }

    #[cfg(test)]
    pub(crate) fn feed_preparsed_mutations(
        &mut self,
        mutations: &[crate::html::streaming::DomMutation],
    ) -> Vec<(String, crate::html::streaming::ResourceKind)> {
        // The worker owns the persistent insertion cursor and EOF flush.
        let mut pending = ReadyHtmlPostprocessing::default();
        let hints = self.feed_preparsed_mutations_ready(mutations, &mut pending);
        self.finish_ready_html_postprocessing(&mut pending);
        hints
    }

    pub(crate) fn feed_preparsed_mutations_ready(&mut self,
        mutations: &[crate::html::streaming::DomMutation], pending: &mut ReadyHtmlPostprocessing,
    ) -> Vec<(String, crate::html::streaming::ResourceKind)> {
        self.streaming_parser = None;
        self.html_stream_complete = false;
        self.apply_streamed_mutations_ready(mutations, true, pending)
    }

    fn invalidate_ready_html(&mut self, pending: &mut ReadyHtmlPostprocessing) {
        if !pending.invalidated {
            self.note_geometry_invalidation(crate::profile::Phase::GeometryRetireCauseHtml);
            self.mark_style_dirty();
            pending.invalidated = true;
            #[cfg(test)] { pending.invalidations += 1; }
        }
    }

    pub(crate) fn request_initial_body_cascade_ready(&mut self, pending: &mut ReadyHtmlPostprocessing) {
        self.body_geometry_committed = false;
        self.initial_body_cascade_pending = true;
        self.invalidate_ready_html(pending);
    }

    /// Record a streamed element's place in the `<svg>` nesting chain.
    fn note_streamed_svg_scope(&mut self, parent_id: u32, child_id: u32, tag: &str) {
        let outer = self.stream_svg_scope.get(&parent_id).copied();
        if tag == "svg" {
            if let Some(outer) = outer { self.stream_svg_outer.insert(child_id, outer); }
            self.stream_svg_scope.insert(child_id, child_id);
        } else if let Some(outer) = outer {
            self.stream_svg_scope.insert(child_id, outer);
        }
    }

    fn collect_ready_svg_ancestors(&self, path: &[usize], pending: &mut ReadyHtmlPostprocessing) {
        let Some(id) = self.stream_node_ids.get(path).copied() else { return; };
        let mut chain = Vec::new();
        let mut next = self.stream_svg_scope.get(&id).copied();
        while let Some(svg) = next {
            chain.push(svg);
            next = self.stream_svg_outer.get(&svg).copied();
        }
        #[cfg(test)] { pending.svg_ancestor_probes += 1 + chain.len(); }
        // Ancestor-first: every descendant records its SVG ancestors before
        // itself, including across events.
        for id in chain.into_iter().rev() {
            if self.doc.get_node(id).is_some_and(|node| node.tag == "svg")
                && pending.svg_ids.insert(id)
            {
                pending.svg_order.push(id);
            }
        }
    }

    pub(crate) fn finish_ready_html_postprocessing(&mut self, pending: &mut ReadyHtmlPostprocessing) {
        for id in pending.svg_order.drain(..) {
            if let Some(node) = self.doc.find_webcore_mut(id) {
                materialize_streamed_inline_svg(node);
                #[cfg(test)] { pending.materializations += 1; }
            }
        }
        // Parser insertions into these SVGs are materialized here, as a fresh
        // parse would; they need no script-mutation rebuild
        // (`Document::flush_svg_structure`).
        let materialized = &pending.svg_ids;
        self.doc.svg_structure_dirty.retain(|id| !materialized.contains(id));
        pending.svg_ids.clear();
    }

    fn apply_streamed_mutations(
        &mut self,
        mutations: &[crate::html::streaming::DomMutation],
        prepare_inline_on_worker: bool,
    ) -> Vec<(String, crate::html::streaming::ResourceKind)> {
        let mut pending = ReadyHtmlPostprocessing::default();
        let hints = self.apply_streamed_mutations_ready(mutations, prepare_inline_on_worker, &mut pending);
        self.finish_ready_html_postprocessing(&mut pending);
        hints
    }

    fn apply_streamed_mutations_ready(&mut self,
        mutations: &[crate::html::streaming::DomMutation], prepare_inline_on_worker: bool,
        pending: &mut ReadyHtmlPostprocessing,
    ) -> Vec<(String, crate::html::streaming::ResourceKind)> {
        let _profile_html_apply = crate::profile::span(crate::profile::Phase::HtmlApply);
        use crate::html::streaming::DomMutation;

        let mut resource_hints = Vec::new();
        let mut video_source_discovered = false;

        for mutation in mutations {
            match mutation {
                DomMutation::SetBaseUrl { url } => {
                    self.finish_ready_html_postprocessing(pending);
                    self.invalidate_ready_html(pending);
                    if self.doc.navigation_url.is_none() {
                        self.doc.navigation_url = Some(self.doc.base_url.clone());
                    }
                    self.doc.base_url.clone_from(url);
                }
                DomMutation::SetDocumentMode { doctype } => {
                    let previous_mode = self.doc.quirks;
                    self.doc.apply_streamed_doctype(doctype.as_ref());
                    if self.doc.quirks != previous_mode { self.invalidate_ready_html(pending); }
                }
                DomMutation::InsertElement {
                    parent_path,
                    path,
                    tag,
                    attributes,
                    parser_owned_stylesheet,
                } => {
                    if let Some(parent_id) = self.stream_node_ids.get(parent_path).copied() {
                        self.invalidate_ready_html(pending);
                        let child_id = self.doc.create_element(tag);
                        if *parser_owned_stylesheet && tag == "style" {
                            // Reserve/install through the normal streamed CSS publication
                            // route; DOM insertion must not create a second sheet slot.
                            self.doc.dynamic_style_slots.remove(&child_id);
                        }
                        self.doc.append_child(parent_id, child_id);
                        self.stream_node_ids.insert(path.clone(), child_id);
                        self.note_streamed_svg_scope(parent_id, child_id, tag);
                        self.collect_ready_svg_ancestors(path, pending);
                        for (name, value) in attributes {
                            self.doc.set_attribute(child_id, name, value);
                        }
                        // HTML §13.2.6.1: a template's children go into its
                        // content, so its path names the content fragment.
                        if tag == "template"
                            && let Some(content) = self.doc.parser_template_content(parent_id, child_id)
                        {
                            self.stream_node_ids.insert(path.clone(), content);
                        }
                        if tag == "meta" { self.doc.process_meta_pragma(child_id); }
                        if tag == "link"
                            && let Some(source) = crate::html::responsive_image_preload_source(
                                attributes, &self.doc.base_url, self.viewport_w,
                                self.viewport_h, self.doc.device_pixel_ratio,
                            )
                        {
                            crate::loading::preload_selected_image(
                                source,
                                self.cache_dir.clone(),
                            );
                        }
                        video_source_discovered |= tag == "video" || tag == "source";
                        let base_url = self.doc.base_url.clone();
                        if let Some(node) = self.doc.find_webcore_mut(child_id) {
                            crate::html::parser::HtmlParser::post_process_node(node, &base_url);
                        }
                        let image_element = self
                            .doc
                            .get_node(child_id)
                            .is_some_and(|node| node.is_image_element());
                        if image_element || tag == "video" {
                            let mut element_path = parent_path.clone();
                            if let Some(child_index) = self
                                .doc
                                .get_node(parent_id)
                                .and_then(|n| n.children.len().checked_sub(1))
                            {
                                element_path.push(child_index);
                                if image_element {
                                    self.resolve_streamed_image_source(&element_path);
                                    let source = crate::types::find_node_by_path_mut(
                                        &mut self.doc.root, &element_path,
                                    ).filter(|node| node.image_data.is_none())
                                        .map(|node| node.resolved_src.clone())
                                        .filter(|source| !source.is_empty());
                                    if let Some(source) = source {
                                        // Selected responsive sources can decode while styles
                                        // and geometry are still being prepared.
                                        let fallback = self.doc.find_webcore(child_id)
                                            .and_then(crate::html::image_fallback_source)
                                            .map(|url| crate::html::resolve_url(url, &base_url))
                                            .filter(|url| *url != source);
                                        self.schedule_streamed_image(child_id, element_path.clone(),
                                            crate::types::PendingImageTarget::Element, source);
                                        if let Some(fallback) = fallback {
                                            self.schedule_streamed_image(child_id, element_path,
                                                crate::types::PendingImageTarget::ElementFallback, fallback);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                DomMutation::SetRootAttributes { attributes } => {
                    if !attributes.is_empty() {
                        self.invalidate_ready_html(pending);
                        self.apply_streamed_root_attributes(attributes);
                    }
                }
                DomMutation::MergeBodyAttributes { attributes } => {
                    let target = self.doc.root.children.iter().find(|node| node.tag == "body")
                        .map(|body| (body.node_id, attributes.iter()
                            .filter(|(name, _)| !body.attributes.contains_key(name))
                            .collect::<Vec<_>>()));
                    if let Some((body_id, missing)) = target
                        && !missing.is_empty()
                    {
                        self.invalidate_ready_html(pending);
                        for (name, value) in missing { self.doc.set_attribute(body_id, name, value); }
                        self.mark_style_dirty();
                        self.engine.invalidate_cascade();
                    }
                }
                DomMutation::AppendTextContinuation { parent_path, text } => {
                    if !text.is_empty()
                        && let Some(parent_id) = self.stream_node_ids.get(parent_path).copied()
                        && let Some(text_id) = self.doc.get_node(parent_id)
                            .and_then(|parent| parent.children.last())
                            .filter(|child| child.tag == "#text").map(|child| child.node_id)
                    {
                        self.invalidate_ready_html(pending);
                        self.doc.append_data(text_id, text);
                        self.collect_ready_svg_ancestors(parent_path, pending);
                    }
                }
                DomMutation::AppendComment { parent_path, text } => {
                    if let Some(parent_id) = self.stream_node_ids.get(parent_path).copied() {
                        self.invalidate_ready_html(pending);
                        let child_id = self.doc.create_comment(text);
                        self.doc.append_child(parent_id, child_id);
                    }
                }
                DomMutation::AppendText { parent_path, text } => {
                    if !text.is_empty()
                        && let Some(parent_id) = self.stream_node_ids.get(parent_path).copied()
                        && self.doc.tag_name(parent_id) == Some("script")
                    {
                        // A script's source: in the DOM, never rendered.
                        self.doc.append_raw_text_child(parent_id, text);
                    } else if !text.is_empty()
                        && let Some(parent_id) = self.stream_node_ids.get(parent_path).copied()
                    {
                        self.invalidate_ready_html(pending);
                        let child_id = self.doc.create_text_node(text);
                        self.doc.append_child(parent_id, child_id);
                        self.collect_ready_svg_ancestors(parent_path, pending);
                    }
                }
                DomMutation::AddStylesheet { css, media, owner_path, .. } => {
                    self.invalidate_ready_html(pending);
                    let slot = self.doc.document_stylesheets.len();
                    // The owner first: the sheet scopes a prelude-less
                    // `@scope` to its parent as it is added.
                    if let Some(owner) = owner_path.as_ref()
                        .and_then(|path| self.stream_node_ids.get(path)).copied()
                        .filter(|id| self.doc.get_node(*id).is_some_and(|node| node.tag == "style"))
                    {
                        self.doc.dynamic_style_slots.insert(owner, Some(slot));
                    }
                    if prepare_inline_on_worker {
                        self.doc.reserve_streamed_inline_stylesheet(css.clone(), media.clone());
                    } else if self
                        .doc
                        .add_streamed_inline_stylesheet(css.clone(), media.clone())
                    {
                        self.engine.invalidate_cascade();
                    }
                }
                DomMutation::TitleChanged { title } => {
                    self.finish_ready_html_postprocessing(pending);
                    self.doc.title = title.clone();
                    self.callbacks.on_title_changed(title);
                }
                DomMutation::StylesheetHint { url, media } => {
                    self.invalidate_ready_html(pending);
                    self.doc
                        .linked_stylesheets
                        .push((url.clone(), media.clone()));
                    let slot_idx = self.doc.document_stylesheets.len();
                    self.doc
                        .document_stylesheets
                        .push(crate::types::DocumentStylesheet::Linked {
                            href: url.clone(),
                            media: media.clone(),
                        });
                    self.schedule_streamed_stylesheet(slot_idx, url.clone(), media.clone());
                    resource_hints.push((
                        url.clone(),
                        crate::html::streaming::ResourceKind::Stylesheet,
                    ));
                }
                DomMutation::ResourceHint { kind, url } => {
                    resource_hints.push((url.clone(), kind.clone()));
                }
                _ => {}
            }
        }

        if video_source_discovered {
            self.schedule_unscheduled_document_videos();
        }
        if prepare_inline_on_worker {
            self.schedule_pending_inline_stylesheets();
        }

        resource_hints
    }

    /// Signal that all HTML data has been received.
    pub fn finish_loading(&mut self) {
        if let Some(mut parser) = self.streaming_parser.take() {
            let mutations = {
                let _profile_html = crate::profile::span(crate::profile::Phase::HtmlParse);
                parser.finish()
            };
            self.apply_streamed_mutations(&mutations, false);
        }
        self.stream_node_ids.clear();
        self.stream_svg_scope.clear();
        self.stream_svg_outer.clear();
        let post_process_changed = crate::html::finalize_streamed_tree(
            &mut self.doc.root, &self.doc.base_url);
        self.html_stream_complete = true;
        // The bounded stylesheet poll retires this sender after draining its queue.
        if self.doc.pending_images.is_none()
            && self
                .doc
                .images_in_flight
                .load(std::sync::atomic::Ordering::SeqCst)
                == 0
        {
            self.image_tx = None;
        }
        if post_process_changed {
            self.note_geometry_invalidation(crate::profile::Phase::GeometryRetireCauseHtml);
            self.mark_style_dirty();
        }
        self.callbacks.on_load_complete();
    }

    // ═══════════════════════════════════════════════════════════════════════════
    // Performance — measure and report rendering pipeline timing
    // ═══════════════════════════════════════════════════════════════════════════

    /// Enable performance tracking. Call before update_frame().
    pub fn enable_perf(&mut self) {
        crate::layout::perf::enable();
    }

    /// Disable performance tracking.
    pub fn disable_perf(&mut self) {
        crate::layout::perf::disable();
    }

    /// Get performance counters from the last update_frame().
    pub fn perf_counters(&self) -> crate::layout::perf::PerfCounters {
        crate::layout::perf::counters()
    }

    /// Print a perf summary to stderr.
    pub fn print_perf(&self) {
        let c = crate::layout::perf::counters();
        if c.layout_calls > 0 || c.layout_ms > 0.0 {
            eprintln!("[perf] {}", c.summary());
        }
    }
}

fn animation_overrides_are_transform_only(
    overrides: &std::collections::HashMap<u32, Vec<(String, String)>>,
) -> bool {
    !overrides.is_empty()
        && overrides.values().all(|props| {
            !props.is_empty()
                && props.iter().all(|(prop, _)| {
                    crate::types::animation_runtime::animation_property_is_transform(prop)
                })
        })
}

fn retained_paint_band(doc: &Document, viewport_h: f32) -> crate::types::Rect {
    crate::renderer::retained_paint_band_for_doc(doc, doc.viewport_w, viewport_h)
}

fn rect_intersects(a: crate::types::Rect, b: crate::types::Rect) -> bool {
    a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y
}

#[cfg(test)]
mod visible_input_hover_noop_discovery_tests {
    use super::*;

    fn fixture() -> EngineFrame {
        let mut frame = EngineFrame::new(crate::parse_html(
            "<style>body{margin:0;background:white}.row{display:flex;width:160px;height:30px}\
            .row:hover{background:blue}.row span{display:block;width:80px;height:30px}\
            #peer{width:70px;height:25px;background:red}</style>\
            <div class=row id=row><span id=a></span><span id=b></span></div><div id=peer></div>"),
            320.0, 240.0);
        frame.update_frame();
        frame.doc.hovered_box = frame.doc.get_element_by_id("row").unwrap();
        frame.doc.hover_changed = true;
        frame.update_frame();
        assert!(!frame.doc.style_dirty && !frame.doc.has_dirty_layout());
        frame.resource_discovery_calls = (0, 0);
        frame
    }

    fn move_to(frame: &mut EngineFrame, name: &str) {
        let id = frame.doc.get_element_by_id(name).unwrap();
        let rect = frame.doc.get_bounding_client_rect(id).unwrap();
        frame.doc.process_pointer_motion((rect.x + 4.0, rect.y + 4.0));
        assert_eq!(frame.doc.hovered_box, id);
        assert!(frame.doc.hover_changed);
    }

    fn assert_canonical(frame: &mut EngineFrame, scale: f32, tiled: bool) {
        let mut canonical = EngineFrame::new(frame.doc.clone(), 320.0, 240.0);
        canonical.doc.style_dirty = true;
        canonical.engine.invalidate_cascade();
        canonical.update_frame();
        let mut pending = vec![&frame.doc.root];
        while let Some(node) = pending.pop() {
            if node.node_id != 0 && node.tag != "anonymous-block" {
                let expected = canonical.doc.get_node(node.node_id).unwrap();
                assert_eq!(node.style.as_ref(), expected.style.as_ref(), "style {}", node.node_id);
                assert_eq!(node.layout.border_rect, expected.layout.border_rect, "border {}", node.node_id);
                assert_eq!(node.layout.content_rect, expected.layout.content_rect, "content {}", node.node_id);
                assert_eq!(node.layout.margin_rect, expected.layout.margin_rect, "margin {}", node.node_id);
            }
            pending.extend(&node.children);
        }
        assert_eq!(frame.doc.cached_scroll_width(), canonical.doc.cached_scroll_width());
        assert_eq!(frame.doc.cached_scroll_height(), canonical.doc.cached_scroll_height());
        let mut actual_renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        let mut expected_renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false));
        actual_renderer.use_tiles = tiled;
        expected_renderer.use_tiles = tiled;
        let mut actual = tiny_skia::Pixmap::new((320.0 * scale) as u32, (240.0 * scale) as u32).unwrap();
        let mut expected = actual.clone();
        actual_renderer.render_in_viewport(&mut frame.doc, &mut actual, scale, Some((320.0, 240.0)));
        expected_renderer.render_in_viewport(&mut canonical.doc, &mut expected, scale, Some((320.0, 240.0)));
        assert_eq!(actual.data(), expected.data(), "pixels DPR={scale} tiled={tiled}");
    }

    #[test]
    fn visible_input_hover_noop_discovery_repeated_row_motion_matches_canonical() {
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                let mut frame = fixture();
                frame.set_device_pixel_ratio(scale);
                frame.update_frame();
                frame.resource_discovery_calls = (0, 0);
                let generation = frame.doc.layout_generation;
                for name in ["a", "b", "a", "b"] {
                    move_to(&mut frame, name);
                    let update = frame.update_frame_detailed_with_visible_input_priority();
                    assert!(frame.engine.last_layout_was_hover_noop);
                    assert!(update.hover_paint_unchanged);
                    assert!(!update.changed && !update.rebuild_display_list);
                    assert_eq!(frame.engine.layout_call_count(), 0);
                    assert_eq!(frame.doc.layout_generation, generation);
                    assert_eq!(frame.resource_discovery_calls, (0, 0));
                    assert_canonical(&mut frame, scale, tiled);
                }
            }
        }
    }

    #[test]
    fn visible_input_hover_noop_discovery_keeps_mutation_density_and_resource_fallbacks() {
        for change in ["normal", "hover-style", "style", "native", "density", "resource", "font", "animation"] {
            let mut frame = fixture();
            move_to(&mut frame, if change == "hover-style" { "peer" } else { "a" });
            match change {
                "style" => {
                    let id = frame.doc.get_element_by_id("peer").unwrap();
                    frame.set_attribute(id, "style", "width:90px;background:green");
                }
                "native" => {
                    frame.doc.native_state_dirty = true;
                    frame.doc.native_state_geometry_reusable = false;
                }
                "density" => { assert!(frame.set_device_pixel_ratio(2.0)); }
                "resource" => {
                    frame.pending_resource_relayout = true;
                    frame.pending_resource_restyle = true;
                    frame.pending_resource_targeted_restyle = true;
                }
                "font" => { frame.geometry_font_commit_pending = true; }
                "animation" => { frame.doc.needs_animation_frame = true; }
                "normal" | "hover-style" => {}
                _ => unreachable!(),
            }
            if change == "normal" {
                frame.update_frame_detailed();
            } else {
                frame.update_frame_detailed_with_visible_input_priority();
            }
            assert_eq!(frame.resource_discovery_calls, (1, 1), "{change}");
            assert!(!frame.pending_density_reselection, "{change}");
            assert_canonical(&mut frame, if change == "density" { 2.0 } else { 1.0 }, false);
        }
    }

    #[test]
    fn visible_input_hover_noop_discovery_retains_pending_stylesheet_delivery() {
        let mut frame = fixture();
        let url = "https://example.test/late.css".to_string();
        let slot = frame.doc.document_stylesheets.len();
        frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: url.clone(), media: String::new(),
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("#peer{background:green}");
        tx.send((slot, url, sheet, String::new()).into()).unwrap();
        drop(tx);
        frame.doc.pending_stylesheets = Some(rx);
        move_to(&mut frame, "a");
        frame.update_frame_detailed_with_visible_input_priority();
        assert!(frame.engine.last_layout_was_hover_noop);
        assert_eq!(frame.resource_discovery_calls, (1, 1));
        assert!(frame.doc.pending_stylesheets.is_some());
        assert!(!frame.doc.loaded_stylesheet_slots.contains_key(&slot));
        frame.update_frame_detailed();
        assert!(frame.doc.loaded_stylesheet_slots.contains_key(&slot));
        assert_eq!(frame.doc.get_node(frame.doc.get_element_by_id("peer").unwrap()).unwrap()
            .style.background.background_color, crate::Color::rgb(0, 128, 0));
        assert_canonical(&mut frame, 1.0, false);
    }

    #[test]
    fn visible_input_hover_noop_discovery_schedules_independent_image_and_media_sources() {
        for media in [false, true] {
            let mut frame = fixture();
            let body = frame.doc.query_selector("body").unwrap();
            let id = frame.doc.create_element(if media { "video" } else { "img" });
            frame.doc.set_attribute(id, "width", "20");
            frame.doc.set_attribute(id, "height", "20");
            frame.doc.set_attribute(id, "src", if media {
                "file:///nonexistent-hover-discovery.y4m"
            } else { "file:///nonexistent-hover-discovery.png" });
            if media { frame.doc.set_attribute(id, "preload", "none"); }
            frame.doc.append_child(body, id);
            if media { assert!(frame.doc.media_play(id)); }
            move_to(&mut frame, "a");
            frame.update_frame_detailed_with_visible_input_priority();
            assert_eq!(frame.resource_discovery_calls, (1, 1), "media={media}");
            if media {
                assert_eq!(frame.doc.media_current_src(id).as_deref(),
                    Some("/nonexistent-hover-discovery.y4m"));
                assert!(frame.scheduled_videos.contains(&(id,
                    "/nonexistent-hover-discovery.y4m".into())));
            } else {
                assert!(frame.scheduled_images.iter().any(|key|
                    key.contains("nonexistent-hover-discovery.png")));
            }
        }
    }
}

#[cfg(test)]
mod media_startup_presentation_tests {
    use super::*;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn fixture(gated: bool, tag: &str) -> (EngineFrame, u32) {
        let mut frame = EngineFrame::new(crate::html::parse_html(&format!(
            "<{tag} id=movie src=queued-frames preload=none></{tag}>")), 320.0, 180.0);
        frame.set_media_presentation_gating(gated);
        let id = frame.doc.get_element_by_id("movie").unwrap();
        frame.doc.media_play(id);
        install_playback(&mut frame, id);
        frame.doc.find_webcore_mut(id).unwrap().layout.border_rect = Rect::new(0.0, 0.0, 80.0, 60.0);
        (frame, id)
    }

    fn install_playback(frame: &mut EngineFrame, id: u32) {
        let source = frame.doc.media_current_src(id).unwrap();
        let time = frame.doc.media_states[&id].current_time;
        let (playback, _pcm) = crate::video::playback::Playback::new(time);
        if let Some(startup) = frame.doc.media_states.get_mut(&id).unwrap().startup_presentation.as_mut()
            && startup.pending
        {
            startup.preview = None;
        }
        frame.webm_playback.insert((id, source), playback);
        frame.sync_webm_playback_controls();
    }

    #[test]
    fn video_decode_visibility_tracks_viewport_without_pausing_playback() {
        let mut frame = EngineFrame::new(crate::html::parse_html(
            "<style>body{margin:0;height:100200px}video{width:80px;height:60px}</style>\
             <video id=movie src=queued-frames preload=none></video>"),320.0,180.0);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("movie").unwrap();
        frame.doc.media_play(id);
        install_playback(&mut frame, id);
        frame.first_paint_done = true;
        frame.needs_layout = false;
        let source = frame.doc.media_current_src(id).unwrap();
        let control = frame.webm_playback[&(id,source)].control.clone();
        frame.sync_webm_playback_controls();
        assert!(control.video_visible());
        frame.doc.find_webcore_mut(id).unwrap().layout.border_rect.y = 100_000.0;
        frame.sync_webm_playback_controls();
        assert!(!control.video_visible());
        assert!(!control.paused());
        frame.doc.scroll_y = 100_000.0;
        frame.sync_webm_playback_controls();
        assert!(control.video_visible());
    }

    fn preview(frame: &mut EngineFrame, id: u32, timestamp: f32, red: u8) {
        assert!(frame.doc.media_queue_video_frames(id, vec![crate::video::VideoFrame {
            presentation_size: None, width: 1, height: 1,
            rgba: Arc::new(vec![red, 0, 0, 255]), timestamp,
        }]));
    }

    #[test]
    fn delayed_startup_holds_document_and_worker_until_submission_ack() {
        let (mut frame, id) = fixture(true, "video");
        preview(&mut frame, id, 0.0, 19);
        let token = frame.video_startup_presentation_tokens().pop().unwrap();
        assert!(Arc::ptr_eq(&token.pixels, frame.doc.find_webcore(id).unwrap().image_data.as_ref().unwrap()));
        let now = Instant::now();
        frame.doc.tick_media_with_external_clocks(now + Duration::from_secs(5), &[(id, 5.0)]);
        assert_eq!(frame.doc.media_states[&id].current_time, 0.0);
        let playback = frame.webm_playback.values().next().unwrap();
        assert!(playback.control.paused());
        assert_eq!(playback.control.time(), 0.0);
        assert!(frame.acknowledge_video_startup_presentation(&token));
        assert!(!frame.webm_playback.values().next().unwrap().control.paused());
        assert!(frame.webm_playback.values().next().unwrap().control.time() < 0.5);
        assert!(!frame.acknowledge_video_startup_presentation(&token));
        frame.doc.media_pause(id);
        frame.sync_webm_playback_controls();
        frame.doc.media_play(id);
        frame.doc.media_set_current_time(id, 3.0);
        frame.sync_webm_playback_controls();
        assert!(!frame.doc.media_states[&id].startup_presentation.as_ref().unwrap().pending);
        assert!(!frame.webm_playback.values().next().unwrap().control.paused());
    }

    #[test]
    fn startup_diagnostics_distinguish_missing_replaced_and_matching_selected_pixels() {
        let (mut frame, id) = fixture(true, "video");
        let before = frame.media_presentation_diagnostics(id).unwrap();
        assert!(before.startup_pending);
        assert!(!before.startup_preview_present);
        assert!(!before.selected_has_pixels);
        assert_eq!(before.worker_current_time, Some(0.0));
        assert_eq!(before.worker_generation, Some(0));
        assert_eq!(before.worker_paused, Some(true));
        preview(&mut frame, id, 0.0, 1);
        let selected = frame.media_presentation_diagnostics(id).unwrap();
        assert!(selected.startup_preview_present && selected.startup_preview_matches_selected);
        assert_eq!(selected.startup_preview_seek_revision, Some(0));
        frame.doc.find_webcore_mut(id).unwrap().image_data = None;
        let erased = frame.media_presentation_diagnostics(id).unwrap();
        assert!(erased.startup_pending && erased.startup_preview_present);
        assert!(!erased.selected_has_pixels);
        assert!(!erased.startup_preview_matches_selected);
        frame.doc.find_webcore_mut(id).unwrap().image_data = Some(Arc::new(vec![8, 0, 0, 255]));
        let replaced = frame.media_presentation_diagnostics(id).unwrap();
        assert!(replaced.selected_has_pixels);
        assert!(!replaced.startup_preview_matches_selected);
        frame.doc.set_attribute(id, "src", "replacement-source");
        let source_changed = frame.media_presentation_diagnostics(id).unwrap();
        assert!(!source_changed.startup_source_matches_current);
        assert_eq!(source_changed.worker_current_time, None);
        assert_eq!(source_changed.worker_generation, None);
        assert_eq!(source_changed.worker_paused, None);
    }

    #[test]
    fn startup_ack_rejects_stale_pixels_generation_seek_and_paused_intent() {
        let (mut frame, id) = fixture(true, "video");
        preview(&mut frame, id, 0.0, 1);
        let token = frame.video_startup_presentation_tokens().pop().unwrap();
        let mut stale = token.clone();
        stale.generation += 1;
        assert!(!frame.acknowledge_video_startup_presentation(&stale));
        stale = token.clone();
        stale.pixels = Arc::new((*token.pixels).clone());
        assert!(!frame.acknowledge_video_startup_presentation(&stale));
        frame.doc.media_pause(id);
        assert!(!frame.acknowledge_video_startup_presentation(&token));
        frame.doc.media_play(id);
        frame.doc.media_set_playback_rate(id, 2.0);
        frame.doc.media_set_current_time(id, 6.0);
        assert!(frame.video_startup_presentation_tokens().is_empty());
        assert!(!frame.acknowledge_video_startup_presentation(&token));
        preview(&mut frame, id, 6.0, 2);
        let next = frame.video_startup_presentation_tokens().pop().unwrap();
        assert_eq!(next.seek_revision, token.seek_revision + 1);
        assert_eq!(next.generation, token.generation + 1);
        assert!(frame.acknowledge_video_startup_presentation(&next));
        assert_eq!(frame.doc.media_states[&id].playback_rate, 2.0);
        let playback = frame.webm_playback.values().next().unwrap();
        assert!(playback.control.time() >= 6.0 && playback.control.time() < 6.5);
    }

    #[test]
    fn startup_tokens_reject_source_and_playback_instance_replacement() {
        let (mut frame, id) = fixture(true, "video");
        preview(&mut frame, id, 0.0, 1);
        let token = frame.video_startup_presentation_tokens().pop().unwrap();
        install_playback(&mut frame, id);
        assert!(!frame.acknowledge_video_startup_presentation(&token));
        frame.doc.set_attribute(id, "src", "replacement-frames");
        assert!(!frame.acknowledge_video_startup_presentation(&token));
        install_playback(&mut frame, id);
        assert!(frame.video_startup_presentation_tokens().is_empty());
        preview(&mut frame, id, 0.0, 2);
        let next = frame.video_startup_presentation_tokens().pop().unwrap();
        assert_ne!(next.source, token.source);
        assert!(frame.acknowledge_video_startup_presentation(&next));
    }

    #[test]
    fn startup_preview_rejects_old_source_worker_arrival_with_same_generation() {
        let (mut frame, id) = fixture(true, "video");
        let old = frame.webm_playback.values().next().unwrap().control.clone();
        frame.doc.set_attribute(id, "src", "new-source");
        install_playback(&mut frame, id);
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        frame.video_rx = Some(rx);
        tx.send(PendingVideoUpdate::ManagedFrames {
            node_id: id, generation: old.generation(), playback_identity: old,
            frames: vec![crate::video::VideoFrame {
                presentation_size: None, width: 1, height: 1,
                rgba: Arc::new(vec![99, 0, 0, 255]), timestamp: 0.0,
            }],
        }).unwrap();
        frame.poll_media_updates(&mut FrameUpdate::default(), 1, Duration::ZERO);
        assert!(frame.doc.find_webcore(id).unwrap().image_data.is_none());
        assert!(frame.video_startup_presentation_tokens().is_empty());
    }

    #[test]
    fn startup_default_audio_background_and_known_offscreen_bypass() {
        for (gated, tag) in [(false, "video"), (true, "audio")] {
            let (frame, _) = fixture(gated, tag);
            assert!(!frame.webm_playback.values().next().unwrap().control.paused());
        }
        let (mut frame, id) = fixture(true, "video");
        frame.doc.find_webcore_mut(id).unwrap().layout.border_rect = Rect::new(0.0, 900.0, 80.0, 60.0);
        frame.sync_webm_playback_controls();
        assert!(frame.webm_playback.values().next().unwrap().control.paused(), "unknown initial geometry stays gated");
        frame.first_paint_done = true;
        frame.needs_layout = false;
        frame.doc.find_webcore_mut(id).unwrap().layout.layout_dirty = false;
        frame.sync_webm_playback_controls();
        assert!(!frame.webm_playback.values().next().unwrap().control.paused());
        frame.doc.find_webcore_mut(id).unwrap().layout.border_rect.y = 0.0;
        frame.sync_webm_playback_controls();
        assert!(!frame.doc.media_states[&id].startup_presentation.as_ref().unwrap().pending);
        let (mut frame, id) = fixture(true, "video");
        assert!(frame.set_media_presentation_background(id, true));
        assert!(!frame.webm_playback.values().next().unwrap().control.paused());
    }

    #[test]
    fn hidden_host_bypass_does_not_disable_new_foreground_source_gate() {
        let (mut frame, id) = fixture(true, "video");
        frame.poll_hidden_media(0, Duration::ZERO);
        assert!(!frame.media_host_hidden);
        assert!(!frame.doc.media_states[&id].presentation_background);
        assert!(!frame.webm_playback.values().next().unwrap().control.paused());
        frame.doc.set_attribute(id, "src", "foreground-replacement");
        install_playback(&mut frame, id);
        assert!(frame.webm_playback.values().next().unwrap().control.paused());
        assert!(frame.doc.media_states[&id].startup_presentation.as_ref().unwrap().pending);
    }

    #[test]
    fn invisible_or_unknown_selected_video_has_no_startup_token() {
        let (mut frame, id) = fixture(true, "video");
        preview(&mut frame, id, 0.0, 1);
        assert_eq!(frame.video_startup_presentation_tokens().len(), 1);
        for mode in 0..4 {
            let node = frame.doc.find_webcore_mut(id).unwrap();
            let style = Arc::make_mut(&mut node.style);
            style.box_.display = if mode == 0 { crate::types::Display::None } else { crate::types::Display::Block };
            style.text.visibility = mode != 1;
            style.effects.opacity = if mode == 2 { 0.0 } else { 1.0 };
            node.layout.border_rect.w = if mode == 3 { 0.0 } else { 80.0 };
            assert!(frame.video_startup_presentation_tokens().is_empty());
        }
    }
}

fn video_paint_rect(doc: &Document, id: u32, viewport_h: f32) -> Option<crate::types::Rect> {
    crate::types::rendered_native_resource_rect(&doc.root, id, retained_paint_band(doc, viewport_h))
}

fn node_id_at_path(root: &crate::types::WebCore, path: &[usize]) -> Option<u32> {
    find_node_by_path(root, path)
        .map(|node| node.node_id)
        .filter(|id| *id != 0)
}

fn find_node_by_path<'a>(
    root: &'a crate::types::WebCore,
    path: &[usize],
) -> Option<&'a crate::types::WebCore> {
    let mut node = root;
    for &idx in path {
        node = node.children.get(idx)?;
    }
    Some(node)
}

fn materialize_streamed_inline_svg(node: &mut crate::types::WebCore) {
    if node.tag == "svg" && !node.children.is_empty() {
        let source = crate::svg::build_inline_svg_source_from_node(node);
        node.svg_document = crate::svg::parse_svg_document(&source.markup).ok().map(Box::new);
        if let Some(document) = node.svg_document.as_deref() {
            node.svg_tree_path.get_or_insert_with(Vec::new).clear();
            bind_streamed_svg_children(&mut node.children, &document.root, &mut Vec::new());
        }
        node.svg_viewbox_w = source.viewbox_w;
        node.svg_viewbox_h = source.viewbox_h;
        crate::css::apply_property(
            std::sync::Arc::make_mut(&mut node.style),
            "display",
            "inline-block",
        );
        if let Some(w) = source.explicit_w {
            crate::css::apply_property(
                std::sync::Arc::make_mut(&mut node.style),
                "width",
                &format!("{}px", w),
            );
        }
        if let Some(h) = source.explicit_h {
            crate::css::apply_property(
                std::sync::Arc::make_mut(&mut node.style),
                "height",
                &format!("{}px", h),
            );
        }
    }
}

fn bind_streamed_svg_children(
    children: &mut [crate::types::WebCore],
    native: &crate::svg::SvgNode,
    path: &mut Vec<usize>,
) {
    // SVG paths count native element children, not interleaved text boxes.
    // Bind existing DOM nodes so incremental parsing preserves IDs and styles.
    for (index, (child, native_child)) in children.iter_mut()
        .filter(|child| child.is_element())
        .zip(&native.children)
        .enumerate()
    {
        path.push(index);
        if child.svg_tree_path.as_ref() != Some(path) {
            child.svg_tree_path = Some(path.clone());
        }
        bind_streamed_svg_children(&mut child.children, native_child, path);
        path.pop();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::types::CssLength;

    #[test]
    fn content_image_lane_media_visibility_excludes_owner_and_ancestor_without_changing_playback() {
        let mut frame = EngineFrame::new(crate::parse_html(
            "<div id=owner style='content:url(css.png)'><video id=child></video></div><video id=direct style='content:url(css.png)'></video>"), 320.0, 200.0);
        let owner = frame.doc.get_element_by_id("owner").unwrap();
        let child = frame.doc.get_element_by_id("child").unwrap();
        let direct = frame.doc.get_element_by_id("direct").unwrap();
        for id in [child, direct] {
            assert!(frame.doc.media_pause(id));
            assert!(frame.doc.media_set_current_time(id, 3.0));
            frame.doc.find_webcore_mut(id).unwrap().layout.border_rect = Rect::new(0.0, 0.0, 40.0, 20.0);
        }
        let band = Rect::new(0.0, 0.0, 320.0, 200.0);
        assert!(!frame.media_visible_in_band(child, band));
        assert!(!frame.media_visible_in_band(direct, band));
        assert!(video_paint_rect(&frame.doc, child, 200.0).is_none());
        crate::css::apply_property(std::sync::Arc::make_mut(&mut frame.doc.find_webcore_mut(owner).unwrap().style), "content", "normal");
        assert!(frame.media_visible_in_band(child, band));
        assert!(!frame.media_visible_in_band(direct, band));
        crate::css::apply_property(std::sync::Arc::make_mut(&mut frame.doc.find_webcore_mut(direct).unwrap().style), "content", "none");
        assert!(frame.media_visible_in_band(direct, band));
        for id in [child, direct] {
            assert_eq!(frame.doc.media_current_time(id), Some(3.0));
            assert_eq!(frame.doc.media_paused(id), Some(true));
        }
    }

    fn hover_native_frame_fixture(html: &str, scale: f32)
        -> (EngineFrame, Box<crate::Renderer>, tiny_skia::Pixmap) {
        let mut renderer = Box::new(crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false)));
        let mut frame = EngineFrame::new(crate::parse_html(html), 320.0, 120.0);
        frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
        frame.set_device_pixel_ratio(scale);
        frame.update_frame();
        let mut pixels = tiny_skia::Pixmap::new((320.0 * scale) as u32, (120.0 * scale) as u32).unwrap();
        renderer.render_in_viewport(&mut frame.doc, &mut pixels, scale, Some((320.0, 120.0)));
        (frame, renderer, pixels)
    }

    fn assert_hover_native_pixels(actual: &tiny_skia::Pixmap, expected: &tiny_skia::Pixmap) {
        assert_eq!((actual.width(), actual.height()), (expected.width(), expected.height()));
        if let Some(index) = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
            .position(|(a, b)| a != b) {
            let offset = index * 4;
            panic!("first differing hover pixel ({},{}): {:?} != {:?}",
                index % actual.width() as usize, index / actual.width() as usize,
                &actual.data()[offset..offset + 4], &expected.data()[offset..offset + 4]);
        }
    }

    #[test]
    fn range_keyboard_value_repaints_retained_thumb_without_geometry_or_root_record() {
        for scale in [1.0, 2.0] {
            let html = "<style>body{margin:0;background:white}input{width:180px;height:24px;outline:none}</style><input id=edit type=range min=0 max=100 value=25>";
            let (mut frame, mut renderer, mut pixels) = hover_native_frame_fixture(html, scale);
            let id = frame.doc.get_element_by_id("edit").unwrap();
            frame.doc.focused_box = id;
            renderer.render_in_viewport(&mut frame.doc, &mut pixels, scale, Some((320.0, 120.0)));
            let old_pixels = pixels.data().to_vec();
            let records = renderer.animation_command_work_for_test()[1];
            frame.engine.reset_layout_call_count();
            assert!(frame.doc.process_key_event(crate::dom::HtmlEventType::KeyDown,
                35, None, false, false, false, false));
            assert!(!frame.doc.has_dirty_layout() && !frame.doc.style_dirty);
            frame.mark_paint_dirty();
            frame.update_frame();
            assert_eq!(frame.engine.layout_call_count(), 0);
            renderer.render_in_viewport(&mut frame.doc, &mut pixels, scale, Some((320.0, 120.0)));
            assert_eq!(renderer.animation_command_work_for_test()[1], records);
            assert_ne!(pixels.data(), old_pixels.as_slice(), "thumb must move");
            let mut reference_renderer = Box::new(crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false)));
            let mut reference = EngineFrame::new(frame.doc.clone(), 320.0, 120.0);
            reference.engine.font_system = Some(&mut reference_renderer.font_system as *mut _);
            reference.set_device_pixel_ratio(scale);
            reference.doc.style_dirty = true;
            reference.update_frame();
            let mut expected = tiny_skia::Pixmap::new(pixels.width(), pixels.height()).unwrap();
            reference_renderer.render_in_viewport(&mut reference.doc, &mut expected, scale,
                Some((320.0, 120.0)));
            assert_hover_native_pixels(&pixels, &expected);
        }
    }

    #[test]
    fn hover_native_control_snapshot_admission_matches_cold_pixels_without_root_record() {
        for scale in [1.0, 2.0] {
            for kind in ["button", "text", "range"] {
                let value = if kind == "range" { "25" } else { "Go" };
                let html = format!("<style>body{{margin:0;background:white}}input{{display:block;width:100px;height:24px;outline:none;background:white;border:2px solid black}}#edit:hover{{background:#20b060;border-color:red;outline:1px solid blue;slider-orientation:bottom-to-top}}</style><input type={kind} id=edit value={value}><input id=peer value=Stay>");
                let (mut frame, mut renderer, mut pixels) = hover_native_frame_fixture(&html, scale);
                let id = frame.doc.get_element_by_id("edit").unwrap();
                let border = frame.doc.get_node(id).unwrap().layout.border_rect;
                let peer = frame.doc.get_element_by_id("peer").unwrap();
                for target in [id, peer, id, 0] {
                    if target != 0 {
                        let rect = frame.doc.get_node(target).unwrap().layout.border_rect;
                        frame.mouse_move(rect.x + 4.0, rect.y + 4.0);
                    }
                    else { frame.mouse_move(-1.0, -1.0); }
                    assert_eq!(frame.doc.hovered_box, target);
                    assert!(frame.doc.hover_changed && !frame.doc.native_state_dirty);
                    let mut reference_renderer = Box::new(crate::Renderer::from_font_system(
                        crate::layout::inline_layout::cache_test_font_system(false)));
                    let mut reference = EngineFrame::new(frame.doc.clone(), 320.0, 120.0);
                    reference.engine.font_system = Some(&mut reference_renderer.font_system as *mut _);
                    reference.set_device_pixel_ratio(scale);
                    reference.doc.style_dirty = true;
                    reference.update_frame();
                    NATIVE_STATE_PAINT_SNAPSHOTS.with(|count| count.set(0));
                    let records = renderer.animation_command_work_for_test()[1];
                    let update = frame.update_frame_detailed();
                    assert_eq!(NATIVE_STATE_PAINT_SNAPSHOTS.with(|count| count.get()), 1,
                        "{kind} scale={scale} target={target}");
                    assert_eq!(frame.engine.layout_call_count(), 0);
                    assert!(!update.rebuild_display_list);
                    let delta = update.native_control_hover_delta.expect("certified hover control delta");
                    let expected_count = usize::from(delta.previous_hover != 0)
                        + usize::from(delta.hover != 0);
                    assert_eq!(delta.changes.len(), expected_count);
                    assert!(delta.changes.iter().any(|change| change.node_id == id));
                    if target == peer || delta.previous_hover == peer {
                        let unchanged = delta.changes.iter().find(|change| change.node_id == peer).unwrap();
                        assert_eq!(unchanged.before.as_ref(), frame.doc.get_node(peer).unwrap().style.as_ref(),
                            "CSS-unchanged native endpoint must still be republished and damaged");
                    }
                    assert_eq!(frame.doc.get_node(id).unwrap().style.as_ref(), reference.doc.get_node(id).unwrap().style.as_ref());
                    assert_eq!(frame.doc.get_node(id).unwrap().layout.border_rect, border);
                    let hover_before = renderer.native_hover_state_for_test();
                    assert!(!renderer.invalidate_native_control_hover_delta(&frame.doc.clone(), &delta),
                        "another document cannot consume the owner proof");
                    let generation = frame.doc.layout_generation;
                    frame.doc.layout_generation += 1;
                    assert!(!renderer.invalidate_native_control_hover_delta(&frame.doc, &delta),
                        "stale proof must not update commands or surface");
                    frame.doc.layout_generation = generation;
                    frame.doc.hovered_box = if target == 0 { id } else { 0 };
                    assert!(!renderer.invalidate_native_control_hover_delta(&frame.doc, &delta),
                        "changed hover cannot consume the original transition proof");
                    frame.doc.hovered_box = target;
                    assert_eq!(renderer.native_hover_state_for_test(), hover_before);
                    assert!(renderer.invalidate_native_control_hover_delta(&frame.doc, &delta));
                    assert_eq!(renderer.native_hover_state_for_test(), (target, hover_before.1),
                        "command publication must not authenticate old surface pixels");
                    renderer.render_in_viewport(&mut frame.doc, &mut pixels, scale, Some((320.0, 120.0)));
                    assert_eq!(renderer.animation_command_work_for_test()[1], records,
                        "accepted control hover must avoid root recording {kind} scale={scale}");
                    assert_eq!(renderer.native_hover_state_for_test(), (target, target));
                    let mut expected = tiny_skia::Pixmap::new(pixels.width(), pixels.height()).unwrap();
                    reference_renderer.render_in_viewport(&mut reference.doc, &mut expected, scale, Some((320.0, 120.0)));
                    assert_hover_native_pixels(&pixels, &expected);
                }
            }
        }
    }

    #[test]
    fn fused_hover_capture_preserves_layout_effect_and_independent_mutation_fallbacks() {
        for scale in [1.0, 2.0] {
            for mode in ["width", "effect", "mutation"] {
                let rule = match mode {
                    "width" => "#edit:hover{width:180px;background:red}",
                    "effect" => "#edit:hover{filter:blur(1px);background:red}",
                    _ => "#edit:hover{background:red}",
                };
                let html = format!("<style>body{{margin:0;background:white}}input{{width:100px;height:24px;background:white}}{rule}</style><input id=edit value=Go><div id=peer>Unrelated</div>");
                let (mut frame, mut renderer, mut pixels) = hover_native_frame_fixture(&html, scale);
                let id = frame.doc.get_element_by_id("edit").unwrap();
                let rect = frame.doc.get_node(id).unwrap().layout.border_rect;
                frame.mouse_move(rect.x + 1.0, rect.y + 1.0);
                assert_eq!(frame.doc.hovered_box, id);
                if mode == "mutation" {
                    let peer = frame.doc.get_element_by_id("peer").unwrap();
                    frame.doc.set_attribute(peer, "style", "background:blue");
                }
                let update = frame.update_frame_detailed();
                assert!(update.ordinary_hover_paint_delta.is_none());
                assert!(update.native_control_state_paints.is_none());
                if let Some(delta) = update.native_control_hover_delta {
                    assert!(!renderer.invalidate_native_control_hover_delta(&frame.doc, &delta),
                        "unsupported effects must retain renderer rejection");
                } else {
                    assert!(update.rebuild_display_list, "mode={mode}");
                }
                renderer.invalidate_display_list();
                renderer.render_in_viewport(&mut frame.doc, &mut pixels, scale, Some((320.0, 120.0)));
                let mut cold_renderer = Box::new(crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false)));
                let mut cold = EngineFrame::new(frame.doc.clone(), 320.0, 120.0);
                cold.engine.font_system = Some(&mut cold_renderer.font_system as *mut _);
                cold.set_device_pixel_ratio(scale);
                cold.doc.style_dirty = true;
                cold.update_frame();
                let mut expected = tiny_skia::Pixmap::new(pixels.width(), pixels.height()).unwrap();
                cold_renderer.render_in_viewport(&mut cold.doc, &mut expected, scale, Some((320.0, 120.0)));
                assert_hover_native_pixels(&pixels, &expected);
            }
        }
    }

    #[test]
    fn fused_hover_capture_native_validator_keeps_rect_text_topology_guards() {
        fn document(root: WebCore) -> Document {
            let mut doc = Document::new();
            doc.root = root;
            doc
        }
        let mut root = WebCore::new("div");
        root.node_id = 1;
        let mut input = WebCore::new("input");
        input.node_id = 2;
        root.children = vec![input.clone(), input];
        // Native's historical ordered validator permits duplicate named IDs;
        // this must not be replaced by Layout's stricter uniqueness policy.
        assert!(NativeStatePaintSnapshot::capture(&root).unwrap()
            .control_changes(&document(root.clone())).is_some());
        for mutation in 0..5 {
            let snapshot = NativeStatePaintSnapshot::capture(&root).unwrap();
            let mut changed = root.clone();
            match mutation {
                0 => changed.children[0].layout.border_rect.x += 1.0,
                1 => changed.children[0].layout.content_rect.h += 1.0,
                2 => changed.children[0].text = "Changed".into(),
                3 => { changed.children.pop(); },
                _ => { changed.children[0].node_id = 3; },
            }
            assert!(snapshot.control_changes(&document(changed)).is_none(), "mutation={mutation}");
        }
    }

    #[test]
    fn fused_hover_capture_matches_unfused_and_cold_pixels_with_half_capture_work() {
        fn update(frame: &mut EngineFrame, unfused: bool) -> (FrameUpdate, (usize, usize)) {
            struct Restore(bool);
            impl Drop for Restore {
                fn drop(&mut self) { NATIVE_PAINT_CAPTURE_UNFUSED.with(|flag| flag.set(self.0)); }
            }
            let _restore = Restore(NATIVE_PAINT_CAPTURE_UNFUSED.with(|flag| flag.replace(unfused)));
            let before = crate::layout::hover_capture_work();
            let result = frame.update_frame_detailed();
            let after = crate::layout::hover_capture_work();
            (result, (after.0 - before.0, after.1 - before.1))
        }
        fn assert_tree(actual: &WebCore, expected: &WebCore) {
            assert_eq!(actual.tag, expected.tag);
            assert_eq!(actual.text, expected.text);
            assert_eq!(actual.style, expected.style);
            assert_eq!(actual.layout.border_rect, expected.layout.border_rect);
            assert_eq!(actual.layout.content_rect, expected.layout.content_rect);
            assert_eq!(actual.layout.baseline, expected.layout.baseline);
            assert_eq!(actual.children.len(), expected.children.len());
            for (a, b) in actual.children.iter().zip(&expected.children) { assert_tree(a, b); }
        }
        for scale in [1.0, 2.0] {
            for native in [true, false] {
                let element = if native { "<input id=edit value=Go>" }
                    else { "<div id=edit><p>Alpha</p><p>Beta</p></div>" };
                let owner = if native { "" } else { "isolation:isolate;" };
                let html = format!("<style>body{{margin:0;background:white}}p{{margin:0}}#edit{{{owner}width:140px;height:64px;border:2px solid black;background:white;color:black}}#edit:hover{{background:#20b060;border-color:red;color:#703090}}</style>{element}<div>Unrelated text</div>");
                let (mut frame, mut renderer, mut pixels) = hover_native_frame_fixture(&html, scale);
                let (mut old, mut old_renderer, mut old_pixels) = hover_native_frame_fixture(&html, scale);
                for enter in [true, false] {
                    for current in [&mut frame, &mut old] {
                        let id = current.doc.get_element_by_id("edit").unwrap();
                        let rect = current.doc.get_node(id).unwrap().layout.border_rect;
                        if enter { current.mouse_move(rect.x + 1.0, rect.y + 1.0); }
                        else { current.mouse_move(-1.0, -1.0); }
                        assert_eq!(current.doc.hovered_box, if enter { id } else { 0 });
                    }
                    let mut visits = 0;
                    let mut bytes = 0;
                    Document::walk_all(&frame.doc.root, &mut |node| {
                        visits += 1;
                        bytes += node.tag.len() + node.text.len();
                    });
                    let (actual, work) = update(&mut frame, false);
                    let (expected, old_work) = update(&mut old, true);
                    assert_eq!(work, (visits, bytes), "native={native} enter={enter}");
                    assert_eq!(old_work, (visits * 2, bytes * 2));
                    assert_eq!(frame.engine.layout_call_count(), 0);
                    assert_eq!(old.engine.layout_call_count(), 0);
                    assert!(!actual.rebuild_display_list && !expected.rebuild_display_list);
                    assert_tree(&frame.doc.root, &old.doc.root);
                    for (doc, renderer, update, pixels) in [
                        (&mut frame.doc, &mut renderer, actual, &mut pixels),
                        (&mut old.doc, &mut old_renderer, expected, &mut old_pixels),
                    ] {
                        let records = renderer.animation_command_work_for_test()[1];
                        if native {
                            let delta = update.native_control_hover_delta.expect("native proof must be admitted");
                            assert!(renderer.invalidate_native_control_hover_delta(doc, &delta));
                        } else {
                            let delta = update.ordinary_hover_paint_delta.expect("ordinary proof must be admitted");
                            assert!(renderer.invalidate_ordinary_hover_paint_delta(doc, &delta));
                        }
                        renderer.render_in_viewport(doc, pixels, scale, Some((320.0, 120.0)));
                        assert_eq!(renderer.animation_command_work_for_test()[1], records);
                    }
                    assert_hover_native_pixels(&pixels, &old_pixels);
                    let mut cold_renderer = Box::new(crate::Renderer::from_font_system(
                        crate::layout::inline_layout::cache_test_font_system(false)));
                    let mut cold = EngineFrame::new(frame.doc.clone(), 320.0, 120.0);
                    cold.engine.font_system = Some(&mut cold_renderer.font_system as *mut _);
                    cold.set_device_pixel_ratio(scale);
                    cold.doc.style_dirty = true;
                    cold.update_frame();
                    assert_tree(&frame.doc.root, &cold.doc.root);
                    let mut cold_pixels = tiny_skia::Pixmap::new(pixels.width(), pixels.height()).unwrap();
                    cold_renderer.render_in_viewport(&mut cold.doc, &mut cold_pixels, scale, Some((320.0, 120.0)));
                    assert_hover_native_pixels(&pixels, &cold_pixels);
                }
            }
        }
    }

    #[test]
    fn ordinary_hover_paint_range_matches_cold_pixels_without_root_record() {
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                for stacking in ["isolation:isolate", "position:relative;z-index:0"] {
                    let html = format!("<style>body{{margin:0;background:white}}#tile{{{stacking};width:140px;height:64px;border:2px solid black;background:white;color:black}}#tile:hover{{background:#20b060;border-color:red;color:#703090}}p{{margin:0}}</style><div id=tile><p>Alpha</p><p style='color:blue'>Beta</p></div><div><a href='/unchanged' style='text-decoration:underline;text-shadow:1px 1px 1px #777'>Unchanged decorated sibling</a></div>");
                    let (mut frame, mut renderer, mut pixels) = hover_native_frame_fixture(&html, scale);
                    renderer.use_tiles = tiled;
                    renderer.invalidate_display_list();
                    renderer.render_in_viewport(&mut frame.doc, &mut pixels, scale, Some((320.0, 120.0)));
                    let id = frame.doc.get_element_by_id("tile").unwrap();
                    let rect = frame.doc.get_node(id).unwrap().layout.border_rect;
                    for target in [id, 0] {
                        if target != 0 { frame.mouse_move(rect.x + 1.0, rect.y + 1.0); }
                        else { frame.mouse_move(-1.0, -1.0); }
                        assert_eq!(frame.doc.hovered_box, target);
                        let update = frame.update_frame_detailed();
                        assert_eq!(frame.engine.layout_call_count(), 0);
                        assert!(!update.rebuild_display_list);
                        let delta = update.ordinary_hover_paint_delta.expect("complete ordinary owner proof");
                        assert_eq!(delta.node_id, id);
                        assert!(update.native_control_hover_delta.is_none());
                        assert!(update.native_control_state_paints.is_none());
                        let records = renderer.animation_command_work_for_test()[1];
                        let old_hover = renderer.native_hover_state_for_test();
                        assert!(renderer.invalidate_ordinary_hover_paint_delta(&frame.doc, &delta),
                            "scale={scale} tiled={tiled} {stacking} target={target}");
                        assert_eq!(renderer.native_hover_state_for_test(), (target, old_hover.1));
                        renderer.render_in_viewport(&mut frame.doc, &mut pixels, scale, Some((320.0, 120.0)));
                        assert_eq!(renderer.animation_command_work_for_test()[1], records,
                            "accepted ordinary hover must record no root");
                        assert_eq!(renderer.native_hover_state_for_test(), (target, target));
                        let mut reference_renderer = Box::new(crate::Renderer::from_font_system(
                            crate::layout::inline_layout::cache_test_font_system(false)));
                        reference_renderer.use_tiles = tiled;
                        let mut reference = EngineFrame::new(frame.doc.clone(), 320.0, 120.0);
                        reference.engine.font_system = Some(&mut reference_renderer.font_system as *mut _);
                        reference.set_device_pixel_ratio(scale);
                        reference.doc.style_dirty = true;
                        reference.update_frame();
                        let mut expected = tiny_skia::Pixmap::new(pixels.width(), pixels.height()).unwrap();
                        reference_renderer.render_in_viewport(&mut reference.doc, &mut expected, scale, Some((320.0, 120.0)));
                        assert_hover_native_pixels(&pixels, &expected);
                    }
                }
            }
        }
    }

    /// The hover range's rebuild diffs against the retained list, so it
    /// must record at that list's raster scale: a rounded, opaque-bordered
    /// box shrinks its background by one device pixel (Blink's bleed
    /// avoidance), a scale-dependent command that a scale-1 rebuild would
    /// mismatch at 2x.
    #[test]
    fn ordinary_hover_paint_range_rebuilds_at_the_retained_raster_scale() {
        for scale in [1.0, 2.0] {
            let html = "<style>body{margin:0;background:white}#tile{isolation:isolate;width:140px;height:64px;border:2px solid black;border-radius:12px;background:white}#tile:hover{background:#20b060}</style><div id=tile></div>";
            let (mut frame, mut renderer, mut pixels) = hover_native_frame_fixture(html, scale);
            renderer.invalidate_display_list();
            renderer.render_in_viewport(&mut frame.doc, &mut pixels, scale, Some((320.0, 120.0)));
            let id = frame.doc.get_element_by_id("tile").unwrap();
            let rect = frame.doc.get_node(id).unwrap().layout.border_rect;
            for target in [id, 0] {
                if target != 0 { frame.mouse_move(rect.x + 1.0, rect.y + 1.0); }
                else { frame.mouse_move(-1.0, -1.0); }
                let update = frame.update_frame_detailed();
                let delta = update.ordinary_hover_paint_delta.expect("complete ordinary owner proof");
                assert!(renderer.invalidate_ordinary_hover_paint_delta(&frame.doc, &delta),
                    "scale={scale} target={target}: the rebuild must match the retained commands");
                renderer.render_in_viewport(&mut frame.doc, &mut pixels, scale, Some((320.0, 120.0)));
                let mut reference_renderer = Box::new(crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false)));
                let mut reference = EngineFrame::new(frame.doc.clone(), 320.0, 120.0);
                reference.engine.font_system = Some(&mut reference_renderer.font_system as *mut _);
                reference.set_device_pixel_ratio(scale);
                reference.doc.style_dirty = true;
                reference.update_frame();
                let mut expected = tiny_skia::Pixmap::new(pixels.width(), pixels.height()).unwrap();
                reference_renderer.render_in_viewport(&mut reference.doc, &mut expected, scale, Some((320.0, 120.0)));
                assert_hover_native_pixels(&pixels, &expected);
            }
        }
    }

    #[test]
    fn ordinary_hover_paint_range_rejects_sibling_geometry_and_ancestor_contexts() {
        for scale in [1.0, 2.0] {
            for (ancestor, rule) in [
                ("", "#tile:hover{background:red}#tile:hover ~ #peer{background:blue}"),
                ("", "#tile:hover{width:180px;background:red}"),
                ("overflow:hidden", "#tile:hover{background:red}"),
                ("transform:translateX(3px)", "#tile:hover{background:red}"),
                ("float:left", "#tile:hover{background:red}"),
                ("opacity:.8", "#tile:hover{background:red}"),
            ] {
                let html = format!("<style>body{{margin:0;background:white}}section{{{ancestor};width:240px}}#tile{{isolation:isolate;width:100px;height:30px;border:2px solid black}}#peer{{width:100px;height:30px}}{rule}</style><section><div id=tile>Hover</div><div id=peer>Peer</div></section>");
                let (mut frame, mut renderer, mut pixels) = hover_native_frame_fixture(&html, scale);
                let id = frame.doc.get_element_by_id("tile").unwrap();
                let rect = frame.doc.get_node(id).unwrap().layout.border_rect;
                frame.mouse_move(rect.x + 1.0 + if ancestor.starts_with("transform") { 3.0 } else { 0.0 }, rect.y + 1.0);
                assert_eq!(frame.doc.hovered_box, id, "{ancestor} {rule}");
                let update = frame.update_frame_detailed();
                assert!(update.ordinary_hover_paint_delta.is_none(), "{ancestor} {rule}");
                assert!(update.rebuild_display_list, "{ancestor} {rule}");
                let records = renderer.animation_command_work_for_test()[1];
                renderer.invalidate_display_list();
                renderer.render_in_viewport(&mut frame.doc, &mut pixels, scale, Some((320.0, 120.0)));
                assert!(renderer.animation_command_work_for_test()[1] > records);
                let mut reference_renderer = Box::new(crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false)));
                let mut reference = EngineFrame::new(frame.doc.clone(), 320.0, 120.0);
                reference.engine.font_system = Some(&mut reference_renderer.font_system as *mut _);
                reference.set_device_pixel_ratio(scale);
                reference.doc.style_dirty = true;
                reference.update_frame();
                let mut expected = tiny_skia::Pixmap::new(pixels.width(), pixels.height()).unwrap();
                reference_renderer.render_in_viewport(&mut reference.doc, &mut expected, scale, Some((320.0, 120.0)));
                assert_hover_native_pixels(&pixels, &expected);
            }
        }
    }

    #[test]
    fn ordinary_hover_paint_range_rejects_stale_proof_old_commands_and_font_changes() {
        for case in 0..5 {
            let (mut frame, mut renderer, _pixels) = hover_native_frame_fixture(
                "<style>body{margin:0;background:white}#tile{isolation:isolate;width:100px;height:30px;border:2px solid black}#tile:hover{background:red}</style><div id=tile>Hover</div>", 1.0);
            let id = frame.doc.get_element_by_id("tile").unwrap();
            let rect = frame.doc.get_node(id).unwrap().layout.border_rect;
            frame.mouse_move(rect.x + 1.0, rect.y + 1.0);
            let mut delta = frame.update_frame_detailed().ordinary_hover_paint_delta.unwrap();
            let before = renderer.native_hover_state_for_test();
            match case {
                0 => frame.doc.layout_generation += 1,
                1 => frame.doc.hovered_box = 0,
                2 => frame.doc.style_dirty = true,
                3 => std::sync::Arc::make_mut(&mut delta.before_styles[0]).background.background_color = crate::Color::rgb(7, 8, 9),
                4 => renderer.font_system.db_mut().set_serif_family("Changed Ordinary Hover Font Fence"),
                _ => unreachable!(),
            }
            assert!(!renderer.invalidate_ordinary_hover_paint_delta(&frame.doc, &delta), "case {case}");
            assert_eq!(renderer.native_hover_state_for_test(), before);
        }
    }

    #[test]
    fn hover_native_control_snapshot_admission_rejects_effects_without_hover_ack() {
        for scale in [1.0, 2.0] {
            for effect in ["filter:blur(2px)", "box-shadow:0 0 3px red"] {
                let html = format!("<style>body{{margin:0;background:white}}input{{display:block;width:100px;height:24px;outline:none;{effect}}}#edit:hover{{background:red}}</style><input id=edit value=Go>");
                let (mut frame, mut renderer, mut pixels) = hover_native_frame_fixture(&html, scale);
                let id = frame.doc.get_element_by_id("edit").unwrap();
                let rect = frame.doc.get_node(id).unwrap().layout.border_rect;
                frame.mouse_move(rect.x + 4.0, rect.y + 4.0);
                assert_eq!(frame.doc.hovered_box, id);
                let update = frame.update_frame_detailed();
                let delta = update.native_control_hover_delta.expect("Frame proof does not certify renderer effects");
                let before = renderer.native_hover_state_for_test();
                assert!(!renderer.invalidate_native_control_hover_delta(&frame.doc, &delta), "{effect}");
                assert_eq!(renderer.native_hover_state_for_test(), before);
                let records = renderer.animation_command_work_for_test()[1];
                renderer.invalidate_display_list();
                renderer.render_in_viewport(&mut frame.doc, &mut pixels, scale, Some((320.0, 120.0)));
                assert!(renderer.animation_command_work_for_test()[1] > records);
                let mut reference_renderer = Box::new(crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false)));
                let mut reference = EngineFrame::new(frame.doc.clone(), 320.0, 120.0);
                reference.engine.font_system = Some(&mut reference_renderer.font_system as *mut _);
                reference.set_device_pixel_ratio(scale);
                reference.doc.style_dirty = true;
                reference.update_frame();
                let mut expected = tiny_skia::Pixmap::new(pixels.width(), pixels.height()).unwrap();
                reference_renderer.render_in_viewport(&mut reference.doc, &mut expected, scale, Some((320.0, 120.0)));
                assert_hover_native_pixels(&pixels, &expected);
            }
        }
    }

    #[test]
    fn hover_native_control_snapshot_admission_skips_unaffected_and_noncontrol_endpoints() {
        for (control, rule, target) in [
            ("<input id=edit class=cold>", ".hot:hover{background:red}", "edit"),
            ("<input id=edit>", "#peer:hover{background:red}", "peer"),
            ("<button id=edit>Button</button>", "#edit:hover{background:red}", "edit"),
        ] {
            let html = format!("<style>body{{margin:0}}input,button,#peer{{display:block;width:100px;height:24px}}{rule}</style>{control}<div id=peer></div>");
            let (mut frame, _renderer, _pixels) = hover_native_frame_fixture(&html, 1.0);
            let id = frame.doc.get_element_by_id(target).unwrap();
            let border = frame.doc.get_node(id).unwrap().layout.border_rect;
            frame.mouse_move(border.x + 4.0, border.y + 4.0);
            assert_eq!(frame.doc.hovered_box, id);
            assert!(!hover_native_control_paint_candidate(&frame.doc), "{control} {rule}");
            NATIVE_STATE_PAINT_SNAPSHOTS.with(|count| count.set(0));
            let update = frame.update_frame_detailed();
            assert_eq!(NATIVE_STATE_PAINT_SNAPSHOTS.with(|count| count.get()), 0);
            assert!(update.native_control_state_paints.is_none());
            assert!(update.native_control_hover_delta.is_none());
            if target == "peer" || control.starts_with("<button") {
                assert!(update.rebuild_display_list, "non-control hover retains canonical record");
            }
        }
    }

    #[test]
    fn hover_native_control_snapshot_admission_keeps_noncontrol_and_independent_dirty_fallback_pixels() {
        for scale in [1.0, 2.0] {
            for independent in [false, true] {
                let rule = if independent { "#edit:hover{background:red}" }
                    else { "#edit:hover{background:red}#edit:hover ~ #peer{background:red}" };
                let html = format!("<style>body{{margin:0;background:white}}input,#peer{{display:block;width:100px;height:24px}}{rule}</style><input id=edit><div id=peer></div>");
                let (mut frame, mut renderer, mut pixels) = hover_native_frame_fixture(&html, scale);
                let id = frame.doc.get_element_by_id("edit").unwrap();
                let border = frame.doc.get_node(id).unwrap().layout.border_rect;
                frame.mouse_move(border.x + 4.0, border.y + 4.0);
                if independent {
                    let peer = frame.doc.get_element_by_id("peer").unwrap();
                    frame.doc.set_attribute(peer, "style", "background:blue");
                }
                let mut reference_renderer = Box::new(crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false)));
                let mut reference = EngineFrame::new(frame.doc.clone(), 320.0, 120.0);
                reference.engine.font_system = Some(&mut reference_renderer.font_system as *mut _);
                reference.set_device_pixel_ratio(scale);
                reference.doc.style_dirty = true;
                reference.update_frame();
                NATIVE_STATE_PAINT_SNAPSHOTS.with(|count| count.set(0));
                let update = frame.update_frame_detailed();
                assert_eq!(NATIVE_STATE_PAINT_SNAPSHOTS.with(|count| count.get()), usize::from(!independent));
                assert!(update.native_control_state_paints.is_none());
                assert!(update.native_control_hover_delta.is_none());
                assert!(update.rebuild_display_list);
                renderer.invalidate_display_list();
                renderer.render_in_viewport(&mut frame.doc, &mut pixels, scale, Some((320.0, 120.0)));
                let mut expected = tiny_skia::Pixmap::new(pixels.width(), pixels.height()).unwrap();
                reference_renderer.render_in_viewport(&mut reference.doc, &mut expected, scale, Some((320.0, 120.0)));
                assert_hover_native_pixels(&pixels, &expected);
            }
        }
    }

    #[test]
    fn hover_native_control_snapshot_admission_observes_public_same_count_selector_edits() {
        let (mut frame, _renderer, _pixels) = hover_native_frame_fixture(
            "<style>.hot:hover{background:red}</style><input id=edit>", 1.0);
        let id = frame.doc.get_element_by_id("edit").unwrap();
        frame.doc.prev_hovered_box = 0;
        frame.doc.hovered_box = id;
        assert!(!hover_native_control_paint_candidate(&frame.doc));
        let rule = frame.doc.stylesheet.rules.iter_mut().find(|rule|
            rule.original_selector == ".hot:hover").unwrap();
        rule.selectors = vec![crate::css::parse_selector("#edit:hover")];
        assert!(hover_native_control_paint_candidate(&frame.doc),
            "admission must authenticate live selectors rather than trust stale hover-sensitive IDs");
    }

    #[test]
    fn hover_native_control_snapshot_admission_checks_only_necessary_hover_subject_constraints() {
        let (mut frame, _renderer, _pixels) = hover_native_frame_fixture(
            "<style>.hot:hover{background:red}</style><input id=edit class=cold type=text data-mode=idle>", 1.0);
        let id = frame.doc.get_element_by_id("edit").unwrap();
        frame.doc.prev_hovered_box = 0;
        frame.doc.hovered_box = id;
        let index = frame.doc.stylesheet.rules.iter().position(|rule|
            rule.original_selector == ".hot:hover").unwrap();
        for (source, expected) in [
            (".hot:hover", false), ("textarea:hover", false),
            ("#other:hover", false), ("[data-mode=busy]:hover", false),
            ("main .hot:hover", false), ("input.cold[data-mode=idle]:hover", true),
            ("input[type=TEXT i]:hover", true), ("input[type=TEXT s]:hover", false),
            ("input:checked:hover", true), ("input:not(.cold):hover", true),
            (":is(.hot,textarea):hover", true), (".hot:hover ~ input", true),
        ] {
            // Include an unchanged alternative which matches the subject, so
            // broad candidate admission cannot accidentally use that branch.
            frame.doc.stylesheet.rules[index].selectors = vec![
                crate::css::parse_selector(source), crate::css::parse_selector("input.cold"),
            ];
            assert_eq!(hover_native_control_paint_candidate(&frame.doc), expected, "{source}");
        }
    }

    #[test]
    fn streaming_gradient_descriptor_math_is_available_before_document_completion() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<!doctype html><style>
            #gradient {width:120px;height:80px;
                background-image:conic-gradient(from calc(1turn / 4),red calc(10% + 36deg),blue max(50%,270deg));}
            </style><div id=gradient></div>"#);
        assert!(frame.update_frame());
        let id = frame.doc.get_element_by_id("gradient").unwrap();
        let style = &frame.doc.get_node(id).unwrap().style;
        assert_eq!(style.background.gradient_type, crate::types::GradientType::Conic);
        assert_eq!(style.background.gradient_angle, 90.0);
        assert!((style.rare().gradient_stops[0].position - 0.2).abs() < 0.00001);
        assert!((style.rare().gradient_stops[1].position - 0.75).abs() < 0.00001);
        frame.feed_html_chunk(b"<p>Later streamed content</p>");
        assert_eq!(frame.doc.get_element_by_id("gradient"), Some(id));
    }

    fn initial_cascade_fixture() -> EngineFrame {
        EngineFrame::new(crate::html::parse_html_with_hooks_defer_cascade(
            "<style>body{margin:0}#probe{width:120px;height:24px;color:red}</style><body><div id=probe>Text</div>",
            "", |_, _| {},
        ), 640.0, 480.0)
    }

    #[test]
    fn readiness_image_presence_short_circuit_and_live_video_atomics() {
        // A live image anywhere opens the presence gate, so the walk runs.
        let _live = crate::images::LiveAnimatedImage::default();
        let mut frame = initial_cascade_fixture();
        frame.update_frame_detailed();
        frame.needs_paint = true;
        crate::Document::take_animated_presence_visits_for_test();
        assert!(frame.needs_idle_update());
        assert_eq!(crate::Document::take_animated_presence_visits_for_test(), 0);
        frame.needs_paint = false;
        let query = frame.readiness();
        assert!(!query.needs_idle_update());
        let visits = crate::Document::take_animated_presence_visits_for_test();
        assert!(visits > 0);
        frame.video_update_pending.store(true, std::sync::atomic::Ordering::Release);
        assert!(query.needs_idle_update(), "atomic readiness must not be memoized");
        assert_eq!(crate::Document::take_animated_presence_visits_for_test(), 0);
        frame.video_update_pending.store(false, std::sync::atomic::Ordering::Release);
        frame.video_urgent_update_pending.store(true, std::sync::atomic::Ordering::Release);
        assert!(query.needs_idle_update());
        frame.video_urgent_update_pending.store(false, std::sync::atomic::Ordering::Release);
        assert!(!query.needs_idle_update());
    }

    #[test]
    fn readiness_image_presence_gif_clips_scroll_resize_and_mutation_parity() {
        use std::sync::Arc;
        let mut frame = EngineFrame::new(crate::parse_html(
            "<style>body{margin:0}#clip{height:100px;overflow:hidden}img{width:8px;height:8px}</style><div id=clip><img id=gif></div>"),
            320.0, 200.0);
        frame.update_frame_detailed();
        let id = frame.doc.get_element_by_id("gif").unwrap();
        let clip = frame.doc.get_element_by_id("clip").unwrap();
        let animation = crate::html::AnimatedImage {
            intrinsic_width: 2, intrinsic_height: 2, width: 2, height: 2,
            frames: vec![crate::html::AnimatedImageFrame { pixels: Arc::new(vec![0; 16]), duration_ms: 100 },
                crate::html::AnimatedImageFrame { pixels: Arc::new(vec![255; 16]), duration_ms: 100 }],
            source_bytes: None, fully_decoded: true, pending_decode: None, _live: Default::default(),
        };
        let now = std::time::Instant::now();
        for case in 0..8 {
            frame.doc.scroll_y = if case == 3 { 350.0 } else { 0.0 };
            frame.viewport_h = if case == 4 { 400.0 } else { 200.0 };
            let node = frame.doc.find_webcore_mut(id).unwrap();
            node.animated_image = (case != 7).then(|| animation.clone());
            let top = if case == 3 { 360.0 } else if matches!(case, 2 | 4) { 300.0 } else { 20.0 };
            node.layout.margin_rect = Rect::new(0.0, top, 8.0, 8.0);
            Arc::make_mut(&mut node.style).text.visibility = case != 6;
            let owner = frame.doc.find_webcore_mut(clip).unwrap();
            owner.layout.content_rect = Rect::new(0.0, 0.0, 320.0, if case == 5 { 0.0 } else { 1000.0 });
            let deadline = frame.doc.next_visible_animated_image_deadline(now, frame.doc.scroll_y, frame.viewport_h);
            let actual = { let query = frame.readiness();
                (query.needs_render(), query.has_animations(), query.needs_idle_update()) };
            let expected = with_readiness_image_reuse_disabled_for_test(|| {
                let query = frame.readiness();
                (query.needs_render(), query.has_animations(), query.needs_idle_update())
            });
            assert_eq!(actual, expected, "case={case}");
            assert_eq!(actual.0, matches!(case, 0 | 1 | 3 | 4), "visibility case={case}");
            assert_eq!(deadline, frame.doc.next_visible_animated_image_deadline(now, frame.doc.scroll_y, frame.viewport_h));
        }
    }

    #[test]
    fn page_reuse_idle_diagnostic_distinguishes_receiver_only_dirty_and_completed() {
        let mut frame = initial_cascade_fixture();
        frame.update_frame_detailed();
        let ready = frame.page_reuse_idle_diagnostic();
        assert!(ready["first_dirty_node"].is_null());
        assert!(!frame.needs_idle_update());
        assert_eq!(ready["needs_layout"], false);
        assert_eq!(ready["pending_resource_relayout"], false);

        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        frame.doc.pending_images = Some(receiver);
        frame.doc.images_in_flight.store(1, std::sync::atomic::Ordering::Release);
        let waiting = frame.page_reuse_idle_diagnostic();
        assert!(frame.needs_idle_update());
        assert!(!frame.needs_render() && !frame.has_pending_style_or_resource_commit());
        assert_eq!(waiting["pending_images"], true);
        assert_eq!(waiting["images_in_flight"], 1);
        assert!(waiting["first_dirty_node"].is_null());
        assert!(frame.doc.pending_images.is_some(), "diagnostics must not drain receivers");
        drop(sender);
        frame.doc.images_in_flight.store(0, std::sync::atomic::Ordering::Release);
        frame.doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO);
        assert!(!frame.needs_idle_update());
        assert_eq!(frame.page_reuse_idle_diagnostic(), ready);

        let id = frame.doc.get_element_by_id("probe").unwrap();
        frame.doc.get_box_by_id_mut(id).unwrap().layout.layout_dirty = true;
        frame.doc.root.has_dirty_layout_descendant = true;
        frame.pending_resource_relayout = true;
        frame.pending_resource_restyle = true;
        frame.pending_resource_targeted_restyle = true;
        frame.needs_layout = true;
        let dirty = frame.page_reuse_idle_diagnostic();
        assert_eq!(dirty["first_dirty_node"]["path"], serde_json::json!([]));
        assert_eq!(dirty["first_layout_dirty_node"]["node_id"], id);
        assert_eq!(dirty["first_layout_dirty_node"]["id"], "probe");
        assert_eq!(dirty["first_layout_dirty_node"]["layout_dirty"], true);
        for flag in ["needs_layout", "pending_resource_relayout", "pending_resource_restyle",
            "pending_resource_targeted_restyle"] {
            assert_eq!(dirty[flag], true, "{flag}");
        }
        assert!(frame.doc.has_dirty_layout() && frame.has_pending_style_or_resource_commit());
    }

    #[test]
    fn page_reuse_idle_diagnostic_reports_source_job_without_collecting() {
        let mut frame = initial_cascade_fixture();
        assert_eq!(frame.page_reuse_idle_diagnostic()["initial_cascade_job"]["state"], "absent");
        frame.initial_cascade_preparation = crate::css::cascade_preparation::CascadePreparation::start(
            &frame.doc, frame.viewport_w, frame.viewport_h, frame.initial_cascade_epoch, None);
        assert!(frame.initial_cascade_preparation.is_some());
        let generation = frame.doc.layout_generation;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while frame.initial_cascade_preparation.as_ref().unwrap().running() {
            assert!(std::time::Instant::now() < deadline, "source worker did not complete");
            std::thread::yield_now();
        }
        let report = frame.page_reuse_idle_diagnostic();
        assert_eq!(report["initial_cascade_job"]["state"], "completed_uncollected");
        assert_eq!(report["initial_cascade_job"]["running"], false);
        assert_eq!(frame.doc.layout_generation, generation);
        assert!(frame.initial_cascade_preparation.is_some());
        frame.initial_cascade_preparation_retired = true;
        assert_eq!(frame.page_reuse_idle_diagnostic()["initial_cascade_job"]["state"], "retired_completed");
    }

    fn finish_initial_cascade(frame: &mut EngineFrame) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while frame.initial_cascade_preparation_pending() || frame.needs_layout || frame.needs_style {
            assert!(std::time::Instant::now() < deadline, "initial cascade worker did not finish");
            frame.update_frame_detailed();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    type InitialCssPostDrain = Box<dyn FnOnce(&mut EngineFrame)>;
    thread_local! {
        static INITIAL_CSS_POST_DRAIN: std::cell::RefCell<Option<InitialCssPostDrain>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn run_initial_css_post_drain(frame: &mut EngineFrame) {
        let hook = INITIAL_CSS_POST_DRAIN.with(|hook| hook.borrow_mut().take());
        if let Some(hook) = hook { hook(frame); }
    }

    pub(crate) struct InitialCssHookScope(Option<InitialCssPostDrain>);
    impl InitialCssHookScope {
        pub(crate) fn new(hook: impl FnOnce(&mut EngineFrame) + 'static) -> Self {
            Self(INITIAL_CSS_POST_DRAIN.with(|slot| slot.replace(Some(Box::new(hook)))))
        }
    }
    impl Drop for InitialCssHookScope {
        fn drop(&mut self) {
            INITIAL_CSS_POST_DRAIN.with(|slot| *slot.borrow_mut() = self.0.take());
        }
    }

    fn initial_css_ready_fixture(media: &str)
        -> (EngineFrame, usize, String, std::sync::Arc<crate::css::publication::StylesheetPublication>) {
        let mut frame = initial_cascade_fixture();
        let slot = frame.doc.document_stylesheets.len();
        let url = "https://ready-admission.test/later.css".to_string();
        frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: url.clone(), media: media.into(),
        });
        frame.set_initial_cascade_preparation_enabled(true);
        frame.request_initial_body_cascade();
        let publication = frame.ensure_stylesheet_sender();
        publication.begin(slot, &url);
        assert!(!frame.initial_stylesheet_pending(), "installed first inline sheet admits later streaming sheets");
        (frame, slot, url, publication)
    }

    #[test]
    fn initial_css_ready_admission_post_drain_publication_defers_snapshot_once() {
        let (mut frame, slot, url, publication) = initial_css_ready_fixture("");
        let epoch = frame.initial_cascade_epoch;
        let hook_publication = publication.clone();
        let _hook = InitialCssHookScope::new(move |_| {
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author("#probe{width:180px;background:blue}");
            hook_publication.publish(crate::types::PendingStylesheetResult::fragment(
                slot, url.clone(), sheet, String::new()));
            hook_publication.complete(slot, &url);
        });
        assert_eq!(frame.prepare_initial_cascade(), None);
        assert!(publication.has_ready());
        assert!(frame.initial_cascade_preparation.is_none());
        assert!(frame.initial_cascade_snapshot_started.is_none());
        assert_eq!(frame.initial_cascade_epoch, epoch);
        assert_eq!(frame.doc.layout_generation, 0);
        assert_eq!(frame.engine.layout_call_count(), 0);
        assert_eq!(frame.prepare_initial_cascade(), None);
        assert!(!publication.has_ready());
        assert!(frame.initial_cascade_preparation.is_some());
        finish_initial_cascade(&mut frame);
        let probe = frame.doc.get_element_by_id("probe").unwrap();
        assert_eq!(frame.doc.get_node(probe).unwrap().layout.content_rect.w, 180.0);
    }

    #[test]
    fn initial_css_ready_admission_paused_producer_and_external_owner_do_not_wait() {
        let (mut paused, _, _, publication) = initial_css_ready_fixture("");
        assert!(!publication.has_ready());
        assert_eq!(paused.prepare_initial_cascade(), None);
        assert!(paused.initial_cascade_preparation.is_some(), "unfinished later producer without ready output must launch");
        finish_initial_cascade(&mut paused);

        let (mut external, slot, url, old_publication) = initial_css_ready_fixture("");
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        let replacement = crate::css::publication::StylesheetPublication::new(tx);
        external.doc.pending_stylesheets = Some(rx);
        external.doc.stylesheet_publication = Some(std::sync::Arc::downgrade(&replacement));
        let _hook = InitialCssHookScope::new(move |_| {
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author("#probe{width:999px}");
            old_publication.publish(crate::types::PendingStylesheetResult::fragment(
                slot, url, sheet, String::new()));
        });
        assert_eq!(external.prepare_initial_cascade(), None);
        assert!(!external.has_owned_ready_stylesheets());
        assert!(external.initial_cascade_preparation.is_some(), "old owner cannot fence replacement receiver");
        finish_initial_cascade(&mut external);
        let probe = external.doc.get_element_by_id("probe").unwrap();
        assert_eq!(external.doc.get_node(probe).unwrap().layout.content_rect.w, 120.0);
    }

    #[test]
    fn initial_css_ready_admission_valid_job_polls_before_launch_fence() {
        let (mut frame, slot, url, publication) = initial_css_ready_fixture("");
        assert_eq!(frame.prepare_initial_cascade(), None);
        let cancelled = frame.initial_cascade_preparation.as_ref().unwrap().cancellation_probe();
        let epoch = frame.initial_cascade_epoch;
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("#probe{width:180px}");
        publication.publish(crate::types::PendingStylesheetResult::fragment(slot, url, sheet, String::new()));
        let _hook = InitialCssHookScope::new(|_| panic!("valid-job polling must not enter new launch path"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            assert!(std::time::Instant::now() < deadline);
            match frame.prepare_initial_cascade() {
                Some(true) => break,
                None => {
                    assert!(!cancelled(), "launch fence must not retire valid pending work");
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                other => panic!("valid worker unexpectedly rejected: {other:?}"),
            }
        }
        assert_eq!(frame.initial_cascade_epoch, epoch);
        assert!(publication.has_ready(), "existing-job branch remains non-consuming");
        assert!(INITIAL_CSS_POST_DRAIN.with(|hook| hook.borrow().is_some()));
    }

    #[test]
    fn initial_css_ready_admission_inactive_and_equivalent_output_drain_without_loop() {
        for inactive in [true, false] {
            let media = if inactive { "(max-width:600px)" } else { "" };
            let (mut frame, slot, url, publication) = initial_css_ready_fixture(media);
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author("#probe{width:180px}");
            publication.publish(crate::types::PendingStylesheetResult::replace(
                slot, url.clone(), sheet.clone(), media.into()));
            publication.complete(slot, &url);
            frame.poll_streamed_stylesheets();
            let epoch = frame.initial_cascade_epoch;
            let installed = frame.doc.loaded_stylesheet_slots[&slot].clone();
            let hook_publication = publication.clone();
            let _hook = InitialCssHookScope::new(move |_| {
                hook_publication.publish(crate::types::PendingStylesheetResult::replace(slot, url, sheet, media.into()));
            });
            assert_eq!(frame.prepare_initial_cascade(), None);
            assert!(frame.initial_cascade_preparation.is_none());
            assert_eq!(frame.prepare_initial_cascade(), None);
            assert!(!publication.has_ready());
            assert!(frame.initial_cascade_preparation.is_some());
            // Identical replacements retain the canonical dirty-aggregate
            // fallback; inactive publications still leave the epoch unchanged.
            assert_eq!(frame.initial_cascade_epoch, epoch.wrapping_add(u64::from(!inactive)));
            assert!(crate::css::cascade_preparation::same_sheet_source(
                &installed, &frame.doc.loaded_stylesheet_slots[&slot]));
            finish_initial_cascade(&mut frame);
            let probe = frame.doc.get_element_by_id("probe").unwrap();
            assert_eq!(frame.doc.get_node(probe).unwrap().layout.content_rect.w, if inactive { 120.0 } else { 180.0 });
        }
    }

    #[test]
    fn initial_css_ready_admission_styles_geometry_pixels_dpr_1_2_exact() {
        for scale in [1.0, 2.0] {
            let (mut frame, slot, url, publication) = initial_css_ready_fixture("");
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            frame.engine.font_system = Some(&mut renderer.font_system);
            frame.engine.scale = scale;
            frame.set_device_pixel_ratio(scale);
            let _hook = InitialCssHookScope::new(move |_| {
                let mut sheet = crate::css::Stylesheet::default();
                sheet.parse_and_add_author("body{background:white}#probe{width:180px;padding:3px;background:blue}#probe::before{content:'prefix ';color:white}");
                publication.publish(crate::types::PendingStylesheetResult::fragment(slot, url, sheet, String::new()));
            });
            assert_eq!(frame.prepare_initial_cascade(), None);
            assert!(frame.initial_cascade_preparation.is_none());
            frame.poll_streamed_stylesheets();
            let mut canonical = frame.doc.clone();
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = 480.0;
            engine.scale = scale;
            engine.font_system = Some(&mut renderer.font_system);
            engine.layout(&mut canonical, 640.0);
            finish_initial_cascade(&mut frame);
            assert_initial_font_geometry(&frame.doc.root, &canonical.root);
            assert_eq!(frame.doc.layout_generation, canonical.layout_generation);
            let mut actual = tiny_skia::Pixmap::new((640.0 * scale) as u32, (480.0 * scale) as u32).unwrap();
            let mut expected = tiny_skia::Pixmap::new(actual.width(), actual.height()).unwrap();
            renderer.invalidate_display_list();
            renderer.render(&mut frame.doc, &mut actual, scale);
            renderer.invalidate_display_list();
            renderer.render(&mut canonical, &mut expected, scale);
            assert!(actual.data() == expected.data(), "DPR={scale} firstdiff={:?}",
                actual.data().iter().zip(expected.data()).position(|(a, b)| a != b));
        }
    }

    const FONT_ONLY_INITIAL_HTML: &str = "<style>body{margin:0;background:white}p{margin:0;font:20px/24px 'Initial Completed Font','Rune Cache Fixture'}</style><body><p id=probe>WWii 123 WWii wrapping words</p>";

    fn font_only_initial_fixture(fonts: &mut cosmic_text::FontSystem) -> EngineFrame {
        let mut frame = EngineFrame::new(crate::html::parse_html_with_hooks_defer_cascade(
            FONT_ONLY_INITIAL_HTML, "", |_, _| {},
        ), 640.0, 480.0);
        frame.engine.font_system = Some(fonts as *mut _);
        frame.set_initial_cascade_preparation_enabled(true);
        frame.set_geometry_preparation_enabled(true);
        frame
    }

    fn queue_initial_completed_font(frame: &mut EngineFrame) {
        frame.engine.queue_ready_font_for_test(crate::css::FontFaceDecl {
            family: "Initial Completed Font".into(),
            ..Default::default()
        }, include_bytes!("tests/fixtures/fonts/roboto-v20-latin-regular.eot").to_vec());
    }

    fn assert_initial_font_geometry(actual: &WebCore, expected: &WebCore) {
        assert_eq!(actual.tag, expected.tag);
        assert_eq!(actual.style, expected.style);
        assert_eq!(actual.layout.content_rect, expected.layout.content_rect);
        assert_eq!(actual.layout.padding_rect, expected.layout.padding_rect);
        assert_eq!(actual.layout.border_rect, expected.layout.border_rect);
        assert_eq!(actual.layout.margin_rect, expected.layout.margin_rect);
        assert_eq!(actual.layout.baseline, expected.layout.baseline);
        assert_eq!(actual.layout.line_cache.len(), expected.layout.line_cache.len());
        for (line, reference) in actual.layout.line_cache.iter().zip(&expected.layout.line_cache) {
            assert_eq!((line.x, line.y, line.width, line.height, line.ascent, line.descent),
                (reference.x, reference.y, reference.width, reference.height, reference.ascent, reference.descent));
            assert_eq!(line.char_x, reference.char_x);
        }
        assert_eq!(actual.children.len(), expected.children.len());
        for (child, reference) in actual.children.iter().zip(&expected.children) {
            assert_initial_font_geometry(child, reference);
        }
    }

    #[test]
    fn font_only_initial_cascade_preserves_captured_job_and_geometry_fence() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(true);
        let mut frame = font_only_initial_fixture(&mut fonts);
        assert!(frame.prepare_initial_cascade().is_none());
        let cancelled = frame.initial_cascade_preparation.as_ref().unwrap().cancellation_probe();
        let epoch = frame.initial_cascade_epoch;
        queue_initial_completed_font(&mut frame);
        assert!(frame.engine.poll_pending_fonts_budgeted(32, RESOURCE_POLL_BUDGET));
        // The regular font-completion path changes geometry, not CSS inputs.
        frame.geometry_font_commit_pending = true;
        mark_font_layout_dirty(&mut frame.doc.root);
        frame.needs_layout = true;
        frame.pending_resource_relayout = true;
        assert!(frame.can_stage_initial_cascade());
        assert!(!frame.initial_cascade_preparation_retired);
        assert!(!cancelled());
        assert_eq!(frame.initial_cascade_epoch, epoch);
        assert!(!frame.can_stage_geometry_request());
        assert!(frame.update_committed_pixel_paint().is_empty());
        assert!(frame.visible_geometry_checkpoint().is_none());
        assert!(!frame.first_paint_done && !frame.first_paint_notified);
        start_initial_geometry_for_test(&mut frame);
        assert!(frame.geometry_font_commit_pending,
            "CSS commit must not clear the pending font geometry fence");
        assert_eq!(frame.doc.layout_generation, 0);
        assert!(!frame.first_paint_done);
        assert_eq!(frame.engine.layout_call_count(), 0);
        assert!(frame.update_committed_pixel_paint().is_empty());
        finish_initial_cascade(&mut frame);
        assert!(!frame.geometry_font_commit_pending);
        let mut cold = font_only_initial_fixture(&mut fonts);
        cold.set_initial_cascade_preparation_enabled(false);
        cold.set_geometry_preparation_enabled(false);
        cold.update_frame();
        assert_initial_font_geometry(&frame.doc.root, &cold.doc.root);
    }

    #[test]
    fn font_only_initial_cascade_frame_poll_keeps_latest_font_and_exact_pixels() {
        let mut renderer = crate::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(true));
        let mut frame = font_only_initial_fixture(&mut renderer.font_system);
        assert!(frame.prepare_initial_cascade().is_none());
        let epoch = frame.initial_cascade_epoch;
        queue_initial_completed_font(&mut frame);
        let update = frame.update_frame_detailed();
        assert_eq!(frame.initial_cascade_epoch, epoch,
            "font completion must not invalidate captured CSS inputs");
        assert!(!update.changed && !update.rebuild_display_list,
            "font completion cannot publish before new-font geometry");
        assert!(frame.geometry_font_commit_pending);
        assert_eq!(frame.doc.layout_generation, 0);
        assert_eq!(frame.engine.layout_call_count(), 0);
        assert!(frame.update_committed_pixel_paint().is_empty());
        assert!(!frame.first_paint_done && !frame.first_paint_notified);
        finish_initial_cascade(&mut frame);
        assert!(!frame.geometry_font_commit_pending);
        assert!(frame.first_paint_done);
        assert_eq!(frame.engine.layout_call_count(), 0);
        let mut cold = font_only_initial_fixture(&mut renderer.font_system);
        cold.set_initial_cascade_preparation_enabled(false);
        cold.set_geometry_preparation_enabled(false);
        cold.update_frame();
        assert_initial_font_geometry(&frame.doc.root, &cold.doc.root);
        let mut actual = tiny_skia::Pixmap::new(640, 480).unwrap();
        let mut expected = tiny_skia::Pixmap::new(640, 480).unwrap();
        renderer.invalidate_display_list();
        renderer.render(&mut frame.doc, &mut actual, 1.0);
        renderer.invalidate_display_list();
        renderer.render(&mut cold.doc, &mut expected, 1.0);
        if let Some(index) = actual.data().chunks_exact(4).zip(expected.data().chunks_exact(4))
            .position(|(a, b)| a != b) {
            let offset = index * 4;
            panic!("first differing new-font pixel ({},{}): {:?} != {:?}",
                index % 640, index / 640,
                &actual.data()[offset..offset + 4], &expected.data()[offset..offset + 4]);
        }
    }

    fn start_initial_geometry_for_test(frame: &mut EngineFrame) {
        frame.set_initial_cascade_preparation_enabled(true);
        frame.set_geometry_preparation_enabled(true);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while frame.initial_geometry_epoch.is_none() {
            assert!(std::time::Instant::now() < deadline, "initial geometry was not staged");
            frame.update_frame_detailed();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn initial_geometry_starts_css_images_before_geometry_publication() {
        let mut frame = EngineFrame::new(crate::html::parse_html_with_hooks_defer_cascade(
            "<style>body{margin:0}#probe{width:120px;height:24px;background-image:url(data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAusB9Y9Zl1sAAAAASUVORK5CYII=)}</style><body><div id=probe>Text</div>",
            "", |_, _| {},
        ), 640.0, 480.0);
        start_initial_geometry_for_test(&mut frame);
        let id = crate::dom::query_selector(&frame.doc.root, "#probe").unwrap().node_id;
        assert!(frame.scheduled_images.iter().any(|key|
            key.starts_with(&format!("Background:#{id}:"))));
        assert_eq!(frame.doc.layout_generation, 0);
        assert!(!frame.first_paint_done);
    }

    #[test]
    fn initial_geometry_worker_keeps_owner_geometry_out_of_first_body_update() {
        let mut actual = initial_cascade_fixture();
        let mut reference = initial_cascade_fixture();
        start_initial_geometry_for_test(&mut actual);
        assert_eq!(actual.doc.layout_generation, 0);
        assert!(!actual.first_paint_done);
        assert_eq!(actual.engine.layout_call_count(), 0);
        assert!(actual.initial_cascade_preparation_pending());
        finish_initial_cascade(&mut actual);
        reference.update_frame();
        assert_eq!(actual.doc.layout_generation, 1);
        assert!(actual.first_paint_done);
        assert_eq!(actual.engine.layout_call_count(), 0);
        let actual = crate::dom::query_selector(&actual.doc.root, "#probe").unwrap();
        let reference = crate::dom::query_selector(&reference.doc.root, "#probe").unwrap();
        assert_eq!(actual.style, reference.style);
        assert_eq!(actual.layout.border_rect, reference.layout.border_rect);
    }

    #[test]
    fn initial_geometry_worker_rejects_changed_cascade_before_publication() {
        let mut frame = initial_cascade_fixture();
        start_initial_geometry_for_test(&mut frame);
        frame.add_stylesheet("#probe{width:200px}");
        finish_initial_cascade(&mut frame);
        assert_eq!(frame.doc.layout_generation, 1);
        assert_eq!(crate::dom::query_selector(&frame.doc.root, "#probe")
            .unwrap().layout.content_rect.w, 200.0);
    }

    #[test]
    fn committed_owner_styles_publish_canvas_once_without_repeating_idle_work() {
        let doc = crate::parse_html("<!doctype html><style>html{background:#123}</style><body>Ready</body>");
        let mut frame = EngineFrame::new(doc,320.0,180.0);
        let first = frame.update_frame_detailed();
        assert_eq!(first.canvas_color,Some(crate::Color::rgb(17,34,51)));
        let generation = frame.doc.layout_generation;
        let idle = frame.update_frame_detailed();
        assert_eq!(idle.canvas_color,None);
        assert!(!idle.rebuild_display_list);
        assert_eq!(frame.doc.layout_generation,generation);
    }

    #[test]
    fn initial_geometry_worker_preserves_prior_head_generation() {
        let mut frame = initial_cascade_fixture();
        frame.engine.viewport_h = frame.viewport_h;
        frame.engine.layout(&mut frame.doc, frame.viewport_w);
        let generation = frame.doc.layout_generation;
        assert!(generation > 0);
        frame.set_initial_cascade_preparation_enabled(true);
        frame.update_stream_canvas_styles();
        assert_eq!(frame.doc.layout_generation, generation);
        assert!(!frame.first_paint_done);
        frame.request_initial_body_cascade();
        start_initial_geometry_for_test(&mut frame);
        assert_eq!(frame.doc.layout_generation, generation);
        finish_initial_cascade(&mut frame);
        assert_eq!(frame.doc.layout_generation, generation + 1);
        assert_eq!(frame.engine.layout_call_count(), 0);
    }

    #[test]
    fn prepared_canvas_update_avoids_body_geometry_and_keeps_full_body_request() {
        let mut html = String::from("<style>html{--canvas:#123456;font-size:20px}body{background:var(--canvas)}section{display:flex}p{font-size:30px}</style><body><section>");
        for _ in 0..512 { html.push_str("<div><p>Long body text to measure only after admission</p></div>"); }
        html.push_str("</section></body>");
        let mut frame = EngineFrame::new(crate::parse_html(&html), 320.0, 200.0);
        frame.set_initial_cascade_preparation_enabled(true);
        frame.set_geometry_preparation_enabled(true);
        frame.geometry_font_commit_pending = true;
        let previous = frame.doc.root.style.clone();
        let update = frame.update_stream_canvas_styles();
        assert_eq!(update.canvas_color, Some(crate::types::Color::rgb(18, 52, 86)));
        assert_eq!(frame.engine.layout_call_count(), 0);
        assert_eq!(frame.doc.layout_generation, 0);
        assert!(!frame.first_paint_done && !update.rebuild_display_list);
        assert!(!frame.geometry_font_commit_pending && !frame.needs_paint);
        assert!(std::sync::Arc::ptr_eq(&previous, &frame.doc.root.style),
            "provisional canvas styles must not replace live body inputs");
        let unchanged = frame.update_stream_canvas_styles();
        assert_eq!(unchanged.canvas_color, None);
        assert_eq!(frame.engine.layout_call_count(), 0);
        assert!(frame.needs_immediate_update(), "ready body must not be stranded by canvas-only publication");
        frame.update_frame_detailed();
        finish_initial_cascade(&mut frame);
        assert_eq!(frame.doc.layout_generation, 1);
        assert!(frame.first_paint_done);
        let mut reference = EngineFrame::new(crate::parse_html(&html), 320.0, 200.0);
        reference.update_frame();
        assert_eq!(frame.doc.root.style.as_ref(), reference.doc.root.style.as_ref());
        assert_eq!(frame.doc.root.layout.border_rect, reference.doc.root.layout.border_rect);
    }

    #[test]
    fn prepared_head_canvas_does_not_schedule_idle_body_geometry() {
        let mut frame = EngineFrame::empty(320.0, 200.0);
        frame.set_initial_cascade_preparation_enabled(true);
        frame.start_streaming("https://canvas.test/");
        frame.feed_html_chunk(b"<html><head><style>html{background:red}</style>");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let update = frame.update_stream_canvas_styles();
            if update.canvas_color == Some(crate::types::Color::rgb(255, 0, 0)) { break; }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(frame.doc.layout_generation, 0);
        assert_eq!(frame.engine.layout_call_count(), 0);
        assert!(!frame.needs_immediate_update());
        assert!(!frame.needs_visible_render());
    }

    #[test]
    fn initial_cascade_preparation_defers_publication_and_matches_sync() {
        let mut actual = initial_cascade_fixture();
        let mut reference = initial_cascade_fixture();
        let wakes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = wakes.clone();
        actual.set_resource_wake(Some(std::sync::Arc::new(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::Release);
        })));
        actual.set_initial_cascade_preparation_enabled(true);
        let update = actual.update_frame_detailed();
        assert!(actual.initial_cascade_preparation_pending());
        assert!(!update.changed && !update.rebuild_display_list);
        assert_eq!(actual.doc.layout_generation, 0);
        assert!(!actual.first_paint_done);
        if actual.initial_cascade_worker_running() {
            assert!(!actual.needs_immediate_update());
            assert!(!actual.needs_visible_render());
        }
        finish_initial_cascade(&mut actual);
        reference.update_frame();
        let actual = crate::dom::query_selector(&actual.doc.root, "#probe").unwrap();
        let reference = crate::dom::query_selector(&reference.doc.root, "#probe").unwrap();
        assert_eq!(actual.style.as_ref(), reference.style.as_ref());
        assert_eq!(actual.layout.border_rect, reference.layout.border_rect);
        assert!(wakes.load(std::sync::atomic::Ordering::Acquire) > 0);
    }

    #[test]
    fn initial_cascade_preparation_accepts_first_body_after_head_geometry() {
        let mut frame = initial_cascade_fixture();
        frame.update_stream_canvas_styles();
        let generation = frame.doc.layout_generation;
        assert!(generation > 0);
        assert!(frame.first_paint_done, "default head-canvas callbacks retain legacy behavior");
        frame.set_initial_cascade_preparation_enabled(true);
        frame.request_initial_body_cascade();
        let update = frame.update_frame_detailed();
        assert!(frame.initial_cascade_preparation_pending());
        assert!(!update.rebuild_display_list);
        assert_eq!(frame.doc.layout_generation, generation);
        finish_initial_cascade(&mut frame);
        assert_eq!(frame.doc.layout_generation, generation + 1);
        assert!(frame.first_paint_done && !frame.initial_body_cascade_pending);
    }

    #[test]
    fn initial_body_commit_is_not_satisfied_by_legacy_canvas_first_paint() {
        let mut frame = initial_cascade_fixture();
        frame.update_stream_canvas_styles();
        assert!(frame.first_paint_done);
        assert!(!frame.body_geometry_committed && !frame.has_committed_body_layout());
        let generation = frame.doc.layout_generation;
        assert!(generation > 0);
        assert!(!frame.needs_style && !frame.needs_layout && !frame.doc.style_dirty);
        // The pending first-body request remains real even if no other work is
        // dirty, and even though a legacy canvas callback has already fired.
        frame.set_initial_cascade_preparation_enabled(true);
        frame.set_geometry_preparation_enabled(true);
        assert!(frame.initial_body_cascade_pending);
        assert!(frame.needs_initial_body_cascade());
        assert!(frame.needs_immediate_update() && frame.needs_visible_render());
        frame.update_frame_detailed();
        finish_initial_cascade(&mut frame);
        assert!(frame.doc.layout_generation > generation);
        assert!(!frame.initial_body_cascade_pending);
        assert!(frame.body_geometry_committed && frame.has_committed_body_layout());
        let probe = frame.doc.get_element_by_id("probe").unwrap();
        assert_eq!(frame.doc.get_node(probe).unwrap().layout.content_rect.w, 120.0);

        frame.request_initial_body_cascade();
        assert!(!frame.has_committed_body_layout(), "new body requests revoke the proof");
        frame.update_frame_detailed();
        finish_initial_cascade(&mut frame);
        assert!(frame.has_committed_body_layout());
        frame.start_streaming("about:replacement-body");
        assert!(!frame.has_committed_body_layout(), "navigation cannot inherit body proof");
    }

    #[test]
    fn initial_cascade_disabled_keeps_first_body_synchronous() {
        let mut frame = initial_cascade_fixture();
        frame.request_initial_body_cascade();
        let update = frame.update_frame_detailed();
        assert!(update.changed && update.rebuild_display_list);
        assert_eq!(frame.doc.layout_generation, 1);
        assert!(frame.first_paint_done);
        assert!(!frame.initial_cascade_preparation_pending());
    }

    #[test]
    fn initial_cascade_preparation_revalidates_and_reuses_settled_generated_content() {
        let mut frame = initial_cascade_fixture();
        frame.set_initial_cascade_preparation_enabled(true);
        frame.update_frame_detailed();
        let epoch = frame.initial_cascade_epoch;
        frame.add_stylesheet("#probe{width:180px}");
        assert_ne!(frame.initial_cascade_epoch, epoch);
        finish_initial_cascade(&mut frame);
        assert_eq!(frame.doc.layout_generation, 1);
        assert_eq!(crate::dom::query_selector(&frame.doc.root, "#probe")
            .unwrap().layout.content_rect.w, 180.0);

        let mut frame = initial_cascade_fixture();
        frame.add_stylesheet("#probe::before{content:'Badge';display:block}");
        frame.set_initial_cascade_preparation_enabled(true);
        frame.update_frame_detailed();
        assert!(frame.initial_cascade_preparation_pending());
        assert_eq!(frame.doc.layout_generation, 0);
        finish_initial_cascade(&mut frame);
        assert!(!frame.initial_cascade_preparation_pending());
        assert_eq!(frame.doc.layout_generation, 1);
        assert!(crate::dom::query_selector(&frame.doc.root, "#probe")
            .unwrap().children.iter().any(|node| node.tag == "::before"));

        frame.request_initial_body_cascade();
        let update = frame.update_frame_detailed();
        assert!(frame.initial_cascade_preparation_pending(),
            "authenticated generated input uses settled reconciliation");
        assert!(!update.rebuild_display_list);
        assert_eq!(frame.doc.layout_generation, 1);
        let mut cold = frame.doc.clone();
        let mut canonical = crate::layout::LayoutEngine::new();
        canonical.viewport_h = 480.0;
        canonical.layout(&mut cold, 640.0);
        finish_initial_cascade(&mut frame);
        assert_eq!(frame.doc.layout_generation, 2);
        assert_initial_font_geometry(&frame.doc.root, &cold.root);
    }

    fn initial_settled_start_fixture(fonts: &mut cosmic_text::FontSystem, scale: f32,
        generated: bool, wrappers: bool,
    ) -> EngineFrame {
        let pseudo = if generated { "#owner::before{content:'Badge';display:block;height:20px;background:#def}" } else { "" };
        let content = if wrappers { "Leading text<div id=probe>Block text</div>Trailing text" }
            else { "<div id=probe>Block text</div>" };
        let source = format!("<style>body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}#owner{{width:240px}}#probe{{width:120px;height:24px;color:red}}img{{display:block;width:24px;height:12px}}{pseudo}</style><main id=owner><img id=photo>{content}</main>");
        let mut frame = EngineFrame::new(crate::html::parse_html_with_hooks_defer_cascade(
            &source, "", |_, _| {}), 640.0, 480.0);
        frame.engine.font_system = Some(fonts as *mut _);
        frame.engine.scale = scale;
        frame.set_device_pixel_ratio(scale);
        let photo = frame.doc.get_element_by_id("photo").unwrap();
        let node = frame.doc.find_webcore_mut(photo).unwrap();
        node.image_data = Some(std::sync::Arc::new(vec![37, 97, 157, 255]));
        node.image_width = 1;
        node.image_height = 1;
        node.image_data_width = 1;
        node.image_data_height = 1;
        frame.engine.layout(&mut frame.doc, 640.0);
        frame.set_initial_cascade_preparation_enabled(true);
        frame.request_initial_body_cascade();
        frame.engine.reset_layout_call_count();
        frame
    }

    #[test]
    fn initial_settled_start_generated_wrappers_preserve_resources_and_cold_pixels() {
        for scale in [1.0, 2.0] {
            for (generated, wrappers) in [(true, false), (false, true), (true, true)] {
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                let mut frame = initial_settled_start_fixture(&mut renderer.font_system,
                    scale, generated, wrappers);
                let mut tags = Vec::new();
                Document::walk_all(&frame.doc.root, &mut |node| tags.push(node.tag.clone()));
                assert_eq!(tags.iter().any(|tag| tag == "::before"), generated);
                assert_eq!(tags.iter().any(|tag| tag.starts_with("anonymous-")), wrappers);
                let photo = frame.doc.get_element_by_id("photo").unwrap();
                let payload = frame.doc.find_webcore(photo).unwrap().image_data.clone().unwrap();
                let generation = frame.doc.layout_generation;
                let before = frame.doc.root.clone();
                let mut cold = frame.doc.clone();
                let update = frame.update_frame_detailed();
                assert!(frame.initial_cascade_preparation_pending());
                assert!(!update.rebuild_display_list && !update.changed);
                assert_eq!(frame.engine.layout_call_count(), 0);
                assert_eq!(frame.doc.layout_generation, generation);
                assert_initial_font_geometry(&frame.doc.root, &before);
                assert!(!frame.first_paint_notified, "private CSS cannot notify painted content");
                finish_initial_cascade(&mut frame);
                assert_eq!(frame.doc.layout_generation, generation + 1);
                assert!(std::sync::Arc::ptr_eq(&payload,
                    frame.doc.find_webcore(photo).unwrap().image_data.as_ref().unwrap()));
                let mut canonical = crate::layout::LayoutEngine::new();
                canonical.viewport_h = 480.0;
                canonical.scale = scale;
                canonical.font_system = Some(&mut renderer.font_system);
                canonical.layout(&mut cold, 640.0);
                assert_initial_font_geometry(&frame.doc.root, &cold.root);
                let mut actual = tiny_skia::Pixmap::new((640.0 * scale) as u32, (480.0 * scale) as u32).unwrap();
                let mut expected = tiny_skia::Pixmap::new(actual.width(), actual.height()).unwrap();
                renderer.render(&mut frame.doc, &mut actual, scale);
                renderer.invalidate_display_list();
                renderer.render(&mut cold, &mut expected, scale);
                assert_hover_native_pixels(&actual, &expected);
            }
        }
    }

    #[test]
    fn initial_settled_start_same_count_mutations_retire_and_recompute() {
        for style_mutation in [false, true] {
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut frame = initial_settled_start_fixture(&mut renderer.font_system, 1.0, true, true);
            frame.update_frame_detailed();
            let job = frame.initial_cascade_preparation.as_ref().unwrap();
            let cancelled = job.cancellation_probe();
            let epoch = frame.initial_cascade_epoch;
            let rules = frame.doc.stylesheet.rules.len();
            if style_mutation {
                let probe = frame.doc.get_element_by_id("probe").unwrap();
                std::sync::Arc::make_mut(&mut frame.doc.find_webcore_mut(probe).unwrap().style)
                    .text.color = crate::Color::rgb(0, 0, 255);
            } else {
                frame.doc.stylesheet.rules.iter_mut().find(|rule| rule.original_selector == "#probe")
                    .unwrap().declarations.insert("width".into(), "180px".into());
            }
            frame.mark_style_dirty();
            assert_eq!(frame.doc.stylesheet.rules.len(), rules);
            assert_eq!(frame.initial_cascade_epoch, epoch.wrapping_add(1));
            assert!(cancelled());
            let mut cold = frame.doc.clone();
            finish_initial_cascade(&mut frame);
            let mut canonical = crate::layout::LayoutEngine::new();
            canonical.viewport_h = 480.0;
            canonical.font_system = Some(&mut renderer.font_system);
            canonical.layout(&mut cold, 640.0);
            assert_initial_font_geometry(&frame.doc.root, &cold.root);
            assert_eq!(crate::dom::query_selector(&frame.doc.root, "#probe").unwrap()
                .layout.content_rect.w, if style_mutation { 120.0 } else { 180.0 });
        }
    }

    #[test]
    fn initial_settled_start_retains_native_runtime_and_source_exclusions() {
        for reason in ["native", "shadow", "duplicate", "projected", "runtime", "transition", "unknown-pseudo"] {
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut frame = initial_settled_start_fixture(&mut renderer.font_system, 1.0, true, true);
            match reason {
                "native" => frame.doc.native_state_dirty = true,
                "shadow" => { frame.doc.root.attach_shadow(crate::types::ShadowMode::Open, "<span>Shadow</span>"); },
                "duplicate" => frame.doc.root.children[0].node_id = frame.doc.root.node_id,
                "projected" => { frame.doc.root.data.insert(crate::types::PROJECTED_SLOT_MARKER.into(), "1".into()); },
                "runtime" => { frame.doc.animation_overrides.insert(frame.doc.root.node_id, Vec::new()); },
                "transition" => { frame.doc.transition_states.insert(frame.doc.root.node_id, Vec::new()); },
                _ => frame.doc.root.children[0].tag = "::unsupported".into(),
            }
            let generation = frame.doc.layout_generation;
            let result = frame.prepare_initial_cascade();
            assert!(!frame.initial_cascade_preparation_pending(), "reason={reason}");
            assert_eq!(result, if reason == "native" { None } else { Some(false) }, "reason={reason}");
            assert_eq!(frame.doc.layout_generation, generation);
            assert_eq!(frame.engine.layout_call_count(), 0);
        }
    }

    #[test]
    fn initial_cascade_invalidation_cancels_before_completion_poll() {
        let mut frame = initial_cascade_fixture();
        frame.set_initial_cascade_preparation_enabled(true);
        frame.update_frame_detailed();
        let cancelled = frame.initial_cascade_preparation.as_ref().unwrap().cancellation_probe();
        assert!(!cancelled());
        frame.add_stylesheet("#probe{width:180px}");
        assert!(cancelled(), "obsolete work must be cancelled by invalidation, not a later poll");
        assert_eq!(frame.doc.layout_generation, 0);
        finish_initial_cascade(&mut frame);
        assert_eq!(frame.doc.layout_generation, 1);
        assert_eq!(crate::dom::query_selector(&frame.doc.root, "#probe")
            .unwrap().layout.content_rect.w, 180.0);
    }

    #[test]
    fn initial_cascade_admission_captures_all_already_ready_css_once() {
        let mut frame = initial_cascade_fixture();
        let slot = frame.doc.document_stylesheets.len();
        frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: "about:ready-sheet".into(), media: String::new(),
        });
        frame.set_initial_cascade_preparation_enabled(true);
        frame.request_initial_body_cascade();
        let publication = frame.ensure_stylesheet_sender();
        for width in 100..228 {
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author(&format!("#probe{{width:{width}px}}"));
            publication.publish(crate::types::PendingStylesheetResult::fragment(
                slot, "about:ready-sheet".into(), sheet, String::new()));
        }
        let epoch = frame.initial_cascade_epoch;
        assert!(frame.prepare_initial_cascade().is_none());
        assert!(!publication.has_ready());
        assert_eq!(frame.initial_cascade_epoch, epoch.wrapping_add(1));
        assert!(frame.initial_cascade_preparation.is_some());
        assert_eq!(frame.doc.layout_generation, 0);
        finish_initial_cascade(&mut frame);
        assert_eq!(frame.doc.layout_generation, 1);
        assert_eq!(crate::dom::query_selector(&frame.doc.root, "#probe")
            .unwrap().layout.content_rect.w, 227.0);
    }
    fn inactive_linked_publication_fixture() -> (EngineFrame, usize, String) {
        let mut frame = initial_cascade_fixture();
        frame.doc.base_url = "https://inactive-publication.test/".into();
        let slot = frame.doc.document_stylesheets.len();
        let url = "https://inactive-publication.test/deferred.css".to_string();
        frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: url.clone(), media: "(max-width:600px)".into(),
        });
        (frame, slot, url)
    }

    #[test]
    fn inactive_linked_publication_preserves_initial_epoch_and_prepared_job() {
        let (mut frame, slot, url) = inactive_linked_publication_fixture();
        let loaded = crate::load_stylesheet_cached(
            "inactive-publication-imports".into(), url.clone(), String::new(),
            std::sync::Arc::new(|url| match url {
                "https://inactive-publication.test/deferred.css" => Ok(
                    "@import 'imported.css' (min-width:300px);#probe{color:blue}".into()),
                "https://inactive-publication.test/imported.css" => Ok(
                    ":root{--deferred-width:180px}#probe{width:var(--deferred-width)}".into()),
                _ => Err(format!("unexpected test URL: {url}")),
            }), None, false, |_| {},
        );
        let publication = frame.ensure_stylesheet_sender();
        publication.begin(slot, &url);
        frame.set_initial_cascade_preparation_enabled(true);
        frame.request_initial_body_cascade();
        assert!(frame.prepare_initial_cascade().is_none());
        let cancelled = frame.initial_cascade_preparation.as_ref().unwrap().cancellation_probe();
        let job = frame.initial_cascade_preparation.as_ref().unwrap() as *const _;
        let epoch = frame.initial_cascade_epoch;
        let style = frame.doc.root.style.clone();
        let dirty = frame.doc.style_dirty;
        let rules = frame.doc.stylesheet.rules.len();
        let variables = frame.doc.stylesheet.variables.clone();
        for replace in [false, true] {
            let sheet = loaded.sheet.clone();
            let update = if replace {
                crate::types::PendingStylesheetResult::replace(slot, url.clone(), sheet, String::new())
            } else {
                crate::types::PendingStylesheetResult::fragment(slot, url.clone(), sheet, String::new())
            };
            publication.publish(update);
            publication.complete(slot, &url);
            assert!(!frame.poll_streamed_stylesheets());
            assert_eq!(frame.initial_cascade_epoch, epoch);
            assert_eq!(frame.initial_cascade_preparation.as_ref().unwrap() as *const _, job);
            assert!(!cancelled());
            assert!(!frame.initial_cascade_preparation_retired);
            assert!(std::sync::Arc::ptr_eq(&style, &frame.doc.root.style));
            assert_eq!(frame.doc.style_dirty, dirty);
            assert_eq!(frame.doc.stylesheet.rules.len(), rules);
            assert_eq!(frame.doc.stylesheet.variables, variables);
            assert!(!frame.pending_resource_restyle && !frame.pending_resource_relayout);
            assert!(frame.doc.loaded_stylesheet_slots.contains_key(&slot));
            assert!(frame.doc.loaded_linked_stylesheets.contains_key(&url));
        }
        finish_initial_cascade(&mut frame);
        let probe = frame.doc.get_element_by_id("probe").unwrap();
        assert_eq!(frame.doc.get_node(probe).unwrap().layout.content_rect.w, 120.0);
        frame.set_viewport(480.0, 480.0);
        frame.update_frame();
        let node = frame.doc.get_node(probe).unwrap();
        assert_eq!(node.layout.content_rect.w, 180.0);
        assert_eq!(node.style.text.color, crate::Color::rgb(0, 0, 255));
        frame.set_viewport(200.0, 480.0);
        frame.update_frame();
        assert_eq!(frame.doc.get_node(probe).unwrap().layout.content_rect.w, 120.0,
            "stored import media must still be evaluated after activation");
    }

    #[test]
    fn inactive_linked_publication_keeps_active_duplicate_url_invalidation() {
        let (mut frame, slot, url) = inactive_linked_publication_fixture();
        frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: "deferred.css".into(), media: String::new(),
        });
        let publication = frame.ensure_stylesheet_sender();
        frame.set_initial_cascade_preparation_enabled(true);
        frame.request_initial_body_cascade();
        assert!(frame.prepare_initial_cascade().is_none());
        let cancelled = frame.initial_cascade_preparation.as_ref().unwrap().cancellation_probe();
        let epoch = frame.initial_cascade_epoch;
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("#probe{width:175px}");
        publication.publish(crate::types::PendingStylesheetResult::fragment(
            slot, url, sheet, String::new()));
        assert!(frame.poll_streamed_stylesheets());
        assert_eq!(frame.initial_cascade_epoch, epoch.wrapping_add(1));
        assert!(cancelled());
        finish_initial_cascade(&mut frame);
        assert_eq!(crate::dom::query_selector(&frame.doc.root, "#probe")
            .unwrap().layout.content_rect.w, 175.0);
    }

    #[test]
    fn inactive_linked_publication_keeps_nested_active_shadow_consumer() {
        for media in ["screen", "(max-width:0px)"] {
            let (mut frame, slot, url) = inactive_linked_publication_fixture();
            frame.doc.root.attach_shadow(crate::types::ShadowMode::Open, "<div></div>");
            let outer = frame.doc.root.shadow_root.as_mut().unwrap();
            outer.children[0].attach_shadow(crate::types::ShadowMode::Open, "<p>Shadow</p>");
            let inner = outer.children[0].shadow_root.as_mut().unwrap();
            inner.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
                href: "deferred.css".into(), media: media.into(),
            });
            let publication = frame.ensure_stylesheet_sender();
            let epoch = frame.initial_cascade_epoch;
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author("p{color:blue}");
            publication.publish(crate::types::PendingStylesheetResult::fragment(
                slot, url.clone(), sheet, String::new()));
            let active = media == "screen";
            assert_eq!(frame.poll_streamed_stylesheets(), active);
            assert_eq!(frame.initial_cascade_epoch, epoch.wrapping_add(u64::from(active)));
            assert!(frame.doc.loaded_linked_stylesheets.contains_key(&url));
            let inner = frame.doc.root.shadow_root.as_ref().unwrap().children[0]
                .shadow_root.as_ref().unwrap();
            assert_eq!(inner.stylesheet.rules.iter().any(|rule|
                rule.original_selector == "p" && rule.declarations.get("color").is_some_and(|v| v == "blue")), active);
        }
    }

    #[test]
    fn inactive_linked_publication_ready_active_batch_keeps_future_pending() {
        let (mut frame, inactive, inactive_url) = inactive_linked_publication_fixture();
        let first = frame.doc.document_stylesheets.len();
        for name in ["first", "second", "future"] {
            frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
                href: format!("https://inactive-publication.test/{name}.css"), media: String::new(),
            });
        }
        let publication = frame.ensure_stylesheet_sender();
        let future = "https://inactive-publication.test/future.css";
        publication.begin(first + 2, future);
        for (slot, url, css) in [
            (inactive, inactive_url.as_str(), ":root{--batch-width:999px}#probe{width:999px}"),
            (first, "https://inactive-publication.test/first.css", "#probe{width:var(--batch-width)}"),
            (first + 1, "https://inactive-publication.test/second.css", ":root{--batch-width:190px}#probe{color:blue}"),
        ] {
            publication.begin(slot, url);
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author(css);
            publication.publish(crate::types::PendingStylesheetResult::fragment(
                slot, url.into(), sheet, String::new()));
            publication.complete(slot, url);
        }
        frame.set_initial_cascade_preparation_enabled(true);
        frame.request_initial_body_cascade();
        let epoch = frame.initial_cascade_epoch;
        assert!(frame.prepare_initial_cascade().is_none());
        assert_eq!(frame.initial_cascade_epoch, epoch.wrapping_add(1));
        assert!(!publication.has_ready());
        assert!(publication.is_pending(first + 2, future));
        assert!(frame.doc.loaded_stylesheet_slots.contains_key(&inactive));
        assert!(frame.doc.loaded_stylesheet_slots.contains_key(&first));
        assert!(frame.doc.loaded_stylesheet_slots.contains_key(&(first + 1)));
        assert!(!frame.doc.loaded_stylesheet_slots.contains_key(&(first + 2)));
        finish_initial_cascade(&mut frame);
        let node = crate::dom::query_selector(&frame.doc.root, "#probe").unwrap();
        assert_eq!(node.layout.content_rect.w, 190.0);
        assert_eq!(node.style.text.color, crate::Color::rgb(0, 0, 255));
        assert!(publication.is_pending(first + 2, future));
    }

    #[test]
    fn inactive_linked_publication_future_first_slot_does_not_block_correct_paint() {
        let base = "https://inactive-first-slot.test/";
        let mut frame = EngineFrame::new(crate::html::parse_html_with_hooks_defer_cascade(
            "<body><div id=probe></div>", base, |_, _| {},
        ), 320.0, 200.0);
        frame.doc.document_stylesheets = vec![
            crate::types::DocumentStylesheet::Linked {
                href: "future.css".into(), media: "(max-width:0px)".into(),
            },
            crate::types::DocumentStylesheet::Linked {
                href: "ready.css".into(), media: "screen".into(),
            },
        ];
        let publication = frame.ensure_stylesheet_sender();
        let future = format!("{base}future.css");
        let ready = format!("{base}ready.css");
        publication.begin(0, &future);
        publication.begin(1, &ready);
        assert!(frame.initial_stylesheet_pending(), "the first active sheet is not ready yet");
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("body{margin:0;background:white}#probe{width:80px;height:40px;background:rgb(17,34,51)}");
        publication.publish(crate::types::PendingStylesheetResult::fragment(
            1, ready.clone(), sheet, "screen".into()));
        publication.complete(1, &ready);
        assert!(!frame.defer_initial_style_until_ready());
        assert!(!frame.initial_stylesheet_pending());
        assert!(publication.is_pending(0, &future));
        frame.set_initial_cascade_preparation_enabled(true);
        frame.request_initial_body_cascade();
        assert!(frame.prepare_initial_cascade().is_none());
        assert!(frame.initial_cascade_preparation.is_some());
        finish_initial_cascade(&mut frame);
        assert!(frame.first_paint_done);
        assert!(publication.is_pending(0, &future));
        assert!(frame.doc.pending_stylesheets.is_some());
        assert!(!frame.has_pending_style_or_resource_commit());
        let node = crate::dom::query_selector(&frame.doc.root, "#probe").unwrap();
        assert_eq!(node.layout.content_rect.w, 80.0);
        assert_eq!(node.layout.content_rect.h, 40.0);
        let mut renderer = crate::renderer::Renderer::new();
        let mut pixels = tiny_skia::Pixmap::new(320, 200).unwrap();
        renderer.render(&mut frame.doc, &mut pixels, 1.0);
        let offset = (20 * 320 + 20) * 4;
        assert_eq!(&pixels.data()[offset..offset + 4], &[17, 34, 51, 255]);
        assert!(publication.is_pending(0, &future));
    }
    use crate::Color;

    fn legacy_cascaded_streaming_frame(base_url: &str) -> EngineFrame {
        let mut doc = crate::html::parse_html("<html></html>");
        doc.root.children.clear();
        crate::html::arena_wiring::rebuild_arena_from_tree(&mut doc.arena, &mut doc.root);
        doc.rebuild_node_index();
        doc.stylesheet = crate::css::ua_sheet::ua_stylesheet_for_mode(doc.quirks);
        let mut frame = EngineFrame::new(doc, 640.0, 240.0);
        frame.reset_streaming_state(base_url, true);
        frame
    }

    #[test]
    fn preparsed_streaming_constructor_defers_cascade_and_preserves_root_identity() {
        let base = "https://example.test/initial/";
        let mut actual = EngineFrame::new_preparsed_streaming(640.0, 240.0, base);
        let mut reference = legacy_cascaded_streaming_frame(base);
        assert_eq!(actual.doc.root.node_id, reference.doc.root.node_id);
        assert_eq!(actual.doc.next_node_id, reference.doc.next_node_id);
        assert_eq!(actual.doc.arena.len(), reference.doc.arena.len());
        assert!(actual.doc.root.children.is_empty());
        assert_eq!(actual.doc.arena.children(crate::dom::arena::NodeId(actual.doc.root.node_id)).count(), 0);
        assert!(actual.doc.get_node(actual.doc.root.node_id).is_some());
        assert_eq!(actual.stream_node_ids.len(), 1);
        assert_eq!(actual.stream_node_ids[&Vec::new()], actual.doc.root.node_id);
        assert_eq!(actual.doc.quirks, reference.doc.quirks);
        assert_eq!(actual.doc.base_url, base);
        assert_eq!((actual.doc.viewport_w, actual.doc.viewport_h), (640.0, 240.0));
        assert!(actual.doc.style_dirty, "the skeleton must not have run an initial cascade");
        assert_eq!(actual.doc.layout_generation, 0);
        assert_eq!(actual.engine.layout_call_count(), 0);
        assert!(actual.streaming_parser.is_none());
        assert!(!actual.html_stream_complete && !actual.first_paint_done);
        assert!(actual.needs_style && actual.needs_layout && actual.needs_paint);
        assert_eq!(actual.doc.create_element("section"), reference.doc.create_element("section"));
    }

    #[test]
    fn deferred_streaming_initialization_matches_cascaded_skeleton_after_first_layout() {
        fn parity(actual: &WebCore, reference: &WebCore) {
            assert_eq!(actual.node_id, reference.node_id);
            assert_eq!(actual.tag, reference.tag);
            assert_eq!(actual.text, reference.text);
            assert_eq!(actual.attributes, reference.attributes);
            assert_eq!(actual.style.as_ref(), reference.style.as_ref(), "{}", actual.tag);
            assert_eq!(actual.layout.content_rect, reference.layout.content_rect, "{}", actual.tag);
            assert_eq!(actual.layout.padding_rect, reference.layout.padding_rect);
            assert_eq!(actual.layout.border_rect, reference.layout.border_rect);
            assert_eq!(actual.layout.margin_rect, reference.layout.margin_rect);
            assert_eq!(actual.layout.scroll_width, reference.layout.scroll_width);
            assert_eq!(actual.layout.scroll_height, reference.layout.scroll_height);
            assert_eq!(actual.layout.line_cache.len(), reference.layout.line_cache.len());
            for (actual, reference) in actual.layout.line_cache.iter().zip(&reference.layout.line_cache) {
                assert_eq!([actual.x, actual.y, actual.width, actual.height, actual.ascent, actual.descent],
                    [reference.x, reference.y, reference.width, reference.height, reference.ascent, reference.descent]);
                assert_eq!(actual.char_x, reference.char_x);
            }
            assert_eq!(actual.children.len(), reference.children.len());
            for (actual, reference) in actual.children.iter().zip(&reference.children) {
                parity(actual, reference);
            }
        }
        for html in [
            "<!doctype html><html lang=en><head><style>html{font-size:62.5%}body{margin:0}\
             main{display:flex;flex-direction:column;min-height:100vh}p{margin:0;font-size:2rem}</style></head>\
             <body><main><p>Hello streamed words</p><input id=probe value=hello></main></body></html>",
            "<body><input id=probe style='width:100px;padding:5px;border:2px solid' value=hello>\
             <p>Quirks-mode words</p></body>",
            "<!doctype html><body><style>@media(min-width:500px){p{color:red}}\
             @media(min-resolution:2dppx){p{padding:12px}}</style><p>Viewport and DPR</p></body>",
        ] {
            let base = "https://example.test/parity/";
            let mut actual = EngineFrame::new_preparsed_streaming(640.0, 240.0, base);
            let mut reference = legacy_cascaded_streaming_frame(base);
            actual.set_device_pixel_ratio(2.0);
            reference.set_device_pixel_ratio(2.0);
            let mut parser = crate::StreamingParser::new(base);
            for chunk in html.as_bytes().chunks(17) {
                reference.feed_html_chunk(chunk);
                actual.feed_preparsed_mutations(&parser.feed(chunk));
            }
            reference.finish_loading();
            actual.feed_preparsed_mutations(&parser.finish());
            actual.finish_loading();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while actual.doc.has_pending_async_inline_stylesheets() {
                assert!(std::time::Instant::now() < deadline, "inline CSS did not complete");
                actual.poll_streamed_stylesheets();
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            actual.update_frame();
            reference.update_frame();
            assert_eq!(actual.doc.quirks, reference.doc.quirks);
            assert_eq!(actual.doc.stylesheet.rules.len(), reference.doc.stylesheet.rules.len());
            assert_eq!(actual.doc.next_node_id, reference.doc.next_node_id);
            assert_eq!(actual.doc.arena.len(), reference.doc.arena.len());
            parity(&actual.doc.root, &reference.doc.root);
        }
    }

    #[test]
    fn preparsed_streaming_reset_detaches_navigation_state_and_preserves_host_wiring() {
        let mut frame = EngineFrame::new_preparsed_streaming(640.0, 240.0, "https://example.test/old/");
        frame.set_device_pixel_ratio(2.0);
        frame.feed_html_chunk(b"<!doctype html><body><p id=old>Old page</p>");
        frame.update_frame();
        assert!(frame.first_paint_done);
        frame.set_cache_dir(Some("stream-reset-cache".into()));
        frame.set_resource_wake(Some(std::sync::Arc::new(|| {})));
        frame.set_geometry_preparation_enabled(true);
        let mut fonts = cosmic_text::FontSystem::new_with_locale_and_db(
            "en-US".into(), fontdb::Database::new(),
        );
        let font_pointer = &mut fonts as *mut _;
        frame.engine.font_system = Some(font_pointer);
        frame.engine.scale = 1.5;
        let old_images = frame.doc.images_in_flight.clone();
        old_images.store(3, std::sync::atomic::Ordering::SeqCst);
        let (image_tx, image_rx) = std::sync::mpsc::sync_channel(1);
        frame.image_tx = Some(image_tx);
        let (video_tx, video_rx) = std::sync::mpsc::sync_channel(1);
        frame.video_tx = Some(video_tx);
        frame.scheduled_stylesheets.insert("old.css".into());
        frame.pending_stylesheet_schedules.push_back((0, "old.css".into(), String::new()));
        frame.scheduled_images.insert("old.png".into());
        frame.scheduled_videos.insert((1, "old.webm".into()));
        frame.pending_resource_relayout = true;
        frame.pending_resource_restyle = true;
        frame.pending_resource_targeted_restyle = true;
        frame.pending_density_reselection = true;
        frame.geometry_font_commit_pending = true;
        frame.last_resource_relayout = Some(std::time::Instant::now());
        frame.start_preparsed_streaming("https://example.test/new/");
        assert_eq!(frame.doc.device_pixel_ratio, 2.0);
        assert_eq!(frame.doc.quirks, crate::html::doctype::quirks_mode(None));
        assert_eq!(frame.doc.layout_generation, 0);
        assert!(frame.doc.root.children.is_empty());
        assert!(frame.doc.get_element_by_id("old").is_none());
        assert_eq!(frame.doc.base_url, "https://example.test/new/");
        assert!(frame.streaming_parser.is_none());
        assert!(!frame.first_paint_done && !frame.html_stream_complete);
        assert_eq!(frame.last_scroll_height, 0.0);
        assert_eq!(frame.engine.font_system, Some(font_pointer));
        assert_eq!(frame.engine.scale, 1.5);
        assert!(!frame.engine.has_pending_fonts());
        assert!(frame.doc.pending_images.is_none());
        assert_eq!(frame.doc.images_in_flight.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(!std::sync::Arc::ptr_eq(&old_images, &frame.doc.images_in_flight));
        assert!(matches!(image_rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected)));
        assert!(matches!(video_rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected)));
        assert!(frame.stylesheet_tx.is_none() && frame.video_rx.is_none());
        assert!(frame.scheduled_stylesheets.is_empty() && frame.pending_stylesheet_schedules.is_empty());
        assert!(frame.scheduled_images.is_empty() && frame.scheduled_videos.is_empty());
        assert!(!frame.pending_resource_relayout && !frame.pending_resource_restyle
            && !frame.pending_resource_targeted_restyle && !frame.pending_density_reselection
            && !frame.geometry_font_commit_pending);
        assert!(frame.last_resource_relayout.is_none());
        assert!(frame.geometry_preparation_enabled && frame.resource_wake.is_some());
        assert_eq!(frame.cache_dir.as_deref(), Some("stream-reset-cache"));
        assert_eq!(frame.engine.resource_cache_dir.as_deref(), Some("stream-reset-cache"));
        frame.start_streaming("https://example.test/raw/");
        assert!(frame.streaming_parser.is_some(), "raw streaming must retain its local parser");
        assert_eq!(frame.doc.device_pixel_ratio, 2.0);
    }

    #[test]
    fn native_progress_frame_readiness_stops_and_reenters_without_css_animation() {
        let mut frame = EngineFrame::new(crate::parse_html(
            "<style>body{margin:0}progress{display:block;width:120px;height:20px}</style>\
             <body><progress id=p></progress><div style='height:800px'></div>"), 240.0, 160.0);
        let first = frame.update_frame_detailed();
        assert_eq!(first.native_progress.damage.len(), 1);
        assert!(frame.has_animations());
        assert!(!frame.doc.needs_animation_frame, "native progress is not a fabricated CSS animation");
        let id = frame.doc.get_element_by_id("p").unwrap();
        let visits = frame.native_progress.discovery_visits_for_test();
        for _ in 0..20 { frame.update_frame_detailed(); }
        assert_eq!(frame.native_progress.discovery_visits_for_test(), visits);
        frame.mark_layout_dirty();
        frame.update_frame_detailed();
        assert_eq!(frame.native_progress.discovery_visits_for_test(), visits,
            "geometry-only layout must not rediscover progress elements");
        frame.scroll_to(0.0, 300.0);
        frame.update_frame_detailed();
        assert!(!frame.has_animations(), "offscreen controls stop the native timer");
        frame.scroll_to(0.0, 0.0);
        let returned = frame.update_frame_detailed();
        assert_eq!(returned.native_progress.damage.len(), 1);
        assert!(frame.has_animations(), "scroll publication itself resumes the timer");
        frame.doc.set_attribute(id, "value", "invalid");
        frame.mark_style_dirty();
        frame.update_frame_detailed();
        assert!(!frame.has_animations(), "present invalid value is determinate zero");
        frame.doc.remove_attribute(id, "value");
        frame.mark_style_dirty();
        assert_eq!(frame.update_frame_detailed().native_progress.damage.len(), 1);
        assert!(frame.has_animations());
        frame.set_body_html("<progress id=new></progress>");
        let replaced = frame.update_frame_detailed();
        let new = frame.doc.get_element_by_id("new").unwrap();
        assert!(replaced.native_progress.samples.iter().any(|&(candidate, sample)| candidate == new && sample.is_some()));
        assert!(!replaced.native_progress.samples.iter().any(|&(candidate, _)| candidate == id));
        frame.load_html("<body>No progress</body>");
        frame.update_frame_detailed();
        assert!(!frame.has_animations(), "navigation resets native timelines and discovery");
    }

    #[test]
    fn settled_resize_frame_request_clears_on_independent_mutation_and_policy() {
        for cause in 0..6 {
            let (mut frame, _) = geometry_preparation_fixture();
            frame.set_viewport(400.0, 200.0);
            assert!(frame.resize_style_request && frame.needs_style);
            match cause {
                0 => frame.mark_style_dirty(),
                1 => frame.mark_layout_dirty(),
                2 => frame.set_geometry_preparation_enabled(false),
                3 => frame.retire_geometry_preparation(),
                4 => { assert!(frame.set_device_pixel_ratio(2.0)); }
                _ => frame.reset_streaming_state("", false),
            }
            assert!(!frame.resize_style_request, "cause={cause}");
        }
    }

    #[test]
    fn completed_viewport_resize_projection_preserves_paint_native_and_retirement_gates() {
        for cause in 0..7 {
            let (mut frame, _) = geometry_preparation_fixture();
            frame.set_viewport(400.0, 200.0);
            frame.update_frame_detailed();
            assert!(frame.geometry_preparation.as_ref().unwrap().is_prepared_resize());
            assert!(frame.needs_idle_update(), "scheduling must still poll");
            assert!(!frame.completed_viewport_work_pending());
            match cause {
                0 => {
                    frame.doc.root.layout.paint_dirty = true;
                    frame.mark_paint_dirty();
                }
                1 => frame.doc.native_state_dirty = true,
                2 => frame.retire_geometry_preparation(),
                3 => frame.geometry_preparation.as_mut().unwrap().cancel(),
                4 => frame.pending_resource_relayout = true,
                5 => frame.geometry_font_commit_pending = true,
                _ => frame.pending_resource_targeted_restyle = true,
            }
            assert!(frame.completed_viewport_work_pending(), "cause={cause}");
        }
    }

    #[test]
    fn settled_resize_frame_pending_preserves_style_geometry_then_commits_cold_geometry() {
        let (mut frame, id) = geometry_preparation_fixture();
        let style = frame.doc.get_node(id).unwrap().style.clone();
        let before = frame.doc.get_node(id).unwrap().layout.border_rect;
        let generation = frame.doc.layout_generation;
        frame.set_viewport(400.0, 200.0);
        assert!(frame.can_stage_geometry_request());
        frame.engine.reset_layout_call_count();
        assert_eq!(frame.prepare_requested_geometry(), None);
        assert!(frame.geometry_preparation.as_ref().unwrap().is_prepared_resize());
        assert!(frame.initial_geometry_epoch.is_none());
        assert!(!frame.resize_style_request && !frame.needs_style && !frame.needs_layout);
        assert_eq!(frame.engine.layout_call_count(), 0);
        assert_eq!(frame.doc.layout_generation, generation);
        assert!(std::sync::Arc::ptr_eq(&style, &frame.doc.get_node(id).unwrap().style));
        assert_eq!(frame.doc.get_node(id).unwrap().layout.border_rect, before);
        finish_geometry_preparation(&mut frame);
        let mut cold = EngineFrame::new(crate::html::parse_html(
            "<style>body{margin:0}</style><img id=probe width=40 height=20>"), 400.0, 200.0);
        cold.update_frame();
        let cold_id = cold.doc.get_element_by_id("probe").unwrap();
        assert_eq!(frame.doc.root.layout.border_rect, cold.doc.root.layout.border_rect);
        assert_eq!(frame.doc.get_node(id).unwrap().layout.border_rect,
            cold.doc.get_node(cold_id).unwrap().layout.border_rect);
        assert_eq!(frame.doc.get_node(id).unwrap().style, cold.doc.get_node(cold_id).unwrap().style);
        assert_eq!(frame.doc.layout_generation, generation.wrapping_add(1));
        assert!(!frame.resize_style_request);
    }

    #[test]
    fn settled_resize_frame_ineligible_consumes_classification_not_style_request() {
        let (mut frame, id) = geometry_preparation_fixture();
        frame.set_style(id, "font-size", "5vw");
        frame.update_frame();
        frame.set_viewport(400.0, 200.0);
        assert!(frame.resize_style_request);
        assert_eq!(frame.prepare_requested_geometry(), Some(false));
        assert!(!frame.resize_style_request && frame.needs_style && frame.needs_layout);
        assert!(frame.geometry_preparation.is_none());
        finish_geometry_preparation(&mut frame);
        assert!(!frame.resize_style_request && !frame.needs_style && !frame.needs_layout);
        let mut cold = EngineFrame::new(crate::html::parse_html(
            "<style>body{margin:0}</style><img id=probe width=40 height=20 style='font-size:5vw'>"), 400.0, 200.0);
        cold.update_frame();
        let cold_id = cold.doc.get_element_by_id("probe").unwrap();
        assert_eq!(frame.doc.get_node(id).unwrap().style.font.font_size,
            cold.doc.get_node(cold_id).unwrap().style.font.font_size);
        assert_eq!(frame.doc.get_node(id).unwrap().layout.border_rect,
            cold.doc.get_node(cold_id).unwrap().layout.border_rect);
    }

    #[test]
    fn settled_resize_frame_rapid_receipt_cancels_predecessor_but_queued_bit_is_not_receipt() {
        let (mut frame, _) = geometry_preparation_fixture();
        let generation = frame.doc.layout_generation;
        frame.set_viewport(400.0, 200.0);
        assert_eq!(frame.prepare_requested_geometry(), None);
        let cancelled = frame.geometry_preparation.as_ref().unwrap().cancellation_probe();
        frame.set_viewport(420.0, 200.0);
        assert!(cancelled());
        assert!(frame.resize_style_request && frame.needs_style && frame.needs_layout);
        assert_eq!(frame.doc.layout_generation, generation, "predecessor must not publish");
        finish_geometry_preparation(&mut frame);
        assert_eq!(frame.viewport(), (420.0, 200.0));
        assert_eq!(frame.doc.layout_generation, generation.wrapping_add(1));
        assert!(!frame.resize_style_request);

        let (mut queued, _) = geometry_preparation_fixture();
        queued.set_viewport(400.0, 200.0);
        assert!(queued.resize_style_request && queued.geometry_preparation.is_none());
        queued.set_viewport(420.0, 200.0);
        assert!(!queued.resize_style_request, "unstarted queued Boolean cannot authenticate source");
        queued.update_frame();
        assert!(queued.geometry_preparation.is_none() && !queued.needs_style && !queued.needs_layout);
    }

    #[test]
    fn settled_resize_frame_staged_sync_recovery_works_without_initial_epoch() {
        use crate::layout::preparation::PreparationPoll;
        let (mut frame, _) = geometry_preparation_fixture();
        frame.set_viewport(400.0, 200.0);
        assert_eq!(frame.prepare_requested_geometry(), None);
        assert!(frame.initial_geometry_epoch.is_none());
        let generation = frame.doc.layout_generation;
        let result = frame.geometry_preparation.as_mut().unwrap().finish_staged_synchronously(
            &mut frame.doc, &mut frame.engine, 400.0, 200.0);
        assert_eq!(result, PreparationPoll::Applied);
        assert_eq!(frame.doc.layout_generation, generation.wrapping_add(1));
        frame.retire_geometry_preparation_with(GeometryRetirement::Applied);
        assert!(!frame.resize_style_request);
    }

    #[test]
    fn settled_resize_frame_raw_resize_listener_recascades_117px_with_one_canonical_prepare() {
        let (mut frame, id) = geometry_preparation_fixture();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = calls.clone();
        frame.doc.add_event_listener(crate::dom::events::WINDOW_TARGET, "resize",
            Box::new(move |_, doc| {
                observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                doc.set_attribute(id, "style", "width:117px");
            }), crate::dom::events::ListenerOptions::capture(false));
        frame.set_viewport(400.0, 200.0);
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert!(!frame.resize_style_request && frame.needs_style);
        assert!(!frame.can_stage_geometry_request());
        let (_, paths) = crate::layout::resize_provenance_counts::measure(|| frame.update_frame());
        assert_eq!(paths, [1, 0, 0], "one canonical full preparation, no repeated fallback");
        assert_eq!(frame.doc.get_node(id).unwrap().style.box_.width, crate::types::CssLength::Px(117.0));
        assert_eq!(frame.doc.get_node(id).unwrap().layout.border_rect.w, 117.0);
        assert!(!frame.resize_style_request && !frame.needs_style && !frame.needs_layout);
        let (_, paths) = crate::layout::resize_provenance_counts::measure(|| frame.update_frame());
        assert_eq!(paths, [0; 3], "consumed resize must not prepare again");
    }

    #[test]
    fn settled_resize_frame_stale_effective_css_requests_fresh_canonical_styles() {
        let (mut frame, id) = geometry_preparation_fixture();
        let generation = frame.doc.layout_generation;
        frame.set_viewport(400.0, 200.0);
        assert_eq!(frame.prepare_requested_geometry(), None);
        frame.doc.stylesheet.parse_and_add_author("#probe{width:117px}");
        assert!(!frame.doc.style_dirty, "exercise the effective-source guard");
        let (_, paths) = crate::layout::resize_provenance_counts::measure(||
            finish_geometry_preparation(&mut frame));
        assert_eq!(paths, [1, 0, 0], "stale styles need exactly one fresh canonical pass");
        assert_eq!(frame.doc.layout_generation, generation.wrapping_add(1));
        assert_eq!(frame.doc.get_node(id).unwrap().style.box_.width, crate::types::CssLength::Px(117.0));
        assert_eq!(frame.doc.get_node(id).unwrap().layout.border_rect.w, 117.0);
        assert!(!frame.needs_style && !frame.needs_layout && !frame.resize_style_request);
    }

    #[test]
    fn settled_resize_frame_direct_retirement_preserves_invalid_style_obligation() {
        for changed in [false, true] {
            for policy in [false, true] {
                let (mut frame, id) = geometry_preparation_fixture();
                let generation = frame.doc.layout_generation;
                frame.set_viewport(400.0, 200.0);
                assert_eq!(frame.prepare_requested_geometry(), None);
                if changed {
                    frame.doc.stylesheet.parse_and_add_author("#probe{width:117px}");
                }
                if policy { frame.set_geometry_preparation_enabled(false); }
                else { frame.retire_geometry_preparation(); frame.needs_layout = true; }
                assert_eq!(frame.doc.style_dirty, changed);
                assert_eq!(frame.needs_style, changed);
                let (_, paths) = crate::layout::resize_provenance_counts::measure(||
                    finish_geometry_preparation(&mut frame));
                assert_eq!(paths[0], usize::from(changed), "only invalid styles require a full cascade");
                assert_eq!(frame.doc.layout_generation, generation.wrapping_add(1));
                assert_eq!(frame.doc.get_node(id).unwrap().layout.border_rect.w,
                    if changed { 117.0 } else { 40.0 });
                assert!(!frame.needs_style && !frame.needs_layout);
            }
        }
    }

    fn geometry_preparation_fixture() -> (EngineFrame, u32) {
        let doc = crate::html::parse_html("<style>body{margin:0}</style><img id=probe width=40 height=20>");
        let mut frame = EngineFrame::new(doc, 320.0, 200.0);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("probe").unwrap();
        frame.set_geometry_preparation_enabled(true);
        (frame, id)
    }

    fn request_geometry_width(frame: &mut EngineFrame, id: u32, width: u32) {
        // Change a geometry input without scheduling a CSS cascade.
        let node = frame.doc.get_box_by_id_mut(id).unwrap();
        node.style = std::sync::Arc::new({
            let mut style = node.style.as_ref().clone();
            style.box_.width = crate::types::CssLength::Px(width as f32);
            style
        });
        crate::css::cascade::mark_layout_subtree_dirty(&mut frame.doc.root);
        frame.mark_layout_dirty();
    }

    fn finish_geometry_preparation(frame: &mut EngineFrame) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while frame.geometry_preparation_pending() || frame.needs_layout {
            assert!(std::time::Instant::now() < deadline, "geometry worker did not finish");
            frame.update_frame_detailed();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    fn visible_geometry_owner_fixture() -> EngineFrame {
        let mut frame = visible_geometry_owner_unsubscribed_fixture();
        frame.set_visible_geometry_consumer_enabled(true);
        frame
    }

    pub(crate) fn mark_browser_checkpoint_previously_published(frame: &mut EngineFrame) {
        frame.initial_geometry_epoch = None;
    }

    pub(crate) fn browser_checkpoint_fixture(display: crate::types::Display) -> EngineFrame {
        let (mut doc, engine) = crate::layout::preparation::tests::styled_checkpoint_fixture(display, 0);
        doc.rebuild_node_index();
        let mut frame = EngineFrame::new(doc, 100.0, 50.0);
        frame.engine = engine;
        frame.engine.reset_layout_call_count();
        frame.needs_style = false;
        frame.initial_body_cascade_pending = false;
        frame.initial_geometry_epoch = Some(frame.initial_cascade_epoch);
        frame.set_geometry_preparation_enabled(true);
        frame
    }

    pub(crate) fn pause_browser_checkpoint(frame: &mut EngineFrame) -> impl FnOnce() + use<> {
        let mut pause = pause_visible_geometry_owner(frame);
        move || pause.release()
    }

    fn visible_geometry_owner_unsubscribed_fixture() -> EngineFrame {
        let (mut doc, engine) = crate::layout::preparation::tests::styled_checkpoint_fixture(
            crate::types::Display::Block, 0);
        doc.rebuild_node_index();
        let mut frame = EngineFrame::new(doc, 100.0, 50.0);
        assert!(!frame.visible_geometry_consumer_enabled);
        frame.engine = engine;
        frame.engine.reset_layout_call_count();
        frame.needs_style = false;
        frame.initial_body_cascade_pending = false;
        frame.initial_geometry_epoch = Some(frame.initial_cascade_epoch);
        frame.set_geometry_preparation_enabled(true);
        frame
    }

    struct VisibleGeometryOwnerPause(Option<std::sync::mpsc::Sender<()>>);

    impl VisibleGeometryOwnerPause {
        fn release(&mut self) {
            if let Some(sender) = self.0.take() { let _ = sender.send(()); }
        }
    }

    impl Drop for VisibleGeometryOwnerPause {
        fn drop(&mut self) { self.release(); }
    }

    fn pause_visible_geometry_owner(frame: &mut EngineFrame) -> VisibleGeometryOwnerPause {
        use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
        let (announced, announcement) = std::sync::mpsc::channel();
        let (resume, resumed) = std::sync::mpsc::channel();
        let pause = VisibleGeometryOwnerPause(Some(resume));
        let resumed = Mutex::new(resumed);
        let once = AtomicBool::new(false);
        frame.set_resource_wake(Some(Arc::new(move || {
            if !once.swap(true, Ordering::AcqRel) {
                let _ = announced.send(());
                let _ = resumed.lock().unwrap().recv();
            }
        })));
        assert_eq!(frame.prepare_requested_geometry(), None);
        announcement.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(frame.geometry_preparation.as_ref().unwrap().running());
        pause
    }


    fn image_poll_evidence_frame_count(phase: crate::profile::Phase) -> u64 {
        crate::profile::snapshot().timings[phase as usize].count
    }

    fn image_poll_evidence_frame_fixture() -> (EngineFrame, u32) {
        let (mut frame, id) = geometry_preparation_fixture();
        let node = frame.doc.find_webcore_mut(id).unwrap();
        node.resolved_src = "memory:evidence".into();
        node.attributes.insert("src", "memory:evidence");
        node.native_image_requests = None;
        node.image_load_failed = false;
        std::sync::Arc::make_mut(&mut node.style).box_.height = CssLength::Auto;
        // This fixture injects the producer's canonical completion channel;
        // don't schedule an unrelated real fetch when completion runs discovery.
        frame.scheduled_images.insert(format!("Element:#{id}:memory:evidence"));
        frame.last_resource_relayout = None;
        frame.engine.reset_layout_call_count();
        (frame, id)
    }

    fn image_poll_evidence_frame_send(frame: &mut EngineFrame, id: u32) {
        let tx = frame.ensure_image_sender();
        frame.doc.images_in_flight.store(0, std::sync::atomic::Ordering::Release);
        tx.send(crate::types::PendingImageResult::Dimensions {
            node_id: id, path: Vec::new(), target: crate::types::PendingImageTarget::Element,
            url: "memory:evidence".into(), width: 80, height: 40,
        }).unwrap();
    }

    #[test]
    #[ignore = "global profiler assertions: run image_poll_evidence_frame_ alone with --ignored --test-threads=1"]
    fn image_poll_evidence_frame_actual_resource_admission_consumes_real_poll_once() {
        use crate::profile::Phase;
        let _budget = crate::types::document_core::ImagePollExpiryTestScope::new(false);
        let (mut frame, id) = image_poll_evidence_frame_fixture();
        crate::profile::enable();
        let generation = frame.doc.layout_generation;
        image_poll_evidence_frame_send(&mut frame, id);
        frame.update_frame_detailed();
        assert_eq!(frame.doc.find_webcore(id).unwrap().image_width, 80);
        assert!(frame.geometry_preparation.is_some(), "must admit an actual geometry worker");
        assert_eq!(frame.doc.layout_generation, generation, "admission must not commit prematurely");
        assert!(frame.geometry_image_poll_evidence.is_none(), "admission must consume its observation");
        for phase in [Phase::ImagePollEvidenceProcessed, Phase::ImagePollEvidenceDimensionMessages,
            Phase::ImagePollEvidenceNaturalChangedCopies, Phase::ImagePollEvidenceRelayoutPolls,
            Phase::GeometryAdmissionImageProcessed, Phase::GeometryAdmissionImageDimensionMessages,
            Phase::GeometryAdmissionImageNaturalChangedCopies, Phase::GeometryAdmissionImageRelayoutPolls,
            Phase::GeometryAdmissionResourceRelayout, Phase::GeometryAdmissionImageStopEmptyComplete] {
            assert_eq!(image_poll_evidence_frame_count(phase), 1, "{phase:?}");
        }
        assert_eq!(image_poll_evidence_frame_count(Phase::GeometryAdmissionNoImageObservation), 0);
        finish_geometry_preparation(&mut frame);
        assert!(frame.geometry_preparation.is_none());
        assert_eq!(image_poll_evidence_frame_count(Phase::GeometryAdmissionImageProcessed), 1,
            "polling/committing the existing worker must not report a second admission");
    }

    #[test]
    #[ignore = "global profiler assertions: run image_poll_evidence_frame_ alone with --ignored --test-threads=1"]
    fn image_poll_evidence_frame_epoch_change_discards_real_poll_at_actual_admission() {
        use crate::profile::Phase;
        let _budget = crate::types::document_core::ImagePollExpiryTestScope::new(false);
        let (mut frame, id) = image_poll_evidence_frame_fixture();
        crate::profile::enable();
        // Deterministically exercise the existing batching branch, without sleeps.
        frame.last_resource_relayout = Some(std::time::Instant::now()
            + std::time::Duration::from_secs(3600));
        image_poll_evidence_frame_send(&mut frame, id);
        // A live producer retains the receiver and exercises coalescing.
        frame.doc.images_in_flight.store(1, std::sync::atomic::Ordering::Release);
        frame.update_frame_detailed();
        assert!(frame.geometry_preparation.is_none());
        assert!(frame.pending_resource_relayout);
        let (old_epoch, evidence) = frame.geometry_image_poll_evidence.unwrap();
        assert_eq!(evidence.processed, 1);
        crate::profile::reset();
        assert_ne!(crate::profile::epoch(), old_epoch);
        frame.mark_layout_dirty();
        assert!(frame.can_stage_geometry_request());
        // Real canonical admission entry, no fabricated job or observation.
        assert_eq!(frame.prepare_requested_geometry(), None);
        assert!(frame.geometry_preparation.is_some());
        assert!(frame.geometry_image_poll_evidence.is_none());
        assert_eq!(image_poll_evidence_frame_count(Phase::GeometryAdmissionNoImageObservation), 1);
        assert_eq!(image_poll_evidence_frame_count(Phase::GeometryAdmissionImageProcessed), 0);
        assert_eq!(image_poll_evidence_frame_count(Phase::GeometryAdmissionResourceRelayout), 1);
        finish_geometry_preparation(&mut frame);
    }

    #[test]
    #[ignore = "global profiler assertions: run image_poll_evidence_frame_ alone with --ignored --test-threads=1"]
    fn image_poll_evidence_frame_document_reset_clears_real_deferred_poll() {
        use crate::profile::Phase;
        let _budget = crate::types::document_core::ImagePollExpiryTestScope::new(false);
        let (mut frame, id) = image_poll_evidence_frame_fixture();
        crate::profile::enable();
        frame.last_resource_relayout = Some(std::time::Instant::now()
            + std::time::Duration::from_secs(3600));
        image_poll_evidence_frame_send(&mut frame, id);
        frame.doc.images_in_flight.store(1, std::sync::atomic::Ordering::Release);
        frame.update_frame_detailed();
        assert!(frame.geometry_preparation.is_none());
        assert_eq!(frame.geometry_image_poll_evidence.unwrap().1.processed, 1);
        frame.start_streaming("https://evidence.test/new");
        assert!(frame.geometry_image_poll_evidence.is_none());
        assert!(frame.geometry_preparation.is_none());
        assert_eq!(image_poll_evidence_frame_count(Phase::GeometryAdmissionImageProcessed), 0);
        assert_eq!(image_poll_evidence_frame_count(Phase::GeometryAdmissionNoImageObservation), 0);
    }

    #[test]
    #[ignore = "global profiler assertions: run image_poll_evidence_frame_ alone with --ignored --test-threads=1"]
    fn image_poll_evidence_frame_running_worker_defers_actual_ready_queue_without_fake_poll() {
        use crate::profile::Phase;
        let _budget = crate::types::document_core::ImagePollExpiryTestScope::new(false);
        let mut frame = visible_geometry_owner_fixture();
        crate::profile::enable();
        let mut pause = pause_visible_geometry_owner(&mut frame);
        assert!(frame.geometry_preparation.as_ref().unwrap().running());
        assert!(frame.geometry_image_poll_evidence.is_none());
        let tx = frame.ensure_image_sender();
        tx.send(crate::types::PendingImageResult::Dimensions {
            node_id: 0, path: vec![usize::MAX],
            target: crate::types::PendingImageTarget::Element,
            url: "memory:queued-during-worker".into(), width: 17, height: 9,
        }).unwrap();
        crate::profile::reset(); // Observe only the held worker's next owner turn.
        frame.update_frame_detailed();
        assert!(frame.geometry_preparation.as_ref().unwrap().running());
        assert!(frame.geometry_image_poll_evidence.is_none());
        for phase in [Phase::ImagePollEvidencePolls, Phase::ImagePollEvidenceProcessed,
            Phase::GeometryAdmissionImagePolls, Phase::GeometryAdmissionNoImageObservation] {
            assert_eq!(image_poll_evidence_frame_count(phase), 0, "{phase:?}");
        }
        assert!(matches!(frame.doc.pending_images.as_ref().unwrap().try_recv(),
            Ok(crate::types::PendingImageResult::Dimensions { width: 17, height: 9, .. })),
            "existing deferral must preserve the actual queued message");
        pause.release();
        wait_geometry_retirement_test_worker(&frame);
        finish_geometry_preparation(&mut frame);
    }

    #[test]
    #[ignore = "global profiler assertions: run image_poll_evidence_frame_ alone with --ignored --test-threads=1"]
    fn image_poll_evidence_frame_sync_consumption_does_not_leak_into_next_worker() {
        use crate::profile::Phase;
        let _budget = crate::types::document_core::ImagePollExpiryTestScope::new(false);
        let (mut frame, id) = image_poll_evidence_frame_fixture();
        frame.set_geometry_preparation_enabled(false);
        crate::profile::enable();
        image_poll_evidence_frame_send(&mut frame, id);
        frame.update_frame_detailed();
        assert!(frame.geometry_preparation.is_none());
        assert!(frame.engine.layout_call_count() > 0, "must consume through real owner layout");
        assert!(!frame.pending_resource_relayout && !frame.needs_layout);
        assert!(frame.geometry_image_poll_evidence.is_none());
        assert_eq!(image_poll_evidence_frame_count(Phase::ImagePollEvidenceProcessed), 1);
        assert_eq!(image_poll_evidence_frame_count(Phase::GeometryAdmissionImageProcessed), 0);

        frame.set_geometry_preparation_enabled(true);
        request_geometry_width(&mut frame, id, 120);
        frame.update_frame_detailed();
        assert!(frame.geometry_preparation.is_some(), "next request must admit a real worker");
        assert_eq!(image_poll_evidence_frame_count(Phase::GeometryAdmissionImageStopNoReceiver), 1);
        assert_eq!(image_poll_evidence_frame_count(Phase::GeometryAdmissionImageProcessed), 0,
            "consumed image result must not be attributed again to a later worker");
        finish_geometry_preparation(&mut frame);
    }

    struct GeometryRetirementProbe(Option<(bool, Vec<crate::profile::Phase>, usize)>);
    impl GeometryRetirementProbe {
        fn new(enabled: bool) -> Self {
            Self(GEOMETRY_RETIREMENT_TEST.with(|state|
                state.replace(Some((enabled, Vec::new(), 0)))))
        }
        fn phases(&self) -> Vec<crate::profile::Phase> {
            GEOMETRY_RETIREMENT_TEST.with(|state| state.borrow().as_ref().unwrap().1.clone())
        }
        fn epoch_reads(&self) -> usize {
            GEOMETRY_RETIREMENT_TEST.with(|state| state.borrow().as_ref().unwrap().2)
        }
    }
    impl Drop for GeometryRetirementProbe {
        fn drop(&mut self) {
            GEOMETRY_RETIREMENT_TEST.with(|state| *state.borrow_mut() = self.0.take());
        }
    }

    fn wait_geometry_retirement_test_worker(frame: &EngineFrame) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while frame.geometry_preparation.as_ref().is_some_and(|job| job.running()) {
            assert!(std::time::Instant::now() < deadline, "geometry worker did not finish");
            std::thread::yield_now();
        }
    }

    #[test]
    fn geometry_retirement_attribution_running_first_cause_and_duplicate() {
        use crate::profile::Phase;
        let probe = GeometryRetirementProbe::new(true);
        let mut frame = visible_geometry_owner_fixture();
        let mut pause = pause_visible_geometry_owner(&mut frame);
        frame.note_geometry_invalidation(Phase::GeometryRetireCauseCss);
        frame.note_geometry_invalidation(Phase::GeometryRetireCauseHtml);
        frame.retire_geometry_preparation_with(GeometryRetirement::Invalidated(
            Phase::GeometryRetireCauseFonts));
        frame.retire_geometry_preparation();
        assert_eq!(probe.phases(), [Phase::GeometryRetireRunning, Phase::GeometryRetireCauseCss]);
        assert!(frame.geometry_preparation_retired);
        pause.release();
        wait_geometry_retirement_test_worker(&frame);
        frame.retire_geometry_preparation();
        assert_eq!(probe.phases(), [Phase::GeometryRetireRunning, Phase::GeometryRetireCauseCss]);
        assert!(frame.geometry_preparation.is_none());
    }

    #[test]
    fn geometry_retirement_attribution_completed_uncollected_not_running() {
        use crate::profile::Phase;
        let probe = GeometryRetirementProbe::new(true);
        let mut frame = visible_geometry_owner_fixture();
        let mut pause = pause_visible_geometry_owner(&mut frame);
        pause.release();
        wait_geometry_retirement_test_worker(&frame);
        frame.note_geometry_invalidation(Phase::GeometryRetireCauseIntrinsicImage);
        frame.retire_geometry_preparation();
        assert_eq!(probe.phases(), [Phase::GeometryRetireCompleted, Phase::GeometryRetireCauseIntrinsicImage]);
        assert!(frame.geometry_preparation.is_none());
        frame.retire_geometry_preparation();
        assert_eq!(probe.phases().len(), 2);
    }

    #[test]
    fn geometry_retirement_attribution_applied_wins_running_teardown_race() {
        use crate::profile::Phase;
        let probe = GeometryRetirementProbe::new(true);
        let mut frame = visible_geometry_owner_fixture();
        let mut pause = pause_visible_geometry_owner(&mut frame);
        assert!(frame.geometry_preparation.as_ref().unwrap().running());
        // Exercise the exact retirement boundary used after Applied, with the
        // worker held running to make teardown/result ordering deterministic.
        frame.note_geometry_invalidation(Phase::GeometryRetireCauseGenericStyle);
        frame.retire_geometry_preparation_with(GeometryRetirement::Applied);
        assert_eq!(probe.phases(), [Phase::GeometryRetireAppliedCleanup]);
        frame.retire_geometry_preparation();
        assert_eq!(probe.phases(), [Phase::GeometryRetireAppliedCleanup]);
        pause.release();
        wait_geometry_retirement_test_worker(&frame);
    }

    #[test]
    fn geometry_retirement_attribution_stale_and_unsupported_cleanup() {
        use crate::profile::Phase;
        for (outcome, expected) in [(GeometryRetirement::Stale, Phase::GeometryRetireStaleCleanup),
            (GeometryRetirement::Unsupported, Phase::GeometryRetireUnsupportedRecovery)] {
            let probe = GeometryRetirementProbe::new(true);
            let mut frame = visible_geometry_owner_fixture();
            let mut pause = pause_visible_geometry_owner(&mut frame);
            frame.retire_geometry_preparation_with(outcome);
            frame.retire_geometry_preparation();
            assert_eq!(probe.phases(), [expected]);
            pause.release();
            wait_geometry_retirement_test_worker(&frame);
        }
    }

    #[test]
    fn geometry_retirement_attribution_disabled_skips_latch_epoch_and_counters() {
        use crate::profile::Phase;
        let probe = GeometryRetirementProbe::new(false);
        let mut frame = visible_geometry_owner_fixture();
        let mut pause = pause_visible_geometry_owner(&mut frame);
        frame.note_geometry_invalidation(Phase::GeometryRetireCauseCss);
        frame.note_history_geometry_invalidation();
        assert!(frame.geometry_retirement_cause.is_none());
        frame.retire_geometry_preparation();
        assert!(probe.phases().is_empty());
        assert_eq!(probe.epoch_reads(), 0);
        assert!(frame.geometry_preparation_retired, "disabled profiling preserves real retirement");
        pause.release();
        wait_geometry_retirement_test_worker(&frame);
    }

    #[test]
    fn geometry_retirement_attribution_viewport_history_and_generic_callers() {
        use crate::profile::Phase;
        for case in 0..4 {
            let probe = GeometryRetirementProbe::new(true);
            let mut frame = visible_geometry_owner_fixture();
            let mut pause = pause_visible_geometry_owner(&mut frame);
            let expected = match case {
                0 => { frame.set_viewport(110.0, 50.0); Phase::GeometryRetireCauseViewport }
                1 => { frame.note_history_geometry_invalidation(); Phase::GeometryRetireCauseHistory }
                2 => { frame.mark_style_dirty(); Phase::GeometryRetireCauseGenericStyle }
                _ => { frame.mark_layout_dirty(); Phase::GeometryRetireCauseGenericLayout }
            };
            frame.note_geometry_invalidation(Phase::GeometryRetireCauseHtml);
            frame.retire_geometry_preparation();
            assert_eq!(probe.phases(), [Phase::GeometryRetireRunning, expected], "case={case}");
            pause.release();
            wait_geometry_retirement_test_worker(&frame);
        }
    }

    #[test]
    fn geometry_retirement_attribution_new_job_resets_cause_and_applied_poll_cleans_up() {
        use crate::profile::Phase;
        let probe = GeometryRetirementProbe::new(true);
        let (mut frame, id) = geometry_preparation_fixture();
        // No present job means no terminal event, even for explicit causes.
        frame.note_geometry_invalidation(Phase::GeometryRetireCauseHtml);
        frame.retire_geometry_preparation();
        assert!(probe.phases().is_empty());
        // Simulate leftover diagnostics from a previous profiling session/job.
        frame.geometry_retirement_cause = Some((0, Phase::GeometryRetireCauseCss));
        request_geometry_width(&mut frame, id, 80);
        frame.update_frame_detailed();
        assert!(frame.geometry_preparation.is_some());
        assert!(frame.geometry_retirement_cause.is_none());
        wait_geometry_retirement_test_worker(&frame);
        finish_geometry_preparation(&mut frame);
        assert_eq!(probe.phases(), [Phase::GeometryRetireAppliedCleanup]);
        assert!(frame.geometry_preparation.is_none());
    }

    #[test]
    fn page_reuse_idle_diagnostic_reports_geometry_running_completed_and_retired() {
        let mut frame = visible_geometry_owner_fixture();
        assert_eq!(frame.page_reuse_idle_diagnostic()["geometry_job"]["state"], "absent");
        let mut pause = pause_visible_geometry_owner(&mut frame);
        let generation = frame.doc.layout_generation;
        assert_eq!(frame.page_reuse_idle_diagnostic()["geometry_job"]["state"], "running");
        frame.geometry_preparation_retired = true;
        assert_eq!(frame.page_reuse_idle_diagnostic()["geometry_job"]["state"], "retired_running");
        frame.geometry_preparation_retired = false;
        pause.release();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while frame.geometry_preparation.as_ref().unwrap().running() {
            assert!(std::time::Instant::now() < deadline, "geometry worker did not complete");
            std::thread::yield_now();
        }
        assert_eq!(frame.page_reuse_idle_diagnostic()["geometry_job"]["state"], "completed_uncollected");
        assert_eq!(frame.doc.layout_generation, generation);
        assert!(frame.geometry_preparation.is_some(), "query must not collect the result");
        frame.geometry_preparation_retired = true;
        assert_eq!(frame.page_reuse_idle_diagnostic()["geometry_job"]["state"], "retired_completed");
    }

    #[test]
    fn initial_geometry_retirement_yields_without_duplicate_owner_layout() {
        let mut frame = visible_geometry_owner_fixture();
        frame.set_initial_cascade_preparation_enabled(true);
        frame.initial_body_cascade_pending = true;
        let mut pause = pause_visible_geometry_owner(&mut frame);
        frame.mark_style_dirty();
        let generation = frame.doc.layout_generation;
        frame.engine.reset_layout_call_count();
        let update = frame.update_frame_detailed();
        assert!(frame.geometry_preparation_retired);
        assert!(frame.geometry_preparation.as_ref().unwrap().running());
        assert_eq!(frame.engine.layout_call_count(), 0,
            "initial source changes must not duplicate a retiring worker on the UI thread");
        assert!(frame.needs_style && frame.needs_layout && frame.doc.style_dirty);
        assert!(frame.needs_paint);
        assert!(frame.visible_geometry_checkpoint().is_none());
        assert_eq!(frame.doc.layout_generation, generation);
        assert!(!update.changed && !update.rebuild_display_list && !frame.first_paint_done);
        pause.release();
        finish_geometry_preparation(&mut frame);
        assert!(frame.first_paint_done && !frame.needs_style && !frame.needs_layout);
        assert!(!frame.doc.style_dirty);
        assert!(frame.doc.layout_generation > generation);
        assert_eq!(frame.engine.layout_call_count(), 0,
            "cleanup must resume staged work, not synchronous owner geometry");
    }

    #[test]
    fn initial_geometry_retirement_keeps_explicit_processing_barriers() {
        for case in 0..4 {
            let mut frame = visible_geometry_owner_fixture();
            frame.set_initial_cascade_preparation_enabled(true);
            frame.initial_body_cascade_pending = true;
            let mut pause = pause_visible_geometry_owner(&mut frame);
            frame.mark_style_dirty();
            frame.engine.reset_layout_call_count();
            let update = match case {
                0 => { frame.resize(120.0, 50.0); frame.update_frame_detailed() }
                1 => frame.update_frame_detailed_with_visible_input_priority(),
                2 => {
                    frame.doc.hovered_box = 7;
                    frame.doc.hover_changed = true;
                    frame.update_frame_detailed()
                }
                _ => frame.commit_font_change(),
            };
            assert!(frame.engine.layout_call_count() > 0, "explicit processing case {case}");
            assert!(update.rebuild_display_list && frame.first_paint_done, "case {case}");
            assert!(frame.visible_geometry_checkpoint().is_none());
            pause.release();
            finish_geometry_preparation(&mut frame);
        }
    }

    struct VisibleGeometryOwnerCallbacks(std::sync::Arc<[std::sync::atomic::AtomicUsize; 3]>);

    impl EngineCallbacks for VisibleGeometryOwnerCallbacks {
        fn on_first_paint(&mut self) { self.0[0].fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
        fn on_layout_complete(&mut self, _: f32) { self.0[1].fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
        fn on_scroll_height_changed(&mut self, _: f32) { self.0[2].fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
    }

    #[test]
    fn visible_geometry_owner_retains_before_commit_and_acknowledges_once() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let mut frame = visible_geometry_owner_fixture();
        let callbacks = Arc::new(std::array::from_fn(|_| AtomicUsize::new(0)));
        frame.set_callbacks(VisibleGeometryOwnerCallbacks(callbacks.clone()));
        let listeners = Arc::new(AtomicUsize::new(0));
        let observed = listeners.clone();
        frame.doc.add_event_listener(7, "probe", Box::new(move |_, _| {
            observed.fetch_add(1, Ordering::Relaxed);
        }), crate::dom::events::ListenerOptions::default());
        let generation = frame.doc.layout_generation;
        let before = frame.doc.root.layout.border_rect;
        let mut pause = pause_visible_geometry_owner(&mut frame);
        let update = frame.update_frame_detailed();
        assert!(update.visible_geometry_ready && update.changed);
        assert!(!update.rebuild_display_list);
        let (identity, snapshot) = frame.visible_geometry_checkpoint().unwrap();
        let identity = identity.clone();
        assert_eq!(snapshot.completed[0].path, vec![0, 0]);
        assert_eq!(frame.doc.layout_generation, generation);
        assert_eq!(frame.doc.root.layout.border_rect, before);
        assert_eq!(frame.engine.layout_call_count(), 0);
        assert!(!frame.first_paint_done && !frame.first_paint_notified);
        assert!(callbacks.iter().all(|count| count.load(Ordering::Relaxed) == 0));
        assert!(frame.acknowledge_visible_geometry_paint(&identity));
        assert!(frame.acknowledge_visible_geometry_paint(&identity));
        assert_eq!(callbacks[0].load(Ordering::Relaxed), 1);
        assert_eq!(callbacks[1].load(Ordering::Relaxed), 0);
        assert_eq!(callbacks[2].load(Ordering::Relaxed), 0);
        assert!(!frame.first_paint_done);
        assert_eq!(frame.doc.layout_generation, generation);
        let repeated = frame.update_frame_detailed();
        assert!(!repeated.visible_geometry_ready && !repeated.rebuild_display_list);
        pause.release();
        finish_geometry_preparation(&mut frame);
        assert!(frame.visible_geometry_checkpoint().is_none() && frame.visible_geometry.is_none());
        assert!(frame.first_paint_done);
        assert_eq!(frame.doc.layout_generation, generation + 1);
        assert_eq!(frame.engine.layout_call_count(), 0);
        assert_eq!(callbacks[0].load(Ordering::Relaxed), 1);
        assert_eq!(callbacks[1].load(Ordering::Relaxed), 1);
        frame.dispatch_event(&mut crate::dom::events::DomEvent::new("probe", 7));
        assert_eq!(listeners.load(Ordering::Relaxed), 1);
        assert!(!frame.acknowledge_visible_geometry_paint(&identity));
    }

    #[test]
    fn visible_geometry_owner_revalidates_every_access_and_acknowledgment() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        for change in 0..8 {
            let mut frame = visible_geometry_owner_fixture();
            let callbacks = Arc::new(std::array::from_fn(|_| AtomicUsize::new(0)));
            frame.set_callbacks(VisibleGeometryOwnerCallbacks(callbacks.clone()));
            let mut pause = pause_visible_geometry_owner(&mut frame);
            frame.update_frame_detailed();
            let identity = frame.visible_geometry_checkpoint().unwrap().0.clone();
            let mut fonts = Box::new(crate::layout::inline_layout::cache_test_font_system(false));
            match change {
                0 => frame.doc.root.children[0].children[2].text.push_str(" changed"),
                1 => Arc::make_mut(&mut frame.doc.root.children[0].children[0].style).text.color = Color::rgb(1, 2, 3),
                2 => frame.doc.root.children[0].children[0].image_data = Some(Arc::new(vec![0; 4])),
                3 => frame.doc.scroll_y = 1.0,
                4 => frame.viewport_w += 1.0,
                5 => frame.engine.font_system = Some(&mut *fonts),
                6 => frame.doc.layout_generation += 1,
                _ => frame.initial_cascade_epoch = frame.initial_cascade_epoch.wrapping_add(1),
            }
            assert!(frame.visible_geometry_checkpoint().is_none(), "source mutation {change}");
            assert!(!frame.acknowledge_visible_geometry_paint(&identity), "source mutation {change}");
            assert!(!frame.first_paint_done && !frame.first_paint_notified);
            assert!(callbacks.iter().all(|count| count.load(Ordering::Relaxed) == 0));
            frame.retire_geometry_preparation();
            assert!(frame.visible_geometry.is_none());
            frame.engine.font_system = None;
            pause.release();
        }
    }

    #[test]
    fn visible_geometry_owner_rejects_same_generation_replacement_and_retires_without_join() {
        let mut frame = visible_geometry_owner_fixture();
        let mut first_pause = pause_visible_geometry_owner(&mut frame);
        frame.update_frame_detailed();
        let old_identity = frame.visible_geometry_checkpoint().unwrap().0.clone();
        let generation = frame.doc.layout_generation;
        let epoch = frame.initial_cascade_epoch;
        frame.retire_geometry_preparation();
        assert!(frame.visible_geometry.is_none() && frame.geometry_preparation_retired);
        assert!(frame.geometry_preparation.as_ref().unwrap().running());
        assert!(!frame.acknowledge_visible_geometry_paint(&old_identity));
        assert!(frame.geometry_cleanup_blocks_restart(true));
        first_pause.release();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while frame.geometry_preparation.as_ref().unwrap().running() && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(!frame.geometry_preparation.as_ref().unwrap().running());
        assert!(!frame.geometry_cleanup_blocks_restart(false));
        frame.needs_layout = true;
        let mut second_pause = pause_visible_geometry_owner(&mut frame);
        frame.update_frame_detailed();
        assert_eq!(frame.doc.layout_generation, generation);
        assert_eq!(frame.initial_cascade_epoch, epoch);
        assert!(frame.visible_geometry_checkpoint().is_some());
        assert!(!frame.geometry_preparation.as_ref().unwrap().matches_identity(&old_identity));
        assert!(frame.visible_geometry_checkpoint_for(&old_identity).is_none());
        assert!(!frame.acknowledge_visible_geometry_paint(&old_identity));
        let current_identity = frame.visible_geometry_checkpoint().unwrap().0.clone();
        assert!(frame.acknowledge_visible_geometry_paint(&current_identity));
        assert!(!frame.first_paint_done);
        frame.retire_geometry_preparation();
        second_pause.release();
    }

    #[test]
    fn visible_geometry_owner_document_reset_discards_snapshot_and_notification_state() {
        for streaming in [false, true] {
            let mut frame = visible_geometry_owner_fixture();
            let mut pause = pause_visible_geometry_owner(&mut frame);
            frame.update_frame_detailed();
            let identity = frame.visible_geometry_checkpoint().unwrap().0.clone();
            assert!(frame.acknowledge_visible_geometry_paint(&identity));
            assert!(frame.first_paint_notified && !frame.first_paint_done);
            if streaming { frame.start_streaming("https://visible-owner.test/"); }
            else { frame.load_html("<div>Replacement document</div>"); }
            assert!(frame.visible_geometry.is_none());
            assert!(!frame.visible_geometry_ready_pending);
            assert!(!frame.first_paint_notified && !frame.first_paint_done);
            assert!(!frame.acknowledge_visible_geometry_paint(&identity));
            pause.release();
        }
    }

    #[test]
    fn visible_geometry_owner_full_commit_without_ack_keeps_legacy_notification() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let mut frame = visible_geometry_owner_fixture();
        let callbacks = Arc::new(std::array::from_fn(|_| AtomicUsize::new(0)));
        frame.set_callbacks(VisibleGeometryOwnerCallbacks(callbacks.clone()));
        let mut pause = pause_visible_geometry_owner(&mut frame);
        frame.update_frame_detailed();
        assert!(frame.visible_geometry_checkpoint().is_some());
        assert!(!frame.first_paint_done && !frame.first_paint_notified);
        assert!(callbacks.iter().all(|count| count.load(Ordering::Relaxed) == 0));
        pause.release();
        finish_geometry_preparation(&mut frame);
        assert!(frame.first_paint_done && frame.first_paint_notified);
        assert_eq!(callbacks[0].load(Ordering::Relaxed), 1);
        assert_eq!(callbacks[1].load(Ordering::Relaxed), 1);
        assert!(frame.visible_geometry.is_none());
    }

    #[test]
    fn visible_geometry_owner_default_full_only_at_all_start_paths() {
        let mut requested = visible_geometry_owner_unsubscribed_fixture();
        assert_eq!(requested.prepare_requested_geometry(), None);
        assert!(!requested.geometry_preparation.as_ref().unwrap().produces_visible_checkpoints());
        finish_geometry_preparation(&mut requested);
        assert!(requested.visible_geometry.is_none() && !requested.visible_geometry_ready_pending);

        let mut initial = initial_cascade_fixture();
        assert!(!initial.visible_geometry_consumer_enabled);
        start_initial_geometry_for_test(&mut initial);
        assert!(!initial.geometry_preparation.as_ref().unwrap().produces_visible_checkpoints());
        finish_initial_cascade(&mut initial);
        assert!(initial.visible_geometry.is_none() && !initial.visible_geometry_ready_pending);

        let (mut geometry, id) = geometry_preparation_fixture();
        assert!(!geometry.visible_geometry_consumer_enabled);
        request_geometry_width(&mut geometry, id, 80);
        geometry.update_frame_detailed();
        assert!(!geometry.geometry_preparation.as_ref().unwrap().produces_visible_checkpoints());
        finish_geometry_preparation(&mut geometry);
        assert!(geometry.visible_geometry.is_none() && !geometry.visible_geometry_ready_pending);
    }

    #[test]
    fn visible_geometry_owner_subscription_preserves_active_full_only_job_and_single_wake() {
        use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
        let mut frame = visible_geometry_owner_unsubscribed_fixture();
        let wakes = Arc::new(AtomicUsize::new(0));
        let observed = wakes.clone();
        frame.set_resource_wake(Some(Arc::new(move || { observed.fetch_add(1, Ordering::Relaxed); })));
        assert_eq!(frame.prepare_requested_geometry(), None);
        let identity = frame.geometry_preparation.as_ref().unwrap().identity();
        assert!(!frame.geometry_preparation.as_ref().unwrap().produces_visible_checkpoints());
        frame.set_visible_geometry_consumer_enabled(true);
        assert!(frame.geometry_preparation.as_ref().unwrap().matches_identity(&identity));
        assert!(!frame.geometry_preparation.as_ref().unwrap().produces_visible_checkpoints());
        assert!(frame.visible_geometry_checkpoint().is_none());
        frame.set_visible_geometry_consumer_enabled(false);
        assert!(frame.geometry_preparation.as_ref().unwrap().matches_identity(&identity));
        assert!(!frame.geometry_preparation_retired);
        let generation = frame.doc.layout_generation;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while frame.geometry_preparation_pending() {
            assert!(std::time::Instant::now() < deadline);
            let update = frame.update_frame_detailed();
            assert!(!update.visible_geometry_ready);
            assert!(frame.visible_geometry.is_none());
            std::thread::yield_now();
        }
        while wakes.load(Ordering::Relaxed) == 0 && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert_eq!(wakes.load(Ordering::Relaxed), 1, "full-only work must not emit a checkpoint wake");
        assert_eq!(frame.doc.layout_generation, generation + 1);
        assert_eq!(frame.engine.layout_call_count(), 0);
    }

    #[test]
    fn visible_geometry_owner_unsubscribe_retires_visible_jobs_before_or_after_admission() {
        for admitted in [false, true] {
            let mut frame = visible_geometry_owner_fixture();
            let mut pause = pause_visible_geometry_owner(&mut frame);
            let identity = frame.geometry_preparation.as_ref().unwrap().identity();
            assert!(frame.geometry_preparation.as_ref().unwrap().produces_visible_checkpoints());
            if admitted {
                frame.update_frame_detailed();
                assert!(frame.visible_geometry_checkpoint().is_some());
            }
            frame.set_visible_geometry_consumer_enabled(false);
            assert!(frame.geometry_preparation_retired && frame.needs_layout);
            assert!(frame.geometry_preparation.as_ref().unwrap().running());
            assert!(frame.visible_geometry.is_none() && !frame.visible_geometry_ready_pending);
            assert!(frame.visible_geometry_checkpoint().is_none());
            assert!(!frame.acknowledge_visible_geometry_paint(&identity));
            assert!(!frame.first_paint_done && !frame.first_paint_notified);
            pause.release();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while frame.geometry_preparation.as_ref().unwrap().running() && std::time::Instant::now() < deadline {
                std::thread::yield_now();
            }
            assert!(!frame.geometry_preparation.as_ref().unwrap().running());
            assert!(!frame.geometry_cleanup_blocks_restart(false));
            assert_eq!(frame.prepare_requested_geometry(), None);
            assert!(!frame.geometry_preparation.as_ref().unwrap().produces_visible_checkpoints());
            finish_geometry_preparation(&mut frame);
            assert!(frame.visible_geometry.is_none());
        }
    }

    #[test]
    fn cached_streamed_linked_stylesheet_uses_cpu_delivery_before_first_paint() {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .unwrap().as_nanos();
        let url = format!("https://frame-ready-css.test/{}-{nonce}.css", std::process::id());
        let css = "body{margin:0}p{margin:0;height:40px;color:red;background:red}";
        let loaded = crate::load_stylesheet_cached(
            format!("{url}\n"), url.clone(), String::new(),
            std::sync::Arc::new(move |_| Ok(css.into())), None, true, |_| {},
        );
        assert!(!loaded.sheet.rules.is_empty());
        let mut doc = crate::html::parse_html("<body><p id=first>First</p><p id=second>Second</p></body>");
        doc.base_url = "https://frame-ready-css.test/".into();
        doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: url.clone(), media: String::new(),
        });
        let mut frame = EngineFrame::new(doc, 320.0, 200.0);
        frame.ensure_stylesheet_sender();
        assert!(frame.defer_initial_style_until_ready());
        assert_eq!(frame.doc.layout_generation, 0);
        assert!(!frame.first_paint_done);
        let (wake_tx, wake_rx) = std::sync::mpsc::channel();
        frame.set_resource_wake(Some(std::sync::Arc::new(move || {
            let _ = wake_tx.send(());
        })));
        let queued = crate::CSS_RESOURCE_TASKS_ENQUEUED.with(|count| count.get());
        let delivery_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        frame.schedule_streamed_stylesheet(0, url.clone(), String::new());
        assert_eq!(crate::CSS_RESOURCE_TASKS_ENQUEUED.with(|count| count.get()), queued,
            "a parsed cache hit must use CPU delivery, not the legacy resource task queue");
        // Scheduling can decline admission under global cache contention.
        // Retry without polling publication: its transport is inspected below.
        while let Some((slot, retry_url, media)) = frame.pending_stylesheet_schedules.pop_front() {
            assert!(std::time::Instant::now() < delivery_deadline,
                "cached stylesheet delivery was not admitted before its wake deadline");
            if !frame.submit_streamed_stylesheet(slot, &retry_url, &media) {
                frame.pending_stylesheet_schedules.push_back((slot, retry_url, media));
                std::thread::yield_now();
            }
        }
        assert_eq!(crate::CSS_RESOURCE_TASKS_ENQUEUED.with(|count| count.get()), queued,
            "admitted cached CSS retries must still use CPU delivery");
        wake_rx.recv_timeout(delivery_deadline.saturating_duration_since(std::time::Instant::now()))
            .expect("cached stylesheet delivery must wake the first-paint waiter");
        assert_eq!(crate::CSS_RESOURCE_TASKS_ENQUEUED.with(|count| count.get()), queued,
            "cached CSS delivery must not enqueue a resource task before waking");
        let publication = frame.stylesheet_tx.as_ref().unwrap();
        let mut ready = publication.take_ready();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while ready.is_empty() {
            assert!(std::time::Instant::now() < deadline, "cached CSS was not published");
            std::thread::yield_now();
            ready = publication.take_ready();
        }
        assert_eq!(ready.len(), 1);
        let update = ready.pop().unwrap();
        assert!(matches!(frame.doc.pending_stylesheets.as_ref().unwrap().try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)),
            "ready CSS must not wait behind the legacy payload channel");
        assert_eq!(update.slot, 0);
        assert_eq!(update.url, url);
        assert!(update.media.is_empty());
        let (author, slot) = update.prepared.as_ref()
            .expect("cached CPU delivery must prepare owned author and slot copies");
        assert_eq!(author.rules.len(), loaded.sheet.rules.len());
        assert_eq!(slot.rules.len(), loaded.sheet.rules.len());
        assert_eq!(update.sheet.rules.len(), loaded.sheet.rules.len());
        // Inspect the transport without bypassing the normal document installer.
        publication.publish(update);
        assert!(!frame.defer_initial_style_until_ready());
        assert_eq!(frame.doc.layout_generation, 0, "CSS delivery alone must not layout");
        assert_eq!(frame.doc.loaded_stylesheet_slots[&0].rules.len(), loaded.sheet.rules.len());
        assert!(matches!(&frame.doc.document_stylesheets[0],
            crate::types::DocumentStylesheet::Linked { href, media } if href == &url && media.is_empty()));
        let update = frame.update_frame_detailed();
        assert!(update.changed && update.rebuild_display_list);
        assert!(frame.first_paint_done);
        assert_eq!(frame.doc.layout_generation, 1);
        let first = frame.doc.get_node(frame.doc.get_element_by_id("first").unwrap()).unwrap();
        let second = frame.doc.get_node(frame.doc.get_element_by_id("second").unwrap()).unwrap();
        assert_eq!(first.style.box_.display, crate::types::Display::Block);
        assert_eq!(first.style.text.color, Color::rgb(255, 0, 0));
        assert_eq!(first.style.background.background_color, Color::rgb(255, 0, 0));
        assert_eq!(first.layout.content_rect.y, 0.0);
        assert_eq!(first.layout.content_rect.h, 40.0);
        assert_eq!(second.layout.content_rect.y, 40.0);
        assert_eq!(second.layout.content_rect.h, 40.0);
    }

    #[test]
    fn cached_streamed_stylesheet_retries_cache_contention_without_resource_task() {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .unwrap().as_nanos();
        let url = format!("https://frame-css-contention.test/{}-{nonce}.css", std::process::id());
        let loaded = crate::load_stylesheet_cached(
            format!("{url}\n"), url.clone(), String::new(),
            std::sync::Arc::new(|_| Ok("#ready{width:80px;height:40px;color:red}".into())),
            None, true, |_| {},
        );
        let mut doc = crate::html::parse_html("<div id=ready>Ready</div>");
        doc.base_url = "https://frame-css-contention.test/".into();
        doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: url.clone(), media: String::new(),
        });
        let mut frame = EngineFrame::new(doc, 320.0, 200.0);
        let (wake_tx, wake_rx) = std::sync::mpsc::channel();
        frame.set_resource_wake(Some(std::sync::Arc::new(move || {
            let _ = wake_tx.send(());
        })));
        let queued = crate::CSS_RESOURCE_TASKS_ENQUEUED.with(|count| count.get());
        let cache_guard = crate::PARSED_CSS_CACHE.lock().unwrap();
        frame.schedule_streamed_stylesheet(0, url.clone(), String::new());
        frame.schedule_streamed_stylesheet(0, url.clone(), String::new());
        assert_eq!(frame.pending_stylesheet_schedules.len(), 1,
            "contention must retain one retry, not duplicate the slot request");
        assert_eq!(frame.pending_stylesheet_schedules.front(),
            Some(&(0, url.clone(), String::new())));
        assert!(frame.needs_render(), "queued CSS retry must remain visible to idle scheduling");
        assert!(!frame.poll_streamed_stylesheets());
        assert_eq!(frame.pending_stylesheet_schedules.len(), 1);
        assert_eq!(frame.doc.layout_generation, 0);
        assert_eq!(crate::CSS_RESOURCE_TASKS_ENQUEUED.with(|count| count.get()), queued,
            "cache contention must not enqueue a fetch-pool waiter");
        drop(cache_guard);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !frame.pending_stylesheet_schedules.is_empty() {
            assert!(std::time::Instant::now() < deadline, "cached CSS retry did not submit");
            frame.poll_streamed_stylesheets();
            std::thread::yield_now();
        }
        wake_rx.recv_timeout(std::time::Duration::from_secs(5))
            .expect("retried cached CSS must wake its first-paint waiter");
        frame.poll_streamed_stylesheets();
        assert!(frame.pending_stylesheet_schedules.is_empty());
        assert_eq!(frame.doc.loaded_stylesheet_slots[&0].rules.len(), loaded.sheet.rules.len());
        assert_eq!(crate::CSS_RESOURCE_TASKS_ENQUEUED.with(|count| count.get()), queued);
        assert!(!frame.defer_initial_style_until_ready());
        assert_eq!(frame.doc.layout_generation, 0);
        frame.update_frame_detailed();
        assert!(frame.first_paint_done);
        assert_eq!(frame.doc.layout_generation, 1);
        let node = frame.doc.get_node(frame.doc.get_element_by_id("ready").unwrap()).unwrap();
        assert_eq!(node.style.text.color, Color::rgb(255, 0, 0));
        assert_eq!(node.layout.content_rect.w, 80.0);
        assert_eq!(node.layout.content_rect.h, 40.0);
    }

    #[test]
    fn first_stylesheet_publication_waits_for_completion_not_a_styled_prefix() {
        let mut doc = crate::html::parse_html("<img id=logo width=1000 height=400>");
        doc.base_url = "https://published-style.test/".into();
        doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: "main.css".into(), media: String::new(),
        });
        let mut frame = EngineFrame::new(doc, 320.0, 200.0);
        let publication = frame.ensure_stylesheet_sender();
        let url = "https://published-style.test/main.css";
        publication.begin(0, url);
        let mut prefix = crate::css::Stylesheet::default();
        prefix.parse_and_add_author("body { color: red }");
        publication.publish(crate::types::PendingStylesheetResult::fragment(
            0, url.into(), prefix, String::new()));
        assert!(frame.defer_initial_style_until_ready());
        assert!(frame.doc.loaded_stylesheet_slots.contains_key(&0));
        assert_eq!(frame.doc.layout_generation, 0);
        let mut tail = crate::css::Stylesheet::default();
        tail.parse_and_add_author("#logo { width: 66px; height: 33px }");
        publication.publish(crate::types::PendingStylesheetResult::fragment(
            0, url.into(), tail, String::new()));
        publication.complete(0, url);
        assert!(!frame.defer_initial_style_until_ready());
        frame.update_frame();
        let logo = frame.doc.get_node(frame.doc.get_element_by_id("logo").unwrap()).unwrap();
        assert_eq!(logo.layout.content_rect.w, 66.0);
        assert_eq!(logo.layout.content_rect.h, 33.0);
    }

    fn stylesheet_wait_fixture() -> (EngineFrame, std::sync::Arc<crate::css::publication::StylesheetPublication>) {
        let mut doc = crate::html::parse_html("<div id=first>Ready</div><div id=second>Other</div>");
        doc.base_url = "https://stylesheet-wait.test/".into();
        doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: "main.css".into(), media: String::new(),
        });
        let mut frame = EngineFrame::new(doc, 320.0, 200.0);
        frame.html_stream_complete = false;
        let publication = frame.ensure_stylesheet_sender();
        publication.begin(0, "https://stylesheet-wait.test/main.css");
        (frame, publication)
    }

    #[test]
    fn stylesheet_wait_readiness_closed_pipeline_skips_but_inline_and_foreign_work_remain_eager() {
        let mut frame = EngineFrame::new(crate::parse_html("<div>Ready</div>"), 320.0, 200.0);
        let now = std::time::Instant::now();
        for _ in 0..129 {
            assert!(!frame.poll_streamed_stylesheets_if_due_at(now));
        }
        assert_eq!(frame.stylesheet_poll_drains, 0);

        let (sender, _receiver) = std::sync::mpsc::sync_channel(0);
        let foreign = crate::css::publication::StylesheetPublication::new(sender);
        frame.doc.stylesheet_publication = Some(std::sync::Arc::downgrade(&foreign));
        assert!(!frame.has_owned_ready_stylesheets());
        assert!(!frame.poll_streamed_stylesheets_if_due_at(now));
        assert!(!frame.poll_streamed_stylesheets_if_due_at(now));
        assert_eq!(frame.stylesheet_poll_drains, 2);
        frame.doc.stylesheet_publication = None;

        let (sender, receiver) = std::sync::mpsc::channel();
        frame.doc.pending_stylesheets = Some(receiver);
        assert!(!frame.poll_streamed_stylesheets_if_due_at(now));
        assert_eq!(frame.stylesheet_poll_drains, 3);
        drop(sender);
        assert!(!frame.poll_streamed_stylesheets_if_due_at(now));
        assert_eq!(frame.stylesheet_poll_drains, 4);
        assert!(frame.doc.pending_stylesheets.is_none());
        assert!(!frame.poll_streamed_stylesheets_if_due_at(now));
        assert_eq!(frame.stylesheet_poll_drains, 4);

        frame.doc.reserve_streamed_inline_stylesheet("div{color:red}".into(), String::new());
        assert!(!frame.doc.async_inline_stylesheet_slots.is_empty());
        frame.poll_streamed_stylesheets_if_due_at(now);
        assert!(frame.stylesheet_poll_drains > 4, "unscheduled inline work must enter the canonical scheduler");
        assert!(frame.doc.stylesheet_publication.is_some());
    }

    #[test]
    fn stylesheet_wait_readiness_shared_consumers_and_eager_poll_preserve_work() {
        let (mut frame, publication) = stylesheet_wait_fixture();
        let now = std::time::Instant::now();
        assert!(!frame.has_owned_ready_stylesheets());
        assert!(frame.defer_initial_style_until_ready_at(now));
        for _ in 0..128 {
            assert!(!frame.poll_streamed_stylesheets_if_due_at(now));
            assert!(frame.defer_initial_style_until_ready_at(now));
        }
        assert_eq!(frame.stylesheet_poll_drains, 1);
        // General polling remains eager even after both waiting consumers ran.
        assert!(!frame.poll_streamed_stylesheets());
        assert_eq!(frame.stylesheet_poll_drains, 2);
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("#first{color:red}");
        publication.publish(crate::types::PendingStylesheetResult::replace(
            0, "https://stylesheet-wait.test/main.css".into(), sheet, String::new()));
        assert!(frame.has_owned_ready_stylesheets());
        assert!(frame.poll_streamed_stylesheets_if_due_at(now));
        assert_eq!(frame.stylesheet_poll_drains, 3);
        assert!(!frame.has_owned_ready_stylesheets());
        publication.complete(0, "https://stylesheet-wait.test/main.css");
        assert!(!frame.defer_initial_style_until_ready_at(now));
        assert_eq!(frame.stylesheet_poll_drains, 3);
    }

    #[test]
    fn stylesheet_wait_readiness_skips_repeated_empty_drains_with_exact_old_poll_oracle() {
        let (mut frame, _publication) = stylesheet_wait_fixture();
        let (mut reference, _reference_publication) = stylesheet_wait_fixture();
        let now = std::time::Instant::now();
        for _ in 0..129 {
            assert!(frame.defer_initial_style_until_ready_at(now));
            reference.poll_streamed_stylesheets();
            assert!(reference.initial_stylesheet_pending());
        }
        assert_eq!(frame.stylesheet_poll_drains, 1);
        assert_eq!(reference.stylesheet_poll_drains, 129);
        assert_eq!(frame.doc.stylesheet.css_rules(), reference.doc.stylesheet.css_rules());
        assert_eq!(frame.doc.stylesheet.rules.len(), reference.doc.stylesheet.rules.len());
        for (actual, expected) in frame.doc.stylesheet.rules.iter().zip(&reference.doc.stylesheet.rules) {
            assert_eq!(actual.selectors, expected.selectors);
            assert_eq!(actual.declarations, expected.declarations);
            assert_eq!(actual.important_declarations, expected.important_declarations);
            assert!(actual.compiled_decls.shares_preparation(&expected.compiled_decls));
            assert!(actual.compiled_important.shares_preparation(&expected.compiled_important));
        }
        assert_eq!(frame.doc.loaded_stylesheet_slots.len(), 0);
        assert_eq!(frame.doc.layout_generation, 0);
        assert!(!frame.first_paint_done);
        assert!(frame.defer_initial_style_until_ready_at(now + INITIAL_STYLESHEET_POLL_INTERVAL));
        assert_eq!(frame.stylesheet_poll_drains, 2);
    }

    #[test]
    fn stylesheet_wait_readiness_ready_publication_and_completion_have_no_future_wait() {
        let (mut frame, publication) = stylesheet_wait_fixture();
        let now = std::time::Instant::now();
        assert!(frame.defer_initial_style_until_ready_at(now));
        let mut prefix = crate::css::Stylesheet::default();
        prefix.parse_and_add_author("body{margin:0}#first{height:40px;width:80px;color:red}");
        publication.publish(crate::types::PendingStylesheetResult::fragment(
            0, "https://stylesheet-wait.test/main.css".into(), prefix, String::new()));
        // Same timestamp: readiness, not the retry timer, admits this prefix.
        assert!(frame.defer_initial_style_until_ready_at(now));
        assert_eq!(frame.stylesheet_poll_drains, 2);
        assert_eq!(frame.doc.layout_generation, 0, "a prefix must not unlock body geometry");
        for _ in 0..64 { assert!(frame.defer_initial_style_until_ready_at(now)); }
        assert_eq!(frame.stylesheet_poll_drains, 2);
        publication.complete(0, "https://stylesheet-wait.test/main.css");
        assert!(!frame.defer_initial_style_until_ready_at(now));
        assert_eq!(frame.stylesheet_poll_drains, 2, "completion is observed without another empty drain");
        let update = frame.update_frame_detailed();
        assert!(update.changed && frame.first_paint_done);
        let first = frame.doc.get_node(frame.doc.get_element_by_id("first").unwrap()).unwrap();
        let second = frame.doc.get_node(frame.doc.get_element_by_id("second").unwrap()).unwrap();
        assert_eq!(first.style.text.color, Color::rgb(255, 0, 0));
        assert_eq!(first.layout.content_rect.w, 80.0);
        assert_eq!(first.layout.content_rect.h, 40.0);
        assert_eq!(second.layout.content_rect.y, 40.0);
    }

    #[test]
    fn stylesheet_wait_readiness_producer_completion_and_empty_final_are_immediate() {
        let (mut frame, publication) = stylesheet_wait_fixture();
        let worker = publication.clone();
        let now = std::time::Instant::now();
        assert!(frame.defer_initial_style_until_ready_at(now));
        for _ in 0..32 { assert!(frame.defer_initial_style_until_ready_at(now)); }
        assert_eq!(frame.stylesheet_poll_drains, 1);
        drop(worker);
        assert!(frame.defer_initial_style_until_ready_at(now));
        assert_eq!(frame.stylesheet_poll_drains, 2, "producer completion bypasses the timer");
        publication.publish(crate::types::PendingStylesheetResult::replace(
            0, "https://stylesheet-wait.test/main.css".into(),
            crate::css::Stylesheet::default(), String::new()));
        publication.complete(0, "https://stylesheet-wait.test/main.css");
        assert!(!frame.defer_initial_style_until_ready_at(now));
        assert_eq!(frame.stylesheet_poll_drains, 3);
        assert_eq!(frame.doc.loaded_stylesheet_slots[&0].rules.len(), 0);
    }

    #[test]
    fn stylesheet_wait_readiness_contended_retry_keeps_cadence_and_unwired_fallback() {
        let (mut frame, publication) = stylesheet_wait_fixture();
        assert!(!frame.has_resource_wake(), "fixture exercises unwired owner polling");
        frame.pending_stylesheet_schedules.push_back((
            0, "https://stylesheet-wait.test/main.css".into(), String::new()));
        let cache_guard = crate::PARSED_CSS_CACHE.lock().unwrap();
        let now = std::time::Instant::now();
        assert!(frame.defer_initial_style_until_ready_at(now));
        assert_eq!(frame.pending_stylesheet_schedules.len(), 1);
        for _ in 0..32 { assert!(frame.defer_initial_style_until_ready_at(now)); }
        assert_eq!(frame.stylesheet_poll_drains, 1);
        assert!(frame.defer_initial_style_until_ready_at(now + INITIAL_STYLESHEET_POLL_INTERVAL));
        assert_eq!(frame.stylesheet_poll_drains, 2);
        assert_eq!(frame.pending_stylesheet_schedules.len(), 1);
        drop(cache_guard);
        // Ready delivery must still bypass the fallback interval with no wake.
        frame.pending_stylesheet_schedules.clear();
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("#first{color:red}");
        publication.publish(crate::types::PendingStylesheetResult::replace(
            0, "https://stylesheet-wait.test/main.css".into(), sheet, String::new()));
        publication.complete(0, "https://stylesheet-wait.test/main.css");
        assert!(!frame.defer_initial_style_until_ready_at(now + INITIAL_STYLESHEET_POLL_INTERVAL));
        assert_eq!(frame.stylesheet_poll_drains, 3);
        assert_eq!(frame.doc.layout_generation, 0);
    }

    #[test]
    fn stylesheet_wait_readiness_legacy_channel_remains_eager() {
        let (mut frame, _publication) = stylesheet_wait_fixture();
        let (sender, receiver) = std::sync::mpsc::channel();
        frame.doc.pending_stylesheets = Some(receiver);
        frame.doc.stylesheet_publication = None;
        let now = std::time::Instant::now();
        assert!(frame.defer_initial_style_until_ready_at(now));
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("#first{color:red}");
        sender.send(crate::types::PendingStylesheetResult::replace(
            0, "https://stylesheet-wait.test/main.css".into(), sheet, String::new())).unwrap();
        assert!(!frame.defer_initial_style_until_ready_at(now));
        assert_eq!(frame.stylesheet_poll_drains, 2);
        assert_eq!(frame.doc.loaded_stylesheet_slots[&0].rules.len(), 1);
    }

    #[test]
    fn first_stylesheet_gate_does_not_admit_a_later_small_author_sheet() {
        let mut doc = crate::html::parse_html("<img id=logo width=1000 height=400>");
        doc.base_url = "https://first-style.test/".into();
        for href in ["main.css", "syntax.css"] {
            doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
                href: href.into(), media: String::new(),
            });
        }
        let mut frame = EngineFrame::new(doc, 320.0, 200.0);
        frame.ensure_stylesheet_sender();
        let mut later = crate::css::Stylesheet::default();
        later.parse_and_add_author("code{color:red}");
        frame.doc.loaded_stylesheet_slots.insert(1, later);
        frame.doc.stylesheet.parse_and_add_author("code{color:red}");
        assert!(frame.initial_stylesheet_pending(),
            "syntax rules must not unlock a pending header-sizing stylesheet");
        assert!(frame.defer_initial_style_until_ready());
        assert_eq!(frame.doc.layout_generation, 0);
        let mut first = crate::css::Stylesheet::default();
        first.parse_and_add_author("#logo{width:80px;height:auto}");
        frame.doc.loaded_stylesheet_slots.insert(0, first);
        frame.doc.stylesheet.parse_and_add_author("#logo{width:80px;height:auto}");
        assert!(!frame.initial_stylesheet_pending());
        frame.update_frame();
        let logo = frame.doc.get_node(frame.doc.get_element_by_id("logo").unwrap()).unwrap();
        assert_eq!(logo.layout.content_rect.w, 80.0);
    }

    #[test]
    fn first_stylesheet_gate_skips_inapplicable_media_and_accepts_empty_completion() {
        let mut doc = crate::html::parse_html("<p>Visible</p>");
        doc.base_url = "https://first-style.test/".into();
        for (href, media) in [("print.css", "print"), ("main.css", ""), ("later.css", "")] {
            doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
                href: href.into(), media: media.into(),
            });
        }
        let mut frame = EngineFrame::new(doc, 320.0, 200.0);
        frame.ensure_stylesheet_sender();
        assert!(frame.initial_stylesheet_pending());
        frame.doc.loaded_stylesheet_slots.insert(1, crate::css::Stylesheet::default());
        assert!(!frame.initial_stylesheet_pending(),
            "empty first-sheet completion must not wait for print or later sheets");
    }

    #[test]
    fn completed_html_keeps_stylesheet_receiver_until_budgeted_tail_is_drained() {
        let html = (0..25).map(|slot|
            format!("<div id=node-{slot} class=queued-{slot}>Ready</div>"))
            .collect::<Vec<_>>().join("");
        let mut doc = crate::html::parse_html(&html);
        doc.base_url = "https://frame-css-tail.test/".into();
        for slot in 0..24 {
            doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
                href: format!("sheet-{slot}.css"), media: String::new(),
            });
        }
        let mut frame = EngineFrame::new(doc, 320.0, 200.0);
        let sender = frame.ensure_stylesheet_sender();
        let original_sender = std::sync::Arc::downgrade(&sender);
        // Embedders can still attach a legacy channel; its bounded tail and
        // receiver replacement contract are independent of live publication.
        let (legacy_sender, legacy_receiver) = std::sync::mpsc::sync_channel(128);
        frame.doc.pending_stylesheets = Some(legacy_receiver);
        let send = |slot: usize, tx: &std::sync::mpsc::SyncSender<crate::types::PendingStylesheetResult>| {
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author(&format!(".queued-{slot}{{color:red}}"));
            let mut update = crate::types::PendingStylesheetResult::fragment(
                slot, format!("https://frame-css-tail.test/sheet-{slot}.css"), sheet, String::new());
            update.prepare_owned_copies();
            tx.send(update).unwrap();
        };
        for slot in 0..24 { send(slot, &legacy_sender); }
        drop(sender);
        frame.finish_loading();
        assert!(frame.html_stream_complete);
        assert!(frame.stylesheet_tx.is_some(), "EOF must preserve the undrained receiver");
        assert_eq!(std::sync::Arc::strong_count(frame.stylesheet_tx.as_ref().unwrap()), 1);
        frame.poll_streamed_stylesheets();
        assert!(frame.doc.loaded_stylesheet_slots.len() <= STYLESHEET_UPDATES_PER_FRAME);
        assert!(frame.doc.loaded_stylesheet_slots.len() < 24);
        assert!(frame.doc.pending_stylesheets.is_some());
        assert!(frame.stylesheet_tx.is_some(), "HTML EOF must not retire a sender with a budgeted tail");

        frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: "sheet-24.css".into(), media: String::new(),
        });
        let later_sender = frame.ensure_stylesheet_sender();
        assert!(std::sync::Weak::ptr_eq(&original_sender, &std::sync::Arc::downgrade(&later_sender)),
            "a later producer must reuse the channel rather than replace its undrained receiver");
        send(24, &legacy_sender);
        drop(later_sender);
        drop(legacy_sender);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while frame.stylesheet_tx.is_some() || frame.doc.pending_stylesheets.is_some() {
            assert!(std::time::Instant::now() < deadline, "stylesheet tail/channel did not drain and close");
            frame.poll_streamed_stylesheets();
            std::thread::yield_now();
        }
        assert_eq!(frame.doc.loaded_stylesheet_slots.len(), 25);
        for slot in 0..25 {
            let selector = format!(".queued-{slot}");
            assert!(frame.doc.loaded_stylesheet_slots[&slot].rules.iter()
                .any(|rule| rule.original_selector == selector));
            assert!(frame.doc.stylesheet.rules.iter()
                .any(|rule| rule.original_selector == selector), "lost stylesheet tail rule {selector}");
        }
        assert!(frame.stylesheet_tx.is_none());
        assert!(frame.doc.pending_stylesheets.is_none());
        // Normal frame work applies every delivered rule without input or a new resource.
        frame.update_frame_detailed();
        assert!(frame.first_paint_done);
        for slot in 0..25 {
            let id = frame.doc.get_element_by_id(&format!("node-{slot}")).unwrap();
            assert_eq!(frame.doc.get_node(id).unwrap().style.text.color, Color::rgb(255, 0, 0));
        }
    }

    #[test]
    fn geometry_preparation_defers_paint_and_preserves_live_listeners() {
        let (mut frame, id) = geometry_preparation_fixture();
        struct LayoutCallbacks(std::sync::Arc<std::sync::atomic::AtomicUsize>);
        impl EngineCallbacks for LayoutCallbacks {
            fn on_layout_complete(&mut self, _: f32) {
                self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        let layouts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        frame.set_callbacks(LayoutCallbacks(layouts.clone()));
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = calls.clone();
        frame.doc.add_event_listener(id, "probe", Box::new(move |_, _| {
            observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }), crate::dom::events::ListenerOptions::default());
        let generation = frame.doc.layout_generation;
        let rect = frame.doc.get_node(id).unwrap().layout.border_rect;
        request_geometry_width(&mut frame, id, 80);
        frame.engine.reset_layout_call_count();
        let update = frame.update_frame_detailed();
        assert!(frame.geometry_preparation_pending());
        assert!(!update.changed && !update.rebuild_display_list);
        assert!(!frame.needs_visible_render());
        assert!(frame.needs_idle_update() && frame.needs_render());
        assert_eq!(frame.engine.layout_call_count(), 0);
        assert_eq!(frame.doc.layout_generation, generation);
        assert_eq!(layouts.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert_eq!(frame.doc.get_node(id).unwrap().layout.border_rect, rect);
        frame.dispatch_event(&mut crate::dom::events::DomEvent::new("probe", id));
        finish_geometry_preparation(&mut frame);
        assert!((frame.doc.get_node(id).unwrap().layout.content_rect.w - 80.0).abs() < 0.1);
        frame.dispatch_event(&mut crate::dom::events::DomEvent::new("probe", id));
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
        assert_eq!(frame.doc.layout_generation, generation + 1);
        assert_eq!(layouts.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    #[test]
    fn geometry_preparation_restarts_stale_latest_input_without_sync_layout() {
        let (mut frame, id) = geometry_preparation_fixture();
        request_geometry_width(&mut frame, id, 80);
        frame.update_frame_detailed();
        let generation = frame.doc.layout_generation;
        request_geometry_width(&mut frame, id, 120);
        frame.engine.reset_layout_call_count();
        finish_geometry_preparation(&mut frame);
        assert_eq!(frame.engine.layout_call_count(), 0);
        assert_eq!(frame.doc.layout_generation, generation + 1);
        assert!((frame.doc.get_node(id).unwrap().layout.content_rect.w - 120.0).abs() < 0.1);
    }

    #[test]
    fn geometry_preparation_resize_and_font_commit_keep_sync_barriers() {
        let (mut frame, id) = geometry_preparation_fixture();
        request_geometry_width(&mut frame, id, 80);
        frame.update_frame_detailed();
        frame.set_viewport(400.0, 200.0);
        let resized = frame.update_frame_detailed();
        assert!(resized.rebuild_display_list);
        assert_eq!(frame.doc.viewport_w, 400.0);
        finish_geometry_preparation(&mut frame);
        request_geometry_width(&mut frame, id, 120);
        frame.update_frame_detailed();
        let generation = frame.doc.layout_generation;
        let committed = frame.commit_font_change();
        assert!(committed.rebuild_display_list);
        assert!(frame.doc.layout_generation > generation);
        assert!((frame.doc.get_node(id).unwrap().layout.content_rect.w - 120.0).abs() < 0.1);
        finish_geometry_preparation(&mut frame);
    }

    #[test]
    fn geometry_preparation_retired_cleanup_preserves_explicit_request() {
        let (mut frame, _) = geometry_preparation_fixture();
        // Control the completion state supplied to the same cleanup gate used
        // by the frame loop, without depending on worker scheduling speed.
        let running = std::sync::atomic::AtomicBool::new(true);
        frame.geometry_preparation_retired = true;
        frame.mark_layout_dirty();
        assert!(frame.geometry_cleanup_blocks_restart(
            running.load(std::sync::atomic::Ordering::Acquire)));
        assert!(frame.needs_layout);
        assert!(!frame.needs_visible_render());
        running.store(false, std::sync::atomic::Ordering::Release);
        assert!(!frame.geometry_cleanup_blocks_restart(
            running.load(std::sync::atomic::Ordering::Acquire)));
        assert!(frame.needs_layout, "cleanup must not consume an explicit request");
        let update = frame.update_frame_detailed();
        assert!(frame.geometry_preparation_pending());
        assert!(!update.changed && !update.rebuild_display_list);
        finish_geometry_preparation(&mut frame);
    }

    #[test]
    fn geometry_preparation_pending_scroll_preserves_events_without_restart() {
        let doc = crate::html::parse_html(
            "<style>body{margin:0}</style><img id=probe width=40 height=20><div style='height:1200px'></div>");
        let mut frame = EngineFrame::new(doc, 320.0, 200.0);
        frame.update_frame();
        frame.set_geometry_preparation_enabled(true);
        let id = frame.doc.get_element_by_id("probe").unwrap();
        let events = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = events.clone();
        frame.doc.add_event_listener(crate::dom::events::DOCUMENT_TARGET, "scroll",
            Box::new(move |_, _| {
                observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }), crate::dom::events::ListenerOptions::default());
        request_geometry_width(&mut frame, id, 80);
        let generation = frame.doc.layout_generation;
        let launched = frame.update_frame_detailed();
        assert!(frame.geometry_preparation_pending());
        assert!(!launched.changed && !launched.rebuild_display_list);
        // Launch deliberately does not poll, even if the worker already finished.
        let serial = frame.doc.scroll_action_serial.get(&0).copied().unwrap_or(0);
        frame.scroll(0.0, 60.0);
        assert_eq!(frame.doc.scroll_y, 60.0);
        assert_eq!(frame.doc.scroll_action_serial.get(&0), Some(&(serial + 1)));
        assert!(frame.doc.pending_scroll_events.contains(&0));
        assert_eq!(events.load(std::sync::atomic::Ordering::Relaxed), 0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while frame.doc.layout_generation == generation {
            assert!(std::time::Instant::now() < deadline, "scroll made geometry preparation stall");
            frame.update_frame_detailed();
            assert!(!frame.needs_layout, "scroll must not cause Stale or restart the job");
            assert_eq!(frame.doc.scroll_y, 60.0);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(frame.doc.layout_generation, generation + 1);
        assert_eq!(frame.doc.scroll_action_serial.get(&0), Some(&(serial + 1)));
        assert!(!frame.doc.has_pending_scroll_events());
        assert_eq!(events.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert!((frame.doc.get_node(id).unwrap().layout.content_rect.w - 80.0).abs() < 0.1);
        finish_geometry_preparation(&mut frame);
        frame.scroll(0.0, 10.0);
        frame.update_frame_detailed();
        assert_eq!(events.load(std::sync::atomic::Ordering::Relaxed), 2);
        assert_eq!(frame.doc.scroll_action_serial.get(&0), Some(&(serial + 2)));
        assert_eq!(frame.doc.scroll_y, 70.0);
        assert_eq!(frame.doc.layout_generation, generation + 1);
    }

    #[test]
    fn intrinsic_image_arrival_waits_for_inflight_geometry_publication() {
        let doc = crate::html::parse_html(
            "<style>body{margin:0}</style><div id=probe>Ready</div><img id=intrinsic>");
        let mut frame = EngineFrame::new(doc, 320.0, 200.0);
        frame.update_frame();
        frame.set_geometry_preparation_enabled(true);
        let probe = frame.doc.get_element_by_id("probe").unwrap();
        let intrinsic = frame.doc.get_element_by_id("intrinsic").unwrap();
        let image = frame.doc.find_webcore_mut(intrinsic).unwrap();
        image.attributes.insert("src", "memory:intrinsic");
        image.resolved_src = "memory:intrinsic".into();
        image.image_load_failed = false;
        frame.scheduled_images.insert(format!("Element:#{intrinsic}:memory:intrinsic"));
        request_geometry_width(&mut frame, probe, 80);
        frame.update_frame_detailed();
        let cancelled = frame.geometry_preparation.as_ref().unwrap().cancellation_probe();
        assert!(!cancelled());
        let generation = frame.doc.layout_generation;
        let tx = frame.ensure_image_sender();
        frame.doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
        tx.send(crate::types::PendingImageResult::Dimensions {
            node_id: intrinsic, path: Vec::new(),
            target: crate::types::PendingImageTarget::Element,
            url: "memory:intrinsic".into(), width: 80, height: 40,
        }).unwrap();
        frame.engine.reset_layout_call_count();
        frame.update_frame_detailed();
        assert_eq!(frame.doc.get_node(intrinsic).unwrap().image_width, 0,
            "new intrinsic dimensions must not starve in-flight geometry");
        if frame.doc.layout_generation == generation {
            assert!(!cancelled(), "queued dimensions must not cancel a valid job");
        }
        assert_eq!(frame.engine.layout_call_count(), 0);
        finish_geometry_preparation(&mut frame);
        assert_eq!(frame.doc.layout_generation, generation + 1);
        frame.doc.images_in_flight.store(0, std::sync::atomic::Ordering::SeqCst);
        frame.update_frame_detailed();
        finish_geometry_preparation(&mut frame);
        assert_eq!(frame.doc.layout_generation, generation + 2);
        assert!((frame.doc.get_node(intrinsic).unwrap().layout.content_rect.w - 80.0).abs() < 0.1);
        assert!((frame.doc.get_node(probe).unwrap().layout.content_rect.w - 80.0).abs() < 0.1);
    }

    #[test]
    fn geometry_preparation_resource_batch_defers_geometry_but_keeps_pixel_damage() {
        let doc = crate::html::parse_html(
            "<style>body{margin:0}</style><img id=intrinsic><img id=pixels width=20 height=20>");
        let mut frame = EngineFrame::new(doc, 320.0, 200.0);
        frame.update_frame();
        frame.set_geometry_preparation_enabled(true);
        let intrinsic = frame.doc.get_element_by_id("intrinsic").unwrap();
        let pixels = frame.doc.get_element_by_id("pixels").unwrap();
        // Inject completions for selected sources, without launching unrelated
        // real fetches for these test-owned in-memory producers.
        for (id, source) in [(intrinsic, "memory:intrinsic"), (pixels, "memory:pixels")] {
            let node = frame.doc.find_webcore_mut(id).unwrap();
            node.attributes.insert("src", source);
            node.resolved_src = source.into();
            node.native_image_requests = None;
            node.image_load_failed = false;
            frame.scheduled_images.insert(format!("Element:#{id}:{source}"));
        }
        let tx = frame.ensure_image_sender();
        frame.doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
        tx.send(crate::types::PendingImageResult::Dimensions {
            node_id: intrinsic, path: Vec::new(),
            target: crate::types::PendingImageTarget::Element,
            url: "memory:intrinsic".into(), width: 80, height: 40,
        }).unwrap();
        let generation = frame.doc.layout_generation;
        let pending = frame.update_frame_detailed();
        assert!(frame.geometry_preparation_pending());
        assert!(frame.pending_resource_relayout);
        assert!(!pending.changed && !pending.rebuild_display_list);
        assert_eq!(frame.doc.layout_generation, generation);
        let identity = frame.geometry_preparation.as_ref().unwrap().identity();
        let cancelled = frame.geometry_preparation.as_ref().unwrap().cancellation_probe();
        tx.send(crate::types::PendingImageResult::Loaded {
            node_id: pixels, path: Vec::new(),
            target: crate::types::PendingImageTarget::Element,
            url: "memory:pixels".into(),
            decoded: crate::html::DecodedImage::Raster(
                std::sync::Arc::new(vec![255, 0, 0, 255].repeat(20 * 20)), 20, 20),
        }).unwrap();
        frame.doc.images_in_flight.store(0, std::sync::atomic::Ordering::SeqCst);
        // Pixel publication must preserve the in-flight geometry and local
        // paint damage instead of restarting layout for a fixed-size image.
        let mut pixel_update = frame.update_frame_detailed();
        if frame.doc.get_node(pixels).unwrap().image_data.is_none() {
            finish_geometry_preparation(&mut frame);
            assert_eq!(frame.doc.layout_generation, generation + 1,
                "queued pixels must preserve the original geometry job");
            pixel_update = frame.update_frame_detailed();
        }
        assert!(pixel_update.changed && pixel_update.paint_only_display_list_rebuild);
        assert!(!pixel_update.rebuild_display_list);
        assert!(!pixel_update.paint_rects.is_empty());
        if frame.doc.layout_generation == generation {
            assert!(!cancelled(), "pixel arrival must not cancel valid geometry");
            assert!(frame.geometry_preparation.as_ref().unwrap().matches_identity(&identity),
                "pixel arrival must not start another worker");
        }
        finish_geometry_preparation(&mut frame);
        assert!(!frame.pending_resource_relayout);
        assert!((frame.doc.get_node(intrinsic).unwrap().layout.content_rect.w - 80.0).abs() < 0.1);
    }

    #[test]
    fn completed_geometry_collects_before_next_resource_batch() {
        for stale in [false, true] {
            let (mut frame, id) = geometry_preparation_fixture();
            let node = frame.doc.find_webcore_mut(id).unwrap();
            node.attributes.insert("src", "memory:probe");
            node.resolved_src = "memory:probe".into();
            node.native_image_requests = None;
            node.image_load_failed = false;
            frame.scheduled_images.insert(format!("Element:#{id}:memory:probe"));
            request_geometry_width(&mut frame, id, 80);
            frame.update_frame_detailed();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while frame.geometry_preparation.as_ref().unwrap().running() {
                assert!(std::time::Instant::now() < deadline, "worker did not complete");
                std::thread::yield_now();
            }
            if stale {
                let node = frame.doc.find_webcore_mut(id).unwrap();
                node.attributes.insert("src", "memory:new-source");
                node.resolved_src = "memory:new-source".into();
                frame.scheduled_images.insert(format!("Element:#{id}:memory:new-source"));
            }
            let tx = frame.ensure_image_sender();
            frame.doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
            tx.send(crate::types::PendingImageResult::Dimensions {
                node_id: id, path: Vec::new(), target: crate::types::PendingImageTarget::Element,
                url: if stale { "memory:new-source" } else { "memory:probe" }.into(),
                width: 160, height: 80,
            }).unwrap();
            let generation = frame.doc.layout_generation;
            let completed = frame.update_frame_detailed();
            assert_eq!(frame.doc.get_node(id).unwrap().image_width, 0,
                "queued resources must not replace a completed job before collection");
            assert_eq!(frame.doc.layout_generation, generation + u64::from(!stale));
            assert_eq!(completed.changed, !stale);
            assert_eq!(completed.rebuild_display_list, !stale);
            frame.doc.images_in_flight.store(0, std::sync::atomic::Ordering::SeqCst);
            frame.update_frame_detailed();
            assert_eq!(frame.doc.get_node(id).unwrap().image_width, 160,
                "resource deferral must end on the next ordinary turn");
            finish_geometry_preparation(&mut frame);
            assert_eq!(frame.doc.get_node(id).unwrap().layout.content_rect.w, 80.0);
        }
    }

    #[test]
    fn first_paint_collects_ready_css_before_completed_geometry() {
        let (mut frame, id) = geometry_preparation_fixture();
        frame.first_paint_done = false;
        request_geometry_width(&mut frame, id, 80);
        frame.initial_geometry_epoch = Some(frame.initial_cascade_epoch);
        frame.update_frame_detailed();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while frame.geometry_preparation.as_ref().unwrap().running() {
            assert!(std::time::Instant::now() < deadline, "worker did not complete");
            std::thread::yield_now();
        }
        let generation = frame.doc.layout_generation;
        let slot = frame.doc.document_stylesheets.len();
        frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: "about:ready-first-paint".into(), media: String::new(),
        });
        let publication = frame.ensure_stylesheet_sender();
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("#probe{width:120px}");
        publication.publish(crate::types::PendingStylesheetResult::replace(
            slot, "about:ready-first-paint".into(), sheet, String::new(),
        ));
        frame.last_resource_relayout = Some(std::time::Instant::now());
        let update = frame.update_frame_detailed();
        assert!(update.changed && update.rebuild_display_list);
        assert_eq!(frame.doc.get_node(id).unwrap().layout.content_rect.w, 120.0,
            "ready CSS must not sit behind the obsolete 80px first-paint result");
        assert_eq!(frame.doc.layout_generation, generation + 1,
            "publish the current geometry once, not the obsolete result then a correction");
        assert!(!frame.pending_resource_restyle);
        assert!(frame.doc.pending_stylesheets.is_some(),
            "first paint must not wait for future publications");
    }

    #[test]
    fn eof_script_tail_preserves_committed_style_and_geometry() {
        let mut frame = EngineFrame::empty(320.0, 200.0);
        frame.start_streaming("about:script-tail");
        frame.feed_html_chunk(b"<style>body{margin:0}p{color:red}</style><body><p>Ready</p></body><script>");
        frame.update_frame_detailed();
        let generation = frame.doc.layout_generation;
        assert!(frame.first_paint_done);
        frame.feed_html_chunk(b"ignoredPayload = 'not visible';");
        frame.finish_loading();
        assert!(frame.html_stream_complete);
        assert!(!frame.needs_style && !frame.needs_layout && !frame.doc.style_dirty,
            "an inert EOF tail must not manufacture another cascade");
        frame.engine.reset_layout_call_count();
        frame.update_frame_detailed();
        assert_eq!(frame.doc.layout_generation, generation);
        assert_eq!(frame.engine.layout_call_count(), 0);
    }

    #[test]
    fn frame_hover_tracks_sampled_transform_and_applied_previous_target() {
        let mut frame = EngineFrame::empty(320.0, 200.0);
        frame.load_html("<style>body{margin:0}#target{width:40px;height:30px}</style><div id=target></div>");
        frame.update_frame();
        let target = frame.doc.get_element_by_id("target").unwrap();
        frame.doc.animation_overrides.insert(target, vec![("transform".into(), "translateX(100px)".into())]);
        frame.mouse_move(110.0, 10.0);
        assert_eq!(frame.doc.hovered_box, target);
        assert_eq!(frame.doc.prev_hovered_box, 0);
        assert!(frame.doc.hover_changed);
        frame.doc.hover_changed = false;
        frame.mouse_move(10.0, 10.0);
        assert_ne!(frame.doc.hovered_box, target);
        assert_eq!(frame.doc.prev_hovered_box, target);
    }

    #[test]
    fn frame_hover_respects_modal_top_layer_and_inert_background() {
        let mut frame = EngineFrame::empty(320.0, 200.0);
        frame.load_html("<style>body{margin:0}#behind{position:absolute;inset:0;z-index:100}dialog{position:fixed;left:40px;top:30px;margin:0;padding:0;border:0;width:60px;height:50px}</style><a id=behind href='/next'>Background</a><dialog id=modal></dialog>");
        frame.update_frame();
        let modal = frame.doc.get_element_by_id("modal").unwrap();
        frame.doc.show_dialog(modal, true);
        frame.mark_style_dirty();
        frame.update_frame();
        frame.mouse_move(50.0, 40.0);
        assert_eq!(frame.doc.hovered_box, modal);
        frame.mouse_move(5.0, 5.0);
        assert_eq!(frame.doc.hovered_box, 0);
    }

    #[test]
    fn media_resolution_restyles_document_and_definitions_on_dpr_changes() {
        let doc = crate::html::parse_html(r#"<!doctype html><style>
            @media (min-resolution: 2dppx) { @layer second, first; }
            @layer first, second;
            @layer first { .layered { color: red; } }
            @layer second { .layered { color: green; } }
            :root { --density: low; }
            @property --registered { syntax: "*"; inherits: false; initial-value: low; }
            @keyframes pulse { to { opacity: 0.25; } }
            @counter-style badge { system: cyclic; symbols: "L"; suffix: "."; }
            #panel { container-name: panel; width: 100px; }
            #target { color: red; width: 20px; background: red; }
            li { list-style-type: badge; }
            @media (min-resolution: 2dppx) {
                :root { --density: high; }
                @property --registered { syntax: "*"; inherits: false; initial-value: high; }
                @keyframes pulse { to { opacity: 0.75; } }
                @counter-style badge { system: cyclic; symbols: "H"; suffix: "."; }
                #target { color: green; width: 40px; }
                @container panel style(display: block) { #target { background: green; } }
            }
        </style><div id=panel><div id=target>x</div></div>
        <div id=layered class=layered>x</div><ol><li id=marker>x</li></ol>"#);
        let mut frame = EngineFrame::new(doc, 320.0, 240.0);
        for dpr in [1.0, 2.0, 1.0] {
            frame.set_device_pixel_ratio(dpr);
            frame.update_frame();
            let high = dpr == 2.0;
            let target = crate::dom::query_selector(&frame.doc.root, "#target").unwrap();
            let expected = if high { Color::rgb(0, 128, 0) } else { Color::rgb(255, 0, 0) };
            assert_eq!(target.style.text.color, expected);
            assert_eq!(target.style.background.background_color, expected);
            assert_eq!(target.layout.content_rect.w, if high { 40.0 } else { 20.0 });
            assert_eq!(target.style.custom_props.get("--registered").map(String::as_str),
                Some(if high { "high" } else { "low" }));
            let layered = crate::dom::query_selector(&frame.doc.root, "#layered").unwrap();
            assert_eq!(layered.style.text.color,
                if high { Color::rgb(255, 0, 0) } else { Color::rgb(0, 128, 0) });
            let marker = crate::dom::query_selector(&frame.doc.root, "#marker").unwrap();
            assert_eq!(marker.style.marker_content, if high { "H." } else { "L." });
            assert_eq!(frame.doc.stylesheet.variables.get("--density").map(String::as_str),
                Some(if high { "high" } else { "low" }));
            assert!(frame.doc.stylesheet.keyframes["pulse"][0].properties.iter()
                .any(|(name, value)| name == "opacity" && value == if high { "0.75" } else { "0.25" }));
        }
    }

    #[test]
    fn media_resolution_cached_inline_and_linked_sheets_stay_document_local() {
        let mut doc = crate::html::parse_html(r#"<!doctype html>
            <style>#target { color: red; }</style>
            <style media="(min-resolution: 2dppx)">#target { color: green; }</style>
            <div id=target>x</div>"#);
        doc.base_url = "https://media-dpr.test/".into();
        let slot = doc.document_stylesheets.len();
        doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: "high.css".into(), media: "(min-resolution: 2dppx)".into(),
        });
        let mut linked = crate::css::Stylesheet::default();
        linked.parse_and_add_author("#target { background-color: blue; }");
        doc.loaded_stylesheet_slots.insert(slot, linked);
        let mut frame = EngineFrame::new(doc.clone(), 320.0, 240.0);
        let mut other = EngineFrame::new(doc, 320.0, 240.0);
        frame.update_frame();
        other.update_frame();
        assert!(frame.set_device_pixel_ratio(2.0));
        frame.update_frame();
        let target = crate::dom::query_selector(&frame.doc.root, "#target").unwrap();
        assert_eq!(target.style.text.color, Color::rgb(0, 128, 0));
        assert_eq!(target.style.background.background_color, Color::rgb(0, 0, 255));
        let cached = frame.doc.inline_stylesheet_cache[&1].sheet.clone();
        assert_eq!(cached.device_pixel_ratio(), 1.0);
        assert_eq!(frame.doc.loaded_stylesheet_slots[&slot].device_pixel_ratio(), 1.0);
        other.mark_style_dirty();
        other.update_frame();
        assert_eq!(crate::dom::query_selector(&other.doc.root, "#target").unwrap().style.text.color,
            Color::rgb(255, 0, 0));
        assert!(frame.set_device_pixel_ratio(1.0));
        frame.update_frame();
        let target = crate::dom::query_selector(&frame.doc.root, "#target").unwrap();
        assert_eq!(target.style.text.color, Color::rgb(255, 0, 0));
        assert_eq!(target.style.background.background_color, Color::TRANSPARENT);
        assert!(std::sync::Arc::ptr_eq(&cached, &frame.doc.inline_stylesheet_cache[&1].sheet));
    }

    #[test]
    fn media_resolution_streamed_styles_use_known_dpr_and_restore_on_change() {
        let mut frame = EngineFrame::new(crate::html::parse_html(
            "<!doctype html><style>#target{color:red}</style><div id=target>x</div>"),
            320.0, 240.0);
        frame.set_device_pixel_ratio(2.0);
        assert!(frame.doc.add_streamed_inline_stylesheet(
            "#target{color:green}".into(), "(min-resolution:2dppx)".into()));
        frame.mark_style_dirty();
        frame.update_frame();
        assert_eq!(crate::dom::query_selector(&frame.doc.root, "#target").unwrap().style.text.color,
            Color::rgb(0, 128, 0));
        frame.set_device_pixel_ratio(1.0);
        frame.update_frame();
        assert_eq!(crate::dom::query_selector(&frame.doc.root, "#target").unwrap().style.text.color,
            Color::rgb(255, 0, 0));
    }

    #[test]
    fn ready_html_postprocessing_burst_matches_single_event_geometry_and_pixels() {
        fn compare(a: &WebCore, b: &WebCore) {
            assert_eq!((&a.tag, a.node_id, &a.text, &a.attributes),
                (&b.tag, b.node_id, &b.text, &b.attributes));
            assert_eq!(a.style, b.style, "{}", a.tag);
            assert_eq!(a.layout.content_rect, b.layout.content_rect, "{}", a.tag);
            assert_eq!(a.layout.border_rect, b.layout.border_rect, "{}", a.tag);
            assert_eq!(a.layout.baseline, b.layout.baseline, "{}", a.tag);
            assert_eq!(a.svg_tree_path, b.svg_tree_path, "{}", a.tag);
            assert_eq!((a.svg_viewbox_w, a.svg_viewbox_h),
                (b.svg_viewbox_w, b.svg_viewbox_h), "{}", a.tag);
            assert_eq!(a.children.len(), b.children.len());
            for (a, b) in a.children.iter().zip(&b.children) { compare(a, b); }
        }
        let ordinary = [
            "<!doctype html><body><svg id=icon width=48 height=32><g>",
            "<rect width='24' height='24' fill='red'/>",
            "<circle cx='30' cy='16' r='8' fill='blue'/>",
            "</g></svg><p id=label>Ready &amp; visible</p><style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}p{color:green}</style>",
        ];
        let nested = [
            "<!doctype html><body><svg id=icon width=48 height=32><g>",
            "<svg id=inner x='4' y='4' width='20' height='20'><g>",
            "<circle cx='10' cy='10' r='8' fill='blue'/>",
            "<rect width='6' height='6' fill='red'/></g></svg><rect width='4' height='4' fill='green'/></g></svg><p id=label>Ready &amp; visible</p><style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}p{color:green}</style>",
        ];
        for (chunks, old_materializations, new_materializations) in [(ordinary, 3, 1), (nested, 7, 2)] {
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                let mut renderer = crate::Renderer::from_font_system(
                    crate::layout::inline_layout::cache_test_font_system(false));
                renderer.use_tiles = tiled;
                let run = |burst: bool| {
                    let mut frame = EngineFrame::new_preparsed_streaming(320.0, 200.0, "about:ready-html");
                    frame.set_device_pixel_ratio(scale);
                    let mut parser = crate::StreamingParser::new("about:ready-html");
                    let mut pending = ReadyHtmlPostprocessing::default();
                    for chunk in chunks {
                        frame.feed_preparsed_mutations_ready(&parser.feed_str(chunk), &mut pending);
                        if !burst {
                            frame.finish_ready_html_postprocessing(&mut pending);
                            pending.invalidated = false;
                        }
                    }
                    frame.finish_ready_html_postprocessing(&mut pending);
                    assert_eq!(pending.materializations,
                        if burst { new_materializations } else { old_materializations });
                    assert_eq!(pending.invalidations, if burst { 1 } else { 4 });
                    let icon = frame.doc.get_element_by_id("icon").unwrap();
                    let svg = frame.doc.get_node(icon).unwrap().svg_document.as_deref().unwrap();
                    assert_eq!(svg.root.children[0].children.len(), 2);
                    // No EOF is required to complete this transaction or schedule CSS.
                    assert!(!frame.html_stream_complete);
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                    while frame.doc.has_pending_async_inline_stylesheets() {
                        assert!(std::time::Instant::now() < deadline);
                        frame.poll_streamed_stylesheets();
                        std::thread::yield_now();
                    }
                    frame.feed_preparsed_mutations(&parser.finish());
                    frame.finish_loading();
                    frame.doc
                };
                let mut actual = run(true);
                let mut expected = run(false);
                assert_eq!(actual.outer_html(actual.root.node_id), expected.outer_html(expected.root.node_id));
                let mut paint = |doc: &mut Document| {
                    let mut engine = LayoutEngine::new();
                    engine.viewport_h = 200.0;
                    engine.scale = scale;
                    engine.font_system = Some(&mut renderer.font_system);
                    engine.layout(doc, 320.0);
                    drop(engine);
                    renderer.invalidate_display_list();
                    let mut pixels = tiny_skia::Pixmap::new((320.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
                    renderer.render(doc, &mut pixels, scale);
                    pixels.data().to_vec()
                };
                let actual_pixels = paint(&mut actual);
                let expected_pixels = paint(&mut expected);
                compare(&actual.root, &expected.root);
                assert_eq!(actual_pixels, expected_pixels, "DPR={scale} tiled={tiled}");
            }
        }
        }
    }

    /// Streaming a deep page costs O(1) SVG-ancestor probes per mutation, not
    /// one per path prefix (1000 nested blocks took 9 s in release).
    #[test]
    fn ready_html_svg_ancestor_lookup_is_independent_of_depth() {
        let probes = |depth: usize| {
            let mut frame = EngineFrame::new_preparsed_streaming(320.0, 200.0, "about:deep");
            let mut parser = crate::StreamingParser::new("about:deep");
            let mut pending = ReadyHtmlPostprocessing::default();
            let html = format!("<!doctype html><body>{}<svg id=outer width=20 height=20><g>\
                <svg id=inner width=10 height=10><rect width=4 height=4/></svg></g></svg>{}",
                "<div>x".repeat(depth), "</div>".repeat(depth));
            frame.feed_preparsed_mutations_ready(&parser.feed_str(&html), &mut pending);
            let probes = pending.svg_ancestor_probes;
            let order = pending.svg_order.clone();
            frame.finish_ready_html_postprocessing(&mut pending);
            let outer = frame.doc.get_element_by_id("outer").unwrap();
            let inner = frame.doc.get_element_by_id("inner").unwrap();
            assert_eq!(order, vec![outer, inner], "outer SVG before inner");
            assert_eq!(pending.materializations, 2);
            probes
        };
        let (shallow, deep) = (probes(10), probes(300));
        // Each added level is two mutations (element + text), one probe each.
        assert!(deep - shallow <= 2 * 290 + 8, "{shallow} -> {deep}");
    }

    #[test]
    fn ready_html_postprocessing_schedules_resources_before_pending_tail_flush() {
        let mut frame = EngineFrame::new_preparsed_streaming(320.0, 200.0, "https://example.test/");
        let mut parser = crate::StreamingParser::new("https://example.test/");
        let mut pending = ReadyHtmlPostprocessing::default();
        frame.feed_preparsed_mutations_ready(&parser.feed_str(
            "<!doctype html><body><img id=photo src='file:///nonexistent-ready-html.png'><style>p{color:green}</style><svg id=icon width=20 height=20><g>"), &mut pending);
        assert!(frame.scheduled_images.iter().any(|key| key.contains("nonexistent-ready-html.png")));
        assert!(frame.doc.pending_stylesheets.is_some());
        assert!(frame.doc.has_pending_async_inline_stylesheets());
        assert_eq!(pending.materializations, 0);
        assert!(!frame.html_stream_complete);
        frame.feed_preparsed_mutations_ready(&parser.feed_str(
            "<rect width='10' height='10'/></g></svg><p>Visible prefix</p>"), &mut pending);
        frame.finish_ready_html_postprocessing(&mut pending);
        assert_eq!(pending.materializations, 1);
        assert_eq!(pending.invalidations, 1);
        let icon = frame.doc.get_element_by_id("icon").unwrap();
        assert_eq!(frame.doc.get_node(icon).unwrap().svg_document.as_deref().unwrap()
            .root.children[0].children.len(), 1);
    }

    #[test]
    fn ready_html_postprocessing_retires_first_and_flushes_callback_boundaries() {
        let mut frame = EngineFrame::new_preparsed_streaming(320.0, 200.0, "about:ready-html");
        let mut parser = crate::StreamingParser::new("about:ready-html");
        frame.feed_preparsed_mutations(&parser.feed_str("<!doctype html><body><p>Prefix</p>"));
        let job = crate::css::cascade_preparation::CascadePreparation::start(
            &frame.doc, 320.0, 200.0, frame.initial_cascade_epoch, None).unwrap();
        let cancelled = job.cancellation_probe();
        frame.initial_cascade_preparation = Some(job);
        let epoch = frame.initial_cascade_epoch;
        let mut pending = ReadyHtmlPostprocessing::default();
        frame.feed_preparsed_mutations_ready(&parser.feed_str(
            "<svg id=icon width=20 height=20><g>"), &mut pending);
        assert!(cancelled(), "source mutation must retire the worker before finalization");
        frame.feed_preparsed_mutations_ready(&parser.feed_str("<rect width=10 height=10/></g></svg>"), &mut pending);
        assert_eq!(pending.materializations, 0);
        frame.feed_preparsed_mutations_ready(&[
            crate::DomMutation::TitleChanged { title: "Ready".into() },
        ], &mut pending);
        assert_eq!(pending.materializations, 1, "callback boundary materializes prior mutations");
        assert_eq!(frame.doc.title, "Ready");
        frame.request_initial_body_cascade_ready(&mut pending);
        frame.finish_ready_html_postprocessing(&mut pending);
        assert_eq!(pending.materializations, 1);
        assert_eq!(pending.invalidations, 1);
        assert_eq!(frame.initial_cascade_epoch, epoch.wrapping_add(1));
        assert!(!frame.html_stream_complete);
    }

    #[test]
    fn streamed_svg_preparation_reuses_unchanged_documents_and_updates_changed_roots() {
        let mut frame = EngineFrame::empty(320.0, 200.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(b"<body><svg id=first width=20 height=20><g>");
        let first = frame.doc.get_element_by_id("first").unwrap();
        let before = frame.doc.get_node(first).unwrap().svg_document.as_deref().unwrap()
            .external_documents.clone();
        frame.feed_html_chunk(b"<rect width=10 height=10/></g></svg><p>After</p>");
        let svg = frame.doc.get_node(first).unwrap().svg_document.as_deref().unwrap();
        assert_eq!(svg.root.children[0].children.len(), 1);
        assert!(!std::sync::Arc::ptr_eq(&before, &svg.external_documents));
        let stable = svg.external_documents.clone();
        frame.feed_html_chunk(b"<svg id=second width=10 height=10><circle r=4/></svg><p>Later</p>");
        let second = frame.doc.get_element_by_id("second").unwrap();
        assert!(frame.doc.get_node(second).unwrap().svg_document.is_some());
        assert!(std::sync::Arc::ptr_eq(&stable, &frame.doc.get_node(first).unwrap()
            .svg_document.as_deref().unwrap().external_documents));
        frame.feed_html_chunk(b"<div>Unrelated</div>");
        frame.finish_loading();
        assert!(std::sync::Arc::ptr_eq(&stable, &frame.doc.get_node(first).unwrap()
            .svg_document.as_deref().unwrap().external_documents));
    }

    #[test]
    fn prepared_inline_css_is_parsed_and_copied_on_worker_then_applied_after_html_eof() {
        let mut frame = EngineFrame::empty(320.0, 200.0);
        let base = "https://inline-worker.test/page";
        frame.start_streaming(base);
        let (wake_tx, wake_rx) = std::sync::mpsc::channel();
        frame.set_resource_wake(Some(std::sync::Arc::new(move || {
            let _ = wake_tx.send(std::thread::current().name().unwrap_or("").to_string());
        })));
        let mut parser = crate::StreamingParser::new(base);
        frame.feed_preparsed_mutations(&parser.feed_str("<!doctype html><body><p id=probe>Ready</p><style>#probe{color:red}</style>"));
        assert_eq!(frame.doc.document_stylesheets.len(), 1);
        assert!(frame.doc.inline_stylesheet_cache.is_empty());
        assert!(!frame.doc.stylesheet.rules.iter().any(|rule| rule.original_selector == "#probe"));
        frame.feed_preparsed_mutations(&parser.finish());
        frame.finish_loading();
        assert!(wake_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap().starts_with("webcore-css-parse-"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while frame.doc.has_pending_async_inline_stylesheets() || frame.doc.pending_stylesheets.is_some() {
            assert!(std::time::Instant::now() < deadline);
            frame.update_frame();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        frame.update_frame();
        let node = frame.doc.get_element_by_id("probe").unwrap();
        assert_eq!(frame.doc.get_node(node).unwrap().style.text.color, crate::Color::rgb(255, 0, 0));
        assert_eq!(frame.doc.inline_stylesheet_cache.len(), 1);
        assert!(frame.doc.loaded_linked_stylesheets.is_empty());
        assert!(frame.stylesheet_tx.is_none());
    }

    #[test]
    fn streaming_metadata_preserves_styles_until_document_changes() {
        use crate::html::streaming::{DomMutation, ResourceKind};
        for prepared in [false, true] {
            let mut frame = EngineFrame::empty(320.0, 200.0);
            frame.start_streaming("about:metadata-only");
            frame.feed_html_chunk(b"<!doctype html><body><p id=ready>Ready</p>");
            frame.update_frame();
            let id = frame.doc.get_element_by_id("ready").unwrap();
            let style = frame.doc.get_node(id).unwrap().style.clone();
            let generation = frame.doc.layout_generation;
            assert!(!frame.doc.style_dirty);
            let mutations = [
                DomMutation::TitleChanged { title: "New title".into() },
                DomMutation::ResourceHint {
                    kind: ResourceKind::Image,
                    url: "about:unused-image".into(),
                },
                DomMutation::AppendText { parent_path: vec![], text: String::new() },
                DomMutation::SetRootAttributes { attributes: Default::default() },
                DomMutation::SetDocumentMode {
                    doctype: Some(crate::html::doctype::parse_doctype("html")),
                },
            ];
            let hints = frame.apply_streamed_mutations(&mutations, prepared);
            assert_eq!(frame.doc.title, "New title");
            assert_eq!(hints.len(), 1);
            assert!(!frame.doc.style_dirty);
            assert!(!frame.needs_style);
            assert!(!frame.needs_layout);
            assert_eq!(frame.doc.layout_generation, generation);
            assert!(std::sync::Arc::ptr_eq(&style, &frame.doc.get_node(id).unwrap().style));
            frame.apply_streamed_mutations(&[
                DomMutation::SetRootAttributes {
                    attributes: [("class".into(), "updated".into())].into(),
                },
            ], prepared);
            assert!(frame.doc.style_dirty);
            assert!(frame.needs_style);
            frame.update_frame();
            assert!(!frame.doc.style_dirty);
            frame.apply_streamed_mutations(&[
                DomMutation::SetDocumentMode { doctype: None },
            ], prepared);
            assert!(frame.doc.style_dirty, "a changed quirks mode must still recascade");
            assert!(frame.needs_style);
        }
    }

    #[test]
    fn close_only_streaming_updates_preserve_cached_styles() {
        for prepared in [false, true] {
            let mut frame = EngineFrame::empty(320.0, 200.0);
            frame.start_streaming("about:close-only");
            let mut parser = crate::StreamingParser::new("about:close-only");
            let prefix = "<body><section><p id=ready>Ready";
            if prepared { frame.feed_preparsed_mutations(&parser.feed_str(prefix)); }
            else { frame.feed_html_chunk(prefix.as_bytes()); }
            frame.update_frame();
            let id = frame.doc.get_element_by_id("ready").unwrap();
            let style = frame.doc.get_node(id).unwrap().style.clone();
            let generation = frame.doc.layout_generation;
            assert!(!frame.doc.style_dirty);
            if prepared { frame.feed_preparsed_mutations(&parser.feed_str("</p></section>")); }
            else { frame.feed_html_chunk(b"</p></section>"); }
            assert!(!frame.doc.style_dirty, "ignored closing notifications must not invalidate styles");
            assert_eq!(frame.doc.layout_generation, generation);
            assert!(std::sync::Arc::ptr_eq(&style, &frame.doc.get_node(id).unwrap().style));
        }
    }

    #[test]
    fn streaming_script_checkpoint_publishes_style_text_and_its_single_sheet() {
        let mut frame = EngineFrame::new_preparsed_streaming(320.0, 200.0, "about:checkpoint-cssom");
        let (_, script) = frame.feed_html_until_script(concat!(
            "<!doctype html><style id=sheet>body{color:green}</style>",
            "<script>inspect();</script><p>After</p>",
        ));
        assert!(script.is_some());
        let root = frame.doc.document_element().unwrap();
        let head = frame.doc.head().unwrap();
        let style = frame.doc.get_element_by_id("sheet").unwrap();
        assert_eq!(frame.doc.parent_node(style), head);
        assert_eq!(frame.doc.text_content(style), "body{color:green}");
        assert_eq!(frame.doc.style_sheet_owner_node(0), Some(style));
        assert_eq!(frame.doc.style_sheet_owner_node(1), None);
        assert!(frame.doc.sheet_css_rules(0).is_some_and(|rules| rules.len() == 1));
        assert!(frame.doc.outer_html(root).contains("<style id=\"sheet\">body{color:green}</style>"));

        assert!(frame.feed_html_until_script("").1.is_none());
        frame.finish_loading();
        frame.doc.update_computed_style(&mut frame.engine);
        assert_eq!(frame.doc.style_sheet_owner_node(0), Some(style));
        assert!(frame.doc.sheet_css_rules(1).is_none());
    }

    #[test]
    fn streaming_script_checkpoints_keep_native_node_identity_across_resume() {
        let mut frame = EngineFrame::new_preparsed_streaming(320.0, 200.0, "about:script-checkpoint");
        let (_, first) = frame.feed_html_until_script(concat!(
            "<!doctype html><script id=early>early();</script>",
            "<main id=later>Later</main><script id=late>late();</script>",
        ));
        let first = first.unwrap();
        let root = frame.doc.document_element().unwrap();
        let head = frame.doc.head().unwrap();
        assert_eq!(frame.doc.get_element_by_id("early"), Some(first));
        assert_eq!(frame.doc.parent_node(first), head);
        assert_eq!(frame.doc.text_content(first), "early();");
        assert!(frame.doc.is_connected(first));
        assert!(frame.doc.body().is_none());
        assert!(frame.doc.get_element_by_id("later").is_none());

        let retained = frame.doc.create_text_node("Script appended root text");
        frame.doc.append_child(root, retained);
        let (_, second) = frame.feed_html_until_script("");
        let second = second.unwrap();
        let body = frame.doc.body().unwrap();
        let later = frame.doc.get_element_by_id("later").unwrap();
        assert_eq!(frame.doc.get_element_by_id("late"), Some(second));
        assert_eq!(frame.doc.parent_node(second), body);
        assert_eq!(frame.doc.text_content(second), "late();");
        assert!(frame.doc.is_connected(second));
        assert_eq!(frame.doc.parent_node(later), body);
        assert_eq!(frame.doc.previous_sibling(body), retained);

        assert!(frame.feed_html_until_script("").1.is_none());
        frame.finish_loading();
        assert_eq!(frame.doc.child_nodes(root), [head, retained, body]);
        assert_eq!(frame.doc.parent_node(retained), root);
        assert_eq!(frame.doc.get_element_by_id("early"), Some(first));
        assert_eq!(frame.doc.get_element_by_id("late"), Some(second));
    }

    #[test]
    fn streaming_head_preview_does_not_leave_skeleton_body_in_arena() {
        use crate::dom::arena::NodeId;

        for prepared in [false, true] {
            let mut frame = EngineFrame::empty(320.0, 200.0);
            let base = "about:streaming-skeleton";
            frame.start_streaming(base);
            let root = NodeId(frame.doc.root.node_id);
            assert!(frame.doc.root.children.is_empty());
            assert_eq!(frame.doc.arena.children(root).count(), 0);
            let mut parser = crate::StreamingParser::new(base);
            let head = "<!doctype html><html><head><title>Preview</title></head>";
            if prepared {
                frame.feed_preparsed_mutations(&parser.feed_str(head));
            } else {
                frame.feed_html_chunk(head.as_bytes());
            }
            frame.update_frame();
            assert_eq!(frame.doc.title, "Preview");
            assert_eq!(frame.doc.root.children.len(), 1);
            assert_eq!(frame.doc.root.children[0].tag, "head");
            let arena_children: Vec<_> = frame.doc.arena.children(root).collect();
            assert_eq!(arena_children, vec![NodeId(frame.doc.root.children[0].node_id)]);

            let body = "<body id=lia-body class=real-body><p id=ready>Ready</p></body></html>";
            if prepared {
                frame.feed_preparsed_mutations(&parser.feed_str(body));
                frame.feed_preparsed_mutations(&parser.finish());
            } else {
                frame.feed_html_chunk(body.as_bytes());
            }
            frame.finish_loading();
            frame.update_frame();
            let body_id = frame.doc.get_element_by_id("lia-body").unwrap();
            let layout_bodies: Vec<_> = frame.doc.root.children.iter()
                .filter(|node| node.tag == "body").map(|node| node.node_id).collect();
            let arena_bodies: Vec<_> = frame.doc.arena.children(root)
                .filter(|id| frame.doc.arena.get(*id).tag == "body").collect();
            assert_eq!(layout_bodies, vec![body_id]);
            assert_eq!(arena_bodies, vec![NodeId(body_id)]);
            assert_eq!(frame.doc.arena.get(NodeId(body_id)).parent, root);
            assert_eq!(frame.doc.get_node(body_id).unwrap().attributes.get("class")
                .map(String::as_str), Some("real-body"));
            let arena_children: Vec<_> = frame.doc.arena.children(root).collect();
            let layout_children: Vec<_> = frame.doc.root.children.iter()
                .map(|node| NodeId(node.node_id)).collect();
            assert_eq!(arena_children, layout_children);
            assert!(frame.doc.get_element_by_id("ready").is_some());
        }
    }

    #[test]
    fn preparsed_streamed_mutations_match_direct_feed_and_eof() {
        let html = "<!doctype html><html lang=en><head><style>p{color:red}</style><script>var x='<p>fake</p>';</script></head><body><p id=ready>caf\u{e9} &amp; \u{20ac}</p><svg width=20 height=20><g><rect width=10 height=10/></g></svg><style>p{background:blue}</style><title>EOF title";
        let mut direct = EngineFrame::empty(320.0, 200.0);
        let mut prepared = EngineFrame::empty(320.0, 200.0);
        direct.start_streaming("about:parity");
        prepared.start_streaming("about:parity");
        let mut parser = crate::StreamingParser::new("about:parity");
        let mut start = 0;
        let mut direct_hints = Vec::new();
        let mut prepared_hints = Vec::new();
        for end in html.char_indices().map(|(index, _)| index)
            .filter(|index| *index > 0 && index % 7 == 0)
            .chain(std::iter::once(html.len()))
        {
            let chunk = &html[start..end];
            direct_hints.extend(direct.feed_html_chunk(chunk.as_bytes()));
            prepared_hints.extend(prepared.feed_preparsed_mutations(&parser.feed_str(chunk)));
            start = end;
        }
        direct.finish_loading();
        prepared.feed_preparsed_mutations(&parser.finish());
        prepared.finish_loading();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while prepared.doc.has_pending_async_inline_stylesheets() {
            assert!(std::time::Instant::now() < deadline,
                "pending inline CSS: receiver={}, publisher_owners={:?}, sources={:?}, installed={:?}",
                prepared.doc.pending_stylesheets.is_some(),
                prepared.stylesheet_tx.as_ref().map(std::sync::Arc::strong_count),
                prepared.doc.document_stylesheets,
                prepared.doc.inline_stylesheet_cache.keys().collect::<Vec<_>>());
            prepared.poll_streamed_stylesheets();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(direct.doc.stylesheet.rules.len(), prepared.doc.stylesheet.rules.len());
        assert_eq!(direct.doc.outer_html(direct.doc.root.node_id), prepared.doc.outer_html(prepared.doc.root.node_id));
        assert_eq!(direct.doc.title, "EOF title");
        assert_eq!(direct.doc.title, prepared.doc.title);
        assert_eq!(format!("{direct_hints:?}"), format!("{prepared_hints:?}"));
        assert_eq!(format!("{:?}", direct.doc.document_stylesheets), format!("{:?}", prepared.doc.document_stylesheets));
        let ready = prepared.doc.get_element_by_id("ready").unwrap();
        assert_eq!(crate::dom::get_text_content(prepared.doc.get_node(ready).unwrap()), "caf\u{e9} & \u{20ac}");
    }

    #[test]
    fn streamed_title_updates_document_before_layout_and_at_eof() {
        let mut frame = EngineFrame::empty(320.0, 200.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(b"<title>Ready &amp; waiting</title>");
        assert_eq!(frame.doc.title, "Ready & waiting");

        frame.start_streaming("https://example.test/next");
        frame.feed_html_chunk(b"<title>Final title");
        frame.finish_loading();
        assert_eq!(frame.doc.title, "Final title");
    }

    #[test]
    fn webm_presentation_backpressure_retains_frames_for_video_worker_retry() {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        tx.send(PendingVideoUpdate::Frames {
            node_id: 1,
            frames: vec![],
        })
        .ok()
        .unwrap();
        assert!(matches!(
            try_send_webm_update(
                &tx,
                PendingVideoUpdate::WebmFrames {
                    node_id: 2,
                    generation: 0,
                    frames: vec![],
                },
                0,
            ),
            Err(std::sync::mpsc::TrySendError::Full(
                PendingVideoUpdate::WebmFrames {
                    node_id: 2,
                    generation: 0,
                    ..
                }
            ))
        ));
        let metadata = PendingVideoUpdate::Metadata {
            node_id: 2,
            metadata: crate::video::backend::MediaMetadata {
                presentation_size: None,
                duration: Some(1.0),
                width: None,
                height: None,
                sample_rate: Some(48_000),
                channels: Some(2),
            },
        };
        assert!(matches!(
            try_send_webm_update(&tx, metadata, 0),
            Err(std::sync::mpsc::TrySendError::Full(
                PendingVideoUpdate::Metadata { .. }
            ))
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(PendingVideoUpdate::Frames { node_id: 1, .. })
        ));
        assert!(matches!(
            try_send_webm_update(
                &tx,
                PendingVideoUpdate::WebmFrames {
                    node_id: 2,
                    generation: 0,
                    frames: vec![],
                },
                0,
            ),
            Ok(true)
        ));
        drop(rx);
        assert!(matches!(
            try_send_webm_update(
                &tx,
                PendingVideoUpdate::WebmFrames {
                    node_id: 2,
                    generation: 0,
                    frames: vec![],
                },
                0,
            ),
            Err(std::sync::mpsc::TrySendError::Disconnected(_))
        ));
    }

    #[test]
    fn stale_webm_presentation_does_not_wait_on_a_full_channel_after_seek() {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        tx.send(PendingVideoUpdate::Frames {
            node_id: 1,
            frames: vec![],
        })
        .ok()
        .unwrap();
        assert!(matches!(
            try_send_webm_update(
                &tx,
                PendingVideoUpdate::WebmFrames {
                    node_id: 2,
                    generation: 0,
                    frames: vec![],
                },
                1
            ),
            Ok(false)
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(PendingVideoUpdate::Frames { node_id: 1, .. })
        ));
        assert!(matches!(
            rx.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        assert!(matches!(
            try_send_webm_update(
                &tx,
                PendingVideoUpdate::WebmFrames {
                    node_id: 2,
                    generation: 1,
                    frames: vec![],
                },
                1
            ),
            Ok(true)
        ));
    }

    #[test]
    fn typed_vp9_source_paints_a_first_frame() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../webmedia/tests/fixtures/vp9-lossless.webm"
        );
        let mut frame = EngineFrame::empty(640.0, 480.0);
        frame.load_html(&format!(
            "<video id=movie autoplay muted><source src='{path}' type='video/webm; codecs=\"vp9\"'></video>"));
        let id = frame.doc.get_element_by_id("movie").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            frame.update_frame();
            let node = frame.doc.find_webcore(id).unwrap();
            if node.image_data.is_some() {
                assert_eq!((node.image_width, node.image_height), (160, 96));
                assert!(frame.doc.media_duration(id).unwrap() > 0.0);
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "typed VP9 source did not paint"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn local_webm_vp8_video_paints_a_frame() {
        let Ok(path) = std::env::var("WEBCORE_WEBM_FIXTURE") else {
            return;
        };
        let mut frame = EngineFrame::empty(640.0, 480.0);
        frame.load_html(&format!(
            "<video id=movie autoplay muted src='{path}'></video>"
        ));
        let id = frame.doc.get_element_by_id("movie").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            frame.update_frame();
            let node = frame.doc.find_webcore(id).unwrap();
            if node.image_data.is_some() {
                assert_eq!(node.image_width, 64);
                assert_eq!(node.image_height, 48);
                assert!(frame.doc.media_duration(id).unwrap() > 0.0);
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "VP8 frame did not paint"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn mp4_video_metadata_arrives_from_http_before_picture_data() {
        use std::io::{Read, Write};

        let Ok(path) = std::env::var("WEBCORE_MP4_FIXTURE") else {
            return;
        };
        let bytes = std::fs::read(path).unwrap();
        let prefix = bytes[..64 * 1024].to_vec();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/movie.mp4", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            let _ = socket.read(&mut request);
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", prefix.len()).unwrap();
            socket.write_all(&prefix).unwrap();
        });

        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.load_html(&format!("<video id=movie src='{url}'></video>"));
        let id = frame.doc.get_element_by_id("movie").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            frame.update_frame();
            let node = frame.doc.find_webcore(id).unwrap();
            if (node.image_width, node.image_height) == (1280, 720) {
                assert!(node.image_data.is_none());
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "MP4 metadata did not arrive"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(frame.doc.media_duration(id).unwrap() > 80.0);
        server.join().unwrap();
    }

    #[test]
    fn video_src_streams_and_plays_before_http_response_finishes() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/movie.y4m", listener.local_addr().unwrap());
        let first = b"YUV4MPEG2 W2 H2 F25:1 C420\nFRAME\n\x10\x10\x10\x10\x80\x80";
        let second = b"FRAME\n\xeb\xeb\xeb\xeb\x80\x80";
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            let _ = socket.read(&mut request);
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: video/x-yuv4mpeg2\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", first.len() + second.len()).unwrap();
            socket.write_all(first).unwrap();
            socket.flush().unwrap();
            release_rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            socket.write_all(second).unwrap();
        });

        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.load_html(&format!(
            "<video id=movie width=100 height=80 src='{url}' controls></video>"
        ));
        let id = frame.doc.get_element_by_id("movie").unwrap();
        // Y4M is fetched on explicit playback, not paused preload.
        assert!(frame.doc.media_play(id));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            frame.update_frame();
            if frame.doc.find_webcore(id).unwrap().image_data.is_some() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "first video frame did not arrive"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(
            &frame
                .doc
                .find_webcore(id)
                .unwrap()
                .image_data
                .as_ref()
                .unwrap()[..4],
            &[0, 0, 0, 255]
        );
        release_tx.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            frame.update_frame();
            if frame
                .doc
                .find_webcore(id)
                .unwrap()
                .image_data
                .as_ref()
                .unwrap()[0]
                == 255
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "second video frame did not play"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        server.join().unwrap();
    }

    #[test]
    fn prefixed_transform_keyframes_remain_compositor_only() {
        let overrides = std::collections::HashMap::from([(
            1,
            vec![
                ("-webkit-transform".to_string(), "rotate(10deg)".to_string()),
                ("-ms-transform".to_string(), "rotate(10deg)".to_string()),
                ("transform".to_string(), "rotate(10deg)".to_string()),
            ],
        )]);
        assert!(animation_overrides_are_transform_only(&overrides));
    }

    #[test]
    fn queued_stylesheet_fragments_are_coalesced_after_bounded_polling() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.load_html("<p id=target class=batch-99>CSS batches</p>");
        frame.update_frame();
        let generation = frame.doc.layout_generation;
        let rules_before = frame.doc.stylesheet.rules.len();
        let (tx, rx) = std::sync::mpsc::channel();
        for i in 0..100 {
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author(&format!(".batch-{i} {{ color: red }}"));
            tx.send((0, String::new(), sheet, String::new()).into())
                .unwrap();
        }
        frame.doc.pending_stylesheets = Some(rx);
        frame.last_resource_relayout = Some(std::time::Instant::now() + std::time::Duration::from_secs(10));
        let mut previous = rules_before;
        for _ in 0..100 {
            frame.update_frame();
            let current = frame.doc.stylesheet.rules.len();
            assert!(current > previous && current - previous <= STYLESHEET_UPDATES_PER_FRAME);
            assert_eq!(frame.doc.layout_generation, generation, "polling must not bypass the visual batch deadline");
            previous = current;
            if current == rules_before + 100 { break; }
        }
        assert_eq!(frame.doc.stylesheet.rules.len(), rules_before + 100);
        frame.last_resource_relayout = Some(std::time::Instant::now() - std::time::Duration::from_millis(32));
        assert!(frame.update_frame());
        assert_eq!(frame.doc.layout_generation, generation + 1);
        let target = frame.doc.get_node(frame.doc.get_element_by_id("target").unwrap()).unwrap();
        assert_eq!(target.style.text.color, Color::rgb(255, 0, 0));
    }

    #[test]
    fn resource_geometry_dirty_flags_wait_for_the_coalesced_commit() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.load_html("<p>Resource geometry</p>");
        frame.update_frame();
        let generation = frame.doc.layout_generation;
        // Keep a worker channel live, as during a burst of font/image arrivals.
        let (_tx, rx) = std::sync::mpsc::channel();
        frame.doc.pending_stylesheets = Some(rx);
        frame.last_resource_relayout =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(1));
        frame.pending_resource_relayout = true;
        mark_font_layout_dirty(&mut frame.doc.root);

        assert!(!frame.update_frame());
        assert_eq!(frame.doc.layout_generation, generation);
        assert!(frame.pending_resource_relayout);
        assert!(
            frame.doc.has_dirty_layout(),
            "resource geometry must not be discarded"
        );
        frame.last_resource_relayout =
            Some(std::time::Instant::now() - std::time::Duration::from_millis(32));
        assert!(frame.update_frame());
        assert_eq!(frame.doc.layout_generation, generation + 1);
        assert!(!frame.pending_resource_relayout);
        assert!(
            !frame.update_frame(),
            "no second resource layout after commit"
        );
    }

    #[test]
    fn prepared_and_streamed_frames_share_first_layout_with_supplied_fonts() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let html = "<!doctype html><html><head><style>body{margin:0}p{font-family:'Rune Cache Fixture';font-size:12px}@media(min-width:300px){p{font-size:20px;line-height:24px}}</style></head><body><p id=text>WWii 123 WWii</p></body></html>";
        let mut prepared = EngineFrame::empty(320.0, 240.0);
        prepared.engine.font_system = Some(&mut fonts);
        prepared.load_html_with_base(html, "https://example.test/page");
        assert_eq!(
            prepared.doc.layout_generation, 0,
            "preparation must not lay out"
        );
        assert_eq!(
            (prepared.doc.viewport_w, prepared.doc.viewport_h),
            (320.0, 240.0)
        );
        assert_eq!(prepared.doc.base_url, "https://example.test/page");
        prepared.update_frame();
        assert_eq!(prepared.doc.layout_generation, 1);

        let mut streamed = EngineFrame::empty(320.0, 240.0);
        streamed.engine.font_system = Some(&mut fonts);
        streamed.start_streaming("https://example.test/page");
        for chunk in html.as_bytes().chunks(37) {
            streamed.feed_html_chunk(chunk);
        }
        streamed.finish_loading();
        streamed.update_frame();
        let prepared_id = prepared.doc.get_element_by_id("text").unwrap();
        let streamed_id = streamed.doc.get_element_by_id("text").unwrap();
        let actual = prepared.doc.get_box_by_id(prepared_id).unwrap();
        let expected = streamed.doc.get_box_by_id(streamed_id).unwrap();
        assert_eq!(actual.style.font.font_size, crate::types::CssLength::Px(20.0));
        assert_eq!(actual.style.font.font_size, expected.style.font.font_size);
        assert_eq!(
            actual.layout.line_cache.len(),
            expected.layout.line_cache.len()
        );
        assert!(!actual.layout.line_cache.is_empty());
        for (line, reference) in actual
            .layout
            .line_cache
            .iter()
            .zip(&expected.layout.line_cache)
        {
            assert_eq!(line.width, reference.width);
            assert_eq!(line.char_x, reference.char_x);
        }
    }

    #[test]
    fn frame_preparation_starts_resources_before_first_layout() {
        let (css_started_tx, css_started_rx) = std::sync::mpsc::channel();
        let (css_release_tx, css_release_rx) = std::sync::mpsc::channel();
        let css_release_rx = std::sync::Mutex::new(css_release_rx);
        let stylesheet_loader: crate::StylesheetLoader = std::sync::Arc::new(move |_| {
            css_started_tx.send(()).unwrap();
            css_release_rx
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            Ok("#text{font-size:22px}".into())
        });
        let (image_started_tx, image_started_rx) = std::sync::mpsc::channel();
        let image_loader: crate::ImageLoader = std::sync::Arc::new(move |_| {
            image_started_tx.send(()).unwrap();
            None
        });
        let html = "<link rel=stylesheet href='https://frame-preparation.test/sheet.css'><p id=text>Prepared resources</p><img src='https://frame-preparation.test/image.png'>";
        let doc = crate::load_html_with_resource_loaders_and_initial_layout(
            html,
            "https://frame-preparation.test/",
            320.0,
            240.0,
            crate::types::ComponentRegistry::default(),
            None,
            Some(stylesheet_loader),
            None,
            Some(image_loader),
            true,
            true,
            false,
            std::time::Duration::ZERO,
            false,
            None,
            crate::MarkupKind::Html,
        );
        assert_eq!(doc.layout_generation, 0);
        assert!(doc.pending_stylesheets.is_some());
        assert!(doc.pending_images.is_some());
        css_started_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        image_started_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        css_release_tx.send(()).unwrap();
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.engine.font_system = Some(&mut fonts);
        frame.doc = doc;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            frame.update_frame();
            let id = frame.doc.get_element_by_id("text").unwrap();
            if frame.doc.get_box_by_id(id).unwrap().style.font.font_size
                == crate::types::CssLength::Px(22.0)
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "prepared CSS was not applied"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(frame.doc.layout_generation > 0);
    }

    #[test]
    fn public_loader_keeps_initial_layout_while_frame_preparation_defers_it() {
        let html = "<style>p{font:20px/24px 'Rune Cache Fixture'}</style><p id=text>WWii 123</p>";
        let mut renderer = crate::renderer::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(false),
        );
        let loaded = crate::load_html_reusing_with_stylesheet_loader_and_wait(
            html,
            "https://example.test/",
            320.0,
            240.0,
            crate::types::ComponentRegistry::default(),
            Some(&mut renderer),
            None,
            std::time::Duration::ZERO,
        );
        assert!(loaded.layout_generation > 0);
        let loaded_id = loaded.get_element_by_id("text").unwrap();
        assert!(
            !loaded
                .get_box_by_id(loaded_id)
                .unwrap()
                .layout
                .line_cache
                .is_empty()
        );
        let prepared = crate::prepare_html_for_frame(
            html,
            "https://example.test/",
            320.0,
            240.0,
            crate::types::ComponentRegistry::default(),
        );
        assert_eq!(prepared.layout_generation, 0);
        let prepared_id = prepared.get_element_by_id("text").unwrap();
        assert!(
            prepared
                .get_box_by_id(prepared_id)
                .unwrap()
                .layout
                .line_cache
                .is_empty()
        );
    }

    #[test]
    fn loaded_frame_recomputes_loader_geometry_with_its_supplied_fonts() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let html =
            "<style>p{font:20px/24px 'Rune Cache Fixture'}</style><p id=text>WWii 123 WWii</p>";
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.engine.font_system = Some(&mut fonts);
        frame.load_html(html);
        let id = frame.doc.get_element_by_id("text").unwrap();
        assert!(
            frame
                .doc
                .get_box_by_id(id)
                .unwrap()
                .layout
                .line_cache
                .is_empty()
        );
        assert!(frame.doc.get_box_by_id(id).unwrap().layout.layout_dirty);
        frame.update_frame();
        let mut fresh = EngineFrame::empty(320.0, 240.0);
        fresh.engine.font_system = Some(&mut fonts);
        fresh.doc = crate::parse_html(html);
        fresh.update_frame();
        let fresh_id = fresh.doc.get_element_by_id("text").unwrap();
        let actual = &frame.doc.get_box_by_id(id).unwrap().layout.line_cache;
        let expected = &fresh.doc.get_box_by_id(fresh_id).unwrap().layout.line_cache;
        assert!(!actual.is_empty());
        assert_eq!(actual.len(), expected.len());
        for (line, reference) in actual.iter().zip(expected) {
            assert_eq!(line.width, reference.width);
            assert_eq!(line.char_x, reference.char_x);
        }
    }

    #[test]
    fn external_font_batch_commits_geometry_before_returning() {
        let mut renderer = crate::renderer::Renderer::from_font_system(
            crate::layout::inline_layout::cache_test_font_system(true),
        );
        let html = "<style>p{font:20px/24px 'Completed Baseline','Rune Cache Fixture'}</style><p id=text>WWii 123 WWii</p>";
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.engine.font_system = Some(&mut renderer.font_system);
        frame.load_html(html);
        frame.update_frame();
        let generation = frame.doc.layout_generation;
        let rules_before = frame.doc.stylesheet.rules.len();
        let id = frame.doc.get_element_by_id("text").unwrap();
        let before = frame.doc.get_box_by_id(id).unwrap().layout.line_cache[0].width;
        assert!(frame.engine.load_font_face_bytes_for_page(
            &crate::css::FontFaceDecl {
                family: "Completed Baseline".into(),
                ..Default::default()
            },
            include_bytes!("tests/fixtures/fonts/roboto-v20-latin-regular.eot").to_vec(),
            "https://example.test/",
        ));
        let update = frame.commit_font_change();
        assert!(update.rebuild_display_list);
        assert_eq!(frame.doc.layout_generation, generation + 1);
        assert_eq!(frame.doc.stylesheet.rules.len(), rules_before);
        assert!(!frame.needs_layout);
        assert!(!frame.needs_style);
        let mut fresh = EngineFrame::empty(320.0, 240.0);
        fresh.engine.font_system = Some(&mut renderer.font_system);
        fresh.doc = crate::parse_html(html);
        fresh.update_frame();
        let fresh_id = fresh.doc.get_element_by_id("text").unwrap();
        let actual = &frame.doc.get_box_by_id(id).unwrap().layout.line_cache;
        let expected = &fresh.doc.get_box_by_id(fresh_id).unwrap().layout.line_cache;
        assert_ne!(actual[0].width, before);
        assert_eq!(actual.len(), expected.len());
        for (line, reference) in actual.iter().zip(expected) {
            assert_eq!(line.width, reference.width);
            assert_eq!(line.char_x, reference.char_x);
        }
    }

    #[test]
    fn ready_font_batch_keeps_animation_paint_coherent_until_geometry_commit() {
        fn assert_matches_fresh(
            frame: &mut EngineFrame,
            renderer: &mut crate::renderer::Renderer,
            html: &str,
        ) {
            let mut fresh = EngineFrame::empty(320.0, 240.0);
            fresh.engine.font_system = Some(&mut renderer.font_system);
            fresh.load_html(html);
            fresh.update_frame();
            fresh.doc.animation_overrides = frame.doc.animation_overrides.clone();
            let id = frame.doc.get_element_by_id("text").unwrap();
            let fresh_id = fresh.doc.get_element_by_id("text").unwrap();
            if id != fresh_id {
                if let Some(overrides) = fresh.doc.animation_overrides.remove(&id) {
                    fresh.doc.animation_overrides.insert(fresh_id, overrides);
                }
            }
            let lines = &frame.doc.get_box_by_id(id).unwrap().layout.line_cache;
            let expected = &fresh.doc.get_box_by_id(fresh_id).unwrap().layout.line_cache;
            assert!(!lines.is_empty());
            assert_eq!(lines.len(), expected.len());
            for (line, reference) in lines.iter().zip(expected) {
                assert_eq!(line.width, reference.width);
                assert_eq!(line.char_x, reference.char_x);
            }
            let mut actual = tiny_skia::Pixmap::new(320, 240).unwrap();
            let mut reference = tiny_skia::Pixmap::new(320, 240).unwrap();
            renderer.invalidate_display_list();
            renderer.render(&mut frame.doc, &mut actual, 1.0);
            renderer.invalidate_display_list();
            renderer.render(&mut fresh.doc, &mut reference, 1.0);
            let first_difference = actual
                .data()
                .chunks_exact(4)
                .zip(reference.data().chunks_exact(4))
                .position(|(pixel, expected)| pixel != expected);
            assert_eq!(first_difference, None, "first differing pixel");
        }

        let html = "<style>body{margin:0}#text{font-family:'Delayed Font','Rune Cache Fixture';font-size:20px;line-height:24px;animation:fade 100s linear infinite}@keyframes fade{from{opacity:.5}to{opacity:1}}</style><p id=text>WWii 123 <span>WWii 123</span></p>";
        let mut renderer = crate::renderer::Renderer::new();
        renderer.use_tiles = false;
        renderer.font_system = crate::layout::inline_layout::cache_test_font_system(true);
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.engine.font_system = Some(&mut renderer.font_system);
        frame.load_html(html);
        frame.update_frame();
        let generation = frame.doc.layout_generation;
        let faces = renderer.font_system.db().len();
        let (_tx, rx) = std::sync::mpsc::channel();
        frame.doc.pending_stylesheets = Some(rx);
        frame.last_resource_relayout =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(1));
        frame.engine.queue_ready_font_for_test(
            crate::css::FontFaceDecl {
                family: "Delayed Font".into(),
                ..Default::default()
            },
            include_bytes!("tests/fixtures/fonts/roboto-v20-latin-regular.eot").to_vec(),
        );
        assert!(!frame.doc.active_animations.is_empty());
        frame.doc.active_animations[0].start_time =
            std::time::Instant::now() - std::time::Duration::from_secs(25);
        let before_commit = frame.update_frame_detailed();
        assert!(before_commit.paint_only_display_list_rebuild);
        assert_eq!(renderer.font_system.db().len(), faces);
        assert_eq!(frame.doc.layout_generation, generation);
        assert!(frame.engine.has_pending_fonts());
        assert_matches_fresh(&mut frame, &mut renderer, html);

        frame.last_resource_relayout =
            Some(std::time::Instant::now() - std::time::Duration::from_millis(33));
        let committed = frame.update_frame_detailed();
        assert!(committed.rebuild_display_list);
        assert!(renderer.font_system.db().len() > faces);
        assert_eq!(frame.doc.layout_generation, generation + 1);
        assert!(!frame.pending_resource_relayout);
        assert_matches_fresh(&mut frame, &mut renderer, html);
        frame.update_frame();
        assert_eq!(frame.doc.layout_generation, generation + 1);
    }

    #[test]
    fn explicit_layout_consumes_ready_font_before_batch_deadline() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(true);
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.engine.font_system = Some(&mut fonts);
        frame.load_html("<p style=font-family:'Delayed Font'>WWii 123</p>");
        frame.update_frame();
        let faces = fonts.db().len();
        frame.last_resource_relayout =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(1));
        frame.engine.queue_ready_font_for_test(
            crate::css::FontFaceDecl {
                family: "Delayed Font".into(),
                ..Default::default()
            },
            include_bytes!("tests/fixtures/fonts/roboto-v20-latin-regular.eot").to_vec(),
        );
        frame.mark_style_dirty();
        assert!(frame.update_frame());
        assert!(fonts.db().len() > faces);
        assert!(!frame.engine.has_pending_fonts());
        assert!(!frame.doc.has_dirty_layout());
    }

    #[test]
    fn reused_frame_new_document_drops_old_ready_font_results() {
        for streaming in [false, true] {
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            let before = fonts.db().len();
            let mut frame = EngineFrame::empty(320.0, 240.0);
            frame.engine.font_system = Some(&mut fonts);
            frame.engine.queue_ready_font_for_test(
                crate::css::FontFaceDecl {
                    family: "Old Frame Font".into(),
                    ..Default::default()
                },
                include_bytes!("tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2").to_vec(),
            );
            if streaming {
                frame.start_streaming("https://example.test/new");
                frame.feed_html_chunk(b"<p>New page</p>");
            } else {
                frame.load_html_with_base("<p>New page</p>", "https://example.test/new");
            }
            assert!(!frame.engine.has_pending_fonts());
            frame.update_frame();
            assert_eq!(fonts.db().len(), before);
            assert!(
                fonts
                    .db()
                    .query(&cosmic_text::fontdb::Query {
                        families: &[cosmic_text::fontdb::Family::Name("Old Frame Font")],
                        ..Default::default()
                    })
                    .is_none()
            );
        }
    }

    #[test]
    fn streamed_plain_rules_restyle_only_matching_destinations() {
        let html = "<div id=menu><span id=label>Menu</span></div><section id=stable><p>Unchanged</p></section>";
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.load_html_with_base(html, "https://example.test/");
        frame.update_frame();
        let stable = frame.doc.get_element_by_id("stable").unwrap();
        let stable_style = frame.doc.get_node(stable).unwrap().style.clone();
        frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: "menu.css".into(), media: String::new(),
        });
        let css = "#menu{color:rgb(17,34,51);width:120px;background:rgb(61,72,83)}";
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author(css);
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(crate::types::PendingStylesheetResult::fragment(
            0, "https://example.test/menu.css".into(), sheet, String::new())).unwrap();
        frame.doc.pending_stylesheets = Some(rx);
        assert!(frame.poll_streamed_stylesheets());
        assert!(!frame.doc.style_dirty, "append must not force the full cascade");
        assert!(frame.pending_resource_targeted_restyle);
        frame.last_resource_relayout = None;
        frame.mark_layout_dirty();
        frame.update_frame();
        let mut oracle = EngineFrame::empty(320.0, 240.0);
        oracle.load_html_with_base(&format!("<style>{css}</style>{html}"), "https://example.test/");
        oracle.update_frame();
        for name in ["menu", "label", "stable"] {
            let actual = frame.doc.get_node(frame.doc.get_element_by_id(name).unwrap()).unwrap();
            let expected = oracle.doc.get_node(oracle.doc.get_element_by_id(name).unwrap()).unwrap();
            assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{name}");
            assert_eq!(actual.layout.border_rect, expected.layout.border_rect, "{name}");
        }
        assert!(std::sync::Arc::ptr_eq(&stable_style, &frame.doc.get_node(stable).unwrap().style),
            "unrelated computed style must be reused");
    }

    #[test]
    fn streamed_plain_rules_preserve_root_units_and_existing_counters() {
        for (html, css, names) in [
            ("<style>html{font-size:16px}.rem{width:2rem}</style><div id=menu class=rem>Menu</div><div id=footer class=rem>Footer</div>",
                "html{font-size:24px}", vec!["menu", "footer"]),
            ("<style>body{counter-reset:item}.item{counter-increment:item}.item::before{content:counter(item)}</style><p class=item id=menu>Menu</p><p class=item id=footer>Footer</p>",
                "#menu{display:none}", vec!["menu", "footer"]),
        ] {
            let mut frame = EngineFrame::empty(320.0, 240.0);
            frame.load_html_with_base(html, "https://example.test/");
            frame.update_frame();
            let slot = frame.doc.document_stylesheets.len();
            frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
                href: "late.css".into(), media: String::new(),
            });
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author(css);
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(crate::types::PendingStylesheetResult::fragment(
                slot, "https://example.test/late.css".into(), sheet, String::new())).unwrap();
            frame.doc.pending_stylesheets = Some(rx);
            frame.update_frame();
            let mut oracle = EngineFrame::empty(320.0, 240.0);
            oracle.load_html_with_base(&format!("{html}<style>{css}</style>"), "https://example.test/");
            oracle.update_frame();
            for name in names {
                let actual = frame.doc.get_node(frame.doc.get_element_by_id(name).unwrap()).unwrap();
                let expected = oracle.doc.get_node(oracle.doc.get_element_by_id(name).unwrap()).unwrap();
                assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{css}: {name}");
                assert_eq!(actual.layout.border_rect, expected.layout.border_rect, "{css}: {name}");
                fn generated(node: &crate::WebCore) -> Vec<String> {
                    fn text(node: &crate::WebCore, output: &mut String) {
                        output.push_str(&node.text);
                        for child in &node.children { text(child, output); }
                    }
                    node.children.iter().filter(|child| child.tag == "::before")
                        .map(|child| { let mut output = String::new(); text(child, &mut output); output })
                        .collect()
                }
                assert_eq!(generated(actual), generated(expected), "{css}: {name} counters");
            }
        }
    }

    #[test]
    fn inserted_plain_rules_preserve_later_winners_and_unrelated_styles() {
        let html = "<div id=menu><span id=label>Menu</span></div><section id=stable><p>Unchanged</p></section>";
        let later_css = "#menu{color:blue}#stable{color:rgb(61,72,83)}";
        let earlier_css = "#menu{width:120px;color:green}";
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.load_html_with_base(html, "https://insert-rules.test/");
        frame.update_frame();
        for href in ["earlier.css", "later.css"] {
            frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
                href: href.into(), media: String::new(),
            });
        }
        let (tx, rx) = std::sync::mpsc::channel();
        frame.doc.pending_stylesheets = Some(rx);
        for (slot, href, css) in [(1, "later.css", later_css), (0, "earlier.css", earlier_css)] {
            let stable = frame.doc.get_element_by_id("stable").unwrap();
            let stable_style = frame.doc.get_node(stable).unwrap().style.clone();
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author(css);
            tx.send(crate::types::PendingStylesheetResult::fragment(slot,
                format!("https://insert-rules.test/{href}"), sheet, String::new())).unwrap();
            assert!(frame.poll_streamed_stylesheets());
            assert!(frame.pending_resource_targeted_restyle);
            assert!(!frame.doc.style_dirty);
            frame.last_resource_relayout = None;
            frame.mark_layout_dirty();
            frame.update_frame();
            if slot == 0 {
                assert!(std::sync::Arc::ptr_eq(&stable_style, &frame.doc.get_node(stable).unwrap().style));
            }
        }
        let mut oracle = EngineFrame::empty(320.0, 240.0);
        oracle.load_html_with_base(&format!("<style>{earlier_css}</style><style>{later_css}</style>{html}"),
            "https://insert-rules.test/");
        oracle.update_frame();
        for name in ["menu", "label", "stable"] {
            let actual = frame.doc.get_node(frame.doc.get_element_by_id(name).unwrap()).unwrap();
            let expected = oracle.doc.get_node(oracle.doc.get_element_by_id(name).unwrap()).unwrap();
            assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{name}");
            assert_eq!(actual.layout.border_rect, expected.layout.border_rect, "{name}");
        }
        let generation = frame.doc.layout_generation;
        let mut future = crate::css::Stylesheet::default();
        future.parse_and_add_author(".future{width:200px;color:red}");
        tx.send(crate::types::PendingStylesheetResult::fragment(0,
            "https://insert-rules.test/earlier.css".into(), future, String::new())).unwrap();
        assert!(!frame.poll_streamed_stylesheets(), "unmatched insertion must not request visual work");
        assert!(!frame.update_frame());
        assert_eq!(frame.doc.layout_generation, generation);
    }

    #[test]
    fn streamed_plain_rules_keep_burst_updates_in_one_resource_batch() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.load_html_with_base("<p id=menu>Menu</p><p id=footer>Footer</p>", "https://example.test/");
        frame.update_frame();
        let generation = frame.doc.layout_generation;
        frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: "menu.css".into(), media: String::new(),
        });
        let (tx, rx) = std::sync::mpsc::channel();
        frame.doc.pending_stylesheets = Some(rx);
        frame.last_resource_relayout = Some(std::time::Instant::now() + std::time::Duration::from_secs(1));
        for css in ["#menu{color:red}", "#footer{color:blue}"] {
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author(css);
            tx.send(crate::types::PendingStylesheetResult::fragment(
                0, "https://example.test/menu.css".into(), sheet, String::new())).unwrap();
            frame.update_frame();
            assert_eq!(frame.doc.layout_generation, generation, "batch must not bypass its deadline");
            assert!(!frame.doc.native_state_dirty && !frame.doc.style_dirty);
            assert!(frame.pending_resource_targeted_restyle);
        }
        frame.last_resource_relayout = Some(std::time::Instant::now() - std::time::Duration::from_millis(32));
        assert!(frame.update_frame());
        assert_eq!(frame.doc.layout_generation, generation + 1);
        assert!(!frame.pending_resource_targeted_restyle && !frame.pending_resource_restyle);
        for (name, color) in [("menu", crate::Color::rgb(255, 0, 0)), ("footer", crate::Color::rgb(0, 0, 255))] {
            let node = frame.doc.get_node(frame.doc.get_element_by_id(name).unwrap()).unwrap();
            assert_eq!(node.style.text.color, color);
        }
    }

    #[test]
    fn unmatched_streamed_plain_rules_do_not_request_visual_work() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.load_html_with_base("<p id=menu>Menu</p>", "https://example.test/");
        frame.update_frame();
        let generation = frame.doc.layout_generation;
        frame.doc.document_stylesheets.push(crate::types::DocumentStylesheet::Linked {
            href: "future.css".into(), media: String::new(),
        });
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author(".future{color:red}");
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(crate::types::PendingStylesheetResult::fragment(
            0, "https://example.test/future.css".into(), sheet, String::new())).unwrap();
        frame.doc.pending_stylesheets = Some(rx);
        assert!(!frame.poll_streamed_stylesheets());
        assert!(!frame.doc.style_dirty && !frame.doc.native_state_dirty);
        assert!(!frame.pending_resource_restyle);
        assert!(frame.doc.stylesheet.rules.iter().any(|rule| rule.original_selector == ".future"));
        assert!(!frame.update_frame());
        assert_eq!(frame.doc.layout_generation, generation);
    }

    #[test]
    fn mutation_layout_consumes_pending_stylesheets_without_a_second_pass() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.load_html("<p id=target>Pending sheet</p>");
        frame.update_frame();
        let generation = frame.doc.layout_generation;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("#target { color: rgb(17,34,51) }");
        tx.send((0, String::new(), sheet, String::new()).into())
            .unwrap();
        frame.doc.pending_stylesheets = Some(rx);
        frame.last_resource_relayout =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(1));
        frame.mark_layout_dirty();
        assert!(frame.update_frame());
        assert_eq!(frame.doc.layout_generation, generation + 1);
        let id = frame.doc.get_element_by_id("target").unwrap();
        assert_eq!(
            frame.doc.get_node(id).unwrap().style.text.color,
            crate::types::Color::rgb(17, 34, 51)
        );
        assert!(!frame.pending_resource_relayout);
        assert!(!frame.pending_resource_restyle);
        frame.last_resource_relayout =
            Some(std::time::Instant::now() - std::time::Duration::from_millis(32));
        assert!(
            !frame.update_frame(),
            "installed CSS was already consumed by the mutation pass"
        );
        assert_eq!(frame.doc.layout_generation, generation + 1);
    }

    #[test]
    fn first_progressive_layout_consumes_ready_css_without_waiting_for_workers() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(b"<html><body><p id=target>Progressive</p>");
        let (tx, rx) = std::sync::mpsc::channel();
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("#target { color: rgb(17,34,51) }");
        tx.send((0, String::new(), sheet, String::new()).into())
            .unwrap();
        frame.doc.pending_stylesheets = Some(rx);
        frame.last_resource_relayout =
            Some(std::time::Instant::now() + std::time::Duration::from_secs(1));
        assert!(frame.update_frame());
        assert!(frame.first_paint_done);
        assert_eq!(frame.doc.layout_generation, 1);
        let id = frame.doc.get_element_by_id("target").unwrap();
        assert_eq!(
            frame.doc.get_node(id).unwrap().style.text.color,
            crate::types::Color::rgb(17, 34, 51)
        );
        assert!(!frame.pending_resource_relayout);
        assert!(!frame.pending_resource_restyle);
        assert!(
            frame.doc.pending_stylesheets.is_some(),
            "first paint must not await remaining workers"
        );
    }

    #[test]
    fn streaming_frame_preserves_document_mode_and_author_control_styles() {
        for (prefix, mode) in [
            (
                "<!doctype html>",
                crate::html::doctype::QuirksMode::NoQuirks,
            ),
            ("", crate::html::doctype::QuirksMode::Quirks),
        ] {
            let mut frame = EngineFrame::empty(320.0, 240.0);
            frame.start_streaming("https://example.test/");
            frame.feed_html_chunk(prefix.as_bytes());
            frame.feed_html_chunk(
                b"<style>input {width:73px;box-sizing:content-box}</style><input id=field>",
            );
            frame.finish_loading();
            frame.update_frame();
            assert_eq!(frame.doc.quirks, mode);
            assert_eq!(frame.doc.doctype != 0, !prefix.is_empty());
            fn field(node: &crate::WebCore) -> Option<&crate::WebCore> {
                if node.attributes.get("id").is_some_and(|id| id == "field") {
                    return Some(node);
                }
                node.children.iter().find_map(field)
            }
            let input = field(&frame.doc.root).unwrap();
            assert_eq!(input.style.box_.box_sizing, crate::types::BoxSizing::ContentBox);
            assert!((input.layout.content_rect.w - 73.0).abs() < 0.01);
        }
    }

    #[test]
    fn streaming_frame_keeps_parser_state_across_chunks() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(b"<html><head><style>.a{color:");
        let before = frame.doc.stylesheet.rules.len();
        frame.feed_html_chunk(b"red}</style></head><body>");
        frame.finish_loading();
        assert!(
            frame.doc.stylesheet.rules.len() > before,
            "split inline style should parse after later chunk arrives"
        );
        assert!(
            frame
                .doc
                .document_stylesheets
                .iter()
                .any(|sheet| matches!(sheet, crate::types::DocumentStylesheet::Inline { css, .. } if css.contains(".a"))),
            "streaming should register inline stylesheets on the document as they arrive"
        );
        let parsed = frame.doc.inline_stylesheet_cache[&0].sheet.clone();
        frame.doc.reevaluate_stylesheet_media(320.0, 240.0);
        assert!(std::sync::Arc::ptr_eq(
            &parsed,
            &frame.doc.inline_stylesheet_cache[&0].sheet,
        ));
    }

    #[test]
    fn streamed_video_fetch_is_scheduled_before_layout() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("/private/tmp/");
        frame.feed_html_chunk(b"<html><body><video autoplay src='/private/tmp/missing-stream.y4m'>");
        assert_eq!(frame.scheduled_videos.len(), 1);
        assert!(frame.video_rx.is_some());
        assert_eq!(frame.doc.layout_generation, 0);
    }

    #[test]
    fn history_media_restore_reschedules_without_layout() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("/private/tmp/");
        frame.feed_html_chunk(
            b"<html><body><video autoplay src='/private/tmp/missing-history-stream.webm'>",
        );
        frame.stop_media_playback();
        let layout_generation = frame.doc.layout_generation;

        frame.resume_media_playback();

        assert_eq!(frame.scheduled_videos.len(), 1);
        assert_eq!(frame.webm_playback.len(), 1);
        assert!(frame.video_rx.is_some());
        assert_eq!(frame.doc.layout_generation, layout_generation);
        frame.stop_media_playback();
    }

    #[test]
    fn history_media_teardown_cancels_workers_without_changing_document_state() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        let (playback, pcm) = crate::video::playback::Playback::new(12.0);
        let control = playback.control.clone();
        let key = (42, "history.webm".to_string());
        frame.scheduled_videos.insert(key.clone());
        frame.webm_playback.insert(key, playback);
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        frame.video_tx = Some(tx);
        frame.video_rx = Some(rx);
        let mut state = crate::video::MediaElementState::default();
        state.current_time = 12.0;
        state.paused = false;
        frame.doc.media_states.insert(42, state);

        frame.stop_media_playback();

        assert!(control.cancelled());
        assert!(frame.webm_playback.is_empty());
        assert!(frame.scheduled_videos.is_empty());
        assert!(frame.video_tx.is_none() && frame.video_rx.is_none());
        assert_eq!(frame.doc.media_states[&42].current_time, 12.0);
        assert!(!frame.doc.media_states[&42].paused);
        drop(pcm);
    }

    #[test]
    fn streamed_muted_autoplay_video_starts_without_a_click() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("/private/tmp/");
        frame.feed_html_chunk(
            b"<html><body><video id=movie autoplay muted preload=none><source src='/private/tmp/missing-stream.mp4' type='video/mp4'>",
        );
        let id = frame.doc.get_element_by_id("movie").unwrap();
        assert_eq!(frame.scheduled_videos.len(), 1);
        assert_eq!(frame.doc.media_muted(id), Some(true));
        assert_eq!(frame.doc.media_paused(id), Some(false));
    }

    #[test]
    fn streamed_inline_styles_reuse_parsed_sheet_across_frames() {
        let load = || {
            let mut frame = EngineFrame::empty(320.0, 240.0);
            frame.start_streaming("https://example.test/");
            frame.feed_html_chunk(b"<style>.shared{color:red}</style><p class='shared'>Text</p>");
            frame.finish_loading();
            frame
        };
        let first = load();
        let second = load();
        assert!(std::sync::Arc::ptr_eq(
            &first.doc.inline_stylesheet_cache[&0].sheet,
            &second.doc.inline_stylesheet_cache[&0].sheet,
        ));
    }

    #[test]
    fn streamed_inline_styles_share_one_deferred_index_rebuild() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            b"<style>.target{color:red}</style><style>.target{color:blue}</style><p class='target'>Text</p>",
        );
        frame.finish_loading();
        frame.update_frame();
        let node = crate::dom::query_selector(&frame.doc.root, ".target").unwrap();
        assert_eq!(node.style.text.color, crate::types::Color::rgb(0, 0, 255));
    }

    #[test]
    fn viewport_change_reevaluates_streamed_style_media() {
        let mut frame = EngineFrame::empty(800.0, 600.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            b"<style media=\"(min-width: 600px)\">.wide-only{color:red}</style><p>Media</p>",
        );
        frame.finish_loading();
        frame.update_frame();
        let wide_rules = frame.doc.stylesheet.rules.len();

        frame.set_viewport(400.0, 600.0);
        assert_eq!(frame.doc.stylesheet.rules.len() + 1, wide_rules);
        frame.set_viewport(800.0, 600.0);
        assert_eq!(frame.doc.stylesheet.rules.len(), wide_rules);
    }

    #[test]
    fn frame_construction_uses_viewport_for_parsed_style_media() {
        let doc = crate::html::parse_html(
            "<style media='(min-width: 600px)'>.wide-only{color:red}</style><p>Media</p>",
        );
        let frame_wide = EngineFrame::new(doc, 800.0, 600.0);
        let wide_rules = frame_wide.doc.stylesheet.rules.len();
        let frame_narrow = EngineFrame::new(frame_wide.doc, 400.0, 600.0);
        assert_eq!(frame_narrow.doc.stylesheet.rules.len() + 1, wide_rules);
    }

    #[test]
    fn streaming_frame_applies_element_and_text_mutations() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(b"<main><h1>Hello");
        frame.feed_html_chunk(b" stream</h1></main>");
        frame.finish_loading();
        let text = crate::dom::get_text_content(&frame.doc.root);
        assert!(text.contains("Hello stream"), "streamed text was {text:?}");
    }

    #[test]
    fn streamed_elements_keep_their_parent_after_an_intermediate_layout() {
        let mut frame = EngineFrame::empty(480.0, 320.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(b"<html><body><main><span>Profile</span><div>Sidebar</div>");
        frame.update_frame();
        let main = crate::dom::query_selector(&frame.doc.root, "main").unwrap();
        assert!(
            main.children
                .iter()
                .any(|child| child.tag == "anonymous-block"),
            "layout must change the child-index structure exercised by this test"
        );
        frame.feed_html_chunk(
            b"<turbo-frame id='late'><h2>Pinned</h2></turbo-frame></main></body></html>",
        );
        frame.finish_loading();

        let main = crate::dom::query_selector(&frame.doc.root, "main").unwrap();
        let late = crate::dom::query_selector(main, "#late").expect("late streamed element");
        assert_eq!(late.tag, "turbo-frame");
        assert_eq!(crate::dom::get_text_content(late), "Pinned");
    }

    #[test]
    fn streaming_frame_adopts_the_document_html_element() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(b"<html><head></head><body><p>Hi</p></body></html>");
        frame.finish_loading();

        assert_eq!(frame.doc.root.tag, "html");
        assert!(
            frame
                .doc
                .root
                .children
                .iter()
                .any(|child| child.tag == "head"),
            "streamed head should be a child of the document root"
        );
        assert!(
            frame
                .doc
                .root
                .children
                .iter()
                .any(|child| child.tag == "body"),
            "streamed body should be a child of the document root"
        );
        assert!(
            !frame
                .doc
                .root
                .children
                .iter()
                .any(|child| child.tag == "html"),
            "streaming must not nest a second html element"
        );
    }

    #[test]
    fn streaming_frame_preserves_document_element_attributes() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html lang="en" class="no-js"><head></head><body><p>Hi</p></body></html>"#,
        );
        frame.finish_loading();

        assert_eq!(frame.doc.root.tag, "html");
        assert_eq!(
            frame.doc.root.attributes.get("lang").map(String::as_str),
            Some("en")
        );
        assert_eq!(
            frame.doc.root.attributes.get("class").map(String::as_str),
            Some("no-js")
        );
        assert!(
            !frame
                .doc
                .root
                .children
                .iter()
                .any(|child| child.tag == "html"),
            "streaming must keep adopting html rather than nesting it"
        );
    }

    #[test]
    fn streaming_frame_keeps_void_head_elements_from_swallowing_body() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html><head><meta charset="utf-8"><link rel="stylesheet" href="/app.css"></head><body><main><h1>Real</h1></main></body></html>"#,
        );
        frame.finish_loading();

        let head = frame
            .doc
            .root
            .children
            .iter()
            .find(|child| child.tag == "head")
            .expect("streamed document should have a head");
        assert!(
            head.children
                .iter()
                .filter(|child| matches!(child.tag.as_str(), "meta" | "link"))
                .all(|child| child.children.is_empty()),
            "void head elements must not become insertion parents"
        );

        let body = frame
            .doc
            .root
            .children
            .iter()
            .find(|child| child.tag == "body")
            .expect("streamed document should have a body");
        assert!(
            body.children.iter().any(|child| child.tag == "main"),
            "visible body content should remain under body"
        );
    }

    #[test]
    fn streaming_frame_inserts_implied_body_for_content_after_head() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html><head><title>T</title></head><div id="app"><form><input name="u" value="a"></form></div></html>"#,
        );
        frame.finish_loading();

        let body = frame
            .doc
            .root
            .children
            .iter()
            .find(|child| child.tag == "body")
            .expect("streamed document should synthesize a body");
        assert!(
            body.children.iter().any(|child| {
                child.tag == "div"
                    && child
                        .attributes
                        .get("id")
                        .is_some_and(|value| value == "app")
            }),
            "content after </head> must be inserted under body, got {:?}",
            body.children
                .iter()
                .map(|child| &child.tag)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn streaming_frame_schedules_stylesheet_without_host_babysitting() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<html><head><link rel="stylesheet" href="/app.css" media="(prefers-color-scheme: dark)"></head>"#);

        assert!(
            frame.doc.pending_stylesheets.is_some(),
            "stylesheet discovery should wire directly into document pending CSS"
        );
        assert!(
            frame
                .scheduled_stylesheets
                .iter()
                .any(|key| key.contains("https://example.test/app.css"))
        );
        assert!(
            frame
                .doc
                .linked_stylesheets
                .iter()
                .any(|(href, media)| href == "https://example.test/app.css"
                    && media == "(prefers-color-scheme: dark)"),
            "streaming stylesheet links should be visible through document resource bookkeeping"
        );
    }

    #[test]
    fn streaming_frame_finish_releases_pending_stylesheet_channel() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        let _tx = frame.ensure_stylesheet_sender();
        assert!(frame.doc.pending_stylesheets.is_some());

        frame.finish_loading();
        assert!(
            frame.stylesheet_tx.is_some(),
            "an outstanding worker reference must keep the existing result channel reusable"
        );
        drop(_tx);
        assert!(!frame.poll_streamed_stylesheets());
        assert!(frame.stylesheet_tx.is_none());
        assert!(
            frame.doc.pending_stylesheets.is_none(),
            "once the sender is gone and the queue is drained, idle must not see CSS as pending"
        );
    }

    #[test]
    fn retiring_owned_stylesheet_sender_preserves_replaced_external_receiver() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        let owned = frame.ensure_stylesheet_sender();
        frame.finish_loading();
        drop(owned);
        let (external, receiver) = std::sync::mpsc::channel();
        frame.doc.pending_stylesheets = Some(receiver);
        assert!(!frame.poll_streamed_stylesheets());
        assert!(frame.stylesheet_tx.is_none());
        assert!(frame.doc.pending_stylesheets.is_some());
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author(".external{color:red}");
        external.send((0, String::new(), sheet, String::new()).into()).unwrap();
        assert!(frame.poll_streamed_stylesheets());
        assert!(frame.doc.stylesheet.rules.iter().any(|rule| rule.original_selector == ".external"));
        drop(external);
        frame.poll_streamed_stylesheets();
        assert!(frame.doc.pending_stylesheets.is_none());
    }

    #[test]
    fn frame_scroll_steps_coalesce_offsets_without_layout() {
        use crate::dom::api::{ScrollBehavior, ScrollToOptions};
        let mut frame = EngineFrame::empty(400.0, 300.0);
        frame.load_html("<div id=box style='overflow:auto;width:100px;height:60px'><div style='height:300px'></div></div>");
        frame.update_frame();
        let id = frame.doc.get_element_by_id("box").unwrap();
        let count = std::sync::Arc::new(std::sync::Mutex::new(0));
        let seen = count.clone();
        frame.doc.add_event_listener(
            id,
            "scroll",
            Box::new(move |_, doc| {
                assert_eq!(doc.element_scroll_top(id), 30.0);
                *seen.lock().unwrap() += 1;
            }),
            crate::dom::events::ListenerOptions::default(),
        );
        let generation = frame.doc.layout_generation;
        for top in [10.0, 20.0, 30.0] {
            frame.doc.element_scroll_to_with_options(
                id,
                ScrollToOptions {
                    top: Some(top),
                    behavior: ScrollBehavior::Instant,
                    ..Default::default()
                },
            );
        }
        assert_eq!(*count.lock().unwrap(), 0);
        assert!(frame.needs_immediate_update());
        frame.update_frame();
        assert_eq!(*count.lock().unwrap(), 1);
        assert_eq!(frame.doc.layout_generation, generation);
        assert!(!frame.doc.has_pending_scroll_events());
    }

    #[test]
    fn wheel_snap_settlement_uses_paint_only_browser_frames() {
        let mut frame = EngineFrame::empty(400.0, 300.0);
        frame.load_html("<style>body{margin:0}#pane{width:200px;height:100px;overflow-x:auto;overflow-y:hidden;scroll-snap-type:x mandatory}#row{display:flex;width:max-content}.card{width:100px;margin-right:700px;height:80px;flex-shrink:0;scroll-snap-align:start}</style><div id=pane><div id=row><div class=card></div><div class=card></div></div></div>");
        frame.update_frame();
        let pane = frame.doc.get_element_by_id("pane").unwrap();
        let generation = frame.doc.layout_generation;
        assert!(frame.doc.process_wheel_event_xy((50.0, 50.0), -30.0, 0.0));
        assert_eq!(frame.doc.element_scroll_left(pane), 30.0);
        assert!(frame.has_animations());
        frame.doc.smooth_scrolls[0].start_time -= std::time::Duration::from_secs(1);
        frame.update_frame();
        frame.doc.smooth_scrolls[0].start_time -= std::time::Duration::from_millis(90);
        let update = frame.update_frame_detailed();
        assert!(update.scroll.element_changed);
        assert!(update.paint_only_display_list_rebuild);
        assert!(frame.doc.element_scroll_left(pane) > 30.0);
        assert_eq!(frame.doc.layout_generation, generation);
    }

    #[test]
    fn paint_only_frame_samples_smooth_scroll_without_geometry() {
        let mut frame = EngineFrame::empty(400.0, 300.0);
        frame.load_html("<div id=box style='overflow:auto;width:100px;height:60px;scroll-behavior:smooth'><div style='height:300px'></div></div>");
        frame.update_frame();
        let id = frame.doc.get_element_by_id("box").unwrap();
        let generation = frame.doc.layout_generation;
        frame.doc.element_scroll_to(id, 0.0, 100.0);
        frame.doc.smooth_scrolls[0].start_time -= std::time::Duration::from_millis(125);
        let update = frame.update_frame_detailed();
        let offset = frame.doc.element_scroll_top(id);
        assert!(offset > 40.0 && offset < 100.0, "sampled offset={offset}");
        assert!(update.paint_only_display_list_rebuild);
        assert_eq!(frame.doc.layout_generation, generation);
        assert!(frame.has_animations());
    }

    #[test]
    fn update_frame_coalesces_bounded_ready_streamed_stylesheets() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(b"<p id=target class=stream-batch-63>CSS batches</p>");
        frame.finish_loading();
        frame.update_frame();
        let generation = frame.doc.layout_generation;
        let (tx, rx) = std::sync::mpsc::channel();
        for i in 0..64 {
            let mut sheet = crate::css::Stylesheet::default();
            sheet.parse_and_add_author(&format!(".stream-batch-{i} {{ color: red }}"));
            tx.send(
                (
                    i,
                    format!("https://example.test/{i}.css"),
                    sheet,
                    String::new(),
                )
                    .into(),
            )
            .unwrap();
        }
        frame.doc.pending_stylesheets = Some(rx);
        frame.last_resource_relayout = Some(std::time::Instant::now() + std::time::Duration::from_secs(10));
        let mut previous = 0;
        for _ in 0..64 {
            frame.update_frame();
            let consumed = frame.doc.stylesheet.rules.iter()
                .filter(|rule| rule.original_selector.starts_with(".stream-batch-")).count();
            assert!(consumed > previous && consumed - previous <= STYLESHEET_UPDATES_PER_FRAME);
            assert_eq!(frame.doc.layout_generation, generation);
            previous = consumed;
            if consumed == 64 { break; }
        }
        assert_eq!(previous, 64, "bounded polling must not lose queued fragments");
        frame.last_resource_relayout = Some(std::time::Instant::now() - std::time::Duration::from_millis(32));
        assert!(frame.update_frame());
        assert_eq!(frame.doc.layout_generation, generation + 1);
        let target = frame.doc.get_node(frame.doc.get_element_by_id("target").unwrap()).unwrap();
        assert_eq!(target.style.text.color, Color::rgb(255, 0, 0));
        assert!(
            frame.doc.pending_stylesheets.is_some(),
            "the live receiver remains attached while its sender is open"
        );
        assert!(
            !frame
                .doc
                .poll_pending_stylesheets_budgeted(usize::MAX, std::time::Duration::ZERO)
        );
    }

    #[test]
    fn streamed_late_stylesheet_recascades_existing_dom() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html><body><div id="ticker" class="matin-breaking-news ">ticker</div></body></html>"#,
        );
        frame.finish_loading();
        assert!(frame.update_frame());
        fn by_id_attr<'a>(
            node: &'a crate::types::WebCore,
            id: &str,
        ) -> Option<&'a crate::types::WebCore> {
            if node.attributes.get("id").is_some_and(|value| value == id) {
                return Some(node);
            }
            node.children.iter().find_map(|child| by_id_attr(child, id))
        }
        let ticker = by_id_attr(&frame.doc.root, "ticker").expect("ticker node before stylesheet");
        assert_eq!(
            ticker.style.background.background_color,
            crate::types::Color::TRANSPARENT
        );

        let (tx, rx) = std::sync::mpsc::channel();
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author(
            ".matin-breaking-news { margin-top: 20px; background-color: #c0000f }",
        );
        tx.send(
            (
                0,
                "https://example.test/site.css".to_string(),
                sheet,
                String::new(),
            )
                .into(),
        )
        .unwrap();
        drop(tx);
        frame.doc.pending_stylesheets = Some(rx);
        frame
            .doc
            .document_stylesheets
            .push(crate::types::DocumentStylesheet::Linked {
                href: "https://example.test/site.css".to_string(),
                media: String::new(),
            });
        frame.doc.preserve_stylesheet_document_order = true;

        assert!(frame.update_frame());
        let ticker = by_id_attr(&frame.doc.root, "ticker").expect("ticker node after stylesheet");
        assert_eq!(
            ticker.style.background.background_color,
            crate::types::Color {
                r: 0xc0,
                g: 0,
                b: 0x0f,
                a: 255,
            }
        );
        assert_eq!(ticker.style.spacing.margin_top, crate::types::CssLength::Px(20.0));
    }

    #[test]
    fn native_paint_snapshot_anonymous_boxes_require_exact_structure_and_ink() {
        let mut doc = crate::parse_html("<div id=a></div><div id=b></div><div id=c></div>");
        let mut a = doc.get_node(doc.get_element_by_id("a").unwrap()).unwrap().clone();
        let mut b = doc.get_node(doc.get_element_by_id("b").unwrap()).unwrap().clone();
        let mut c = doc.get_node(doc.get_element_by_id("c").unwrap()).unwrap().clone();
        std::sync::Arc::make_mut(&mut a.style).box_.display = crate::types::Display::Inline;
        std::sync::Arc::make_mut(&mut b.style).box_.display = crate::types::Display::Inline;
        std::sync::Arc::make_mut(&mut c.style).box_.display = crate::types::Display::Block;
        std::sync::Arc::make_mut(&mut doc.root.style).box_.display = crate::types::Display::Block;
        doc.root.children = vec![a, b, c];
        crate::layout::block::wrap_mixed_children_in_anonymous_blocks(&mut doc.root);
        assert_eq!(doc.root.children[0].tag, "anonymous-block");
        assert_eq!(doc.root.children[0].node_id, 0);
        assert_eq!(doc.root.children[0].children.len(), 2);
        let snapshot = NativeStatePaintSnapshot::capture(&doc.root).unwrap();
        assert!(snapshot.control_changes(&doc).unwrap().is_empty(),
            "an unchanged anonymous box must participate in the proof");
        for mutation in 0..6 {
            let mut changed = doc.clone();
            let snapshot = NativeStatePaintSnapshot::capture(&changed.root).unwrap();
            let anonymous = &mut changed.root.children[0];
            match mutation {
                0 => anonymous.layout.border_rect.x += 1.0,
                1 => anonymous.layout.content_rect.y += 1.0,
                2 => anonymous.text.push('x'),
                3 => std::sync::Arc::make_mut(&mut anonymous.style).text.color = crate::Color::rgb(255, 0, 0),
                4 => anonymous.children.swap(0, 1),
                _ => anonymous.tag = "anonymous-table".into(),
            }
            assert!(snapshot.control_changes(&changed).is_none(),
                "anonymous mutation {mutation} must retain canonical recording");
        }
    }

    #[test]
    fn native_placeholder_stale_rule_metadata_normalizes_before_key_capture() {
        for independent_write in [false, true] {
            let html = "<style>body{margin:0}input{width:180px;height:28px;outline:none;color:black}input:placeholder-shown{color:red}</style><input id=edit placeholder=Prompt><div id=peer></div>";
            let mut frame = EngineFrame::new(crate::parse_html(html), 640.0, 240.0);
            frame.update_frame();
            let id = frame.doc.get_element_by_id("edit").unwrap();
            frame.doc.focused_box = id;
            let mut has_anonymous = false;
            Document::walk_all(&frame.doc.root, &mut |node| {
                has_anonymous |= node.node_id == 0 && node.tag == "anonymous-block";
            });
            assert!(has_anonymous, "mixed inline/block fixture must cover anonymous placement");
            let before = frame.doc.get_node(id).unwrap().layout.border_rect;
            assert!(frame.doc.stylesheet.has_value_state_rules);
            // The authored source is unchanged; only derived index metadata is stale.
            frame.doc.stylesheet.has_value_state_rules = false;
            if independent_write {
                let peer = frame.doc.get_element_by_id("peer").unwrap();
                frame.doc.set_attribute(peer, "title", "independent mutation");
            }
            assert!(frame.doc.process_key_event(crate::dom::HtmlEventType::KeyDown,
                67, Some('c'), false, false, false, false));
            assert!(frame.doc.stylesheet.has_value_state_rules);
            assert_eq!(frame.doc.style_dirty, independent_write);
            let mut reference = EngineFrame::new(frame.doc.clone(), 640.0, 240.0);
            reference.doc.style_dirty = true;
            reference.update_frame();
            let update = frame.update_frame_detailed();
            if independent_write {
                assert!(update.rebuild_display_list);
                assert!(update.native_control_state_paints.is_none());
            } else {
                assert_eq!(frame.engine.layout_call_count(), 0);
                assert!(!update.rebuild_display_list);
                let changes = update.native_control_state_paints.unwrap();
                assert_eq!(changes.len(), 1);
                assert_eq!(changes[0].node_id, id);
            }
            let actual = frame.doc.get_node(id).unwrap();
            let expected = reference.doc.get_node(id).unwrap();
            assert_eq!(actual.style.text.color, crate::Color::rgb(0, 0, 0));
            assert_eq!(actual.style.as_ref(), expected.style.as_ref());
            assert_eq!(actual.layout.border_rect, before);
            assert_eq!(actual.layout.border_rect, expected.layout.border_rect);
            assert_eq!(actual.layout.content_rect, expected.layout.content_rect);
        }
    }

    #[test]
    fn native_placeholder_targeted_keys_preserve_local_color_delta_and_geometry() {
        for tag in ["input", "textarea"] {
            let control = if tag == "input" { "<input id=edit placeholder=Prompt>" }
                else { "<textarea id=edit placeholder=Prompt></textarea>" };
            let html = format!("<style>body{{margin:0}}input,textarea{{width:180px;height:28px;outline:none;color:black}}:placeholder-shown{{color:red}}#peer{{width:30px;height:30px;background:blue}}</style>{control}<div id=peer></div>");
            let mut frame = EngineFrame::new(crate::parse_html(&html), 640.0, 240.0);
            frame.update_frame();
            let id = frame.doc.get_element_by_id("edit").unwrap();
            let peer = frame.doc.get_element_by_id("peer").unwrap();
            frame.doc.focused_box = id;
            let border = frame.doc.get_node(id).unwrap().layout.border_rect;
            let content = frame.doc.get_node(id).unwrap().layout.content_rect;
            let peer_style = frame.doc.get_node(peer).unwrap().style.clone();
            let peer_rect = frame.doc.get_node(peer).unwrap().layout.border_rect;
            for (key, ch, color) in [(67, Some('c'), crate::Color::rgb(0, 0, 0)),
                (8, None, crate::Color::rgb(255, 0, 0))] {
                assert!(frame.doc.process_key_event(crate::dom::HtmlEventType::KeyDown,
                    key, ch, false, false, false, false));
                assert!(!frame.doc.style_dirty, "targeted provenance {tag} key={key}");
                assert!(frame.doc.native_state_dirty, "{tag} key={key}");
                let mut reference = EngineFrame::new(frame.doc.clone(), 640.0, 240.0);
                reference.doc.style_dirty = true;
                reference.update_frame();
                let update = frame.update_frame_detailed();
                assert_eq!(frame.engine.layout_call_count(), 0, "{tag} key={key}");
                assert!(!update.rebuild_display_list, "{tag} key={key}");
                let changes = update.native_control_state_paints.unwrap();
                assert_eq!(changes.len(), 1, "{tag} key={key}");
                assert_eq!(changes[0].node_id, id);
                let actual = frame.doc.get_node(id).unwrap();
                let expected = reference.doc.get_node(id).unwrap();
                assert_eq!(actual.style.text.color, color, "{tag} key={key}");
                assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{tag} key={key}");
                assert_eq!(actual.layout.border_rect, expected.layout.border_rect);
                assert_eq!(actual.layout.content_rect, expected.layout.content_rect);
                assert_eq!(actual.layout.border_rect, border);
                assert_eq!(actual.layout.content_rect, content);
                assert!(std::sync::Arc::ptr_eq(&frame.doc.get_node(peer).unwrap().style, &peer_style));
                assert_eq!(frame.doc.get_node(peer).unwrap().layout.border_rect, peer_rect);
            }
        }
    }

    #[test]
    fn native_placeholder_keys_with_image_or_svg_write_keep_canonical_record() {
        for mutate_first in [false, true] {
            for (target_name, attribute, value) in [
                ("picture", "src", "data:,new"), ("shape", "fill", "blue"),
            ] {
                let html = "<style>body{margin:0}input{width:180px;height:28px;outline:none;color:black}input:placeholder-shown{color:red}img,svg{width:20px;height:20px}</style><input id=edit placeholder=Prompt><img id=picture src='data:,old' width=20 height=20><svg width=20 height=20><rect id=shape width=20 height=20 fill=red /></svg>";
                let mut frame = EngineFrame::new(crate::parse_html(html), 640.0, 240.0);
                frame.update_frame();
                let id = frame.doc.get_element_by_id("edit").unwrap();
                let target = frame.doc.get_element_by_id(target_name).unwrap();
                frame.doc.focused_box = id;
                if mutate_first { frame.doc.set_attribute(target, attribute, value); }
                assert!(frame.doc.process_key_event(crate::dom::HtmlEventType::KeyDown,
                    67, Some('c'), false, false, false, false));
                if !mutate_first {
                    assert!(!frame.doc.style_dirty && frame.doc.native_state_dirty);
                    frame.doc.set_attribute(target, attribute, value);
                }
                assert!(frame.doc.style_dirty);
                let mut reference = EngineFrame::new(frame.doc.clone(), 640.0, 240.0);
                reference.update_frame();
                let update = frame.update_frame_detailed();
                assert!(update.rebuild_display_list, "{target_name} mutate_first={mutate_first}");
                assert!(update.native_control_state_paints.is_none());
                assert_eq!(frame.doc.get_attribute(target, attribute).as_deref(), Some(value));
                let actual = frame.doc.get_node(id).unwrap();
                let expected = reference.doc.get_node(id).unwrap();
                assert_eq!(actual.style.text.color, crate::Color::rgb(0, 0, 0));
                assert_eq!(actual.style.as_ref(), expected.style.as_ref());
                assert_eq!(actual.layout.border_rect, expected.layout.border_rect);
                assert_eq!(actual.layout.content_rect, expected.layout.content_rect);
            }
        }
    }

    #[test]
    fn native_global_style_color_transition_preserves_canonical_record() {
        let html = "<style>body{margin:0}input{width:180px;height:28px;outline:none}input:placeholder-shown{color:red}</style><input id=edit placeholder=Prompt>";
        let mut frame = EngineFrame::new(crate::parse_html(html), 640.0, 240.0);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("edit").unwrap();
        let before = frame.doc.get_node(id).unwrap().layout.border_rect;
        // Isolate the paint-only state transition without IDL's layout dirtiness.
        frame.doc.find_webcore_mut(id).unwrap().value_state = Some("c".into());
        // Exercise the global-dirty route, not the targeted native-state route.
        frame.doc.style_dirty = true;
        frame.doc.native_state_dirty = false;
        let mut reference = EngineFrame::new(frame.doc.clone(), 640.0, 240.0);
        reference.update_frame();
        let update = frame.update_frame_detailed();
        // Global dirtiness deliberately takes canonical geometry (root/body/input),
        // unlike the targeted placeholder test's strict zero-call path.
        assert_eq!(reference.engine.layout_call_count(), 3);
        assert_eq!(frame.engine.layout_call_count(), reference.engine.layout_call_count());
        assert!(update.rebuild_display_list);
        assert!(update.native_control_state_paints.is_none());
        let actual = frame.doc.get_node(id).unwrap();
        let expected = reference.doc.get_node(id).unwrap();
        assert_eq!(actual.layout.border_rect, before);
        assert_eq!(actual.layout.border_rect, expected.layout.border_rect);
        assert_eq!(actual.style.as_ref(), expected.style.as_ref());
        assert_eq!(actual.style.text.color, crate::Color::rgb(0, 0, 0));
    }

    #[test]
    fn native_global_style_interleaved_image_and_svg_mutations_keep_full_record() {
        for (tag, attribute, value) in [
            ("img", "src", "data:,new"), ("rect", "fill", "blue"),
        ] {
            let html = "<style>body{margin:0}input{width:180px;height:28px;outline:none}input:focus{background:red}img,svg{width:20px;height:20px}</style><input id=edit value=a><img id=picture src='data:,old' width=20 height=20><svg width=20 height=20><rect id=shape width=20 height=20 fill=red /></svg>";
            let mut frame = EngineFrame::new(crate::parse_html(html), 640.0, 240.0);
            frame.update_frame();
            let id = frame.doc.get_element_by_id("edit").unwrap();
            assert!(frame.doc.set_focus_target(id, false));
            assert!(frame.doc.native_state_dirty);
            let target = frame.doc.get_element_by_id(if tag == "img" { "picture" } else { "shape" }).unwrap();
            frame.doc.set_attribute(target, attribute, value);
            assert!(frame.doc.style_dirty, "{tag} mutation must own independent invalidation");
            let update = frame.update_frame_detailed();
            assert!(update.rebuild_display_list, "native delta must not consume {tag} invalidation");
            assert!(update.native_control_state_paints.is_none(), "{tag}");
            assert_eq!(frame.doc.get_attribute(target, attribute).as_deref(), Some(value));
            assert_eq!(frame.doc.get_node(id).unwrap().style.background.background_color,
                crate::Color::rgb(255, 0, 0));
        }
    }

    #[test]
    fn native_global_style_transition_rejects_nonlocal_ink_and_geometry() {
        for rule in ["input:placeholder-shown+div{background:red}",
            "input:placeholder-shown{width:90px}"] {
            let html = format!("<style>body{{margin:0}}input{{width:180px;height:28px}}div{{width:30px;height:30px}}{rule}</style><input id=edit placeholder=Prompt><div id=peer></div>");
            let mut frame = EngineFrame::new(crate::parse_html(&html), 640.0, 240.0);
            frame.update_frame();
            let id = frame.doc.get_element_by_id("edit").unwrap();
            frame.doc.set_value(id, "c");
            frame.doc.style_dirty = true;
            frame.doc.native_state_dirty = false;
            let mut reference = EngineFrame::new(frame.doc.clone(), 640.0, 240.0);
            reference.update_frame();
            let update = frame.update_frame_detailed();
            assert!(update.rebuild_display_list, "{rule}");
            assert!(update.native_control_state_paints.is_none(), "{rule}");
            for name in ["edit", "peer"] {
                let actual = frame.doc.get_node(frame.doc.get_element_by_id(name).unwrap()).unwrap();
                let expected = reference.doc.get_node(reference.doc.get_element_by_id(name).unwrap()).unwrap();
                assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{rule} {name}");
                assert_eq!(actual.layout.border_rect, expected.layout.border_rect, "{rule} {name}");
            }
        }
    }

    #[test]
    fn visible_input_priority_runs_required_control_style_and_geometry() {
        for declaration in ["background:red", "width:140px;background:red"] {
            let html = format!("<style>body{{margin:0}}input{{width:80px;height:24px;outline:none}}input:focus{{{declaration}}}</style><input id=edit value=a>");
            let mut frame = EngineFrame::new(crate::parse_html(&html), 320.0, 240.0);
            frame.update_frame();
            let id = frame.doc.get_element_by_id("edit").unwrap();
            let before = frame.doc.get_node(id).unwrap().layout.border_rect;
            assert!(frame.doc.set_focus_target(id, false));
            let mut reference = EngineFrame::new(frame.doc.clone(), 320.0, 240.0);
            reference.update_frame();
            let update = frame.update_frame_detailed_with_visible_input_priority();
            assert!(update.changed);
            assert!(!frame.doc.native_state_dirty && !frame.doc.style_dirty);
            let actual = frame.doc.get_node(id).unwrap();
            let expected = reference.doc.get_node(id).unwrap();
            assert_eq!(actual.style.as_ref(), expected.style.as_ref(), "{declaration}");
            assert_eq!(actual.layout.border_rect, expected.layout.border_rect, "{declaration}");
            if declaration.starts_with("width") {
                assert!(actual.layout.border_rect.w > before.w);
            } else {
                assert_eq!(actual.layout.border_rect, before);
                assert_eq!(frame.engine.layout_call_count(), 0);
                assert!(update.native_control_state_paints.is_some());
            }
        }
    }

    #[test]
    fn visible_input_priority_defers_resource_queue_without_losing_delivery() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(b"<!doctype html><body><p>Ready</p>");
        frame.update_frame();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("p{color:red}");
        tx.send((0, "https://example.test/late.css".to_string(), sheet, String::new()).into()).unwrap();
        drop(tx);
        frame.doc.pending_stylesheets = Some(rx);
        let generation = frame.doc.layout_generation;
        frame.update_frame_detailed_with_visible_input_priority();
        assert!(frame.doc.pending_stylesheets.is_some());
        assert!(!frame.doc.loaded_stylesheet_slots.contains_key(&0));
        assert_eq!(frame.doc.layout_generation, generation);
        frame.update_frame_detailed();
        assert!(frame.doc.loaded_stylesheet_slots.contains_key(&0));
    }

    #[test]
    fn scroll_priority_frame_defers_streamed_resource_polling() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(b"<!doctype html><body><p>Ready</p>");
        frame.update_frame();

        let (tx, rx) = std::sync::mpsc::channel();
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author("p{color:red}");
        tx.send(
            (
                0,
                "https://example.test/late.css".to_string(),
                sheet,
                String::new(),
            )
                .into(),
        )
        .unwrap();
        frame.doc.pending_stylesheets = Some(rx);

        let update = frame.update_frame_detailed_with_scroll_priority(true);
        assert!(
            !update.changed,
            "scroll-priority frames should present scroll before draining queued resources"
        );
        assert!(
            frame.doc.pending_stylesheets.is_some(),
            "queued CSS should stay available for the next idle frame"
        );
    }

    #[test]
    fn scroll_priority_frame_defers_pending_style_and_layout() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(b"<!doctype html><body><p>Ready</p>");
        frame.update_frame();

        frame.mark_style_dirty();
        let generation = frame.doc.layout_generation;
        frame.update_frame_detailed_with_scroll_priority(true);
        assert_eq!(frame.doc.layout_generation, generation);
        assert!(frame.needs_style || frame.needs_layout);

        frame.update_frame_detailed_with_scroll_priority(false);
        assert!(frame.doc.layout_generation > generation);
        assert!(!frame.needs_style && !frame.needs_layout);
    }

    #[test]
    fn streaming_image_submitter_reserves_dimensions_before_decode() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<!doctype html><form><input id=send type=IMAGE width=80 height=24 src="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='2' height='1'%3E%3Crect width='2' height='1' fill='red'/%3E%3C/svg%3E">"#);
        let id = frame.doc.get_element_by_id("send").unwrap();
        let node = frame.doc.find_webcore(id).unwrap();
        let mut hinted_style = (*node.style).clone();
        crate::html::apply_replaced_dimension_hints(&mut hinted_style, node);
        assert_eq!(hinted_style.box_.width, CssLength::Px(80.0));
        assert_eq!(hinted_style.box_.height, CssLength::Px(24.0));
        assert!(node.resolved_src.starts_with("data:image/svg+xml,"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            frame.update_frame();
            let node = frame.doc.find_webcore(id).unwrap();
            if node.svg_document.is_some() || node.image_data.is_some() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "image submitter never received its decoded resource"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let node = frame.doc.find_webcore(id).unwrap();
        assert_eq!(node.layout.content_rect.w, 80.0);
        assert_eq!(node.layout.content_rect.h, 24.0);
    }

    #[test]
    fn streamed_css_background_images_are_scheduled_after_cascade() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html><head><style>.logo{background-image:url(/logo.png);width:16px;height:16px}</style></head><body><div class="logo"></div></body></html>"#,
        );
        frame.finish_loading();

        assert!(
            frame.update_frame(),
            "first frame should cascade streamed CSS"
        );
        assert!(
            frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("Background")
                    && key.contains("https://example.test/logo.png")),
            "streamed CSS-created background dependencies must enter the image loader"
        );
    }

    #[test]
    fn streamed_empty_image_source_becomes_terminal_before_eof_without_fetching() {
        let mut frame = EngineFrame::empty(320.0,240.0);
        frame.start_streaming("https://empty-image.test/page");
        frame.feed_html_chunk(b"<!doctype html><body><p><img id=missing src='' alt='Alternative text'>");
        let id = frame.doc.get_element_by_id("missing").unwrap();
        let image = frame.doc.find_webcore(id).unwrap();
        assert!(image.image_load_failed && image.resolved_src.is_empty());
        assert!(!image.native_image_needs_request());
        assert!(image.native_image_complete());
        assert!(frame.scheduled_images.is_empty());
        assert!(frame.doc.pending_images.is_none());
        frame.update_frame();
        assert!(frame.doc.find_webcore(id).unwrap().uses_html_image_alt_flow());
        let generation = frame.doc.layout_generation;
        frame.update_frame();
        assert_eq!(frame.doc.layout_generation,generation);
        assert!(frame.scheduled_images.is_empty());
    }

    #[test]
    fn streamed_finish_runs_full_parser_node_post_processing() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html><body><input type="submit"><img data-src="hero.png" width="80" height="40"></body></html>"#,
        );
        frame.finish_loading();

        let submit = frame.doc.query_selector("input").unwrap();
        let submit = frame.doc.get_node(submit).unwrap();
        assert_eq!(
            submit.children.first().map(|child| child.text.as_str()),
            Some("Submit"),
            "streamed controls should get the same parser normalization as full parse"
        );

        let img = frame.doc.query_selector("img").unwrap();
        let img = frame.doc.get_node(img).unwrap();
        assert_eq!(img.resolved_src, "https://example.test/hero.png");
        let mut hinted_style = (*img.style).clone();
        crate::html::apply_replaced_dimension_hints(&mut hinted_style, img);
        assert_eq!(hinted_style.box_.width, CssLength::Px(80.0));
        assert_eq!(hinted_style.box_.height, CssLength::Px(40.0));
    }

    #[test]
    fn streaming_frame_schedules_images_without_host_babysitting() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html><body><img src="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='2' height='2'/%3E"></body>"#,
        );
        frame.update_frame();

        assert!(
            frame.doc.pending_images.is_some(),
            "the browser frame should schedule discovered images after layout"
        );
        assert_eq!(frame.scheduled_images.len(), 1);
    }

    fn content_svg_url(width: u32, height: u32, color: &str) -> String {
        format!("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='{width}' height='{height}'%3E%3Crect width='{width}' height='{height}' fill='{color}'/%3E%3C/svg%3E").replace(' ', "%20")
    }

    fn wait_for_content_image(frame: &mut EngineFrame, id: u32, source: &str, size: (u32, u32)) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            frame.update_frame();
            let node = frame.doc.find_webcore(id).unwrap();
            let (selected, dimensions, has_pixels) = if let Some(image) = &node.content_image {
                (image.source.as_ref(), (image.image_width, image.image_height), image.has_pixels())
            } else { (node.resolved_src.as_str(), (node.image_width, node.image_height),
                node.image_data.is_some() || node.svg_document.is_some()) };
            if selected == source && dimensions == size && has_pixels
                && !frame.doc.has_dirty_layout()
            {
                return;
            }
            assert!(std::time::Instant::now() < deadline,
                "CSS content image never settled: expected={source:?}, resolved={:?}, content={:?}, size={:?}, raster={}, svg={}, dirty={}, node_dirty={}, pending={}, in_flight={}, scheduled={:?}, errors={:?}",
                selected, node.style.rare().content,
                dimensions, node.image_data.is_some(),
                node.svg_document.is_some(), frame.doc.has_dirty_layout(),
                node.layout.layout_dirty, frame.doc.pending_images.is_some(),
                frame.doc.images_in_flight.load(std::sync::atomic::Ordering::SeqCst),
                frame.scheduled_images, frame.doc.image_load_errors);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn streamed_inside_marker_image_uses_the_element_resource_lifecycle() {
        let source = content_svg_url(32, 16, "red");
        let mut frame = EngineFrame::empty(400.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(format!(r#"<style>body{{margin:0;font:16px/24px Arial}}li{{list-style:disc inside}}li::marker{{content:url("{source}")}}</style><ul><li id=item><span id=text>Item</span></li></ul>"#).as_bytes());
        frame.update_frame();
        let item_id = frame.doc.get_element_by_id("item").unwrap();
        let item = frame.doc.find_webcore(item_id).unwrap();
        let marker = item.children.iter().find(|node| node.tag == "::marker").unwrap();
        let marker_id = marker.node_id;
        let image_id = marker.children[0].node_id;
        assert!(frame.scheduled_images.iter().any(|key| key.contains(&source)));
        wait_for_content_image(&mut frame, image_id, &source, (32, 16));
        let image = frame.doc.find_webcore(image_id).unwrap();
        assert_eq!(image.layout.border_rect.w, 32.0);
        assert_eq!(image.layout.border_rect.h, 16.0);
        let image_right = image.layout.border_rect.right();
        let text = frame.doc.find_webcore(frame.doc.get_element_by_id("text").unwrap()).unwrap();
        assert!(text.layout.border_rect.x >= image_right);
        let list = crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 400.0, 240.0);
        assert!(!list.commands.iter().any(|command| matches!(command,
            crate::renderer::display_list::PaintCmd::ListMarker { .. })));
        frame.feed_html_chunk(b"<style>li::marker{color:blue}</style>");
        frame.update_frame();
        let item = frame.doc.find_webcore(item_id).unwrap();
        let marker = item.children.iter().find(|node| node.tag == "::marker").unwrap();
        assert_eq!(marker.node_id, marker_id);
        assert_eq!(marker.children[0].node_id, image_id);
        assert_eq!(marker.children[0].image_width, 32);
        assert!(marker.children[0].svg_document.is_some());
        let replacement = content_svg_url(64, 8, "blue");
        frame.feed_html_chunk(format!(r#"<style>li::marker{{content:url("{replacement}")}}</style>"#).as_bytes());
        frame.update_frame();
        let item = frame.doc.find_webcore(item_id).unwrap();
        let marker = item.children.iter().find(|node| node.tag == "::marker").unwrap();
        assert_eq!(marker.node_id, marker_id);
        let replacement_id = marker.children[0].node_id;
        assert_ne!(replacement_id, image_id);
        wait_for_content_image(&mut frame, replacement_id, &replacement, (64, 8));
    }

    #[test]
    fn rtl_inside_image_marker_preserves_ltr_carets_and_text_fragment_width() {
        let source = content_svg_url(32, 16, "red");
        let mut frame = EngineFrame::empty(400.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(format!(r#"<style>body{{margin:0;font:16px/24px Arial}}li{{direction:rtl;list-style:disc inside}}li::marker{{content:url("{source}")}}</style><ul><li id=item><span id=text>LTR words inside RTL</span></li></ul>"#).as_bytes());
        frame.update_frame();
        let item_id = frame.doc.get_element_by_id("item").unwrap();
        let image_id = frame.doc.find_webcore(item_id).unwrap().children.iter()
            .find(|node| node.tag == "::marker").unwrap().children[0].node_id;
        wait_for_content_image(&mut frame, image_id, &source, (32, 16));
        let item = frame.doc.find_webcore(item_id).unwrap();
        let line = &item.layout.line_cache[0];
        assert!(line.char_x.windows(2).all(|pair| pair[0] <= pair[1]), "LTR caret order: {:?}", line.char_x);
        let text = frame.doc.find_webcore(frame.doc.get_element_by_id("text").unwrap()).unwrap();
        assert!((text.layout.border_rect.w - (line.width - 32.0)).abs() < 0.1,
            "text fragment {:?}, line {:?}", text.layout.border_rect, line);
    }

    #[test]
    fn css_content_img_empty_replacement_keeps_css_box_and_restores_streamed_source() {
        let author = content_svg_url(64, 32, "red");
        let html = format!(r#"<style>body{{margin:0}}#icon{{content:url('');width:64px;height:32px}}</style><img id=icon src="{author}" alt="Author alternative">"#);
        let mut frame = EngineFrame::empty(160.0, 120.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(html.as_bytes());
        frame.finish_loading();
        frame.update_frame();
        let id = frame.doc.get_element_by_id("icon").unwrap();
        let node = frame.doc.find_webcore(id).unwrap();
        assert_eq!(node.resolved_src, author);
        assert_eq!(node.content_image.as_ref().unwrap().status, crate::types::ContentImageStatus::Failed);
        assert!(node.terminal_invalid_content_image());
        assert_eq!((node.layout.content_rect.w, node.layout.content_rect.h), (64.0, 32.0));
        assert_eq!(frame.doc.get_attribute(id, "src").as_deref(), Some(author.as_str()));
        let mut renderer = crate::Renderer::new();
        let mut pixels = tiny_skia::Pixmap::new(160, 120).unwrap();
        renderer.render(&mut frame.doc, &mut pixels, 1.0);
        let pixel = pixels.pixel(32, 16).unwrap();
        assert_eq!((pixel.red(), pixel.green(), pixel.blue()), (255, 255, 255));
        frame.set_style(id, "content", "none");
        wait_for_content_image(&mut frame, id, &author, (64, 32));
        renderer.invalidate_display_list();
        renderer.render(&mut frame.doc, &mut pixels, 1.0);
        let pixel = pixels.pixel(32, 16).unwrap();
        assert_eq!((pixel.red(), pixel.green(), pixel.blue()), (255, 0, 0));
    }

    #[test]
    fn css_content_img_loads_and_reselects_on_hover_without_mutating_src() {
        let red = content_svg_url(64, 64, "red");
        let blue = content_svg_url(64, 64, "blue");
        let html = format!(r#"<style>body{{margin:0}}#icon{{content:url("{red}")}}#icon:hover{{content:url("{blue}")}}</style><img id=icon alt='Ask a Question'>"#);
        let mut frame = EngineFrame::empty(160.0, 120.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(html.as_bytes());
        frame.finish_loading();
        let id = frame.doc.get_element_by_id("icon").unwrap();
        wait_for_content_image(&mut frame, id, &red, (64, 64));
        assert!(frame.scheduled_images.iter().any(|key| key.contains(&red)));
        assert!(frame.doc.get_attribute(id, "src").is_none());
        assert_eq!(frame.doc.find_webcore(id).unwrap().layout.content_rect.w, 64.0);
        assert_eq!(frame.doc.find_webcore(id).unwrap().layout.content_rect.h, 64.0);
        let mut renderer = crate::Renderer::new();
        let mut pixels = tiny_skia::Pixmap::new(160, 120).unwrap();
        renderer.render(&mut frame.doc, &mut pixels, 1.0);
        let pixel = pixels.pixel(32, 32).unwrap();
        assert_eq!((pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()), (255, 0, 0, 255));
        frame.mouse_move(4.0, 4.0);
        wait_for_content_image(&mut frame, id, &blue, (64, 64));
        renderer.invalidate_display_list();
        renderer.render(&mut frame.doc, &mut pixels, 1.0);
        let pixel = pixels.pixel(32, 32).unwrap();
        assert_eq!((pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()), (0, 0, 255, 255));
        frame.mouse_move(150.0, 110.0);
        wait_for_content_image(&mut frame, id, &red, (64, 64));
        frame.set_style(id, "content", "none");
        frame.update_frame();
        frame.update_frame();
        let node = frame.doc.find_webcore(id).unwrap();
        assert!(node.resolved_src.is_empty());
        assert!(node.image_data.is_none() && node.svg_document.is_none());
        assert_eq!((node.image_width, node.image_height), (0, 0));
        assert!(frame.doc.get_attribute(id, "src").is_none());
    }

    #[test]
    fn css_content_img_overrides_picture_and_restores_author_source_selection() {
        let replacement = content_svg_url(64, 64, "red");
        let picture = content_svg_url(48, 32, "blue");
        let fallback = content_svg_url(8, 8, "green");
        let html = format!(r#"<style>body{{margin:0}}img{{content:url("{replacement}")}}</style><picture><source srcset="{picture}"><img id=icon src="{fallback}" srcset="{fallback}"></picture>"#);
        let mut frame = EngineFrame::empty(160.0, 120.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(html.as_bytes());
        frame.finish_loading();
        let id = frame.doc.get_element_by_id("icon").unwrap();
        wait_for_content_image(&mut frame, id, &replacement, (64, 64));
        assert_eq!(frame.doc.find_webcore(id).unwrap().resolved_src, picture);
        assert_eq!(frame.doc.get_attribute(id, "src").as_deref(), Some(fallback.as_str()));
        frame.set_style(id, "content", "none");
        wait_for_content_image(&mut frame, id, &picture, (48, 32));
        assert_eq!(frame.doc.get_attribute(id, "src").as_deref(), Some(fallback.as_str()));
        frame.set_style(id, "content", &format!("url(\"{replacement}\")"));
        wait_for_content_image(&mut frame, id, &replacement, (64, 64));
        assert_eq!(frame.doc.get_attribute(id, "src").as_deref(), Some(fallback.as_str()));
    }

    #[test]
    fn streaming_frame_schedules_shadow_tree_mask_images() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html><body><x-menu><template shadowrootmode="open"><span style="display:block;width:10px;height:10px;mask-image:url(/icon.svg)"></span></template></x-menu></body></html>"#,
        );
        frame.finish_loading();

        assert!(
            frame.update_frame(),
            "first frame should cascade and discover shadow-tree resources"
        );
        assert!(
            frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("Mask") && key.contains("https://example.test/icon.svg")),
            "mask images inside declarative shadow trees must enter the image loader"
        );
    }

    #[test]
    fn css_svg_mask_reference_streamed_local_definition_does_not_schedule_image_fetch() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/page");
        frame.feed_html_chunk(br##"<html><body><div id="target" style="width:20px;height:10px;
            background:red;mask-image:url(#late)"></div>"##);
        frame.update_frame();
        assert!(!frame.scheduled_images.iter().any(|key| key.contains("Mask")));
        frame.feed_html_chunk(br#"<svg width="0" height="0"><defs><mask id="late" mask-type="alpha"
            maskContentUnits="objectBoundingBox"><rect width="1" height="1" fill="black"/>
            </mask></defs></svg></body></html>"#);
        frame.finish_loading();
        frame.update_frame();
        let (_, masks) = crate::svg::paint::document_svg_resources(&frame.doc.root);
        assert!(masks.contains_key("late"));
        assert!(!frame.scheduled_images.iter().any(|key| key.contains("Mask")));
    }

    #[test]
    fn streaming_frame_schedules_var_resolved_utility_mask_images() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html><head><style>
                .icon{display:block;width:10px;height:10px;mask-image:var(--icon-url)}
                .\[--icon-url\:url\(\'\/leo-icons\/search\.svg\'\)\]{--icon-url:url('/leo-icons/search.svg')}
            </style></head><body><span class="icon [--icon-url:url('/leo-icons/search.svg')]"></span></body></html>"#,
        );
        frame.finish_loading();

        assert!(
            frame.update_frame(),
            "first frame should cascade and discover var-resolved mask resources"
        );
        assert!(
            frame.scheduled_images.iter().any(|key| {
                key.contains("Mask") && key.contains("https://example.test/leo-icons/search.svg")
            }),
            "var-resolved CSS mask images must enter the image loader; got {:?}",
            frame.scheduled_images
        );
    }

    #[test]
    fn streaming_frame_preserves_declarative_shadow_style_scope() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html><body><mdn-search-button><template shadowroot="open" shadowrootmode="open"><style>.mdn-search-button{display:flex;width:80px;padding-left:12px;background:transparent}</style><button id="search" class="mdn-search-button">Search</button></template></mdn-search-button></body></html>"#,
        );
        frame.finish_loading();
        assert!(
            frame.update_frame(),
            "streamed shadow style should recascade"
        );

        let host = frame
            .doc
            .query_selector("mdn-search-button")
            .and_then(|id| frame.doc.get_node(id))
            .expect("host");
        let shadow = host.shadow_root.as_ref().expect("shadow root");
        assert_eq!(shadow.document_stylesheets.len(), 1);
        assert!(shadow.stylesheet.rules.len() > crate::css::ua_stylesheet().rules.len());

        fn composed_by_id<'a>(
            node: &'a crate::types::WebCore,
            id: &str,
        ) -> Option<&'a crate::types::WebCore> {
            if node.attributes.get("id").is_some_and(|value| value == id) {
                return Some(node);
            }
            if let Some(shadow) = node.shadow_root.as_ref() {
                if let Some(found) = shadow
                    .children
                    .iter()
                    .find_map(|child| composed_by_id(child, id))
                {
                    return Some(found);
                }
            }
            node.children
                .iter()
                .find_map(|child| composed_by_id(child, id))
        }
        let button = composed_by_id(&frame.doc.root, "search").expect("shadow button");
        assert_eq!(button.style.box_.display, crate::types::Display::Flex);
        assert_eq!(button.style.box_.width, crate::types::CssLength::Px(80.0));
        assert_eq!(button.style.spacing.padding_left, crate::types::CssLength::Px(12.0));
    }

    #[test]
    fn streaming_frame_schedules_generated_pseudo_mask_images_by_node_id() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html><head><style>.item{display:block;position:relative}.item::after{content:"";display:block;position:absolute;width:10px;height:10px;mask-image:url(/chevron.svg)}</style></head><body><span class="item">Menu</span></body></html>"#,
        );
        frame.finish_loading();

        assert!(
            frame.update_frame(),
            "first frame should cascade, build pseudo boxes, and discover their resources"
        );
        assert!(
            frame.scheduled_images.iter().any(|key| {
                key.contains("Mask")
                    && key.contains('#')
                    && key.contains("https://example.test/chevron.svg")
            }),
            "mask images on generated pseudo-elements must be scheduled by node id; got {:?}",
            frame.scheduled_images
        );
    }

    #[test]
    fn streaming_frame_schedules_quoted_svg_data_mask_with_charset() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html><head><style>.item::after{content:"";display:inline-block;width:12px;height:10px;mask-image:url("data:image/svg+xml;charset=utf-8,%3Csvg xmlns='http://www.w3.org/2000/svg' width='12' height='12'%3E%3Cpath stroke='%23000' d='M1 4l5 4 5-4'/%3E%3C/svg%3E")}</style></head><body><span class="item">Menu</span></body></html>"#,
        );
        frame.finish_loading();
        frame.update_frame();
        let parsed_mask = frame
            .doc
            .stylesheet
            .rules
            .iter()
            .find_map(|rule| rule.declarations.get("mask-image"));
        assert!(
            parsed_mask.is_some_and(|value| value.contains("data:image/svg+xml;charset=utf-8")),
            "mask-image was lost during stylesheet parsing: {:?}",
            parsed_mask
        );
        let mut direct_style = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut direct_style, "mask-image", parsed_mask.unwrap());
        assert!(
            direct_style
                .rare()
                .mask_image_url
                .contains("data:image/svg+xml;charset=utf-8"),
            "mask-image property application failed: {:?}",
            parsed_mask
        );
        fn find_after(node: &crate::types::WebCore) -> Option<&crate::types::WebCore> {
            if node.tag == "::after" {
                return Some(node);
            }
            node.children.iter().find_map(find_after)
        }
        let after = find_after(&frame.doc.root).expect("generated chevron");
        assert!(
            after
                .style
                .rare()
                .mask_image_url
                .contains("data:image/svg+xml;charset=utf-8"),
            "mask-image did not reach the generated box: {:?}",
            after.style.rare().mask_image_url
        );
        assert!(
            frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("data:image/svg+xml;charset=utf-8")),
            "quoted SVG data mask was not scheduled: {:?}",
            frame.scheduled_images
        );
    }

    #[test]
    fn streaming_append_keeps_clearfix_after_all_columns() {
        let mut frame = EngineFrame::empty(800.0, 600.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<html><head><style>#row{width:600px}#row::after{content:"";display:table;clear:both}.column{float:left;width:250px;height:100px}</style></head><body><div id="row"><div class="column">First</div>"#);
        frame.update_frame();
        frame.feed_html_chunk(
            br#"<div class="column">Second</div></div><div id="next">Next</div></body></html>"#,
        );
        frame.finish_loading();
        frame.update_frame();
        let row = crate::tests::harness::find_box(&frame.doc.root, &|n| {
            n.attributes.get("id").is_some_and(|s| s == "row")
        })
        .unwrap();
        assert_eq!(row.children.last().unwrap().tag, "::after");
        let columns: Vec<_> = row
            .children
            .iter()
            .filter(|n| n.attributes.get("class").is_some_and(|s| s == "column"))
            .collect();
        assert_eq!(columns.len(), 2);
        assert!((columns[0].layout.border_rect.y - columns[1].layout.border_rect.y).abs() < 0.1);
        assert!((row.layout.content_rect.h - 100.0).abs() < 0.1);
    }

    #[test]
    fn streaming_frame_preserves_loaded_generated_pseudo_mask_across_recascade() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html><head><style>.item{display:flex}.item::after{content:"";display:block;width:10px;height:10px;mask-image:url(data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='2' height='2'%3E%3Crect width='2' height='2' fill='black'/%3E%3C/svg%3E)}</style></head><body><span class="item">Menu</span></body></html>"#,
        );
        frame.finish_loading();

        assert!(
            frame.update_frame(),
            "first frame should build the pseudo mask"
        );
        fn find_after(node: &crate::types::WebCore) -> Option<&crate::types::WebCore> {
            if node.tag == "::after" {
                return Some(node);
            }
            if let Some(shadow) = node.shadow_root.as_ref() {
                if let Some(found) = shadow.children.iter().find_map(find_after) {
                    return Some(found);
                }
            }
            node.children.iter().find_map(find_after)
        }
        fn find_after_mut(node: &mut crate::types::WebCore) -> Option<&mut crate::types::WebCore> {
            if node.tag == "::after" {
                return Some(node);
            }
            if let Some(shadow) = node.shadow_root.as_mut() {
                if let Some(found) = shadow.children.iter_mut().find_map(find_after_mut) {
                    return Some(found);
                }
            }
            node.children.iter_mut().find_map(find_after_mut)
        }
        {
            let loaded = find_after_mut(&mut frame.doc.root).expect("generated ::after");
            std::sync::Arc::make_mut(loaded.mask_images.get_or_insert_with(Default::default)).set(
                0,
                crate::types::DecodedMaskImage {
                    data: std::sync::Arc::new(vec![255; 16]),
                    width: 2,
                    height: 2,
                    resolution: 1.0,
                },
            );
        }
        let loaded = find_after(&frame.doc.root).expect("generated ::after");
        assert!(
            loaded.mask_images.as_ref().unwrap().first.is_some(),
            "test setup should attach pseudo mask pixels"
        );
        assert_eq!(
            loaded
                .mask_images
                .as_ref()
                .unwrap()
                .first
                .as_ref()
                .unwrap()
                .width,
            2
        );
        assert_eq!(
            loaded
                .mask_images
                .as_ref()
                .unwrap()
                .first
                .as_ref()
                .unwrap()
                .height,
            2
        );

        frame.mark_style_dirty();
        assert!(frame.update_frame(), "forced recascade should run");
        let recascaded = find_after(&frame.doc.root).expect("generated ::after after recascade");
        assert!(
            recascaded.mask_images.as_ref().unwrap().first.is_some(),
            "pseudo rebuild must preserve loaded mask pixels"
        );
        assert_eq!(
            recascaded
                .mask_images
                .as_ref()
                .unwrap()
                .first
                .as_ref()
                .unwrap()
                .width,
            2
        );
        assert_eq!(
            recascaded
                .mask_images
                .as_ref()
                .unwrap()
                .first
                .as_ref()
                .unwrap()
                .height,
            2
        );
    }

    #[test]
    fn cached_image_completion_bypasses_workers_and_uses_normal_installation() {
        let url = "memory:frame-ready-image-completion";
        let pixels = std::sync::Arc::new(vec![255, 0, 0, 255]);
        let loader_pixels = pixels.clone();
        let loader = move |_: &str| -> Result<crate::html::DecodedImage, String> {
            Ok(crate::html::DecodedImage::Raster(loader_pixels.clone(), 1, 1))
        };
        assert!(crate::cached_decoded_image_result(url, Some(&loader)).is_ok());
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.doc = crate::html::parse_html(&format!("<img id=ready src='{url}'>"));
        let id = frame.doc.get_element_by_id("ready").unwrap();
        for _ in 0..2 {
            frame.schedule_streamed_image(
                id, Vec::new(), crate::types::PendingImageTarget::Element, url.into(),
            );
        }
        assert_eq!(frame.doc.images_in_flight.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(frame.scheduled_images.len(), 1);
        let rx = frame.doc.pending_images.as_ref().unwrap();
        let result = rx.try_recv().expect("ready cache completion must be available immediately");
        assert!(matches!(&result, crate::types::PendingImageResult::Loaded {
            node_id, url: source, decoded: crate::html::DecodedImage::Raster(data, 1, 1), ..
        } if *node_id == id && source == url && std::sync::Arc::ptr_eq(data, &pixels)));
        assert!(matches!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        frame.image_tx.as_ref().unwrap().try_send(result).unwrap();
        let poll = frame.doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO);
        assert!(poll.loaded_any && poll.needs_relayout);
        let image = frame.doc.find_webcore(id).unwrap();
        assert_eq!((image.image_width, image.image_height), (1, 1));
        assert!(std::sync::Arc::ptr_eq(image.image_data.as_ref().unwrap(), &pixels));
    }

    fn inline_primary_fallback_frame(primary: &str, fallback: &str) -> (EngineFrame, u32) {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.doc = crate::html::parse_html(&format!("<img id=photo src='{fallback}' srcset='{primary} 1x' width=20 height=20>"));
        let id = frame.doc.get_element_by_id("photo").unwrap();
        let node = frame.doc.find_webcore_mut(id).unwrap();
        node.begin_native_image_request(primary);
        node.resolved_src = primary.into();
        // The selected request is held; fallback admission must not start it.
        frame.scheduled_images.insert(format!("Element:#{id}:{primary}"));
        (frame, id)
    }

    fn cache_inline_fallback_pixels(url: &str, color: [u8; 4]) -> std::sync::Arc<Vec<u8>> {
        let pixels = std::sync::Arc::new(color.to_vec());
        let ready = pixels.clone();
        let loader = move |_: &str| Ok(crate::html::DecodedImage::Raster(ready.clone(), 1, 1));
        assert!(crate::cached_decoded_image_result(url, Some(&loader)).is_ok());
        pixels
    }

    #[test]
    fn inline_primary_fallback_unready_is_not_scheduled_pending_partial_or_complete() {
        let primary = "data:image/png;base64,aW5saW5lLWFkbWlzc2lvbg==";
        let fallback = "memory:inline-fallback-unready-no-fetch";
        let (mut frame, id) = inline_primary_fallback_frame(primary, fallback);
        for phase in 0..3 {
            let node = frame.doc.find_webcore_mut(id).unwrap();
            if phase == 1 { node.stage_native_image_dimensions(primary, 1, 1); }
            if phase == 2 {
                crate::images::set_decoded_image_on_node(node,
                    crate::html::DecodedImage::Raster(std::sync::Arc::new(vec![255; 4]), 1, 1));
            }
            for _ in 0..3 {
                frame.schedule_streamed_image(id, vec![], crate::types::PendingImageTarget::ElementFallback, fallback.into());
                frame.schedule_unscheduled_document_images();
            }
            assert!(!frame.scheduled_images.contains(&format!("ElementFallback:#{id}:{fallback}")), "phase={phase}");
            assert_eq!(frame.doc.images_in_flight.load(std::sync::atomic::Ordering::SeqCst), 0);
            assert!(frame.doc.pending_images.is_none());
        }
    }

    #[test]
    fn inline_primary_fallback_streamed_insertion_suppresses_external_request() {
        let primary = "data:image/png;base64,aW5saW5lLXN0cmVhbWVk";
        cache_inline_fallback_pixels(primary, [1, 2, 3, 255]);
        let fallback = "memory:inline-fallback-streamed-unready";
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("about:inline-fallback");
        frame.feed_html_chunk(format!("<picture><source srcset='{primary} 1x'><img id=photo src='{fallback}' width=20 height=20></picture>").as_bytes());
        let id = frame.doc.get_element_by_id("photo").unwrap();
        assert_eq!(frame.doc.find_webcore(id).unwrap().resolved_src, primary);
        assert!(frame.scheduled_images.contains(&format!("Element:#{id}:{primary}")));
        assert!(!frame.scheduled_images.contains(&format!("ElementFallback:#{id}:{fallback}")));
        frame.schedule_unscheduled_document_images();
        assert_eq!(frame.scheduled_images.len(), 1);
        assert!(!frame.html_stream_complete);
        assert_eq!(frame.doc.images_in_flight.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn inline_primary_fallback_cached_pixels_display_then_primary_replaces_them() {
        use crate::types::{PendingImageResult, PendingImageTarget};
        let primary = "data:image/png;base64,aW5saW5lLXJlcGxhY2VtZW50";
        let fallback = "memory:inline-fallback-ready-replaced";
        let pixels = cache_inline_fallback_pixels(fallback, [12, 34, 56, 255]);
        let (mut frame, id) = inline_primary_fallback_frame(primary, fallback);
        frame.schedule_streamed_image(id, vec![], PendingImageTarget::ElementFallback, fallback.into());
        frame.doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO);
        let node = frame.doc.find_webcore(id).unwrap();
        assert!(node.image_is_fallback);
        assert!(std::sync::Arc::ptr_eq(node.image_data.as_ref().unwrap(), &pixels));
        assert!(node.native_image_needs_request());
        let primary_pixels = std::sync::Arc::new(vec![90, 80, 70, 255]);
        frame.ensure_image_sender().send(PendingImageResult::Loaded { node_id: id, path: vec![],
            target: PendingImageTarget::Element, url: primary.into(),
            decoded: crate::html::DecodedImage::Raster(primary_pixels.clone(), 1, 1) }).unwrap();
        frame.doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO);
        let node = frame.doc.find_webcore(id).unwrap();
        assert!(!node.image_is_fallback);
        assert!(std::sync::Arc::ptr_eq(node.image_data.as_ref().unwrap(), &primary_pixels));
        assert!(!node.native_image_needs_request());
    }

    #[test]
    fn inline_primary_fallback_terminal_failure_recovers_once() {
        use crate::types::{PendingImageResult, PendingImageTarget};
        let primary = "data:image/png;base64,aW5saW5lLXRlcm1pbmFs";
        let fallback = "memory:inline-fallback-failure-recovery";
        let (mut frame, id) = inline_primary_fallback_frame(primary, fallback);
        frame.schedule_streamed_image(id, vec![], PendingImageTarget::ElementFallback, fallback.into());
        assert!(!frame.scheduled_images.contains(&format!("ElementFallback:#{id}:{fallback}")));
        frame.ensure_image_sender().send(PendingImageResult::Failed { node_id: id, path: vec![],
            target: PendingImageTarget::Element, url: primary.into(), error: "terminal decode error".into() }).unwrap();
        frame.doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO);
        assert!(frame.doc.find_webcore(id).unwrap().native_image_request_is_broken(primary));
        // An unready fallback is now admitted through the normal loader path.
        frame.schedule_unscheduled_document_images();
        assert!(frame.scheduled_images.contains(&format!("ElementFallback:#{id}:{fallback}")));
        let failed = frame.doc.pending_images.as_ref().unwrap().recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert!(matches!(failed, PendingImageResult::Failed { target: PendingImageTarget::ElementFallback, .. }));
        let count = frame.scheduled_images.len();
        frame.schedule_unscheduled_document_images();
        assert_eq!(frame.scheduled_images.len(), count);
        assert_eq!(frame.queued_image_tasks.len(), 1);
    }

    #[test]
    fn inline_primary_fallback_ready_survives_selected_failure_and_reselection() {
        use crate::types::{PendingImageResult, PendingImageTarget};
        let primary = "data:image/png;base64,aW5saW5lLWZhaWw=";
        let replacement = "data:image/png;base64,aW5saW5lLW5ldw==";
        let fallback = "memory:inline-fallback-survives-failure";
        let pixels = cache_inline_fallback_pixels(fallback, [20, 30, 40, 255]);
        let (mut frame, id) = inline_primary_fallback_frame(primary, fallback);
        frame.schedule_streamed_image(id, vec![], PendingImageTarget::ElementFallback, fallback.into());
        frame.doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO);
        frame.ensure_image_sender().send(PendingImageResult::Failed { node_id: id, path: vec![],
            target: PendingImageTarget::Element, url: primary.into(), error: "terminal".into() }).unwrap();
        frame.doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO);
        let node = frame.doc.find_webcore(id).unwrap();
        assert!(node.native_image_request_is_broken(primary));
        assert!(std::sync::Arc::ptr_eq(node.image_data.as_ref().unwrap(), &pixels));
        assert!(!node.native_image_needs_request());
        let node = frame.doc.find_webcore_mut(id).unwrap();
        node.begin_native_image_request(replacement);
        node.resolved_src = replacement.into();
        assert!(!node.native_image_request_is_broken(replacement));
        frame.ensure_image_sender().send(PendingImageResult::Loaded { node_id: id, path: vec![],
            target: PendingImageTarget::Element, url: primary.into(),
            decoded: crate::html::DecodedImage::Raster(std::sync::Arc::new(vec![255; 4]), 1, 1) }).unwrap();
        frame.doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO);
        assert!(std::sync::Arc::ptr_eq(frame.doc.find_webcore(id).unwrap().image_data.as_ref().unwrap(), &pixels));
        let fresh_fallback = "memory:inline-fallback-after-reselection-unready";
        frame.schedule_streamed_image(id, vec![], PendingImageTarget::ElementFallback, fresh_fallback.into());
        assert!(!frame.scheduled_images.contains(&format!("ElementFallback:#{id}:{fresh_fallback}")));
    }

    #[test]
    fn inline_primary_fallback_full_completion_channel_preserves_ready_payload() {
        use crate::types::{PendingImageResult, PendingImageTarget};
        let primary = "data:image/png;base64,aW5saW5lLWJhY2twcmVzc3VyZQ==";
        let fallback = "memory:inline-fallback-ready-backpressure";
        let pixels = cache_inline_fallback_pixels(fallback, [65, 43, 21, 255]);
        let (mut frame, id) = inline_primary_fallback_frame(primary, fallback);
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        tx.send(PendingImageResult::Failed { node_id: 0, path: vec![], target: PendingImageTarget::Element,
            url: "memory:channel-occupied".into(), error: "sentinel".into() }).unwrap();
        frame.doc.pending_images = Some(rx);
        frame.image_tx = Some(tx);
        frame.schedule_streamed_image(id, vec![], PendingImageTarget::ElementFallback, fallback.into());
        let rx = frame.doc.pending_images.as_ref().unwrap();
        assert!(matches!(rx.try_recv().unwrap(), PendingImageResult::Failed { node_id: 0, .. }));
        let event = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert!(matches!(event, PendingImageResult::Loaded { target: PendingImageTarget::ElementFallback,
            decoded: crate::html::DecodedImage::Raster(ref data, 1, 1), .. } if std::sync::Arc::ptr_eq(data, &pixels)));
    }

    #[test]
    fn inline_primary_fallback_captured_delivery_does_not_require_cache_or_loader() {
        use crate::types::{PendingImageResult, PendingImageTarget};
        let primary = "data:image/png;base64,aW5saW5lLWV2aWN0aW9u";
        let fallback = "memory:inline-fallback-evicted-captured-payload";
        let (mut frame, id) = inline_primary_fallback_frame(primary, fallback);
        let pixels = std::sync::Arc::new(vec![12, 23, 34, 255]);
        // Model eviction between cache capture and queued delivery: the URL
        // has no cache entry or fetchable bytes, but the completion owns pixels.
        assert!(crate::cached_decoded_image_ready(fallback).is_none());
        let (tx, rx) = std::sync::mpsc::sync_channel(0);
        frame.doc.pending_images = Some(rx);
        frame.image_tx = Some(tx);
        frame.queue_ready_image_completion(id, PendingImageTarget::ElementFallback, fallback.into(),
            PendingImageResult::Loaded { node_id: id, path: vec![], target: PendingImageTarget::ElementFallback,
                url: fallback.into(), decoded: crate::html::DecodedImage::Raster(pixels.clone(), 1, 1) });
        let event = frame.doc.pending_images.as_ref().unwrap().recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert!(matches!(event, PendingImageResult::Loaded { decoded: crate::html::DecodedImage::Raster(ref data, 1, 1), .. }
            if std::sync::Arc::ptr_eq(data, &pixels)));
        assert!(crate::cached_decoded_image_ready(fallback).is_none(), "delivery must not invoke the decoded-cache loader");
    }

    #[test]
    fn inline_primary_fallback_ready_after_terminal_error_preserves_failed_selected_state() {
        use crate::types::{PendingImageResult, PendingImageTarget};
        let primary = "data:image/png;base64,aW5saW5lLXJlY292ZXJ5";
        let fallback = "memory:inline-fallback-ready-terminal-recovery";
        let (mut frame, id) = inline_primary_fallback_frame(primary, fallback);
        frame.ensure_image_sender().send(PendingImageResult::Failed { node_id: id, path: vec![],
            target: PendingImageTarget::Element, url: primary.into(), error: "terminal".into() }).unwrap();
        frame.doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO);
        let pixels = cache_inline_fallback_pixels(fallback, [11, 22, 33, 255]);
        frame.schedule_unscheduled_document_images();
        frame.doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO);
        let node = frame.doc.find_webcore(id).unwrap();
        assert!(node.image_is_fallback);
        assert!(!node.image_load_failed);
        assert!(node.native_image_request_is_broken(primary));
        assert!(!node.native_image_needs_request());
        assert!(std::sync::Arc::ptr_eq(node.image_data.as_ref().unwrap(), &pixels));
        let count = frame.scheduled_images.len();
        frame.schedule_unscheduled_document_images();
        assert_eq!(frame.scheduled_images.len(), count);
    }

    #[test]
    fn streamed_selected_responsive_image_queues_before_layout_without_duplicates() {
        for dpr in [1.0, 2.0] {
            for picture in [false, true] {
                let prefix = format!("https://stream-selected.invalid/{dpr}-{picture}");
                let selected = format!("{prefix}-{}", if dpr == 1.0 { "small" } else { "large" });
                let fallback = format!("{prefix}-fallback");
                let pixels = std::sync::Arc::new(vec![255, 0, 0, 255]);
                let loader_pixels = pixels.clone();
                let loader = move |_: &str| -> Result<crate::html::DecodedImage, String> {
                    Ok(crate::html::DecodedImage::Raster(loader_pixels.clone(), 1, 1))
                };
                assert!(crate::cached_decoded_image_result(&selected, Some(&loader)).is_ok());
                assert!(crate::cached_decoded_image_result(&fallback, Some(&loader)).is_ok());
                let mut frame = EngineFrame::empty(320.0, 240.0);
                frame.doc.device_pixel_ratio = dpr;
                frame.start_streaming("about:stream-selected");
                let candidates = format!("{prefix}-small 1x, {prefix}-large 2x");
                let html = if picture {
                    format!("<picture><source srcset='{candidates}'><img id=hero src='{prefix}-fallback'></picture>")
                } else {
                    format!("<img id=hero src='{prefix}-fallback' srcset='{candidates}'>")
                };
                if picture {
                    let image_start = html.find("<img").unwrap();
                    frame.feed_html_chunk(html[..image_start].as_bytes());
                    assert!(frame.scheduled_images.is_empty(), "do not fetch picture alternatives");
                    frame.feed_html_chunk(html[image_start..].as_bytes());
                } else {
                    frame.feed_html_chunk(html.as_bytes());
                }
                let id = frame.doc.get_element_by_id("hero").unwrap();
                assert_eq!(frame.doc.find_webcore(id).unwrap().resolved_src, selected);
                assert_eq!(frame.doc.layout_generation, 0, "no layout needed to start decoding");
                assert_eq!(frame.scheduled_images.len(), 2, "one selected source and one authored fallback");
                assert!(frame.scheduled_images.contains(&format!("Element:#{id}:{selected}")));
                assert!(frame.scheduled_images.contains(&format!("ElementFallback:#{id}:{fallback}")));
                let rx = frame.doc.pending_images.as_ref().expect("selected source queued at insertion");
                let result = rx.try_recv().expect("ready decoded source delivered before cascade");
                assert!(matches!(&result, crate::types::PendingImageResult::Loaded {
                    node_id, url, decoded: crate::html::DecodedImage::Raster(data, 1, 1), ..
                } if *node_id == id && *url == selected && std::sync::Arc::ptr_eq(data, &pixels)));
                let fallback_result = rx.try_recv().expect("ready authored fallback delivered before cascade");
                assert!(matches!(&fallback_result, crate::types::PendingImageResult::Loaded {
                    node_id, target: crate::types::PendingImageTarget::ElementFallback, url, ..
                } if *node_id == id && *url == fallback));
                assert!(matches!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
                frame.schedule_streamed_image(id, Vec::new(),
                    crate::types::PendingImageTarget::Element, selected.clone());
                frame.schedule_streamed_image(id, Vec::new(),
                    crate::types::PendingImageTarget::ElementFallback, fallback);
                assert!(matches!(frame.doc.pending_images.as_ref().unwrap().try_recv(),
                    Err(std::sync::mpsc::TryRecvError::Empty)));
                frame.image_tx.as_ref().unwrap().try_send(result).unwrap();
                frame.doc.find_webcore_mut(id).unwrap().resolved_src = format!("{prefix}-reselected");
                let poll = frame.doc.poll_pending_images_budgeted(1, std::time::Duration::ZERO);
                assert!(!poll.loaded_any, "old selected source must not install after reselection");
            }
        }
    }

    #[test]
    fn queued_image_priorities_nested_scroll_refreshes_after_callbacks_and_smooth_sampling() {
        use crate::ResourceTaskPriority::{Background, Visible};
        use crate::dom::api::{ScrollBehavior, ScrollToOptions};
        crate::with_queued_resource_tasks_for_test(&[Background], |handles| {
            let mut frame = EngineFrame::empty(320.0, 240.0);
            frame.load_html("<style>body{margin:0}#pane{position:relative;overflow:auto;width:100px;height:200px}#image{position:absolute;top:250px;left:10px;width:20px;height:20px}</style><div id=pane><div style='height:600px'></div><img id=image></div>");
            frame.update_frame();
            let pane = frame.doc.get_element_by_id("pane").unwrap();
            let image = frame.doc.get_element_by_id("image").unwrap();
            frame.queued_image_tasks.push((image, crate::types::PendingImageTarget::Element,
                "memory:nested".into(), handles[0].clone()));
            frame.image_priority_epoch = None;
            frame.ensure_image_sender();
            frame.doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
            assert_eq!(frame.refresh_queued_image_priorities(), 1);
            assert_eq!(handles[0].queued_priority_for_test(), Some(Background));
            let generation = frame.doc.layout_generation;
            let callback_ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let ran = callback_ran.clone();
            let handle = handles[0].clone();
            frame.doc.add_event_listener(pane, "scroll", Box::new(move |_, doc| {
                if !ran.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    assert_eq!(handle.queued_priority_for_test(), Some(Background),
                        "priority refresh must not dispatch ahead of the callback");
                    doc.element_scroll_to_with_options(pane, ScrollToOptions {
                        top: Some(0.0), behavior: ScrollBehavior::Instant, ..Default::default()
                    });
                }
            }), crate::dom::events::ListenerOptions::default());
            frame.doc.element_scroll_to_with_options(pane, ScrollToOptions {
                top: Some(100.0), behavior: ScrollBehavior::Instant, ..Default::default()
            });
            assert_eq!(frame.selected_image_priority(image), Visible);
            frame.update_frame_detailed();
            assert!(callback_ran.load(std::sync::atomic::Ordering::SeqCst));
            assert_eq!(frame.doc.element_scroll_top(pane), 0.0);
            assert_eq!(handles[0].queued_priority_for_test(), Some(Background));
            frame.doc.element_scroll_to_with_options(pane, ScrollToOptions {
                top: Some(100.0), behavior: ScrollBehavior::Instant, ..Default::default()
            });
            frame.update_frame_detailed();
            assert_eq!(handles[0].queued_priority_for_test(), Some(Visible));
            assert_eq!(frame.doc.scroll_y, 0.0);
            assert_eq!(frame.doc.layout_generation, generation);
            assert_eq!(frame.refresh_queued_image_priorities(), 0);

            frame.doc.element_scroll_to_with_options(pane, ScrollToOptions {
                top: Some(0.0), behavior: ScrollBehavior::Smooth, ..Default::default()
            });
            frame.doc.smooth_scrolls[0].start_time -= std::time::Duration::from_secs(1);
            let update = frame.update_frame_detailed();
            assert!(update.scroll.element_changed);
            assert_eq!(frame.doc.element_scroll_top(pane), 0.0);
            assert_eq!(handles[0].queued_priority_for_test(), Some(Background));
            assert_eq!(frame.doc.layout_generation, generation);
            assert_eq!(frame.refresh_queued_image_priorities(), 0);
            frame.doc.images_in_flight.store(0, std::sync::atomic::Ordering::SeqCst);
        });
    }

    #[test]
    fn queued_image_priorities_transform_entry_and_removal_skip_opacity_and_idle_queries() {
        use crate::ResourceTaskPriority::{Background, Visible};
        crate::with_queued_resource_tasks_for_test(&[Background], |handles| {
            let mut frame = EngineFrame::empty(320.0, 240.0);
            frame.load_html("<style>body{margin:0}#mover{position:absolute;top:250px;left:10px}img{width:20px;height:20px}</style><div id=mover><img id=image></div>");
            frame.update_frame();
            let mover = frame.doc.get_element_by_id("mover").unwrap();
            let image = frame.doc.get_element_by_id("image").unwrap();
            frame.queued_image_tasks.push((image, crate::types::PendingImageTarget::Element,
                "memory:transform".into(), handles[0].clone()));
            frame.image_priority_epoch = None;
            assert_eq!(frame.refresh_queued_image_priorities(), 1);
            assert_eq!(handles[0].queued_priority_for_test(), Some(Background));
            let generation = frame.doc.layout_generation;
            let had = frame.image_priority_transform_samples_present();
            frame.doc.animation_overrides.insert(mover,
                vec![("transform".into(), "translateY(-100px)".into())]);
            assert_eq!(frame.selected_image_priority(image), Visible);
            assert_eq!(frame.refresh_image_priorities_after_transform_sample(true, had), 1);
            assert_eq!(handles[0].queued_priority_for_test(), Some(Visible));
            assert_eq!(frame.refresh_image_priorities_after_transform_sample(false, true), 0);
            assert_eq!(frame.refresh_queued_image_priorities(), 0);

            let had = frame.image_priority_transform_samples_present();
            frame.doc.animation_overrides.insert(mover, vec![("opacity".into(), ".5".into())]);
            assert_eq!(frame.refresh_image_priorities_after_transform_sample(true, had), 1,
                "transform removal must refresh even if its node still has opacity samples");
            assert_eq!(handles[0].queued_priority_for_test(), Some(Background));
            assert!(!frame.image_priority_transform_samples_present());
            frame.doc.animation_overrides.insert(mover, vec![("opacity".into(), ".8".into())]);
            assert_eq!(frame.refresh_image_priorities_after_transform_sample(true, false), 0);
            assert_eq!(frame.refresh_queued_image_priorities(), 0);
            assert_eq!(frame.doc.layout_generation, generation);
            assert_eq!(frame.doc.scroll_y, 0.0);
        });
    }

    #[test]
    fn queued_image_priorities_follow_committed_geometry_scroll_and_resize_without_idle_scans() {
        use crate::ResourceTaskPriority::{Background, Visible};
        crate::with_queued_resource_tasks_for_test(&[Visible, Visible, Visible], |handles| {
            let mut frame = EngineFrame::empty(320.0, 240.0);
            frame.doc = crate::html::parse_html("<img id=a><img id=b>");
            frame.doc.viewport_w = 320.0;
            frame.doc.viewport_h = 240.0;
            let a = frame.doc.get_element_by_id("a").unwrap();
            let b = frame.doc.get_element_by_id("b").unwrap();
            frame.queued_image_tasks = vec![
                (a, crate::types::PendingImageTarget::Element, "memory:a".into(), handles[0].clone()),
                (a, crate::types::PendingImageTarget::Background, "memory:bg".into(), handles[1].clone()),
                (b, crate::types::PendingImageTarget::Element, "memory:b".into(), handles[2].clone()),
            ];
            assert_eq!(frame.refresh_queued_image_priorities(), 2, "one bounds query per unique node");
            assert!(handles.iter().all(|handle| handle.queued_priority_for_test() == Some(Background)),
                "unmeasured requests must preserve admission for known visible resources");
            assert_eq!(frame.refresh_queued_image_priorities(), 0, "unchanged idle has no queue/bounds scan");

            frame.doc.root.layout.border_rect = crate::types::Rect::new(0.0, 0.0, 320.0, 1600.0);
            frame.doc.root.layout.content_rect = frame.doc.root.layout.border_rect;
            frame.doc.root.layout.scroll_height = 1600.0;
            frame.doc.find_webcore_mut(a).unwrap().layout.border_rect = crate::types::Rect::new(10.0, 250.0, 20.0, 20.0);
            frame.doc.find_webcore_mut(b).unwrap().layout.border_rect = crate::types::Rect::new(10.0, 20.0, 20.0, 20.0);
            frame.doc.layout_generation += 1;
            assert_eq!(frame.refresh_queued_image_priorities(), 2);
            assert_eq!(handles[0].queued_priority_for_test(), Some(Background));
            assert_eq!(handles[1].queued_priority_for_test(), Some(Background));
            assert_eq!(handles[2].queued_priority_for_test(), Some(Visible));

            frame.scroll_to(0.0, 100.0);
            assert_eq!(frame.doc.scroll_y, 100.0);
            assert_eq!(handles[0].queued_priority_for_test(), Some(Visible));
            assert_eq!(handles[2].queued_priority_for_test(), Some(Background));
            assert_eq!(frame.refresh_queued_image_priorities(), 0);
            frame.scroll_to(0.0, 0.0);
            assert_eq!(handles[0].queued_priority_for_test(), Some(Background));
            frame.set_viewport(320.0, 400.0);
            assert_eq!(handles[0].queued_priority_for_test(), Some(Visible));
            assert_eq!(frame.refresh_queued_image_priorities(), 0);

            handles[0].remove_queued_for_test();
            handles[1].remove_queued_for_test();
            frame.prune_queued_image_tasks();
            assert_eq!(frame.queued_image_tasks.len(), 1, "started/completed requests are not tracked");
            frame.start_streaming("https://example.test/");
            assert!(frame.queued_image_tasks.is_empty());
        });
    }

    #[test]
    fn selected_image_priority_reserves_visible_admission_until_bounds_exist() {
        use crate::ResourceTaskPriority::{Background, Visible};
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.doc = crate::html::parse_html("<img id=priority>");
        let id = frame.doc.get_element_by_id("priority").unwrap();
        assert_eq!(frame.selected_image_priority(id), Background);
        assert_eq!(frame.selected_image_priority(u32::MAX), Background);
        frame.doc.find_webcore_mut(id).unwrap().layout.border_rect = crate::types::Rect::new(10.0, 20.0, 20.0, 20.0);
        assert_eq!(frame.selected_image_priority(id), Visible);
        frame.doc.find_webcore_mut(id).unwrap().layout.border_rect = crate::types::Rect::new(10.0, 250.0, 20.0, 20.0);
        assert_eq!(frame.selected_image_priority(id), Background, "nearby overscan is not the viewport");
        frame.doc.scroll_y = 100.0;
        assert_eq!(frame.selected_image_priority(id), Visible);
        frame.doc.find_webcore_mut(id).unwrap().layout.border_rect = crate::types::Rect::new(320.0, 120.0, 20.0, 20.0);
        assert_eq!(frame.selected_image_priority(id), Background);
        frame.doc.find_webcore_mut(id).unwrap().layout.border_rect.x = f32::NAN;
        assert_eq!(frame.selected_image_priority(id), Background);
    }

    #[test]
    fn streaming_frame_finish_keeps_live_image_channel_for_late_results() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        let tx = frame.ensure_image_sender();
        let original_rx = frame.doc.pending_images.take().expect("image receiver");
        frame.doc.pending_images = Some(original_rx);

        frame.finish_loading();
        std::sync::Arc::make_mut(&mut frame.doc.root.style).background.background_image_url =
            "memory:bg".into();

        assert!(
            frame.image_tx.is_some(),
            "finishing the HTML stream must not orphan in-flight image workers"
        );

        tx.send(crate::types::PendingImageResult::Loaded {
            node_id: frame.doc.root.node_id,
            path: Vec::new(),
            target: crate::types::PendingImageTarget::Background,
            url: "memory:bg".to_string(),
            decoded: crate::html::DecodedImage::Raster(
                std::sync::Arc::new(vec![255, 0, 0, 255]),
                1,
                1,
            ),
        })
        .unwrap();

        assert!(frame.doc.poll_pending_images());
        assert!(
            frame.doc.root.bg_image_data.is_some(),
            "late image completions sent on the original channel should still reach the document"
        );
    }

    #[test]
    fn streamed_image_dimensions_only_queue_for_intrinsic_size_consumers() {
        use crate::types::{PendingImageResult, PendingImageTarget};
        use std::io::{Read, Write};
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header().unwrap().write_image_data(&[255; 16]).unwrap();
        }
        let targets = [PendingImageTarget::Background, PendingImageTarget::BackgroundLayer(1),
            PendingImageTarget::Mask, PendingImageTarget::MaskLayer(1),
            PendingImageTarget::ElementFallback, PendingImageTarget::Element,
            PendingImageTarget::ContentImage];
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for _ in targets {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = [0; 2048];
                socket.read(&mut request).unwrap();
                write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len()).unwrap();
                socket.write_all(&bytes).unwrap();
            }
        });
        for (index, target) in targets.into_iter().enumerate() {
            let mut frame = EngineFrame::empty(320.0, 240.0);
            let url = format!("http://{address}/{index}.png");
            frame.schedule_streamed_image(1, Vec::new(), target, url.clone());
            let rx = frame.doc.pending_images.as_ref().unwrap();
            let mut events = Vec::new();
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap() {
                    PendingImageResult::Dimensions { width, height, .. } => {
                        assert_eq!((width, height), (2, 2));
                        events.push("dimensions");
                    }
                    PendingImageResult::Preview { .. } => events.push("preview"),
                    PendingImageResult::Loaded { decoded, url: source, .. } => {
                        assert_eq!(source, url);
                        assert!(matches!(decoded, crate::html::DecodedImage::Raster(ref pixels, 2, 2)
                            if pixels.as_slice() == [255; 16]));
                        events.push("loaded");
                        break;
                    }
                    PendingImageResult::Failed { error, .. } => panic!("{error}"),
                    PendingImageResult::SvgPaint { .. } => panic!("unexpected SVG paint resource"),
                }
            }
            let expected = if matches!(target, PendingImageTarget::Element | PendingImageTarget::ContentImage) {
                vec!["dimensions", "preview", "loaded"]
            } else { vec!["preview", "loaded"] };
            assert_eq!(events, expected, "target {target:?}");
        }
        server.join().unwrap();
    }

    #[test]
    fn remote_png_preview_reaches_frame_before_download_completes() {
        use std::io::{Read, Write};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let mut seed = 1u32;
        let image = image::RgbaImage::from_fn(128, 128, |_, _| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            image::Rgba([seed as u8, (seed >> 8) as u8, (seed >> 16) as u8, 255])
        });
        let mut output = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut output, image::ImageFormat::Png)
            .unwrap();
        let bytes = output.into_inner();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/preview.png", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = [0; 2048];
            let _ = socket.read(&mut request);
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            );
            socket.write_all(header.as_bytes()).unwrap();
            for chunk in bytes.chunks(128) {
                if socket.write_all(chunk).is_err() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        });

        let wakes = std::sync::Arc::new(AtomicUsize::new(0));
        let mut frame = EngineFrame::new(crate::html::parse_html(&format!(
            "<!doctype html><html><head></head><body><img id=preview src='{url}'></body></html>"
        )), 320.0, 240.0);
        frame.set_cache_dir(Some(std::env::temp_dir().to_string_lossy().into_owned()));
        let wake_count = wakes.clone();
        frame.set_resource_wake(Some(std::sync::Arc::new(move || {
            wake_count.fetch_add(1, Ordering::SeqCst);
        })));
        let image_id = frame.doc.get_element_by_id("preview").unwrap();
        frame.doc.rebuild_node_index();
        let image_path = frame.doc.node_index.get(&image_id).unwrap().iter()
            .map(|index| *index as usize).collect();
        assert_eq!(frame.doc.find_webcore(image_id).unwrap().resolved_src, url);
        frame.schedule_streamed_image(
            image_id,
            image_path,
            crate::types::PendingImageTarget::Element,
            url,
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut saw_partial = false;
        let mut saw_dimensions_before_pixels = false;
        loop {
            let poll = frame
                .doc
                .poll_pending_images_budgeted(1, std::time::Duration::ZERO);
            let image = frame.doc.find_webcore(image_id).unwrap();
            if !saw_dimensions_before_pixels
                && image.image_width == 128
                && image.image_data.is_none()
            {
                saw_dimensions_before_pixels = true;
                assert!(poll.needs_relayout);
            }
            if let Some(pixels) = image.image_data.as_ref() {
                let last_alpha = pixels[pixels.len() - 1];
                if last_alpha == 0 {
                    saw_partial = true;
                } else if last_alpha == 255 {
                    break;
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "image worker did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        server.join().unwrap();
        assert!(saw_partial);
        assert!(saw_dimensions_before_pixels);
        assert!(wakes.load(Ordering::SeqCst) >= 2);
    }

    #[test]
    fn image_set_reselects_background_candidates_when_density_changes() {
        let mut frame = EngineFrame::new(
            crate::html::parse_html("<div id=hero style='width:40px;height:40px;background-image:image-set(url(file:///nonexistent-one.png) 1x, url(file:///nonexistent-two.png) 2x)'></div>"),
            320.0,
            240.0,
        );
        frame.update_frame();
        frame.schedule_unscheduled_document_images();
        assert!(
            frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("nonexistent-one.png"))
        );

        assert!(frame.set_device_pixel_ratio(2.0));
        assert!(frame.needs_render());
        frame.update_frame();
        assert!(
            frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("nonexistent-two.png"))
        );

        assert!(frame.set_device_pixel_ratio(1.0));
        frame.update_frame();
        assert!(
            frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("nonexistent-one.png"))
        );
        assert!(
            !frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("nonexistent-two.png"))
        );
    }

    #[test]
    fn image_set_reselects_each_background_layer_for_density() {
        let mut frame = EngineFrame::new(
            crate::html::parse_html("<div id=hero style='width:40px;height:40px;background-image:image-set(url(file:///first-one.png) 1x, url(file:///first-two.png) 2x), image-set(url(file:///second-one.png) 1x, url(file:///second-two.png) 2x)'></div>"),
            320.0,
            240.0,
        );
        frame.update_frame();
        frame.schedule_unscheduled_document_images();
        assert!(
            frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("first-one.png"))
        );
        assert!(
            frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("second-one.png"))
        );

        assert!(frame.set_device_pixel_ratio(2.0));
        frame.update_frame();
        assert!(
            frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("first-two.png"))
        );
        assert!(
            frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("second-two.png"))
        );
        assert!(
            !frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("first-one.png"))
        );
        assert!(
            !frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("second-one.png"))
        );
    }

    #[test]
    fn image_set_reselects_mask_candidate_for_density() {
        let mut frame = EngineFrame::new(
            crate::html::parse_html("<div id=hero style='width:40px;height:40px;mask-image:image-set(url(file:///mask-one.png) 1x, url(file:///mask-two.png) 2x)'></div>"),
            320.0,
            240.0,
        );
        frame.update_frame();
        frame.schedule_unscheduled_document_images();
        assert!(
            frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("mask-one.png"))
        );

        assert!(frame.set_device_pixel_ratio(2.0));
        frame.update_frame();
        assert!(
            frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("mask-two.png"))
        );
        assert!(
            !frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("mask-one.png"))
        );
    }

    #[test]
    fn image_set_data_candidate_is_not_decoded_on_every_resource_scan() {
        let mut frame = EngineFrame::new(
            crate::html::parse_html("<div id=hero style='width:40px;height:40px'></div>"),
            320.0,
            240.0,
        );
        frame.update_frame();
        let hero = crate::dom::query_selector_mut(&mut frame.doc.root, "#hero").unwrap();
        crate::css::apply_property(
            std::sync::Arc::make_mut(&mut hero.style),
            "background-image",
            "image-set(url(data:image/png;base64,AAAA) 1x)",
        );
        frame.schedule_unscheduled_document_images();
        assert_eq!(frame.doc.image_load_errors.len(), 1);
        frame.schedule_unscheduled_document_images();
        assert_eq!(frame.doc.image_load_errors.len(), 1);
    }

    #[test]
    fn image_set_zero_density_does_not_schedule_or_decode_during_resource_scans() {
        let mut frame = EngineFrame::new(
            crate::html::parse_html("<div id=hero style='width:40px;height:40px'></div>"),
            320.0,
            240.0,
        );
        frame.update_frame();
        let hero = crate::dom::query_selector_mut(&mut frame.doc.root, "#hero").unwrap();
        let style = std::sync::Arc::make_mut(&mut hero.style);
        for property in ["background-image", "mask-image"] {
            crate::css::apply_property(
                style,
                property,
                "image-set(url(data:image/png;base64,AAAA) 0x), image-set(url(file:///never-load.png) calc(-1dppx))",
            );
        }
        for dpr in [1.0, 2.0, 1.0] {
            frame.set_device_pixel_ratio(dpr);
            frame.schedule_unscheduled_document_images();
            assert!(frame.scheduled_images.is_empty());
            assert!(frame.doc.image_load_errors.is_empty());
        }
        let mut pending = Vec::new();
        crate::collect_remote_images(
            &frame.doc.root,
            "file:///",
            320.0,
            240.0,
            2.0,
            &mut Vec::new(),
            &mut pending,
        );
        assert!(
            pending.is_empty(),
            "non-streaming collector must also skip zero-density sources"
        );
    }

    #[test]
    fn streamed_offscreen_fixed_size_image_does_not_rebuild_current_paint_band() {
        let url = "https://example.test/offscreen-fixed-paint-band.png";
        let document = crate::html::parse_html(&format!(
            r#"<html><body style="margin:0"><div style="height:3000px"></div><img id="far" src="{url}" width="80" height="40"></body></html>"#,
        ));
        let mut frame = EngineFrame::new(document, 320.0, 240.0);
        let far = frame.doc.get_element_by_id("far").expect("far image");
        // This test supplies its completion below; a competing network failure
        // would add unrelated damage and make the assertion timing-dependent.
        frame.scheduled_images.insert(format!("Element:#{far}:{url}"));
        assert!(frame.update_frame(), "initial layout");
        let tx = frame.ensure_image_sender();
        tx.send(crate::types::PendingImageResult::Loaded {
            node_id: far,
            path: Vec::new(),
            target: crate::types::PendingImageTarget::Element,
            url: url.to_string(),
            decoded: crate::html::DecodedImage::Raster(
                std::sync::Arc::new(vec![0, 0, 255, 255].repeat(80 * 40)),
                80,
                40,
            ),
        })
        .unwrap();

        let update = frame.update_frame_detailed();
        assert!(
            !update.changed,
            "a far-offscreen fixed-size image should be installed in the DOM without repainting the current band"
        );
        assert!(
            !update.rebuild_display_list,
            "far-offscreen image completion should wait for a later scroll-band rebuild"
        );
        assert_eq!(
            update.resource_paint_rects.len(),
            1,
            "offscreen pixels still invalidate retained resources"
        );
    }

    #[test]
    fn streamed_video_frame_only_rebuilds_its_paint_rect() {
        let mut frame = EngineFrame::new(
            crate::html::parse_html("<video id=movie width=80 height=40></video>"),
            320.0,
            240.0,
        );
        let id = frame.doc.get_element_by_id("movie").unwrap();
        frame.doc.media_apply_video_metadata(
            id,
            crate::video::backend::MediaMetadata {
                presentation_size: None,
                duration: Some(1.0),
                width: Some(2),
                height: Some(2),
                sample_rate: None,
                channels: None,
            },
        );
        frame.update_frame();
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        frame.video_rx = Some(rx);
        tx.send(PendingVideoUpdate::Frames {
            node_id: id,
            frames: vec![crate::video::backend::VideoFrame {
                presentation_size: None,
                width: 2,
                height: 2,
                rgba: std::sync::Arc::new(vec![0, 0, 0, 255].repeat(4)),
                timestamp: 0.0,
            }],
        })
        .unwrap();
        let update = frame.update_frame_detailed();
        assert!(update.changed);
        assert!(update.paint_only_display_list_rebuild);
        assert!(!update.rebuild_display_list);
        assert_eq!(update.paint_rects.len(), 1);
        assert!(!frame.doc.find_webcore(id).unwrap().layout.intrinsic_dirty);

        assert!(update.pixel_updates.is_empty(), "queued first-frame previews remain on the cold path");
        let old_pixels = frame.doc.find_webcore(id).unwrap().image_data.clone().unwrap();

        tx.send(PendingVideoUpdate::Frames {
            node_id: id,
            frames: vec![crate::video::backend::VideoFrame {
                presentation_size: None,
                width: 2,
                height: 2,
                rgba: std::sync::Arc::new(vec![255, 255, 255, 255].repeat(4)),
                timestamp: 0.04,
            }],
        })
        .unwrap();
        let state = frame.doc.media_states.get_mut(&id).unwrap();
        state.paused = false;
        state.current_time = 0.05;
        state.last_tick = Some(std::time::Instant::now());
        frame.doc.needs_animation_frame = true;
        let update = frame.update_frame_detailed();
        assert!(update.changed);
        assert!(update.paint_only_display_list_rebuild);
        assert!(!update.rebuild_display_list);
        assert_eq!(update.paint_rects.len(), 1);
        assert!(!frame.doc.find_webcore(id).unwrap().layout.intrinsic_dirty);
        assert!(update.pixel_updates_complete);
        assert_eq!(update.pixel_updates.len(), 1);
        assert_eq!(update.pixel_paint_rects, update.paint_rects);
        let swap = &update.pixel_updates[0];
        assert!(std::sync::Arc::ptr_eq(&swap.old, &old_pixels));
        assert!(std::sync::Arc::ptr_eq(&swap.new,
            frame.doc.find_webcore(id).unwrap().image_data.as_ref().unwrap()));
        assert_eq!((swap.width, swap.height), (2, 2));

        let selector_transition = frame.update_frame_detailed();
        assert!(selector_transition.rebuild_display_list);
        let idle_tick = frame.update_frame_detailed();
        assert!(!idle_tick.changed);
        assert!(!idle_tick.rebuild_display_list);
    }

    #[test]
    fn hidden_media_metadata_and_paused_preload_drain_without_geometry() {
        let mut frame = EngineFrame::new(crate::html::parse_html("<video id=clip></video>"), 320.0, 180.0);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("clip").unwrap();
        let generation = frame.doc.layout_generation;
        let rect = frame.doc.find_webcore(id).unwrap().layout.border_rect;
        let events = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = events.clone();
        frame.doc.add_event_listener(id, "loadedmetadata", Box::new(move |_, _| {
            observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }), Default::default());
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        frame.video_rx = Some(rx);
        tx.send(PendingVideoUpdate::Metadata { node_id: id, metadata: crate::video::backend::MediaMetadata {
            presentation_size: None, duration: Some(10.0), width: Some(2), height: Some(2),
            sample_rate: None, channels: None,
        }}).unwrap();
        for index in 0..7 {
            tx.send(PendingVideoUpdate::Frames { node_id: id,
                frames: vec![hidden_media_test_frame(index as f32 * 0.04, 32)],
            }).unwrap();
        }
        assert!(frame.poll_hidden_media(1, std::time::Duration::ZERO));
        assert!(frame.needs_media_progress(), "bounded drain must retain its notification");
        assert!(frame.pending_resource_relayout);
        // loadedmetadata is a queued media element task (HTML §4.8.11).
        frame.doc.run_queued_tasks();
        assert_eq!(events.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert!(frame.poll_hidden_media(32, std::time::Duration::ZERO));
        assert_eq!(frame.doc.media_states[&id].pending_video_frames.len(), 7);
        assert!(frame.doc.media_states[&id].paused);
        assert!(!frame.needs_media_progress(), "paused retained frames must not keep idle awake");
        assert_eq!(frame.doc.layout_generation, generation);
        assert_eq!(frame.doc.find_webcore(id).unwrap().layout.border_rect, rect);
        assert!(tx.try_send(PendingVideoUpdate::Frames { node_id: id,
            frames: vec![hidden_media_test_frame(0.28, 64)],
        }).is_ok());
        assert!(frame.poll_hidden_media(32, std::time::Duration::ZERO));
        assert_eq!(frame.doc.media_states[&id].pending_video_frames.len(), 8);
        assert!(!frame.needs_media_progress());
        assert!(frame.pending_resource_relayout, "metadata geometry must remain deferred");
        frame.update_frame();
        assert_eq!(frame.doc.layout_generation, generation + 1);
        assert!(!frame.pending_resource_relayout);
    }

    fn hidden_media_test_frame(timestamp: f32, red: u8) -> crate::video::backend::VideoFrame {
        crate::video::backend::VideoFrame {
            presentation_size: None, width: 2, height: 2,
            rgba: std::sync::Arc::new(vec![red, 0, 0, 255].repeat(4)), timestamp,
        }
    }

    #[test]
    fn hidden_media_ticks_full_playing_queue_and_retains_bounded_delivery() {
        let mut frame = EngineFrame::new(crate::html::parse_html("<video id=clip src='test:clip'></video>"), 320.0, 180.0);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("clip").unwrap();
        let generation = frame.doc.layout_generation;
        assert!(frame.doc.media_play(id));
        assert!(frame.doc.media_queue_video_frames(id,
            (0..8).map(|index| hidden_media_test_frame(index as f32 * 0.001, 32)).collect()));
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        frame.video_rx = Some(rx);
        for index in 0..8 {
            tx.send(PendingVideoUpdate::Frames { node_id: id,
                frames: vec![hidden_media_test_frame(0.11 + index as f32 * 0.001, 64)],
            }).unwrap();
        }
        frame.doc.media_states.get_mut(&id).unwrap().last_tick =
            Some(std::time::Instant::now() - std::time::Duration::from_millis(100));
        assert!(frame.poll_hidden_media(3, std::time::Duration::ZERO));
        assert!(frame.doc.media_states[&id].pending_video_frames.is_empty());
        assert!(frame.video_update_pending.load(std::sync::atomic::Ordering::Acquire));
        assert!(frame.needs_media_progress());
        frame.doc.media_states.get_mut(&id).unwrap().last_tick =
            Some(std::time::Instant::now() - std::time::Duration::from_millis(100));
        assert!(frame.poll_hidden_media(3, std::time::Duration::ZERO));
        assert!(frame.video_update_pending.load(std::sync::atomic::Ordering::Acquire));
        assert!(frame.poll_hidden_media(32, std::time::Duration::ZERO));
        assert_eq!(frame.doc.find_webcore(id).unwrap().image_data.as_ref().unwrap()[0], 64);
        assert_eq!(frame.doc.layout_generation, generation);
        assert!(tx.try_send(PendingVideoUpdate::Frames { node_id: id,
            frames: vec![hidden_media_test_frame(0.3, 96)],
        }).is_ok(), "hidden consumption must release the producer's bounded channel");
        let ended = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = ended.clone();
        frame.doc.add_event_listener(id, "ended", Box::new(move |_, _| {
            observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }), Default::default());
        let state = frame.doc.media_states.get_mut(&id).unwrap();
        state.duration = Some(0.3);
        state.last_tick = Some(std::time::Instant::now() - std::time::Duration::from_millis(200));
        frame.poll_hidden_media(32, std::time::Duration::ZERO);
        frame.doc.run_queued_tasks();
        assert_eq!(ended.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert!(!frame.needs_media_progress());
    }

    #[test]
    fn hidden_media_seek_rejects_old_generation_and_preserves_clock_events() {
        let mut frame = EngineFrame::new(crate::html::parse_html("<video id=clip></video>"), 320.0, 180.0);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("clip").unwrap();
        let generation = frame.doc.layout_generation;
        frame.doc.set_attribute(id, "src", "https://hidden-media.test/clip.webm");
        frame.doc.media_pause(id);
        let url = frame.doc.media_current_src(id).unwrap();
        let (playback, _pcm) = crate::video::playback::Playback::new(0.0);
        let control = playback.control.clone();
        frame.webm_playback.insert((id, url), playback);
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        frame.video_rx = Some(rx);
        tx.send(PendingVideoUpdate::WebmFrames { node_id: id, generation: 0,
            frames: vec![hidden_media_test_frame(0.0, 32)],
        }).unwrap();
        frame.poll_hidden_media(32, std::time::Duration::ZERO);
        assert_eq!(frame.doc.media_states[&id].pending_video_frames.len(), 1);
        frame.doc.media_set_current_time(id, 1.0);
        tx.send(PendingVideoUpdate::WebmFrames { node_id: id, generation: 0,
            frames: vec![hidden_media_test_frame(1.0, 64)],
        }).unwrap();
        frame.poll_hidden_media(32, std::time::Duration::ZERO);
        assert_eq!(control.generation(), 1);
        assert!(frame.doc.media_states[&id].pending_video_frames.is_empty());
        tx.send(PendingVideoUpdate::WebmFrames { node_id: id, generation: 1,
            frames: vec![hidden_media_test_frame(1.0, 96)],
        }).unwrap();
        frame.poll_hidden_media(32, std::time::Duration::ZERO);
        assert_eq!(frame.doc.media_states[&id].pending_video_frames.len(), 1);
        let events = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = events.clone();
        frame.doc.add_event_listener(id, "timeupdate", Box::new(move |_, _| {
            observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }), Default::default());
        frame.doc.media_play(id);
        frame.doc.media_states.get_mut(&id).unwrap().last_tick =
            Some(std::time::Instant::now() - std::time::Duration::from_millis(100));
        frame.poll_hidden_media(32, std::time::Duration::ZERO);
        assert_eq!(frame.doc.find_webcore(id).unwrap().image_data.as_ref().unwrap()[0], 96);
        frame.doc.run_queued_tasks();
        assert!(events.load(std::sync::atomic::Ordering::Relaxed) > 0);
        assert_eq!(frame.doc.layout_generation, generation);
    }

    #[test]
    fn paused_video_queue_does_not_block_playing_video_updates() {
        let mut frame = EngineFrame::new(
            crate::html::parse_html(
                "<video id=hero src=clip.mp4></video><video id=paused></video>",
            ),
            320.0,
            240.0,
        );
        let hero = frame.doc.get_element_by_id("hero").unwrap();
        let paused = frame.doc.get_element_by_id("paused").unwrap();
        for timestamp in 0..8 {
            assert!(frame.doc.media_queue_video_frames(
                paused,
                vec![crate::video::backend::VideoFrame {
                    presentation_size: None,
                    width: 1,
                    height: 1,
                    rgba: std::sync::Arc::new(vec![0, 0, 0, 255]),
                    timestamp: timestamp as f32,
                }]
            ));
        }
        assert!(frame.doc.media_play(hero));
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        frame.video_rx = Some(rx);
        tx.send(PendingVideoUpdate::Frames {
            node_id: hero,
            frames: vec![crate::video::backend::VideoFrame {
                presentation_size: None,
                width: 1,
                height: 1,
                rgba: std::sync::Arc::new(vec![255, 0, 0, 255]),
                timestamp: 0.0,
            }],
        })
        .unwrap();
        frame.update_frame();
        assert_eq!(
            frame.doc.media_states[&paused].pending_video_frames.len(),
            8
        );
        assert_eq!(
            frame
                .doc
                .find_webcore(hero)
                .unwrap()
                .image_data
                .as_ref()
                .unwrap()[0],
            255
        );
    }

    #[test]
    fn finished_css_animation_repaints_its_base_style_once() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<style>@keyframes appear {from {opacity:0} to {opacity:1}} #hero {width:80px;height:40px;animation:appear 100s}</style><div id="hero">Hello</div>"#);
        frame.finish_loading();
        assert!(frame.update_frame());
        let hero = frame.doc.get_element_by_id("hero").unwrap();
        frame.doc.tick_animations(std::time::Instant::now());
        assert!(frame.doc.animation_overrides.contains_key(&hero));
        for animation in &mut frame.doc.active_animations {
            animation.start_time = std::time::Instant::now() - std::time::Duration::from_secs(101);
        }
        let update = frame.update_frame_detailed();
        assert!(update.changed);
        assert!(update.paint_only_display_list_rebuild);
        assert!(update.animation_paint_damage.as_ref().is_some_and(|damage|
            damage.iter().any(|damage| damage.owner_id == hero && damage.rect.w > 0.0 && damage.rect.h > 0.0)));
        assert!(!frame.doc.animation_overrides.contains_key(&hero));
        assert!(!frame.update_frame_detailed().changed);
    }

    #[test]
    fn paused_css_override_does_not_repaint_on_another_clock_tick() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.load_html("<style>@keyframes fade {from {opacity:0} to {opacity:1}} #hero {width:80px;height:40px;animation:fade 1s linear both paused}</style><div id='hero'>Hello</div>");
        assert!(frame.update_frame());
        assert!(!frame.doc.animation_overrides.is_empty());

        frame.doc.needs_animation_frame = true;
        let update = frame.update_frame_detailed();
        assert!(
            !update.changed,
            "an unchanged paused override is not paint damage"
        );
        assert!(!update.rebuild_display_list);
        assert!(
            !frame.has_animations(),
            "paused CSS must not keep the frame clock awake"
        );
    }

    #[test]
    fn streamed_visible_fixed_size_image_rebuilds_current_paint_band() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html><body style="margin:0"><img id="hero" src="hero.png" width="80" height="40"></body></html>"#,
        );
        frame.finish_loading();
        assert!(frame.update_frame(), "initial layout");

        let hero = frame.doc.get_element_by_id("hero").expect("hero image");
        let tx = frame.ensure_image_sender();
        tx.send(crate::types::PendingImageResult::Loaded {
            node_id: hero,
            path: Vec::new(),
            target: crate::types::PendingImageTarget::Element,
            url: "https://example.test/hero.png".to_string(),
            decoded: crate::html::DecodedImage::Raster(
                std::sync::Arc::new(vec![255, 0, 0, 255].repeat(80 * 40)),
                80,
                40,
            ),
        })
        .unwrap();

        let update = frame.update_frame_detailed();
        assert!(update.changed);
        assert!(
            update.paint_only_display_list_rebuild,
            "visible fixed-size image completion should repaint the image rect without rebuilding the whole band"
        );
        assert!(
            !update.rebuild_display_list,
            "visible fixed-size image completion should not force a full display-list rebuild"
        );
    }

    #[test]
    fn streaming_frame_ticks_svg_animations() {
        let mut frame = EngineFrame::empty(120.0, 80.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html><body><svg width="20" height="20" viewBox="0 0 20 20"><rect width="20" height="20" fill="red"><animate attributeName="fill" from="red" to="blue" dur="2s"/></rect></svg></body></html>"#,
        );
        frame.finish_loading();
        assert!(frame.update_frame(), "initial streamed SVG should paint");
        frame.doc.needs_animation_frame = true;
        std::thread::sleep(std::time::Duration::from_millis(20));

        let update = frame.update_frame_detailed();
        assert!(
            update.changed,
            "streamed SVG animation should request a frame"
        );
        assert!(
            !update.rebuild_display_list && update.paint_only_display_list_rebuild,
            "SVG animation should rebuild paint only in its damaged box"
        );
        assert_eq!(update.paint_rects.len(), 1);
        assert_eq!(update.paint_rects[0].w, 20.0);
        assert_eq!(update.paint_rects[0].h, 20.0);
        assert!(
            frame.doc.needs_animation_frame,
            "running SVG animation should keep the browser frame clock alive"
        );
    }

    #[test]
    fn animated_svg_background_repaints_only_its_box() {
        let mut frame = EngineFrame::empty(120.0, 80.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<html><body style='margin:0'><div id='spinner' style='width:38px;height:38px'></div></body></html>"#);
        frame.finish_loading();
        assert!(frame.update_frame());
        let id = frame.doc.get_element_by_id("spinner").unwrap();
        let svg = br##"<svg width="38" height="38" stroke="#fff"><path d="M36 18c0-9.94-8.06-18-18-18"><animateTransform attributeName="transform" dur="1s" from="0 18 18" repeatCount="indefinite" to="360 18 18" type="rotate"/></path></svg>"##;
        let decoded = crate::images::decode_image_bytes_ex(svg).unwrap();
        let node = frame.doc.find_webcore_mut(id).unwrap();
        assert!(crate::images::set_decoded_bg_image_on_node(node, decoded));
        node.svg_background_sources[0].start_time = Some(std::time::Instant::now()
            - std::time::Duration::from_millis(250));
        frame.doc.needs_animation_frame = true;
        let generation = frame.doc.layout_generation;
        let update = frame.update_frame_detailed();
        assert!(update.changed);
        assert!(!update.rebuild_display_list && update.paint_only_display_list_rebuild);
        assert_eq!(update.paint_rects.len(), 1);
        assert_eq!(update.paint_rects[0].w, 38.0);
        assert_eq!(update.paint_rects[0].h, 38.0);
        assert_eq!(frame.doc.layout_generation, generation);
        assert!(frame.has_animations());
    }

    #[test]
    fn offscreen_svg_animation_keeps_time_without_repainting_viewport() {
        let mut frame = EngineFrame::empty(120.0, 80.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html><body><div style="height:3000px"></div><svg width="20" height="20" viewBox="0 0 20 20"><rect width="20" height="20" fill="red"><animate attributeName="fill" from="red" to="blue" dur="2s" repeatCount="indefinite"/></rect></svg></body></html>"#,
        );
        frame.finish_loading();
        assert!(frame.update_frame());
        frame.doc.needs_animation_frame = true;
        std::thread::sleep(std::time::Duration::from_millis(20));

        let update = frame.update_frame_detailed();
        assert!(
            !update.changed,
            "offscreen SVG samples are not visible damage"
        );
        assert!(
            !frame.has_animations(),
            "an offscreen-only SVG must not keep the frame clock awake"
        );
        assert!(
            !frame.needs_render(),
            "offscreen SVG has no pending frame work"
        );

        let svg_id = frame.doc.query_selector("svg").unwrap();
        frame
            .doc
            .get_box_by_id_mut(svg_id)
            .unwrap()
            .svg_animation_start_time =
            Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
        frame.scroll_to(0.0, 3000.0);
        assert!(frame.update_frame());
        let fill = &frame
            .doc
            .find_webcore(svg_id)
            .unwrap()
            .svg_animation_overrides[0]
            .2;
        let red = fill
            .strip_prefix("rgba(")
            .and_then(|value| value.split(',').next())
            .and_then(|value| value.parse::<u8>().ok())
            .expect("sampled SVG fill color");
        assert!(
            (110..=145).contains(&red),
            "SVG should resume near its midpoint: {fill}"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        let update = frame.update_frame_detailed();
        assert!(
            update.changed,
            "the SVG must repaint after entering the viewport"
        );
        assert!(!update.paint_rects.is_empty());
    }

    #[test]
    fn streaming_frame_ticks_media_playback() {
        let mut frame = EngineFrame::empty(320.0, 180.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html><body><video id="movie" width="320" height="180" src="queued-frames" preload="none" data-duration="10"></video></body></html>"#,
        );
        frame.finish_loading();
        assert!(frame.update_frame(), "initial streamed video should paint");

        let video = frame
            .doc
            .get_element_by_id("movie")
            .expect("streamed video element");
        assert!(frame.doc.media_play(video));
        // Supply frames directly; this test has no decoder or network clock.
        let frames = [0.0, 0.1, 5.0].into_iter().enumerate().map(|(index, timestamp)| {
            crate::video::backend::VideoFrame {
                presentation_size: None,
                width: 1,
                height: 1,
                rgba: std::sync::Arc::new(vec![index as u8 * 80, 0, 0, 255]),
                timestamp,
            }
        }).collect();
        assert!(frame.doc.media_queue_video_frames(video, frames));
        let start = std::time::Instant::now() - std::time::Duration::from_millis(250);
        frame.doc.media_states.get_mut(&video).unwrap().last_tick = Some(start);
        frame.doc.needs_animation_frame = true;

        frame.update_frame_detailed();
        assert!(
            frame.doc.media_current_time(video).unwrap() >= 0.1,
            "streamed frame loop should advance media time"
        );
        assert!(
            frame.doc.find_webcore(video).unwrap().image_data.as_ref().unwrap()[0] >= 80,
            "streamed frame loop should present a queued frame"
        );
        assert!(
            frame.doc.needs_animation_frame,
            "playing media should keep the browser frame clock alive"
        );
    }

    #[test]
    fn offscreen_media_uses_background_clock_until_a_visible_frame_is_ready() {
        let doc = crate::html::parse_html("<video id='clip' src='clip.mp4'></video>");
        let mut frame = EngineFrame::new(doc, 320.0, 180.0);
        let id = frame.doc.get_element_by_id("clip").unwrap();
        assert!(frame.doc.media_play(id));
        assert!(frame.media_only_idle());

        frame.doc.get_box_by_id_mut(id).unwrap().layout.border_rect =
            Rect::new(0.0, 0.0, 80.0, 60.0);
        frame
            .doc
            .media_states
            .get_mut(&id)
            .unwrap()
            .pending_video_frames
            .push_back(crate::video::backend::VideoFrame {
                presentation_size: None,
                width: 1,
                height: 1,
                rgba: std::sync::Arc::new(vec![255, 0, 0, 255]),
                timestamp: 0.0,
            });
        assert!(!frame.media_only_idle());
    }

    #[test]
    fn streaming_first_paint_keeps_ua_blocks_and_element_inline_styles() {
        let mut frame = EngineFrame::empty(640.0, 240.0);
        frame.start_streaming("https://first-paint.test/");
        frame.feed_html_chunk(br#"<!doctype html><body><p id=first style="font-size:24px;color:red">First paragraph</p><p id=second>Second paragraph</p>"#);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !frame.first_paint_done {
            assert!(std::time::Instant::now() < deadline, "streamed body never painted");
            frame.update_frame();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(!frame.html_stream_complete, "this must be a partial-document paint");
        let first = frame.doc.get_node(frame.doc.get_element_by_id("first").unwrap()).unwrap();
        let second = frame.doc.get_node(frame.doc.get_element_by_id("second").unwrap()).unwrap();
        assert_eq!(first.style.box_.display, crate::types::Display::Block);
        assert_eq!(second.style.box_.display, crate::types::Display::Block);
        assert_eq!(first.style.text.color, crate::types::Color::rgb(255, 0, 0));
        let initial_font = crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX;
        assert_eq!(first.style.font_size_px(initial_font, initial_font), 24.0);
        assert!(second.layout.border_rect.y >= first.layout.border_rect.y + first.layout.border_rect.h);
    }

    #[test]
    fn streaming_frame_applies_descendant_class_rules_after_inline_style() {
        let mut frame = EngineFrame::empty(640.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<html><body>
            <div class="matin-breaking-news ">
              <div class="css-ticker"><ul id="ticker"><li>One</li></ul></div>
            </div>
            <style>
              .matin-breaking-news { background-color: #c0000f; }
              .matin-breaking-news .css-ticker ul { display: inline-block; }
            </style>
            </body></html>"#,
        );
        frame.finish_loading();
        assert!(
            frame.update_frame(),
            "streamed inline CSS should trigger layout"
        );

        let banner = frame
            .doc
            .query_selector(".matin-breaking-news")
            .and_then(|id| frame.doc.get_node(id))
            .expect("banner");
        assert_eq!(
            banner.style.background.background_color,
            crate::types::Color::rgba(192, 0, 15, 255)
        );

        let ticker = frame
            .doc
            .get_element_by_id("ticker")
            .and_then(|id| frame.doc.get_node(id))
            .expect("ticker");
        assert_eq!(ticker.style.box_.display, crate::types::Display::InlineBlock);
    }

    #[test]
    fn streaming_image_selection_preserves_known_device_pixel_ratio() {
        let mut frame = EngineFrame::empty(800.0, 600.0);
        frame.set_device_pixel_ratio(2.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<body><img id=plain src="fallback.png" srcset="one.png 1x, two.png 2x"><picture><source srcset="picture-one.png 1x, picture-two.png 2x"><img id=picture src="fallback.png"></picture>"#);
        assert_eq!(frame.doc.device_pixel_ratio, 2.0);
        for (id, expected) in [("plain", "two.png"), ("picture", "picture-two.png")] {
            let node = frame.doc.get_node(frame.doc.get_element_by_id(id).unwrap()).unwrap();
            assert_eq!(node.resolved_src, format!("https://example.test/{expected}"));
        }
        frame.start_streaming("https://example.test/redirected/");
        assert_eq!(frame.doc.device_pixel_ratio, 2.0);
    }

    #[test]
    fn streamed_picture_fallback_readiness_fresh_stream_queues_before_geometry() {
        for dpr in [1.0, 2.0] {
            for (case, sources, img_candidates, selected) in [
                (0, "", "", "fallback.png"),
                (1, "<source media='(min-width:9999px)' srcset='unused.png'>", "", "fallback.png"),
                (2, "<source type='image/not-supported' srcset='unused.png'>", "", "fallback.png"),
                (3, "<source src='unused.png'>", "", "fallback.png"),
                (4, "<source srcset=''>", "srcset='fallback.png 1x, large.png 2x'",
                    if dpr == 1.0 { "fallback.png" } else { "large.png" }),
                (5, "<source srcset='chosen.png'>", "srcset='fallback.png 1x, large.png 2x'", "chosen.png"),
            ] {
                let base = format!("https://fresh-picture-ready.test/{case}/{dpr}/");
                let pixels = std::sync::Arc::new(vec![120, 20, 80, 255]);
                // Every candidate is ready; even a selection regression cannot
                // initiate network IO. Results still use the real owned channel.
                for name in ["fallback.png", "large.png", "chosen.png", "unused.png"] {
                    let data = pixels.clone();
                    let loader = move |_: &str| -> Result<crate::html::DecodedImage, String> {
                        Ok(crate::html::DecodedImage::Raster(data.clone(), 1, 1))
                    };
                    assert!(crate::cached_decoded_image_result(&format!("{base}{name}"), Some(&loader)).is_ok());
                }
                let mut frame = EngineFrame::empty(320.0, 160.0);
                frame.set_device_pixel_ratio(dpr);
                frame.start_streaming(&base);
                // Insert the image in its own chunk: source discovery must not
                // depend on picture close, EOF, cascade or geometry publication.
                frame.feed_html_chunk(format!("<body><picture>{sources}").as_bytes());
                assert!(frame.scheduled_images.is_empty());
                frame.feed_html_chunk(format!(
                    "<img id=image src='fallback.png' {img_candidates} width=50 height=240>"
                ).as_bytes());
                let id = frame.doc.get_element_by_id("image").unwrap();
                let image = frame.doc.get_node(id).unwrap();
                let expected = format!("{base}{selected}");
                assert_eq!(image.resolved_src, expected, "case={case} DPR={dpr}");
                assert_eq!(image.attributes.get("src").map(String::as_str), Some("fallback.png"));
                assert_eq!((image.image_width, image.image_height), (0, 0));
                assert!(image.image_data.is_none(), "delivery must not bypass canonical installation");
                assert_eq!(frame.doc.layout_generation, 0);
                assert!(frame.scheduled_images.contains(&format!("Element:#{id}:{expected}")));
                let result = frame.doc.pending_images.as_ref().unwrap().try_recv()
                    .expect("ready selected result must be queued before geometry");
                assert!(matches!(result, crate::types::PendingImageResult::Loaded {
                    node_id, target: crate::types::PendingImageTarget::Element, url,
                    decoded: crate::html::DecodedImage::Raster(ref data, 1, 1), ..
                } if node_id == id && url == expected && std::sync::Arc::ptr_eq(data, &pixels)),
                    "first result is selected image, not authored fallback: case={case} DPR={dpr}");
                assert_eq!(frame.doc.images_in_flight.load(std::sync::atomic::Ordering::SeqCst), 0);
            }
        }
    }

    #[test]
    fn streamed_picture_fallback_readiness_source_selection_before_geometry() {
        for dpr in [1.0, 2.0] {
            for (sources, candidates, expected, selected_dimensions) in [
                ("", "", "fallback.png", false),
                ("<source media='(min-width:9999px)' srcset='unused.png'>", "", "fallback.png", false),
                ("<source type='image/not-supported' srcset='unused.png'>", "", "fallback.png", false),
                ("<source src='unused.png'>", "", "fallback.png", false),
                ("<source srcset=''>", "srcset='fallback.png 1x, large.png 2x'",
                    if dpr == 1.0 { "fallback.png" } else { "large.png" }, false),
                ("<source srcset='chosen.png' width=120 height=40>", "srcset='fallback.png 1x, large.png 2x'",
                    "chosen.png", true),
            ] {
                let mut frame = EngineFrame::new(crate::html::parse_html_with_base(&format!(
                    "<body><picture>{sources}<img id=image src='fallback.png' {candidates} width=50 height=240></picture>"
                ), "https://picture-fallback.test/"), 320.0, 160.0);
                frame.doc.device_pixel_ratio = dpr;
                frame.doc.rebuild_node_index();
                let id = frame.doc.get_element_by_id("image").unwrap();
                let path: Vec<_> = frame.doc.node_index[&id].iter().map(|step| *step as usize).collect();
                frame.resolve_streamed_image_source(&path);
                let image = frame.doc.get_node(id).unwrap();
                assert_eq!(image.resolved_src, format!("https://picture-fallback.test/{expected}"),
                    "DPR={dpr} sources={sources:?}");
                assert_eq!(image.attributes.get("src").map(String::as_str), Some("fallback.png"));
                assert_eq!(image.selected_source_dimensions.is_some(), selected_dimensions);
                assert_eq!(frame.doc.layout_generation, 0);
            }
        }
    }

    #[test]
    fn streamed_picture_fallback_readiness_pending_then_metadata_exact_canonical_dpr() {
        fn rectangles(frame: &EngineFrame) -> Vec<crate::types::Rect> {
            ["row", "mark", "picture", "image", "content"].iter().map(|name| {
                let id = frame.doc.get_element_by_id(name).unwrap();
                frame.doc.get_node(id).unwrap().layout.border_rect
            }).collect()
        }
        for dpr in [1.0, 2.0] {
            let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
            let mut frame = EngineFrame::new(crate::parse_html(
                "<!doctype html><style>body{margin:0;background:white}#row{display:flex;height:32px}\
                 #mark{width:fit-content;overflow:hidden;position:relative}\
                 #mark,#mark picture{display:flex;align-items:center;height:32px}\
                 #mark picture{width:auto}#mark img{display:block;width:auto;height:32px;max-height:32px;max-width:150px;object-fit:contain}\
                 #content{height:16px;background:#19b969}</style><body><header id=row><a id=mark><picture id=picture>\
                 <img id=image src='https://picture-fallback.test/held.png' width=50 height=240></picture></a></header><main id=content></main>"
            ), 320.0, 160.0);
            frame.engine.font_system = Some(&mut fonts);
            frame.doc.device_pixel_ratio = dpr;
            frame.doc.rebuild_node_index();
            let id = frame.doc.get_element_by_id("image").unwrap();
            let path: Vec<_> = frame.doc.node_index[&id].iter().map(|step| *step as usize).collect();
            frame.resolve_streamed_image_source(&path);
            let source = "https://picture-fallback.test/held.png";
            // Model an already admitted request whose producer has not supplied
            // metadata. Keep the real result channel empty; perform no network IO.
            let (tx, rx) = std::sync::mpsc::sync_channel(4);
            frame.image_tx = Some(tx.clone());
            frame.doc.pending_images = Some(rx);
            frame.doc.images_in_flight.store(1, std::sync::atomic::Ordering::SeqCst);
            frame.scheduled_images.insert(format!("Element:#{id}:{source}"));
            assert!(frame.update_frame());
            assert!(frame.doc.pending_images.is_some());
            assert!(frame.has_committed_body_layout(), "{}", frame.page_reuse_idle_diagnostic());
            assert!(!frame.doc.has_dirty_layout());
            let image = frame.doc.get_node(id).unwrap();
            assert_eq!(image.resolved_src, source);
            assert_eq!((image.image_width, image.image_height), (0, 0));
            let before = rectangles(&frame);
            let generation = frame.doc.layout_generation;
            tx.send(crate::types::PendingImageResult::Dimensions {
                node_id: id, path, target: crate::types::PendingImageTarget::Element,
                url: source.into(), width: 240, height: 50,
            }).unwrap();
            assert!(frame.update_frame(), "real metadata must still cause an update");
            assert!(frame.doc.layout_generation > generation);
            assert!(frame.has_committed_body_layout());
            assert_ne!(rectangles(&frame), before, "auto intrinsic ratio must consume metadata");
            let image = frame.doc.get_node(id).unwrap();
            assert_eq!((image.image_width, image.image_height), (240, 50));
            assert!(!image.layout.intrinsic_dirty && !image.layout.layout_dirty);

            let mut cold_fonts = crate::layout::inline_layout::cache_test_font_system(false);
            let mut cold = EngineFrame::new(frame.doc.clone(), 320.0, 160.0);
            cold.engine.font_system = Some(&mut cold_fonts);
            cold.scheduled_images.insert(format!("Element:#{id}:{source}"));
            assert!(cold.update_frame());
            assert_eq!(rectangles(&frame), rectangles(&cold));
            for name in ["row", "mark", "picture", "image", "content"] {
                let id = frame.doc.get_element_by_id(name).unwrap();
                assert_eq!(frame.doc.get_node(id).unwrap().style, cold.doc.get_node(id).unwrap().style,
                    "semantic style DPR={dpr} id={name}");
            }
            let mut renderer = crate::renderer::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut cold_renderer = crate::renderer::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            let mut pixels = tiny_skia::Pixmap::new((320.0 * dpr) as u32, (160.0 * dpr) as u32).unwrap();
            let mut expected = pixels.clone();
            renderer.render_in_viewport(&mut frame.doc, &mut pixels, dpr, Some((320.0, 160.0)));
            cold_renderer.render_in_viewport(&mut cold.doc, &mut expected, dpr, Some((320.0, 160.0)));
            assert!(pixels.data() == expected.data(), "canonical exact DPR={dpr}");
        }
    }

    #[test]
    fn streaming_frame_resolves_normalized_srcset_candidate_before_layout() {
        let mut frame = EngineFrame::empty(800.0, 600.0);
        frame.start_streaming("https://example.test/news/");
        frame.feed_html_chunk(
            br#"<body><img src="small.webp" srcset="small.webp 320w, large.webp 900w" sizes="700px">"#,
        );

        let img = frame.doc.query_selector("img").unwrap();
        let img = frame.doc.get_node(img).unwrap();
        assert_eq!(img.resolved_src, "https://example.test/news/large.webp");
        let id = img.node_id;
        assert_eq!(frame.doc.layout_generation, 0);
        assert_eq!(frame.scheduled_images.len(), 2);
        assert!(frame.scheduled_images.contains(&format!("Element:#{id}:https://example.test/news/large.webp")));
        assert!(frame.scheduled_images.contains(&format!("ElementFallback:#{id}:https://example.test/news/small.webp")));
    }

    #[test]
    fn streaming_frame_promotes_data_src_image_before_layout() {
        let mut frame = EngineFrame::empty(800.0, 600.0);
        frame.start_streaming("https://example.test/news/");
        frame.feed_html_chunk(
            // HTML's lazy-load gate returns false when scripting is disabled.
            br#"<body><img loading="lazy" data-src="post.webp" width="320" height="180">"#,
        );

        let img = frame.doc.query_selector("img").unwrap();
        let img = frame.doc.get_node(img).unwrap();
        assert_eq!(img.resolved_src, "https://example.test/news/post.webp");
        assert_eq!(img.attributes.get("loading").map(String::as_str), Some("lazy"));
        let mut hinted_style = (*img.style).clone();
        crate::html::apply_replaced_dimension_hints(&mut hinted_style, img);
        assert_eq!(hinted_style.box_.width, CssLength::Px(320.0));
        assert_eq!(hinted_style.box_.height, CssLength::Px(180.0));
        let id = img.node_id;
        assert_eq!(frame.doc.layout_generation, 0);
        assert_eq!(frame.scheduled_images.len(), 1);
        assert!(frame.scheduled_images.contains(&format!("Element:#{id}:https://example.test/news/post.webp")));
    }

    #[test]
    fn streaming_frame_recascades_after_checked_state_change() {
        let mut frame = EngineFrame::empty(400.0, 300.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<style>
            @media screen {
              .vector-dropdown .vector-dropdown-content {
                opacity: 0;
                visibility: hidden;
                height: 0;
                overflow: hidden auto;
              }
              .vector-dropdown .vector-dropdown-checkbox:checked ~ .vector-dropdown-content {
                opacity: 1;
                visibility: visible;
                height: auto;
              }
            }
            </style>
            <div class="vector-dropdown">
              <input id="toggle" class="vector-dropdown-checkbox" type="checkbox"
                     style="position:absolute;left:0;top:0;width:24px;height:24px;opacity:0">
              <label for="toggle" style="display:block;width:24px;height:24px">menu</label>
              <div id="menu" class="vector-dropdown-content">open</div>
            </div>"#,
        );
        frame.finish_loading();
        frame.update_frame();

        frame.mouse_event(crate::dom::HtmlEventType::MouseDown, (12.0, 12.0), 0);
        frame.mouse_event(crate::dom::HtmlEventType::MouseUp, (12.0, 12.0), 0);
        frame.update_frame();

        let menu = frame.doc.query_selector("#menu").unwrap();
        let menu = frame.doc.get_node(menu).unwrap();
        assert_eq!(menu.style.effects.opacity, 1.0);
        assert!(menu.style.text.visibility);
        assert!(menu.style.box_.height.is_auto());
    }

    #[test]
    fn streaming_frame_promotes_data_srcset_candidate_before_layout() {
        let mut frame = EngineFrame::empty(800.0, 600.0);
        frame.start_streaming("https://example.test/news/");
        frame.feed_html_chunk(
            br#"<body><img data-src="tiny.webp" data-srcset="tiny.webp 320w, hero.webp 900w" sizes="700px">"#,
        );

        let img = frame.doc.query_selector("img").unwrap();
        let img = frame.doc.get_node(img).unwrap();
        assert_eq!(img.resolved_src, "https://example.test/news/hero.webp");
        let id = img.node_id;
        assert_eq!(frame.doc.layout_generation, 0);
        assert_eq!(frame.scheduled_images.len(), 2);
        assert!(frame.scheduled_images.contains(&format!("Element:#{id}:https://example.test/news/hero.webp")));
        assert!(frame.scheduled_images.contains(&format!("ElementFallback:#{id}:https://example.test/news/tiny.webp")));
    }

    #[test]
    fn final_image_sweep_schedules_lazy_srcset_without_src() {
        let mut frame = EngineFrame::empty(800.0, 600.0);
        frame.start_streaming("https://example.test/news/");
        let body = frame.doc.create_element("body");
        frame.doc.append_child(frame.doc.root.node_id, body);
        let img = frame.doc.create_element("img");
        frame.doc.append_child(body, img);
        frame
            .doc
            .set_attribute(img, "data-srcset", "tiny.webp 320w, hero.webp 900w");
        frame.doc.set_attribute(img, "sizes", "700px");

        frame.schedule_unscheduled_document_images();

        assert!(
            frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("https://example.test/news/hero.webp")),
            "final image sweep should not miss lazy responsive images with no src"
        );
    }

    #[test]
    fn post_layout_image_sweep_loads_zero_size_intrinsic_image() {
        use base64::Engine;
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            1, 1, image::Rgba([255, 0, 0, 255]),
        ))
        .write_to(&mut encoded, image::ImageFormat::Png)
        .unwrap();
        let source = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(encoded.into_inner()));
        assert!(crate::cached_decoded_image_result(&source, None).is_ok());
        let html = format!("<style>body{{display:flex;align-items:center;justify-content:center}}img{{display:block;max-width:100vw;max-height:100vh}}</style><body><img id=\"photo\" src=\"{source}\">");
        // Start without the streaming discovery sweep, which intentionally
        // schedules this image before geometry is available.
        let mut frame = EngineFrame::new(crate::parse_html(&html), 800.0, 600.0);
        frame.doc.base_url = "https://example.test/photo.png".into();
        assert!(frame.scheduled_images.is_empty());
        let image = crate::dom::query_selector_mut(&mut frame.doc.root, "#photo").unwrap();
        image.layout.border_rect.w = 0.0;
        image.layout.border_rect.h = 0.0;
        image.layout.last_containing_width = 800.0;
        frame.schedule_unscheduled_document_images();
        assert!(frame.scheduled_images.iter().any(|key| key.contains("data:image/png")));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            frame.update_frame();
            let image = crate::dom::query_selector(&frame.doc.root, "#photo").unwrap();
            if image.image_data.is_some() {
                assert_eq!((image.image_width, image.image_height), (1, 1));
                assert!(image.layout.border_rect.w > 0.0);
                assert!(image.layout.border_rect.h > 0.0);
                break;
            }
            assert!(std::time::Instant::now() < deadline, "intrinsic image never decoded: {:?}", frame.doc.image_load_errors);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn streamed_image_discovery_schedules_fallback_before_eof_and_after_candidate_failure() {
        let mut frame = EngineFrame::empty(800.0, 600.0);
        frame.start_streaming("https://example.test/news/");
        frame.feed_html_chunk(b"<body><img id=photo src='saved.png' srcset='/missing.png 2x'>");
        assert!(!frame.html_stream_complete);
        let image = crate::dom::query_selector(&frame.doc.root, "#photo").unwrap();
        let id = image.node_id;
        assert!(frame.scheduled_images.iter().any(|key|
            key.starts_with(&format!("ElementFallback:#{id}:")) && key.ends_with("/news/saved.png")));
        // The final sweep must also discover a fallback if a preferred request
        // has already failed and no streaming fallback key was present.
        frame.scheduled_images.clear();
        let image = frame.doc.find_webcore_mut(id).unwrap();
        let selected = image.resolved_src.clone();
        image.fail_native_image_request(&selected);
        image.image_load_failed = true;
        assert!(!image.native_image_needs_request());
        frame.schedule_unscheduled_document_images();
        assert!(frame.scheduled_images.iter().any(|key|
            key.starts_with(&format!("ElementFallback:#{id}:")) && key.ends_with("/news/saved.png")));
        assert!(!frame.scheduled_images.iter().any(|key| key.starts_with(&format!("Element:#{id}:"))),
            "terminal preferred request must not be rescheduled");
    }

    #[test]
    fn streamed_image_discovery_schedules_before_eof_and_geometry() {
        let mut frame = EngineFrame::empty(800.0, 600.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(b"<body><img id=photo src='data:image/png;base64,invalid'>");
        assert!(!frame.html_stream_complete);
        let image = crate::dom::query_selector(&frame.doc.root, "#photo").unwrap();
        assert_eq!((image.layout.border_rect.w, image.layout.border_rect.h), (0.0, 0.0));
        assert!(frame.scheduled_images.iter().any(|key| key.contains("data:image/png")),
            "resource discovery must not wait for EOF or geometry");
    }

    #[test]
    fn final_image_sweep_skips_display_none_images() {
        let mut frame = EngineFrame::empty(800.0, 600.0);
        frame.start_streaming("https://example.test/news/");
        let body = frame.doc.create_element("body");
        frame.doc.append_child(frame.doc.root.node_id, body);
        let img = frame.doc.create_element("img");
        frame.doc.append_child(body, img);
        frame.doc.set_attribute(img, "src", "hidden-large.webp");
        if let Some(node) = frame.doc.find_webcore_mut(img) {
            std::sync::Arc::make_mut(&mut node.style).box_.display = crate::types::Display::None;
        }

        frame.schedule_unscheduled_document_images();

        assert!(
            frame.scheduled_images.is_empty(),
            "display:none images should not be fetched and decoded by the layout-aware sweep"
        );
    }

    #[test]
    fn final_image_sweep_keeps_img_source_when_picture_candidate_is_selected() {
        let mut frame = EngineFrame::empty(800.0, 600.0);
        frame.start_streaming("https://example.test/news/");
        let picture = frame.doc.create_element("picture");
        frame.doc.append_child(frame.doc.root.node_id, picture);
        let source = frame.doc.create_element("source");
        frame.doc.append_child(picture, source);
        frame.doc.set_attribute(source, "srcset", "../selected-photo.webp");
        let img = frame.doc.create_element("img");
        frame.doc.append_child(picture, img);
        frame.doc.set_attribute(img, "src", "saved-photo.jpg");

        frame.schedule_unscheduled_document_images();

        assert_eq!(frame.doc.find_webcore(img).unwrap().resolved_src,
            "https://example.test/selected-photo.webp");
        assert_eq!(frame.doc.get_attribute(img, "src").as_deref(), Some("saved-photo.jpg"));
        assert!(
            frame
                .scheduled_images
                .iter()
                .any(|key| { key.contains("Element:#") && key.contains("selected-photo.webp") })
        );
        assert!(
            frame.scheduled_images.iter().any(|key| {
                key.contains("ElementFallback:#") && key.contains("saved-photo.jpg")
            })
        );
    }

    #[test]
    fn post_layout_image_sweep_respects_cascaded_css_display_none() {
        let doc = crate::parse_html(
            r#"<style>.hidden-image{display:none}</style><body><img class="hidden-image" src="hidden-large.webp" width="1200" height="800">"#,
        );
        let mut frame = EngineFrame::new(doc, 800.0, 600.0);
        frame.doc.base_url = "https://example.test/news/".into();
        frame.engine.layout(&mut frame.doc, 800.0);
        assert_eq!(crate::dom::query_selector(&frame.doc.root, "img").unwrap().style.box_.display,
            crate::types::Display::None);
        assert!(frame.scheduled_images.is_empty());
        frame.schedule_unscheduled_document_images();

        assert!(
            frame.scheduled_images.is_empty(),
            "images hidden by streamed CSS should not be queued after layout"
        );
    }

    #[test]
    fn post_layout_image_sweep_schedules_visible_svg_with_auto_height() {
        let mut frame = EngineFrame::empty(800.0, 600.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<style>.brand{display:block;width:240px;height:auto}</style><body><img class="brand" src="/brand.svg">"#,
        );
        frame.finish_loading();
        frame.update_frame();

        assert!(
            frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("https://example.test/brand.svg")),
            "visible SVG images with auto height must be fetched for intrinsic sizing"
        );
    }

    #[test]
    fn post_layout_image_sweep_schedules_visible_raster_with_auto_height() {
        let mut frame = EngineFrame::empty(800.0, 600.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br#"<style>.hero{display:block;width:240px;height:auto}</style><body><img class="hero" src="/hero.png">"#,
        );
        frame.finish_loading();
        frame.update_frame();

        assert!(
            frame
                .scheduled_images
                .iter()
                .any(|key| key.contains("https://example.test/hero.png")),
            "visible raster images with auto height must be fetched for intrinsic sizing"
        );
    }

    #[test]
    fn streaming_svg_definition_paths_and_presentation_cascade_survive_chunks() {
        let mut frame = EngineFrame::empty(100.0, 100.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<!doctype html><body><svg width='20' height='20'><defs><filter id='f'><feFlood id='ink' flood-color='blue' flood-opacity='.25'/>"#);
        frame.update_frame();
        let ink = frame.doc.get_element_by_id("ink").unwrap();
        assert_eq!(frame.doc.get_node(ink).unwrap().svg_tree_path.as_deref(), Some(&[0, 0, 0][..]));
        assert_eq!(frame.doc.computed_style_property_current(ink, "flood-color"), "rgb(0, 0, 255)");
        assert_eq!(frame.doc.computed_style_property_current(ink, "flood-opacity"), "0.25");
        frame.feed_html_chunk(br#"</filter></defs>text<rect id='paint' width='20' height='20' filter='url(#f)'/></svg>"#);
        frame.update_frame();
        assert_eq!(frame.doc.get_element_by_id("ink"), Some(ink));
        assert_eq!(frame.doc.get_node(ink).unwrap().svg_tree_path.as_deref(), Some(&[0, 0, 0][..]));
        assert_eq!(frame.doc.computed_style_property_current(ink, "flood-color"), "rgb(0, 0, 255)");
        let paint = frame.doc.get_element_by_id("paint").unwrap();
        assert_eq!(frame.doc.get_node(paint).unwrap().svg_tree_path.as_deref(), Some(&[1][..]));
    }

    #[test]
    fn streaming_svg_dash_cascade_updates_before_document_completion() {
        let mut frame = EngineFrame::empty(100.0, 100.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<!doctype html><body><svg width='100' height='100'><g stroke-dasharray='10 20' stroke-dashoffset='5'><path id='dash' d='M0 50H100' stroke='black'/></g></svg>"#);
        frame.update_frame();
        let dash = frame.doc.get_element_by_id("dash").unwrap();
        assert_eq!(frame.doc.computed_style_property_current(dash, "stroke-dasharray"), "10px, 20px");
        assert_eq!(frame.doc.computed_style_property_current(dash, "stroke-dashoffset"), "5px");
        frame.feed_html_chunk(br#"<style>#dash{--pattern:2px 4%;stroke-dasharray:var(--pattern);stroke-dashoffset:3px}</style>"#);
        frame.update_frame();
        assert_eq!(frame.doc.get_element_by_id("dash"), Some(dash));
        assert_eq!(frame.doc.computed_style_property_current(dash, "stroke-dasharray"), "2px, 4%");
        assert_eq!(frame.doc.computed_style_property_current(dash, "stroke-dashoffset"), "3px");
    }

    #[test]
    fn streaming_variation_weight_updates_used_paint_without_mutating_font_weight() {
        use crate::renderer::display_list::PaintCmd;
        let mut frame = EngineFrame::empty(320.0, 100.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<style>#label{font-weight:300;font-variation-settings:'wght' 400}</style><body><p id='label'>Streaming weight</p>"#);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("label").unwrap();
        let used_weight = |frame: &EngineFrame| {
            let list = crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 320.0, 100.0);
            list.commands.iter().find_map(|command| match command {
                PaintCmd::Text { text, font_weight, .. } if text.contains("Streaming") => Some(*font_weight),
                _ => None,
            }).unwrap()
        };
        assert_eq!(used_weight(&frame), 400);
        frame.feed_html_chunk(br#"<style>#label{font-variation-settings:'wght' 650}</style>"#);
        frame.update_frame();
        assert_eq!(frame.doc.get_element_by_id("label"), Some(id));
        assert_eq!(frame.doc.computed_style_property_current(id, "font-weight"), "300");
        assert_eq!(used_weight(&frame), 650);
    }

    #[test]
    fn streaming_font_shorthand_rejects_partial_updates_and_accepts_complete_math() {
        let mut frame = EngineFrame::empty(320.0, 120.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<body><p id='label' style='font:italic 700 20px/28px serif'>Text</p>"#);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("label").unwrap();
        let font = |frame: &EngineFrame| {
            ["font-size", "font-weight", "font-style", "line-height", "font-family"]
                .map(|property| frame.doc.computed_style_property_current(id, property))
        };
        let before = font(&frame);
        frame.feed_html_chunk(br#"<style>#label{font:italic italic 12px monospace!important;font:12px/invalid serif!important}</style>"#);
        frame.update_frame();
        assert_eq!(frame.doc.get_element_by_id("label"), Some(id));
        assert_eq!(font(&frame), before);
        frame.feed_html_chunk(br#"<style>#label{font:bold calc(12px + 12px)/calc(1 + .5) monospace!important}</style>"#);
        frame.update_frame();
        assert_eq!(frame.doc.get_element_by_id("label"), Some(id));
        assert_eq!(frame.doc.computed_style_property_current(id, "font-size"), "24px");
        assert_eq!(frame.doc.computed_style_property_current(id, "font-family"), "monospace");
    }

    #[test]
    fn streaming_svg_font_hints_apply_and_yield_to_later_css() {
        let mut frame = EngineFrame::empty(240.0, 100.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<!doctype html><body><svg width='240' height='100' font-size='26' font-family='monospace'><text id='label' x='10' y='40' font-weight='700'>SVG</text></svg>"#);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("label").unwrap();
        assert_eq!(frame.doc.computed_style_property_current(id, "font-size"), "26px");
        assert_eq!(frame.doc.computed_style_property_current(id, "font-family"), "monospace");
        assert_eq!(frame.doc.computed_style_property_current(id, "font-weight"), "700");
        frame.feed_html_chunk(br#"<style>#label{font-size:18px;font-family:serif;font-weight:400}</style>"#);
        frame.update_frame();
        assert_eq!(frame.doc.get_element_by_id("label"), Some(id));
        assert_eq!(frame.doc.computed_style_property_current(id, "font-size"), "18px");
        assert_eq!(frame.doc.computed_style_property_current(id, "font-family"), "serif");
        assert_eq!(frame.doc.computed_style_property_current(id, "font-weight"), "400");
    }

    #[test]
    fn streaming_frame_materializes_inline_svg_after_full_subtree_arrives() {
        fn find_svg(node: &crate::types::WebCore) -> Option<&crate::types::WebCore> {
            if node.tag == "svg" {
                return Some(node);
            }
            node.children.iter().find_map(find_svg)
        }

        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br##"<html><body><svg width="16" height="16" viewBox="0 0 16 16"><path d="M0 0H16V16H0Z" fill="#6001d2"/></svg>"##,
        );
        frame.finish_loading();

        let svg = find_svg(&frame.doc.root).expect("streamed svg should be in the document");
        assert!(
            svg.svg_document.is_some(),
            "streamed inline SVG should be converted to the same renderable SVG document as the full parser"
        );
        assert_eq!(svg.svg_viewbox_w, 16.0);
        assert_eq!(svg.svg_viewbox_h, 16.0);
    }

    #[test]
    fn streaming_frame_paints_inline_svg_before_final_load() {
        let mut frame = EngineFrame::empty(64.0, 64.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(
            br##"<html><body style="margin:0"><svg width="16" height="16" viewBox="0 0 16 16"><path d="M0 0H16V16H0Z" fill="#6001d2"/></svg>"##,
        );

        assert!(
            frame.update_frame(),
            "streamed inline SVG insertion should schedule a paint"
        );
        let list =
            crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 64.0, 64.0);
        let image = list.commands.iter().find_map(|cmd| match cmd {
            crate::renderer::display_list::PaintCmd::Image {
                data: crate::renderer::display_list::ImageRef::Owned(data, w, h),
                ..
            } => Some((data.as_slice(), *w, *h)),
            crate::renderer::display_list::PaintCmd::Image {
                data: crate::renderer::display_list::ImageRef::Shared(data, w, h),
                ..
            } => Some((data.as_slice(), *w, *h)),
            _ => None,
        });
        let (data, w, h) = image.expect("streamed inline SVG should rasterize to an image command");
        assert_eq!((w, h), (16, 16));
        let idx = ((8 * w + 8) * 4) as usize;
        assert!(
            data[idx] > 70 && data[idx + 1] < 40 && data[idx + 2] > 150 && data[idx + 3] > 200,
            "center pixel should come from streamed inline SVG paint, got rgba({}, {}, {}, {})",
            data[idx],
            data[idx + 1],
            data[idx + 2],
            data[idx + 3]
        );
    }

    #[test]
    fn transform_only_frame_update_does_not_force_display_list_rebuild() {
        let mut frame = EngineFrame::empty(120.0, 80.0);
        frame.load_html("<div id='box' style='width:20px;height:20px'></div>");
        assert!(frame.update_frame_detailed().rebuild_display_list);

        let box_id = frame.doc.query_selector("#box").unwrap();
        frame.doc.animation_overrides.insert(
            box_id,
            vec![("transform".to_string(), "translateX(10px)".to_string())],
        );
        frame.needs_paint = true;

        let update = frame.update_frame_detailed();
        assert!(update.changed);
        assert!(
            !update.rebuild_display_list,
            "transform-only animation samples should reuse the retained display list"
        );
    }

    #[test]
    fn dom_text_mutation_relayouts_on_frame_update() {
        let mut frame = EngineFrame::empty(320.0, 240.0);
        frame.load_html("<div id='box' style='width:40px'>short</div>");
        assert!(frame.update_frame_detailed().rebuild_display_list);

        let box_id = frame.doc.query_selector("#box").unwrap();
        let old_height = frame
            .doc
            .find_webcore(box_id)
            .map(|node| node.layout.margin_rect.h)
            .unwrap();

        frame.doc.set_text_content(
            box_id,
            "this text is intentionally long enough to wrap onto several lines",
        );
        assert!(frame.doc.has_dirty_layout());

        let update = frame.update_frame_detailed();
        let new_height = frame
            .doc
            .find_webcore(box_id)
            .map(|node| node.layout.margin_rect.h)
            .unwrap();

        assert!(update.changed);
        assert!(update.rebuild_display_list);
        assert!(
            new_height > old_height,
            "dirty DOM text should relayout through the frame update path"
        );
    }
}

#[cfg(test)]
mod saved_page_animation_survey {
    use super::*;

    /// Per-frame work on a settled saved page while only its CSS animations run.
    #[test]
    #[ignore = "requires /Users/youness/www/html/websites/webex.html; diagnostic"]
    fn webex_animation_frames() {
        let Some(html) = crate::layout::viewport_first_survey::inline_site("webex.html") else { return; };
        let (width, height) = (1280.0, 800.0);
        let mut frame = EngineFrame::empty(width, height);
        frame.load_html(&html);
        for _ in 0..200 {
            frame.update_frame();
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        frame.enable_perf();
        let mut rows = Vec::new();
        for _ in 0..60 {
            std::thread::sleep(std::time::Duration::from_millis(16));
            let started = std::time::Instant::now();
            let update = frame.update_frame_detailed();
            let micros = started.elapsed().as_micros();
            let perf = frame.perf_counters();
            let painted: f32 = update.paint_rects.iter().map(|rect| rect.w * rect.h).sum::<f32>() / (width * height);
            rows.push((micros, update.changed, update.rebuild_display_list, update.paint_only_display_list_rebuild,
                painted, perf.cascade_ms, perf.layout_calls, perf.display_list_ms,
                update.animation_paint_damage.as_ref().map(Vec::len), frame.doc.animation_overrides.len()));
        }
        let mut times: Vec<_> = rows.iter().map(|row| row.0).collect();
        times.sort();
        println!("webex animation frames: median {} us, max {} us; full rebuilds {}, paint-only rebuilds {}, cascaded {}, laid out {}",
            times[times.len() / 2], times[times.len() - 1],
            rows.iter().filter(|row| row.2).count(), rows.iter().filter(|row| row.3).count(),
            rows.iter().filter(|row| row.5 > 0.0).count(), rows.iter().filter(|row| row.6 > 0).count());
        for row in rows.iter().take(8) {
            println!("  {} us changed:{} rebuild:{} paint_only:{} painted:{:.3} cascade_ms:{:.2} layout_calls:{} display_list_ms:{:.2} damage:{:?} animated:{}",
                row.0, row.1, row.2, row.3, row.4, row.5, row.6, row.7, row.8, row.9);
        }
        // One style mutation that stops the marquee; the page must settle again.
        let track = frame.doc.query_selector(".cmp-cx-hero__logo-track").unwrap();
        frame.doc.set_style_property(track, "animation", "none");
        for step in 0..40 {
            std::thread::sleep(std::time::Duration::from_millis(16));
            let started = std::time::Instant::now();
            let update = frame.update_frame_detailed();
            let perf = frame.perf_counters();
            if step < 4 || step % 12 == 0 {
                println!("  paused frame {step}: {} us changed:{} rebuild:{} paint_only:{} paint_rects:{} cascade_ms:{:.2} layout_calls:{} damage:{:?} animated:{} needs_animation_frame:{}",
                    started.elapsed().as_micros(), update.changed, update.rebuild_display_list,
                    update.paint_only_display_list_rebuild, update.paint_rects.len(), perf.cascade_ms,
                    perf.layout_calls, update.animation_paint_damage.as_ref().map(Vec::len),
                    frame.doc.animation_overrides.len(), frame.doc.needs_animation_frame);
            }
        }
    }
}
