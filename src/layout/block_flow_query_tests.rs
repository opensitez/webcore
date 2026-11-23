use super::*;
use super::super::inline_layout::{block_flow_query_probe::Scope, block_flow_wrapper_facts,
    wraps_nested_block_flow, wraps_only_block_flow};

fn bare(id: u32, display: Display) -> WebCore {
    let mut node = WebCore::new("span");
    node.node_id = id;
    std::sync::Arc::make_mut(&mut node.style).box_.display = display;
    node
}

fn classify(parent: &WebCore, old: bool) -> (bool, bool, usize, Vec<u32>) {
    let scope = Scope::enter(old);
    let engine = LayoutEngine::new();
    let mut retained = false;
    BLOCK_PARENT_FLOW_CLASSIFICATIONS.with(|calls| calls.set(0));
    let result = classify_block_child_flow(&engine, parent, &[0], &mut retained);
    (result, retained, BLOCK_PARENT_FLOW_CLASSIFICATIONS.with(|calls| calls.get()), scope.visits())
}

#[test]
fn block_flow_pair_exact_recursive_visits_positive_negative_nested_and_block_shortcircuit() {
    let mut positive = bare(2, Display::Inline);
    positive.children.push(bare(3, Display::Block));
    let mut parent = bare(1, Display::Block);
    parent.children.push(positive);
    assert_eq!(classify(&parent, false), (true, false, 0, vec![2]));
    assert_eq!(classify(&parent, true), (true, false, 0, vec![2, 2]));

    let mut negative = bare(6, Display::Inline);
    negative.text = "x".into();
    for id in (2..6).rev() {
        let mut wrapper = bare(id, Display::Inline);
        wrapper.children.push(negative);
        negative = wrapper;
    }
    parent.children[0] = negative;
    assert_eq!(classify(&parent, false), (false, false, 0, vec![2, 3, 4, 5, 6]));
    assert_eq!(classify(&parent, true),
        (false, false, 0, vec![2, 3, 4, 5, 6, 2, 3, 4, 5, 6]));

    let mut nested = bare(2, Display::Inline);
    let mut inner = bare(3, Display::Inline);
    inner.children.push(bare(4, Display::Block));
    nested.children.push(inner);
    parent.children[0] = nested;
    let expected = (true, false, 0, vec![2, 3, 3]);
    assert_eq!(classify(&parent, false), expected);
    assert_eq!(classify(&parent, true), expected);

    parent.children[0] = bare(2, Display::Block);
    assert_eq!(classify(&parent, false), (true, false, 0, vec![]));
    assert_eq!(classify(&parent, true), (true, false, 0, vec![]));
}

#[test]
fn block_flow_pair_parent_predicate_runs_in_original_order_even_when_only_is_false() {
    let mut parent = bare(1, Display::Inline);
    let mut child = bare(2, Display::Inline);
    child.text = "not block-only".into();
    std::sync::Arc::make_mut(&mut child.style).box_.position = Position::Absolute;
    parent.children.push(child);
    parent.children.push(bare(3, Display::Block));
    // The parent ignores the positioned child and proves true. Its retention
    // bookkeeping must still occur BEFORE the false child-only result is used.
    assert_eq!(classify(&parent, false), (false, true, 1, vec![2, 1]));
    assert_eq!(classify(&parent, true), (false, true, 1, vec![2, 1, 2]));

    parent.text = "parent rejects".into();
    parent.children[0].text.clear();
    parent.children[0].children.push(bare(4, Display::Block));
    assert_eq!(classify(&parent, false), (false, false, 1, vec![2, 1]));
    assert_eq!(classify(&parent, true), (false, false, 1, vec![2, 1]));
}

#[test]
fn block_flow_pair_tuple_keeps_original_first_query_then_child_any_trace() {
    for negative in [false, true] {
        let mut node = bare(1, Display::Inline);
        node.children.push(bare(2, Display::None));
        let mut inline = bare(3, Display::Inline);
        inline.children.push(bare(4, Display::Block));
        if negative { inline.text = "x".into(); }
        node.children.push(inline);
        let only = wraps_only_block_flow(&node);
        let old = {
            let scope = Scope::enter(true);
            let nested = wraps_only_block_flow(&node) && node.effective_children().iter().any(|child|
                child.used_display() == Display::Inline && wraps_only_block_flow(child));
            (nested, scope.visits())
        };
        let scope = Scope::enter(false);
        assert_eq!(block_flow_wrapper_facts(&node), (only, old.0));
        assert_eq!(scope.visits(), old.1);
        drop(scope);
        let scope = Scope::enter(false);
        assert_eq!(wraps_nested_block_flow(&node), old.0);
        assert_eq!(scope.visits(), old.1);
    }
}

fn geometry(doc: &Document) -> Vec<String> {
    let mut out = Vec::new();
    Document::walk_all(&doc.root, &mut |node| {
        let l = &node.layout;
        out.push(format!("{:?}", (
            (node.node_id, &node.tag, &node.text, &node.attributes, &node.style),
            [l.content_rect, l.padding_rect, l.border_rect, l.margin_rect].map(|r|
                [r.x, r.y, r.w, r.h].map(f32::to_bits)),
            [l.baseline, l.scroll_width, l.scroll_height, l.scroll_left, l.scroll_top,
                l.collapsed_margin_top, l.collapsed_margin_bottom].map(f32::to_bits),
            [l.abs_static_x, l.abs_static_y].map(|v| v.map(f32::to_bits)),
            (&l.box_fragments, &l.collapsed_border_segments, &l.inline_runs),
        )));
        for line in &l.line_cache {
            out.push(format!("{:?}", (
                (line.text_start, line.text_length, line.has_clamped_continuation),
                [line.x, line.y, line.width, line.height, line.ascent, line.descent,
                    line.extra_space_per_word, line.text_x_offset].map(f32::to_bits),
                line.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                &line.visual_segments,
            )));
        }
    });
    out
}

fn pixels(renderer: &mut crate::Renderer, doc: &mut Document, width: f32, scale: f32) -> Vec<u8> {
    let mut pixmap = tiny_skia::Pixmap::new((width * scale) as u32, (240.0 * scale) as u32).unwrap();
    renderer.invalidate_display_list();
    renderer.render(doc, &mut pixmap, scale);
    assert!(pixmap.data().chunks_exact(4).any(|p| p[3] != 0 && p[0] < 200),
        "fixture must paint visible non-white content");
    pixmap.data().to_vec()
}

fn source() -> &'static str {
    "<!doctype html><style>html{scrollbar-width:none}body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}\
    #host{position:relative;width:90%;padding:5px}span.wrap{display:inline}\
    .leaf{display:block;height:13px;background:#245789;margin:2px}\
    #inset{position:relative;left:3px;top:2px}#float{float:left;width:20px;height:15px;background:#912}\
    #probe{display:block}x-flow-probe{display:block}</style><main id=host>\
    <span class=wrap id=positive><div class=leaf></div></span>\
    <span class=wrap id=nested><span class=wrap><div class=leaf></div></span></span>\
    <div>before <span id=negative><span>inline rejection</span></span> after</div>\
    <div id=inset><span class=wrap><div class=leaf></div></span></div>\
    <div id=float></div><span class=wrap><div class=leaf></div></span>\
    <div style='clear:both'><x-flow-probe id=probe></x-flow-probe></div></main>"
}

#[test]
fn block_flow_pair_canonical_normalization_inset_resize_geometry_pixels_and_callback_order() {
    for scale in [1.0, 2.0] {
        let input = crate::parse_html(source());
        let mut renderer = Box::new(crate::Renderer::from_font_system(
            super::super::inline_layout::cache_test_font_system(false)));
        renderer.use_tiles = false;
        let mut runs = Vec::new();
        for old in [false, true] {
            let scope = Scope::enter(old);
            let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let measure_events = events.clone();
            let paint_events = events.clone();
            let mut doc = input.clone();
            // Clones omit the arena. Rebuild it before layout creates anonymous
            // wrappers, then capture the new canonical identities for mutation.
            crate::html::rebuild_arena_from_tree(&mut doc.arena, &mut doc.root);
            doc.rebuild_node_index();
            let inset_id = doc.get_element_by_id("inset").unwrap();
            let negative_id = doc.get_element_by_id("negative").unwrap();
            let mut engine = LayoutEngine::new();
            engine.font_system = Some(&mut renderer.font_system);
            engine.scale = scale;
            engine.viewport_h = 240.0;
            engine.component_registry.register("x-flow-probe", std::sync::Arc::new(move |node, width| {
                measure_events.lock().unwrap().push((0u8, node.node_id, [width.to_bits(), 0, 0, 0, 0]));
                (35.0, 11.0)
            }), std::sync::Arc::new(move |node, _, x, y, width, height, scale| {
                paint_events.lock().unwrap().push((1u8, node.node_id,
                    [x, y, width, height, scale].map(f32::to_bits)));
            }));
            renderer.component_registry = engine.component_registry.clone();
            let mut snapshots = Vec::new();
            for (pass, width) in [320.0, 180.0, 480.0].into_iter().enumerate() {
                if pass > 0 {
                    let inset = doc.arena.get_element_by_id(
                        crate::dom::arena::NodeId(doc.root.node_id), "inset").unwrap();
                    assert_eq!(inset.0, inset_id, "normalization must preserve authored ID");
                    assert_eq!(Some(inset.0), doc.get_element_by_id("inset"));
                    doc.set_attribute(inset.0, "style", if pass == 1 {
                        "position:relative;left:20%;top:5px"
                    } else { "position:relative;left:-3px;top:0" });
                    let negative = doc.arena.get_element_by_id(
                        crate::dom::arena::NodeId(doc.root.node_id), "negative").unwrap();
                    assert_eq!(negative.0, negative_id, "normalization must preserve authored ID");
                    assert_eq!(Some(negative.0), doc.get_element_by_id("negative"));
                    doc.set_attribute(negative.0, "style", if pass == 1 {
                        "display:inline;overflow:hidden"
                    } else { "display:inline" });
                }
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                engine.layout(&mut doc, width);
                snapshots.push((geometry(&doc), pixels(&mut renderer, &mut doc, width, scale)));
            }
            assert!(events.lock().unwrap().iter().any(|event| event.0 == 0), "measure callback required");
            assert!(events.lock().unwrap().iter().any(|event| event.0 == 1), "paint callback required");
            assert!(!scope.visits().is_empty(), "canonical layout must classify wrappers");
            runs.push((snapshots, events.lock().unwrap().clone()));
        }
        assert_eq!(runs[0], runs[1], "DPR={scale}: geometry, pixels and callback order");
    }
}

#[test]
fn block_flow_pair_actual_block_loop_reduces_visits_without_normalization_prewalk() {
    let html = "<span id=target><span><div style='height:3px'></div></span></span>";
    let doc = crate::tests::harness::parse_and_layout(html, 300.0);
    let input = crate::dom::query_selector(&doc.root, "#target").unwrap();
    let run = |old| {
        let scope = Scope::enter(old);
        let engine = LayoutEngine::new();
        let mut node = input.clone();
        let rb = engine.res_box(&node.style, 16.0, 300.0, 16.0);
        // Include the real loop and its independent normalization queries;
        // no precomputed summary is supplied to either path.
        layout_block_pass(&engine, &mut node, &rb,
            &Constraints::new(300.0, 0.0, 0.0, 16.0, 16.0), None, false, false);
        (node, scope.visits())
    };
    let (actual, actual_visits) = run(false);
    let (expected, expected_visits) = run(true);
    let mut actual_doc = doc.clone();
    actual_doc.root = actual;
    let mut expected_doc = doc.clone();
    expected_doc.root = expected;
    assert_eq!(geometry(&actual_doc), geometry(&expected_doc));
    assert!(actual_visits.len() < expected_visits.len(),
        "real layout must save visits: {:?} versus {:?}", actual_visits, expected_visits);
}

#[test]
fn block_flow_pair_geometry_worker_matches_old_owner_expression_and_pixels() {
    use super::super::preparation::{GeometryPreparation, PreparationPoll};
    use std::time::{Duration, Instant};
    // A text-free canonical worker fixture avoids cross-font-owner cache-key
    // comparisons. Worker admission/commit stays on the existing public path.
    let source = "<!doctype html><style>html{scrollbar-width:none}body{margin:0;background:white}\
        .leaf{display:block;height:13px;width:70%;background:#245789;margin:2px}\
        #inset{position:relative;left:7px;top:3px}</style>\
        <main><span><div class=leaf></div></span>\
        <span><span><div class=leaf></div></span></span>\
        <div id=inset><span><div class=leaf></div></span></div></main>";
    for scale in [1.0, 2.0] {
        let mut renderer = Box::new(crate::Renderer::from_font_system(
            super::super::inline_layout::cache_test_font_system(false)));
        renderer.use_tiles = false;
        let mut doc = crate::parse_html(source);
        doc.device_pixel_ratio = scale;
        doc.reevaluate_stylesheet_media(320.0, 240.0);
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut renderer.font_system);
        engine.scale = scale;
        engine.viewport_h = 240.0;
        engine.layout(&mut doc, 320.0);
        assert!(!doc.style_dirty && !engine.has_pending_fonts());
        Document::walk_all(&doc.root, &mut |node| {
            assert!(node.layout.line_cache.is_empty() && node.layout.inline_runs.is_empty(),
                "worker fixture must remain text-free");
        });
        crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
        let mut reference = doc.clone();
        {
            let scope = Scope::enter(true);
            engine.layout_no_cascade(&mut reference, 320.0);
            assert!(!scope.visits().is_empty(), "old owner expression must execute");
        }
        let mut job = GeometryPreparation::start(&doc, &engine, 320.0, 240.0, None)
            .expect("canonical geometry worker must admit text-free wrappers");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let result = job.poll(&mut doc, &mut engine, 320.0, 240.0);
            if result == PreparationPoll::Pending {
                assert!(Instant::now() < deadline, "geometry worker timed out");
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            assert_eq!(result, PreparationPoll::Applied);
            break;
        }
        assert_eq!(geometry(&doc), geometry(&reference));
        let actual = pixels(&mut renderer, &mut doc, 320.0, scale);
        let expected = pixels(&mut renderer, &mut reference, 320.0, scale);
        assert_eq!(actual, expected, "DPR={scale}: worker versus old owner");
    }
}

#[test]
fn block_flow_pair_sampled_live_inset_animation_geometry_and_pixels_match_old() {
    use crate::frame::inset_animation_work_tests::Clock as ScopedClock;
    use std::time::{Duration, Instant};
    let html = format!("{}<style>#inset{{animation:flowshift 1s linear infinite}}\
        @keyframes flowshift{{from{{left:0px}}to{{left:100px}}}}</style>", source());
    for scale in [1.0, 2.0] {
        let start = Instant::now();
        let clock = ScopedClock::at(start);
        let mut renderer = Box::new(crate::Renderer::from_font_system(
            super::super::inline_layout::cache_test_font_system(false)));
        renderer.use_tiles = false;
        let mut input = crate::parse_html(&html);
        let mut seed = LayoutEngine::new();
        seed.font_system = Some(&mut renderer.font_system);
        seed.scale = scale;
        seed.viewport_h = 240.0;
        seed.layout(&mut input, 320.0);
        assert!(!input.active_animations.is_empty(), "live animation owner required");
        let mut runs = Vec::new();
        for old in [false, true] {
            let scope = Scope::enter(old);
            let mut doc = input.clone();
            let mut engine = LayoutEngine::new();
            engine.font_system = Some(&mut renderer.font_system);
            engine.scale = scale;
            engine.viewport_h = 240.0;
            let mut snapshots = Vec::new();
            let mut positions = Vec::new();
            for ms in [0, 200, 400] {
                clock.set(start + Duration::from_millis(ms));
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                // Full canonical runtime preparation samples the existing test
                // clock and installs/restores the animation styles itself.
                engine.layout(&mut doc, 320.0);
                let inset = doc.get_element_by_id("inset").unwrap();
                assert!(doc.animation_overrides.get(&inset).is_some_and(|values|
                    values.iter().any(|(name, _)| name == "left")),
                    "canonical runtime must sample the live left animation");
                positions.push(doc.get_bounding_client_rect(inset).unwrap().x.to_bits());
                snapshots.push((geometry(&doc), pixels(&mut renderer, &mut doc, 320.0, scale)));
            }
            assert_ne!(positions[0], positions[1], "inset must actually move");
            assert_ne!(positions[1], positions[2], "inset must keep moving");
            assert!(!scope.visits().is_empty(), "moving pass must execute classifier");
            runs.push((snapshots, positions));
        }
        assert_eq!(runs[0], runs[1], "DPR={scale}: sampled live animation");
    }
}
