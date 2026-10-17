pub mod block;
pub mod constraints;
pub mod flex;
mod frameset;
pub mod grid;
pub mod inline_layout;
mod intrinsic_measurement;
pub mod perf;
pub(crate) mod preparation;
mod scroll_anchor;
pub mod text;

use std::collections::{HashMap, HashSet};
pub mod hit_test;
pub mod layout_box;
pub mod table;

pub use constraints::{Constraints, FormattingContext, IntrinsicSizes};

use crate::types::*;
use std::cell::Cell;

const DEFAULT_REPLACED_OBJECT_SIZE: (f32, f32) = (300.0, 150.0);
// SVG Integration: default viewport dimensions when no viewBox or size is given.
const DEFAULT_SVG_VIEWPORT: (f32, f32) = DEFAULT_REPLACED_OBJECT_SIZE;

#[cfg(test)]
pub(crate) mod resize_provenance_counts {
    use crate::profile::Phase;
    thread_local! {
        static COUNTS: std::cell::Cell<Option<[usize; 3]>> = const { std::cell::Cell::new(None) };
    }
    pub(crate) fn record(phase: Phase) {
        COUNTS.with(|counts| {
            if let Some(mut value) = counts.get() {
                let index = match phase {
                    Phase::LayoutFullCascade => 0,
                    Phase::LayoutIncrementalCascade => 1,
                    Phase::LayoutNoCascade => 2,
                    _ => unreachable!(),
                };
                value[index] += 1; counts.set(Some(value));
            }
        });
    }
    pub(crate) fn measure<R>(run: impl FnOnce() -> R) -> (R, [usize; 3]) {
        struct Restore(Option<[usize; 3]>);
        impl Drop for Restore { fn drop(&mut self) { COUNTS.with(|counts| counts.set(self.0)); } }
        let _restore = Restore(COUNTS.with(|counts| counts.replace(Some([0; 3]))));
        let result = run();
        (result, COUNTS.with(|counts| counts.get().unwrap()))
    }
}

#[cfg(test)]
mod viewport_global_media_tests {
    use super::*;

    #[test]
    fn conditional_registration_resize_without_ordinary_media_rules_matches_cold() {
        let html = "<style>@property --rank{syntax:'<integer>';inherits:false;initial-value:2}@media(min-width:700px){@property --rank{syntax:'<integer>';inherits:false;initial-value:5}}#value{order:var(--rank)}</style><div id=value></div>";
        let mut doc = crate::parse_html(html);
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 600.0;
        for width in [500.0, 900.0, 800.0, 500.0] {
            engine.layout(&mut doc, width);
            let mut cold = crate::parse_html(html);
            let mut reference = LayoutEngine::new();
            reference.viewport_h = 600.0;
            reference.layout(&mut cold, width);
            let actual = crate::dom::query_selector(&doc.root, "#value").unwrap();
            let expected = crate::dom::query_selector(&cold.root, "#value").unwrap();
            assert_eq!(actual.style.order, if width >= 700.0 { 5 } else { 2 });
            assert_eq!(actual.style.order, expected.style.order);
            assert_eq!(engine.last_cascade_vw, width);
            assert_eq!(engine.last_cascade_vh, 600.0);
        }
    }
}

#[cfg(test)]
mod select_option_iteration_layout_tests {
    use super::*;
    use crate::html::forms::select_option_iteration_tests::with_legacy;

    fn assert_tree(actual: &WebCore, expected: &WebCore) {
        assert_eq!((actual.node_id, &actual.tag, &actual.text), (expected.node_id, &expected.tag, &expected.text));
        assert_eq!(actual.style, expected.style, "style #{}", actual.node_id);
        assert_eq!(actual.attributes, expected.attributes);
        assert_eq!(actual.selectedness, expected.selectedness);
        assert_eq!(format!("{:?}", actual.layout), format!("{:?}", expected.layout), "layout #{}", actual.node_id);
        assert_eq!(actual.children.len(), expected.children.len());
        for (actual, expected) in actual.children.iter().zip(&expected.children) { assert_tree(actual, expected); }
    }

    #[test]
    fn select_option_iteration_intrinsic_operation_counts_and_control_pixels_dpr_1_2() {
        for scale in [1.0, 2.0] {
            for attributes in ["", "multiple size=3"] {
                let source = format!("<style>body{{margin:0;background:white;font-family:'Rune Cache Fixture'}}\
                    #host{{display:flex;width:90%}}select{{font:16px 'Rune Cache Fixture';max-width:100%}}\
                    </style><div id=host><select id=control {attributes}>\
                    <option selected> First  label </option><optgroup id=group label=Group disabled>\
                    <option id=wide hidden> Hidden    wider\n label </option>\
                    <option label='  Explicit  label  '>unused text</option></optgroup>\
                    <option label=''> Empty\tlabel fallback </option></select></div>");
                let run = |old_traversal| with_legacy(old_traversal, || {
                    let mut renderer = crate::Renderer::from_font_system(inline_layout::cache_test_font_system(false));
                    let mut doc = crate::parse_html(&source);
                    let control = doc.get_element_by_id("control").unwrap();
                    let group = doc.get_element_by_id("group").unwrap();
                    // Build a genuinely nested optgroup rather than relying on parser repair.
                    let mut nested = doc.find_webcore(group).unwrap().clone();
                    nested.attributes.remove("id");
                    nested.children.truncate(1);
                    nested.children[0].attributes.insert("id", "excluded");
                    nested.children[0].attributes.insert("label", "excluded nested option must not determine the control width");
                    fn assign_ids(node: &mut WebCore, next: &mut u32) {
                        node.node_id = *next;
                        *next += 1;
                        for child in &mut node.children { assign_ids(child, next); }
                    }
                    assign_ids(&mut nested, &mut 100_000);
                    doc.find_webcore_mut(group).unwrap().children.push(nested);
                    doc.rebuild_node_index();
                    let mut engine = LayoutEngine::new();
                    engine.font_system = Some(&mut renderer.font_system);
                    engine.scale = scale;
                    engine.viewport_h = 200.0;
                    let (width, work) = with_legacy(old_traversal, || engine.text_control_intrinsic_content_width(
                        doc.find_webcore(control).unwrap(), 16.0, 16.0).unwrap());
                    assert_eq!(work[2], 4, "canonical boundary traversal");
                    assert!(work[4] > 0);
                    if old_traversal {
                        assert_eq!(work[0], 1); assert!(work[1] > 0);
                    } else {
                        assert_eq!(work[0], 0); assert_eq!(work[1], 0);
                    }
                    assert!(work[3] > 0, "label fragment vector is unchanged by traversal optimization");
                    let mut snapshots = Vec::new();
                    for (phase, viewport) in [320.0, 190.0, 190.0].into_iter().enumerate() {
                        if phase == 2 {
                            let wide = doc.get_element_by_id("wide").unwrap();
                            doc.find_webcore_mut(wide).unwrap().attributes.insert("label", "Changed label with substantially more text");
                            doc.set_selected_index(control, 3);
                        }
                        engine.layout(&mut doc, viewport);
                        let mut pixels = tiny_skia::Pixmap::new((viewport * scale) as u32, (200.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list();
                        renderer.render(&mut doc, &mut pixels, scale);
                        assert!(pixels.pixels().iter().any(|pixel| pixel.red() < 240), "visible native control ink");
                        snapshots.push((doc.root.clone(), pixels.data().to_vec()));
                    }
                    (width.to_bits(), snapshots)
                }).0;
                let expected = run(true);
                let actual = run(false);
                assert_eq!(actual.0, expected.0);
                for (phase, (actual, expected)) in actual.1.iter().zip(&expected.1).enumerate() {
                    assert_tree(&actual.0, &expected.0);
                    assert!(actual.1 == expected.1, "DPR={scale} attributes={attributes:?} phase={phase} first differing byte={:?}",
                        actual.1.iter().zip(&expected.1).position(|(a, b)| a != b));
                }
                assert!(actual.1[1].1 != actual.1[2].1, "selection/label mutation must affect control pixels");
            }
        }
    }

    #[test]
    #[ignore = "manual warm/miss select intrinsic operation/time benchmark; parent sole builder"]
    fn select_option_iteration_warm_intrinsic_benchmark() {
        use crate::html::forms::select_option_iteration_tests::without_counting;
        let mut fonts = inline_layout::cache_test_font_system(false);
        for whitespace_heavy in [false, true] {
            for misses in [false, true] {
                let padding = if whitespace_heavy { " \t\n\u{2003}".repeat(256) } else { " ".into() };
                let workloads: Vec<_> = (0..if misses { 32 } else { 1 }).map(|iteration| {
                    let mut select = WebCore::new("select");
                    std::sync::Arc::make_mut(&mut select.style).font_family = "Rune Cache Fixture".into();
                    for index in 0..64 {
                        let mut option = WebCore::new("option");
                        let mut text = WebCore::new("#text");
                        text.text = format!("{padding}item{padding}{index}{padding}pass{padding}{iteration}{padding}");
                        option.children.push(text);
                        select.children.push(option);
                    }
                    select
                }).collect();
                let iterations = if misses { workloads.len() } else { 128 };
                let mut expected = None;
                for old_traversal in [true, false, false, true] {
                    let mut engine = LayoutEngine::new();
                    engine.font_system = Some(&mut fonts);
                    let (probe, work) = with_legacy(old_traversal,
                        || engine.text_control_intrinsic_content_width(&workloads[0], 16.0, 16.0).unwrap());
                    assert_eq!(work[2], 64);
                    if old_traversal { assert_eq!(work[0], 1); assert!(work[1] > 0); }
                    else {
                        assert_eq!(work[0], 0); assert_eq!(work[1], 0);
                    }
                    assert!(work[3] > 0, "both paths retain the canonical label formatter");
                    // Miss runs begin with empty result caches; warm runs retain the probe.
                    if misses {
                        engine.text_width_cache.borrow_mut().clear();
                        inline_layout::clear_font_family_caches();
                    } else {
                        // Finish any lazy font setup before verifying the warm workload.
                        with_legacy(old_traversal,
                            || engine.text_control_intrinsic_content_width(&workloads[0], 16.0, 16.0));
                    }
                    let entries_before = engine.text_width_cache.borrow().len();
                    let mut results = Vec::with_capacity(iterations);
                    let started = std::time::Instant::now();
                    with_legacy(old_traversal, || without_counting(|| {
                        for iteration in 0..iterations {
                            let control = &workloads[if misses { iteration } else { 0 }];
                            results.push(std::hint::black_box(engine.text_control_intrinsic_content_width(
                                std::hint::black_box(control), 16.0, 16.0).unwrap()).to_bits());
                        }
                    }));
                    let elapsed = started.elapsed();
                    let entries_after = engine.text_width_cache.borrow().len();
                    if misses { assert_eq!(entries_before, 0); assert_eq!(entries_after, iterations * 64); }
                    else { assert_eq!(entries_after, entries_before, "warm workload must not introduce new width keys"); }
                    if let Some(expected) = &expected { assert_eq!(&results, expected); }
                    else { expected = Some(results); }
                    eprintln!("select intrinsic old_traversal={old_traversal} formatter=canonical_vec_join whitespace_heavy={whitespace_heavy} misses={misses} iterations={iterations} options=64 elapsed={elapsed:?} probe_width={probe} untimed_probe_work={work:?}");
                }
            }
        }
    }

}

#[cfg(test)]
mod container_candidate_counter_replay_tests {
    use super::*;

    fn cold_fixture(materialized: bool, width: f32, with_query: bool) -> String {
        let rule = if with_query {
            "@container(min-width:300px){.item{counter-increment:n 2;color:#123456}}"
        } else if width >= 300.0 {
            ".item{counter-increment:n 2;color:#123456}"
        } else {
            ""
        };
        // Width is authored before parsing. The static reference has no query
        // rule, so its final values come from full cascade, not the candidate.
        format!("<style>html{{scrollbar-width:none}}body{{margin:0;background:white;\
            font:15px 'Rune Cache Fixture'}}#panel{{container-type:inline-size;width:{width}px;counter-reset:n}}\
            .item{{counter-increment:n;display:block;margin:0}}\
            .item::before{{content:counter(n) ': '}}.item::after{{content:' / ' counter(n)}}\
            #footer::before{{content:'total ' counter(n)}}\
            .item::before,.item::after,#footer::before{{display:{}}}\
            {rule}</style><main id=panel><p class=item>A</p><p class=item>B</p>\
            <p class=item>C</p><div id=footer></div></main>",
            if materialized { "block" } else { "inline" })
    }

    type ColdResult = (Document, Vec<u8>, Snapshot, Vec<String>, Vec<String>);

    fn cold_settled(materialized: bool, width: f32, widths: &[f32], scale: f32, tiled: bool, with_query: bool)
        -> ColdResult
    {
        let mut renderer = crate::Renderer::from_font_system(inline_layout::cache_test_font_system(false));
        renderer.use_tiles = tiled;
        let mut doc = crate::parse_html(&cold_fixture(materialized, width, with_query));
        doc.viewport_w = 640.0; doc.viewport_h = 280.0; doc.device_pixel_ratio = scale;
        {
            let mut engine = LayoutEngine::new();
            engine.viewport_h = 280.0; engine.scale = scale;
            engine.font_system = Some(&mut renderer.font_system);
            engine.layout(&mut doc, 640.0);
            let panel = doc.get_element_by_id("panel").unwrap();
            for &width in widths {
                let node = doc.find_webcore_mut(panel).unwrap();
                std::sync::Arc::make_mut(&mut node.style).width = CssLength::Px(width);
                node.layout.content_rect.w = width;
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                let mut restore = crate::css::AnimationStyleRestore::default();
                engine.settle_container_geometry(&mut doc, 640.0, 16.0, &mut restore, false);
            }
        }
        let mut captured = Snapshot::default(); snapshot(&doc.root, &mut captured);
        let text = visible_counter_text(&doc);
        let mut lines = Vec::new(); visible_counter_lines(&doc.root, &mut lines);
        let mut pixels = tiny_skia::Pixmap::new((640.0 * scale) as u32, (280.0 * scale) as u32).unwrap();
        renderer.invalidate_display_list(); renderer.render(&mut doc, &mut pixels, scale);
        (doc, pixels.data().to_vec(), captured, text, lines)
    }

    fn visible_counter_text(doc: &Document) -> Vec<String> {
        let mut text = crate::dom::query_selector_all(&doc.root, ".item").into_iter()
            .map(inline_layout::collect_flat_text).collect::<Vec<_>>();
        text.push(inline_layout::collect_flat_text(
            crate::dom::query_selector(&doc.root, "#footer").unwrap()));
        text
    }

    fn visible_counter_lines(node: &WebCore, lines: &mut Vec<String>) {
        if node.used_display() == Display::None { return; }
        let text = inline_layout::collect_flat_text(node);
        for line in &node.layout.line_cache {
            // Capture the exact byte spans used by paint, not pseudo_text's
            // preferred storage slot. An invalid span is observable evidence.
            lines.push(format!("{} {:?}", node.tag,
                text.get(line.text_start..line.text_start + line.text_length)));
        }
        for child in node.effective_children() { visible_counter_lines(child, lines); }
    }

    fn cold_comparison(label: &str, actual: &ColdResult,
        expected: &ColdResult, literal: &[String], scale: f32,
        failures: &mut Vec<String>,
    ) {
        let actual_text = &actual.3;
        let expected_text = &expected.3;
        if actual_text != literal || expected_text != literal {
            failures.push(format!("{label} visible text: actual={actual_text:?} reference={expected_text:?} literal={literal:?}"));
        }
        if visible_counter_text(&actual.0) != literal || visible_counter_text(&expected.0) != literal {
            failures.push(format!("{label} postpaint visible text: actual={:?} reference={:?}",
                visible_counter_text(&actual.0), visible_counter_text(&expected.0)));
        }
        let actual_lines = &actual.4; let expected_lines = &expected.4;
        if actual_lines != expected_lines {
            failures.push(format!("{label} paint line text: actual={actual_lines:?} reference={expected_lines:?}"));
        }
        // Do not compare computed styles: history and reference deliberately
        // differ in stylesheet inputs. Only observable geometry is compared.
        if actual.2.geometry != expected.2.geometry {
            let first = actual.2.geometry.iter().zip(&expected.2.geometry)
                .position(|(a, b)| a != b);
            failures.push(format!("{label} prepaint geometry first={first:?} lengths={}/{} actual={:?} reference={:?}",
                actual.2.geometry.len(), expected.2.geometry.len(),
                first.and_then(|i| actual.2.geometry.get(i)), first.and_then(|i| expected.2.geometry.get(i))));
        }
        let mut actual_after = Snapshot::default(); snapshot(&actual.0.root, &mut actual_after);
        let mut expected_after = Snapshot::default(); snapshot(&expected.0.root, &mut expected_after);
        if actual_after.geometry != expected_after.geometry {
            failures.push(format!("{label} postpaint geometry differs"));
        }
        let ink = |pixels: &[u8]| pixels.chunks_exact(4)
            .filter(|p| p[3] != 0 && p[..3] != [255, 255, 255]).count();
        if ink(&actual.1) == 0 || ink(&expected.1) == 0 {
            failures.push(format!("{label} blank text raster: actual ink={} reference ink={}",
                ink(&actual.1), ink(&expected.1)));
        }
        if actual.1 != expected.1 {
            let first = actual.1.chunks_exact(4).zip(expected.1.chunks_exact(4))
                .enumerate().find(|(_, (a, b))| a != b);
            let count = actual.1.chunks_exact(4).zip(expected.1.chunks_exact(4))
                .filter(|(a, b)| a != b).count();
            let point = first.as_ref().map(|(i, _)| (i % (640.0 * scale) as usize, i / (640.0 * scale) as usize));
            failures.push(format!("{label} pixels: differing={count} first={first:?} physical_xy={point:?} byte_lengths={}/{}",
                actual.1.len(), expected.1.len()));
        }
    }

    #[test]
    fn container_candidate_counter_cold_reference_text_geometry_pixels_exact() {
        let mut failures = Vec::new();
        for materialized in [false, true] {
            for widths in [&[240.0][..], &[360.0][..], &[360.0, 240.0][..], &[360.0, 240.0, 360.0][..]] {
                let width = *widths.last().unwrap();
                let step = if width >= 300.0 { 2 } else { 1 };
                let mut literal = ["A", "B", "C"].iter().enumerate()
                    .map(|(i, text)| format!("{}: {text} / {}", (i + 1) * step, (i + 1) * step))
                    .collect::<Vec<_>>();
                literal.push(format!("total {}", 3 * step));
                for scale in [1.0, 2.0] {
                    for tiled in [false, true] {
                        let label = format!("materialized={materialized} widths={widths:?} DPR={scale} tiled={tiled}");
                        let actual = cold_settled(materialized, 240.0, widths, scale, tiled, true);
                        let cold_query = cold_settled(materialized, width, &[], scale, tiled, true);
                        let cold_static = cold_settled(materialized, width, &[], scale, tiled, false);
                        // Neither cold reference calls explicit replay or copies
                        // styles/geometry/children from the mutated candidate.
                        cold_comparison(&format!("{label} history-vs-static"),
                            &actual, &cold_static, &literal, scale, &mut failures);
                        cold_comparison(&format!("{label} history-vs-cold-query"),
                            &actual, &cold_query, &literal, scale, &mut failures);
                        cold_comparison(&format!("{label} cold-query-vs-static"),
                            &cold_query, &cold_static, &literal, scale, &mut failures);
                    }
                }
            }
        }
        assert!(failures.is_empty(), "cold-reference mismatches:\n{}", failures.join("\n"));
    }

    #[test]
    fn container_candidate_counter_cold_reference_materialized_owner_storage() {
        fn materialized(owner: &WebCore, tag: &str) -> bool {
            owner.children.iter().any(|child| child.tag == tag
                || matches!(child.tag.as_str(), "anonymous-block" | "anonymous-table" |
                    "anonymous-table-row" | "anonymous-table-cell") && materialized(child, tag))
        }
        let mut failures = Vec::new();
        for widths in [&[240.0][..], &[360.0][..], &[360.0, 240.0][..], &[360.0, 240.0, 360.0][..]] {
            for scale in [1.0, 2.0] {
                let actual = cold_settled(true, 240.0, widths, scale, false, true);
                let reference = cold_settled(true, *widths.last().unwrap(), &[], scale, false, false);
                for (label, doc) in [("history", &actual.0), ("cold-static", &reference.0)] {
                    let mut owners = crate::dom::query_selector_all(&doc.root, ".item");
                    owners.push(crate::dom::query_selector(&doc.root, "#footer").unwrap());
                    for (i, owner) in owners.into_iter().enumerate() {
                        for (tag, staged) in [("::before", &owner.style.before_content), ("::after", &owner.style.after_content)] {
                            if i == 3 && tag == "::after" { continue; }
                            if !materialized(owner, tag) || !staged.is_empty() {
                                failures.push(format!("{label} widths={widths:?} DPR={scale} owner={i} {tag}: materialized={} staged={staged:?} flat={:?}",
                                    materialized(owner, tag), inline_layout::collect_flat_text(owner)));
                            }
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "dual pseudo storage:\n{}", failures.join("\n"));
    }

    fn fixture(materialized: bool) -> String {
        format!("<style>html{{scrollbar-width:none}}body{{margin:0;background:white;\
            font:15px 'Rune Cache Fixture'}}#panel{{container-type:inline-size;width:240px;counter-reset:n}}\
            .item{{counter-increment:n;display:block;margin:0}}\
            .item::before{{content:counter(n) ': '}}.item::after{{content:' / ' counter(n)}}\
            #footer::before{{content:'total ' counter(n)}}\
            .item::before,.item::after,#footer::before{{display:{}}}\
            @container(min-width:300px){{.item{{counter-increment:n 2;color:#123456}}}}\
            </style><main id=panel><p class=item>A</p><p class=item>B</p>\
            <p class=item>C</p><div id=footer></div></main>",
            if materialized { "block" } else { "inline" })
    }

    fn pseudo_text(owner: &WebCore, tag: &str) -> String {
        let mut pending: Vec<_> = owner.children.iter().rev().collect();
        while let Some(child) = pending.pop() {
            if child.tag == tag { return inline_layout::collect_flat_text(child); }
            if matches!(child.tag.as_str(), "anonymous-block" | "anonymous-table" |
                "anonymous-table-row" | "anonymous-table-cell")
            { pending.extend(child.children.iter().rev()); }
        }
        match tag {
            "::before" => owner.style.before_content.clone(),
            "::after" => owner.style.after_content.clone(),
            _ => unreachable!(),
        }
    }

    fn assert_counters(doc: &Document, step: usize) {
        let rows = crate::dom::query_selector_all(&doc.root, ".item");
        assert_eq!(rows.len(), 3);
        for (index, row) in rows.into_iter().enumerate() {
            let count = (index + 1) * step;
            assert_eq!(pseudo_text(row, "::before"), format!("{count}: "), "row {index} before");
            assert_eq!(pseudo_text(row, "::after"), format!(" / {count}"), "row {index} after");
        }
        let footer = crate::dom::query_selector(&doc.root, "#footer").unwrap();
        assert_eq!(pseudo_text(footer, "::before"), format!("total {}", 3 * step),
            "later clean sibling must see all previous counter operations");
    }

    #[derive(Debug, Default, PartialEq)]
    struct Snapshot {
        styles: Vec<(String, String, std::sync::Arc<ComputedStyle>, usize)>,
        geometry: Vec<String>,
    }
    fn snapshot(node: &WebCore, result: &mut Snapshot) {
        result.styles.push((node.tag.clone(), node.text.clone(), node.style.clone(), node.children.len()));
        result.geometry.push(format!("{:?}", (node.layout.content_rect, node.layout.padding_rect,
            node.layout.border_rect, node.layout.margin_rect, node.layout.baseline,
            node.layout.scroll_width, node.layout.scroll_height, &node.layout.box_fragments)));
        for line in &node.layout.line_cache {
            result.geometry.push(format!("{:?}", (line.text_start, line.text_length, line.x, line.y,
                line.width, line.height, line.ascent, line.descent, &line.char_x, &line.visual_segments)));
        }
        for child in &node.children { snapshot(child, result); }
    }

    fn settled(materialized: bool, widths: &[f32], scale: f32, tiled: bool, repair_oracle: bool)
        -> (Document, Vec<u8>, Snapshot)
    {
        let mut renderer = crate::Renderer::from_font_system(inline_layout::cache_test_font_system(false));
        renderer.use_tiles = tiled;
        let mut doc = crate::parse_html(&fixture(materialized));
        doc.viewport_w = 640.0; doc.viewport_h = 280.0; doc.device_pixel_ratio = scale;
        {
            let mut engine = LayoutEngine::new();
            engine.viewport_h = 280.0; engine.scale = scale;
            engine.font_system = Some(&mut renderer.font_system);
            engine.layout(&mut doc, 640.0);
            assert_counters(&doc, 1); // Establish a correct full-base fixture first.
            let panel = doc.get_element_by_id("panel").unwrap();
            for &width in widths {
                // Neutral post-geometry width change: do not trigger a new base
                // cascade, which would hide first-nonfresh restoration bugs.
                let node = doc.find_webcore_mut(panel).unwrap();
                std::sync::Arc::make_mut(&mut node.style).width = CssLength::Px(width);
                node.layout.content_rect.w = width;
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                let mut restore = crate::css::AnimationStyleRestore::default();
                engine.settle_container_geometry(&mut doc, 640.0, 16.0, &mut restore, false);
            }
            if repair_oracle {
                // Same final query styles, but run the canonical global replay.
                // Never recascade the base here: that would discard active CQ values.
                crate::css::resolve_document_generated_content(&mut doc.root, &doc.stylesheet);
                engine.layout_geometry(&mut doc, 640.0, 16.0);
            }
        }
        let mut captured = Snapshot::default(); snapshot(&doc.root, &mut captured);
        let mut pixels = tiny_skia::Pixmap::new((640.0 * scale) as u32, (280.0 * scale) as u32).unwrap();
        renderer.invalidate_display_list(); renderer.render(&mut doc, &mut pixels, scale);
        (doc, pixels.data().to_vec(), captured)
    }

    #[test]
    fn container_candidate_counter_replay_nonfresh_restore_and_active_loss_exact() {
        for materialized in [false, true] {
            for widths in [&[240.0][..], &[360.0][..], &[360.0, 240.0][..], &[360.0, 240.0, 360.0][..]] {
                let expected_step = if *widths.last().unwrap() >= 300.0 { 2 } else { 1 };
                for scale in [1.0, 2.0] {
                    for tiled in [false, true] {
                        let oracle = settled(materialized, widths, scale, tiled, true);
                        assert_counters(&oracle.0, expected_step);
                        let actual = settled(materialized, widths, scale, tiled, false);
                        assert_counters(&actual.0, expected_step);
                        if actual.2 != oracle.2 {
                            let style = actual.2.styles.iter().zip(&oracle.2.styles).enumerate()
                                .find(|(_, (a, b))| a != b)
                                .map(|(index, (a, b))| format!("node:{index} tag:{} text:{:?}/{:?} children:{}/{} {}",
                                    a.0, a.1, b.1, a.3, b.3,
                                    hover_reuse_style_difference(&a.2, &b.2)));
                            let geometry = actual.2.geometry.iter().zip(&oracle.2.geometry).enumerate()
                                .find(|(_, (a, b))| a != b);
                            panic!("settled mismatch materialized={materialized} widths={widths:?} DPR={scale} tiled={tiled}: styles={style:?}; geometry={geometry:?}; lengths={}/{}",
                                actual.2.styles.len(), oracle.2.styles.len());
                        }
                        assert_eq!(actual.1.len(), oracle.1.len());
                        let first = actual.1.chunks_exact(4).zip(oracle.1.chunks_exact(4))
                            .enumerate().find(|(_, (a, b))| a != b);
                        assert!(first.is_none(), "exact pixels materialized={materialized} widths={widths:?} DPR={scale} tiled={tiled}: {first:?}");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod container_settlement_tests {
    use super::*;

    thread_local! {
        static LEGACY: Cell<bool> = const { Cell::new(false) };
        static ITERATIONS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn legacy_enabled() -> bool { LEGACY.with(|flag| flag.get()) }
    pub(super) fn record_iteration() { ITERATIONS.with(|count| count.set(count.get() + 1)); }

    // Test-only oracle for the loop previously embedded in layout_impl.
    pub(super) fn original_settlement(engine: &mut LayoutEngine, doc: &mut Document,
        viewport_width: f32, root_font_px: f32,
        animation_restore: &mut crate::css::AnimationStyleRestore,
    ) {
        if engine.cached_has_container_q {
            let container_started = crate::profile::is_enabled().then(std::time::Instant::now);
            let mut applied_rules = std::collections::HashMap::new();
            let hover_chain = crate::css::build_hover_chain(&doc.root, doc.hovered_box);
            let active_chain = crate::css::build_hover_chain(&doc.root, doc.active_box);
            let mut container_cascade = crate::css::PreparedContainerCascade::new(&doc.stylesheet);
            let normal_matches = container_cascade.prepare_normal_matches(
                &doc.root, &doc.stylesheet, engine.viewport_w, engine.viewport_h,
                doc.focused_box, doc.keyboard_focus, &hover_chain, &active_chain,
                &applied_rules,
            );
            for _ in 0..4 {
                record_iteration();
                let changed = container_cascade.apply_with_normal_matches(
                    &mut doc.root, &doc.stylesheet, &[], &[], 0, 1, 0, 1,
                    root_font_px, engine.viewport_w, engine.viewport_h,
                    doc.focused_box, doc.keyboard_focus, &mut applied_rules,
                    &hover_chain, &active_chain, normal_matches.as_ref(),
                );
                if !changed { break; }
                if !doc.animation_overrides.is_empty() {
                    if !animation_restore.is_empty() {
                        crate::css::restore_animation_overrides(&mut doc.root,
                            std::mem::take(animation_restore));
                    }
                    let overrides = doc.animation_overrides.clone();
                    *animation_restore =
                        crate::css::apply_animation_overrides_scoped(&mut doc.root, &overrides);
                }
                if container_cascade.geometry_changed()
                    || doc.has_dirty_layout()
                    || !crate::types::animation_runtime::layout_animation_values(
                        &doc.animation_overrides, doc,
                    ).is_empty()
                {
                    engine.layout_geometry(doc, viewport_width, root_font_px);
                    engine.last_geometry_viewport_h = engine.viewport_h;
                }
            }
            if let Some(started) = container_started {
                crate::profile::record(crate::profile::Phase::GeometryContainerQueries,
                    started.elapsed());
            }
        }
    }

    fn reference<R>(legacy: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool, usize);
        impl Drop for Restore {
            fn drop(&mut self) {
                LEGACY.with(|flag| flag.set(self.0));
                ITERATIONS.with(|count| count.set(self.1));
            }
        }
        let _restore = Restore(LEGACY.with(|flag| flag.replace(legacy)),
            ITERATIONS.with(|count| count.replace(0)));
        run()
    }

    #[derive(Default, Debug, PartialEq)]
    struct Snapshot {
        styles: Vec<(String, String, std::sync::Arc<ComputedStyle>, usize)>,
        geometry: Vec<String>,
    }

    fn tree(node: &WebCore, out: &mut Snapshot) {
        out.styles.push((node.tag.clone(), node.text.to_string(), node.style.clone(), node.children.len()));
        out.geometry.push(format!("{:?}", (
            &node.matched_rules,
            (node.layout.content_rect, node.layout.padding_rect, node.layout.border_rect,
                node.layout.margin_rect, node.layout.baseline),
            (node.layout.scroll_width, node.layout.scroll_height,
                &node.layout.box_fragments),
        )));
        for line in &node.layout.line_cache {
            out.geometry.push(format!("{:?}", (line.text_start, line.text_length,
                line.x, line.y, line.width, line.height, line.ascent, line.descent,
                &line.char_x, &line.visual_segments)));
        }
        for child in &node.children { tree(child, out); }
    }

    type Run = (Vec<Snapshot>, Vec<Vec<u8>>, Vec<u64>, Vec<usize>);

    fn run(source: &str, widths: &[f32], legacy: bool) -> Run {
        reference(legacy, || {
            let mut renderer = crate::Renderer::from_font_system(inline_layout::cache_test_font_system(false));
            let mut frame = crate::frame::EngineFrame::new(crate::parse_html(source), widths[0], 240.0);
            frame.engine.font_system = Some(&mut renderer.font_system);
            let mut snapshots = Vec::new();
            let mut pixels = Vec::new();
            let mut generations = Vec::new();
            let mut iterations = Vec::new();
            for (pass, &width) in widths.iter().enumerate() {
                if pass > 0 { frame.resize(width, 240.0); frame.mark_layout_dirty(); }
                ITERATIONS.with(|count| count.set(0));
                frame.update_frame();
                iterations.push(ITERATIONS.with(|count| count.get()));
                generations.push(frame.doc.layout_generation);
                let mut snapshot = Snapshot::default();
                tree(&frame.doc.root, &mut snapshot);
                snapshots.push(snapshot);
                let mut pixmap = tiny_skia::Pixmap::new(width as u32, 240).unwrap();
                renderer.invalidate_display_list();
                renderer.render(&mut frame.doc, &mut pixmap, 1.0);
                pixels.push(pixmap.data().to_vec());
            }
            (snapshots, pixels, generations, iterations)
        })
    }

    fn assert_exact(actual: &Run, expected: &Run, widths: &[f32]) {
        assert_eq!(actual.0, expected.0, "styles/topology/geometry");
        assert_eq!(actual.2, expected.2, "geometry generations");
        assert_eq!(actual.3, expected.3, "settlement iterations");
        assert_eq!(actual.1.len(), expected.1.len());
        for (pass, (pixels, reference)) in actual.1.iter().zip(&expected.1).enumerate() {
            assert_eq!(pixels.len(), reference.len());
            if let Some(index) = pixels.chunks_exact(4).zip(reference.chunks_exact(4))
                .position(|(a, b)| a != b) {
                let offset = index * 4;
                panic!("settlement pass {pass} pixel ({},{}): {:?} != {:?}",
                    index % widths[pass] as usize, index / widths[pass] as usize,
                    &pixels[offset..offset + 4], &reference[offset..offset + 4]);
            }
        }
    }

    #[test]
    fn container_settlement_helper_active_inactive_resize_matches_old_loop() {
        let source = "<style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}#panel{container-type:inline-size;width:90%}.leaf{width:70px;height:25px;background:blue}@container(min-width:300px){.leaf{width:170px;background:red;color:white}}</style><div id=panel><div class=leaf>Text</div></div>";
        let widths = [640.0, 160.0, 420.0];
        let actual = run(source, &widths, false);
        let expected = run(source, &widths, true);
        assert_exact(&actual, &expected, &widths);
        assert!(actual.3[0] > 1 && actual.3[2] > 1);
        // Stable viewport provenance retains the previous active query styles.
        // Narrowing first restores their normal values, then confirms settlement.
        assert_eq!(actual.3[1], 2, "retained query reset plus unchanged confirmation");
    }

    #[test]
    fn container_settlement_helper_nested_variables_matches_old_loop() {
        let source = "<style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}#outer{container-type:inline-size;container-name:outer;width:90%}#inner{container-type:inline-size;container-name:inner;width:80px;--ink:blue}.leaf{width:40px;height:20px;background:var(--ink)}@container outer (min-width:300px){#inner{width:240px;--ink:red}}@container inner (min-width:150px){.leaf{width:180px;color:white}}</style><div id=outer><div id=inner><div class=leaf>Nested text</div></div></div>";
        let widths = [640.0, 160.0, 420.0];
        let actual = run(source, &widths, false);
        assert_exact(&actual, &run(source, &widths, true), &widths);
        assert!(actual.3[0] >= 3);
    }

    #[test]
    fn container_settlement_helper_four_iteration_limit_matches_old_loop() {
        let source = "<style>body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}#outer{container-type:inline-size;width:400px}.step{container-type:inline-size;width:80px}.leaf{width:40px;height:20px;background:blue}@container(min-width:200px){.step{width:300px}.leaf{width:180px;background:red}}</style><div id=outer><div class=step><div class=step><div class=step><div class=step><div class=leaf>Four steps</div></div></div></div></div></div>";
        let widths = [640.0];
        let actual = run(source, &widths, false);
        assert_exact(&actual, &run(source, &widths, true), &widths);
        assert_eq!(actual.3, vec![4]);
        assert_eq!(actual.2, vec![5], "initial geometry plus four relayouts");
    }

    #[test]
    fn container_settlement_helper_animation_restore_matches_old_loop() {
        let source = "<style>body{margin:0;font:16px/20px 'Rune Cache Fixture'}#panel{container-type:inline-size;width:400px}#leaf{width:40px;height:20px}@container(min-width:200px){#leaf{width:180px;color:red}}</style><div id=panel><div id=leaf>Text</div></div>";
        let run = |legacy| reference(legacy, || {
            let mut fonts = inline_layout::cache_test_font_system(false);
            let mut engine = LayoutEngine::new();
            engine.font_system = Some(&mut fonts);
            engine.viewport_w = 640.0;
            engine.viewport_h = 240.0;
            let mut doc = crate::parse_html(source);
            engine.prepare_stylesheet_layout_inputs(&mut doc);
            let id = doc.get_element_by_id("leaf").unwrap();
            doc.animation_overrides.insert(id, vec![("width".into(), "110px".into())]);
            let overrides = doc.animation_overrides.clone();
            let mut restore = crate::css::apply_animation_overrides_scoped(&mut doc.root, &overrides);
            engine.layout_geometry(&mut doc, 640.0, 16.0);
            engine.settle_container_geometry(&mut doc, 640.0, 16.0, &mut restore, false);
            assert!(!restore.is_empty());
            let mut animated = Snapshot::default();
            tree(&doc.root, &mut animated);
            crate::css::restore_animation_overrides(&mut doc.root, restore);
            let mut restored = Snapshot::default();
            tree(&doc.root, &mut restored);
            (animated, restored, doc.layout_generation, ITERATIONS.with(|count| count.get()))
        });
        assert_eq!(run(false), run(true));
    }
}

#[derive(Clone, Copy, Default)]
struct IntrinsicHeightBasis {
    containing: Option<f32>,
    forced_content: Option<f32>,
}

#[cfg(test)]
thread_local! {
    static MAX_CONTENT_EVALUATIONS: Cell<usize> = const { Cell::new(0) };
    static MIN_CONTENT_EVALUATIONS: Cell<usize> = const { Cell::new(0) };
    static INLINE_INTRINSIC_COLLECTIONS: Cell<usize> = const { Cell::new(0) };
    static FLOAT_BAND_EVALUATIONS: Cell<usize> = const { Cell::new(0) };
    static INTRINSIC_TEXT_BASELINE: Cell<bool> = const { Cell::new(false) };
    // Transform-owned strings, letter-count walks, whitespace-count walks.
    static INTRINSIC_TEXT_WORK: Cell<[usize; 3]> = const { Cell::new([0; 3]) };
    static INTRINSIC_PREPARATION_BASELINE: Cell<bool> = const { Cell::new(false) };
    // Discarded box resolutions, fallback generated widths, fallback direct widths.
    static INTRINSIC_PREPARATION_WORK: Cell<[usize; 3]> = const { Cell::new([0; 3]) };
    static INTRINSIC_BOX_REFERENCE: Cell<bool> = const { Cell::new(false) };
    static INTRINSIC_BOX_WORK: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
    static FLEX_INTRINSIC_PAIR_DISABLED: Cell<bool> = const { Cell::new(false) };
    static FLEX_INTRINSIC_PAIR_WORK: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
    static FLEX_CONTENT_AUTO_REUSE_DISABLED: Cell<bool> = const { Cell::new(false) };
    static FLEX_CONTENT_AUTO_REUSE_COUNT: Cell<usize> = const { Cell::new(0) };
}

fn intrinsic_transformed_text(text: &str, transform: TextTransform) -> std::borrow::Cow<'_, str> {
    let borrow = transform == TextTransform::None;
    #[cfg(test)]
    let borrow = borrow && !INTRINSIC_TEXT_BASELINE.with(|baseline| baseline.get());
    if borrow { return std::borrow::Cow::Borrowed(text); }
    #[cfg(test)]
    INTRINSIC_TEXT_WORK.with(|work| { let mut counts = work.get(); counts[0] += 1; work.set(counts); });
    std::borrow::Cow::Owned(crate::renderer::display_list_builder::apply_text_transform(text, transform))
}

#[cfg(test)]
mod intrinsic_text_work_tests {
    use super::*;

    fn evaluate<T>(baseline: bool, f: impl FnOnce() -> T) -> (T, [usize; 3]) {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { INTRINSIC_TEXT_BASELINE.with(|mode| mode.set(self.0)); }
        }
        let _restore = Restore(INTRINSIC_TEXT_BASELINE.with(|mode| mode.replace(baseline)));
        INTRINSIC_TEXT_WORK.with(|work| work.set([0; 3]));
        (f(), INTRINSIC_TEXT_WORK.with(|work| work.get()))
    }

    #[test]
    fn intrinsic_text_borrowing_and_zero_spacing_remove_per_word_work() {
        let engine = LayoutEngine::new();
        let mut node = WebCore::new("#text");
        std::sync::Arc::make_mut(&mut node.style).display = Display::Inline;
        node.text = vec!["word"; 256].join(" ");
        let query = || engine.min_content_width_of_content(&node, 16.0, 16.0);
        let (expected, old_work) = evaluate(true, query);
        let (actual, new_work) = evaluate(false, query);
        assert_eq!(actual.to_bits(), expected.to_bits());
        assert_eq!(old_work, [256, 256, 256]);
        assert_eq!(new_work, [0, 0, 0]);
        assert!(matches!(intrinsic_transformed_text("Unicode \u{03a9}", TextTransform::None),
            std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn intrinsic_text_spacing_and_transform_match_legacy_for_unicode_and_whitespace() {
        let mut fonts = inline_layout::cache_test_font_system(false);
        for real_fonts in [false, true] {
            let mut engine = LayoutEngine::new();
            engine.font_system = real_fonts.then_some(&mut fonts as *mut _);
            for transform in [TextTransform::None, TextTransform::Uppercase, TextTransform::Lowercase,
                TextTransform::Capitalize, TextTransform::FullWidth, TextTransform::FullSizeKana, TextTransform::MathAuto]
            {
                for whitespace in [WhiteSpace::Normal, WhiteSpace::Nowrap, WhiteSpace::Pre,
                    WhiteSpace::PreWrap, WhiteSpace::PreLine]
                {
                    for (letter, word) in [(0.0, 0.0), (1.5, 0.0), (0.0, 2.0), (-1.0, 3.0), (-0.0, -0.0)] {
                        let mut node = WebCore::new("#text");
                        node.text = " \tStra\u{00df}e\n\u{03a9}\u{00a0}office \u{3041}\u{ff67}  ".into();
                        let style = std::sync::Arc::make_mut(&mut node.style);
                        style.display = Display::Inline;
                        style.font_family = "Rune Cache Fixture".into();
                        style.text_transform = transform;
                        style.white_space = whitespace;
                        style.letter_spacing = CssLength::Px(letter);
                        style.word_spacing = CssLength::Px(word);
                        let query = || (
                            engine.min_content_width_of_content(&node, 16.0, 16.0).to_bits(),
                            engine.max_content_width_of_content(&node, 16.0, 16.0).to_bits(),
                        );
                        assert_eq!(evaluate(false, query).0, evaluate(true, query).0,
                            "fonts={real_fonts} {transform:?} {whitespace:?} spacing={letter}/{word}");
                        let text = intrinsic_transformed_text(&node.text, transform);
                        let measure = || engine.measure_text_with_css_spacing(&text, 16.0, &node.style, 16.0);
                        let (actual, work) = evaluate(false, measure);
                        let expected = evaluate(true, measure).0;
                        assert_eq!(actual.to_bits(), expected.to_bits());
                        assert_eq!(work[1], usize::from(letter != 0.0));
                        assert_eq!(work[2], usize::from(word != 0.0));
                    }
                }
            }
        }
    }

    #[test]
    fn intrinsic_text_borrowed_inputs_follow_streamed_faces_and_metric_overrides() {
        let _restore = inline_layout::capture_font_metric_environment().install();
        let mut fonts = inline_layout::cache_test_font_system(false);
        let mut engine = LayoutEngine::new();
        let mut node = WebCore::new("#text");
        node.text = "office Unicode \u{03a9}".into();
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.display = Display::Inline;
        style.font_family = "Later Fixture, Rune Cache Fixture".into();
        let query = |engine: &LayoutEngine| (
            engine.min_content_width_of_content(&node, 16.0, 16.0).to_bits(),
            engine.max_content_width_of_content(&node, 16.0, 16.0).to_bits(),
        );
        assert_eq!(evaluate(false, || query(&engine)).0, evaluate(true, || query(&engine)).0);
        engine.font_system = Some(&mut fonts as *mut _);
        assert_eq!(evaluate(false, || query(&engine)).0, evaluate(true, || query(&engine)).0);
        inline_layout::set_font_metric_override("Later Fixture", inline_layout::FontMetricOverride {
            size_adjust: Some(1.25), ..Default::default()
        });
        let before = query(&engine);
        let mut face = fonts.db().faces().next().unwrap().clone();
        face.id = fontdb::ID::dummy();
        face.families = vec![("Later Fixture".into(), fontdb::Language::English_UnitedStates)];
        fonts.db_mut().push_face_info(face);
        let actual = evaluate(false, || query(&engine)).0;
        assert_eq!(actual, evaluate(true, || query(&engine)).0);
        assert!(f32::from_bits(actual.1) > f32::from_bits(before.1));
    }
}

#[cfg(test)]
mod lazy_intrinsic_preparation_tests {
    use super::*;

    fn evaluate<T>(eager: bool, run: impl FnOnce() -> T) -> (T, [usize; 3]) {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { INTRINSIC_PREPARATION_BASELINE.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(INTRINSIC_PREPARATION_BASELINE.with(|flag| flag.replace(eager)));
        INTRINSIC_PREPARATION_WORK.with(|work| work.set([0; 3]));
        let result = run();
        (result, INTRINSIC_PREPARATION_WORK.with(Cell::get))
    }

    fn widths(engine: &LayoutEngine, node: &WebCore) -> [u32; 2] {
        [engine.min_content_width_of_content(node, 16.0, 16.0).to_bits(),
            engine.max_content_width_of_content(node, 16.0, 16.0).to_bits()]
    }

    fn geometry(node: &WebCore, out: &mut Vec<String>) {
        out.push(format!("{} {:?} {:?} {:?} {} {} {} {:?} {:?}", node.tag,
            node.layout.margin_rect, node.layout.border_rect, node.layout.content_rect,
            node.layout.baseline, node.layout.scroll_width, node.layout.scroll_height,
            node.layout.box_fragments, node.layout.line_cache));
        for child in node.effective_children() { geometry(child, out); }
    }

    fn first_geometry_difference(actual: &[String], expected: &[String])
        -> Option<(usize, usize, String, String)> {
        if actual.len() != expected.len() {
            return Some((actual.len().min(expected.len()), 0,
                format!("{} nodes", actual.len()), format!("{} nodes", expected.len())));
        }
        actual.iter().zip(expected).enumerate().find_map(|(node, (a, b))| {
            if a == b { return None; }
            let offset = a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count();
            let context = |text: &str| text.chars().skip(offset.saturating_sub(40)).take(160).collect();
            Some((node, offset, context(a), context(b)))
        })
    }

    #[test]
    fn lazy_intrinsic_preparation_skips_discarded_work_with_exact_cold_warm_widths() {
        for real_fonts in [false, true] {
            let mut fonts = inline_layout::cache_test_font_system(false);
            let mut engine = LayoutEngine::new();
            engine.font_system = real_fonts.then_some(&mut fonts as *mut _);
            for tag in ["#text", "::before"] {
                for white_space in [WhiteSpace::Normal, WhiteSpace::Nowrap, WhiteSpace::Pre, WhiteSpace::PreWrap] {
                    let mut node = WebCore::new(tag);
                    node.text = " \toffice \u{03a9}\nlonger words  ".into();
                    let style = std::sync::Arc::make_mut(&mut node.style);
                    style.display = Display::Inline;
                    style.font_family = "Rune Cache Fixture".into();
                    style.white_space = white_space;
                    style.text_transform = TextTransform::Uppercase;
                    style.letter_spacing = CssLength::Px(0.5);
                    for eager_first in [false, true] {
                        let first = evaluate(eager_first, || widths(&engine, &node));
                        let second = evaluate(!eager_first, || widths(&engine, &node));
                        assert_eq!(first.0, second.0, "fonts={real_fonts} {tag}/{white_space:?}");
                        let (actual, expected) = if eager_first { (second, first) } else { (first, second) };
                        assert_eq!(actual.1, [0; 3]);
                        assert_eq!(expected.1, [2; 3]);
                    }
                }
            }
        }
    }

    #[test]
    fn lazy_intrinsic_preparation_preserves_cold_warm_resize_font_pseudo_geometry_and_pixels() {
        for scale in [1.0, 2.0] {
            for whitespace in ["normal", "nowrap", "pre-wrap"] {
                let html = format!("<style>body{{margin:0;background:white;font:16px/20px 'Later Preparation Fixture','Rune Cache Fixture'}}\
                    #grid{{display:grid;grid-template-columns:auto 1fr;gap:3px}}\
                    #item{{min-width:min-content;max-width:max-content;white-space:{whitespace}}}\
                    #item::before{{content:'prefix ';font-size:125%;padding:1px}}\
                    #item::after{{content:' tail';letter-spacing:1px}}\
                    .row{{display:flex;gap:2px}}.fallback{{float:left}}\
                    </style><div id=grid><div id=item> office <b>longer words</b>\nlast </div>\
                    <div class=row><span>one</span><span>two</span></div></div>\
                    <div><span class=fallback>float</span> whitespace fallback</div>");
                let run = |eager| evaluate(eager, || {
                    let _environment = inline_layout::capture_font_metric_environment().install();
                    // Both faces cover Latin. The pending preferred face has
                    // different authored metrics, effective only when installed.
                    inline_layout::set_font_metric_override("Later Preparation Fixture",
                        inline_layout::FontMetricOverride { size_adjust: Some(1.25), ..Default::default() });
                    let mut renderer = crate::Renderer::from_font_system(inline_layout::cache_test_font_system(false));
                    assert_eq!(inline_layout::font_size_adjust_scale(&renderer.font_system,
                        "Later Preparation Fixture, Rune Cache Fixture"), 1.0);
                    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&html), 320.0, 200.0);
                    frame.engine.font_system = Some(&mut renderer.font_system);
                    frame.engine.scale = scale;
                    let mut snapshots = Vec::new();
                    for (pass, width) in [320.0, 320.0, 190.0, 190.0].into_iter().enumerate() {
                        if pass == 2 {
                            frame.resize(width, 200.0);
                            frame.mark_layout_dirty();
                        } else if pass == 3 {
                            let changed = inline_layout::cache_test_font_system(false);
                            let mut face = changed.db().faces().next().unwrap().clone();
                            face.id = fontdb::ID::dummy();
                            face.families = vec![("Later Preparation Fixture".into(), fontdb::Language::English_UnitedStates)];
                            let count = renderer.font_system.db().len();
                            renderer.font_system.db_mut().push_face_info(face);
                            assert_eq!(renderer.font_system.db().len(), count + 1);
                            assert_eq!(inline_layout::font_size_adjust_scale(&renderer.font_system,
                                "Later Preparation Fixture, Rune Cache Fixture"), 1.25);
                            frame.doc.mark_font_usage_changed();
                            frame.commit_font_change();
                        }
                        frame.update_frame();
                        let id = frame.doc.get_element_by_id("item").unwrap();
                        let sizes = widths(&frame.engine, frame.doc.get_node(id).unwrap());
                        let mut boxes = Vec::new();
                        geometry(&frame.doc.root, &mut boxes);
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (200.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list();
                        renderer.render(&mut frame.doc, &mut pixels, scale);
                        assert!(pixels.pixels().iter().any(|pixel| pixel.red() < 240));
                        snapshots.push((sizes, boxes, pixels.data().to_vec()));
                    }
                    assert_ne!(snapshots[2].0, snapshots[3].0, "font arrival must affect intrinsic widths");
                    assert!(snapshots[2].1 != snapshots[3].1, "font arrival must affect geometry");
                    assert!(snapshots[2].2 != snapshots[3].2, "font arrival must affect painted pixels");
                    snapshots
                });
                let actual = run(false);
                let expected = run(true);
                assert_eq!(actual.0.len(), expected.0.len());
                for (pass, (a, b)) in actual.0.iter().zip(&expected.0).enumerate() {
                    assert_eq!(a.0, b.0, "first width mismatch: pass={pass} {whitespace}/DPR={scale}");
                    let geometry = first_geometry_difference(&a.1, &b.1);
                    assert_eq!(a.2.len(), b.2.len(), "pixel buffer length: pass={pass}");
                    let pixel = a.2.chunks_exact(4).zip(b.2.chunks_exact(4)).enumerate()
                        .find(|(_, (a, b))| a != b)
                        .map(|(index, (a, b))| {
                            let width = ([320.0, 320.0, 190.0, 190.0][pass] * scale) as usize;
                            (index % width, index / width, a.to_vec(), b.to_vec())
                        });
                    assert!(geometry.is_none() && pixel.is_none(),
                        "pass={pass} {whitespace}/DPR={scale} first geometry (node,char,actual,expected)={geometry:?} first pixel (x,y,actual,expected)={pixel:?}");
                }
                assert_eq!(actual.1[0], 0);
                assert!(expected.1[0] > 0);
                assert!(actual.1[1] < expected.1[1]);
                assert!(actual.1[2] < expected.1[2]);
            }
        }
    }

    #[test]
    fn lazy_intrinsic_preparation_preserves_fallback_widths_and_component_callback_sequence() {
        let run = |eager| evaluate(eager, || {
            let mut engine = LayoutEngine::new();
            let mut doc = crate::parse_html("<style>#item{padding:3px}#item::before{content:'prefix'}</style>\
                <div id=item><widget></widget><div>block fallback</div></div>");
            let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let capture = calls.clone();
            engine.component_registry.register("widget", std::sync::Arc::new(move |_, width| {
                capture.lock().unwrap().push(width.to_bits()); (30.0, 20.0)
            }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
            let id = doc.get_element_by_id("item").unwrap();
            let cold = widths(&engine, doc.get_node(id).unwrap());
            let warm = widths(&engine, doc.get_node(id).unwrap());
            engine.layout(&mut doc, 240.0);
            let mut boxes = Vec::new();
            geometry(&doc.root, &mut boxes);
            let sequence = calls.lock().unwrap().clone();
            assert!(!sequence.is_empty(), "fixture must exercise component callbacks");
            (cold, warm, boxes, sequence)
        });
        let actual = run(false);
        let expected = run(true);
        assert_eq!(actual.0, expected.0);
        assert_eq!(actual.1[0], 0);
        assert!(expected.1[0] > 0);
    }
}

#[cfg(test)]
mod intrinsic_child_box_reuse_tests {
    use super::*;

    fn evaluate<T>(reference: bool, run: impl FnOnce() -> T) -> (T, [usize; 2]) {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { INTRINSIC_BOX_REFERENCE.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(INTRINSIC_BOX_REFERENCE.with(|flag| flag.replace(reference)));
        INTRINSIC_BOX_WORK.with(|work| work.set([0; 2]));
        let result = run();
        (result, INTRINSIC_BOX_WORK.with(Cell::get))
    }

    #[test]
    fn intrinsic_child_box_reuse_resolves_each_child_once_in_cold_and_warm_pairs() {
        let engine = LayoutEngine::new();
        let mut root = WebCore::new("div");
        std::sync::Arc::make_mut(&mut root.style).display = Display::Block;
        root.children = (0..6).map(|index| {
            let mut node = WebCore::new("div");
            let style = std::sync::Arc::make_mut(&mut node.style);
            style.display = Display::Block;
            style.width = CssLength::Px(10.0 + index as f32);
            style.padding_left = CssLength::Px(1.25);
            style.margin_right = CssLength::Px(2.5);
            node
        }).collect();
        for _ in 0..2 {
            let query = || {
                let sizes = engine.intrinsic_sizes(&root, 16.0, 16.0);
                [sizes.min_content.to_bits(), sizes.max_content.to_bits()]
            };
            let actual = evaluate(false, query);
            let expected = evaluate(true, query);
            assert_eq!(actual.0, expected.0);
            assert_eq!(actual.1, [6, 6]);
            assert_eq!(expected.1, [12, 0]);
            assert!(!engine.intrinsic_measurement_memo.is_active());
        }
    }

    #[test]
    fn intrinsic_child_box_reuse_preserves_resize_font_mutation_geometry_and_pixels() {
        for display in ["block", "flex", "grid", "table"] {
            for scale in [1.0, 2.0] {
                let html = format!("<style>body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}\
                    #host{{display:{display};width:min-content;gap:3px;grid-template-columns:auto auto}}\
                    #a{{padding:1ch;border:1px solid;min-width:min-content}}\
                    #b{{padding:2%;margin-left:1em;max-width:max-content}}\
                    #a::before{{content:'prefix ';padding:1px}}\
                    </style><div id=host><div id=a>office <b>longer words</b></div><div id=b>tail</div></div>");
                let run = |reference| evaluate(reference, || {
                    let mut renderer = crate::Renderer::from_font_system(inline_layout::cache_test_font_system(false));
                    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&html), 320.0, 200.0);
                    frame.engine.font_system = Some(&mut renderer.font_system);
                    frame.engine.scale = scale;
                    let mut snapshots = Vec::new();
                    for (pass, width) in [320.0, 320.0, 190.0, 190.0].into_iter().enumerate() {
                        if pass == 2 {
                            let id = frame.doc.get_element_by_id("b").unwrap();
                            frame.doc.set_style_property(id, "padding-left", "7%");
                            frame.resize(width, 200.0);
                            frame.mark_layout_dirty();
                        } else if pass == 3 {
                            let id = frame.doc.get_element_by_id("a").unwrap();
                            frame.doc.set_style_property(id, "font-size", "23px");
                            frame.doc.mark_font_usage_changed();
                            frame.commit_font_change();
                        }
                        frame.update_frame();
                        let mut geometry = Vec::new();
                        Document::walk_all(&frame.doc.root, &mut |node| {
                            geometry.push(format!("{} {:?} {:?} {:?} {} {} {} {:?} {:?}",
                                node.tag, node.layout.margin_rect, node.layout.border_rect,
                                node.layout.content_rect, node.layout.baseline, node.layout.scroll_width,
                                node.layout.scroll_height, node.layout.box_fragments, node.layout.line_cache));
                        });
                        let id = frame.doc.get_element_by_id("host").unwrap();
                        let sizes = frame.engine.intrinsic_sizes(frame.doc.get_node(id).unwrap(), 16.0, 16.0);
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (200.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list();
                        renderer.render(&mut frame.doc, &mut pixels, scale);
                        assert!(pixels.pixels().iter().any(|pixel| pixel.red() < 240));
                        snapshots.push(([sizes.min_content.to_bits(), sizes.max_content.to_bits()],
                            geometry, pixels.data().to_vec()));
                    }
                    snapshots
                });
                let actual = run(false);
                let expected = run(true);
                assert_eq!(actual.0.len(), expected.0.len());
                for (pass, (a, b)) in actual.0.iter().zip(&expected.0).enumerate() {
                    assert_eq!(a.0, b.0, "widths {display}/DPR={scale}/pass={pass}");
                    let geometry = a.1.iter().zip(&b.1).enumerate().find(|(_, (a, b))| a != b);
                    assert_eq!(a.1.len(), b.1.len());
                    let pixel = a.2.chunks_exact(4).zip(b.2.chunks_exact(4)).enumerate()
                        .find(|(_, (a, b))| a != b);
                    assert!(geometry.is_none() && pixel.is_none(),
                        "{display}/DPR={scale}/pass={pass} first geometry={geometry:?} first pixel={pixel:?}");
                }
            }
        }
    }

    #[test]
    fn intrinsic_child_box_reuse_excludes_component_subtrees_without_changing_callbacks() {
        let run = |reference| evaluate(reference, || {
            let mut engine = LayoutEngine::new();
            let mut root = WebCore::new("div");
            let mut wrapper = WebCore::new("div");
            let mut widget = WebCore::new("widget");
            for node in [&mut root, &mut wrapper, &mut widget] {
                let style = std::sync::Arc::make_mut(&mut node.style);
                style.display = Display::Block;
                style.width = CssLength::Auto;
            }
            std::sync::Arc::make_mut(&mut wrapper.style).padding_left = CssLength::Px(2.0);
            wrapper.children.push(widget);
            root.children.push(wrapper);
            let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let capture = calls.clone();
            engine.component_registry.register("widget", std::sync::Arc::new(move |_, width| {
                capture.lock().unwrap().push(width.to_bits()); (30.0, 20.0)
            }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
            let sizes = engine.intrinsic_sizes(&root, 16.0, 16.0);
            let sequence = calls.lock().unwrap().clone();
            assert_eq!(sequence, [0.0f32.to_bits(), f32::MAX.to_bits()],
                "fixture must exercise canonical minimum and maximum callbacks");
            ([sizes.min_content.to_bits(), sizes.max_content.to_bits()], sequence)
        });
        let actual = run(false);
        let expected = run(true);
        assert_eq!(actual.0, expected.0);
        assert_eq!(actual.1, expected.1);
        assert!(actual.1[0] > 0, "fixture must exercise child-box resolution");
        assert_eq!(actual.1[1], 0);
    }
}

#[derive(Clone)]
pub(crate) struct HoverGeometryEntry {
    pub(crate) node_id: u32,
    pub(crate) tag: String,
    pub(crate) text: String,
    pub(crate) child_count: usize,
    shadow_root_id: Option<u32>,
    line_count: usize,
    run_count: usize,
    pub(crate) style: std::sync::Arc<ComputedStyle>,
    pub(crate) border_rect: Rect,
    pub(crate) content_rect: Rect,
}

#[derive(Clone)]
pub(crate) struct HoverGeometrySnapshot(Vec<HoverGeometryEntry>, bool);

#[cfg(test)]
thread_local! {
    static HOVER_CAPTURE_WORK: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

#[cfg(test)]
pub(crate) fn hover_capture_work() -> (usize, usize) {
    HOVER_CAPTURE_WORK.with(std::cell::Cell::get)
}

#[cfg(test)]
mod generated_image_intrinsic_tests {
    use super::*;

    #[test]
    fn generated_image_pseudo_contributes_intrinsic_width_to_parent() {
        let engine = LayoutEngine::new();
        let mut parent = WebCore::new("i");
        std::sync::Arc::make_mut(&mut parent.style).display = Display::Flex;
        let mut pseudo = WebCore::new("::before");
        std::sync::Arc::make_mut(&mut pseudo.style).display = Display::InlineBlock;
        assert!(engine.empty_pseudo_lacks_intrinsic_contribution(&pseudo, 16.0, 16.0));

        let mut image = WebCore::new("img");
        image.image_width = 20;
        image.image_height = 20;
        pseudo.children.push(image);
        assert!(!engine.empty_pseudo_lacks_intrinsic_contribution(&pseudo, 16.0, 16.0));
        parent.children.push(pseudo);
        assert_eq!(engine.min_content_width(&parent, 16.0, 16.0), 20.0);
        assert_eq!(engine.max_content_width(&parent, 16.0, 16.0), 20.0);

        // Child-bearing pseudos are not empty even when their child is not an image.
        let child = &mut parent.children[0].children[0];
        child.tag = "span".into();
        let style = std::sync::Arc::make_mut(&mut child.style);
        style.display = Display::InlineBlock;
        style.width = CssLength::Px(12.0);
        assert!(!engine.empty_pseudo_lacks_intrinsic_contribution(&parent.children[0], 16.0, 16.0));
        assert_eq!(engine.min_content_width(&parent, 16.0, 16.0), 12.0);
        assert_eq!(engine.max_content_width(&parent, 16.0, 16.0), 12.0);
    }
}

#[cfg(test)]
mod nowrap_flex_pair_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn reference<R>(disabled: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { FLEX_INTRINSIC_PAIR_DISABLED.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(FLEX_INTRINSIC_PAIR_DISABLED.with(|flag| flag.replace(disabled)));
        run()
    }

    fn nested(depth: usize) -> WebCore {
        let mut node = WebCore::new(if depth == 0 { "span" } else { "div" });
        let style = Arc::make_mut(&mut node.style);
        if depth == 0 {
            style.width = CssLength::Px(17.25);
        } else {
            style.display = Display::Flex;
            style.column_gap = CssLength::Px(0.125);
            node.children = (0..3).map(|_| nested(depth - 1)).collect();
        }
        node
    }

    #[test]
    fn paired_nowrap_flex_intrinsic_reduces_visits_and_box_resolutions() {
        let root = nested(4);
        let engine = LayoutEngine::new();
        let _pass = engine.flex_content_height_memo.begin_document_pass(&engine, &root);
        let run = |disabled| reference(disabled, || {
            FLEX_INTRINSIC_PAIR_WORK.with(|work| work.set([0; 2]));
            let sizes = engine.intrinsic_sizes(&root, 16.0, 16.0);
            ([sizes.min_content.to_bits(), sizes.max_content.to_bits()],
                FLEX_INTRINSIC_PAIR_WORK.with(Cell::get))
        });
        let actual = run(false);
        let expected = run(true);
        assert_eq!(actual.0, expected.0);
        assert_eq!(actual.1, [120, 120]);
        assert_eq!(expected.1, [240, 240]);
        let _scope = engine.intrinsic_measurement_memo.begin(&engine, &root);
        engine.intrinsic_sizes(&root, 16.0, 16.0);
        FLEX_INTRINSIC_PAIR_WORK.with(|work| work.set([0; 2]));
        engine.intrinsic_sizes(&root, 16.0, 16.0);
        assert_eq!(FLEX_INTRINSIC_PAIR_WORK.with(Cell::get), [0; 2]);
        drop(_scope);
        for basis in [CssLength::Auto, CssLength::Content, CssLength::Px(13.25), CssLength::Percent(25.0)] {
            for grow in [0.0, 0.5, 1.0] {
                let mut root = nested(2);
                Arc::make_mut(&mut root.style).column_gap = CssLength::Px(0.3);
                let style = Arc::make_mut(&mut root.children[0].style);
                style.flex_basis = basis.clone();
                style.flex_grow = grow;
                style.min_width = CssLength::MaxContent;
                style.box_sizing = BoxSizing::BorderBox;
                style.padding_left = CssLength::Px(3.25);
                style.padding_right = CssLength::Px(1.5);
                let mut image = WebCore::new("img");
                image.image_width = 31;
                image.image_height = 17;
                let style = Arc::make_mut(&mut image.style);
                style.width = CssLength::Percent(40.0);
                style.height = CssLength::Percent(50.0);
                style.max_width = CssLength::Percent(80.0);
                root.children.push(image);
                let engine = LayoutEngine::new();
                let _pass = engine.flex_content_height_memo.begin_document_pass(&engine, &root);
                for width in [None, Some(320.0)] {
                    let run = |disabled| reference(disabled, || {
                        let sizes = engine.intrinsic_sizes_with_stretched_height(&root,
                            16.0, 16.0, width, 60.0);
                        [sizes.min_content.to_bits(), sizes.max_content.to_bits()]
                    });
                    assert_eq!(run(false), run(true), "{basis:?}/grow={grow}/width={width:?}");
                }
            }
        }
    }

    #[test]
    fn paired_nowrap_flex_intrinsic_preserves_partial_scalar_hits() {
        for cached_minimum in [false, true] {
            for width_basis in [None, Some(240.0)] {
                for honor_width in [false, true] {
                    for forced_content in [None, Some(37.5)] {
                        let mut root = nested(3);
                        Arc::make_mut(&mut root.children[0].style).padding_left = CssLength::Px(0.375);
                        Arc::make_mut(&mut root.children[1].style).margin_right = CssLength::Px(0.625);
                        let mut image = WebCore::new("img");
                        image.image_width = 40;
                        image.image_height = 20;
                        Arc::make_mut(&mut image.style).height = CssLength::Percent(50.0);
                        root.children.push(image);
                        let engine = LayoutEngine::new();
                        let _pass = engine.flex_content_height_memo.begin_document_pass(&engine, &root);
                        let heights = IntrinsicHeightBasis { containing: Some(60.0), forced_content };
                        let expected = reference(true, || [
                            engine.min_content_width_inner(&root, 16.0, 16.0, honor_width, width_basis, heights).to_bits(),
                            engine.max_content_width_inner(&root, 16.0, 16.0, honor_width, width_basis, heights).to_bits(),
                        ]);
                        let _scope = engine.intrinsic_measurement_memo.begin(&engine, &root);
                        if cached_minimum {
                            engine.min_content_width_inner(&root, 16.0, 16.0, honor_width, width_basis, heights);
                        } else {
                            engine.max_content_width_inner(&root, 16.0, 16.0, honor_width, width_basis, heights);
                        }
                        MIN_CONTENT_EVALUATIONS.with(|count| count.set(0));
                        MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
                        let sizes = engine.nowrap_flex_intrinsic_sizes(&root, 16.0, 16.0,
                            honor_width, width_basis, heights).unwrap();
                        assert_eq!([sizes.min_content.to_bits(), sizes.max_content.to_bits()], expected);
                        let evaluations = [MIN_CONTENT_EVALUATIONS.with(Cell::get),
                            MAX_CONTENT_EVALUATIONS.with(Cell::get)];
                        assert_eq!(evaluations[usize::from(!cached_minimum)], 0,
                            "the cached contribution must not be evaluated again");
                        assert!(evaluations[usize::from(cached_minimum)] > 0);
                        MIN_CONTENT_EVALUATIONS.with(|count| count.set(0));
                        MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
                        engine.nowrap_flex_intrinsic_sizes(&root, 16.0, 16.0,
                            honor_width, width_basis, heights).unwrap();
                        assert_eq!(MIN_CONTENT_EVALUATIONS.with(Cell::get), 0);
                        assert_eq!(MAX_CONTENT_EVALUATIONS.with(Cell::get), 0);
                    }
                }
            }
        }
    }

    fn geometry(node: &WebCore, out: &mut Vec<String>) {
        out.push(format!("{:?}", (
            &node.tag, &node.text, node.layout.border_rect, node.layout.padding_rect,
            node.layout.content_rect, node.layout.margin_rect, node.layout.baseline,
            node.layout.scroll_width, node.layout.scroll_height, &node.layout.box_fragments,
            node.layout.line_cache.iter().map(|line| (
                line.x, line.y, line.width, line.height, line.ascent, line.descent,
                line.text_start, line.text_length, &line.char_x,
                line.extra_space_per_word, line.text_x_offset,
                &line.visual_segments,
            )).collect::<Vec<_>>(),
        )));
        for child in &node.children { geometry(child, out); }
    }

    #[test]
    fn paired_nowrap_flex_intrinsic_cold_resize_font_text_geometry_parity() {
        for direction in ["ltr", "rtl"] {
            for wrap in ["nowrap", "wrap"] {
                for scale in [1.0, 2.0] {
                    let html = format!("<style>body{{margin:0;font:16px/20px 'Rune Cache Fixture';background:white}}.row{{display:flex;flex-wrap:{wrap};direction:{direction};gap:3px}}#host{{width:85%;align-items:baseline}}#item{{flex-basis:content;min-width:auto}}.basis{{flex:1 1 12px;min-width:8px;box-sizing:border-box;padding:2px}}</style><div class=row id=host><div class=row id=item><span id=text>abc אבג wrapping words</span><div class=row><span class=basis>more words</span><img width=31 height=17 style='width:40%;max-width:80%'><span style='min-width:max-content'>last</span></div></div><span style='flex-basis:25%;min-width:0'>tail</span></div>");
                    let run = |disabled| reference(disabled, || {
                        let mut fonts = inline_layout::cache_test_font_system(false);
                        fonts.db_mut().set_serif_family("Rune Cache Fixture");
                        fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
                        let mut renderer = crate::Renderer::from_font_system(fonts);
                        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&html), 500.0, 400.0);
                        frame.engine.font_system = Some(&mut renderer.font_system);
                        frame.engine.scale = scale;
                        let mut snapshots = Vec::new();
                        for (pass, width) in [500.0, 180.0, 640.0, 640.0].into_iter().enumerate() {
                            if pass == 1 || pass == 2 {
                                let id = frame.doc.get_element_by_id("item").unwrap();
                                frame.doc.set_attribute(id, "style", "font-size:21px;flex-basis:content;min-width:0;padding:3%");
                                let text_id = frame.doc.get_element_by_id("text").unwrap();
                                frame.set_text_content(text_id, "changed אבג longer content");
                                frame.resize(width, 400.0);
                                frame.mark_layout_dirty();
                            } else if pass == 3 {
                                let changed = inline_layout::cache_test_font_system(true);
                                let mut face = changed.db().faces().next().unwrap().clone();
                                face.id = fontdb::ID::dummy();
                                face.families = vec![("Rune Changed Fixture".into(), fontdb::Language::English_UnitedStates)];
                                let count = renderer.font_system.db().len();
                                renderer.font_system.db_mut().push_face_info(face);
                                assert_eq!(renderer.font_system.db().len(), count + 1);
                                let id = frame.doc.get_element_by_id("host").unwrap();
                                frame.doc.set_style_property(id, "font-family", "'Rune Changed Fixture'");
                                frame.doc.mark_font_usage_changed();
                                frame.mark_layout_dirty();
                            }
                            frame.update_frame();
                            let mut shaped_lines = 0;
                            Document::walk_all(&frame.doc.root, &mut |node| {
                                for line in &node.layout.line_cache {
                                    assert_eq!(line.char_x.len(), line.text_length + 1);
                                    if line.text_length > 0 && !line.visual_segments.is_empty() {
                                        shaped_lines += 1;
                                    }
                                }
                            });
                            assert!(shaped_lines > 0, "the deterministic font fixture must shape text");
                            let mut snapshot = Vec::new();
                            geometry(&frame.doc.root, &mut snapshot);
                            let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (400.0 * scale) as u32).unwrap();
                            renderer.invalidate_display_list();
                            renderer.render(&mut frame.doc, &mut pixels, scale);
                            snapshots.push((snapshot, pixels.data().to_vec()));
                        }
                        assert_ne!(snapshots[2].0, snapshots[3].0, "registered font must change measured geometry");
                        assert_ne!(snapshots[2].1, snapshots[3].1, "registered font must change painted text");
                        snapshots
                    });
                    assert_eq!(run(false), run(true), "{direction}/{wrap}/DPR={scale}");
                }
            }
        }
    }

    #[test]
    fn paired_nowrap_flex_intrinsic_rejections_and_callback_sequence_match_scalars() {
        for rejection in ["wrap", "width", "ratio", "subgrid", "callback"] {
            let mut root = nested(1);
            let calls = Arc::new(Mutex::new(Vec::new()));
            let mut engine = LayoutEngine::new();
            match rejection {
                "wrap" => Arc::make_mut(&mut root.style).flex_wrap = FlexWrap::Wrap,
                "width" => Arc::make_mut(&mut root.style).width = CssLength::Percent(50.0),
                "ratio" => Arc::make_mut(&mut root.style).aspect_ratio = Some(2.0),
                "subgrid" => Arc::make_mut(&mut root.children[0].style).subgrid_columns = true,
                "callback" => {
                    root.children[0].tag = "widget".into();
                    Arc::make_mut(&mut root.children[0].style).width = CssLength::Auto;
                    let capture = calls.clone();
                    engine.component_registry.register("widget", Arc::new(move |_, width| {
                        capture.lock().unwrap().push(width.to_bits()); (30.0, 20.0)
                    }), Arc::new(|_, _, _, _, _, _, _| {}));
                }
                _ => unreachable!(),
            }
            let _pass = engine.flex_content_height_memo.begin_document_pass(&engine, &root);
            let _scope = engine.intrinsic_measurement_memo.begin(&engine, &root);
            assert!(engine.nowrap_flex_intrinsic_sizes(&root, 16.0, 16.0,
                true, None, IntrinsicHeightBasis::default()).is_none(), "{rejection}");
            drop(_scope);
            let run = |disabled| reference(disabled, || {
                calls.lock().unwrap().clear();
                let sizes = engine.intrinsic_sizes_with_width_basis(&root, 16.0, 16.0, 320.0);
                ([sizes.min_content.to_bits(), sizes.max_content.to_bits()], calls.lock().unwrap().clone())
            });
            let actual = run(false);
            assert_eq!(actual, run(true), "{rejection}");
            if rejection == "callback" {
                assert_eq!(actual.1, [0.0f32.to_bits(), f32::MAX.to_bits()]);
            }
        }
    }
}

#[cfg(test)]
mod flex_content_auto_reuse_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn reference<R>(disabled: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { FLEX_CONTENT_AUTO_REUSE_DISABLED.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(FLEX_CONTENT_AUTO_REUSE_DISABLED.with(|flag| flag.replace(disabled)));
        run()
    }

    fn fixture() -> WebCore {
        let mut root = WebCore::new("div");
        root.node_id = 1;
        Arc::make_mut(&mut root.style).display = Display::Flex;
        let mut child = WebCore::new("#text");
        child.node_id = 2;
        child.text = "office longer words".into();
        let style = Arc::make_mut(&mut child.style);
        style.flex_basis = CssLength::Content;
        style.flex_grow = 1.0;
        root.children.push(child);
        root
    }

    #[test]
    fn flex_content_auto_reuse_scalar_and_pair_remove_one_query_cold_and_warm() {
        for paired in [false, true] {
            let root = fixture();
            let mut fonts = Box::new(inline_layout::cache_test_font_system(false));
            let mut engine = LayoutEngine::new();
            engine.font_system = Some(&mut *fonts);
            let _pass = engine.flex_content_height_memo.begin_document_pass(&engine, &root);
            let run = |disabled| reference(disabled, || {
                let _scope = engine.intrinsic_measurement_memo.begin(&engine, &root);
                MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
                FLEX_CONTENT_AUTO_REUSE_COUNT.with(|count| count.set(0));
                let query = || if paired {
                    engine.nowrap_flex_intrinsic_sizes(&root, 16.0, 16.0,
                        true, None, IntrinsicHeightBasis::default()).unwrap().max_content
                } else { engine.max_content_width(&root, 16.0, 16.0) };
                let cold = query();
                let evaluations = MAX_CONTENT_EVALUATIONS.with(Cell::get);
                let reuses = FLEX_CONTENT_AUTO_REUSE_COUNT.with(Cell::get);
                MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
                let warm = query();
                assert_eq!(cold.to_bits(), warm.to_bits());
                assert_eq!(MAX_CONTENT_EVALUATIONS.with(Cell::get), 0);
                (cold.to_bits(), evaluations, reuses)
            });
            let actual = run(false);
            let expected = run(true);
            assert_eq!(actual.0, expected.0);
            assert_eq!(actual.1 + 1, expected.1, "exactly one redundant child query: paired={paired}");
            assert_eq!(actual.2, 1);
            assert_eq!(expected.2, 0);
        }
    }

    #[test]
    fn flex_content_auto_reuse_preserves_percentage_and_forced_height_bases() {
        let mut root = fixture();
        Arc::make_mut(&mut root.style).height = CssLength::Percent(50.0);
        let mut image = WebCore::new("img");
        image.node_id = 3; image.image_width = 200; image.image_height = 100;
        let style = Arc::make_mut(&mut image.style);
        style.flex_basis = CssLength::Content; style.flex_grow = 1.0;
        style.height = CssLength::Percent(25.0);
        root.children.push(image);
        let engine = LayoutEngine::new();
        let _pass = engine.flex_content_height_memo.begin_document_pass(&engine, &root);
        for paired in [false, true] {
            for width in [None, Some(300.0)] {
                for heights in [IntrinsicHeightBasis::default(),
                    IntrinsicHeightBasis { containing: Some(600.0), forced_content: None },
                    IntrinsicHeightBasis { containing: Some(600.0), forced_content: Some(120.0) }] {
                    let run = |disabled| reference(disabled, || {
                        let _scope = engine.intrinsic_measurement_memo.begin(&engine, &root);
                        FLEX_CONTENT_AUTO_REUSE_COUNT.with(|count| count.set(0));
                        let value = if paired {
                            engine.nowrap_flex_intrinsic_sizes(&root, 16.0, 16.0,
                                true, width, heights).unwrap().max_content
                        } else { engine.max_content_width_inner(&root, 16.0, 16.0, true, width, heights) };
                        assert_eq!(FLEX_CONTENT_AUTO_REUSE_COUNT.with(Cell::get), if disabled { 0 } else { 2 });
                        value.to_bits()
                    });
                    assert_eq!(run(false), run(true), "paired={paired} width={width:?} height={:?}",
                        (heights.containing, heights.forced_content));
                }
            }
        }
    }

    #[test]
    fn flex_content_auto_reuse_keeps_specified_width_callback_subgrid_and_no_pass_fallback() {
        for rejection in ["width", "percentage", "subgrid", "callback", "no-pass"] {
            let mut root = fixture();
            let mut engine = LayoutEngine::new();
            let calls = Arc::new(Mutex::new(Vec::new()));
            match rejection {
                "width" => Arc::make_mut(&mut root.children[0].style).width = CssLength::Px(35.0),
                "percentage" => Arc::make_mut(&mut root.children[0].style).width = CssLength::Percent(50.0),
                "subgrid" => Arc::make_mut(&mut root.children[0].style).subgrid_columns = true,
                "callback" => {
                    root.children[0].tag = "intrinsic-probe".into();
                    let capture = calls.clone();
                    engine.component_registry.register("intrinsic-probe", Arc::new(move |_, width| {
                        capture.lock().unwrap().push(width.to_bits()); (30.0, 20.0)
                    }), Arc::new(|_, _, _, _, _, _, _| {}));
                }
                _ => {}
            }
            let _pass = (rejection != "no-pass")
                .then(|| engine.flex_content_height_memo.begin_document_pass(&engine, &root));
            let run = |disabled| reference(disabled, || {
                calls.lock().unwrap().clear();
                MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
                FLEX_CONTENT_AUTO_REUSE_COUNT.with(|count| count.set(0));
                let value = engine.max_content_width(&root, 16.0, 16.0);
                assert_eq!(FLEX_CONTENT_AUTO_REUSE_COUNT.with(Cell::get), 0);
                (value.to_bits(), MAX_CONTENT_EVALUATIONS.with(Cell::get), calls.lock().unwrap().clone())
            });
            let actual = run(false);
            assert_eq!(actual, run(true), "{rejection}");
            if rejection == "callback" {
                assert_eq!(actual.2, [f32::MAX.to_bits(), f32::MAX.to_bits()]);
            }
        }
    }

    fn geometry(node: &WebCore, parent_id: u32, path: &mut Vec<usize>, out: &mut Vec<String>,
        styles: &mut Vec<Arc<ComputedStyle>>) {
        // Fresh documents allocate pseudo IDs from a process-global counter.
        // Authenticate their authored owner/role/path, not cross-run raw IDs.
        let identity = if node.tag == "::before" {
            assert!(crate::dom::arena::is_shadow_node_id(node.node_id));
            assert_ne!(parent_id, 0);
            (None, Some(parent_id))
        } else { (Some(node.node_id), None) };
        out.push(format!("{:?}", (identity, &node.tag, &*path, &node.text, node.layout.content_rect,
            node.layout.border_rect, node.layout.margin_rect, node.layout.baseline,
            node.layout.scroll_width, node.layout.scroll_height, &node.layout.box_fragments,
            node.layout.line_cache.iter().map(|line| (line.x, line.y, line.width, line.height,
                line.ascent, line.descent, line.text_start, line.text_length, &line.char_x)).collect::<Vec<_>>())));
        styles.push(node.style.clone());
        for (index, child) in node.children.iter().enumerate() {
            path.push(index); geometry(child, node.node_id, path, out, styles); path.pop();
        }
    }

    #[test]
    fn flex_content_auto_reuse_cold_warm_resize_and_font_arrival_geometry_pixels() {
        let html = "<style>body{margin:0;background:white;font:16px/20px 'Later Flex Content','Rune Cache Fixture'}\
            #row{display:flex;width:max-content}#item{display:flex;flex-basis:content;flex-grow:1;min-width:0}\
            #item>span{flex-basis:content;flex-grow:1;min-width:0}#item::before{content:'prefix ';font-size:125%}\
            </style><div id=row><div id=item><span>office longer words</span><span>tail glyphs</span></div></div>";
        for scale in [1.0, 2.0] {
            let run = |disabled| reference(disabled, || {
                let _environment = inline_layout::capture_font_metric_environment().install();
                inline_layout::set_font_metric_override("Later Flex Content",
                    inline_layout::FontMetricOverride { size_adjust: Some(1.25), ..Default::default() });
                let mut renderer = crate::Renderer::from_font_system(inline_layout::cache_test_font_system(false));
                assert_eq!(inline_layout::font_size_adjust_scale(&renderer.font_system,
                    "Later Flex Content, Rune Cache Fixture"), 1.0);
                let mut frame = crate::frame::EngineFrame::new(crate::parse_html(html), 320.0, 200.0);
                frame.engine.font_system = Some(&mut renderer.font_system);
                frame.engine.scale = scale;
                let mut snapshots = Vec::new();
                let mut pseudo_identity = None;
                for (pass, width) in [320.0, 320.0, 190.0, 190.0].into_iter().enumerate() {
                    if pass == 2 { frame.resize(width, 200.0); frame.mark_layout_dirty(); }
                    if pass == 3 {
                        let mut face = renderer.font_system.db().faces().next().unwrap().clone();
                        face.id = fontdb::ID::dummy();
                        face.families = vec![("Later Flex Content".into(), fontdb::Language::English_UnitedStates)];
                        let count = renderer.font_system.db().len();
                        renderer.font_system.db_mut().push_face_info(face);
                        assert_eq!(renderer.font_system.db().len(), count + 1);
                        assert_eq!(inline_layout::font_size_adjust_scale(&renderer.font_system,
                            "Later Flex Content, Rune Cache Fixture"), 1.25);
                        frame.doc.mark_font_usage_changed(); frame.commit_font_change();
                    }
                    frame.update_frame();
                    let item = frame.doc.get_element_by_id("item").unwrap();
                    let pseudos: Vec<_> = frame.doc.get_node(item).unwrap().children.iter()
                        .filter(|node| node.tag == "::before").collect();
                    assert_eq!(pseudos.len(), 1, "the same authored owner must generate exactly one before role");
                    let id = pseudos[0].node_id;
                    assert!(crate::dom::arena::is_shadow_node_id(id));
                    if let Some(previous) = pseudo_identity {
                        assert_eq!(id, previous, "pseudo identity must remain stable within each run: pass={pass}");
                    } else { pseudo_identity = Some(id); }
                    let sizes = {
                        let _pass = frame.engine.flex_content_height_memo.begin_document_pass(&frame.engine, &frame.doc.root);
                        frame.engine.intrinsic_sizes(frame.doc.get_node(item).unwrap(), 16.0, 16.0)
                    };
                    let mut boxes = Vec::new();
                    let mut styles = Vec::new();
                    geometry(&frame.doc.root, 0, &mut Vec::new(), &mut boxes, &mut styles);
                    let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (200.0 * scale) as u32).unwrap();
                    renderer.invalidate_display_list(); renderer.render(&mut frame.doc, &mut pixels, scale);
                    snapshots.push(([sizes.min_content.to_bits(), sizes.max_content.to_bits()], boxes, pixels.data().to_vec(), styles));
                }
                assert_ne!(snapshots[2].0, snapshots[3].0, "font arrival must change intrinsic metrics");
                assert!(snapshots[2].1 != snapshots[3].1, "font arrival must change geometry");
                assert!(snapshots[2].2 != snapshots[3].2, "font arrival must change pixels");
                snapshots
            });
            let actual = run(false);
            let expected = run(true);
            for (pass, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                assert_eq!(actual.0, expected.0, "widths pass={pass} DPR={scale}");
                let node = actual.1.iter().zip(&expected.1).position(|(a, b)| a != b);
                assert_eq!(actual.1.len(), expected.1.len());
                if let Some(node) = node {
                    panic!("first geometry difference node={node} pass={pass} DPR={scale}\nactual={}\nexpected={}",
                        actual.1[node], expected.1[node]);
                }
                assert_eq!(actual.3.len(), expected.3.len());
                let style = actual.3.iter().zip(&expected.3).position(|(a, b)| a != b);
                assert!(style.is_none(), "first style difference node={style:?} pass={pass} DPR={scale}");
                assert_eq!(actual.2.len(), expected.2.len());
                let pixel = actual.2.iter().zip(&expected.2).position(|(a, b)| a != b);
                assert!(pixel.is_none(), "first pixel byte difference={pixel:?} pass={pass} DPR={scale}");
            }
        }
    }
}

#[cfg(test)]
mod nested_intrinsic_minimum_tests {
    use super::*;

    #[test]
    fn intrinsic_keyword_queries_only_measure_the_requested_bound() {
        let engine = LayoutEngine::new();
        let mut image = WebCore::new("img");
        image.image_width = 80;
        image.image_height = 40;
        for (kind, expected_min, expected_max) in [
            (CssLength::MinContent, 1, 0),
            (CssLength::MaxContent, 0, 1),
            (CssLength::FitContent, 1, 1),
        ] {
            MIN_CONTENT_EVALUATIONS.with(|count| count.set(0));
            MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
            assert_eq!(engine.intrinsic_width(&kind, &image, 60.0, 16.0, 16.0, 100.0), 80.0);
            MIN_CONTENT_EVALUATIONS.with(|count| assert_eq!(count.get(), expected_min, "{kind:?}"));
            MAX_CONTENT_EVALUATIONS.with(|count| assert_eq!(count.get(), expected_max, "{kind:?}"));
        }
    }

    #[test]
    fn shared_intrinsic_keyword_results_match_bounds_across_layout_modes() {
        let engine = LayoutEngine::new();
        for display in ["block", "flex", "grid", "inline-block"] {
            let doc = crate::tests::harness::parse_and_layout(&format!(
                "<style>#item{{display:{display};font-size:125%;gap:8px}}\
                 span{{display:inline-block;width:40px}}\
                 img{{width:80px;height:40px}}</style>\
                 <div id=item><span>one</span> <img><span>two</span></div>"), 320.0);
            let node = crate::dom::query_selector(&doc.root, "#item").unwrap();
            for parent_font in [12.0, 20.0] {
                let minimum = engine.min_content_width_of_content(node, parent_font, 16.0);
                let maximum = engine.max_content_width_of_content(node, parent_font, 16.0);
                for available in [40.0, 120.0, 400.0] {
                    for (kind, expected) in [
                        (CssLength::MinContent, minimum),
                        (CssLength::MaxContent, maximum),
                        (CssLength::FitContent, maximum.min(available).max(minimum)),
                        (CssLength::FitContentArg(Box::new(CssLength::Percent(50.0))),
                            maximum.min(160.0).max(minimum)),
                    ] {
                        assert_eq!(engine.intrinsic_width(&kind, node, available,
                            parent_font, 16.0, 320.0), expected, "{display}/{kind:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn paired_intrinsic_measurement_reuses_nested_grid_queries_without_stale_results() {
        let engine = LayoutEngine::new();
        let doc = crate::tests::harness::parse_and_layout(
            "<style>.grid{display:grid;grid-template-columns:auto auto;gap:4px}\
             img{width:80px;height:40px}</style><div id=item class=grid>\
             <div class=grid><div class=grid><img><img></div><img></div><img></div>", 320.0);
        let mut node = crate::dom::query_selector(&doc.root, "#item").unwrap().clone();
        for font in [12.0, 20.0] {
            engine.intrinsic_measurement_memo.set_disabled(false);
            MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
            let actual = engine.intrinsic_sizes(&node, font, 16.0);
            let measured = MAX_CONTENT_EVALUATIONS.with(Cell::get);
            engine.intrinsic_measurement_memo.set_disabled(true);
            MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
            let expected = engine.intrinsic_sizes(&node, font, 16.0);
            let uncached = MAX_CONTENT_EVALUATIONS.with(Cell::get);
            assert_eq!(actual.min_content, expected.min_content);
            assert_eq!(actual.max_content, expected.max_content);
            assert!(measured < uncached, "nested grid measurements: {measured} vs {uncached}");
            assert!(!engine.intrinsic_measurement_memo.is_active());
            std::sync::Arc::make_mut(&mut node.children[1].style).width = CssLength::Px(160.0);
        }
        engine.intrinsic_measurement_memo.set_disabled(false);
    }

    #[test]
    fn paired_inline_measurement_collects_once_and_preserves_indent_and_font_results() {
        let engine = LayoutEngine::new();
        let doc = crate::tests::harness::parse_and_layout(
            "<style>#item{text-indent:12px;white-space:normal;font-size:125%}</style>\
             <div id=item>one <b>longer words</b> three</div>", 320.0);
        let node = crate::dom::query_selector(&doc.root, "#item").unwrap();
        for font in [12.0, 20.0] {
            engine.intrinsic_measurement_memo.set_disabled(false);
            INLINE_INTRINSIC_COLLECTIONS.with(|count| count.set(0));
            let actual = engine.intrinsic_sizes(node, font, 16.0);
            let measured = INLINE_INTRINSIC_COLLECTIONS.with(Cell::get);
            engine.intrinsic_measurement_memo.set_disabled(true);
            INLINE_INTRINSIC_COLLECTIONS.with(|count| count.set(0));
            let expected = engine.intrinsic_sizes(node, font, 16.0);
            let uncached = INLINE_INTRINSIC_COLLECTIONS.with(Cell::get);
            assert_eq!(actual.min_content, expected.min_content);
            assert_eq!(actual.max_content, expected.max_content);
            assert!(measured > 0);
            assert_eq!(measured * 2, uncached);
        }
        engine.intrinsic_measurement_memo.set_disabled(false);
    }

    #[test]
    fn intrinsic_width_constraints_share_collection_and_release_before_mutation() {
        let engine = LayoutEngine::new();
        let doc = crate::tests::harness::parse_and_layout(
            "<style>#item{min-width:min-content;max-width:max-content;font-size:125%}</style>\
             <div id=item>one <b>longer words</b> three</div>", 320.0);
        let mut node = crate::dom::query_selector(&doc.root, "#item").unwrap().clone();
        for font in [12.0, 20.0] {
            for width in [10.0, 100.0, 1000.0] {
                let mut actual = ResolvedBox::default();
                actual.content_width = Some(width);
                let mut expected = actual.clone();
                engine.intrinsic_measurement_memo.set_disabled(false);
                INLINE_INTRINSIC_COLLECTIONS.with(|count| count.set(0));
                engine.clamp_resolved_content_width(&mut actual, &node, 320.0, font, 16.0);
                let cached = INLINE_INTRINSIC_COLLECTIONS.with(Cell::get);
                assert!(!engine.intrinsic_measurement_memo.is_active());
                engine.intrinsic_measurement_memo.set_disabled(true);
                INLINE_INTRINSIC_COLLECTIONS.with(|count| count.set(0));
                engine.clamp_resolved_content_width(&mut expected, &node, 320.0, font, 16.0);
                let uncached = INLINE_INTRINSIC_COLLECTIONS.with(Cell::get);
                assert_eq!(actual.content_width, expected.content_width);
                assert!(cached > 0);
                assert_eq!(cached * 2, uncached);
            }
            node.children[0].text.push_str(" additional words");
        }
        engine.intrinsic_measurement_memo.set_disabled(false);
    }

    #[test]
    fn nested_intrinsic_minimum_floors_reuse_descendants_in_block_and_flex() {
        let engine = LayoutEngine::new();
        for display in [Display::Block, Display::Flex] {
            let mut node = WebCore::new("img");
            node.image_width = 80;
            node.image_height = 40;
            for _ in 0..8 {
                let mut parent = WebCore::new("div");
                let style = std::sync::Arc::make_mut(&mut parent.style);
                style.display = display;
                style.min_width = CssLength::MinContent;
                parent.children.push(node);
                node = parent;
            }
            engine.intrinsic_measurement_memo.set_disabled(false);
            MIN_CONTENT_EVALUATIONS.with(|count| count.set(0));
            let actual = engine.min_content_width(&node, 16.0, 16.0);
            let cached = MIN_CONTENT_EVALUATIONS.with(Cell::get);
            assert!(!engine.intrinsic_measurement_memo.is_active());
            engine.intrinsic_measurement_memo.set_disabled(true);
            MIN_CONTENT_EVALUATIONS.with(|count| count.set(0));
            let expected = engine.min_content_width(&node, 16.0, 16.0);
            let uncached = MIN_CONTENT_EVALUATIONS.with(Cell::get);
            assert_eq!(actual, expected);
            assert_eq!(actual, 80.0);
            assert!(cached * 8 < uncached, "{display:?}: {cached} vs {uncached}");
        }
        engine.intrinsic_measurement_memo.set_disabled(false);
    }

    #[test]
    fn growing_row_intrinsic_contribution_reuses_auto_basis_without_changing_other_bases() {
        let engine = LayoutEngine::new();
        for basis in [CssLength::Auto, CssLength::Content, CssLength::Px(0.0), CssLength::Percent(50.0)] {
            for declared_width in [24.0, 60.0] {
                let mut leaf = WebCore::new("img");
                leaf.image_width = 40;
                leaf.image_height = 20;
                let mut child = WebCore::new("div");
                let style = std::sync::Arc::make_mut(&mut child.style);
                style.display = Display::Flex;
                style.flex_grow = 1.0;
                style.flex_basis = basis.clone();
                style.width = CssLength::Px(declared_width);
                child.children.push(leaf);
                let expected = if matches!(basis, CssLength::Content) { declared_width.max(40.0) } else { declared_width };
                let mut parent = WebCore::new("div");
                std::sync::Arc::make_mut(&mut parent.style).display = Display::Flex;
                parent.children.push(child);
                assert_eq!(engine.max_content_width(&parent, 16.0, 16.0), expected, "{basis:?}");
            }
        }

        let mut nested = WebCore::new("img");
        nested.image_width = 40;
        nested.image_height = 20;
        for _ in 0..20 {
            let mut row = WebCore::new("div");
            let style = std::sync::Arc::make_mut(&mut row.style);
            style.display = Display::Flex;
            style.flex_grow = 1.0;
            row.children.push(nested);
            nested = row;
        }
        MAX_CONTENT_EVALUATIONS.with(|count| count.set(0));
        assert_eq!(engine.max_content_width(&nested, 16.0, 16.0), 40.0);
        MAX_CONTENT_EVALUATIONS.with(|count| assert_eq!(count.get(), 21,
            "each nested auto-basis row must measure its child only once"));
    }

    #[test]
    fn nested_flex_button_max_content_minimum_prevents_wrapper_shrink() {
        for direction in ["ltr", "rtl"] {
            let doc = crate::tests::harness::parse_and_layout(&format!(r#"
                <style>body{{margin:0}}#row{{display:flex;width:100px;direction:{direction}}}
                #link{{display:block}}#button{{display:flex;min-width:max-content;
                padding:0 12px;border:1px solid;box-sizing:border-box;font-size:14px}}
                #icon{{width:18px;height:18px;margin-right:5px;flex:none}}
                #title{{font-size:16px}}.word{{display:inline-block;width:35px;height:20px}}
                </style><div id=row><a id=link><div id=button><div id=icon></div>
                <div id=title><span class=word></span> <span class=word></span></div></div></a></div>"#),800.0);
            let link = crate::dom::query_selector(&doc.root,"#link").unwrap();
            let button = crate::dom::query_selector(&doc.root,"#button").unwrap();
            assert!(link.layout.border_rect.w >= 119.0,"{direction}: {:?}",link.layout.border_rect);
            assert!((button.layout.border_rect.w-link.layout.border_rect.w).abs()<0.01,"{direction}: {:?}",button.layout.border_rect);
            assert!((button.layout.border_rect.x-link.layout.border_rect.x).abs()<0.01,"{direction}: {:?}",button.layout.border_rect);
        }
    }
}

#[cfg(test)]
mod hover_geometry_tests {
    use super::*;

    #[test]
    fn same_target_hover_layout_exact_chain_work_on_late_deep_and_duplicate_targets() {
        use crate::css::cascade_incremental::HOVER_CHAIN_WALK_VISITS;
        for case in ["late-local", "late-ancestor", "deep", "duplicate"] {
            let rows = "<div></div>".repeat(128);
            let class = if case == "late-local" { "local" } else { "anchor" };
            let tail = format!("<div id=target class={class}><span></span></div>");
            let tail = if case == "deep" {
                format!("{}{tail}{}", "<section>".repeat(32), "</section>".repeat(32))
            } else { tail };
            let mut doc = crate::parse_html(&format!(
                "<style>div{{height:1px}}.local:hover{{color:red}}.anchor:hover span{{color:blue}}</style>{rows}{tail}"));
            let target = doc.get_element_by_id("target").unwrap();
            if case == "duplicate" {
                let mut alias = doc.find_webcore(target).unwrap().clone();
                alias.attributes.insert("class", "local");
                doc.root.children.push(alias); doc.rebuild_node_index();
            }
            let mut engine = LayoutEngine::new(); engine.viewport_h = 180.0;
            engine.layout(&mut doc, 320.0);
            for target in [target, u32::MAX, 0] {
                doc.hovered_box = target; doc.prev_hovered_box = target;
                engine.invalidate_cascade(); engine.layout(&mut doc, 320.0);
                // Count the original two-DFS expression on this exact tree.
                HOVER_CHAIN_WALK_VISITS.with(|count| count.set(0));
                let old = crate::css::build_hover_chain(&doc.root, target);
                let new = crate::css::build_hover_chain(&doc.root, target);
                assert_eq!(old, new);
                let baseline = HOVER_CHAIN_WALK_VISITS.with(std::cell::Cell::get);
                if target != 0 { assert!(baseline > 256); } else { assert_eq!(baseline, 0); }
                HOVER_CHAIN_WALK_VISITS.with(|count| count.set(0));
                doc.hover_changed = true;
                let (_, paths) = resize_provenance_counts::measure(|| engine.layout(&mut doc, 320.0));
                assert_eq!(paths, [0, 1, 0]);
                assert!(engine.last_layout_was_hover_noop, "{case} target={target}");
                let actual = HOVER_CHAIN_WALK_VISITS.with(std::cell::Cell::get);
                assert_eq!(actual * 2, baseline, "{case} target={target}");
                assert!(!doc.has_dirty_layout());
            }
        }
    }

    fn shadow_fixture() -> WebCore {
        let mut root = WebCore::new("div");
        root.node_id = 1;
        let mut sibling = WebCore::new("button");
        sibling.node_id = 2;
        let mut host = WebCore::new("aside");
        host.node_id = 3;
        host.attach_shadow(ShadowMode::Closed, "");
        let mut text = WebCore::new("span");
        text.node_id = 4;
        text.text = "Extension".into();
        let mut other = WebCore::new("span");
        other.node_id = 5;
        host.shadow_root.as_mut().unwrap().children = vec![text, other];
        root.children = vec![sibling, host];
        root
    }

    #[test]
    fn fused_hover_capture_preserves_native_and_layout_identity_policies() {
        let shadow = shadow_fixture();
        assert!(HoverGeometrySnapshot::capture_for_native(&shadow).is_none());
        assert!(HoverGeometrySnapshot::capture(&shadow).is_some());

        let mut root = WebCore::new("div");
        root.node_id = 1;
        let mut first = WebCore::new("span");
        first.node_id = 2;
        first.text = "First".into();
        let mut second = first.clone();
        second.text = "Second".into();
        root.children = vec![first, second];
        let native = HoverGeometrySnapshot::capture_for_native(&root).unwrap();
        assert!(HoverGeometrySnapshot::capture(&root).is_none());
        assert!(HoverGeometrySnapshot::capture_for_layout(&root, Some(&native)).is_none());

        for child in &mut root.children { child.node_id = 0; }
        let native = HoverGeometrySnapshot::capture_for_native(&root).unwrap();
        let before = hover_capture_work();
        let borrowed = HoverGeometrySnapshot::capture_for_layout(&root, Some(&native)).unwrap();
        assert!(matches!(&borrowed, std::borrow::Cow::Borrowed(snapshot)
            if std::ptr::eq(*snapshot, &native)));
        assert_eq!(hover_capture_work(), before, "borrowing must not recapture strings or nodes");
        let canonical = HoverGeometrySnapshot::capture(&root).unwrap();
        assert_eq!(native.entries().len(), canonical.entries().len());
        for (a, b) in native.entries().iter().zip(canonical.entries()) {
            assert_eq!((a.node_id, &a.tag, &a.text, a.child_count, a.shadow_root_id,
                a.line_count, a.run_count, &a.style, a.border_rect, a.content_rect),
                (b.node_id, &b.tag, &b.text, b.child_count, b.shadow_root_id,
                b.line_count, b.run_count, &b.style, b.border_rect, b.content_rect));
        }
        assert!(borrowed.can_reuse(&root));
        root.children.swap(0, 1);
        assert!(!borrowed.can_reuse(&root), "anonymous node order remains exact");
    }

    #[test]
    fn unchanged_unrelated_shadow_tree_allows_paint_only_hover_reuse() {
        let mut root = shadow_fixture();
        let snapshot = HoverGeometrySnapshot::capture(&root).unwrap();
        assert_eq!(snapshot.0.len(), 5);
        std::sync::Arc::make_mut(&mut root.children[0].style).background_color =
            Color::rgb(90, 80, 70);
        assert!(snapshot.can_reuse(&root));
    }

    #[test]
    fn shadow_geometry_text_font_order_and_attachment_changes_reject_reuse() {
        let original = shadow_fixture();
        let snapshot = HoverGeometrySnapshot::capture(&original).unwrap();
        for change in 0..7 {
            let mut root = original.clone();
            let host = &mut root.children[1];
            match change {
                0 => {
                    std::sync::Arc::make_mut(&mut host.effective_children_mut()[0].style).width =
                        CssLength::Px(80.0);
                }
                1 => host.effective_children_mut()[0].text = "Changed".into(),
                2 => {
                    std::sync::Arc::make_mut(&mut host.effective_children_mut()[0].style).font_family =
                        "serif".into();
                }
                3 => host.effective_children_mut().swap(0, 1),
                4 => {
                    // Preserve effective children while detaching the shadow root.
                    host.children = host.shadow_root.take().unwrap().children;
                }
                5 => host.shadow_root.as_mut().unwrap().node_id += 1,
                6 => host.effective_children_mut().push(WebCore::new("span")),
                _ => unreachable!(),
            }
            assert!(!snapshot.can_reuse(&root), "change {change}");
        }
        let mut host = WebCore::new("aside");
        let before = HoverGeometrySnapshot::capture(&host).unwrap();
        host.attach_shadow(ShadowMode::Open, "");
        assert!(!before.can_reuse(&host));
    }

    #[test]
    fn slots_capture_projected_nodes_once_and_reject_duplicate_effective_ids() {
        let mut host = WebCore::new("div");
        host.node_id = 1;
        let mut light = WebCore::new("span");
        light.node_id = 2;
        light.text = "Slotted".into();
        host.children.push(light);
        host.attach_shadow(ShadowMode::Open, "");
        let mut slot = WebCore::new("slot");
        slot.node_id = 3;
        host.shadow_root.as_mut().unwrap().children.push(slot);
        host.resolve_slots(400.0, 300.0);
        let snapshot = HoverGeometrySnapshot::capture(&host).unwrap();
        assert_eq!(snapshot.0.len(), 3);
        assert_eq!(snapshot.0.iter().filter(|entry| entry.node_id == 2).count(), 1);
        assert!(snapshot.can_reuse(&host));

        let duplicate = host.effective_children()[0].children[0].clone();
        host.effective_children_mut()[0].children.push(duplicate);
        assert!(HoverGeometrySnapshot::capture(&host).is_none());
        assert!(!snapshot.can_reuse(&host));

        // Duplicate IDs with unchanged child counts must also reject comparison.
        let mut root = shadow_fixture();
        let snapshot = HoverGeometrySnapshot::capture(&root).unwrap();
        root.children[1].effective_children_mut()[1].node_id = 4;
        assert!(HoverGeometrySnapshot::capture(&root).is_none());
        assert!(!snapshot.can_reuse(&root));
    }

    #[test]
    fn snapshot_late_named_duplicates_reject_but_repeated_anonymous_zero_ids_keep_identity_and_topology() {
        let mut root = WebCore::new("div");
        root.node_id = 1;
        let child = WebCore::new("div");
        root.children = (2..=5).map(|id| {
            let mut child = child.clone();
            child.node_id = id;
            child
        }).collect();
        let snapshot = HoverGeometrySnapshot::capture(&root).unwrap();
        assert_eq!(snapshot.0.iter().map(|entry| entry.node_id).collect::<Vec<_>>(),
            vec![1, 5, 4, 3, 2]);
        // Counts, tags, text, styles and cache counts remain identical. The
        // duplicate appears only at the last entry of the stored traversal.
        root.children[0].node_id = 5;
        assert!(HoverGeometrySnapshot::capture(&root).is_none());
        for paint_color in [false, true] {
            assert!(!snapshot.can_reuse_with_paint_color(&root, paint_color));
        }

        let mut anonymous = WebCore::new("anonymous-block");
        anonymous.node_id = 0;
        root.children = vec![anonymous.clone(), anonymous];
        for (index, child) in root.children.iter_mut().enumerate() {
            let mut text = WebCore::new("#text");
            text.node_id = index as u32 + 2;
            text.text = if index == 0 { "left" } else { "right" }.into();
            child.children.push(text);
        }
        let snapshot = HoverGeometrySnapshot::capture(&root).unwrap();
        assert_eq!(snapshot.0.iter().filter(|entry| entry.node_id == 0).count(), 2);
        for paint_color in [false, true] {
            assert!(snapshot.can_reuse_with_paint_color(&root, paint_color));
            for mutation in 0..4 {
                let mut changed = root.clone();
                match mutation {
                    0 => changed.children[0].children[0].node_id = 3,
                    1 => changed.children[0].children[0].text = "changed".into(),
                    2 => changed.children[0].tag = "anonymous-table".into(),
                    3 => changed.children[0].children.push(WebCore::new("span")),
                    _ => unreachable!(),
                }
                assert!(!snapshot.can_reuse_with_paint_color(&changed, paint_color),
                    "paint_color={paint_color} mutation={mutation}");
            }
        }
    }

    #[test]
    fn diagnostic_style_difference_excludes_permitted_paint_changes() {
        let old = ComputedStyle::default();
        let mut new = old.clone();
        new.background_color = Color::rgb(90, 80, 70);
        new.color = Color::rgb(12, 34, 56);
        assert!(!new.reuses_geometry_from(&old));
        let difference = hover_reuse_style_difference(&old, &new);
        assert!(difference.contains("color: Color"), "{difference}");
        assert!(difference.contains("r: 12"), "{difference}");
        assert!(!difference.contains("r: 90"), "{difference}");
    }

    #[test]
    fn snapshot_rejects_text_and_structure_changes_even_with_equal_cache_counts() {
        let mut root = WebCore::new("div");
        let mut text = WebCore::new("#text");
        text.text = "old".into();
        root.children.push(text);
        let snapshot = HoverGeometrySnapshot::capture(&root).unwrap();
        assert!(snapshot.can_reuse(&root));
        root.children[0].text = "new".into();
        assert!(!snapshot.can_reuse(&root));
        root.children[0].text = "old".into();
        root.children[0].tag = "::before".into();
        assert!(!snapshot.can_reuse(&root));
        root.children[0].tag = "#text".into();
        root.children.push(WebCore::new("span"));
        assert!(!snapshot.can_reuse(&root));
    }

    #[test]
    fn paint_cache_and_ratio_metadata_do_not_invalidate_unchanged_geometry() {
        let normal = ComputedStyle::default();
        let mut shadow = normal.clone();
        crate::css::apply_property(&mut shadow, "box-shadow", "0 1px 3px black");
        assert!(shadow.rare().box_shadow_values.is_some());
        assert!(shadow.reuses_geometry_from(&normal));
        assert!(normal.reuses_geometry_from(&shadow));
        let mut ratio = normal.clone();
        crate::css::apply_property(&mut ratio, "aspect-ratio", "auto 80 / 80");
        let mut equivalent = ratio.clone();
        crate::css::apply_property(&mut equivalent, "aspect-ratio", "auto 1 / 1");
        assert!(equivalent.reuses_geometry_from(&ratio));
        assert!(ratio.reuses_geometry_from(&equivalent));
        crate::css::apply_property(&mut equivalent, "aspect-ratio", "auto 3 / 2");
        assert!(!equivalent.reuses_geometry_from(&ratio));
        shadow.width = CssLength::Px(100.0);
        assert!(!shadow.reuses_geometry_from(&normal));
    }

    #[test]
    fn paint_only_hover_reuses_geometry_but_size_hover_reflows() {
        for (declaration, requires_layout) in [
            ("background:red;box-shadow:0 1px 3px black;z-index:2", false),
            ("outline:3px solid red;outline-offset:7px", false),
            ("opacity:0.32", false),
            ("height:80px", true),
            ("color:red", false),
        ] {
            let html = format!(
                "<style>body{{margin:0}}#row{{position:relative;width:120px;height:40px}}#row:hover{{{declaration}}}@keyframes spin{{to{{transform:rotate(360deg)}}}}#spinner{{width:20px;height:20px;animation:spin 2s linear infinite}}</style><div id='row'>Message</div>Footer<div>End</div><div id='spinner'></div>"
            );
            let mut doc = crate::html::parse_html(&html);
            let mut engine = LayoutEngine::new();
            engine.viewport_h = 300.0;
            engine.layout(&mut doc, 400.0);
            assert!(doc.needs_animation_frame);
            for point in [(10.0, 10.0), (390.0, 290.0), (10.0, 10.0), (390.0, 290.0)] {
                engine.layout_calls.set(0);
                doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
                engine.layout(&mut doc, 400.0);
                assert_eq!(
                    engine.layout_calls.get() > 0,
                    requires_layout,
                    "{declaration} at {point:?}"
                );
                assert!(!doc.has_dirty_layout());
            }
        }
    }
}

impl HoverGeometrySnapshot {
    // A container replay only changes styles/dirty flags, never tree structure.
    // Restore its input styles on failure so the normal postpass captures the
    // same base cascade it would have captured without the speculative replay.
    fn restore_styles(&self, root: &mut WebCore) {
        fn restore(node: &mut WebCore, entries: &mut std::slice::Iter<'_, HoverGeometryEntry>) {
            let entry = entries.next().expect("container replay preserves the tree");
            node.style = entry.style.clone();
            for child in node.effective_children_mut().iter_mut().rev() {
                restore(child, entries);
            }
        }
        restore(root, &mut self.0.iter());
    }

    fn capture(root: &WebCore) -> Option<Self> {
        Self::capture_inner::<false>(root)
    }

    pub(crate) fn capture_for_native(root: &WebCore) -> Option<Self> {
        Self::capture_inner::<true>(root)
    }

    pub(crate) fn entries(&self) -> &[HoverGeometryEntry] {
        &self.0
    }

    fn capture_for_layout<'a>(root: &WebCore, hint: Option<&'a Self>)
        -> Option<std::borrow::Cow<'a, Self>> {
        match hint {
            Some(snapshot) if snapshot.1 => Some(std::borrow::Cow::Borrowed(snapshot)),
            // Preserve Layout's duplicate-ID rejection even though the native
            // validator historically permits duplicate named nodes.
            Some(_) => None,
            None => Self::capture(root).map(std::borrow::Cow::Owned),
        }
    }

    fn capture_inner<const NATIVE: bool>(root: &WebCore) -> Option<Self> {
        let mut entries = Vec::new();
        let mut pending = vec![root];
        let mut seen = HashSet::new();
        let mut unique = true;
        while let Some(node) = pending.pop() {
            if NATIVE && node.shadow_root.is_some() { return None; }
            // Anonymous layout boxes use zero; named effective nodes must be unique.
            if node.node_id != 0 && !seen.insert(node.node_id) {
                if !NATIVE { return None; }
                unique = false;
            }
            #[cfg(test)]
            HOVER_CAPTURE_WORK.with(|work| {
                let (visits, bytes) = work.get();
                work.set((visits + 1, bytes + node.tag.len() + node.text.len()));
            });
            entries.push(HoverGeometryEntry {
                node_id: node.node_id,
                tag: node.tag.clone(),
                text: node.text.clone(),
                child_count: node.effective_children().len(),
                shadow_root_id: node.shadow_root.as_ref().map(|shadow| shadow.node_id),
                line_count: node.layout.line_cache.len(),
                run_count: node.layout.inline_runs.len(),
                style: node.style.clone(),
                border_rect: node.layout.border_rect,
                content_rect: node.layout.content_rect,
            });
            pending.extend(node.effective_children().iter());
        }
        Some(Self(entries, unique))
    }

    #[cfg(test)]
    fn can_reuse(&self, root: &WebCore) -> bool {
        self.can_reuse_with_paint_color(root, false)
    }

    fn can_reuse_with_paint_color(&self, root: &WebCore, paint_color: bool) -> bool {
        let profile = std::env::var_os("WEBCORE_PROFILE_HOVER_REUSE").is_some();
        let mut entries = self.0.iter();
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            // Capture certified unique named IDs. Exact ordered identity and
            // traversal length below also reject duplicates introduced later.
            let Some(entry) = entries.next() else {
                if profile {
                    eprintln!(
                        "[webcore hover-reuse] rejected reason=added-node node={} tag={}",
                        node.node_id, node.tag
                    );
                }
                return false;
            };
            // Counter/generated-content replay can discard text layout even
            // when it ultimately restores identical computed style values.
            let decoration_color_changed = paint_color
                && entry.style.text_decoration_color.unwrap_or(entry.style.color)
                    != node.style.text_decoration_color.unwrap_or(node.style.color)
                && [&entry.style, &node.style].iter().any(|style|
                    style.text_decoration.underline || style.text_decoration.overline
                        || style.text_decoration.strikethrough);
            if entry.node_id != node.node_id
                || entry.tag != node.tag
                || entry.text != node.text
                || entry.child_count != node.effective_children().len()
                || entry.shadow_root_id != node.shadow_root.as_ref().map(|shadow| shadow.node_id)
                || entry.line_count != node.layout.line_cache.len()
                || entry.run_count != node.layout.inline_runs.len()
                || decoration_color_changed
                || (!std::sync::Arc::ptr_eq(&node.style, &entry.style)
                    && !(if paint_color {
                        node.style.reuses_geometry_from_with_paint_color(&entry.style)
                    } else {
                        node.style.reuses_geometry_from(&entry.style)
                    }))
            {
                if profile {
                    let reason = if entry.node_id != node.node_id {
                        "node-identity"
                    } else if entry.tag != node.tag {
                        "tag"
                    } else if entry.text != node.text {
                        "text"
                    } else if entry.child_count != node.effective_children().len() {
                        "child-count"
                    } else if entry.shadow_root_id != node.shadow_root.as_ref().map(|shadow| shadow.node_id) {
                        "shadow-root-identity"
                    } else if entry.line_count != node.layout.line_cache.len() {
                        "line-cache-count"
                    } else if entry.run_count != node.layout.inline_runs.len() {
                        "inline-run-count"
                    } else if decoration_color_changed {
                        "decoration-color"
                    } else {
                        "computed-style"
                    };
                    eprintln!(
                        "[webcore hover-reuse] rejected reason={reason} node={} tag={} id={:?} class={:?} old_node={} children={}->{} lines={}->{} runs={}->{} text_bytes={}->{}",
                        node.node_id,
                        node.tag,
                        node.attributes.get("id"),
                        node.attributes.get("class"),
                        entry.node_id,
                        entry.child_count,
                        node.effective_children().len(),
                        entry.line_count,
                        node.layout.line_cache.len(),
                        entry.run_count,
                        node.layout.inline_runs.len(),
                        entry.text.len(),
                        node.text.len()
                    );
                    if reason == "computed-style" {
                        eprintln!(
                            "[webcore hover-reuse] {}",
                            hover_reuse_style_difference(&entry.style, &node.style)
                        );
                    }
                }
                return false;
            }
            pending.extend(node.effective_children().iter());
        }
        let complete = entries.next().is_none();
        if profile && !complete {
            eprintln!("[webcore hover-reuse] rejected reason=removed-node");
        }
        complete
    }
}

pub(crate) fn hover_reuse_style_difference(old: &ComputedStyle, new: &ComputedStyle) -> String {
    // Diagnostic-only normalization mirrors reuses_geometry_from; never feeds
    // back into its decision. Hide permitted paint/state differences so the
    // first printed difference is relevant to the geometry rejection.
    let mut comparable = new.clone();
    comparable.background_color = old.background_color;
    comparable.box_shadow = old.box_shadow.clone();
    comparable.z_index = old.z_index;
    comparable.z_index_is_auto = old.z_index_is_auto;
    comparable.opacity = old.opacity;
    comparable.cursor = old.cursor;
    comparable.border_top_color = old.border_top_color;
    comparable.border_right_color = old.border_right_color;
    comparable.border_bottom_color = old.border_bottom_color;
    comparable.border_left_color = old.border_left_color;
    if !new.rounded_corners_affect_geometry() && !old.rounded_corners_affect_geometry() {
        comparable.border_radius = old.border_radius.clone();
        comparable.border_top_left_radius = old.border_top_left_radius.clone();
        comparable.border_top_right_radius = old.border_top_right_radius.clone();
        comparable.border_bottom_left_radius = old.border_bottom_left_radius.clone();
        comparable.border_bottom_right_radius = old.border_bottom_right_radius.clone();
        comparable.border_top_left_radius_y = old.border_top_left_radius_y.clone();
        comparable.border_top_right_radius_y = old.border_top_right_radius_y.clone();
        comparable.border_bottom_left_radius_y = old.border_bottom_left_radius_y.clone();
        comparable.border_bottom_right_radius_y = old.border_bottom_right_radius_y.clone();
    }
    comparable.outline_width = old.outline_width.clone();
    comparable.outline_style = old.outline_style;
    comparable.outline_color = old.outline_color;
    comparable.outline_offset = old.outline_offset.clone();
    comparable.hover_style = old.hover_style.clone();
    comparable.active_style = old.active_style.clone();
    comparable.visited_style = old.visited_style.clone();
    if comparable.rare.is_some() || old.rare.is_some() {
        let rare = comparable.rare_mut();
        rare.background_list_lengths = old.rare().background_list_lengths;
        rare.background_image_count = old.rare().background_image_count;
        rare.box_shadow_values = old.rare().box_shadow_values.clone();
        rare.aspect_ratio_components = old.rare().aspect_ratio_components;
    }
    if comparable.rare.as_deref() == Some(&RareStyle::EMPTY) && old.rare.is_none() {
        comparable.rare = None;
    }
    let before = format!("{old:#?}");
    let after = format!("{comparable:#?}");
    let before: Vec<_> = before.lines().collect();
    let after: Vec<_> = after.lines().collect();
    let index = before
        .iter()
        .zip(&after)
        .position(|(a, b)| a != b)
        .unwrap_or(before.len().min(after.len()));
    let context = |lines: &[&str]| {
        lines[index.saturating_sub(8).min(lines.len())..(index + 1).min(lines.len())]
            .iter()
            .map(|line| line.chars().take(200).collect::<String>())
            .collect::<Vec<_>>()
            .join(" | ")
    };
    format!(
        "style-first-difference old=[{}] new=[{}]",
        context(&before),
        context(&after)
    )
}

#[inline]
pub(crate) fn is_projected_svg_descendant(node: &WebCore) -> bool {
    node.svg_tree_path
        .as_ref()
        .is_some_and(|path| !path.is_empty())
}

#[inline]
pub(crate) fn is_svg_foreign_content_tag(tag: &str) -> bool {
    matches!(
        tag,
        "g" | "defs"
            | "symbol"
            | "use"
            | "path"
            | "rect"
            | "circle"
            | "ellipse"
            | "line"
            | "polyline"
            | "polygon"
            | "text"
            | "tspan"
            | "textPath"
            | "title"
            | "desc"
            | "metadata"
            | "foreignObject"
            | "linearGradient"
            | "radialGradient"
            | "clipPath"
            | "mask"
            | "filter"
            | "feGaussianBlur"
            | "feOffset"
            | "feDropShadow"
            | "feFlood"
            | "feComposite"
            | "feBlend"
            | "feColorMatrix"
            | "feComponentTransfer"
            | "feFuncR"
            | "feFuncG"
            | "feFuncB"
            | "feFuncA"
            | "feMorphology"
            | "feMerge"
            | "feMergeNode"
            | "feImage"
            | "feTile"
            | "feConvolveMatrix"
            | "feDisplacementMap"
            | "pattern"
            | "marker"
            | "stop"
            | "switch"
            | "view"
            | "cursor"
            | "animate"
            | "animateColor"
            | "animateTransform"
            | "animateMotion"
            | "mpath"
            | "set"
    )
}

#[inline]
pub(crate) fn is_layout_inert_svg_node(node: &WebCore) -> bool {
    is_projected_svg_descendant(node) || is_svg_foreign_content_tag(&node.tag)
}

fn clear_layout_rects(node: &mut WebCore) {
    node.layout.set_inline_flow_geometry(None);
    node.layout.content_rect = Rect::default();
    node.layout.padding_rect = Rect::default();
    node.layout.border_rect = Rect::default();
    node.layout.margin_rect = Rect::default();
}

fn clear_layout_inert_svg_node(node: &mut WebCore, inside_inert_svg: bool) -> bool {
    let inert = inside_inert_svg || is_layout_inert_svg_node(node);
    if inert {
        clear_layout_rects(node);
        node.layout.line_cache.clear();
        node.layout.scroll_width = 0.0;
        node.layout.scroll_height = 0.0;
    }
    inert
}

#[cfg(test)]
fn clear_layout_inert_svg_subtrees(node: &mut WebCore, inside_inert_svg: bool) {
    geometry_finalization_tests::record_visit();
    let inert = clear_layout_inert_svg_node(node, inside_inert_svg);
    for child in &mut node.children {
        clear_layout_inert_svg_subtrees(child, inert);
    }
    if let Some(shadow) = node.shadow_root.as_mut() {
        for child in &mut shadow.children {
            clear_layout_inert_svg_subtrees(child, inert);
        }
    }
}

pub(crate) fn clear_layout_subtree(node: &mut WebCore) {
    clear_layout_box(node);
    for child in &mut node.children {
        clear_layout_subtree(child);
    }
    if let Some(shadow) = node.shadow_root.as_mut() {
        for child in &mut shadow.children {
            clear_layout_subtree(child);
        }
    }
}

pub(crate) fn clear_layout_box(node: &mut WebCore) {
    node.layout.set_inline_flow_geometry(None);
    node.layout.control_length_context = None;
    node.layout.content_rect = Rect::default();
    node.layout.padding_rect = Rect::default();
    node.layout.border_rect = Rect::default();
    node.layout.margin_rect = Rect::default();
    node.layout.line_cache.clear();
    node.layout.inline_runs.clear();
    node.layout.box_fragments.clear();
    node.layout.client_rect_publication = None;
    node.layout.resolved_overflow_clip_margin = f32::NAN;
    node.layout.scroll_width = 0.0;
    node.layout.scroll_height = 0.0;
    node.layout.scroll_left = 0.0;
    node.layout.scroll_top = 0.0;
}

fn clear_layout_children(node: &mut WebCore) {
    for child in &mut node.children {
        clear_layout_subtree(child);
    }
    if let Some(shadow) = node.shadow_root.as_mut() {
        for child in &mut shadow.children {
            clear_layout_subtree(child);
        }
    }
}

fn is_native_replaced_control(node: &WebCore) -> bool {
    matches!(
        node.tag.as_str(),
        "input" | "select" | "textarea" | "progress" | "meter" | "video" | "audio" | "iframe"
    )
}

#[cfg(test)]
mod video_intrinsic_layout_tests {
    use super::*;

    #[test]
    fn percentage_width_video_relayouts_auto_height_after_metadata() {
        for explicit_height in [false, true] {
            let height = if explicit_height { "height:120px" } else { "" };
            let mut doc = crate::html::parse_html(&format!(
                "<style>body{{margin:0}}#article{{width:748px}}video{{display:inline-block;{height}}}</style><div id=article><video id=movie class=video-shortcode width=\"100%\" controls><source type=video/mp4>Fallback</video><p id=after>After video</p></div>"
            ));
            let mut engine = LayoutEngine::new();
            engine.viewport_h = 900.0;
            engine.layout(&mut doc, 1000.0);
            let id = doc.get_element_by_id("movie").unwrap();
            let before = doc.find_webcore(id).unwrap().layout.content_rect;
            assert!((before.w - 748.0).abs() < 0.01);
            let initial_height = if explicit_height { 120.0 } else { 374.0 };
            assert!((before.h - initial_height).abs() < 0.51,
                "percentage attributes must not change the natural fallback ratio: {before:?}");
            assert!(!doc.find_webcore(id).unwrap().layout.layout_dirty);
            assert!(doc.media_apply_video_metadata(id, crate::video::MediaMetadata {
                presentation_size: None,
                duration: None,
                width: Some(1280),
                height: Some(720),
                sample_rate: None,
                channels: None,
            }));
            assert!(doc.find_webcore(id).unwrap().layout.intrinsic_dirty);
            assert!(doc.find_webcore(id).unwrap().layout.layout_dirty);
            assert!(doc.root.has_dirty_descendant);
            engine.layout_no_cascade(&mut doc, 1000.0);
            let video = doc.find_webcore(id).unwrap();
            let rect = video.layout.content_rect;
            let expected_height = if explicit_height { 120.0 } else { 748.0 * 720.0 / 1280.0 };
            assert!((rect.w - 748.0).abs() < 0.01);
            assert!((rect.h - expected_height).abs() < 0.51,
                "metadata must invalidate cached video geometry: {rect:?}");
            assert!(!video.layout.intrinsic_dirty);
            assert!(!video.layout.layout_dirty);
            let after = doc.get_element_by_id("after").unwrap();
            assert!(doc.find_webcore(after).unwrap().layout.border_rect.y >= rect.bottom());
        }
    }

    #[test]
    fn video_frame_size_changes_relayout_but_same_size_frames_do_not() {
        let mut doc = crate::html::parse_html(
            "<style>body{margin:0}#article{width:748px}</style><div id=article><video id=movie width=\"100%\"></video></div>"
        );
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 900.0;
        engine.layout(&mut doc, 1000.0);
        let id = doc.get_element_by_id("movie").unwrap();
        let frame = crate::video::VideoFrame {
            presentation_size: None,
            width: 8,
            height: 4,
            rgba: std::sync::Arc::new(vec![0, 0, 0, 255].repeat(32)),
            timestamp: 0.0,
        };
        assert!(doc.media_present_video_frame(id, frame.clone()));
        assert!(doc.find_webcore(id).unwrap().layout.layout_dirty);
        assert!(doc.root.has_dirty_descendant);
        engine.layout_no_cascade(&mut doc, 1000.0);
        let video = doc.find_webcore(id).unwrap();
        assert!((video.layout.content_rect.w - 748.0).abs() < 0.01);
        assert!((video.layout.content_rect.h - 374.0).abs() < 0.01);
        assert!(!video.layout.layout_dirty);
        assert!(!video.layout.intrinsic_dirty);
        assert!(doc.media_present_video_frame(id, frame));
        let video = doc.find_webcore(id).unwrap();
        assert!(!video.layout.layout_dirty);
        assert!(!video.layout.intrinsic_dirty);
    }

    #[test]
    fn replaced_natural_dimensions_exclude_percentage_attributes() {
        let engine = LayoutEngine::new();
        for (tag, fallback) in [
            ("img", None),
            ("video", Some((300.0, 150.0))),
            ("audio", Some((300.0, 54.0))),
            ("canvas", Some((300.0, 150.0))),
        ] {
            let mut node = WebCore::new(tag);
            node.attributes.insert("width", "100%");
            node.attributes.insert("height", " 50% ");
            assert_eq!(engine.intrinsic_dimensions(&node), fallback, "{tag}");
            node.attributes.insert("width", "640");
            node.attributes.insert("height", "360");
            assert_eq!(engine.intrinsic_dimensions(&node), Some((640.0, 360.0)), "{tag}");
            node.attributes.insert("width", "100%");
            node.attributes.insert("height", "50%");
            node.image_width = 1280;
            node.image_height = 720;
            assert_eq!(engine.intrinsic_dimensions(&node), Some((1280.0, 720.0)), "{tag}");
        }
    }

    #[test]
    fn html_image_replaced_states_clear_generated_layout_without_erasing_styles() {
        for loaded in [false, true] {
            let mut doc = crate::parse_html("<!doctype html><style>body{margin:0}img{display:block;width:80px;height:auto}img::before{content:' ';display:block;height:300px}img::after{content:attr(alt);position:absolute;display:block;height:400px}</style><img id=picture width=80 height=40 alt=Alternative>");
            let id = doc.get_element_by_id("picture").unwrap();
            if loaded {
                let node = doc.find_webcore_mut(id).unwrap();
                node.image_width = 80;
                node.image_height = 40;
                node.image_data_width = 1;
                node.image_data_height = 1;
                node.image_data = Some(std::sync::Arc::new(vec![255, 0, 0, 255]));
                // A stale failure notification must not expose fallback boxes
                // while usable decoded content is installed.
                node.image_load_failed = true;
            }
            let mut engine = LayoutEngine::new();
            engine.layout(&mut doc, 320.0);
            let node = doc.find_webcore(id).unwrap();
            assert_eq!(node.layout.content_rect.w, 80.0);
            assert_eq!(node.layout.content_rect.h, 40.0);
            assert!(node.layout.line_cache.is_empty());
            assert!(node.layout.inline_runs.is_empty());
            assert!(node.suppresses_rendered_children());
            assert!(node.style.before_style.is_some(), "computed pseudo styles remain available");
            assert!(node.effective_children().iter().all(|child|
                child.layout.border_rect.w == 0.0 && child.layout.border_rect.h == 0.0));
        }
    }

    #[test]
    fn failed_html_image_alt_flow_matches_authored_flow_pixels_and_resize() {
        const ALT: &str = "The friendly cat explores new insights and useful workshops with flowers and books.";
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                for (with_before, overflow) in [(false, "clip"), (false, "visible"),
                    (true, "clip"), (true, "visible")] {
                    let css = format!("<style>html{{scrollbar-width:none}}body{{margin:0;background:white;font:20px/26px sans-serif}}#host{{width:100%;display:flex;align-items:center;justify-content:center}}#picture{{display:block;position:relative;width:100%;color:#234567;overflow:{overflow};overflow-clip-margin:content-box}}{}#picture::after{{content:attr(alt);position:absolute;top:3px;left:0;width:104%;height:220px;padding:4px;color:#912345;background:rgba(180,180,180,.2)}}</style>",
                        if with_before { "#picture::before{content:' ';display:block;height:50px}" } else { "" });
                    let mut actual = crate::parse_html(&format!("<!doctype html>{css}<div id=host><img id=picture width=258 alt='{ALT}'></div><p id=following>Following content</p>"));
                    let mut reference = crate::parse_html(&format!("<!doctype html>{css}<div id=host><span id=picture alt='{ALT}'>{ALT}</span></div><p id=following>Following content</p>"));
                    let actual_id = actual.get_element_by_id("picture").unwrap();
                    actual.find_webcore_mut(actual_id).unwrap().image_load_failed = true;
                    let mut actual_renderer = crate::Renderer::from_font_system(webcanvas::fonts::bootstrap_font_system());
                    let mut reference_renderer = crate::Renderer::from_font_system(webcanvas::fonts::bootstrap_font_system());
                    actual_renderer.use_tiles = tiled;
                    reference_renderer.use_tiles = tiled;
                    for width in [250.0, 170.0, 250.0] {
                        actual.device_pixel_ratio = scale;
                        reference.device_pixel_ratio = scale;
                        for (renderer, doc) in [(&mut actual_renderer, &mut actual),
                            (&mut reference_renderer, &mut reference)] {
                            let engine = renderer.layout_engine();
                            engine.scale = scale;
                            engine.viewport_h = 420.0;
                            engine.layout(doc, width);
                        }
                        let mut actual_pixels = tiny_skia::Pixmap::new((width * scale) as u32, (420.0 * scale) as u32).unwrap();
                        let mut reference_pixels = tiny_skia::Pixmap::new(actual_pixels.width(), actual_pixels.height()).unwrap();
                        actual_renderer.render(&mut actual, &mut actual_pixels, scale);
                        reference_renderer.render(&mut reference, &mut reference_pixels, scale);
                        let image = actual.find_webcore(actual_id).unwrap();
                        let reference_image = reference.find_webcore(reference.get_element_by_id("picture").unwrap()).unwrap();
                        assert!(image.uses_html_image_alt_flow());
                        assert!(!image.is_atomic_inline_replaced());
                        assert!(image.text.is_empty(), "alt layout must not change DOM text");
                        assert!(image.effective_children().iter().all(|child| child.tag != "#text"));
                        assert!(image.layout.line_cache.len() > 1, "the fixture must wrap real shaped text");
                        assert_eq!(image.style.overflow_x, reference_image.style.overflow_x);
                        assert_eq!(image.style.overflow_y, reference_image.style.overflow_y);
                        assert_eq!(image.layout.content_rect, reference_image.layout.content_rect);
                        assert_eq!(actual.find_webcore(actual.get_element_by_id("following").unwrap()).unwrap().layout.border_rect,
                            reference.find_webcore(reference.get_element_by_id("following").unwrap()).unwrap().layout.border_rect);
                        let line_height: f32 = image.layout.line_cache.iter().map(|line| line.height).sum();
                        let before_height = image.effective_children().iter().find(|child| child.tag == "::before")
                            .map_or(0.0, |child| child.layout.margin_rect.h);
                        assert!((image.layout.content_rect.h - before_height - line_height).abs() < 0.02,
                            "absolute ::after must not contribute host height: {:?}, spacer={before_height}, lines={line_height}", image.layout.content_rect);
                        if let Some((index, (actual_pixel, expected_pixel))) = actual_pixels.data().chunks_exact(4)
                            .zip(reference_pixels.data().chunks_exact(4)).enumerate().find(|(_, (a, b))| a != b) {
                            panic!("alt/authored flow differs at ({},{}) DPR={scale} tiled={tiled} before={with_before} overflow={overflow} width={width}: actual={actual_pixel:?} expected={expected_pixel:?}",
                                index % actual_pixels.width() as usize, index / actual_pixels.width() as usize);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn failed_html_image_alt_flow_wraps_with_neighboring_inline_text() {
        const ALT: &str = "Several useful words wrap beside their neighboring inline content.";
        for scale in [1.0, 2.0] {
            let css = "<style>html{scrollbar-width:none}body{margin:0;background:white;font:20px/28px sans-serif}p{margin:0}#picture{color:#234567}</style>";
            let mut actual = crate::parse_html(&format!("<!doctype html>{css}<p id=host>Leading words <img id=picture width=258 alt='{ALT}'> trailing words.</p>"));
            let mut reference = crate::parse_html(&format!("<!doctype html>{css}<p id=host>Leading words <span id=picture>{ALT}</span> trailing words.</p>"));
            let id = actual.get_element_by_id("picture").unwrap();
            actual.find_webcore_mut(id).unwrap().image_load_failed = true;
            let mut actual_renderer = crate::Renderer::from_font_system(webcanvas::fonts::bootstrap_font_system());
            let mut reference_renderer = crate::Renderer::from_font_system(webcanvas::fonts::bootstrap_font_system());
            for width in [250.0, 170.0, 250.0] {
                actual.device_pixel_ratio = scale;
                reference.device_pixel_ratio = scale;
                for (renderer, doc) in [(&mut actual_renderer, &mut actual),
                    (&mut reference_renderer, &mut reference)] {
                    let engine = renderer.layout_engine();
                    engine.scale = scale;
                    engine.viewport_h = 360.0;
                    engine.layout(doc, width);
                }
                let mut actual_pixels = tiny_skia::Pixmap::new((width * scale) as u32, (360.0 * scale) as u32).unwrap();
                let mut reference_pixels = tiny_skia::Pixmap::new(actual_pixels.width(), actual_pixels.height()).unwrap();
                actual_renderer.render(&mut actual, &mut actual_pixels, scale);
                reference_renderer.render(&mut reference, &mut reference_pixels, scale);
                let host = actual.find_webcore(actual.get_element_by_id("host").unwrap()).unwrap();
                let expected = reference.find_webcore(reference.get_element_by_id("host").unwrap()).unwrap();
                assert_eq!(inline_layout::collect_flat_text(host), inline_layout::collect_flat_text(expected));
                assert_eq!(host.layout.content_rect, expected.layout.content_rect);
                assert!(host.layout.line_cache.len() > 1);
                for (line, expected_line) in host.layout.line_cache.iter().zip(&expected.layout.line_cache) {
                    assert_eq!(line.char_x, expected_line.char_x, "alt and authored text must share caret geometry");
                }
                assert_eq!(actual.get_client_rects(id), reference.get_client_rects(reference.get_element_by_id("picture").unwrap()));
                if let Some((index, (actual_pixel, expected_pixel))) = actual_pixels.data().chunks_exact(4)
                    .zip(reference_pixels.data().chunks_exact(4)).enumerate().find(|(_, (a, b))| a != b) {
                    panic!("inline alternative differs at ({},{}) DPR={scale} width={width}: actual={actual_pixel:?} expected={expected_pixel:?}",
                        index % actual_pixels.width() as usize, index / actual_pixels.width() as usize);
                }
            }
        }
    }

    #[test]
    fn failed_html_image_alt_flow_classification_preserves_modes_and_resource_lifecycle() {
        use crate::html::doctype::QuirksMode;
        for mode in [QuirksMode::NoQuirks, QuirksMode::LimitedQuirks, QuirksMode::Quirks] {
            for sized in [false, true] {
                let mut doc = crate::parse_html(&format!("<!doctype html><style>body{{margin:0;font:20px/26px sans-serif}}img::before{{content:' ';display:block;height:50px}}img::after{{content:attr(alt);position:absolute}}</style><img id=picture {} alt='A useful alternative with several words'>",
                    if sized { "width=120 height=60" } else { "" }));
                doc.quirks = mode;
                let id = doc.get_element_by_id("picture").unwrap();
                let mut engine = LayoutEngine::new();
                engine.layout(&mut doc, 240.0);
                assert!(!doc.find_webcore(id).unwrap().uses_html_image_alt_flow(), "pending remains replaced");
                {
                    let image = doc.find_webcore_mut(id).unwrap();
                    image.image_load_failed = true;
                    image.layout.layout_dirty = true;
                }
                engine.layout_no_cascade(&mut doc, 240.0);
                let flow = !(mode == QuirksMode::Quirks && sized);
                assert_eq!(doc.find_webcore(id).unwrap().uses_html_image_alt_flow(), flow, "{mode:?}, sized={sized}");
                {
                    let image = doc.find_webcore_mut(id).unwrap();
                    image.image_width = 120;
                    image.image_height = 60;
                    image.image_data_width = 1;
                    image.image_data_height = 1;
                    image.image_data = Some(std::sync::Arc::new(vec![255, 0, 0, 255]));
                    image.layout.layout_dirty = true;
                }
                engine.layout_no_cascade(&mut doc, 240.0);
                let image = doc.find_webcore(id).unwrap();
                assert!(!image.uses_html_image_alt_flow(), "decoded pixels win even with stale failure");
                assert!(image.suppresses_rendered_children());
                assert!(image.layout.line_cache.is_empty());
                assert!(image.text.is_empty());
                {
                    let image = doc.find_webcore_mut(id).unwrap();
                    image.image_data = None;
                    image.image_width = 0;
                    image.image_height = 0;
                    image.attributes.insert("alt", "");
                    image.layout.layout_dirty = true;
                }
                engine.layout_no_cascade(&mut doc, 240.0);
                assert!(!doc.find_webcore(id).unwrap().uses_html_image_alt_flow(), "empty alt remains replaced");
                doc.find_webcore_mut(id).unwrap().attributes.remove("alt");
                doc.find_webcore_mut(id).unwrap().layout.layout_dirty = true;
                engine.layout_no_cascade(&mut doc, 240.0);
                assert!(!doc.find_webcore(id).unwrap().uses_html_image_alt_flow(), "absent alt remains replaced");
            }
        }
    }

    #[test]
    fn failed_html_image_alt_flow_keeps_explicit_height_and_replacement_boundaries() {
        let mut doc = crate::parse_html("<!doctype html><style>body{margin:0}img{display:block;width:120px;height:42px;font:20px/26px sans-serif}img::before{content:' ';display:block;height:50px}img::after{content:attr(alt);position:absolute;height:300px}</style><img id=picture alt='Several words exceed the explicit host height'>");
        let id = doc.get_element_by_id("picture").unwrap();
        doc.find_webcore_mut(id).unwrap().image_load_failed = true;
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 240.0);
        let image = doc.find_webcore(id).unwrap();
        assert!(image.uses_html_image_alt_flow());
        assert_eq!(image.layout.content_rect.h, 42.0);
        assert!(image.layout.line_cache.last().unwrap().y > image.layout.content_rect.bottom(),
            "an explicit height constrains the box, not the alternative's normal-flow content");

        let image = doc.find_webcore_mut(id).unwrap();
        crate::css::apply_property(std::sync::Arc::make_mut(&mut image.style), "content", "url(failed.svg)");
        crate::types::content_image::reconcile_content_image(image, "https://example.test/");
        image.content_image.as_mut().unwrap().fail();
        assert!(!image.uses_html_image_alt_flow(), "CSS replacement wins even before a fresh layout");
        assert!(image.suppresses_rendered_children());
        assert_eq!(engine.intrinsic_dimensions(image), Some((0.0, 0.0)));

        let mut input = WebCore::new("input");
        input.attributes.insert("type", "image");
        input.attributes.insert("alt", "Image button");
        input.image_load_failed = true;
        propagate_dirty_with_image_context(&mut input, false, Some(false));
        assert!(!input.uses_html_image_alt_flow());
        assert!(input.is_atomic_inline_replaced());
    }

    #[test]
    fn failed_html_image_alternative_uses_cached_css_text_metrics() {
        let engine = LayoutEngine::new();
        let mut node = WebCore::new("img");
        node.attributes.insert("alt", "Alternative text");
        node.image_load_failed = true;
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.font_size = CssLength::Px(20.0);
        style.line_height = CssLength::Px(30.0);
        style.letter_spacing = CssLength::Px(2.0);
        let expected = crate::images::BROKEN_IMAGE_ICON_SIZE
            + engine.measure_text_with_css_spacing("Alternative text", 20.0, &node.style, engine.root_font_px);
        assert_eq!(engine.intrinsic_dimensions(&node), Some((expected, 30.0)));
        let entries = engine.text_width_cache.borrow().len();
        assert_eq!(engine.intrinsic_dimensions(&node), Some((expected, 30.0)));
        assert_eq!(engine.text_width_cache.borrow().len(), entries);
        std::sync::Arc::make_mut(&mut node.style).text_transform = TextTransform::Uppercase;
        let expected = crate::images::BROKEN_IMAGE_ICON_SIZE
            + engine.measure_text_with_css_spacing("ALTERNATIVE TEXT", 20.0, &node.style, engine.root_font_px);
        assert_eq!(engine.intrinsic_dimensions(&node), Some((expected, 30.0)));
        assert!(node.text.is_empty() && node.children.is_empty());
    }

    #[test]
    fn failed_generated_content_image_has_zero_natural_dimensions() {
        let engine = LayoutEngine::new();
        let mut node = WebCore::new("img");
        node.generated_content_image = true;
        node.attributes.insert("src", "generated.svg");
        assert_eq!(engine.intrinsic_dimensions(&node), None);
        node.image_load_failed = true;
        assert_eq!(engine.intrinsic_dimensions(&node), Some((0.0, 0.0)));
        node.counter_symbol_image = true;
        let em = node.style.font_size_px(engine.root_font_px, engine.root_font_px);
        assert_eq!(engine.intrinsic_dimensions(&node), Some((em, em)));
        node.counter_symbol_image = false;
        node.image_load_failed = false;
        node.attributes.insert("src", "");
        assert_eq!(engine.intrinsic_dimensions(&node), Some((0.0, 0.0)));
    }

    #[test]
    fn failed_css_content_image_has_zero_natural_dimensions_not_html_fallback() {
        let engine = LayoutEngine::new();
        let mut node = WebCore::new("img");
        node.attributes.insert("width", "80");
        node.attributes.insert("height", "40");
        node.attributes.insert("alt", "HTML alternative");
        assert_eq!(engine.intrinsic_dimensions(&node), Some((80.0, 40.0)));
        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style),
            "content", "url(failed.svg)");
        assert!(crate::types::content_image::reconcile_content_image(&mut node, "https://example.test/"));
        assert_eq!(engine.intrinsic_dimensions(&node), Some(DEFAULT_REPLACED_OBJECT_SIZE));
        node.image_load_failed = true;
        assert_eq!(engine.intrinsic_dimensions(&node), Some(DEFAULT_REPLACED_OBJECT_SIZE),
            "native failure does not fail the CSS replacement request");
        node.content_image.as_mut().unwrap().fail();
        assert_eq!(engine.intrinsic_dimensions(&node), Some((0.0, 0.0)));
        crate::images::set_image_on_node(&mut node, vec![255; 4], 1, 1);
        assert_eq!(engine.intrinsic_dimensions(&node), Some((0.0, 0.0)),
            "native pixels do not supply CSS replacement intrinsic dimensions");
        node.content_image.as_mut().unwrap().set_decoded(crate::html::DecodedImage::Raster(
            std::sync::Arc::new(vec![255; 24]), 3, 2));
        assert_eq!(engine.intrinsic_dimensions(&node), Some((3.0, 2.0)));
        node.image_data = None;
        node.image_width = 0;
        node.image_height = 0;
        node.image_load_failed = true;
        assert_eq!(engine.intrinsic_dimensions(&node), Some((3.0, 2.0)));
        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style), "content", "none");
        assert_eq!(engine.intrinsic_dimensions(&node), Some((80.0, 40.0)));
    }
}

fn filter_establishes_containing_block(node: &WebCore) -> bool {
    let style = &node.style;
    if node.layout.is_document_element || matches!(style.display, Display::None | Display::Contents) {
        return false;
    }
    if style.rare().will_change_filter_containing_block {
        return true;
    }
    let filter = style.rare().filter.trim();
    let has_active_filter = !filter.is_empty() && !filter.eq_ignore_ascii_case("none");
    let backdrop_filter = style.rare().backdrop_filter.trim();
    let has_active_backdrop_filter =
        !backdrop_filter.is_empty() && !backdrop_filter.eq_ignore_ascii_case("none");
    has_active_filter || has_active_backdrop_filter
}

pub(crate) fn establishes_positioned_containing_block(node: &WebCore) -> bool {
    let style = &node.style;
    let transform = style.transform.trim();
    let has_active_transform = !transform.is_empty() && !transform.eq_ignore_ascii_case("none");

    !matches!(style.position, Position::Static)
        || (node.transform_applies()
            && (style.has_transform() || has_active_transform || style.will_change_transform))
        || filter_establishes_containing_block(node)
        || node.has_layout_containment()
        || node.has_paint_containment()
}

pub(crate) fn establishes_fixed_positioned_containing_block(node: &WebCore) -> bool {
    let style = &node.style;
    let transform = style.transform.trim();
    let has_active_transform = !transform.is_empty() && !transform.eq_ignore_ascii_case("none");

    (node.transform_applies()
        && (style.has_transform() || has_active_transform || style.will_change_transform))
        || filter_establishes_containing_block(node)
        || node.has_layout_containment()
        || node.has_paint_containment()
}

pub(super) fn vertical_scrollbar_gutters(engine: &LayoutEngine, node: &WebCore, auto_present: bool) -> (f32, f32) {
    if node.used_display() == Display::Inline || engine.uses_viewport_scrollbar(node)
        || node.used_overflow().1 == Overflow::Clip {
        return (0.0, 0.0);
    }
    let show = node.used_overflow().1 == Overflow::Scroll || auto_present;
    let (left, right) = node.style.scrollbar_gutter_edges(show);
    let width = node.style.scrollbar_width_px();
    (if left { width } else { 0.0 }, if right { width } else { 0.0 })
}

pub(super) fn needs_auto_scrollbar_measurement(engine: &LayoutEngine, node: &WebCore) -> bool {
    node.used_display() != Display::Inline && !engine.uses_viewport_scrollbar(node)
        && node.used_overflow().1 == Overflow::Auto
        && !node.style.scrollbar_gutter.split_whitespace().any(|value| value == "stable")
        && node.style.scrollbar_width_px() > 0.0
}

pub(crate) fn scroll_extents_from_children(
    engine: &LayoutEngine,
    node: &WebCore,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    content_h: f32,
) -> (f32, f32) {
    let contains_fixed = establishes_fixed_positioned_containing_block(node);
    let anonymous_items = matches!(node.used_display(),
        Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid);
    let mut direct = node.effective_children().iter();
    let mut contents = Vec::new();
    let children = std::iter::from_fn(|| loop {
        let child = direct.next().or_else(|| contents.pop())?;
        if child.used_display() == Display::Contents {
            contents.extend(child.effective_children());
        } else {
            return Some(child);
        }
    });
    let (width, height) = children
        .filter(|child| {
            !matches!(child.used_display(), Display::None)
                && (!matches!(child.style.position, Position::Fixed) || contains_fixed)
                && !is_layout_inert_svg_node(child)
                // Flex/grid whitespace sequences generate no anonymous item,
                // even if a prior formatting context left retained geometry.
                && !(anonymous_items && child.is_text_node()
                    && !matches!(child.style.position, Position::Absolute | Position::Fixed)
                    && child.text.chars().all(|ch| ch.is_ascii_whitespace()))
                && (child.layout.margin_rect.w > 0.0 || child.layout.margin_rect.h > 0.0
                    || child.layout.scroll_width > 0.0 || child.layout.scroll_height > 0.0)
        })
        .fold((content_w, content_h), |(width, height), child| {
            let own_right = child.layout.border_rect.right().max(child.layout.margin_rect.right());
            let overflow = child.used_overflow();
            let viewport_owned = engine.uses_viewport_scrollbar(child);
            let paint_clip = child.has_paint_containment().then(|| {
                crate::css::overflow_clip_rect_for_node(child, 0.0, 0.0,
                    child.style.font_size_px(engine.root_font_px, engine.root_font_px),
                    engine.root_font_px)
            });
            let overflow_right = if viewport_owned || matches!(overflow.0, Overflow::Visible) {
                child.layout.content_rect.x + child.layout.scroll_width
            } else {
                own_right
            };
            let own_bottom = child.layout.margin_rect.y + child.layout.margin_rect.h;
            let overflow_bottom = if viewport_owned || matches!(overflow.1, Overflow::Visible) {
                child.layout.content_rect.y + child.layout.scroll_height
            } else {
                own_bottom
            };
            let mut right = own_right.max(paint_clip.map_or(overflow_right,
                |clip| overflow_right.min(clip.right())));
            let mut bottom = own_bottom.max(paint_clip.map_or(overflow_bottom,
                |clip| overflow_bottom.min(clip.bottom())));
            if child.transform_applies() && child.style.has_transform() {
                let context = crate::types::TransformCtx {
                    font_px: child.style.font_size_px(engine.root_font_px, engine.root_font_px),
                    root_font_px: engine.root_font_px,
                    viewport_w: engine.viewport_w,
                    viewport_h: engine.viewport_h,
                };
                let [a, b, c, d, e, f] = crate::renderer::display_list_builder::compute_transform_matrix(
                    &child.style, &crate::types::transform_reference_rect(child), &context,
                );
                let bounds = crate::types::Rect::new(child.layout.margin_rect.x,
                    child.layout.margin_rect.y,
                    right - child.layout.margin_rect.x, bottom - child.layout.margin_rect.y);
                let projected = crate::types::transformed_rect(bounds,
                    tiny_skia::Transform::from_row(a, b, c, d, e, f));
                // In-flow boxes retain their original flow contribution. Out-of-flow
                // positioned boxes contribute only their projected overflow bounds.
                if matches!(child.style.position, Position::Absolute | Position::Fixed) {
                    right = projected.right();
                    bottom = projected.bottom();
                } else {
                    // Preserve the normal-flow footprint, not the intermediate
                    // relative offset which the transform can cancel (centering
                    // with left:50% and translateX(-50%), for example).
                    let (dx, dy) = block::relative_offset(engine, child,
                        context.font_px, content_w, engine.root_font_px);
                    right = (right - dx).max(projected.right());
                    bottom = (bottom - dy).max(projected.bottom());
                }
            }
            // An empty zero-height row has no horizontal scrollable area;
            // retain vertical positioned extents independently, including
            // empty auto-width positioned boxes below the document.
            let horizontal_area = child.layout.border_rect.h > 0.0
                || child.layout.margin_rect.h > 0.0 || child.layout.scroll_height > 0.0;
            (if horizontal_area { width.max(right - content_x) } else { width },
                height.max(bottom - content_y))
        });
    // Edge addition followed by origin subtraction can manufacture overflow
    // from f32 roundoff. Bound those two operations at their document scale;
    // do not use a pixel-sized tolerance that would discard real small overflow.
    let normalize = |extent: f32, size: f32, origin: f32| {
        let edge_scale = origin.abs().max((origin + size).abs());
        let roundoff = 2.0 * f32::EPSILON * edge_scale;
        if extent - size <= roundoff { size } else { extent }
    };
    (
        normalize(width, content_w, content_x),
        normalize(height, content_h, content_y),
    )
}

#[cfg(test)]
mod paint_containment_scroll_tests {
    use super::*;

    #[test]
    fn paint_containment_scroll_clip_margin_and_transform_preserve_own_footprint() {
        for (clip, expected) in [("padding-box 0px", (108.0, 78.0)),
            ("padding-box 7px", (110.0, 80.0)), ("content-box 7px", (108.0, 78.0)),
            ("border-box 7px", (112.0, 82.0))] {
            for transformed in [false, true] {
                let transform = if transformed { "transform:translate(24px,16px);transform-origin:0 0" } else { "" };
                let mut doc = crate::parse_html(&format!("<!doctype html><style>body{{margin:0}}\
                    #outer{{position:absolute;left:10px;top:20px;width:80px;height:40px;\
                    margin:3px;padding:4px;border:2px solid;contain:paint;overflow:visible;\
                    overflow-clip-margin:{clip};{transform}}}\
                    #escape{{position:absolute;left:0;top:0;width:1000px;height:2000px}}</style>\
                    <div id=outer><div id=escape></div></div>"));
                let mut engine = LayoutEngine::new();
                engine.viewport_h = 200.0;
                engine.layout(&mut doc, 320.0);
                let outer = doc.find_webcore(doc.get_element_by_id("outer").unwrap()).unwrap();
                assert_eq!(outer.layout.content_rect, Rect::new(19.0, 29.0, 80.0, 40.0));
                assert_eq!(outer.layout.margin_rect, Rect::new(10.0, 20.0, 98.0, 58.0));
                let escape = doc.find_webcore(doc.get_element_by_id("escape").unwrap()).unwrap();
                assert_eq!(escape.layout.content_rect, Rect::new(15.0, 25.0, 1000.0, 2000.0),
                    "absolute overflow is anchored at padding, not content");
                assert_eq!((outer.layout.scroll_width, outer.layout.scroll_height),
                    (escape.layout.margin_rect.right() - outer.layout.content_rect.x,
                        escape.layout.margin_rect.bottom() - outer.layout.content_rect.y),
                    "internal overflow must remain exact: outer={:?} escape={:?} retained={:?}",
                    outer.layout.content_rect, escape.layout.margin_rect,
                    (outer.layout.scroll_width, outer.layout.scroll_height));
                let mut probe = WebCore::new("div");
                probe.children.push(outer.clone());
                let actual = scroll_extents_from_children(&engine, &probe, 0.0, 0.0, 0.0, 0.0);
                let expected = if transformed { (expected.0 + 24.0, expected.1 + 16.0) } else { expected };
                assert_eq!(actual, expected, "clip={clip} transformed={transformed}");
            }
        }
    }

    #[test]
    fn paint_containment_scroll_captured_fixed_retains_local_scroll_not_root_escape() {
        let mut doc = crate::parse_html("<!doctype html><style>body{margin:0}\
            #outer{position:relative;contain:paint;overflow:auto;width:80px;height:40px}\
            #fixed{position:fixed;left:250px;top:150px;width:80px;height:40px}</style>\
            <div id=outer><div id=fixed></div></div>");
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 200.0;
        engine.layout(&mut doc, 320.0);
        let outer_id = doc.get_element_by_id("outer").unwrap();
        let outer = doc.find_webcore(outer_id).unwrap();
        assert_eq!((outer.layout.scroll_width, outer.layout.scroll_height), (330.0, 190.0));
        assert_eq!(Document::scroll_height(&doc.root), 40.0);
        let fixed = doc.find_webcore(doc.get_element_by_id("fixed").unwrap()).unwrap();
        assert!(fixed.layout.fixed_captured, "fixture must use a local fixed containing block");
        doc.element_scroll_to(outer_id, 50.0, 30.0);
        assert_eq!((doc.element_scroll_left(outer_id), doc.element_scroll_top(outer_id)), (50.0, 30.0));
        assert_eq!((doc.scroll_x, doc.scroll_y), (0.0, 0.0));
        assert_eq!(Document::scroll_height(&doc.root), 40.0);
    }

    fn mutation_source(contain: &str, height: f32) -> String {
        format!("<!doctype html><style>html{{scrollbar-width:none}}body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}\
            #outer{{position:relative;width:80%;height:{height}px;contain:{contain}}}\
            #inner{{position:relative;width:100px;height:40px}}\
            #inner::before{{content:'';position:absolute;top:0;bottom:-99999px;left:0;width:1px;background:red}}\
            footer{{height:20px}}</style><section id=outer><div id=inner>Neutral text</div></section><footer>End</footer>")
    }

    fn mutation_geometry(node: &WebCore, out: &mut Vec<String>) {
        let l = &node.layout;
        // Retained inline overrides and a cold stylesheet spell the same
        // computed inputs differently. Compare style-box geometry, not CSS text.
        let text = if node.tag == "style" { "" } else { &node.text };
        out.push(format!("{:?}", (&node.tag, text,
            (l.content_rect, l.padding_rect, l.border_rect, l.margin_rect),
            (l.baseline, l.scroll_width, l.scroll_height), &l.box_fragments)));
        for line in &l.line_cache {
            out.push(format!("{:?}", (line.text_start, line.text_length,
                [line.x, line.y, line.width, line.height, line.ascent, line.descent,
                    line.extra_space_per_word, line.text_x_offset].map(f32::to_bits),
                &line.char_x, &line.visual_segments)));
        }
        for child in node.effective_children() { mutation_geometry(child, out); }
    }

    #[test]
    fn paint_containment_scroll_add_remove_resize_matches_cold_geometry_and_pixels() {
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                let mut fonts = inline_layout::cache_test_font_system(false);
                fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
                fonts.db_mut().set_serif_family("Rune Cache Fixture");
                let mut renderer = crate::Renderer::from_font_system(fonts);
                renderer.use_tiles = tiled;
                let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&mutation_source("paint", 80.0)), 320.0, 200.0);
                frame.engine.font_system = Some(&mut renderer.font_system);
                frame.engine.scale = scale;
                for (pass, (contain, height, width)) in [("paint", 80.0, 320.0),
                    ("none", 80.0, 320.0), ("paint", 120.0, 180.0),
                    ("none", 60.0, 480.0), ("paint", 80.0, 320.0)].into_iter().enumerate() {
                    if pass > 0 {
                        // Populate the old cache before changing the proof inputs.
                        frame.doc.cached_scroll_height();
                        let id = frame.doc.get_element_by_id("outer").unwrap();
                        frame.doc.set_attribute(id, "style", &format!("contain:{contain};height:{height}px"));
                        frame.resize(width, 200.0);
                        frame.mark_layout_dirty();
                    }
                    frame.update_frame();
                    let mut cold = crate::frame::EngineFrame::new(crate::parse_html(&mutation_source(contain, height)), width, 200.0);
                    cold.engine.font_system = Some(&mut renderer.font_system);
                    cold.engine.scale = scale;
                    cold.update_frame();
                    assert_eq!(frame.doc.cached_scroll_height(), cold.doc.cached_scroll_height());
                    if contain == "paint" {
                        assert_eq!(frame.doc.cached_scroll_height(), height + 20.0);
                    } else {
                        assert!(frame.doc.cached_scroll_height() > 99000.0);
                    }
                    let mut actual_geometry = Vec::new();
                    let mut cold_geometry = Vec::new();
                    mutation_geometry(&frame.doc.root, &mut actual_geometry);
                    mutation_geometry(&cold.doc.root, &mut cold_geometry);
                    assert_eq!(actual_geometry.len(), cold_geometry.len());
                    for (index, (actual, expected)) in actual_geometry.iter().zip(&cold_geometry).enumerate() {
                        assert_eq!(actual, expected, "geometry entry {index} pass={pass} DPR={scale} tiled={tiled}");
                    }
                    let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (200.0 * scale) as u32).unwrap();
                    renderer.invalidate_display_list();
                    renderer.render(&mut frame.doc, &mut pixels, scale);
                    let mut expected = tiny_skia::Pixmap::new(pixels.width(), pixels.height()).unwrap();
                    renderer.invalidate_display_list();
                    renderer.render(&mut cold.doc, &mut expected, scale);
                    assert!(pixels.data().chunks_exact(4).any(|p| p != [255, 255, 255, 255]));
                    assert!(pixels.data() == expected.data(), "first pixel difference {:?} pass={pass} DPR={scale} tiled={tiled}",
                        pixels.data().chunks_exact(4).zip(expected.data().chunks_exact(4)).enumerate().find(|(_, (a, b))| a != b));
                }
            }
        }
    }

    #[test]
    fn paint_containment_bounds_decorative_overflow_without_capping_visible_content() {
        for display in ["block", "flex", "grid"] {
            for contain in ["none", "layout", "paint", "content", "strict"] {
                let mut doc = crate::parse_html(&format!(
                    "<style>body{{margin:0}}#outer{{display:{display};position:relative;\
                     width:200px;height:120px;contain:{contain}}}\
                     #inner{{position:relative;width:100px;height:40px}}\
                     #inner::before{{content:'';position:absolute;top:0;bottom:-99999px;\
                     left:0;width:1px;background:red}}\
                     #wide{{position:absolute;top:0;left:0;width:100000px;height:1px}}\
                     footer{{height:30px}}</style><body><section id=outer>\
                     <div id=inner>text</div><div id=wide></div></section><footer>end</footer>"
                ));
                let mut engine = LayoutEngine::new();
                engine.viewport_h = 200.0;
                engine.layout(&mut doc, 320.0);
                let root = &doc.root.layout;
                let clipped = matches!(contain, "paint" | "content" | "strict");
                if clipped {
                    assert!(root.scroll_height < 1000.0, "{display} {contain}: {}", root.scroll_height);
                    assert!(root.scroll_width < 1000.0, "{display} {contain}: {}", root.scroll_width);
                } else {
                    assert!(root.scroll_height > 99000.0, "{display} {contain}: {}", root.scroll_height);
                    assert!(root.scroll_width > 99000.0, "{display} {contain}: {}", root.scroll_width);
                }
                let outer = doc.find_webcore(doc.get_element_by_id("outer").unwrap()).unwrap();
                assert_eq!(outer.layout.content_rect.h, 120.0);
                assert!(outer.layout.scroll_height > 99000.0,
                    "containment clips propagation, not the retained inner extent");
            }
        }
    }
}

pub(crate) fn update_scroll_extents_from_children(
    engine: &LayoutEngine,
    node: &mut WebCore,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    content_h: f32,
) {
    let (natural_scroll_w, natural_scroll_h) =
        scroll_extents_from_children(engine, node, content_x, content_y, content_w, content_h);
    node.layout.scroll_width = natural_scroll_w;
    node.layout.scroll_height = natural_scroll_h;
    clamp_scroll_offsets(node, content_w, content_h);
}

pub(crate) fn clamp_scroll_offsets(node: &mut WebCore, content_w: f32, content_h: f32) {
    let overflow = node.used_overflow();
    if overflow.0.allows_programmatic_scroll() {
        let max_scroll_x = (node.layout.scroll_width - content_w).max(0.0);
        node.layout.scroll_left = node.layout.scroll_left.min(max_scroll_x).max(0.0);
    } else {
        node.layout.scroll_left = 0.0;
    }
    if overflow.1.allows_programmatic_scroll() {
        let max_scroll_y = (node.layout.scroll_height - content_h).max(0.0);
        node.layout.scroll_top = node.layout.scroll_top.min(max_scroll_y).max(0.0);
    } else {
        node.layout.scroll_top = 0.0;
    }
}

// ─── Font loading helpers ──────────────────────────────────────────────────────

struct RemoteFontFetchState {
    result: std::sync::Mutex<Option<Option<std::sync::Arc<Vec<u8>>>>>,
    done: std::sync::Condvar,
}

static REMOTE_FONT_BYTES_CACHE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<Vec<u8>>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
const REMOTE_FONT_BYTES_CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;

static REMOTE_FONT_BYTES_IN_FLIGHT: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<RemoteFontFetchState>>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

struct DecodedFontEntry {
    source: std::sync::Arc<Vec<u8>>,
    sfnt: std::sync::Arc<Vec<u8>>,
}

// No timestamp, formatting, or environment lookup unless profiling is active.
macro_rules! trace_font_readiness {
    ($($args:tt)*) => {
        if crate::profile::is_enabled() {
            static ENABLED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(||
                std::env::var("WEBCORE_TRACE_FONTS").as_deref() == Ok("1"));
            if *ENABLED {
                eprintln!("[font-readiness] at={:?} {}", std::time::Instant::now(),
                    format_args!($($args)*));
            }
        }
    };
}

struct PendingFontResult {
    faces: Vec<crate::css::FontFaceDecl>,
    url: String,
    bytes: Option<std::sync::Arc<Vec<u8>>>,
    prepared_faces: Option<Vec<fontdb::FaceInfo>>,
    requested_at: std::time::Instant,
    completed_at: std::time::Instant,
}

struct PreparedFontSource {
    bytes: std::sync::Arc<Vec<u8>>,
    faces: Vec<fontdb::FaceInfo>,
}

const FONT_DISPLAY_FALLBACK_SWAP_PERIOD: std::time::Duration = std::time::Duration::from_secs(3);
const FONT_DISPLAY_OPTIONAL_LOAD_PERIOD: std::time::Duration =
    std::time::Duration::from_millis(100);

fn font_retry_can_start(face: &crate::css::FontFaceDecl,
    requested: Option<std::time::Instant>, now: std::time::Instant,
) -> bool {
    #[cfg(test)]
    let now = crate::frame::inset_animation_work_tests::now().unwrap_or(now);
    requested.is_none_or(|requested| font_face_can_swap(face, now.saturating_duration_since(requested)))
}

fn font_face_can_swap(face: &crate::css::FontFaceDecl, elapsed: std::time::Duration) -> bool {
    match face.display.as_deref() {
        Some("fallback") => elapsed <= FONT_DISPLAY_FALLBACK_SWAP_PERIOD,
        Some("optional") => elapsed <= FONT_DISPLAY_OPTIONAL_LOAD_PERIOD,
        _ => true,
    }
}

#[derive(Default)]
struct DecodedFontCache {
    entries: std::collections::HashMap<u64, Vec<DecodedFontEntry>>,
    bytes: usize,
}

static DECODED_FONT_CACHE: std::sync::LazyLock<std::sync::Mutex<DecodedFontCache>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(DecodedFontCache::default()));
const DECODED_FONT_CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;

fn is_font_data(bytes: &[u8]) -> bool {
    matches!(
        bytes.get(..4),
        Some(b"wOF2" | b"wOFF" | b"OTTO" | b"ttcf" | b"true" | b"typ1" | b"\0\x01\0\0")
    ) || is_eot_data(bytes)
}

fn is_eot_data(bytes: &[u8]) -> bool {
    crate::fonts::eot::parse_prefix(bytes)
        .ok()
        .flatten()
        .is_some_and(|header| header.total_size == bytes.len())
}

fn has_eot_magic(bytes: &[u8]) -> bool {
    bytes.get(34..36) == Some(&b"LP"[..])
}

#[cfg(test)]
mod font_data_tests {
    use super::is_font_data;
    use base64::Engine;

    #[test]
    fn font_demand_decodes_named_families_without_requesting_generic_aliases() {
        use std::collections::HashSet;
        let generic: HashSet<_> = ["serif, monospace".to_string()].into_iter().collect();
        assert!(super::font_family_names(&generic).is_empty());
        let named: HashSet<_> = [r#""serif", "A,B", monospace"#.to_string()].into_iter().collect();
        assert_eq!(super::font_family_names(&named),
            ["serif".to_string(), "a,b".to_string()].into_iter().collect());
    }

    #[test]
    fn failed_font_completions_preserve_frame_geometry_and_inline_caches() {
        fn snapshot(node: &crate::types::WebCore, out: &mut Vec<(u32, usize, usize, Vec<u64>)>) {
            out.push((
                node.node_id,
                node.layout.line_cache.len(),
                node.layout.inline_runs.len(),
                node.layout
                    .line_cache
                    .iter()
                    .map(|line| line.char_x_key)
                    .collect(),
            ));
            for child in &node.children {
                snapshot(child, out);
            }
            if let Some(shadow) = &node.shadow_root {
                for child in &shadow.children {
                    snapshot(child, out);
                }
            }
        }
        for failure in 0..3 {
            let mut fonts = super::inline_layout::cache_test_font_system(false);
            let mut frame = crate::frame::EngineFrame::empty(500.0, 300.0);
            frame.engine.font_system = Some(&mut fonts);
            frame.load_html("<style>p{font-family:'Rune Cache Fixture'}</style><p>Unchanged paragraph one</p><p>Unchanged sibling two</p>");
            frame.update_frame();
            frame.update_frame();
            let generation = frame.doc.layout_generation;
            let mut before = Vec::new();
            snapshot(&frame.doc.root, &mut before);
            assert!(
                before
                    .iter()
                    .any(|(_, lines, runs, _)| *lines > 0 && *runs > 0)
            );
            let url = format!("https://example.test/failed-font-{failure}");
            let (tx, rx) = std::sync::mpsc::channel();
            let now = std::time::Instant::now();
            tx.send(super::PendingFontResult {
                faces: vec![crate::css::FontFaceDecl {
                    family: "Failed Unused Face".into(),
                    ..Default::default()
                }],
                url: url.clone(),
                bytes: (failure != 0).then(|| std::sync::Arc::new(b"not a font".to_vec())),
                prepared_faces: (failure == 2).then(Vec::new),
                requested_at: now,
                completed_at: now,
            })
            .unwrap();
            drop(tx);
            frame.engine.pending_fonts.push(rx);
            frame.update_frame();
            assert!(
                frame.engine.failed_font_sources.contains(&url),
                "failure must be consumed"
            );
            assert_eq!(
                frame.doc.layout_generation, generation,
                "failure {failure} must not run geometry"
            );
            let mut after = Vec::new();
            snapshot(&frame.doc.root, &mut after);
            assert_eq!(
                after, before,
                "failure {failure} must preserve unchanged sibling caches"
            );
            assert!(!frame.doc.has_dirty_layout());
        }
    }

    #[test]
    fn failed_font_retry_installing_local_or_cached_candidate_reports_change_and_keeps_clock() {
        for cached in [false, true] {
            let mut fonts = super::inline_layout::cache_test_font_system(false);
            let mut engine = super::LayoutEngine::new();
            engine.font_system = Some(&mut fonts);
            let source = "https://example.test/failed-local-predecessor";
            let family = if cached {
                "Immediate Cached Retry"
            } else {
                "Immediate Local Retry"
            };
            let successor = "https://example.test/already-loaded-successor";
            if cached {
                let id = fonts.db().faces().next().unwrap().id;
                engine
                    .loaded_remote_font_ids
                    .insert(successor.into(), vec![id]);
            }
            let face = crate::css::FontFaceDecl {
                family: family.into(),
                src: if cached {
                    format!("url('{source}'),url('{successor}')")
                } else {
                    format!("url('{source}'),local('Roboto-Regular')")
                },
                size_adjust: Some("110%".into()),
                ..Default::default()
            };
            let requested = std::time::Instant::now() - std::time::Duration::from_millis(10);
            engine.font_request_started.insert(face.clone(), requested);
            engine
                .font_request_pages
                .insert(source.into(), "https://example.test/".into());
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(super::PendingFontResult {
                faces: vec![face.clone()],
                url: source.into(),
                bytes: None,
                prepared_faces: None,
                requested_at: requested,
                completed_at: std::time::Instant::now(),
            })
            .unwrap();
            drop(tx);
            engine.pending_fonts.push(rx);
            assert!(
                engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO),
                "successful synchronous next-source installation still needs geometry"
            );
            assert_eq!(engine.font_request_started[&face], requested);
            assert!(
                fonts
                    .db()
                    .query(&fontdb::Query {
                        families: &[fontdb::Family::Name(family)],
                        ..Default::default()
                    })
                    .is_some()
            );
            assert_eq!(
                super::inline_layout::font_size_adjust_scale(&fonts, family),
                1.1
            );
        }
    }

    #[test]
    fn font_poll_change_scope_ignores_lookup_resets_but_includes_metric_revisions() {
        let fonts = super::inline_layout::cache_test_font_system(false);
        let before = super::inline_layout::font_paint_cache_scope(&fonts);
        super::inline_layout::reset_font_family_caches();
        assert_eq!(super::inline_layout::font_paint_cache_scope(&fonts), before);
        super::inline_layout::set_font_metric_override(
            "Poll Metric Revision Fixture",
            super::inline_layout::FontMetricOverride {
                size_adjust: Some(1.125),
                ..Default::default()
            },
        );
        assert_ne!(super::inline_layout::font_paint_cache_scope(&fonts), before);
    }

    #[test]
    fn paint_only_unicode_demand_queues_new_subset_without_style_or_geometry_invalidation() {
        let mut fonts = super::inline_layout::cache_test_font_system(false);
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        engine.viewport_h = 200.0;
        let mut doc = crate::parse_html(
            "<style>input{font-family:UsageQueue;width:200px;height:30px}</style><input id=field value=Latin>",
        );
        engine.layout(&mut doc, 320.0);
        let latin = crate::css::FontFaceDecl {
            family: "UsageQueue".into(),
            unicode_range: Some("U+0000-00FF".into()),
            src: format!("url('{}')", fixture_data_url()),
            ..Default::default()
        };
        let arabic = crate::css::FontFaceDecl {
            unicode_range: Some("U+0600-06FF".into()),
            src: latin.src.replace("font/woff2", "application/octet-stream"),
            ..latin.clone()
        };
        doc.stylesheet.font_faces = vec![latin.clone(), arabic.clone()];
        engine.load_font_faces(&[latin], "https://example.test/", "");
        drain_font_tasks(&mut engine);
        engine.prioritize_visible_font_tasks(&doc);
        assert!(!engine.font_request_started.contains_key(&arabic));
        assert!(engine.deferred_font_demands.is_empty());
        let generation = doc.layout_generation;
        let usage = doc.font_usage_generation;
        let before_faces = fonts.db().len();
        let id = doc.get_element_by_id("field").unwrap();
        doc.find_webcore_mut(id).unwrap().value_state = Some("ش".into());
        doc.mark_font_usage_changed();
        assert_eq!(doc.font_usage_generation, usage + 1);
        assert!(!doc.style_dirty);
        assert!(!doc.has_dirty_layout());
        engine.prioritize_visible_font_tasks(&doc);
        assert_eq!(engine.deferred_font_demands.len(), 1);
        assert!(engine.has_pending_fonts());
        assert_eq!(
            fonts.db().len(),
            before_faces,
            "priority must not install aliases"
        );
        assert!(!engine.poll_pending_fonts_budgeted(0, std::time::Duration::ZERO));
        assert_eq!(engine.deferred_font_demands.len(), 1);
        engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO);
        assert!(engine.deferred_font_demands.is_empty());
        assert!(
            engine
                .scheduled_remote_font_bindings
                .iter()
                .any(|(_, face)| face == &arabic)
        );
        drain_font_tasks(&mut engine);
        assert!(fonts.db().len() > before_faces);
        assert_eq!(doc.layout_generation, generation);
        assert!(!doc.style_dirty);
        assert!(!doc.has_dirty_layout());
        let scans = engine.visible_font_scans;
        for _ in 0..100 {
            doc.mark_font_usage_changed();
            engine.prioritize_visible_font_tasks(&doc);
        }
        assert_eq!(
            engine.visible_font_scans, scans,
            "settled faces need no typing scans"
        );
    }

    #[test]
    fn completed_font_tasks_use_node_demand_for_ascii_edits_and_new_arabic_subset() {
        let mut fonts = super::inline_layout::cache_test_font_system(false);
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        engine.viewport_h = 200.0;
        let mut doc = crate::parse_html(
            "<style>input{font-family:NodeDemand;width:200px;height:30px}</style><input id=field value=Latin><input id=other value=Latin>",
        );
        engine.layout(&mut doc, 320.0);
        let latin = crate::css::FontFaceDecl {
            family: "NodeDemand".into(),
            unicode_range: Some("U+0000-00FF".into()),
            src: format!("url('{}')", fixture_data_url()),
            ..Default::default()
        };
        let arabic = crate::css::FontFaceDecl {
            unicode_range: Some("U+0600-06FF".into()),
            src: latin.src.replace("font/woff2", "application/octet-stream"),
            ..latin.clone()
        };
        let unused = crate::css::FontFaceDecl {
            family: "NeverReferenced".into(),
            ..latin.clone()
        };
        doc.stylesheet.font_faces = vec![latin.clone(), arabic.clone(), unused.clone()];
        engine.load_font_faces(std::slice::from_ref(&latin), "https://example.test/", "");
        drain_font_tasks(&mut engine);
        assert!(engine.font_task_handles.is_empty());
        assert!(!engine.has_pending_fonts());
        engine.prioritize_visible_font_tasks(&doc);
        let scans = engine.visible_font_scans;
        let generation = doc.layout_generation;
        let id = doc.get_element_by_id("field").unwrap();
        let other = doc.get_element_by_id("other").unwrap();
        for count in 0..100 {
            doc.find_webcore_mut(id).unwrap().value_state = Some(format!("Latin{count}"));
            doc.mark_font_usage_changed_for_node(id);
            engine.prioritize_visible_font_tasks(&doc);
            assert_eq!(
                engine.visible_font_scans, scans,
                "ASCII must not rescan DOM"
            );
            assert!(engine.deferred_font_demands.is_empty());
            assert!(!engine.has_pending_fonts());
        }
        doc.find_webcore_mut(id).unwrap().value_state = Some("ش".into());
        doc.mark_font_usage_changed_for_node(id);
        engine.prioritize_visible_font_tasks(&doc);
        assert_eq!(engine.visible_font_scans, scans);
        assert_eq!(engine.deferred_font_demands.len(), 1);
        assert_eq!(engine.deferred_font_demands.front().unwrap().0, arabic);
        assert!(
            engine.visible_font_requests.contains(&latin),
            "other input retains Latin demand"
        );
        assert!(engine.visible_font_requests.contains(&arabic));
        assert!(!engine.font_request_started.contains_key(&unused));
        doc.find_webcore_mut(other).unwrap().value_state = Some("ش".into());
        doc.mark_font_usage_changed_for_node(other);
        engine.prioritize_visible_font_tasks(&doc);
        assert_eq!(engine.visible_font_scans, scans);
        assert!(
            !engine.visible_font_requests.contains(&latin),
            "last Latin contributor demotes"
        );
        assert_eq!(
            engine.deferred_font_demands.len(),
            1,
            "subset request is deduplicated"
        );
        assert_eq!(doc.layout_generation, generation);
        assert!(!doc.style_dirty);
        assert!(!doc.has_dirty_layout());
        doc.mark_font_usage_changed();
        engine.prioritize_visible_font_tasks(&doc);
        assert_eq!(
            engine.visible_font_scans,
            scans + 1,
            "wide signals remain conservative"
        );
        assert_eq!(
            engine.visible_font_requests,
            super::visible_font_face_demand(&doc)
        );
    }

    #[test]
    fn node_font_demand_refreshes_ancestor_text_pseudos_without_full_scan() {
        let mut engine = super::LayoutEngine::new();
        engine.viewport_h = 200.0;
        let mut doc = crate::parse_html("<p id=parent><span id=child>Latin</span></p>");
        engine.layout(&mut doc, 320.0);
        let parent = doc.get_element_by_id("parent").unwrap();
        let child = doc.get_element_by_id("child").unwrap();
        let text = doc.get_node(child).unwrap().children[0].node_id;
        let mut pseudo = doc.get_node(parent).unwrap().style.as_ref().clone();
        pseudo.font_family = "AncestorDemand".into();
        std::sync::Arc::make_mut(&mut doc.find_webcore_mut(parent).unwrap().style)
            .first_line_style = Some(Box::new(pseudo));
        let latin = crate::css::FontFaceDecl {
            family: "AncestorDemand".into(),
            unicode_range: Some("U+0000-00FF".into()),
            ..Default::default()
        };
        let greek = crate::css::FontFaceDecl {
            unicode_range: Some("U+0370-03FF".into()),
            ..latin.clone()
        };
        doc.stylesheet.font_faces = vec![latin.clone(), greek.clone()];
        assert!(engine.update_visible_font_demand(&doc));
        assert!(engine.visible_font_requests.contains(&latin));
        let scans = engine.visible_font_scans;
        doc.find_webcore_mut(text).unwrap().text = "Ω".into();
        doc.mark_font_usage_changed_for_node(text);
        assert!(engine.update_visible_font_demand(&doc));
        assert_eq!(engine.visible_font_scans, scans);
        assert!(engine.visible_font_requests.contains(&greek));
        assert!(!engine.visible_font_requests.contains(&latin));
        assert_eq!(
            engine.visible_font_requests,
            super::visible_font_face_demand(&doc)
        );
    }

    #[test]
    fn deferred_local_font_alias_installation_reports_geometry_work_only_at_poll() {
        let mut fonts = super::inline_layout::cache_test_font_system(false);
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        engine.viewport_h = 200.0;
        let mut doc = crate::parse_html(
            "<style>input{font-family:DeferredAlias;width:200px;height:30px}</style><input value=hello>",
        );
        engine.layout(&mut doc, 320.0);
        let face = crate::css::FontFaceDecl {
            family: "DeferredAlias".into(),
            src: "local('Roboto-Regular')".into(),
            ..Default::default()
        };
        doc.stylesheet.font_faces.push(face);
        let before = fonts.db().len();
        let generation = doc.layout_generation;
        doc.mark_font_usage_changed();
        engine.prioritize_visible_font_tasks(&doc);
        assert_eq!(fonts.db().len(), before);
        assert_eq!(engine.deferred_font_demands.len(), 1);
        assert!(engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO));
        assert!(fonts.db().len() > before);
        assert!(!engine.has_pending_fonts());
        assert_eq!(doc.layout_generation, generation);
        assert!(!doc.style_dirty);
        assert!(!doc.has_dirty_layout());
    }

    #[test]
    fn local_feature_declaration_changes_publish_without_repeating_unchanged_bindings() {
        let mut fonts = super::inline_layout::cache_test_font_system(false);
        let original = fonts.db().faces().next().unwrap().id;
        let source = fonts.db().with_face_data(original, |bytes, _| bytes.as_ptr() as usize).unwrap();
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        let baseline = crate::css::FontFaceDecl { family: "Feature Alias".into(),
            src: "local('Roboto-Regular')".into(), feature_settings: Some("normal".into()),
            ..Default::default() };
        engine.load_font_faces(std::slice::from_ref(&baseline), "https://example.test/", "office AV");
        let measure = |engine: &super::LayoutEngine| engine.measure_text_cached_with_stretch(
            "office AV", 40.0, crate::types::FontWeight::Normal,
            crate::types::FontStyle::Normal, "Feature Alias", 100.0);
        let before = measure(&engine);
        let mut changed = baseline.clone();
        changed.feature_settings = Some("'kern' off, 'liga' off".into());
        let faces = [baseline.clone(), changed];
        engine.load_font_faces(&faces, "https://example.test/", "office AV");
        let after = measure(&engine);
        assert_ne!(before, after, "later feature descriptors must reach measurement");
        let count = fonts.db().len();
        let revision = crate::fonts::css_face_revision();
        engine.load_font_faces(&faces, "https://example.test/", "office AV");
        assert_eq!(fonts.db().len(), count);
        assert_eq!(crate::fonts::css_face_revision(), revision);
        assert_eq!(engine.scheduled_local_font_bindings.len(), 2);
        assert_eq!(measure(&engine), after);
        for face in fonts.db().faces() {
            assert_eq!(fonts.db().with_face_data(face.id, |bytes, _| bytes.as_ptr() as usize), Some(source),
                "aliases must reuse the existing font bytes");
        }
        engine.reset_document_font_requests();
        assert!(engine.scheduled_local_font_bindings.is_empty());
        assert_eq!(fonts.db().len(), count, "request reset must not delete reusable font data");
    }

    #[test]
    fn pending_font_priority_snapshot_skips_static_polls_and_refreshes_on_scroll() {
        let mut fonts = super::inline_layout::cache_test_font_system(false);
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        engine.viewport_h = 200.0;
        let mut doc = crate::parse_html(
            "<style>body{margin:0}p{margin:0;font-family:QueueVisible}#below{margin-top:2000px;font-family:QueueBelow}</style><p>Visible</p><p id=below>Below</p>",
        );
        engine.layout(&mut doc, 320.0);
        let face = |family: &str| crate::css::FontFaceDecl {
            family: family.into(),
            src: format!("url('{}')", fixture_data_url()),
            ..Default::default()
        };
        let visible = face("QueueVisible");
        let below = face("QueueBelow");
        doc.stylesheet.font_faces = vec![visible.clone(), below.clone()];
        engine.load_font_faces(&doc.stylesheet.font_faces, "https://example.test/", "");
        assert!(!engine.font_task_handles.is_empty());
        engine.prioritize_visible_font_tasks(&doc);
        let scans = engine.visible_font_scans;
        assert!(engine.visible_font_requests.contains(&visible));
        assert!(!engine.visible_font_requests.contains(&below));
        for _ in 0..100 {
            engine.prioritize_visible_font_tasks(&doc);
        }
        assert_eq!(
            engine.visible_font_scans, scans,
            "static pending polls must not walk DOM"
        );
        let below_id = doc.get_element_by_id("below").unwrap();
        doc.scroll_y = doc.get_box_by_id(below_id).unwrap().layout.border_rect.y;
        engine.prioritize_visible_font_tasks(&doc);
        assert_eq!(engine.visible_font_scans, scans + 1);
        assert!(engine.visible_font_requests.contains(&below));
        assert!(
            !engine.visible_font_requests.contains(&visible),
            "old viewport demand must not stay visible"
        );
        for _ in 0..100 {
            engine.prioritize_visible_font_tasks(&doc);
        }
        assert_eq!(engine.visible_font_scans, scans + 1);
        drain_font_tasks(&mut engine);
    }

    #[test]
    fn font_priority_snapshot_invalidates_on_layout_stylesheet_and_document_changes() {
        let mut fonts = super::inline_layout::cache_test_font_system(false);
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        engine.viewport_h = 200.0;
        let mut doc =
            crate::parse_html("<style>p{font-family:QueueMutation}</style><p id=text>Latin</p>");
        engine.layout(&mut doc, 320.0);
        let latin = crate::css::FontFaceDecl {
            family: "QueueMutation".into(),
            unicode_range: Some("U+0000-00FF".into()),
            ..Default::default()
        };
        let greek = crate::css::FontFaceDecl {
            unicode_range: Some("U+0370-03FF".into()),
            ..latin.clone()
        };
        doc.stylesheet.font_faces = vec![latin.clone(), greek.clone()];
        assert!(engine.update_visible_font_demand(&doc));
        assert!(!engine.update_visible_font_demand(&doc));
        let id = doc.get_element_by_id("text").unwrap();
        let generation = doc.layout_generation;
        doc.set_text_content(id, "Ω");
        assert!(
            doc.style_dirty,
            "structural replacement needs inherited text style"
        );
        engine.layout(&mut doc, 320.0);
        assert!(doc.layout_generation > generation);
        assert!(engine.visible_font_requests.contains(&greek));
        assert!(!engine.visible_font_requests.contains(&latin));
        assert!(
            !engine.update_visible_font_demand(&doc),
            "layout must leave the current generation cached"
        );
        let count = doc.stylesheet.font_faces.len();
        doc.stylesheet.font_faces[1].weight = Some("700".into());
        engine.invalidate_cascade();
        assert!(engine.update_visible_font_demand(&doc));
        assert_eq!(doc.stylesheet.font_faces.len(), count);
        assert!(
            engine
                .visible_font_requests
                .contains(&doc.stylesheet.font_faces[1])
        );
        engine.reset_document_font_requests();
        assert!(engine.visible_font_snapshot.is_none());
        assert!(engine.update_visible_font_demand(&doc));
    }

    fn font_demand_fixture() -> crate::types::WebCore {
        fn style(family: &str) -> crate::types::ComputedStyle {
            let mut style = crate::types::ComputedStyle::default();
            style.font_family = family.into();
            style
        }
        let mut root = crate::types::WebCore::new("div");
        root.text = "\u{df}\u{e9}".into();
        let mut root_style = style("Probe");
        root_style.text_transform = crate::types::TextTransform::Uppercase;
        root_style.before_content = "b".into();
        root_style.before_style = Some(Box::new(style("Probe")));
        root_style.after_content = "k".into();
        root_style.after_style = Some(Box::new(style("Probe")));
        root_style.marker_content = "C".into();
        root_style.marker_style = Some(Box::new(style("MarkerText")));
        root_style.first_line_style = Some(Box::new(style("FirstLine")));
        root.style = std::sync::Arc::new(root_style);
        let mut input = crate::types::WebCore::new("input");
        input.value_state = Some("\u{e9}".into());
        input.attributes.insert("placeholder", "\u{3a9}");
        let mut input_style = style("Probe");
        input_style.placeholder_style = Some(Box::new(style("Placeholder")));
        input.style = std::sync::Arc::new(input_style);
        root.children.push(input);
        let mut marker = crate::types::WebCore::new("li");
        let mut marker_style = style("MarkerOnly");
        marker_style.list_style_type = crate::types::ListStyleType::Decimal;
        marker.style = std::sync::Arc::new(marker_style);
        root.children.push(marker);
        let mut comment = crate::types::WebCore::new("#comment");
        comment.text = "Q".into();
        comment.style = std::sync::Arc::new(style("Probe"));
        root.children.push(comment);
        let mut hidden = crate::types::WebCore::new("div");
        hidden.text = "Z".into();
        let mut hidden_style = style("Probe");
        hidden_style.display = crate::types::Display::None;
        hidden.style = std::sync::Arc::new(hidden_style);
        root.children.push(hidden);
        root
    }

    #[test]
    fn font_coverage_collector_preserves_transformed_control_pseudo_and_marker_text() {
        let root = font_demand_fixture();
        let wanted = ["probe", "markertext", "placeholder", "markeronly", "firstline"]
            .into_iter().map(String::from).collect();
        let mut coverage = std::collections::HashMap::new();
        let mut conservative = std::collections::HashSet::new();
        super::collect_font_face_coverage_by_family(&root, &wanted, &mut coverage,
            &mut conservative, &mut std::collections::HashMap::new());
        assert!(conservative.contains("markeronly") && conservative.contains("firstline"));
        assert!(!coverage.contains_key("markeronly") && !coverage.contains_key("firstline"));
        for (family, text) in [("probe", "b\u{df}\u{e9}SS\u{c9}k\u{e9}"),
            ("markertext", "C"), ("placeholder", "\u{3a9}")] {
            let expected = crate::css::font_face::UnicodeTextCoverage::new(text);
            for range in [None, Some(""), Some("invalid"), Some("U+41-5A"),
                Some("U+61-7A"), Some("U+E9"), Some("U+C9"), Some("U+3A9"),
                Some("U+51"), Some("U+5A"), Some("U+1F600")] {
                assert_eq!(coverage[family].intersects(range), expected.intersects(range),
                    "{family}/{range:?}");
            }
        }
    }

    #[test]
    fn fused_font_demand_preserves_families_and_halves_ranged_tree_visits() {
        use std::collections::{HashMap, HashSet};
        use crate::types::{ComputedStyle, Display, WebCore};
        let mut fixture = font_demand_fixture();
        let style = std::sync::Arc::make_mut(&mut fixture.style);
        for (slot, family) in [
            (&mut style.first_letter_style, "Letter"),
            (&mut style.file_selector_button_style, "FileButton"),
            (&mut style.details_content_style, "Details"),
        ] {
            let mut pseudo = ComputedStyle::default();
            pseudo.font_family = family.into();
            *slot = Some(Box::new(pseudo));
        }
        let mut empty = WebCore::new("div");
        let mut empty_style = ComputedStyle::default();
        empty_style.font_family = "'Comma, Family', Probe".into();
        let mut pseudo = ComputedStyle::default();
        pseudo.font_family = "EmptyPseudo".into();
        empty_style.before_style = Some(Box::new(pseudo));
        empty.style = std::sync::Arc::new(empty_style);
        fixture.children.push(empty);
        let mut control = WebCore::new("textarea");
        control.attributes.insert("value", "\u{1f600}");
        control.attributes.insert("placeholder", "\u{3a9}");
        let mut control_style = ComputedStyle::default();
        control_style.font_family = "Control".into();
        control.style = std::sync::Arc::new(control_style);
        fixture.children.push(control);
        let mut host = WebCore::new("div");
        host.attach_shadow(crate::types::ShadowMode::Open, "");
        let mut shadow_child = WebCore::new("#text");
        shadow_child.text = "\u{3a9}".into();
        let mut shadow_style = ComputedStyle::default();
        shadow_style.font_family = "Shadow".into();
        shadow_child.style = std::sync::Arc::new(shadow_style);
        host.shadow_root.as_mut().unwrap().children.push(shadow_child);
        fixture.children.push(host);
        let mut hidden_child = WebCore::new("div");
        let mut hidden_style = ComputedStyle::default();
        hidden_style.font_family = "HiddenOnly".into();
        hidden_child.style = std::sync::Arc::new(hidden_style);
        let hidden = fixture.children.iter_mut().find(|node| node.style.display == Display::None).unwrap();
        hidden.children.push(hidden_child);
        let mut root = WebCore::new("div");
        root.children = vec![fixture; 128];
        for ranged in [false, true] {
            let wanted: HashSet<String> = if ranged {
                ["probe", "markertext", "placeholder", "markeronly", "firstline", "letter",
                    "filebutton", "details", "control", "shadow", "absent"]
                    .into_iter().map(String::from).collect()
            } else { HashSet::new() };
            super::FONT_FAMILY_VISITS.with(|visits| visits.set(0));
            let expected_families = super::referenced_font_face_families(&root);
            let family_visits = super::FONT_FAMILY_VISITS.with(|visits| visits.get());
            let mut expected_coverage = HashMap::new();
            let mut expected_conservative = HashSet::new();
            super::FONT_DEMAND_VISITS.with(|visits| visits.set(0));
            if ranged {
                super::collect_font_face_coverage_by_family(&root, &wanted, &mut expected_coverage,
                    &mut expected_conservative, &mut HashMap::new());
            }
            let separate_visits = family_visits + super::FONT_DEMAND_VISITS.with(|visits| visits.get());
            super::FONT_DEMAND_VISITS.with(|visits| visits.set(0));
            let mut coverage = HashMap::new();
            let mut conservative = HashSet::new();
            let mut lists = HashSet::new();
            super::collect_font_face_demand(&root, &wanted, &mut coverage, &mut conservative,
                &mut HashMap::new(), &mut lists);
            let families = super::font_family_names(&lists);
            assert_eq!(families, expected_families);
            for family in ["letter", "filebutton", "details", "emptypseudo", "comma, family",
                "control", "shadow"] {
                assert!(families.contains(family), "{family}");
            }
            assert!(!families.contains("'comma") && !families.contains("family'"),
                "the quoted family must remain one decoded lookup key");
            assert!(!families.contains("hiddenonly"));
            assert_eq!(conservative, expected_conservative);
            assert_eq!(coverage.len(), expected_coverage.len());
            for (family, expected) in &expected_coverage {
                for range in [None, Some(""), Some("invalid"), Some("U+41-5A"),
                    Some("U+61-7A"), Some("U+E9"), Some("U+C9"), Some("U+3A9"), Some("U+1F600")] {
                    assert_eq!(coverage[family].intersects(range), expected.intersects(range));
                }
            }
            let fused_visits = super::FONT_DEMAND_VISITS.with(|visits| visits.get());
            assert_eq!(fused_visits, family_visits);
            assert_eq!(separate_visits, fused_visits * if ranged { 2 } else { 1 });
        }
    }

    #[test]
    fn prepare_geometry_fonts_preserves_guards_and_matches_prepared_layout() {
        let mut doc = crate::parse_html(
            "<style>#probe{font-family:HelperFont;width:120px;height:40px}</style><p id=probe>Text</p>",
        );
        for family in ["HelperFont", "OtherFont"] {
            doc.stylesheet.font_faces.push(crate::css::FontFaceDecl {
                family: family.into(), ..Default::default()
            });
        }
        let mut engine = super::LayoutEngine::new();
        engine.viewport_h = 200.0;
        engine.layout(&mut doc, 320.0);
        let scans = engine.visible_font_scans;
        let family = engine.cached_font_families.as_ref().unwrap()
            .get("helperfont").unwrap().as_ptr();
        engine.prepare_geometry_fonts(&doc, false, false, false);
        engine.prepare_geometry_fonts(&doc, true, true, true);
        assert_eq!(engine.visible_font_scans, scans);
        assert_eq!(engine.cached_font_families.as_ref().unwrap()
            .get("helperfont").unwrap().as_ptr(), family);

        let id = doc.get_element_by_id("probe").unwrap();
        std::sync::Arc::make_mut(&mut doc.find_webcore_mut(id).unwrap().style)
            .font_family = "OtherFont".into();
        crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
        let mut reference = doc.clone();
        let generation = doc.layout_generation;
        let geometry = doc.root.layout.border_rect;
        let calls = engine.layout_call_count();
        engine.prepare_geometry_fonts(&doc, false, false, false);
        let mut reference_engine = super::LayoutEngine::new();
        reference_engine.viewport_h = 200.0;
        reference_engine.layout_after_full_cascade(&mut reference, 320.0);
        assert_eq!(engine.cached_font_families, reference_engine.cached_font_families);
        assert!(engine.cached_font_families.as_ref().unwrap().contains("otherfont"));
        assert_eq!(doc.layout_generation, generation);
        assert_eq!(doc.root.layout.border_rect, geometry);
        assert_eq!(engine.layout_call_count(), calls);
    }

    #[test]
    fn paint_only_hover_keeps_computed_font_family_demand() {
        let mut doc = crate::parse_html(
            "<style>#row{font-family:HoverFont;width:100px;height:40px}\
             #row:hover{opacity:.32}</style><div id=row>Message</div>",
        );
        doc.stylesheet.font_faces.push(crate::css::FontFaceDecl {
            family: "HoverFont".into(),
            ..Default::default()
        });
        let mut engine = super::LayoutEngine::new();
        engine.viewport_h = 200.0;
        engine.layout(&mut doc, 320.0);
        let family = engine.cached_font_families.as_ref().unwrap()
            .get("hoverfont").unwrap().as_ptr();
        doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, (10.0, 10.0), 0);
        engine.layout(&mut doc, 320.0);
        assert_eq!(engine.cached_font_families.as_ref().unwrap()
            .get("hoverfont").unwrap().as_ptr(), family);
        assert!(engine.cached_font_families.as_ref().unwrap().contains("hoverfont"));
        assert!(!doc.has_dirty_layout());
    }

    #[test]
    fn visible_font_priority_tracks_viewport_descriptors_and_unicode_without_excluding_faces() {
        let mut fonts = super::inline_layout::cache_test_font_system(false);
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        engine.viewport_h = 200.0;
        let mut doc = crate::parse_html(
            "<style>body{margin:0}p{margin:0;font-family:QueueFace;font-weight:400}#below{margin-top:2000px;font-family:BelowFace}</style><p>Visible Latin</p><p id=below>Later text</p>",
        );
        engine.layout(&mut doc, 320.0);
        let face = |family: &str, weight: &str, range: &str| crate::css::FontFaceDecl {
            family: family.into(),
            weight: Some(weight.into()),
            unicode_range: Some(range.into()),
            src: "url('not-requested.woff2')".into(),
            ..Default::default()
        };
        let normal = face("QueueFace", "400", "U+0000-00FF");
        let bold = face("QueueFace", "700", "U+0000-00FF");
        let cyrillic = face("QueueFace", "400", "U+0400-04FF");
        let below = face("BelowFace", "400", "U+0000-00FF");
        doc.stylesheet.font_faces = vec![
            bold.clone(),
            cyrillic.clone(),
            below.clone(),
            normal.clone(),
        ];
        let visible = super::visible_font_face_demand(&doc);
        assert!(visible.contains(&normal));
        assert!(!visible.contains(&bold));
        assert!(!visible.contains(&cyrillic));
        assert!(!visible.contains(&below));
        assert_eq!(
            doc.stylesheet.font_faces.len(),
            4,
            "priority must not remove background faces"
        );
        let below_id = doc.get_element_by_id("below").unwrap();
        doc.scroll_y = doc.get_box_by_id(below_id).unwrap().layout.border_rect.y;
        let visible = super::visible_font_face_demand(&doc);
        assert!(visible.contains(&below));
        assert!(!visible.contains(&normal));
    }

    fn drain_font_tasks(engine: &mut super::LayoutEngine) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while engine.has_pending_fonts() {
            engine.poll_pending_fonts_budgeted(32, std::time::Duration::ZERO);
            assert!(
                std::time::Instant::now() < deadline,
                "font preparation did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    fn fixture_data_url() -> String {
        format!(
            "data:font/woff2;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(include_bytes!(
                "../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2"
            )),
        )
    }

    fn cached_fixture_width(engine: &super::LayoutEngine, family: &str) -> f32 {
        engine.measure_text_cached_with_stretch(
            "WWii 123",
            20.0,
            crate::types::FontWeight::Normal,
            crate::types::FontStyle::Normal,
            family,
            100.0,
        )
    }

    #[test]
    fn outer_width_cache_switches_equal_count_font_databases() {
        let mut first = super::inline_layout::cache_test_font_system(true);
        let mut second = super::inline_layout::cache_test_font_system(false);
        let mut reference = super::inline_layout::cache_test_font_system(false);
        assert_eq!(first.db().len(), second.db().len());
        let mut cold = super::LayoutEngine::new();
        cold.font_system = Some(&mut reference);
        let expected = cached_fixture_width(&cold, "Rune Cache Fixture");
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut first);
        let other = cached_fixture_width(&engine, "Rune Cache Fixture");
        assert_ne!(other, expected, "fixtures must have different advances");
        engine.font_system = Some(&mut second);
        assert_eq!(
            cached_fixture_width(&engine, "Rune Cache Fixture"),
            expected
        );
        engine.font_system = Some(&mut first);
        assert_eq!(cached_fixture_width(&engine, "Rune Cache Fixture"), other);
    }

    #[test]
    fn outer_width_cache_tracks_same_count_generic_mapping_change() {
        let mut fonts = super::inline_layout::cache_test_font_system(true);
        let other = super::inline_layout::cache_test_font_system(false);
        let mut face = other.db().faces().next().unwrap().clone();
        face.id = fontdb::ID::dummy();
        face.families = vec![(
            "Rune Other Fixture".into(),
            fontdb::Language::English_UnitedStates,
        )];
        fonts.db_mut().push_face_info(face);
        fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        let _ = cached_fixture_width(&engine, "sans-serif");
        for width in engine.text_width_cache.borrow_mut().values_mut() {
            *width = -1.0;
        }
        let count = fonts.db().len();
        fonts.db_mut().set_sans_serif_family("Rune Other Fixture");
        assert_eq!(fonts.db().len(), count);
        let mut reference =
            cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), fonts.db().clone());
        let mut cold = super::LayoutEngine::new();
        cold.font_system = Some(&mut reference);
        let expected = cached_fixture_width(&cold, "sans-serif");
        assert_eq!(cached_fixture_width(&engine, "sans-serif"), expected);
    }

    #[test]
    fn outer_width_cache_rechecks_revision_after_in_place_replacement() {
        let mut fonts = super::inline_layout::cache_test_font_system(true);
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        let before = cached_fixture_width(&engine, "Rune Cache Fixture");
        let count = fonts.db().len();
        fonts = super::inline_layout::cache_test_font_system(false);
        assert_eq!(fonts.db().len(), count);
        super::inline_layout::clear_font_family_caches();
        let mut reference = super::inline_layout::cache_test_font_system(false);
        let mut cold = super::LayoutEngine::new();
        cold.font_system = Some(&mut reference);
        let expected = cached_fixture_width(&cold, "Rune Cache Fixture");
        assert_ne!(before, expected, "replacement must change advances");
        assert_eq!(
            cached_fixture_width(&engine, "Rune Cache Fixture"),
            expected
        );
    }

    #[test]
    fn font_face_auto_descriptors_override_native_selection_metadata() {
        let font = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let mut fonts = cosmic_text::FontSystem::new();
        let ids = super::load_font_bytes(&mut fonts, std::sync::Arc::new(font.to_vec()));
        assert!(!ids.is_empty());
        let mut native = fonts.db().face(ids[0]).unwrap().clone();
        native.id = fontdb::ID::dummy();
        native.weight = fontdb::Weight::BOLD;
        native.style = fontdb::Style::Italic;
        native.stretch = fontdb::Stretch::Expanded;
        let id = fonts.db_mut().push_face_info(native);
        for (family, descriptors) in [
            ("Omitted Descriptor Face", ""),
            (
                "Auto Descriptor Face",
                "font-weight:auto;font-style:auto;font-width:auto;",
            ),
        ] {
            let face = crate::css::font_face::parse_font_face_body(&format!(
                "font-family:'{family}';src:local(Example);{descriptors}"
            ))
            .unwrap();
            super::register_css_font_face_alias(&mut fonts, &face, &[id]);
            let alias = fonts
                .db()
                .faces()
                .find(|info| info.families.iter().any(|(name, _)| name == family))
                .unwrap();
            assert_eq!(alias.weight, fontdb::Weight::NORMAL);
            assert_eq!(alias.style, fontdb::Style::Normal);
            assert_eq!(alias.stretch, fontdb::Stretch::Normal);
        }
    }

    #[test]
    fn local_font_face_registers_one_selected_face_not_the_whole_family() {
        let font = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let mut fonts = cosmic_text::FontSystem::new();
        let ids = super::load_font_bytes(&mut fonts, std::sync::Arc::new(font.to_vec()));
        assert!(!ids.is_empty());
        let original = fonts.db().face(ids[0]).unwrap().clone();
        for weight in [fontdb::Weight::NORMAL, fontdb::Weight::BOLD] {
            let mut info = original.clone();
            info.id = fontdb::ID::dummy();
            info.families = vec![(
                "Local Selection Family".into(),
                fontdb::Language::English_UnitedStates,
            )];
            info.weight = weight;
            info.post_script_name = if weight == fontdb::Weight::NORMAL {
                "LocalSelectionFamily-Regular".into()
            } else {
                "LocalSelectionFamily-Bold".into()
            };
            info.style = fontdb::Style::Normal;
            info.stretch = fontdb::Stretch::Normal;
            fonts.db_mut().push_face_info(info);
        }
        let face = crate::css::font_face::parse_font_face_body(
            "font-family:'Local Selection Alias';src:local('LocalSelectionFamily-Regular');",
        )
        .unwrap();
        assert!(super::load_local_font_face(
            &mut fonts,
            &face,
            "LocalSelectionFamily-Regular"
        ));
        let aliases: Vec<_> = fonts
            .db()
            .faces()
            .filter(|info| {
                info.families
                    .iter()
                    .any(|(name, _)| name == "Local Selection Alias")
            })
            .collect();
        assert_eq!(aliases.len(), 1);
        assert_eq!(aliases[0].weight, fontdb::Weight::NORMAL);
    }

    #[test]
    fn font_face_calculated_metrics_reach_the_font_metrics_pipeline() {
        let face = crate::css::font_face::parse_font_face_body("font-family:Metrics;src:local(Example);size-adjust:calc(80% + 30%);ascent-override:min(90%, 95%);descent-override:calc(10% + 10%);line-gap-override:calc(2% * 5);").unwrap();
        let metrics = super::font_face_metric_override(&face);
        assert_eq!(metrics.size_adjust, Some(1.1));
        assert_eq!(metrics.ascent, Some(0.9));
        assert_eq!(metrics.descent, Some(0.2));
        assert_eq!(metrics.line_gap, Some(0.1));
    }

    #[test]
    fn document_font_loading_skips_unused_families_after_cascade() {
        let font = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let encoded = base64::engine::general_purpose::STANDARD.encode(font);
        let html = format!(
            "<style>@font-face{{font-family:'Used Face';src:url(data:font/woff2;base64,{encoded})}}\
             @font-face{{font-family:'Unused Face';src:url(data:font/woff2;base64,{encoded})}}\
             p{{font-family:'Used Face',serif}}</style><p>Text</p>"
        );
        let mut doc = crate::html::parse_html(&html);
        let mut fonts = cosmic_text::FontSystem::new();
        let mut layout = super::LayoutEngine::new();
        layout.font_system = Some(&mut fonts);
        layout.layout(&mut doc, 400.0);

        drain_font_tasks(&mut layout);
        let family_is_registered = |name| {
            fonts
                .db()
                .query(&fontdb::Query {
                    families: &[fontdb::Family::Name(name)],
                    ..fontdb::Query::default()
                })
                .is_some()
        };
        assert!(family_is_registered("Used Face"));
        assert!(!family_is_registered("Unused Face"));
    }

    #[test]
    fn generated_text_activates_matching_unicode_range_font() {
        let font = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let encoded = base64::engine::general_purpose::STANDARD.encode(font);
        let html = format!(
            "<style>@font-face{{font-family:'Icon Face';src:url(data:font/woff2;base64,{encoded});\
             unicode-range:U+E000-EFFF}}\
             p::before{{content:'\\e001';font-family:'Icon Face'}}</style><p>Text</p>"
        );
        let mut doc = crate::html::parse_html(&html);
        let mut fonts = cosmic_text::FontSystem::new();
        let mut layout = super::LayoutEngine::new();
        layout.font_system = Some(&mut fonts);
        layout.layout(&mut doc, 400.0);

        drain_font_tasks(&mut layout);
        assert!(
            fonts
                .db()
                .query(&fontdb::Query {
                    families: &[fontdb::Family::Name("Icon Face")],
                    ..fontdb::Query::default()
                })
                .is_some()
        );
    }

    #[test]
    fn hidden_text_does_not_activate_unicode_range_font() {
        let font = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let encoded = base64::engine::general_purpose::STANDARD.encode(font);
        let html = format!(
            "<style>@font-face{{font-family:'Hidden Greek Face';\
             src:url(data:font/woff2;base64,{encoded});unicode-range:U+0370-03FF}}\
             p{{font-family:'Hidden Greek Face'}} .hidden{{display:none}}</style>\
             <p>Latin</p><p class=hidden>Ω</p>"
        );
        let mut doc = crate::html::parse_html(&html);
        let mut fonts = cosmic_text::FontSystem::new();
        let mut layout = super::LayoutEngine::new();
        layout.font_system = Some(&mut fonts);
        layout.layout(&mut doc, 400.0);

        assert!(
            fonts
                .db()
                .query(&fontdb::Query {
                    families: &[fontdb::Family::Name("Hidden Greek Face")],
                    ..fontdb::Query::default()
                })
                .is_none()
        );
    }

    #[test]
    fn changed_text_activates_unicode_range_font_without_recascade() {
        let font = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let encoded = base64::engine::general_purpose::STANDARD.encode(font);
        let html = format!(
            "<style>@font-face{{font-family:'Dynamic Greek Face';\
             src:url(data:font/woff2;base64,{encoded});unicode-range:U+0370-03FF}}\
             p{{font-family:'Dynamic Greek Face'}}</style><p id=t>Latin</p>"
        );
        let mut doc = crate::html::parse_html(&html);
        let mut fonts = cosmic_text::FontSystem::new();
        let mut layout = super::LayoutEngine::new();
        layout.font_system = Some(&mut fonts);
        let query = fontdb::Query {
            families: &[fontdb::Family::Name("Dynamic Greek Face")],
            ..fontdb::Query::default()
        };

        layout.layout(&mut doc, 400.0);
        assert!(fonts.db().query(&query).is_none());
        let id = doc.get_element_by_id("t").expect("paragraph");
        doc.set_text_content(id, "Ω");
        layout.layout(&mut doc, 400.0);
        drain_font_tasks(&mut layout);
        assert!(fonts.db().query(&query).is_some());
    }

    #[test]
    fn unrelated_text_does_not_activate_family_scoped_unicode_range() {
        let font = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let encoded = base64::engine::general_purpose::STANDARD.encode(font);
        let html = format!(
            "<style>@font-face{{font-family:'Scoped Greek Face';\
             src:url(data:font/woff2;base64,{encoded});unicode-range:U+0370-03FF}}\
             #latin{{font-family:'Scoped Greek Face'}}</style>\
             <ul><li id=latin>Latin</li></ul><p>Ω</p>"
        );
        let mut doc = crate::html::parse_html(&html);
        let mut fonts = cosmic_text::FontSystem::new();
        let mut layout = super::LayoutEngine::new();
        layout.font_system = Some(&mut fonts);
        let query = fontdb::Query {
            families: &[fontdb::Family::Name("Scoped Greek Face")],
            ..fontdb::Query::default()
        };

        layout.layout(&mut doc, 400.0);
        assert!(fonts.db().query(&query).is_none());
        let id = doc.get_element_by_id("latin").expect("paragraph");
        doc.set_text_content(id, "Ω");
        layout.layout(&mut doc, 400.0);
        drain_font_tasks(&mut layout);
        assert!(fonts.db().query(&query).is_some());
    }

    #[test]
    fn first_letter_family_is_not_filtered_by_owner_text() {
        let font = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let encoded = base64::engine::general_purpose::STANDARD.encode(font);
        let html = format!(
            "<style>@font-face{{font-family:'Shared First Letter Face';\
             src:url(data:font/woff2;base64,{encoded});unicode-range:U+0370-03FF}}\
             #latin{{font-family:'Shared First Letter Face'}}\
             #first::first-letter{{font-family:'Shared First Letter Face'}}</style>\
             <p id=latin>Latin</p><p id=first>Ωmega</p>"
        );
        let mut doc = crate::html::parse_html(&html);
        let mut fonts = cosmic_text::FontSystem::new();
        let mut layout = super::LayoutEngine::new();
        layout.font_system = Some(&mut fonts);
        layout.layout(&mut doc, 400.0);
        drain_font_tasks(&mut layout);
        assert!(
            fonts
                .db()
                .query(&fontdb::Query {
                    families: &[fontdb::Family::Name("Shared First Letter Face")],
                    ..fontdb::Query::default()
                })
                .is_some()
        );
    }

    fn uncompressed_eot(font: &[u8]) -> Vec<u8> {
        let mut eot = vec![0; 82];
        eot[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        eot[34..36].copy_from_slice(&0x504cu16.to_le_bytes());
        for index in 0..4 {
            eot.extend_from_slice(&0u16.to_le_bytes());
            if index < 3 {
                eot.extend_from_slice(&0u16.to_le_bytes());
            }
        }
        let total_size = (eot.len() + font.len()) as u32;
        eot[..4].copy_from_slice(&total_size.to_le_bytes());
        eot[4..8].copy_from_slice(&(font.len() as u32).to_le_bytes());
        eot.extend_from_slice(font);
        eot
    }

    #[test]
    fn eot_source_is_advertised_as_supported() {
        let sources = crate::css::font_face::parse_font_face_sources(
            "url(legacy.eot) format('embedded-opentype'), url(modern.woff2) format('woff2')",
        );
        assert!(super::font_source_formats_supported(&sources[0]));
        assert!(super::font_source_formats_supported(&sources[1]));
    }

    #[test]
    fn remote_font_body_decodes_mtx_as_chunks_arrive() {
        let mut payload = vec![3, 0, 0, 0, 0, 0, 14, 0, 0, 18];
        payload.extend_from_slice(&[0; 12]);
        let mut eot = uncompressed_eot(&payload);
        eot[12..16].copy_from_slice(&4u32.to_le_bytes());
        for chunk_size in [1, 3, 7, 16384] {
            let mut body = super::RemoteFontBody::default();
            for chunk in eot.chunks(chunk_size) {
                body.push(chunk).unwrap();
            }
            let (raw, blocks) = body.finish().unwrap();
            assert_eq!(raw, eot);
            assert_eq!(blocks.unwrap(), [Vec::<u8>::new(), Vec::new(), Vec::new()]);
        }
    }

    #[test]
    fn streamed_remote_eot_matches_full_decode() {
        let eot = crate::fonts::compressed_eot_fixture();
        let mut body = super::RemoteFontBody::default();
        for chunk in eot.chunks(4093) {
            body.push(chunk).unwrap();
        }
        let (raw, blocks) = body.finish().unwrap();
        assert_eq!(raw, eot);
        let blocks = blocks.expect("compressed EOT blocks decoded during fetch");
        let header = crate::fonts::eot::parse_prefix(&raw).unwrap().unwrap();
        for (index, block) in blocks.iter().enumerate() {
            assert_eq!(
                block,
                &header.decode_mtx_stream(&raw, index).unwrap().unwrap()
            );
        }
        let page_url = "https://example.com/";
        let streamed =
            crate::fonts::eot::decode_for_page_with_mtx_blocks(&raw, page_url, Some(blocks));
        let full = crate::fonts::eot::decode_for_page(&raw, page_url);
        assert_eq!(streamed, full);
    }

    #[test]
    fn accepts_font_signatures_and_rejects_http_error_pages() {
        for signature in [b"wOF2", b"wOFF", b"OTTO", b"ttcf", b"\0\x01\0\0"] {
            assert!(is_font_data(signature));
        }
        assert!(!is_font_data(b"<html><body>404 Not Found</body></html>"));
        assert!(!is_font_data(b""));
    }

    #[test]
    fn eot_font_registration_checks_rights_before_adding_a_face() {
        let woff = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let sfnt = crate::woff::decode(woff).unwrap();
        let eot = uncompressed_eot(&sfnt);
        assert!(is_font_data(&eot));
        let mut malformed = eot.clone();
        malformed[..4].copy_from_slice(&0u32.to_le_bytes());
        assert!(
            super::decode_font_bytes_for_page(
                std::sync::Arc::new(malformed),
                "https://example.com/page"
            )
            .is_none()
        );
        let mut fs = cosmic_text::FontSystem::new();
        let face = crate::css::FontFaceDecl {
            family: "EOT Test Face".into(),
            ..Default::default()
        };
        assert!(super::load_font_face_bytes_for_page(
            &mut fs,
            &face,
            std::sync::Arc::new(eot.clone()),
            "https://example.com/page",
        ));
        assert!(
            fs.db()
                .query(&fontdb::Query {
                    families: &[fontdb::Family::Name("EOT Test Face")],
                    ..fontdb::Query::default()
                })
                .is_some()
        );
        let mut restricted = eot;
        restricted[32..34].copy_from_slice(&0x0002u16.to_le_bytes());
        assert!(!super::load_font_face_bytes_for_page(
            &mut fs,
            &face,
            std::sync::Arc::new(restricted),
            "https://example.com/page",
        ));
    }

    #[test]
    fn cached_eot_reuses_sfnt_without_bypassing_embedding_rights() {
        let woff = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let sfnt = crate::woff::decode(woff).unwrap();
        let eot = std::sync::Arc::new(uncompressed_eot(&sfnt));
        let first = super::decode_font_bytes_for_page(eot.clone(), "https://example.test/a")
            .expect("first EOT decode");
        let second = super::decode_font_bytes_for_page(eot.clone(), "https://example.test/b")
            .expect("cached EOT decode");
        assert!(std::sync::Arc::ptr_eq(&first, &second));

        let mut restricted = (*eot).clone();
        restricted[32..34].copy_from_slice(&0x0004u16.to_le_bytes());
        assert!(
            super::decode_font_bytes_for_page(
                std::sync::Arc::new(restricted),
                "https://example.test/a",
            )
            .is_none()
        );

        let mut rooted = uncompressed_eot(&sfnt);
        let v1_header = crate::fonts::eot::parse_prefix(&rooted).unwrap().unwrap();
        rooted[8..12].copy_from_slice(&0x0002_0001u32.to_le_bytes());
        rooted.splice(v1_header.font_data.start..v1_header.font_data.start, [0; 4]);
        let total_size = rooted.len() as u32;
        rooted[..4].copy_from_slice(&total_size.to_le_bytes());
        let header = crate::fonts::eot::parse_prefix(&rooted).unwrap().unwrap();
        let root: Vec<u8> = "https://example.test/allowed/"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let start = header.root_string.start;
        rooted[start - 2..start].copy_from_slice(&(root.len() as u16).to_le_bytes());
        rooted.splice(start..start, root);
        let total_size = rooted.len() as u32;
        rooted[..4].copy_from_slice(&total_size.to_le_bytes());
        let rooted = std::sync::Arc::new(rooted);
        let allowed =
            super::decode_font_bytes_for_page(rooted.clone(), "https://example.test/allowed/page")
                .expect("authorized page should decode the EOT");
        assert_eq!(&*allowed, &sfnt);
        assert!(
            super::decode_font_bytes_for_page(rooted, "https://example.test/blocked/page")
                .is_none(),
            "a cached SFNT must not bypass the EOT RootString",
        );
    }

    #[test]
    fn rejected_font_sources_try_the_next_authored_candidate() {
        let woff = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let encoded = base64::engine::general_purpose::STANDARD.encode(woff);
        let mut fs = cosmic_text::FontSystem::new();
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fs);
        let remote_url = "https://example.test/failed.eot".to_string();
        engine.scheduled_font_faces.insert(remote_url.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(super::PendingFontResult {
            faces: Vec::new(),
            url: remote_url.clone(),
            bytes: None,
            prepared_faces: None,
            requested_at: std::time::Instant::now(),
            completed_at: std::time::Instant::now(),
        })
        .unwrap();
        drop(tx);
        engine.pending_fonts.push(rx);
        assert!(!engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO));
        assert!(engine.failed_font_sources.contains(&remote_url));
        assert!(!engine.scheduled_font_faces.contains(&remote_url));
        assert!(!engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO));
        assert!(
            !engine.has_pending_fonts(),
            "completed synthetic worker must disconnect"
        );

        let face = crate::css::FontFaceDecl {
            family: "Fallback Face".into(),
            sources: vec![
                crate::css::FontFaceSource {
                    kind: crate::css::FontFaceSourceKind::Url(remote_url),
                    formats: Vec::new(),
                    techs: Vec::new(),
                },
                crate::css::FontFaceSource {
                    kind: crate::css::FontFaceSourceKind::Url(
                        "data:font/woff2;base64,bm90Zm9udA==".into(),
                    ),
                    formats: Vec::new(),
                    techs: Vec::new(),
                },
                crate::css::FontFaceSource {
                    kind: crate::css::FontFaceSourceKind::Url(format!(
                        "data:font/woff2;base64,{encoded}"
                    )),
                    formats: Vec::new(),
                    techs: Vec::new(),
                },
            ],
            ..Default::default()
        };
        engine.load_font_faces(&[face], "https://example.test/page", "");
        drain_font_tasks(&mut engine);
        assert!(
            fs.db()
                .query(&fontdb::Query {
                    families: &[fontdb::Family::Name("Fallback Face")],
                    ..fontdb::Query::default()
                })
                .is_some()
        );
    }

    #[test]
    fn data_font_preparation_is_async_and_pending_aliases_are_deduplicated() {
        let mut fonts = super::inline_layout::cache_test_font_system(false);
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        let before = fonts.db().len();
        let source = fixture_data_url();
        let face = |family: &str| crate::css::FontFaceDecl {
            family: family.into(),
            src: format!("url('{source}')"),
            ..Default::default()
        };
        let first = face("Async Data One");
        engine.load_font_faces(std::slice::from_ref(&first), "https://example.test/", "");
        engine.load_font_faces(
            &[first, face("Async Data Two")],
            "https://example.test/",
            "",
        );
        assert_eq!(fonts.db().len(), before, "workers must not install faces");
        assert_eq!(engine.pending_fonts.len(), 1);
        assert_eq!(engine.pending_font_bindings[&source].len(), 2);
        drain_font_tasks(&mut engine);
        assert_eq!(fonts.db().len(), before + 3);
        for family in ["Async Data One", "Async Data Two"] {
            assert!(
                fonts
                    .db()
                    .query(&fontdb::Query {
                        families: &[fontdb::Family::Name(family)],
                        ..Default::default()
                    })
                    .is_some()
            );
        }
    }

    #[test]
    fn prepared_font_faces_install_without_ui_sfnt_reparse() {
        let mut fonts = super::inline_layout::cache_test_font_system(false);
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        let before = fonts.db().len();
        let face = crate::css::FontFaceDecl {
            family: "Prepared Metadata Face".into(),
            src: format!("url('{}')", fixture_data_url()),
            ..Default::default()
        };
        engine.load_font_faces(&[face], "https://example.test/", "");
        let mut result = engine.pending_fonts[0]
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert_eq!(result.prepared_faces.as_ref().unwrap().len(), 1);
        // Only the immutable source held by FaceInfo should be used for install.
        result.bytes = Some(std::sync::Arc::new(b"notfont".to_vec()));
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(result).unwrap();
        drop(tx);
        engine.pending_fonts.clear();
        engine.pending_fonts.push(rx);
        drain_font_tasks(&mut engine);
        assert_eq!(fonts.db().len(), before + 2);
        assert!(
            fonts
                .db()
                .query(&fontdb::Query {
                    families: &[fontdb::Family::Name("Prepared Metadata Face")],
                    ..Default::default()
                })
                .is_some()
        );
    }

    #[test]
    fn local_file_font_bytes_are_prepared_async() {
        let mut fonts = super::inline_layout::cache_test_font_system(true);
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        let before = fonts.db().len();
        let file = format!(
            "file://{}/src/tests/fixtures/fonts/roboto-v20-latin-regular.eot",
            env!("CARGO_MANIFEST_DIR"),
        );
        let face = crate::css::FontFaceDecl {
            family: "Async File Face".into(),
            sources: vec![crate::css::FontFaceSource {
                kind: crate::css::FontFaceSourceKind::Url(file),
                formats: Vec::new(),
                techs: Vec::new(),
            }],
            ..Default::default()
        };
        engine.load_font_faces(&[face], "https://example.test/", "");
        assert_eq!(fonts.db().len(), before);
        assert!(engine.has_pending_fonts());
        drain_font_tasks(&mut engine);
        assert!(
            fonts
                .db()
                .query(&fontdb::Query {
                    families: &[fontdb::Family::Name("Async File Face")],
                    ..Default::default()
                })
                .is_some()
        );
    }

    #[test]
    fn file_font_preparation_uses_structured_url_paths() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/tests/fixtures/fonts/roboto-v20-latin-regular.eot");
        let mut url = reqwest::Url::from_file_path(&path).unwrap();
        url.set_query(Some("version=1"));
        url.set_fragment(Some("face"));
        let encoded = url.as_str().replace("roboto", "%72oboto");
        assert!(super::prepare_font_source_bytes(&encoded, None, "").is_some());
        assert!(super::prepare_font_source_bytes(path.to_str().unwrap(), None, "").is_some());
        assert!(
            super::prepare_font_source_bytes("file://remote.invalid/font.eot", None, "").is_none()
        );
        assert!(super::prepare_font_source_bytes("file://[invalid/font.eot", None, "").is_none());
    }

    #[test]
    fn async_http_font_failure_advances_sources_without_recascade() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/bad.woff2", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(std::time::Instant::now() < deadline, "no font request");
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    Err(error) => panic!("font accept: {error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut request = [0; 2048];
            stream.read(&mut request).unwrap();
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nnotfont",
                )
                .unwrap();
        });
        let mut fonts = super::inline_layout::cache_test_font_system(false);
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        let mut doc = crate::html::parse_html("<p>Fallback</p>");
        engine.layout(&mut doc, 400.0);
        let face = crate::css::FontFaceDecl {
            family: "Async Source Fallback".into(),
            src: format!("url('{url}'),url('{}')", fixture_data_url()),
            ..Default::default()
        };
        engine.load_font_faces(&[face], "https://example.test/", "");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while engine.has_pending_fonts() {
            if engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO) {
                engine.layout_no_cascade(&mut doc, 400.0);
            }
            assert!(!doc.style_dirty);
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        server.join().unwrap();
        assert!(engine.failed_font_sources.contains(&url));
        assert!(
            fonts
                .db()
                .query(&fontdb::Query {
                    families: &[fontdb::Family::Name("Async Source Fallback")],
                    ..Default::default()
                })
                .is_some()
        );
    }

    #[test]
    fn async_source_retry_keeps_original_font_display_clock() {
        let mut fonts = super::inline_layout::cache_test_font_system(false);
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        let face = crate::css::FontFaceDecl {
            family: "Late Async Optional".into(),
            src: format!(
                "url(data:font/woff2;base64,bm90Zm9udA==),url('{}')",
                fixture_data_url()
            ),
            display: Some("optional".into()),
            ..Default::default()
        };
        engine.load_font_faces(std::slice::from_ref(&face), "https://example.test/", "");
        let requested = std::time::Instant::now() - std::time::Duration::from_secs(1);
        engine.font_request_started.insert(face.clone(), requested);
        drain_font_tasks(&mut engine);
        assert_eq!(engine.font_request_started[&face], requested);
        assert!(
            fonts
                .db()
                .query(&fontdb::Query {
                    families: &[fontdb::Family::Name("Late Async Optional")],
                    ..Default::default()
                })
                .is_none()
        );
    }

    #[test]
    fn font_install_failure_advances_to_async_successor() {
        let mut fonts = super::inline_layout::cache_test_font_system(false);
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        let rejected = "https://example.test/rejected-install";
        let face = crate::css::FontFaceDecl {
            family: "Install Retry Face".into(),
            src: format!("url('{rejected}'),url('{}')", fixture_data_url()),
            ..Default::default()
        };
        engine
            .font_request_pages
            .insert(rejected.into(), "https://example.test/".into());
        let (tx, rx) = std::sync::mpsc::channel();
        let now = std::time::Instant::now();
        tx.send(super::PendingFontResult {
            faces: vec![face],
            url: rejected.into(),
            bytes: Some(std::sync::Arc::new(b"notfont".to_vec())),
            prepared_faces: None,
            requested_at: now,
            completed_at: now,
        })
        .unwrap();
        drop(tx);
        engine.pending_fonts.push(rx);
        assert!(!engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO));
        assert!(
            engine.has_pending_fonts(),
            "polling must schedule the successor"
        );
        drain_font_tasks(&mut engine);
        assert!(
            fonts
                .db()
                .query(&fontdb::Query {
                    families: &[fontdb::Family::Name("Install Retry Face")],
                    ..Default::default()
                })
                .is_some()
        );
    }

    #[test]
    fn async_eot_preparation_preserves_captured_page_restrictions() {
        let sfnt = crate::woff::decode(include_bytes!(
            "../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2"
        ))
        .unwrap();
        let mut bytes = uncompressed_eot(&sfnt);
        let header = crate::fonts::eot::parse_prefix(&bytes).unwrap().unwrap();
        bytes[8..12].copy_from_slice(&0x0002_0001u32.to_le_bytes());
        bytes.splice(header.font_data.start..header.font_data.start, [0; 4]);
        let length = bytes.len() as u32;
        bytes[..4].copy_from_slice(&length.to_le_bytes());
        let header = crate::fonts::eot::parse_prefix(&bytes).unwrap().unwrap();
        let root: Vec<u8> = "https://example.test/allowed/"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let start = header.root_string.start;
        bytes[start - 2..start].copy_from_slice(&(root.len() as u16).to_le_bytes());
        bytes.splice(start..start, root);
        let length = bytes.len() as u32;
        bytes[..4].copy_from_slice(&length.to_le_bytes());
        let source = format!(
            "data:application/vnd.ms-fontobject;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        );
        for (page, allowed) in [
            ("https://example.test/allowed/page", true),
            ("https://example.test/blocked/page", false),
        ] {
            let mut fonts = super::inline_layout::cache_test_font_system(false);
            let mut engine = super::LayoutEngine::new();
            engine.font_system = Some(&mut fonts);
            let face = crate::css::FontFaceDecl {
                family: "Async Restricted EOT".into(),
                src: format!("url('{source}')"),
                ..Default::default()
            };
            engine.load_font_faces(&[face], page, "");
            drain_font_tasks(&mut engine);
            let installed = fonts
                .db()
                .query(&fontdb::Query {
                    families: &[fontdb::Family::Name("Async Restricted EOT")],
                    ..Default::default()
                })
                .is_some();
            assert_eq!(installed, allowed, "page {page}");
        }
    }

    #[test]
    fn new_document_font_reset_discards_ready_results_and_request_state() {
        let mut fonts = super::inline_layout::cache_test_font_system(false);
        let before = fonts.db().len();
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        engine.queue_ready_font_for_test(
            crate::css::FontFaceDecl {
                family: "Stale Document Face".into(),
                ..Default::default()
            },
            include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2").to_vec(),
        );
        engine.scheduled_font_faces.insert("old-source".into());
        engine.failed_font_sources.insert("old-failure".into());
        let old_counter = engine.fonts_in_flight.clone();
        old_counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        engine.reset_document_font_requests();
        old_counter.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            engine
                .fonts_in_flight
                .load(std::sync::atomic::Ordering::SeqCst),
            0
        );
        assert!(!engine.has_pending_fonts());
        assert!(engine.scheduled_font_faces.is_empty());
        assert!(engine.failed_font_sources.is_empty());
        assert!(!engine.poll_pending_fonts());
        assert_eq!(fonts.db().len(), before);
    }

    #[test]
    fn font_display_late_faces_keep_fallback_without_relayout() {
        let bytes = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        for (display, age) in [
            ("fallback", std::time::Duration::from_secs(4)),
            ("optional", std::time::Duration::from_millis(200)),
        ] {
            let mut fs = cosmic_text::FontSystem::new();
            let mut engine = super::LayoutEngine::new();
            engine.font_system = Some(&mut fs);
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(super::PendingFontResult {
                faces: vec![crate::css::FontFaceDecl {
                    family: format!("Late {display}"),
                    display: Some(display.into()),
                    ..Default::default()
                }],
                url: format!("https://example.test/{display}.woff2"),
                bytes: Some(std::sync::Arc::new(bytes.to_vec())),
                requested_at: std::time::Instant::now() - age,
                prepared_faces: None,
                completed_at: std::time::Instant::now(),
            })
            .unwrap();
            engine.pending_fonts.push(rx);
            assert!(!engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO));
            assert!(
                fs.db()
                    .query(&fontdb::Query {
                        families: &[fontdb::Family::Name(&format!("Late {display}"))],
                        ..fontdb::Query::default()
                    })
                    .is_none()
            );
        }
    }

    #[test]
    fn font_display_on_time_faces_register_and_relayout() {
        let bytes = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        for display in ["fallback", "optional", "swap", "block"] {
            let mut fs = cosmic_text::FontSystem::new();
            let mut engine = super::LayoutEngine::new();
            engine.font_system = Some(&mut fs);
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(super::PendingFontResult {
                faces: vec![crate::css::FontFaceDecl {
                    family: format!("Ready {display}"),
                    display: Some(display.into()),
                    ..Default::default()
                }],
                url: format!("https://example.test/{display}.woff2"),
                bytes: Some(std::sync::Arc::new(bytes.to_vec())),
                requested_at: std::time::Instant::now(),
                prepared_faces: None,
                completed_at: std::time::Instant::now(),
            })
            .unwrap();
            engine.pending_fonts.push(rx);
            assert!(engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO));
            assert!(
                fs.db()
                    .query(&fontdb::Query {
                        families: &[fontdb::Family::Name(&format!("Ready {display}"))],
                        ..fontdb::Query::default()
                    })
                    .is_some()
            );
        }
    }

    #[test]
    fn font_display_uses_completion_time_despite_delayed_poll() {
        let bytes = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let mut fs = cosmic_text::FontSystem::new();
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fs);
        let (tx, rx) = std::sync::mpsc::channel();
        let completed_at = std::time::Instant::now() - std::time::Duration::from_secs(4);
        tx.send(super::PendingFontResult {
            faces: vec![crate::css::FontFaceDecl {
                family: "On Time Optional".into(),
                display: Some("optional".into()),
                ..Default::default()
            }],
            url: "https://example.test/shared.woff2".into(),
            bytes: Some(std::sync::Arc::new(bytes.to_vec())),
            requested_at: completed_at - std::time::Duration::from_millis(50),
            prepared_faces: None,
            completed_at,
        })
        .unwrap();
        engine.pending_fonts.push(rx);
        assert!(engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO));
        assert!(
            fs.db()
                .query(&fontdb::Query {
                    families: &[fontdb::Family::Name("On Time Optional")],
                    ..fontdb::Query::default()
                })
                .is_some()
        );
    }

    #[test]
    fn font_display_filters_shared_source_faces_independently() {
        let bytes = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let mut fs = cosmic_text::FontSystem::new();
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fs);
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(super::PendingFontResult {
            faces: ["Expired Optional", "Swap Face"]
                .into_iter()
                .zip(["optional", "swap"])
                .map(|(family, display)| crate::css::FontFaceDecl {
                    family: family.into(),
                    display: Some(display.into()),
                    ..Default::default()
                })
                .collect(),
            url: "https://example.test/shared.woff2".into(),
            bytes: Some(std::sync::Arc::new(bytes.to_vec())),
            requested_at: std::time::Instant::now() - std::time::Duration::from_millis(200),
            prepared_faces: None,
            completed_at: std::time::Instant::now(),
        })
        .unwrap();
        engine.pending_fonts.push(rx);
        assert!(engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO));
        for (family, expected) in [("Expired Optional", false), ("Swap Face", true)] {
            assert_eq!(
                fs.db()
                    .query(&fontdb::Query {
                        families: &[fontdb::Family::Name(family)],
                        ..fontdb::Query::default()
                    })
                    .is_some(),
                expected,
                "{family}"
            );
        }
    }

    #[test]
    fn decoded_but_invalid_font_source_retries_next_candidate() {
        let mut fs = cosmic_text::FontSystem::new();
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fs);
        let url = "https://example.test/invalid.woff2".to_string();
        engine.scheduled_font_faces.insert(url.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(super::PendingFontResult {
            faces: vec![crate::css::FontFaceDecl {
                family: "Invalid Face".into(),
                ..Default::default()
            }],
            url: url.clone(),
            bytes: Some(std::sync::Arc::new(b"not a font".to_vec())),
            prepared_faces: None,
            requested_at: std::time::Instant::now(),
            completed_at: std::time::Instant::now(),
        })
        .unwrap();
        engine.pending_fonts.push(rx);
        assert!(!engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO));
        assert!(engine.failed_font_sources.contains(&url));
        assert!(!engine.scheduled_font_faces.contains(&url));
    }

    #[test]
    fn eot_source_is_selected_or_falls_back_according_to_rights() {
        let woff = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let sfnt = crate::woff::decode(woff).unwrap();
        let fallback = format!(
            "data:font/woff2;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(woff)
        );
        let eot_url = |rights: u16| {
            let mut eot = uncompressed_eot(&sfnt);
            eot[32..34].copy_from_slice(&rights.to_le_bytes());
            format!(
                "data:application/vnd.ms-fontobject;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(eot)
            )
        };
        for (rights, eot_selected) in [(0, true), (0x0004, false)] {
            let mut fs = cosmic_text::FontSystem::new();
            let mut engine = super::LayoutEngine::new();
            engine.font_system = Some(&mut fs);
            let eot = eot_url(rights);
            let face = crate::css::FontFaceDecl {
                family: "EOT Source Face".into(),
                sources: vec![
                    crate::css::FontFaceSource {
                        kind: crate::css::FontFaceSourceKind::Url(eot.clone()),
                        formats: vec!["embedded-opentype".into()],
                        techs: Vec::new(),
                    },
                    crate::css::FontFaceSource {
                        kind: crate::css::FontFaceSourceKind::Url(fallback.clone()),
                        formats: vec!["woff2".into()],
                        techs: Vec::new(),
                    },
                ],
                ..Default::default()
            };
            engine.load_font_faces(&[face], "https://example.test/page", "");
            drain_font_tasks(&mut engine);
            assert_eq!(engine.scheduled_font_faces.contains(&eot), eot_selected);
            assert_eq!(
                engine.scheduled_font_faces.contains(&fallback),
                !eot_selected
            );
            assert!(
                fs.db()
                    .query(&fontdb::Query {
                        families: &[fontdb::Family::Name("EOT Source Face")],
                        ..fontdb::Query::default()
                    })
                    .is_some()
            );
        }
    }

    #[test]
    fn shared_font_bytes_register_each_css_family_once() {
        let bytes = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let mut fs = cosmic_text::FontSystem::new();
        let before = fs.db().len();
        let faces = [
            crate::css::FontFaceDecl {
                family: "Shared Face One".into(),
                ..Default::default()
            },
            crate::css::FontFaceDecl {
                family: "Shared Face Two".into(),
                ..Default::default()
            },
        ];
        assert!(super::load_font_faces_bytes(
            &mut fs,
            &faces,
            std::sync::Arc::new(bytes.to_vec())
        ));
        assert_eq!(fs.db().len(), before + 3);
        for face in &faces {
            assert!(
                fs.db()
                    .query(&fontdb::Query {
                        families: &[fontdb::Family::Name(&face.family)],
                        ..fontdb::Query::default()
                    })
                    .is_some()
            );
        }
    }

    #[test]
    fn later_stylesheet_alias_reuses_loaded_remote_font() {
        let url = "https://example.test/streamed-font-alias-test.woff2";
        let bytes = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        super::REMOTE_FONT_BYTES_CACHE
            .lock()
            .unwrap()
            .insert(url.into(), std::sync::Arc::new(bytes.to_vec()));

        let mut fs = cosmic_text::FontSystem::new();
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fs);
        let face = |family: &str| crate::css::FontFaceDecl {
            family: family.into(),
            src: format!("url('{url}')"),
            ..Default::default()
        };
        let first = face("First CSS Family");
        engine.load_font_faces(
            std::slice::from_ref(&first),
            "https://example.test/page",
            "",
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO) {
            assert!(
                std::time::Instant::now() < deadline,
                "font task did not complete"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let after_first = fs.db().len();

        let faces = [first, face("Later CSS Family")];
        engine.load_font_faces(&faces, "https://example.test/page", "");
        assert!(
            fs.db()
                .query(&fontdb::Query {
                    families: &[fontdb::Family::Name("Later CSS Family")],
                    ..fontdb::Query::default()
                })
                .is_some()
        );
        assert_eq!(fs.db().len(), after_first + 1);
        engine.load_font_faces(&faces, "https://example.test/page", "");
        assert_eq!(fs.db().len(), after_first + 1);
        super::REMOTE_FONT_BYTES_CACHE.lock().unwrap().remove(url);
    }

    #[test]
    fn font_poll_retains_empty_connected_receiver_with_zero_worker_count() {
        let mut fs = super::inline_layout::cache_test_font_system(false);
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fs);
        let (tx, rx) = std::sync::mpsc::channel();
        engine.pending_fonts.push(rx);
        assert_eq!(
            engine
                .fonts_in_flight
                .load(std::sync::atomic::Ordering::SeqCst),
            0
        );
        assert!(!engine.poll_pending_fonts());
        assert!(engine.has_pending_fonts());
        assert_eq!(engine.pending_fonts.len(), 1);
        let now = std::time::Instant::now();
        tx.send(super::PendingFontResult {
            faces: vec![crate::css::FontFaceDecl {
                family: "Arrived After Empty Poll".into(),
                ..Default::default()
            }],
            url: "https://example.test/after-empty.woff2".into(),
            bytes: Some(std::sync::Arc::new(
                include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2").to_vec(),
            )),
            prepared_faces: None,
            requested_at: now,
            completed_at: now,
        })
        .unwrap();
        assert!(engine.poll_pending_fonts());
        assert!(
            fs.db()
                .query(&fontdb::Query {
                    families: &[fontdb::Family::Name("Arrived After Empty Poll")],
                    ..Default::default()
                })
                .is_some()
        );
        assert!(
            engine.has_pending_fonts(),
            "live sender must remain authoritative"
        );
        drop(tx);
        assert!(!engine.poll_pending_fonts());
        assert!(!engine.has_pending_fonts());
    }

    #[test]
    fn budgeted_font_poll_removes_only_drained_disconnected_receivers() {
        let mut fs = super::inline_layout::cache_test_font_system(false);
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fs);
        let (closed_tx, closed_rx) = std::sync::mpsc::channel();
        drop(closed_tx);
        let (live_tx, live_rx) = std::sync::mpsc::channel();
        engine.pending_fonts.extend([closed_rx, live_rx]);
        engine.queue_ready_font_for_test(
            crate::css::FontFaceDecl {
                family: "Budget First Batch".into(),
                ..Default::default()
            },
            include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2").to_vec(),
        );
        engine.queue_ready_font_for_test(
            crate::css::FontFaceDecl {
                family: "Budget Second Batch".into(),
                ..Default::default()
            },
            include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2").to_vec(),
        );
        assert!(engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO));
        assert_eq!(engine.pending_fonts.len(), 3);
        assert!(engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO));
        assert_eq!(engine.pending_fonts.len(), 2);
        for family in ["Budget First Batch", "Budget Second Batch"] {
            assert!(
                fs.db()
                    .query(&fontdb::Query {
                        families: &[fontdb::Family::Name(family)],
                        ..Default::default()
                    })
                    .is_some()
            );
        }
        assert!(!engine.poll_pending_fonts());
        assert_eq!(engine.pending_fonts.len(), 1);
        drop(live_tx);
        assert!(!engine.poll_pending_fonts());
        assert!(!engine.has_pending_fonts());
    }

    #[test]
    fn budgeted_font_poll_keeps_queued_results_after_workers_finish() {
        let bytes = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let mut fs = cosmic_text::FontSystem::new();
        let mut engine = super::LayoutEngine::new();
        engine.font_system = Some(&mut fs);
        let (tx, rx) = std::sync::mpsc::channel();
        for family in ["First Queued Face", "Second Queued Face"] {
            tx.send(super::PendingFontResult {
                faces: vec![crate::css::FontFaceDecl {
                    family: family.into(),
                    ..Default::default()
                }],
                url: format!("https://example.test/{family}.woff2"),
                bytes: Some(std::sync::Arc::new(bytes.to_vec())),
                prepared_faces: None,
                requested_at: std::time::Instant::now(),
                completed_at: std::time::Instant::now(),
            })
            .unwrap();
        }
        drop(tx);
        engine.pending_fonts.push(rx);

        assert!(engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO));
        assert!(engine.has_pending_fonts());
        assert!(engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO));
        assert!(
            engine.has_pending_fonts(),
            "budget stop must not infer channel closure"
        );
        for family in ["First Queued Face", "Second Queued Face"] {
            assert!(
                fs.db()
                    .query(&fontdb::Query {
                        families: &[fontdb::Family::Name(family)],
                        ..fontdb::Query::default()
                    })
                    .is_some()
            );
        }
        assert!(!engine.poll_pending_fonts_budgeted(1, std::time::Duration::ZERO));
        assert!(!engine.has_pending_fonts());
    }

    #[test]
    fn identical_woff_bytes_reuse_decoded_font_across_allocations() {
        let bytes = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        let first = super::decode_font_bytes(std::sync::Arc::new(bytes.to_vec())).expect("decode");
        let second =
            super::decode_font_bytes(std::sync::Arc::new(bytes.to_vec())).expect("cache hit");
        assert!(std::sync::Arc::ptr_eq(&first, &second));
    }

    #[test]
    #[ignore]
    fn benchmark_woff2_decode_and_fontdb_registration() {
        let bytes = include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2");
        const ITERATIONS: u32 = 30;
        let decoded = std::sync::Arc::new(crate::woff::decode(bytes).expect("decode"));

        let started = std::time::Instant::now();
        for _ in 0..ITERATIONS {
            std::hint::black_box(crate::woff::decode(std::hint::black_box(bytes)).expect("decode"));
        }
        let decode_ms = started.elapsed().as_secs_f64() * 1000.0 / f64::from(ITERATIONS);

        let started = std::time::Instant::now();
        for _ in 0..ITERATIONS {
            let mut db = fontdb::Database::new();
            std::hint::black_box(db.load_font_source(fontdb::Source::Binary(decoded.clone())));
        }
        let register_ms = started.elapsed().as_secs_f64() * 1000.0 / f64::from(ITERATIONS);

        super::decode_font_bytes(std::sync::Arc::new(bytes.to_vec())).expect("warm cache");
        let started = std::time::Instant::now();
        for _ in 0..ITERATIONS {
            let source = std::sync::Arc::new(bytes.to_vec());
            std::hint::black_box(super::decode_font_bytes(source).expect("cached decode"));
        }
        let cached_ms = started.elapsed().as_secs_f64() * 1000.0 / f64::from(ITERATIONS);
        eprintln!(
            "WOFF2 decode: {decode_ms:.2} ms; cached load: {cached_ms:.2} ms; fontdb registration: {register_ms:.2} ms"
        );
    }
}

fn cached_remote_font_bytes(
    url: &str,
    cache_dir: Option<&str>,
) -> Option<(std::sync::Arc<Vec<u8>>, Option<[Vec<u8>; 3]>)> {
    if let Some(bytes) = REMOTE_FONT_BYTES_CACHE
        .lock()
        .ok()
        .and_then(|cache| cache.get(url).cloned())
    {
        return Some((bytes, None));
    }

    let (state, owns_fetch) = {
        let mut in_flight = REMOTE_FONT_BYTES_IN_FLIGHT
            .lock()
            .expect("remote font in-flight cache poisoned");
        if let Some(state) = in_flight.get(url) {
            (state.clone(), false)
        } else {
            let state = std::sync::Arc::new(RemoteFontFetchState {
                result: std::sync::Mutex::new(None),
                done: std::sync::Condvar::new(),
            });
            in_flight.insert(url.to_string(), state.clone());
            (state, true)
        }
    };

    if !owns_fetch {
        let mut guard = state.result.lock().expect("remote font result poisoned");
        while guard.is_none() {
            guard = state.done.wait(guard).expect("remote font result poisoned");
        }
        return guard
            .as_ref()
            .and_then(|bytes| bytes.as_ref().cloned())
            .map(|bytes| (bytes, None));
    }

    let result = cache_dir
        .and_then(|dir| crate::loading::cached_fetch_bytes_arc(url, dir).ok())
        .filter(|bytes| is_font_data(bytes))
        .map(|bytes| (bytes, None))
        .or_else(|| {
            fetch_remote_font_bytes(url)
                .filter(|(bytes, _)| is_font_data(bytes))
                .map(|(bytes, blocks)| (std::sync::Arc::new(bytes), blocks))
        })
        .and_then(|(bytes, blocks)| {
            if is_eot_data(&bytes) {
                Some((bytes, blocks))
            } else {
                decode_font_bytes(bytes).map(|decoded| (decoded, None))
            }
        });
    if let Some((bytes, _)) = result.as_ref()
        && let Ok(mut cache) = REMOTE_FONT_BYTES_CACHE.lock()
    {
        let existing_bytes: usize = cache
            .iter()
            .filter(|(key, _)| key.as_str() != url)
            .map(|(_, bytes)| bytes.len())
            .sum();
        if cache.len() > 256
            || existing_bytes.saturating_add(bytes.len()) > REMOTE_FONT_BYTES_CACHE_MAX_BYTES
        {
            cache.clear();
        }
        cache.insert(url.to_string(), bytes.clone());
    }
    {
        let mut guard = state.result.lock().expect("remote font result poisoned");
        *guard = Some(result.as_ref().map(|(bytes, _)| bytes.clone()));
        state.done.notify_all();
    }
    if let Ok(mut in_flight) = REMOTE_FONT_BYTES_IN_FLIGHT.lock() {
        in_flight.remove(url);
    }
    result
}

#[derive(Default)]
struct RemoteFontBody {
    bytes: Vec<u8>,
    mtx: Option<(crate::fonts::eot::MtxStreamDecoder, usize, usize)>,
    mtx_failed: bool,
}

impl RemoteFontBody {
    fn push(&mut self, chunk: &[u8]) -> Option<()> {
        if self.bytes.len().checked_add(chunk.len())? > REMOTE_FONT_BYTES_CACHE_MAX_BYTES {
            return None;
        }
        self.bytes.extend_from_slice(chunk);
        if !self.mtx_failed && self.mtx.is_none() && has_eot_magic(&self.bytes) {
            match crate::fonts::eot::parse_prefix(&self.bytes) {
                Ok(Some(header)) => match header.mtx_header(&self.bytes) {
                    Ok(Some(mtx)) => {
                        let start = header.font_data.start + mtx.streams[0].start;
                        self.mtx = Some((
                            crate::fonts::eot::MtxStreamDecoder::new(&header, &mtx),
                            start,
                            header.font_data.end,
                        ));
                    }
                    Err(_) => self.mtx_failed = true,
                    Ok(None) => {}
                },
                Err(_) => self.mtx_failed = true,
                Ok(None) => {}
            }
        }
        if let Some((decoder, next, end)) = self.mtx.as_mut() {
            let available = self.bytes.len().min(*end);
            if available > *next {
                if decoder.push(*next, &self.bytes[*next..available]).is_ok() {
                    *next = available;
                } else {
                    self.mtx = None;
                    self.mtx_failed = true;
                }
            }
        }
        Some(())
    }

    fn finish(self) -> Option<(Vec<u8>, Option<[Vec<u8>; 3]>)> {
        if self.bytes.is_empty() {
            return None;
        }
        let blocks = self.mtx.and_then(|(decoder, _, _)| decoder.finish().ok());
        Some((self.bytes, blocks))
    }
}

fn fetch_remote_font_bytes(url: &str) -> Option<(Vec<u8>, Option<[Vec<u8>; 3]>)> {
    let fetch = |client: &reqwest::blocking::Client| {
        let mut response = client
            .get(url)
            .header(
                "Accept",
                "font/woff2,font/woff,application/font-woff,*/*;q=0.5",
            )
            .header("Sec-Fetch-Dest", "font")
            .header("Sec-Fetch-Mode", "cors")
            .send()
            .ok()
            .filter(|r| r.status().is_success())?;
        let mut body = RemoteFontBody::default();
        let mut buffer = [0u8; 16 * 1024];
        loop {
            let count = std::io::Read::read(&mut response, &mut buffer).ok()?;
            if count == 0 {
                break;
            }
            body.push(&buffer[..count])?;
        }
        body.finish()
    };
    fetch(&crate::http_client()).or_else(|| fetch(&crate::http_client_lenient()))
}

fn prepare_font_source_bytes(
    source: &str,
    cache_dir: Option<&str>,
    page_url: &str,
) -> Option<PreparedFontSource> {
    let bytes = if source.starts_with("http://") || source.starts_with("https://") {
        let (bytes, blocks) = cached_remote_font_bytes(source, cache_dir)?;
        decode_font_bytes_for_page_with_mtx_blocks(bytes, page_url, blocks)?
    } else {
        let raw = if let Some(data) = source.strip_prefix("data:") {
            let (_, encoded) = data.split_once(";base64,")?;
            decode_base64(encoded.trim()).ok()?
        } else if source.starts_with("file:") {
            let path = reqwest::Url::parse(source).ok()?.to_file_path().ok()?;
            std::fs::read(path).ok()?
        } else {
            std::fs::read(source).ok()?
        };
        decode_font_bytes_for_page(std::sync::Arc::new(raw), page_url)?
    };
    // Decoding raw SFNT input alone does not prove it contains a usable face.
    let mut validation = fontdb::Database::new();
    let ids = validation.load_font_source(fontdb::Source::Binary(bytes.clone()));
    if ids.is_empty() {
        return None;
    }
    Some(PreparedFontSource {
        bytes,
        faces: validation.faces().cloned().collect(),
    })
}

fn decode_font_bytes(data: std::sync::Arc<Vec<u8>>) -> Option<std::sync::Arc<Vec<u8>>> {
    if !data.as_slice().starts_with(&crate::woff::WOFF2_MAGIC)
        && !data.as_slice().starts_with(&crate::woff::WOFF1_MAGIC)
    {
        return Some(data);
    }

    if let Some(hit) = cached_decoded_font(&data) {
        return Some(hit);
    }
    let sfnt = std::sync::Arc::new(crate::woff::decode(data.as_slice())?);
    cache_decoded_font(data, sfnt.clone());
    Some(sfnt)
}

fn decoded_font_hash(data: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    data.hash(&mut hasher);
    hasher.finish()
}

fn cached_decoded_font(data: &std::sync::Arc<Vec<u8>>) -> Option<std::sync::Arc<Vec<u8>>> {
    let hash = decoded_font_hash(data);
    if let Ok(cache) = DECODED_FONT_CACHE.lock()
        && let Some(hit) = cache.entries.get(&hash).and_then(|bucket| {
            bucket
                .iter()
                .find(|entry| entry.source.as_slice() == data.as_slice())
        })
    {
        return Some(hit.sfnt.clone());
    }
    None
}

fn cache_decoded_font(data: std::sync::Arc<Vec<u8>>, sfnt: std::sync::Arc<Vec<u8>>) {
    let hash = decoded_font_hash(&data);
    let entry_bytes = data.len().saturating_add(sfnt.len());
    if entry_bytes <= DECODED_FONT_CACHE_MAX_BYTES
        && let Ok(mut cache) = DECODED_FONT_CACHE.lock()
    {
        if cache.bytes.saturating_add(entry_bytes) > DECODED_FONT_CACHE_MAX_BYTES {
            cache.entries.clear();
            cache.bytes = 0;
        }
        cache
            .entries
            .entry(hash)
            .or_default()
            .push(DecodedFontEntry { source: data, sfnt });
        cache.bytes += entry_bytes;
    }
}

fn decode_font_bytes_for_page(
    data: std::sync::Arc<Vec<u8>>,
    page_url: &str,
) -> Option<std::sync::Arc<Vec<u8>>> {
    decode_font_bytes_for_page_with_mtx_blocks(data, page_url, None)
}

fn decode_font_bytes_for_page_with_mtx_blocks(
    data: std::sync::Arc<Vec<u8>>,
    page_url: &str,
    blocks: Option<[Vec<u8>; 3]>,
) -> Option<std::sync::Arc<Vec<u8>>> {
    if has_eot_magic(&data) {
        if let Some(hit) = cached_decoded_font(&data) {
            return crate::fonts::eot::permits_page(&data, page_url).then_some(hit);
        }
        let sfnt = std::sync::Arc::new(crate::fonts::eot::decode_for_page_with_mtx_blocks(
            &data, page_url, blocks,
        )?);
        cache_decoded_font(data, sfnt.clone());
        return Some(sfnt);
    }
    decode_font_bytes(data)
}

/// Load raw or decoded font bytes into the font system.
fn load_font_bytes(
    fs: &mut cosmic_text::FontSystem,
    data: std::sync::Arc<Vec<u8>>,
) -> Vec<fontdb::ID> {
    let Some(font_data) = decode_font_bytes(data) else {
        return Vec::new();
    };
    fs.db_mut()
        .load_font_source(fontdb::Source::Binary(font_data))
        .into_iter()
        .collect()
}

fn css_font_family_name(raw: &str) -> Option<String> {
    let name = raw.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

fn parse_font_face_weight(raw: Option<&str>) -> Option<fontdb::Weight> {
    let first = raw
        .unwrap_or("auto")
        .split_whitespace()
        .next()?
        .trim()
        .to_ascii_lowercase();
    match first.as_str() {
        "auto" | "normal" => Some(fontdb::Weight::NORMAL),
        "bold" => Some(fontdb::Weight::BOLD),
        _ => first
            .parse::<f32>()
            .ok()
            .filter(|n| {
                (crate::css::font::MIN_FONT_WEIGHT..=crate::css::font::MAX_FONT_WEIGHT).contains(n)
            })
            .map(|number| fontdb::Weight(number.round() as u16)),
    }
}

fn parse_font_face_style(raw: Option<&str>) -> Option<fontdb::Style> {
    let first = raw
        .unwrap_or("auto")
        .split_whitespace()
        .next()?
        .trim()
        .to_ascii_lowercase();
    match first.as_str() {
        "auto" | "normal" => Some(fontdb::Style::Normal),
        "italic" | "left" | "right" => Some(fontdb::Style::Italic),
        "oblique" => Some(fontdb::Style::Oblique),
        _ => None,
    }
}

fn parse_font_face_stretch(raw: Option<&str>) -> Option<fontdb::Stretch> {
    let first = raw
        .unwrap_or("auto")
        .split_whitespace()
        .next()?
        .trim()
        .to_ascii_lowercase();
    if let Some(percent) = first.strip_suffix('%') {
        return percent
            .parse::<f32>()
            .ok()
            .map(crate::layout::inline_layout::stretch_from_percent);
    }
    match first.as_str() {
        "ultra-condensed" => Some(fontdb::Stretch::UltraCondensed),
        "extra-condensed" => Some(fontdb::Stretch::ExtraCondensed),
        "condensed" => Some(fontdb::Stretch::Condensed),
        "semi-condensed" => Some(fontdb::Stretch::SemiCondensed),
        "auto" | "normal" => Some(fontdb::Stretch::Normal),
        "semi-expanded" => Some(fontdb::Stretch::SemiExpanded),
        "expanded" => Some(fontdb::Stretch::Expanded),
        "extra-expanded" => Some(fontdb::Stretch::ExtraExpanded),
        "ultra-expanded" => Some(fontdb::Stretch::UltraExpanded),
        _ => None,
    }
}

fn parse_font_face_metric_percent(raw: Option<&str>) -> Option<f32> {
    let value = raw?.trim();
    if value.eq_ignore_ascii_case("normal") {
        return None;
    }
    let number = value.strip_suffix('%')?.trim().parse::<f32>().ok()?;
    if number.is_finite() && number >= 0.0 {
        Some(number / 100.0)
    } else {
        None
    }
}

pub(crate) fn is_latin_font_face(face: &crate::css::FontFaceDecl) -> bool {
    crate::css::font_face::unicode_range_intersects_latin(face.unicode_range.as_deref())
}

fn font_face_metric_override(
    face: &crate::css::FontFaceDecl,
) -> crate::layout::inline_layout::FontMetricOverride {
    crate::layout::inline_layout::FontMetricOverride {
        size_adjust: parse_font_face_metric_percent(face.size_adjust.as_deref()),
        ascent: parse_font_face_metric_percent(face.ascent_override.as_deref()),
        descent: parse_font_face_metric_percent(face.descent_override.as_deref()),
        line_gap: parse_font_face_metric_percent(face.line_gap_override.as_deref()),
    }
}

fn register_css_font_face_alias(
    fs: &mut cosmic_text::FontSystem,
    face: &crate::css::FontFaceDecl,
    ids: &[fontdb::ID],
) {
    let Some(css_family) = css_font_family_name(&face.family) else {
        return;
    };
    let css_weight = parse_font_face_weight(face.weight.as_deref());
    let css_style = parse_font_face_style(face.style.as_deref());
    let css_stretch = parse_font_face_stretch(face.stretch.as_deref());

    let aliases: Vec<_> = ids
        .iter()
        .filter_map(|id| fs.db().face(*id).cloned())
        .map(|mut info| {
            info.id = fontdb::ID::dummy();
            info.families
                .retain(|(name, _)| !name.eq_ignore_ascii_case(&css_family));
            info.families.insert(
                0,
                (css_family.clone(), fontdb::Language::English_UnitedStates),
            );
            if let Some(weight) = css_weight {
                info.weight = weight;
            }
            if let Some(style) = css_style {
                info.style = style;
            }
            if let Some(stretch) = css_stretch {
                info.stretch = stretch;
            }
            info
        })
        .collect();

    if aliases.is_empty() {
        return;
    }

    for alias in aliases {
        let id = fs.db_mut().push_face_info(alias);
        crate::fonts::record_css_face(fs, id, face);
    }
    crate::layout::inline_layout::set_font_metric_override(
        &css_family,
        font_face_metric_override(face),
    );
    crate::layout::inline_layout::reset_font_family_caches();
}

fn load_font_face_bytes(
    fs: &mut cosmic_text::FontSystem,
    face: &crate::css::FontFaceDecl,
    bytes: std::sync::Arc<Vec<u8>>,
) -> bool {
    load_font_faces_bytes(fs, std::slice::from_ref(face), bytes)
}

fn load_font_face_bytes_for_page(
    fs: &mut cosmic_text::FontSystem,
    face: &crate::css::FontFaceDecl,
    bytes: std::sync::Arc<Vec<u8>>,
    page_url: &str,
) -> bool {
    let Some(decoded) = decode_font_bytes_for_page(bytes, page_url) else {
        return false;
    };
    load_font_face_bytes(fs, face, decoded)
}

fn load_font_faces_bytes(
    fs: &mut cosmic_text::FontSystem,
    faces: &[crate::css::FontFaceDecl],
    bytes: std::sync::Arc<Vec<u8>>,
) -> bool {
    let ids = load_font_bytes(fs, bytes);
    if ids.is_empty() {
        return false;
    }
    for face in faces {
        register_css_font_face_alias(fs, face, &ids);
    }
    true
}

fn font_source_formats_supported(source: &crate::css::FontFaceSource) -> bool {
    source.formats.is_empty()
        || source
            .formats
            .iter()
            .any(|format| crate::css::font_face::supports_font_format(format))
}

pub(crate) fn font_source_techs_supported(source: &crate::css::FontFaceSource) -> bool {
    source
        .techs
        .iter()
        .all(|tech| crate::css::font_face::supports_font_tech(tech))
}

fn load_local_font_face(
    fs: &mut cosmic_text::FontSystem,
    face: &crate::css::FontFaceDecl,
    name: &str,
) -> bool {
    let Some(id) = crate::fonts::local_font_face(fs.db(), name) else {
        return false;
    };
    register_css_font_face_alias(fs, face, &[id]);
    true
}

/// Minimal Base64 decoder (no external dependency).
/// Returns `Err` on invalid input.
fn decode_base64(s: &str) -> Result<Vec<u8>, ()> {
    const TABLE: &[u8; 128] = b"\
        \xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\
        \xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\
        \xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\x3e\xff\xff\xff\x3f\
        \x34\x35\x36\x37\x38\x39\x3a\x3b\x3c\x3d\xff\xff\xff\xff\xff\xff\
        \xff\x00\x01\x02\x03\x04\x05\x06\x07\x08\x09\x0a\x0b\x0c\x0d\x0e\
        \x0f\x10\x11\x12\x13\x14\x15\x16\x17\x18\x19\xff\xff\xff\xff\xff\
        \xff\x1a\x1b\x1c\x1d\x1e\x1f\x20\x21\x22\x23\x24\x25\x26\x27\x28\
        \x29\x2a\x2b\x2c\x2d\x2e\x2f\x30\x31\x32\x33\xff\xff\xff\xff\xff";

    let s: Vec<u8> = s
        .bytes()
        .filter(|&b| b != b'\n' && b != b'\r' && b != b' ')
        .collect();
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let mut i = 0;
    while i + 3 < s.len() {
        let a = s[i];
        let b = s[i + 1];
        let c = s[i + 2];
        let d = s[i + 3];
        if a >= 128 || b >= 128 || c >= 128 || d >= 128 {
            return Err(());
        }
        let va = TABLE[a as usize];
        let vb = TABLE[b as usize];
        let vc = if c == b'=' { 0 } else { TABLE[c as usize] };
        let vd = if d == b'=' { 0 } else { TABLE[d as usize] };
        if va == 0xff || vb == 0xff || vc == 0xff || vd == 0xff {
            return Err(());
        }
        out.push((va << 2) | (vb >> 4));
        if c != b'=' {
            out.push((vb << 4) | (vc >> 2));
        }
        if d != b'=' {
            out.push((vc << 6) | vd);
        }
        i += 4;
    }
    Ok(out)
}

// ─── Float Context ────────────────────────────────────────────────────────────

#[derive(Debug, Default, Clone)]
pub struct FloatItem {
    pub rect: Rect,
    pub side: FloatSide,
    pub clear: f32, // bottom of this float
    pub shape: Option<FloatShape>,
    pub shape_margin: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FloatSide {
    Left,
    Right,
}

impl Default for FloatSide {
    fn default() -> Self {
        Self::Left
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum FloatShape {
    Circle {
        cx: f32,
        cy: f32,
        r: f32,
    },
    Ellipse {
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
    },
    Inset {
        top: f32,
        right: f32,
        bottom: f32,
        left: f32,
    },
    RoundedBox {
        rect: Rect,
        rx: [f32; 4],
        ry: [f32; 4],
    },
    Polygon(Vec<(f32, f32)>),
}

#[derive(Debug, Clone, Copy)]
pub struct FloatShapeReference {
    rect: Rect,
    rx: [f32; 4],
    ry: [f32; 4],
}

pub fn float_shape_reference(
    style: &ComputedStyle,
    layout: &LayoutBox,
    root_font_px: f32,
) -> Option<FloatShapeReference> {
    use crate::css::shape::ShapeBox;

    if style.shape_outside.trim().eq_ignore_ascii_case("none") {
        return None;
    }
    let tokens = crate::css::value_parse::split_css_values(&style.shape_outside);
    let box_only = tokens.len() == 1 && crate::css::shape::shape_box_kind(&tokens[0]).is_some();
    let shape_box = tokens
        .iter()
        .find_map(|token| crate::css::shape::shape_box_kind(token))
        .unwrap_or(ShapeBox::Margin);
    let reference = match shape_box {
        ShapeBox::Margin => layout.margin_rect,
        ShapeBox::Border => layout.border_rect,
        ShapeBox::HalfBorder => {
            let border = layout.border_rect;
            let padding = layout.padding_rect;
            let left = (border.x + padding.x) * 0.5;
            let top = (border.y + padding.y) * 0.5;
            let right = (border.x + border.w + padding.x + padding.w) * 0.5;
            let bottom = (border.y + border.h + padding.y + padding.h) * 0.5;
            Rect::new(left, top, (right - left).max(0.0), (bottom - top).max(0.0))
        }
        ShapeBox::Padding => layout.padding_rect,
        ShapeBox::Content => layout.content_rect,
    };
    let (rx, ry) = if box_only {
        crate::types::shape_box_radii(style, layout, reference, root_font_px)
    } else {
        ([0.0; 4], [0.0; 4])
    };
    Some(FloatShapeReference {
        rect: Rect::new(
            reference.x - layout.margin_rect.x,
            reference.y - layout.margin_rect.y,
            reference.w,
            reference.h,
        ),
        rx,
        ry,
    })
}

pub(crate) fn float_margin_box_height(node: &WebCore) -> f32 {
    (node.layout.border_rect.h
        + node.layout.resolved_margin_top
        + node.layout.resolved_margin_bottom).max(0.0)
}

#[derive(Debug, Default, Clone)]
pub struct FloatContext {
    pub floats: Vec<FloatItem>,
    pub origin_x: f32, // Document X of the context root
    pub origin_y: f32, // Document Y of the context root
}

#[cfg(test)]
thread_local! {
    static FLOAT_TRAVERSAL_BASELINE: Cell<bool> = const { Cell::new(false) };
    // [band items, next-clear items]
    static FLOAT_TRAVERSAL_WORK: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
}

impl FloatContext {
    pub fn available_width(
        &self,
        y: f32,
        line_h: f32,
        containing_w: f32,
        out_left: &mut f32,
        out_right: &mut f32,
    ) {
        *out_left = 0.0;
        *out_right = containing_w;
        for f in &self.floats {
            if f.rect.h > 0.0 && f.rect.y < y + line_h && f.clear > y {
                let (left, right) = f.exclusion_at(y, line_h);
                if left > right {
                    continue;
                }
                if f.side == FloatSide::Left {
                    if right > *out_left {
                        *out_left = right;
                    }
                } else {
                    if left < *out_right {
                        *out_right = left;
                    }
                }
            }
        }
    }

    pub fn available_width_in(
        &self,
        x: f32,
        y: f32,
        line_h: f32,
        containing_w: f32,
        out_left: &mut f32,
        out_right: &mut f32,
    ) {
        let _ = self.available_width_in_impl::<false>(x, y, line_h, containing_w, y,
            out_left, out_right);
    }

    // next_after is the caller's exact threshold: placement uses y, while
    // block/inline band retries use y + 0.001.
    pub(super) fn available_width_in_with_next_clear(
        &self, x: f32, y: f32, line_h: f32, containing_w: f32, next_after: f32,
        out_left: &mut f32, out_right: &mut f32,
    ) -> Option<f32> {
        #[cfg(test)]
        if FLOAT_TRAVERSAL_BASELINE.with(|flag| flag.get()) {
            self.available_width_in(x, y, line_h, containing_w, out_left, out_right);
            return None;
        }
        self.available_width_in_impl::<true>(x, y, line_h, containing_w, next_after,
            out_left, out_right)
    }

    pub(super) fn next_clear_after_band(&self, next_after: f32, prepared: Option<f32>) -> Option<f32> {
        #[cfg(test)]
        if FLOAT_TRAVERSAL_BASELINE.with(|flag| flag.get()) {
            return self.next_clear_after(next_after);
        }
        let _ = next_after;
        prepared
    }

    fn available_width_in_impl<const NEXT_CLEAR: bool>(
        &self, x: f32, y: f32, line_h: f32, containing_w: f32, next_after: f32,
        out_left: &mut f32, out_right: &mut f32,
    ) -> Option<f32> {
        #[cfg(test)]
        FLOAT_BAND_EVALUATIONS.with(|count| count.set(count.get() + 1));
        *out_left = 0.0;
        *out_right = containing_w;
        let mut next = f32::MAX;
        for f in &self.floats {
            #[cfg(test)]
            FLOAT_TRAVERSAL_WORK.with(|work| {
                let mut counts = work.get(); counts[0] += 1; work.set(counts);
            });
            // All floats participate, including zero-height and horizontally
            // unrelated floats that the exclusion calculation skips below.
            if NEXT_CLEAR && f.clear > next_after { next = next.min(f.clear); }
            if f.rect.h > 0.0 && f.rect.y < y + line_h && f.clear > y {
                let (f_left, f_right) = f.exclusion_at(y, line_h);
                if f_left > f_right || f_right <= x || f_left >= x + containing_w {
                    continue;
                }
                if f.side == FloatSide::Left {
                    let r = (f_right - x).clamp(0.0, containing_w);
                    if r > *out_left {
                        *out_left = r;
                    }
                } else {
                    let l = (f_left - x).clamp(0.0, containing_w);
                    if l < *out_right {
                        *out_right = l;
                    }
                }
            }
        }
        (next < f32::MAX).then_some(next)
    }

    pub fn clear_y(&self, current_y: f32, clear: Clear) -> f32 {
        let skip = matches!(clear, Clear::None);
        #[cfg(test)]
        let skip = skip && !clear_none_tests::reference_enabled();
        if skip { return current_y; }
        let mut y = current_y;
        for f in &self.floats {
            #[cfg(test)]
            clear_none_tests::record_visit();
            match clear {
                Clear::Left if f.side == FloatSide::Left => {
                    if f.clear > y {
                        y = f.clear;
                    }
                }
                Clear::Right if f.side == FloatSide::Right => {
                    if f.clear > y {
                        y = f.clear;
                    }
                }
                Clear::Both => {
                    if f.clear > y {
                        y = f.clear;
                    }
                }
                _ => {}
            }
        }
        y
    }

    pub fn next_clear_y(&self, y: f32) -> Option<f32> {
        self.next_clear_after(y + 0.001)
    }

    fn next_clear_after(&self, next_after: f32) -> Option<f32> {
        let floats = self.floats.iter();
        #[cfg(test)]
        let floats = floats.inspect(|_| FLOAT_TRAVERSAL_WORK.with(|work| {
            let mut counts = work.get(); counts[1] += 1; work.set(counts);
        }));
        let next_y = floats
            .filter(|f| f.clear > next_after)
            .map(|f| f.clear)
            .fold(f32::MAX, f32::min);
        if next_y < f32::MAX {
            Some(next_y)
        } else {
            None
        }
    }

    pub fn place_float(
        &mut self,
        engine: &LayoutEngine,
        shape_font_px: f32,
        current_y: f32,
        float_w: f32,
        float_h: f32,
        containing_w: f32,
        side: FloatSide,
        shape_outside: &str,
        shape_margin: f32,
    ) -> Rect {
        self.place_float_in(
            engine,
            shape_font_px,
            0.0,
            current_y,
            float_w,
            float_h,
            containing_w,
            side,
            shape_outside,
            shape_margin,
            None,
        )
    }

    pub fn place_float_in(
        &mut self,
        engine: &LayoutEngine,
        shape_font_px: f32,
        x: f32,
        current_y: f32,
        float_w: f32,
        float_h: f32,
        containing_w: f32,
        side: FloatSide,
        shape_outside: &str,
        shape_margin: f32,
        reference: Option<FloatShapeReference>,
    ) -> Rect {
        // Find the lowest Y position where the float fits horizontally.
        let mut y = current_y;
        let (left, right) = loop {
            let mut left = 0.0f32;
            let mut right = containing_w;
            let next_clear = self.available_width_in_with_next_clear(x, y, float_h,
                containing_w, y, &mut left, &mut right);
            let available = right - left;
            // Percentage column floats often arrive with tiny IEEE-754 noise
            // around a 100% sum (66.6667% + 33.3333%). Browser engines keep
            // those floats on the same row; without a tolerance the last column
            // spuriously wraps below the row.
            if available + 0.5 >= float_w {
                break (left, right);
            }
            // Move past the nearest float bottom
            let Some(next_y) = self.next_clear_after_band(y, next_clear) else {
                break (left, right);
            };
            y = next_y;
        };

        let local_x = if side == FloatSide::Left {
            left
        } else {
            right - float_w
        };
        // Signed outer widths position negative-margin floats beyond the edge;
        // their exclusion region still has a nonnegative extent.
        let rect = Rect::new(x + local_x, y, float_w.max(0.0), float_h);
        self.floats.push(FloatItem {
            rect,
            side,
            clear: y + float_h,
            shape: parse_float_shape(
                engine,
                shape_font_px,
                shape_outside,
                float_w.max(0.0),
                float_h,
                reference,
            ),
            shape_margin: shape_margin.max(0.0),
        });
        Rect::new(local_x, y, float_w, float_h)
    }
}

#[cfg(test)]
mod clear_none_tests {
    use super::*;
    thread_local! {
        static REFERENCE: Cell<bool> = const { Cell::new(false) };
        static VISITS: Cell<usize> = const { Cell::new(0) };
    }
    pub(super) fn reference_enabled() -> bool { REFERENCE.with(Cell::get) }
    pub(super) fn record_visit() { VISITS.with(|count| count.set(count.get() + 1)); }
    struct Scope(bool, usize);
    impl Scope {
        fn enter(reference: bool) -> Self {
            Self(REFERENCE.with(|flag| flag.replace(reference)), VISITS.with(|count| count.replace(0)))
        }
    }
    impl Drop for Scope {
        fn drop(&mut self) {
            REFERENCE.with(|flag| flag.set(self.0)); VISITS.with(|count| count.set(self.1));
        }
    }
    #[test]
    fn clear_none_reference_exact_bits_and_float_visits() {
        for count in [0, 1, 128] {
            let context = FloatContext { floats: (0..count).map(|i| FloatItem {
                rect: Rect::new(-3.25, i as f32, 10.5, if i % 3 == 0 { 0.0 } else { 7.5 }),
                side: if i % 2 == 0 { FloatSide::Left } else { FloatSide::Right },
                clear: [0.0, -0.0, 4.25, -9.0, f32::INFINITY, f32::NAN][i % 6],
                shape: None, shape_margin: 0.0,
            }).collect(), origin_x: 17.25, origin_y: -12.5 };
            for y in [0.0, -0.0, -15.5, 12.75, f32::INFINITY, f32::NEG_INFINITY,
                f32::from_bits(0x7fc01234)] {
                for clear in [Clear::None, Clear::Left, Clear::Right, Clear::Both] {
                    let run = |reference| {
                        let _scope = Scope::enter(reference);
                        let result = context.clear_y(y, clear);
                        (result.to_bits(), VISITS.with(Cell::get))
                    };
                    let expected = run(true); let actual = run(false);
                    assert_eq!(actual.0, expected.0, "{count}/{y:?}/{clear:?}");
                    assert_eq!(expected.1, count);
                    assert_eq!(actual.1, if matches!(clear, Clear::None) { 0 } else { count });
                }
            }
        }
    }
    fn compare(a: &WebCore, b: &WebCore) {
        assert_eq!((&a.tag, &a.text, a.node_id, &a.style), (&b.tag, &b.text, b.node_id, &b.style));
        assert_eq!(format!("{:?}", a.layout), format!("{:?}", b.layout), "{} #{}", a.tag, a.node_id);
        assert_eq!(a.children.len(), b.children.len());
        for (a, b) in a.children.iter().zip(&b.children) { compare(a, b); }
    }
    #[test]
    fn clear_none_reference_block_inline_exclusions_resize_fonts_callbacks_pixels() {
        let _environment = inline_layout::capture_font_metric_environment().install();
        inline_layout::set_font_metric_override("Later Clear Fixture",
            inline_layout::FontMetricOverride { size_adjust: Some(1.25), ..Default::default() });
        let seed = crate::parse_html("<style>html{scrollbar-width:none}body{margin:0;background:white;font:16px/20px 'Later Clear Fixture','Rune Cache Fixture'}\
            .left{float:left;width:45px;height:75px;shape-outside:circle(45%);shape-margin:2px;margin-left:-3px}\
            .right{float:right;width:36px;height:55px;shape-outside:ellipse(40% 45%)}\
            p{margin:0}widget{display:block}</style><div class=left></div><div class=right></div>\
            <span>Leading words <div id=target>Neutral wrapping words ffi <widget></widget></div> following words</span>\
            <p style='clear:left'>Left</p><p style='clear:right'>Right</p><p style='clear:both'>Both</p>");
        for scale in [1.0, 2.0] { for tiles in [false, true] { for callbacks in [false, true] {
            let mut renderer = crate::Renderer::from_font_system(inline_layout::cache_test_font_system(false));
            renderer.use_tiles = tiles;
            let mut metrics = Vec::new();
            for arrived in [false, true] {
                if arrived {
                    let mut face = renderer.font_system.db().faces().next().unwrap().clone();
                    face.id = fontdb::ID::dummy();
                    face.families = vec![("Later Clear Fixture".into(), fontdb::Language::English_UnitedStates)];
                    renderer.font_system.db_mut().push_face_info(face);
                }
                let mut run = |reference| {
                    let _scope = Scope::enter(reference);
                    let mut doc = seed.clone();
                    crate::html::rebuild_arena_from_tree(&mut doc.arena, &mut doc.root);
                    let mut engine = LayoutEngine::new();
                    engine.font_system = Some(&mut renderer.font_system);
                    engine.viewport_h = 240.0; engine.scale = scale;
                    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                    if callbacks {
                        let capture = calls.clone();
                        engine.component_registry.register("widget", std::sync::Arc::new(move |node, width| {
                            capture.lock().unwrap().push((node.node_id, width.to_bits())); (23.25, 19.5)
                        }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
                    }
                    let mut results = Vec::new();
                    for (pass, width) in [360.0, 360.0, 180.0, 420.0].into_iter().enumerate() {
                        if pass == 2 {
                            let target = doc.get_element_by_id("target").unwrap();
                            doc.set_attribute(target, "style", "font-size:21px;margin-left:2.5px");
                        }
                        engine.layout(&mut doc, width);
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (240.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list(); renderer.render(&mut doc, &mut pixels, scale);
                        results.push((doc.root.clone(), pixels.data().to_vec()));
                    }
                    let calls = calls.lock().unwrap().clone();
                    (results, calls, VISITS.with(Cell::get))
                };
                let expected = run(true); let actual = run(false);
                assert!(actual.2 < expected.2, "fixture must exercise nonempty clear:none: {} vs {}", actual.2, expected.2);
                assert_eq!(actual.1, expected.1);
                if callbacks { assert!(!actual.1.is_empty(), "component callback must run"); }
                for (pass, (a, b)) in actual.0.iter().zip(&expected.0).enumerate() {
                    compare(&a.0, &b.0);
                    assert!(a.1 == b.1, "DPR{scale}/tiles{tiles}/callbacks{callbacks}/font{arrived}/pass{pass} first pixel {:?}",
                        a.1.chunks_exact(4).zip(b.1.chunks_exact(4)).position(|(a, b)| a != b));
                }
                let mut engine = LayoutEngine::new(); engine.font_system = Some(&mut renderer.font_system);
                let mut style = ComputedStyle::default(); style.font_family = "Later Clear Fixture, Rune Cache Fixture".into();
                metrics.push(engine.measure_text_for_style("Neutral wrapping words ffi", 16.0, &style).to_bits());
            }
            assert_ne!(metrics[0], metrics[1], "actual font arrival must change metrics");
        } } }
    }
}

#[cfg(test)]
mod float_band_reuse_tests {
    use super::*;

    struct TraversalBaseline(bool);

    impl TraversalBaseline {
        fn enter(old: bool) -> Self {
            Self(FLOAT_TRAVERSAL_BASELINE.with(|flag| flag.replace(old)))
        }
    }

    impl Drop for TraversalBaseline {
        fn drop(&mut self) {
            FLOAT_TRAVERSAL_BASELINE.with(|flag| flag.set(self.0));
        }
    }

    fn context() -> FloatContext {
        let mut floats = Vec::new();
        for (index, shape) in [None,
            Some(FloatShape::Circle { cx: 30.0, cy: 30.0, r: 25.0 }),
            Some(FloatShape::Ellipse { cx: 30.0, cy: 30.0, rx: 28.0, ry: 18.0 }),
            Some(FloatShape::Inset { top: 3.0, right: 4.0, bottom: 5.0, left: 2.0 }),
            Some(FloatShape::Polygon(vec![(0.0, 0.0), (55.0, 20.0), (20.0, 60.0)])),
        ].into_iter().enumerate() {
            floats.push(FloatItem { rect: Rect::new(index as f32 * 18.25 - 5.5,
                index as f32 * 5.25 - 10.0, 60.0, 65.0),
                side: if index % 2 == 0 { FloatSide::Left } else { FloatSide::Right },
                clear: 55.0 + index as f32 * 5.25, shape, shape_margin: 2.75 });
        }
        // These floats cannot constrain the queried band, but must still
        // participate in strict/epsilon next-clear selection.
        for (height, clear) in [(0.0, 0.0005), (10.0, 0.002), (-1.0, 12.0),
            (0.0, f32::NAN), (0.0, f32::INFINITY), (0.0, f32::MAX)] {
            floats.push(FloatItem { rect: Rect::new(1000.0, 0.0, 10.0, height),
                side: FloatSide::Right, clear, shape: None, shape_margin: 0.0 });
        }
        FloatContext { floats, origin_x: 17.25, origin_y: -12.5 }
    }

    #[test]
    fn float_band_fusion_preserves_shapes_local_origins_and_distinct_clear_thresholds() {
        let context = context();
        for x in [-20.5, 0.0, 40.25, 200.0] {
            for y in [-12.75, 0.0, 0.0005, 12.0, 60.0, 100.0] {
                for height in [0.0, 1.25, 20.0, 80.0] {
                    for epsilon in [0.0, 0.001] {
                        let threshold = y + epsilon;
                        let mut old_left = 0.0;
                        let mut old_right = 0.0;
                        context.available_width_in(x, y, height, 150.5, &mut old_left, &mut old_right);
                        let old_next = context.next_clear_after(threshold);
                        let mut left = 0.0;
                        let mut right = 0.0;
                        FLOAT_TRAVERSAL_WORK.with(|work| work.set([0; 2]));
                        let next = context.available_width_in_with_next_clear(x, y, height,
                            150.5, threshold, &mut left, &mut right);
                        assert_eq!([left, right].map(f32::to_bits), [old_left, old_right].map(f32::to_bits));
                        assert_eq!(next.map(f32::to_bits), old_next.map(f32::to_bits));
                        FLOAT_TRAVERSAL_WORK.with(|work| assert_eq!(work.get(), [context.floats.len(), 0]));
                    }
                }
            }
        }
        assert_eq!(context.next_clear_after(0.0), Some(0.0005));
        assert_eq!(context.next_clear_y(0.0), Some(0.002));
    }

    #[test]
    fn float_band_fusion_eliminates_second_scans_on_failed_placement_without_extra_success_visits() {
        let engine = LayoutEngine::new();
        let run = |old: bool, width: f32| {
            let _baseline = TraversalBaseline::enter(old);
            let mut context = FloatContext::default();
            for height in 1..=128 {
                context.floats.push(FloatItem { rect: Rect::new(0.0, 0.0, 95.0, height as f32),
                    side: FloatSide::Left, clear: height as f32, shape: None, shape_margin: 0.0 });
            }
            FLOAT_TRAVERSAL_WORK.with(|work| work.set([0; 2]));
            let rect = context.place_float_in(&engine, 16.0, 0.0, 0.0, width, 10.0,
                100.0, FloatSide::Left, "none", 0.0, None);
            (rect, FLOAT_TRAVERSAL_WORK.with(|work| work.get()))
        };
        let (expected, old) = run(true, 80.0);
        let (actual, work) = run(false, 80.0);
        assert_eq!(actual, expected);
        assert_eq!(actual.y, 128.0);
        assert_eq!(work[0], old[0], "same canonical band iterations");
        assert!(old[1] > 0);
        assert_eq!(work[1], 0);
        assert!(work.iter().sum::<usize>() * 19 < old.iter().sum::<usize>() * 10,
            "near-halving of actual float visits: {work:?} vs {old:?}");
        let (expected, old) = run(true, 4.0);
        let (actual, work) = run(false, 4.0);
        assert_eq!(actual, expected);
        assert_eq!(work, old);
        assert_eq!(work, [128, 0]);
    }

    fn assert_float_tree(actual: &WebCore, expected: &WebCore) {
        let mut pending = vec![(actual, expected)];
        while let Some((a, b)) = pending.pop() {
            assert_eq!((&a.tag, &a.text, a.children.len()), (&b.tag, &b.text, b.children.len()));
            for (a, b) in [(a.layout.content_rect, b.layout.content_rect),
                (a.layout.padding_rect, b.layout.padding_rect), (a.layout.border_rect, b.layout.border_rect),
                (a.layout.margin_rect, b.layout.margin_rect)] {
                assert_eq!([a.x, a.y, a.w, a.h].map(f32::to_bits), [b.x, b.y, b.w, b.h].map(f32::to_bits));
            }
            assert_eq!([a.layout.baseline, a.layout.scroll_width, a.layout.scroll_height].map(f32::to_bits),
                [b.layout.baseline, b.layout.scroll_width, b.layout.scroll_height].map(f32::to_bits));
            assert_eq!(a.layout.box_fragments, b.layout.box_fragments);
            assert_eq!(a.layout.line_cache.len(), b.layout.line_cache.len());
            for (a, b) in a.layout.line_cache.iter().zip(&b.layout.line_cache) {
                assert_eq!((a.text_start, a.text_length), (b.text_start, b.text_length));
                assert_eq!([a.x, a.y, a.width, a.height, a.ascent, a.descent,
                    a.text_x_offset, a.extra_space_per_word].map(f32::to_bits),
                    [b.x, b.y, b.width, b.height, b.ascent, b.descent,
                        b.text_x_offset, b.extra_space_per_word].map(f32::to_bits));
                assert_eq!(a.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                    b.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>());
                assert_eq!(a.visual_segments.len(), b.visual_segments.len());
                for (a, b) in a.visual_segments.iter().zip(&b.visual_segments) {
                    assert_eq!((a.logical_start, a.length, a.level, a.x.to_bits(), a.width.to_bits()),
                        (b.logical_start, b.length, b.level, b.x.to_bits(), b.width.to_bits()));
                }
            }
            pending.extend(a.children.iter().zip(&b.children));
        }
    }

    #[test]
    fn float_band_fusion_matches_cold_resize_geometry_for_inline_block_clear_and_nested_bfc() {
        for content in [
            "<i class=left></i><i class=right></i><p>unbreakablelongword ordinary words wrap around floats</p><section class=bfc>nested block words</section>",
            "<i class='left circle'></i><i class='right polygon'></i><div><p>words with shape exclusions and nested ancestry</p><section class=bfc><i class=left></i><p>nested BFC text</p></section></div><p style='clear:both'>cleared text</p>",
            "<i class='left negative'></i><i class=right></i><section class=bfc style='width:90%'>wide BFC must retry below floats</section><p style='white-space:nowrap'>nonwrapping words preserve overflow</p><i class='left zero'></i><p style='clear:left'>clear-left text</p>",
        ] {
            let html = format!("<style>body{{margin:0;font:20px/25px 'Rune Cache Fixture';background:white}}p{{margin:0}}.left{{float:left;width:45%;height:47px}}.right{{float:right;width:40%;height:83px}}.bfc{{overflow:hidden}}.circle{{shape-outside:circle(45%);shape-margin:3px}}.polygon{{shape-outside:polygon(0 0,100% 50%,0 100%)}}.negative{{margin-left:-5px}}.zero{{height:0}}</style><main style='padding:3px 7px'>{content}</main>");
            for scale in [1.0, 2.0] {
                for width in [320.0, 96.0, 180.0, 320.0] {
                    let run = |old| {
                        let _baseline = TraversalBaseline::enter(old);
                        let mut renderer = crate::Renderer::from_font_system(
                            inline_layout::cache_test_font_system(false));
                        let mut doc = renderer.load_html(&html, width);
                        let mut engine = LayoutEngine::new();
                        engine.font_system = Some(&mut renderer.font_system as *mut _);
                        engine.scale = scale;
                        engine.viewport_h = 700.0;
                        doc.root.layout.layout_dirty = true;
                        engine.layout_geometry(&mut doc, width, 16.0);
                        doc.root
                    };
                    let expected = run(true);
                    let actual = run(false);
                    assert_float_tree(&actual, &expected);
                }
            }
        }
    }

    #[test]
    fn placement_reuses_the_final_band_without_rescanning() {
        let engine = LayoutEngine::new();
        let mut floats = FloatContext::default();
        for (width, expected_y, queries) in [(40.0, 0.0, 1), (70.0, 20.0, 2)] {
            FLOAT_BAND_EVALUATIONS.with(|count| count.set(0));
            let rect = floats.place_float(
                &engine, 16.0, 0.0, width, 20.0, 100.0, FloatSide::Left, "none", 0.0,
            );
            assert_eq!((rect.x, rect.y, rect.w, rect.h), (0.0, expected_y, width, 20.0));
            FLOAT_BAND_EVALUATIONS.with(|count| assert_eq!(count.get(), queries));
        }
        FLOAT_BAND_EVALUATIONS.with(|count| count.set(0));
        let rect = floats.place_float_in(
            &engine, 16.0, 10.0, 0.0, 20.0, 20.0, 100.0,
            FloatSide::Right, "none", 0.0, None,
        );
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (80.0, 0.0, 20.0, 20.0));
        assert_eq!(floats.floats.last().unwrap().rect.x, 90.0);
        FLOAT_BAND_EVALUATIONS.with(|count| assert_eq!(count.get(), 1));
    }
}

impl FloatItem {
    fn exclusion_at(&self, y: f32, line_h: f32) -> (f32, f32) {
        match self.shape.as_ref() {
            Some(shape) => shape_exclusion_x(shape, self.rect, self.shape_margin, y, line_h),
            None => (self.rect.x, self.rect.x + self.rect.w),
        }
    }
}

fn text_starts_with_collapsible_space(text: &str, style: &ComputedStyle) -> bool {
    matches!(style.white_space, WhiteSpace::Normal | WhiteSpace::Nowrap)
        && text
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_whitespace())
}

fn text_ends_with_collapsible_space(text: &str, style: &ComputedStyle) -> bool {
    matches!(style.white_space, WhiteSpace::Normal | WhiteSpace::Nowrap)
        && text
            .chars()
            .last()
            .is_some_and(|ch| ch.is_ascii_whitespace())
}

fn inline_subtree_starts_with_collapsible_space(node: &WebCore) -> bool {
    if matches!(node.used_display(), Display::None)
        || matches!(node.style.position, Position::Absolute | Position::Fixed)
    {
        return false;
    }
    if !node.style.before_content.is_empty() {
        let style = node.style.before_style.as_deref().unwrap_or(&node.style);
        if inline_layout::generated_inline_content_in_flow(style) {
            return text_starts_with_collapsible_space(&node.style.before_content, style);
        }
    }
    if !node.inline_text_source().is_empty() {
        return text_starts_with_collapsible_space(node.inline_text_source(), &node.style);
    }
    for child in node.effective_children() {
        if inline_subtree_has_non_whitespace_text(child) {
            return inline_subtree_starts_with_collapsible_space(child);
        }
        if inline_subtree_starts_with_collapsible_space(child) {
            return true;
        }
    }
    if !node.style.after_content.is_empty() {
        let style = node.style.after_style.as_deref().unwrap_or(&node.style);
        if inline_layout::generated_inline_content_in_flow(style) {
            return text_starts_with_collapsible_space(&node.style.after_content, style);
        }
    }
    false
}

fn inline_subtree_ends_with_collapsible_space(node: &WebCore) -> bool {
    if matches!(node.used_display(), Display::None)
        || matches!(node.style.position, Position::Absolute | Position::Fixed)
    {
        return false;
    }
    if !node.style.after_content.is_empty() {
        let style = node.style.after_style.as_deref().unwrap_or(&node.style);
        if inline_layout::generated_inline_content_in_flow(style) {
            return text_ends_with_collapsible_space(&node.style.after_content, style);
        }
    }
    for child in node.effective_children().into_iter().rev() {
        if inline_subtree_has_non_whitespace_text(child) {
            return inline_subtree_ends_with_collapsible_space(child);
        }
        if inline_subtree_ends_with_collapsible_space(child) {
            return true;
        }
    }
    if !node.inline_text_source().is_empty() {
        return text_ends_with_collapsible_space(node.inline_text_source(), &node.style);
    }
    if !node.style.before_content.is_empty() {
        let style = node.style.before_style.as_deref().unwrap_or(&node.style);
        if inline_layout::generated_inline_content_in_flow(style) {
            return text_ends_with_collapsible_space(&node.style.before_content, style);
        }
    }
    false
}

fn inline_subtree_has_non_whitespace_text(node: &WebCore) -> bool {
    if matches!(node.used_display(), Display::None)
        || matches!(node.style.position, Position::Absolute | Position::Fixed)
    {
        return false;
    }
    if (!node.style.before_content.trim().is_empty()
            && inline_layout::generated_inline_content_in_flow(
                node.style.before_style.as_deref().unwrap_or(&node.style)))
        || !node.inline_text_source().trim().is_empty()
        || (!node.style.after_content.trim().is_empty()
            && inline_layout::generated_inline_content_in_flow(
                node.style.after_style.as_deref().unwrap_or(&node.style)))
    {
        return true;
    }
    node.effective_children()
        .into_iter()
        .any(inline_subtree_has_non_whitespace_text)
}

#[cfg(test)]
std::thread_local! {
    static FONT_DEMAND_VISITS: Cell<usize> = const { Cell::new(0) };
    static FONT_FAMILY_VISITS: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
fn collect_font_face_coverage_by_family(
    node: &WebCore,
    wanted: &HashSet<String>,
    out: &mut HashMap<String, crate::css::font_face::UnicodeTextCoverage>,
    conservative: &mut HashSet<String>,
    family_lists: &mut HashMap<String, Vec<String>>,
) {
    collect_font_face_demand(node, wanted, out, conservative, family_lists, &mut HashSet::new());
}

fn collect_font_face_demand(
    node: &WebCore,
    wanted: &HashSet<String>,
    out: &mut HashMap<String, crate::css::font_face::UnicodeTextCoverage>,
    conservative: &mut HashSet<String>,
    family_lists: &mut HashMap<String, Vec<String>>,
    referenced_lists: &mut HashSet<String>,
) {
    fn matching_families<'a>(
        style: &ComputedStyle,
        wanted: &HashSet<String>,
        cache: &'a mut HashMap<String, Vec<String>>,
    ) -> &'a [String] {
        if wanted.is_empty() { return &[]; }
        if !cache.contains_key(style.font_family.as_str()) {
            let matching = crate::css::font::font_families_for_render(&style.font_family)
                .iter()
                .filter(|family| !family.is_generic())
                .map(|family| family.name.to_ascii_lowercase())
                .filter(|family| wanted.contains(family))
                .collect();
            cache.insert(style.font_family.clone(), matching);
        }
        cache
            .get(style.font_family.as_str())
            .expect("font-family cached")
    }

    fn append(
        text: &str,
        style: &ComputedStyle,
        wanted: &HashSet<String>,
        out: &mut HashMap<String, crate::css::font_face::UnicodeTextCoverage>,
        family_lists: &mut HashMap<String, Vec<String>>,
    ) {
        if text.is_empty() || style.display == Display::None || wanted.is_empty() {
            return;
        }
        let families = matching_families(style, wanted, family_lists);
        if families.is_empty() { return; }
        let transformed = (style.text_transform != crate::types::TextTransform::None).then(|| {
            crate::renderer::display_list_builder::apply_text_transform(text, style.text_transform)
        });
        for family in families {
            let entry = out.entry(family.clone())
                .or_insert_with(|| crate::css::font_face::UnicodeTextCoverage::new(""));
            entry.extend(text);
            if let Some(transformed) = &transformed {
                entry.extend(transformed);
            }
        }
    }

    #[cfg(test)]
    FONT_DEMAND_VISITS.with(|visits| visits.set(visits.get() + 1));
    if node.used_display() == Display::None {
        return;
    }
    let mut add_style = |style: &ComputedStyle| {
        if style.display != Display::None && !referenced_lists.contains(style.font_family.as_str()) {
            referenced_lists.insert(style.font_family.clone());
        }
    };
    add_style(&node.style);
    for pseudo in [
        &node.style.before_style, &node.style.after_style, &node.style.marker_style,
        &node.style.placeholder_style, &node.style.file_selector_button_style,
        &node.style.details_content_style, &node.style.first_line_style, &node.style.first_letter_style,
    ] {
        if let Some(style) = pseudo.as_deref() { add_style(style); }
    }
    for pseudo in [
        &node.style.first_line_style,
        &node.style.first_letter_style,
        &node.style.file_selector_button_style,
        &node.style.details_content_style,
    ] {
        if let Some(style) = pseudo.as_deref() {
            for family in matching_families(style, wanted, family_lists) {
                conservative.insert(family.clone());
            }
        }
    }
    append(
        &node.style.before_content,
        node.style.before_style.as_deref().unwrap_or(&node.style),
        wanted,
        out,
        family_lists,
    );
    if node.tag != "#comment" {
        append(&node.text, &node.style, wanted, out, family_lists);
    }
    append(
        &node.style.after_content,
        node.style.after_style.as_deref().unwrap_or(&node.style),
        wanted,
        out,
        family_lists,
    );
    append(
        &node.style.marker_content,
        node.style.marker_style.as_deref().unwrap_or(&node.style),
        wanted,
        out,
        family_lists,
    );
    if node.tag == "li"
        && node.style.marker_content.is_empty()
        && node.style.list_style_image.is_empty()
        && !matches!(
            node.style.list_style_type,
            crate::types::ListStyleType::None
                | crate::types::ListStyleType::String
                | crate::types::ListStyleType::Disc
                | crate::types::ListStyleType::Circle
                | crate::types::ListStyleType::Square
        )
    {
        let marker = node.style.marker_style.as_deref().unwrap_or(&node.style);
        for family in matching_families(marker, wanted, family_lists) {
            conservative.insert(family.clone());
        }
    }
    if matches!(node.tag.as_str(), "input" | "textarea") {
        if let Some(value) = node
            .value_state
            .as_ref()
            .or_else(|| node.attributes.get("value"))
        {
            append(value, &node.style, wanted, out, family_lists);
        }
        if let Some(placeholder) = node.attributes.get("placeholder") {
            append(
                placeholder,
                node.style
                    .placeholder_style
                    .as_deref()
                    .unwrap_or(&node.style),
                wanted,
                out,
                family_lists,
            );
        }
    }
    if let Some(shadow) = node.shadow_root.as_ref() {
        for child in &shadow.children {
            collect_font_face_demand(child, wanted, out, conservative, family_lists, referenced_lists);
        }
    }
    for child in &node.children {
        collect_font_face_demand(child, wanted, out, conservative, family_lists, referenced_lists);
    }
}

fn font_family_names(lists: &HashSet<String>) -> HashSet<String> {
    let mut names = HashSet::new();
    for list in lists {
        for family in crate::css::font::font_families_for_render(list).iter() {
            if !family.is_generic() { names.insert(family.name.to_ascii_lowercase()); }
        }
    }
    names
}

#[cfg(test)]
fn referenced_font_face_families(root: &WebCore) -> HashSet<String> {
    fn collect(node: &WebCore, lists: &mut HashSet<String>) {
        FONT_FAMILY_VISITS.with(|visits| visits.set(visits.get() + 1));
        if node.used_display() == Display::None {
            return;
        }
        let mut add_style = |style: &ComputedStyle| {
            if style.display != Display::None && !lists.contains(style.font_family.as_str()) {
                lists.insert(style.font_family.clone());
            }
        };
        add_style(&node.style);
        for pseudo in [
            &node.style.before_style,
            &node.style.after_style,
            &node.style.marker_style,
            &node.style.placeholder_style,
            &node.style.file_selector_button_style,
            &node.style.details_content_style,
            &node.style.first_line_style,
            &node.style.first_letter_style,
        ] {
            if let Some(style) = pseudo.as_deref() {
                add_style(style);
            }
        }
        if let Some(shadow) = node.shadow_root.as_ref() {
            for child in &shadow.children {
                collect(child, lists);
            }
        }
        for child in &node.children {
            collect(child, lists);
        }
    }

    let mut lists = HashSet::new();
    collect(root, &mut lists);
    font_family_names(&lists)
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct VisibleFontDemandSnapshot {
    root_id: u32,
    layout_generation: u64,
    font_usage_generation: u64,
    viewport: [u32; 4],
    faces: (usize, usize),
    dirty: (bool, bool, bool, bool),
}

impl VisibleFontDemandSnapshot {
    fn capture(doc: &Document) -> Self {
        Self {
            root_id: doc.root.node_id,
            layout_generation: doc.layout_generation,
            font_usage_generation: doc.font_usage_generation,
            viewport: [
                doc.scroll_x.to_bits(),
                doc.scroll_y.to_bits(),
                doc.viewport_w.to_bits(),
                doc.viewport_h.to_bits(),
            ],
            faces: (
                doc.stylesheet.font_faces.as_ptr() as usize,
                doc.stylesheet.font_faces.len(),
            ),
            dirty: (
                doc.style_dirty,
                doc.hover_changed,
                doc.root.layout.layout_dirty,
                doc.root.has_dirty_layout_descendant,
            ),
        }
    }
}

struct PriorityFontFace {
    index: usize,
    stretch: i32,
    style: fontdb::Style,
    weight: (u16, u16),
    unicode_ranges: Vec<(u32, u32)>,
}

fn priority_add_text(
    text: &str,
    style: &ComputedStyle,
    faces: &HashMap<String, Vec<PriorityFontFace>>,
    out: &mut HashSet<usize>,
) {
    if text.is_empty() || !style.visibility || style.display == Display::None {
        return;
    }
    let transformed = if style.text_transform == crate::types::TextTransform::None {
        std::borrow::Cow::Borrowed(text)
    } else {
        std::borrow::Cow::Owned(crate::renderer::display_list_builder::apply_text_transform(
            text,
            style.text_transform,
        ))
    };
    let coverage = crate::css::font_face::UnicodeTextCoverage::new(&transformed);
    let requested_style = match style.font_style {
        FontStyle::Normal => fontdb::Style::Normal,
        FontStyle::Italic => fontdb::Style::Italic,
        FontStyle::Oblique => fontdb::Style::Oblique,
    };
    let requested_stretch = inline_layout::stretch_from_percent(style.font_stretch) as i32;
    let families = crate::css::font::font_families_for_render(&style.font_family);
    for family in families.iter() {
        if family.is_generic() { continue; }
        let Some(family_faces) = faces.get(&family.name.to_ascii_lowercase()) else {
            continue;
        };
        let matches: Vec<_> = family_faces
            .iter()
            .filter(|face| coverage.intersects_ranges(&face.unicode_ranges))
            .collect();
        let score = |face: &&PriorityFontFace| {
            let (weight, weight_end) = face.weight;
            let requested_weight = style.used_font_weight().value();
            let weight_distance =
                if (weight.min(weight_end)..=weight.max(weight_end)).contains(&requested_weight) {
                    0
                } else {
                    weight
                        .abs_diff(requested_weight)
                        .min(weight_end.abs_diff(requested_weight))
                };
            (
                face.stretch.abs_diff(requested_stretch),
                u8::from(face.style != requested_style),
                weight_distance,
            )
        };
        if let Some(best) = matches.iter().map(score).min() {
            for face in matches.iter().filter(|face| score(face) == best) {
                out.insert(face.index);
            }
        }
    }
}

fn priority_node_demand(
    node: &WebCore,
    visible: bool,
    faces: &HashMap<String, Vec<PriorityFontFace>>,
) -> HashSet<usize> {
    let mut out = HashSet::new();
    if visible {
        if node.tag != "#comment" {
            priority_add_text(&node.text, &node.style, faces, &mut out);
        }
        for (text, pseudo) in [
            (&node.style.before_content, &node.style.before_style),
            (&node.style.after_content, &node.style.after_style),
            (&node.style.marker_content, &node.style.marker_style),
        ] {
            priority_add_text(
                text,
                pseudo.as_deref().unwrap_or(&node.style),
                faces,
                &mut out,
            );
        }
        if matches!(node.tag.as_str(), "input" | "textarea") {
            let value = node
                .value_state
                .as_ref()
                .or_else(|| node.attributes.get("value"));
            if let Some(value) = value.filter(|value| !value.is_empty()) {
                priority_add_text(value, &node.style, faces, &mut out);
            } else if let Some(placeholder) = node.attributes.get("placeholder") {
                priority_add_text(
                    placeholder,
                    node.style
                        .placeholder_style
                        .as_deref()
                        .unwrap_or(&node.style),
                    faces,
                    &mut out,
                );
            }
            if let Some(style) = node.style.file_selector_button_style.as_deref() {
                priority_add_text("Choose File", style, faces, &mut out);
            }
        }
        for pseudo in [&node.style.first_line_style, &node.style.first_letter_style] {
            if let Some(style) = pseudo.as_deref() {
                priority_add_text(&node.text_content(), style, faces, &mut out);
            }
        }
    }
    out
}

struct NodeFontDemand {
    path: Vec<(bool, usize)>,
    parent: Option<u32>,
    visible: bool,
    aggregate_text: bool,
    faces: HashSet<usize>,
}

struct VisibleFontDemandCache {
    families: HashMap<String, Vec<PriorityFontFace>>,
    declarations: Vec<crate::css::FontFaceDecl>,
    nodes: HashMap<u32, NodeFontDemand>,
    references: Vec<usize>,
}

impl VisibleFontDemandCache {
    fn build(doc: &Document) -> Self {
        let mut faces: HashMap<String, Vec<PriorityFontFace>> = HashMap::new();
        for (index, face) in doc.stylesheet.font_faces.iter().enumerate() {
            let Some(family) = css_font_family_name(&face.family) else {
                continue;
            };
            let weight = parse_font_face_weight(face.weight.as_deref())
                .unwrap_or(fontdb::Weight::NORMAL)
                .0;
            let weight_end = face
                .weight
                .as_deref()
                .and_then(|raw| raw.split_whitespace().nth(1))
                .and_then(|raw| parse_font_face_weight(Some(raw)))
                .map_or(weight, |weight| weight.0);
            faces
                .entry(family.to_ascii_lowercase())
                .or_default()
                .push(PriorityFontFace {
                    index,
                    stretch: parse_font_face_stretch(face.stretch.as_deref())
                        .unwrap_or(fontdb::Stretch::Normal) as i32,
                    style: parse_font_face_style(face.style.as_deref())
                        .unwrap_or(fontdb::Style::Normal),
                    weight: (weight, weight_end),
                    unicode_ranges: face
                        .unicode_range
                        .as_deref()
                        .and_then(crate::css::font_face::parse_unicode_ranges_checked)
                        .unwrap_or_default(),
                });
        }

        let mut cache = Self {
            families: faces,
            declarations: doc.stylesheet.font_faces.clone(),
            nodes: HashMap::new(),
            references: vec![0; doc.stylesheet.font_faces.len()],
        };
        cache.collect(
            &doc.root,
            false,
            None,
            &mut Vec::new(),
            Rect::new(doc.scroll_x, doc.scroll_y, doc.viewport_w, doc.viewport_h),
        );
        cache
    }

    fn collect(
        &mut self,
        node: &WebCore,
        inherited_visible: bool,
        parent: Option<u32>,
        path: &mut Vec<(bool, usize)>,
        viewport: Rect,
    ) {
        if node.used_display() == Display::None {
            return;
        }
        let rect = node.layout.border_rect;
        let visible = if rect.w > 0.0 && rect.h > 0.0 {
            rect.x < viewport.right()
                && rect.right() > viewport.x
                && rect.y < viewport.bottom()
                && rect.bottom() > viewport.y
        } else {
            inherited_visible
        };
        let faces = priority_node_demand(node, visible, &self.families);
        for index in &faces {
            self.references[*index] += 1;
        }
        self.nodes.insert(
            node.node_id,
            NodeFontDemand {
                path: path.clone(),
                parent,
                visible,
                aggregate_text: node.style.first_line_style.is_some()
                    || node.style.first_letter_style.is_some(),
                faces,
            },
        );
        if let Some(shadow) = &node.shadow_root {
            for (index, child) in shadow.children.iter().enumerate() {
                path.push((true, index));
                self.collect(child, visible, Some(node.node_id), path, viewport);
                path.pop();
            }
        }
        for (index, child) in node.children.iter().enumerate() {
            path.push((false, index));
            self.collect(child, visible, Some(node.node_id), path, viewport);
            path.pop();
        }
    }

    fn refresh_nodes(&mut self, doc: &Document, since: u64) -> bool {
        let mut changed = HashSet::new();
        for (&id, &generation) in &doc.font_usage_changed_nodes {
            if generation <= since {
                continue;
            }
            let Some(cached) = self.nodes.get(&id) else {
                return false;
            };
            changed.insert(id);
            let mut parent = cached.parent;
            while let Some(id) = parent {
                let Some(ancestor) = self.nodes.get(&id) else {
                    return false;
                };
                if ancestor.aggregate_text {
                    changed.insert(id);
                }
                parent = ancestor.parent;
            }
        }
        for id in changed {
            let cached = &self.nodes[&id];
            let mut node = &doc.root;
            for &(shadow, index) in &cached.path {
                let children = if shadow {
                    let Some(root) = &node.shadow_root else {
                        return false;
                    };
                    &root.children
                } else {
                    &node.children
                };
                let Some(child) = children.get(index) else {
                    return false;
                };
                node = child;
            }
            if node.node_id != id {
                return false;
            }
            let faces = priority_node_demand(node, cached.visible, &self.families);
            for index in &cached.faces {
                self.references[*index] -= 1;
            }
            for index in &faces {
                self.references[*index] += 1;
            }
            self.nodes.get_mut(&id).unwrap().faces = faces;
        }
        true
    }

    fn requests(&self) -> HashSet<crate::css::FontFaceDecl> {
        self.references
            .iter()
            .enumerate()
            .filter(|(_, count)| **count != 0)
            .map(|(index, _)| self.declarations[index].clone())
            .collect()
    }
}

#[cfg(test)]
fn visible_font_face_demand(doc: &Document) -> HashSet<crate::css::FontFaceDecl> {
    VisibleFontDemandCache::build(doc).requests()
}

fn inline_items_max_content_advance(items: &[inline_layout::InlineItem], indent: f32) -> f32 {
    inline_items_max_content_with_continuations(items, indent, None)
}

fn inline_items_max_content_with_continuations(items: &[inline_layout::InlineItem], indent: f32,
    continuations: Option<&inline_layout::InlineContinuationPlan>) -> f32 {
    let mut max_width = 0.0f32;
    let mut line_width = 0.0f32;
    let mut trailing_collapsible_space = 0.0f32;
    let mut line_has_content = false;

    for (index, item) in items.iter().enumerate() {
        if item.is_forced_break() {
            max_width = max_width.max((line_width - trailing_collapsible_space).max(0.0)
                + continuations.map_or(0.0, |plan| plan.trailing(index)));
            line_width = continuations.map_or(0.0, |plan| plan.leading(index + 1));
            trailing_collapsible_space = 0.0;
            line_has_content = false;
            continue;
        }
        if item.is_space {
            if line_has_content {
                line_width += item.advance;
                trailing_collapsible_space += item.advance;
            }
            continue;
        }
        line_width += item.advance_at(line_width + indent);
        trailing_collapsible_space = 0.0;
        line_has_content = true;
    }

    max_width.max((line_width - trailing_collapsible_space).max(0.0))
}

fn inline_items_min_content_advance(items: &[inline_layout::InlineItem]) -> f32 {
    inline_items_min_content_with_continuations(items, None)
}

fn inline_items_min_content_with_continuations(items: &[inline_layout::InlineItem],
    continuations: Option<&inline_layout::InlineContinuationPlan>) -> f32 {
    let mut max_width = 0.0f32;
    let mut segment_width = 0.0f32;
    let mut hanging_break = false;

    for (index, item) in items.iter().enumerate() {
        if item.is_forced_break() {
            max_width = max_width.max(segment_width + continuations.map_or(0.0, |plan| plan.trailing(index)));
            segment_width = continuations.map_or(0.0, |plan| plan.leading(index + 1));
            hanging_break = false;
            continue;
        }

        if item.hang_at_line_end {
            // Preserve the word's intrinsic width for any closing inline
            // edge, but not for the next word, even in a separate text node.
            hanging_break = true;
            continue;
        }

        if hanging_break && !item.inline_box_end {
            max_width = max_width.max(segment_width + continuations.map_or(0.0, |plan| plan.trailing(index)));
            segment_width = continuations.map_or(0.0, |plan| plan.leading(index));
            hanging_break = false;
        }

        if item.is_space && item.breakable {
            max_width = max_width.max(segment_width + continuations.map_or(0.0, |plan| plan.trailing(index)));
            segment_width = continuations.map_or(0.0, |plan| plan.leading(index + 1));
            continue;
        }

        if (item.breakable || item.emergency_break == inline_layout::EmergencyBreak::MinContent)
            && segment_width > 0.0
        {
            max_width = max_width.max(segment_width + continuations.map_or(0.0, |plan| plan.trailing(index)));
            segment_width = continuations.map_or(0.0, |plan| plan.leading(index));
        }

        segment_width += item.advance_at(segment_width);

        if item.break_after
            || (item.breakable && matches!(item.kind, inline_layout::InlineItemKind::Atomic { .. }))
        {
            max_width = max_width.max(segment_width + continuations.map_or(0.0, |plan| plan.trailing(index + 1)));
            segment_width = continuations.map_or(0.0, |plan| plan.leading(index + 1));
        }
    }

    max_width.max(segment_width)
}

fn shape_exclusion_x(
    shape: &FloatShape,
    rect: Rect,
    margin: f32,
    y: f32,
    line_h: f32,
) -> (f32, f32) {
    let line_top = (y - rect.y).max(0.0);
    let line_bottom = (y + line_h - rect.y).min(rect.h);
    let empty = (rect.x + rect.w, rect.x);
    if line_bottom <= line_top {
        return empty;
    }
    match *shape {
        FloatShape::Circle { cx, cy, r } => {
            ellipse_exclusion_x(rect, cx, cy, r, r, margin, cy.clamp(line_top, line_bottom))
        }
        FloatShape::Ellipse { cx, cy, rx, ry } => ellipse_exclusion_x(
            rect,
            cx,
            cy,
            rx,
            ry,
            margin,
            cy.clamp(line_top, line_bottom),
        ),
        FloatShape::Inset {
            top,
            right,
            bottom,
            left,
        } => {
            let shape_top = top - margin;
            let shape_bottom = rect.h - bottom + margin;
            if line_bottom <= shape_top || line_top >= shape_bottom {
                empty
            } else {
                (
                    rect.x + (left - margin).max(0.0),
                    rect.x + rect.w - (right - margin).max(0.0),
                )
            }
        }
        FloatShape::RoundedBox {
            rect: box_rect,
            rx,
            ry,
        } => rounded_box_exclusion_x(rect, box_rect, rx, ry, margin, line_top, line_bottom),
        FloatShape::Polygon(ref points) => {
            polygon_exclusion_x(rect, margin, points, line_top, line_bottom)
        }
    }
}

fn rounded_box_exclusion_x(
    float_rect: Rect,
    box_rect: Rect,
    rx: [f32; 4],
    ry: [f32; 4],
    margin: f32,
    line_top: f32,
    line_bottom: f32,
) -> (f32, f32) {
    let shape = Rect::new(
        box_rect.x - margin,
        box_rect.y - margin,
        box_rect.w + 2.0 * margin,
        box_rect.h + 2.0 * margin,
    );
    let top = line_top.max(shape.y);
    let bottom = line_bottom.min(shape.y + shape.h);
    if top >= bottom || shape.w <= 0.0 {
        return (float_rect.x + float_rect.w, float_rect.x);
    }
    let rx = rx.map(|radius| radius + margin);
    let ry = ry.map(|radius| radius + margin);
    let (rx, ry) = crate::types::reduce_shape_box_radii(shape.w, shape.h, rx, ry);
    let mut left = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    for y in [
        top,
        bottom,
        shape.y + ry[0],
        shape.y + ry[1],
        shape.y + shape.h - ry[2],
        shape.y + shape.h - ry[3],
    ] {
        if y < top || y > bottom {
            continue;
        }
        let edge_inset =
            |top_radius: f32, top_height: f32, bottom_radius: f32, bottom_height: f32| {
                if top_height > 0.0 && y < shape.y + top_height {
                    let unit = ((shape.y + top_height - y) / top_height).clamp(0.0, 1.0);
                    top_radius * (1.0 - (1.0 - unit * unit).sqrt())
                } else if bottom_height > 0.0 && y > shape.y + shape.h - bottom_height {
                    let unit =
                        ((y - (shape.y + shape.h - bottom_height)) / bottom_height).clamp(0.0, 1.0);
                    bottom_radius * (1.0 - (1.0 - unit * unit).sqrt())
                } else {
                    0.0
                }
            };
        left = left.min(shape.x + edge_inset(rx[0], ry[0], rx[3], ry[3]));
        right = right.max(shape.x + shape.w - edge_inset(rx[1], ry[1], rx[2], ry[2]));
    }
    (
        float_rect.x + left.clamp(0.0, float_rect.w),
        float_rect.x + right.clamp(0.0, float_rect.w),
    )
}

fn ellipse_exclusion_x(
    rect: Rect,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    margin: f32,
    sample_y: f32,
) -> (f32, f32) {
    let rx = (rx + margin).max(0.0);
    let ry = (ry + margin).max(0.0);
    if rx <= 0.0 || ry <= 0.0 {
        return (rect.x, rect.x);
    }
    let dy = (sample_y - cy).abs();
    if dy >= ry {
        return (rect.x + rect.w, rect.x);
    }
    let half = rx * (1.0 - (dy / ry).powi(2)).sqrt();
    (rect.x + cx - half, rect.x + cx + half)
}

fn parse_float_shape(
    engine: &LayoutEngine,
    font_px: f32,
    value: &str,
    width: f32,
    height: f32,
    reference: Option<FloatShapeReference>,
) -> Option<FloatShape> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("none") || value.is_empty() {
        return None;
    }
    let tokens = crate::css::value_parse::split_css_values(value);
    let shape = tokens
        .iter()
        .find(|token| crate::css::shape::shape_box_kind(token).is_none())
        .map(String::as_str);
    let reference = reference.unwrap_or(FloatShapeReference {
        rect: Rect::new(0.0, 0.0, width, height),
        rx: [0.0; 4],
        ry: [0.0; 4],
    });
    let Some(value) = shape else {
        return Some(FloatShape::RoundedBox {
            rect: reference.rect,
            rx: reference.rx,
            ry: reference.ry,
        });
    };
    let box_rect = reference.rect;
    let lower = value.to_ascii_lowercase();
    let parsed = if lower.starts_with("circle(") && value.ends_with(')') {
        parse_circle_shape(
            engine,
            font_px,
            &value["circle(".len()..value.len() - 1],
            box_rect.w,
            box_rect.h,
        )
    } else if lower.starts_with("ellipse(") && value.ends_with(')') {
        parse_ellipse_shape(
            engine,
            font_px,
            &value["ellipse(".len()..value.len() - 1],
            box_rect.w,
            box_rect.h,
        )
    } else if lower.starts_with("inset(") && value.ends_with(')') {
        parse_inset_shape(
            engine,
            font_px,
            &value["inset(".len()..value.len() - 1],
            box_rect.w,
            box_rect.h,
        )
    } else if lower.starts_with("polygon(") && value.ends_with(')') {
        parse_polygon_shape(
            engine,
            font_px,
            &value["polygon(".len()..value.len() - 1],
            box_rect.w,
            box_rect.h,
        )
    } else {
        None
    }?;
    Some(match parsed {
        FloatShape::Circle { cx, cy, r } => FloatShape::Circle {
            cx: cx + box_rect.x,
            cy: cy + box_rect.y,
            r,
        },
        FloatShape::Ellipse { cx, cy, rx, ry } => FloatShape::Ellipse {
            cx: cx + box_rect.x,
            cy: cy + box_rect.y,
            rx,
            ry,
        },
        FloatShape::Inset {
            top,
            right,
            bottom,
            left,
        } => FloatShape::Inset {
            top: top + box_rect.y,
            right: right + width - box_rect.x - box_rect.w,
            bottom: bottom + height - box_rect.y - box_rect.h,
            left: left + box_rect.x,
        },
        FloatShape::Polygon(points) => FloatShape::Polygon(
            points
                .into_iter()
                .map(|(x, y)| (x + box_rect.x, y + box_rect.y))
                .collect(),
        ),
        FloatShape::RoundedBox { rect, rx, ry } => FloatShape::RoundedBox {
            rect: Rect::new(rect.x + box_rect.x, rect.y + box_rect.y, rect.w, rect.h),
            rx,
            ry,
        },
    })
}

fn parse_circle_shape(
    engine: &LayoutEngine,
    font_px: f32,
    inner: &str,
    width: f32,
    height: f32,
) -> Option<FloatShape> {
    let (radius_part, position_part) = crate::css::shape::split_shape_at(inner);
    let (cx, cy) = parse_shape_position(engine, font_px, position_part, width, height)?;
    let nearest_x = cx.abs().min((width - cx).abs());
    let nearest_y = cy.abs().min((height - cy).abs());
    let farthest_x = cx.abs().max((width - cx).abs());
    let farthest_y = cy.abs().max((height - cy).abs());
    let nearest_side = nearest_x.min(nearest_y);
    let farthest_side = farthest_x.max(farthest_y);
    let nearest_corner = nearest_x.hypot(nearest_y);
    let farthest_corner = farthest_x.hypot(farthest_y);
    let radius = radius_part.map(|value| value.trim().to_ascii_lowercase());
    let r = match radius.as_deref() {
        None | Some("closest-side") => nearest_side,
        Some("farthest-side") => farthest_side,
        Some("closest-corner") => nearest_corner,
        Some("farthest-corner") => farthest_corner,
        Some(value) => resolve_shape_len(
            engine,
            font_px,
            value,
            width.hypot(height) / std::f32::consts::SQRT_2,
        )?,
    };
    (r >= 0.0).then_some(FloatShape::Circle { cx, cy, r })
}

fn parse_ellipse_shape(
    engine: &LayoutEngine,
    font_px: f32,
    inner: &str,
    width: f32,
    height: f32,
) -> Option<FloatShape> {
    let (radii_part, position_part) = crate::css::shape::split_shape_at(inner);
    let (cx, cy) = parse_shape_position(engine, font_px, position_part, width, height)?;
    let nearest_x = cx.abs().min((width - cx).abs());
    let nearest_y = cy.abs().min((height - cy).abs());
    let farthest_x = cx.abs().max((width - cx).abs());
    let farthest_y = cy.abs().max((height - cy).abs());
    let radii = crate::css::split_css_shorthand_values(radii_part.unwrap_or(""));
    if radii.len() > 2 {
        return None;
    }
    let lower_radii: Vec<String> = radii
        .iter()
        .map(|value| value.to_ascii_lowercase())
        .collect();
    let first = lower_radii.first().map(String::as_str);
    let second = lower_radii.get(1).map(String::as_str);
    let (rx, ry) = match (first, second) {
        (None | Some("closest-side"), None) => (nearest_x, nearest_y),
        (Some("farthest-side"), None) => (farthest_x, farthest_y),
        (Some("closest-corner"), None) | (Some("farthest-corner"), None) => {
            let farthest = first == Some("farthest-corner");
            let base_rx = if farthest { farthest_x } else { nearest_x };
            let base_ry = if farthest { farthest_y } else { nearest_y };
            (
                base_rx * std::f32::consts::SQRT_2,
                base_ry * std::f32::consts::SQRT_2,
            )
        }
        (Some(x), Some(y)) => (
            resolve_shape_len(engine, font_px, x, width)?,
            resolve_shape_len(engine, font_px, y, height)?,
        ),
        _ => return None,
    };
    (rx >= 0.0 && ry >= 0.0).then_some(FloatShape::Ellipse { cx, cy, rx, ry })
}

fn parse_inset_shape(
    engine: &LayoutEngine,
    font_px: f32,
    inner: &str,
    width: f32,
    height: f32,
) -> Option<FloatShape> {
    let tokens = crate::css::split_css_shorthand_values(inner);
    let inset_count = tokens
        .iter()
        .position(|token| token.eq_ignore_ascii_case("round"))
        .unwrap_or(tokens.len());
    if inset_count == 0 || inset_count > 4 {
        return None;
    }
    let inset_tokens = &tokens[..inset_count];
    let top_token = inset_tokens[0].as_str();
    let right_token = inset_tokens.get(1).map(String::as_str).unwrap_or(top_token);
    let bottom_token = inset_tokens.get(2).map(String::as_str).unwrap_or(top_token);
    let left_token = inset_tokens
        .get(3)
        .map(String::as_str)
        .unwrap_or(right_token);
    let top = resolve_shape_len(engine, font_px, top_token, height)?;
    let right = resolve_shape_len(engine, font_px, right_token, width)?;
    let bottom = resolve_shape_len(engine, font_px, bottom_token, height)?;
    let left = resolve_shape_len(engine, font_px, left_token, width)?;
    if inset_count == tokens.len() {
        return Some(FloatShape::Inset {
            top,
            right,
            bottom,
            left,
        });
    }
    let radii = tokens.get(inset_count + 1..)?.join(" ");
    let (horizontal, vertical) = crate::css::property_defs::parse_shape_round_radii(&radii)?;
    let rect = Rect::new(
        left,
        top,
        (width - left - right).max(0.0),
        (height - top - bottom).max(0.0),
    );
    let rx = horizontal.map(|radius| engine.res_len(&radius, font_px, rect.w, engine.root_font_px));
    let ry = vertical.map(|radius| engine.res_len(&radius, font_px, rect.h, engine.root_font_px));
    let (rx, ry) = crate::types::reduce_shape_box_radii(rect.w, rect.h, rx, ry);
    Some(FloatShape::RoundedBox { rect, rx, ry })
}

fn parse_polygon_shape(
    engine: &LayoutEngine,
    font_px: f32,
    inner: &str,
    width: f32,
    height: f32,
) -> Option<FloatShape> {
    let mut points = Vec::new();
    for (index, raw) in crate::css::value_parse::split_top_level_commas(inner)
        .into_iter()
        .enumerate()
    {
        let part = raw.trim();
        if part.is_empty() {
            return None;
        }
        let coords = crate::css::split_css_shorthand_values(part);
        let start = if index == 0
            && coords.first().is_some_and(|v| {
                v.eq_ignore_ascii_case("evenodd") || v.eq_ignore_ascii_case("nonzero")
            }) {
            1
        } else {
            0
        };
        if index == 0 && coords.len() == 1 && start == 1 {
            continue;
        }
        if coords.len() != start + 2 {
            return None;
        }
        let x = resolve_shape_len(engine, font_px, &coords[start], width)?;
        let y = resolve_shape_len(engine, font_px, &coords[start + 1], height)?;
        points.push((x, y));
    }
    if points.len() >= 3 {
        Some(FloatShape::Polygon(points))
    } else {
        None
    }
}

fn polygon_exclusion_x(
    rect: Rect,
    margin: f32,
    points: &[(f32, f32)],
    line_top: f32,
    line_bottom: f32,
) -> (f32, f32) {
    if margin > 0.0 {
        return polygon_margin_exclusion_x(rect, margin, points, line_top, line_bottom);
    }
    let mut left = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    for i in 0..points.len() {
        let (x1, y1) = points[i];
        let (x2, y2) = points[(i + 1) % points.len()];
        let top = line_top.max(y1.min(y2));
        let bottom = line_bottom.min(y1.max(y2));
        if top > bottom {
            continue;
        }
        let (edge_left, edge_right) = if y1 == y2 {
            (x1.min(x2), x1.max(x2))
        } else {
            let at_top = x1 + (x2 - x1) * (top - y1) / (y2 - y1);
            let at_bottom = x1 + (x2 - x1) * (bottom - y1) / (y2 - y1);
            (at_top.min(at_bottom), at_top.max(at_bottom))
        };
        left = left.min(edge_left);
        right = right.max(edge_right);
    }
    if !left.is_finite() {
        return (rect.x + rect.w, rect.x);
    }
    (
        rect.x + (left - margin).clamp(0.0, rect.w),
        rect.x + (right + margin).clamp(0.0, rect.w),
    )
}

fn polygon_margin_exclusion_x(
    rect: Rect,
    margin: f32,
    points: &[(f32, f32)],
    line_top: f32,
    line_bottom: f32,
) -> (f32, f32) {
    let mut left = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    let margin_squared = margin * margin;
    for i in 0..points.len() {
        let (x1, y1) = points[i];
        let (x2, y2) = points[(i + 1) % points.len()];
        if y1.min(y2) > line_bottom + margin || y1.max(y2) < line_top - margin {
            continue;
        }
        let dx = x2 - x1;
        let dy = y2 - y1;
        let mut consider = |t: f32| {
            if !(0.0..=1.0).contains(&t) {
                return;
            }
            let x = x1 + dx * t;
            let y = y1 + dy * t;
            let distance = if y < line_top {
                line_top - y
            } else {
                (y - line_bottom).max(0.0)
            };
            if distance > margin {
                return;
            }
            let reach = (margin_squared - distance * distance).max(0.0).sqrt();
            left = left.min(x - reach);
            right = right.max(x + reach);
        };
        consider(0.0);
        consider(1.0);
        if dy != 0.0 {
            for y in [
                line_top - margin,
                line_top,
                line_bottom,
                line_bottom + margin,
            ] {
                consider((y - y1) / dy);
            }
            let length = dx.hypot(dy);
            if length > 0.0 {
                let offset = margin * dx.abs() / length;
                for y in [
                    line_top - offset,
                    line_top + offset,
                    line_bottom - offset,
                    line_bottom + offset,
                ] {
                    consider((y - y1) / dy);
                }
            }
        }
    }
    if !left.is_finite() {
        return (rect.x + rect.w, rect.x);
    }
    (
        rect.x + left.clamp(0.0, rect.w),
        rect.x + right.clamp(0.0, rect.w),
    )
}

fn parse_shape_position(
    engine: &LayoutEngine,
    font_px: f32,
    position: Option<&str>,
    width: f32,
    height: f32,
) -> Option<(f32, f32)> {
    let Some(position) = position else {
        return Some((width * 0.5, height * 0.5));
    };
    let (x, y) = crate::css::property_defs::parse_background_position_pair(position)?;
    Some((
        engine.res_len(&x, font_px, width, engine.root_font_px),
        engine.res_len(&y, font_px, height, engine.root_font_px),
    ))
}

fn resolve_shape_len(engine: &LayoutEngine, font_px: f32, token: &str, basis: f32) -> Option<f32> {
    let token = token.trim();
    if token.parse::<f32>().is_ok_and(|value| value != 0.0) {
        return None;
    }
    let length = crate::css::parse_length_checked(token)?;
    if length.is_auto() || length.is_none() || length.intrinsic().is_some() {
        return None;
    }
    Some(engine.res_len(&length, font_px, basis, engine.root_font_px))
}

/// Collect node_ids of elements that have hover-dependent styles.
fn collect_hover_sensitive(node: &WebCore, out: &mut std::collections::HashSet<u32>) {
    if node.style.hover_style.is_some() {
        out.insert(node.node_id);
    }
    for child in &node.children {
        collect_hover_sensitive(child, out);
    }
}

/// Walk the tree bottom-up: if any child is `layout_dirty`, mark the parent
/// dirty too.  Returns `true` if the node (or any descendant) is dirty.
#[cfg(test)]
mod fused_viewport_height_tests {
    use super::*;

    thread_local! {
        static LEGACY: Cell<bool> = const { Cell::new(false) };
        static VISITS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn legacy_enabled() -> bool { LEGACY.with(Cell::get) }
    pub(super) fn record_visit() { VISITS.with(|count| count.set(count.get() + 1)); }

    fn reference<R>(legacy: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore { fn drop(&mut self) { LEGACY.with(|flag| flag.set(self.0)); } }
        let _restore = Restore(LEGACY.with(|flag| flag.replace(legacy)));
        run()
    }

    fn flags(node: &WebCore, out: &mut Vec<(u32, bool, bool, bool, bool, u32, usize)>) {
        out.push((node.node_id, node.layout.layout_dirty, node.layout.intrinsic_dirty,
            node.has_dirty_descendant, node.has_dirty_layout_descendant,
            node.layout.cached_intrinsic_w.get().to_bits(), node.layout.line_cache.len()));
        for child in &node.children { flags(child, out); }
        if let Some(shadow) = &node.shadow_root {
            for child in &shadow.children { flags(child, out); }
        }
    }

    fn snapshot(node: &WebCore) -> Vec<(u32, bool, bool, bool, bool, u32, usize)> {
        let mut out = Vec::new();
        flags(node, &mut out);
        out
    }

    #[test]
    fn fractional_height_media_resize_uses_previous_cascade_height() {
        let mut doc = crate::parse_html("<style>body{margin:0}#marker{height:10px}@media(min-height:300.25px){#marker{height:30px}}</style><div id=marker></div>");
        let mut engine = LayoutEngine::new();
        for height in [300.0, 300.5, 300.75, 300.0, 300.125, 300.25] {
            engine.viewport_h = height;
            engine.layout(&mut doc, 768.0);
            let marker = crate::dom::query_selector(&doc.root, "#marker").unwrap();
            assert_eq!(marker.layout.content_rect.h, if height >= 300.25 { 30.0 } else { 10.0 },
                "viewport height={height}");
        }
    }

    #[test]
    fn fused_viewport_height_flags_match_old_sequence_with_half_the_visits() {
        for mask in 0..16 {
            let mut node = WebCore::new("main");
            node.node_id = 1;
            node.layout.layout_dirty = false;
            node.layout.intrinsic_dirty = false;
            node.layout.cached_intrinsic_w.set(42.0);
            for id in 2..258 {
                let mut child = WebCore::new("div");
                child.node_id = id;
                child.layout.layout_dirty = id == 2 && mask & 1 != 0;
                child.layout.intrinsic_dirty = id == 2 && mask & 2 != 0;
                child.has_dirty_descendant = id == 2 && mask & 4 != 0;
                child.has_dirty_layout_descendant = id == 2 && mask & 8 != 0;
                child.layout.cached_intrinsic_w.set(73.0);
                child.layout.line_cache.push(crate::types::LayoutLine::default());
                node.children.push(child);
            }
            let mut expected = node.clone();
            VISITS.with(|count| count.set(0));
            let old_dirty = propagate_dirty(&mut expected);
            mark_viewport_height_dirty(&mut expected);
            let old_visits = VISITS.with(Cell::get);
            VISITS.with(|count| count.set(0));
            assert_eq!(propagate_dirty_with_height_invalidation(&mut node, true), old_dirty);
            let visits = VISITS.with(Cell::get);
            assert_eq!(snapshot(&node), snapshot(&expected), "mask={mask}");
            assert_eq!(visits, 257);
            assert_eq!(old_visits, visits * 2);
        }
    }

    #[test]
    fn fused_viewport_height_shadow_and_projected_flags_keep_old_sequence() {
        for projected in [false, true] {
            let mut doc = crate::parse_html("<main><div id=host><span>Light</span></div></main>");
            let host = doc.get_element_by_id("host").unwrap();
            if projected {
                doc.find_webcore_mut(host).unwrap().data.insert(crate::types::PROJECTED_SLOT_MARKER.into(), "1".into());
            } else {
                doc.find_webcore_mut(host).unwrap().attach_shadow(ShadowMode::Open,
                    "<div><slot></slot><span>Shadow</span></div>");
                resolve_all_slots(&mut doc.root, 320.0, 200.0);
            }
            let mut has_projected = false;
            let shadow = has_shadow_roots_with_projection_check(&doc.root, &mut has_projected);
            assert_eq!(shadow, has_shadow_roots(&doc.root));
            assert!(shadow || has_projected);
            let mut expected = doc.root.clone();
            propagate_dirty(&mut expected);
            mark_viewport_height_dirty(&mut expected);
            VISITS.with(|count| count.set(0));
            if !shadow && !has_projected {
                propagate_dirty_with_height_invalidation(&mut doc.root, true);
            } else {
                propagate_dirty(&mut doc.root);
                mark_viewport_height_dirty(&mut doc.root);
            }
            assert_eq!(snapshot(&doc.root), snapshot(&expected));
            assert!(VISITS.with(Cell::get) > 0);
        }
    }

    #[derive(Default, Debug, PartialEq)]
    struct Geometry {
        styles: Vec<(String, String, std::sync::Arc<ComputedStyle>, usize)>,
        boxes: Vec<String>,
    }

    fn geometry(node: &WebCore, out: &mut Geometry) {
        out.styles.push((node.tag.clone(), node.text.to_string(), node.style.clone(), node.children.len()));
        out.boxes.push(format!("{:?}", (node.layout.content_rect, node.layout.padding_rect,
            node.layout.border_rect, node.layout.margin_rect, node.layout.baseline,
            node.layout.scroll_width, node.layout.scroll_height, &node.layout.box_fragments)));
        for line in &node.layout.line_cache {
            out.boxes.push(format!("{:?}", (line.text_start, line.text_length, line.x, line.y,
                line.width, line.height, line.ascent, line.descent, &line.char_x, &line.visual_segments)));
        }
        for child in node.effective_children().iter() { geometry(child, out); }
    }

    fn run(legacy: bool, scale: f32, tiled: bool, shadow: bool) -> Vec<(Geometry, Vec<u8>, usize)> {
        reference(legacy, || {
            let source = "<!doctype html><style>html{scrollbar-width:none;height:100%}body{margin:0;height:100%;background:white;font:14px/18px 'Rune Cache Fixture'}#percent{height:25%;background:#dbe9db}#vh{height:12vh;background:#ead9e2}.flex{display:flex;height:18vh}.flex>div{flex:1;min-width:0}.grid{display:grid;grid-template-columns:1fr 2fr;height:15vh}.grid>div{min-width:0}table{border-collapse:collapse;width:100%;height:16vh}td{border:1px solid #496782;padding:2px}#fixed{position:fixed;right:3vw;bottom:2vh;width:40px;height:5vh;background:#ba4f62}#sticky{position:sticky;top:2vh;height:20px;background:#629887}#tail{height:500px}</style><div id=percent>Percentage</div><div id=vh>Viewport</div><div class=flex><div>First words</div><div>Second words</div></div><div class=grid><div>Grid alpha</div><div>Grid beta</div></div><table><tr><td>Table alpha</td><td>Table beta</td></tr></table><div id=host><span>Host words</span></div><div id=sticky>Sticky</div><div id=fixed></div><div id=tail></div>";
            let mut renderer = crate::Renderer::from_font_system(inline_layout::cache_test_font_system(false));
            renderer.use_tiles = tiled;
            renderer.set_retained_pictures_native(false);
            renderer.set_retained_pictures_software(false);
            let mut doc = crate::parse_html(source);
            if shadow {
                let host = doc.get_element_by_id("host").unwrap();
                doc.find_webcore_mut(host).unwrap().attach_shadow(ShadowMode::Open,
                    "<div style='height:10vh;background:#d9e1eb'><slot></slot></div>");
            }
            let mut frame = crate::frame::EngineFrame::new(doc, 320.0, 240.0);
            frame.engine.font_system = Some(&mut renderer.font_system);
            frame.set_device_pixel_ratio(scale);
            let mut out = Vec::new();
            for (width, height) in [(320.0, 240.0), (320.0, 360.0), (400.0, 280.0),
                (400.0, 420.0), (280.0, 220.0)] {
                frame.set_viewport(width, height);
                VISITS.with(|count| count.set(0));
                frame.update_frame();
                let visits = VISITS.with(Cell::get);
                let mut snapshot = Geometry::default();
                geometry(&frame.doc.root, &mut snapshot);
                let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (height * scale) as u32).unwrap();
                renderer.invalidate_display_list();
                renderer.tile_manager.invalidate_all();
                renderer.render_in_viewport(&mut frame.doc, &mut pixels, scale, Some((width, height)));
                out.push((snapshot, pixels.data().to_vec(), visits));
            }
            out
        })
    }

    #[test]
    fn fused_viewport_height_resize_geometry_and_pixels_match_legacy_at_each_dpr() {
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                for shadow in [false, true] {
                    let actual = run(false, scale, tiled, shadow);
                    let expected = run(true, scale, tiled, shadow);
                    for (pass, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                        assert_eq!(actual.0, expected.0, "pass={pass} DPR={scale} tiled={tiled} shadow={shadow}");
                        assert_eq!(actual.1.len(), expected.1.len());
                        assert!(actual.1 == expected.1, "first differing RGBA pixel {:?}: pass={pass} DPR={scale} tiled={tiled} shadow={shadow}",
                            actual.1.chunks_exact(4).zip(expected.1.chunks_exact(4)).enumerate().find(|(_, (a,b))| a != b));
                        if shadow || pass == 0 { assert_eq!(actual.2, expected.2); }
                        else { assert!(actual.2 > 0 && actual.2 < expected.2, "height invalidation must eliminate a traversal: {} vs {}", actual.2, expected.2); }
                    }
                }
            }
        }
    }
}

fn propagate_dirty(node: &mut WebCore) -> bool {
    propagate_dirty_with_height_invalidation(node, false)
}

fn propagate_dirty_with_height_invalidation(node: &mut WebCore, height_changed: bool) -> bool {
    propagate_dirty_with_image_context(node, height_changed, None)
}

fn propagate_dirty_with_image_context(
    node: &mut WebCore, height_changed: bool, image_quirks: Option<bool>,
) -> bool {
    #[cfg(test)]
    crate::frame::inset_animation_work_tests::table_trace("propagate-before", node, None,
        || serde_json::json!({"height_changed": height_changed}));
    #[cfg(test)]
    crate::frame::inset_animation_work_tests::record("dirty-visit", node.node_id);
    #[cfg(test)]
    fused_viewport_height_tests::record_visit();
    if node.tag == "img" && let Some(quirks) = image_quirks {
        let flow = node.html_image_alternative_text().is_some() && !(quirks
            && (node.image_width > 0 || node.image_height > 0
                || !node.style.width.is_auto() || !node.style.height.is_auto()
                || ["width", "height"].iter().any(|key| node.attributes.get(key)
                    .and_then(|value| crate::html::parse_html_dimension(value)).is_some())));
        if node.layout.html_image_alt_flow != flow {
            node.layout.html_image_alt_flow = flow;
            node.layout.layout_dirty = true;
            node.layout.intrinsic_dirty = true;
            node.layout.authored_inline_runs = None;
        }
    }
    let mut child_dirty = false;
    for child in node.effective_children_mut() {
        if propagate_dirty_with_image_context(child, height_changed, image_quirks) {
            child_dirty = true;
        }
    }

    if node.layout.layout_dirty
        || child_dirty
        || node.has_dirty_descendant
        || node.has_dirty_layout_descendant
    {
        // Invalidate intrinsic width cache — a dirty descendant means our
        // intrinsic size may have changed (needed by flex/grid/table parents).
        node.layout.cached_intrinsic_w.set(f32::NAN);
        node.layout.intrinsic_dirty = true;
    }

    if child_dirty {
        node.layout.layout_dirty = true;
        node.has_dirty_layout_descendant = true;
    }
    // Return pre-height dirtiness so intrinsic-cache propagation remains
    // identical to the original propagate-then-mark sequence.
    let dirty = node.layout.layout_dirty;
    if height_changed {
        node.layout.layout_dirty = true;
        node.layout.intrinsic_dirty = true;
        node.has_dirty_layout_descendant = true;
    }
    #[cfg(test)]
    crate::frame::inset_animation_work_tests::table_trace("propagate-after", node, None,
        || serde_json::json!({"height_changed": height_changed, "child_dirty": child_dirty}));
    dirty
}

fn mark_viewport_height_dirty(node: &mut WebCore) {
    #[cfg(test)]
    fused_viewport_height_tests::record_visit();
    node.layout.layout_dirty = true;
    node.layout.intrinsic_dirty = true;
    node.has_dirty_layout_descendant = true;
    for child in &mut node.children { mark_viewport_height_dirty(child); }
}

// ─── Resolved box model ───────────────────────────────────────────────────────

#[derive(Debug, Default, Clone, Copy)]
pub struct ResolvedBox {
    pub margin_top: f32,
    pub margin_right: f32,
    pub margin_bottom: f32,
    pub margin_left: f32,

    pub padding_top: f32,
    pub padding_right: f32,
    pub padding_bottom: f32,
    pub padding_left: f32,

    pub border_top: f32,
    pub border_right: f32,
    pub border_bottom: f32,
    pub border_left: f32,

    pub content_width: Option<f32>, // None = auto
    pub content_height: Option<f32>,
    /// Contextual used-size floor; it does not change computed CSS height.
    pub minimum_content_height: f32,
}

impl ResolvedBox {
    pub(super) fn ratio_has_content_height_minimum(&self, node: &WebCore) -> bool {
        self.content_height.is_none()
            && node.style.aspect_ratio.is_some_and(|ratio| ratio > 0.0)
            // Out-of-flow boxes need an intrinsic contribution measured with
            // cyclic percentage heights unresolved, not their laid-out height.
            && !matches!(node.style.position, Position::Absolute | Position::Fixed)
            && node.style.min_height.is_auto()
            && !node.has_height_containment()
            && matches!(node.used_overflow().1, Overflow::Visible | Overflow::Clip)
    }

    pub(super) fn preferred_content_height(&self, style: &ComputedStyle, content_w: f32) -> Option<f32> {
        self.content_height.or_else(|| {
            style.aspect_ratio.filter(|ratio| *ratio > 0.0).map(|ratio| {
                if style.box_sizing == BoxSizing::BorderBox {
                    ((content_w + self.inner_h_space()) / ratio - self.inner_v_space()).max(0.0)
                } else {
                    content_w / ratio
                }
            })
        })
    }

    fn use_border_widths(&mut self, widths: [f32; 4], border_box: bool) {
        if border_box {
            self.content_width = self.content_width.map(|w|
                (w + self.border_left + self.border_right - widths[3] - widths[1]).max(0.0));
            self.content_height = self.content_height.map(|h|
                (h + self.border_top + self.border_bottom - widths[0] - widths[2]).max(0.0));
        }
        [self.border_top, self.border_right, self.border_bottom, self.border_left] = widths;
    }

    pub fn h_space(&self) -> f32 {
        self.margin_left
            + self.border_left
            + self.padding_left
            + self.padding_right
            + self.border_right
            + self.margin_right
    }
    pub fn v_space(&self) -> f32 {
        self.margin_top
            + self.border_top
            + self.padding_top
            + self.padding_bottom
            + self.border_bottom
            + self.margin_bottom
    }
    pub fn inner_h_space(&self) -> f32 {
        self.border_left + self.padding_left + self.padding_right + self.border_right
    }
    pub fn inner_v_space(&self) -> f32 {
        self.border_top + self.padding_top + self.padding_bottom + self.border_bottom
    }
}

pub fn resolve_box(
    style: &ComputedStyle,
    parent_font_px: f32,
    containing_w: f32,
    root_font_px: f32,
) -> ResolvedBox {
    resolve_box_vp(
        style,
        parent_font_px,
        containing_w,
        root_font_px,
        0.0,
        0.0,
        None,
    )
}

pub fn resolve_box_vp(
    style: &ComputedStyle,
    parent_font_px: f32,
    containing_w: f32,
    root_font_px: f32,
    viewport_w: f32,
    viewport_h: f32,
    containing_h: Option<f32>,
) -> ResolvedBox {
    resolve_box_vp_query(
        style,
        parent_font_px,
        containing_w,
        root_font_px,
        viewport_w,
        viewport_h,
        containing_h,
        QueryContainerSizes::default(),
        FontRelativeMetrics::default(),
    )
}

fn resolve_box_vp_query(
    style: &ComputedStyle,
    parent_font_px: f32,
    containing_w: f32,
    root_font_px: f32,
    viewport_w: f32,
    viewport_h: f32,
    containing_h: Option<f32>,
    query: QueryContainerSizes,
    fonts: FontRelativeMetrics,
) -> ResolvedBox {
    let res = |l: &CssLength| {
        l.resolve_font_query_vp(
            parent_font_px,
            containing_w,
            root_font_px,
            viewport_w,
            viewport_h,
            query,
            &fonts,
        )
    };
    let _font_px = style.font_size_px(parent_font_px, root_font_px);

    let pad_left = res(&style.padding_left).max(0.0);
    let pad_right = res(&style.padding_right).max(0.0);
    let pad_top = res(&style.padding_top).max(0.0);
    let pad_bottom = res(&style.padding_bottom).max(0.0);

    let border_left = if style.border_left_style != BorderStyle::None {
        res(&style.border_left_width)
    } else {
        0.0
    };
    let border_right = if style.border_right_style != BorderStyle::None {
        res(&style.border_right_width)
    } else {
        0.0
    };
    let border_top = if style.border_top_style != BorderStyle::None {
        res(&style.border_top_width)
    } else {
        0.0
    };
    let border_bottom = if style.border_bottom_style != BorderStyle::None {
        res(&style.border_bottom_width)
    } else {
        0.0
    };

    // ⛔ `width` and `height` DO NOT APPLY to a non-replaced inline box —
    // CSS 2.1 §10.2 and §10.5. An `<span style="width:100px;height:50px">`
    // is sized by its text, and this sized it 100x50; Chrome answers 8x18 for
    // the same markup.
    //
    // `inline-block`, `inline-flex` and the replaced elements are all
    // inline-LEVEL but do take a width, so the test is `display: inline`
    // exactly, not "is inline-level".
    let inline_ignores_size = style.display == Display::Inline;
    let content_width = if style.width.is_auto() || inline_ignores_size {
        None
    } else {
        let mut w = if style.width == CssLength::Stretch {
            containing_w
                - res(&style.margin_left)
                - res(&style.margin_right)
                - pad_left
                - pad_right
                - border_left
                - border_right
        } else {
            res(&style.width)
        }
        .max(0.0);
        // box-sizing: border-box — subtract padding + border from declared width
        if style.box_sizing == BoxSizing::BorderBox && style.width != CssLength::Stretch {
            w = (w - pad_left - pad_right - border_left - border_right).max(0.0);
        }
        Some(w)
    };

    // CSS 2.1 §10.5: percentage heights resolve against the containing block's height.
    // If the containing block's height is not explicitly set (containing_h is None),
    // percentage heights are treated as auto.
    let content_height = if style.height.is_auto() || inline_ignores_size {
        None
    } else if style.height.has_percentage() {
        match containing_h {
            Some(ch) => {
                let mut h = style
                    .height
                    .resolve_font_query_vp(
                        parent_font_px,
                        ch,
                        root_font_px,
                        viewport_w,
                        viewport_h,
                        query,
                        &fonts,
                    )
                    .max(0.0);
                if style.box_sizing == BoxSizing::BorderBox {
                    h = (h - pad_top - pad_bottom - border_top - border_bottom).max(0.0);
                }
                Some(h)
            }
            None => None, // percentage height with no explicit containing height → auto
        }
    } else {
        let mut h = res(&style.height).max(0.0);
        if style.box_sizing == BoxSizing::BorderBox {
            h = (h - pad_top - pad_bottom - border_top - border_bottom).max(0.0);
        }
        Some(h)
    };

    ResolvedBox {
        margin_top: res(&style.margin_top),
        margin_right: res(&style.margin_right),
        margin_bottom: res(&style.margin_bottom),
        margin_left: res(&style.margin_left),

        padding_top: pad_top,
        padding_right: pad_right,
        padding_bottom: pad_bottom,
        padding_left: pad_left,

        border_top,
        border_right,
        border_bottom,
        border_left,

        content_width,
        content_height,
        minimum_content_height: 0.0,
    }
}

// ─── Layout Engine ────────────────────────────────────────────────────────────

fn same_containing_height(previous: Option<f32>, current: Option<f32>) -> bool {
    match (previous, current) {
        (None, None) => true,
        (Some(a), Some(b)) => (a - b).abs() < 0.5,
        _ => false,
    }
}

fn same_box_sizing_context(node: &WebCore, constraints: &Constraints) -> bool {
    node.layout.last_forced_width == constraints.forced_width
        && node.layout.last_forced_height == constraints.forced_height
        && node.layout.last_independent_formatting_context
            == constraints.force_independent_formatting_context
        && node.layout.last_table_cell_measurement == constraints.table_cell_measurement
        && node.layout.last_width_was_auto == node.style.width.is_auto()
        && node.layout.last_height_was_auto == node.style.height.is_auto()
}

fn mark_root_font_length_dependencies(node: &mut WebCore) -> bool {
    let style = &node.style;
    let dependent = [
        &style.width, &style.height, &style.min_width, &style.max_width,
        &style.min_height, &style.max_height,
        &style.margin_left, &style.margin_right, &style.margin_top, &style.margin_bottom,
        &style.padding_left, &style.padding_right, &style.padding_top, &style.padding_bottom,
        &style.border_left_width, &style.border_right_width, &style.border_top_width, &style.border_bottom_width,
        &style.left, &style.right, &style.top, &style.bottom,
        &style.font_size, &style.line_height, &style.letter_spacing, &style.word_spacing,
        &style.text_indent, &style.flex_basis, &style.gap, &style.row_gap, &style.column_gap,
        &style.column_width, &style.border_spacing_h, &style.border_spacing_v, &style.cell_padding,
        &style.contain_intrinsic_width, &style.contain_intrinsic_height,
    ].iter().any(|length| length.has_root_font_relative())
        || crate::css::table_spacing::has_font_dependency(style);
    if dependent {
        node.layout.layout_dirty = true;
        node.layout.intrinsic_dirty = true;
        node.layout.paint_dirty = true;
    }
    let mut descendant = false;
    for child in &mut node.children {
        descendant |= mark_root_font_length_dependencies(child);
    }
    if let Some(shadow) = &mut node.shadow_root {
        for child in &mut shadow.children {
            descendant |= mark_root_font_length_dependencies(child);
        }
    }
    if descendant { node.has_dirty_layout_descendant = true; }
    dependent || descendant
}

#[cfg(test)]
#[test]
fn root_font_length_invalidation_preserves_independent_boxes() {
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(
        "<div id=dependent style='width:calc(2rch + 1px);font-size:20px'></div><div id=independent style='width:80px;font-size:20px'></div>"), 800.0, 300.0);
    frame.update_frame();
    crate::Document::walk_all_mut(&mut frame.doc.root, &mut |node| {
        node.layout.layout_dirty = false;
        node.layout.intrinsic_dirty = false;
        node.layout.paint_dirty = false;
        node.has_dirty_layout_descendant = false;
    });
    assert!(mark_root_font_length_dependencies(&mut frame.doc.root));
    let dependent = frame.doc.get_element_by_id("dependent").unwrap();
    let independent = frame.doc.get_element_by_id("independent").unwrap();
    assert!(frame.doc.find_webcore(dependent).unwrap().layout.layout_dirty);
    assert!(!frame.doc.find_webcore(independent).unwrap().layout.layout_dirty);
    assert!(frame.doc.root.has_dirty_layout_descendant);
}

fn remember_box_constraints(node: &mut WebCore, constraints: &Constraints) {
    node.layout.last_containing_width = constraints.available_width;
    node.layout.last_containing_height = constraints.available_height;
    node.layout.last_forced_width = constraints.forced_width;
    node.layout.last_forced_height = constraints.forced_height;
    node.layout.last_independent_formatting_context =
        constraints.force_independent_formatting_context;
    node.layout.last_table_cell_measurement = constraints.table_cell_measurement;
    node.layout.last_width_was_auto = node.style.width.is_auto();
    node.layout.last_height_was_auto = node.style.height.is_auto();
}

// Single-use continuation within one canonical layout transaction. This is not
// an authorization to reuse computed styles after callbacks or other mutations.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OwnerLayoutMode { FullCascade, Styles, GeometryOnly }

#[must_use]
pub(crate) struct LayoutInputs<'a> {
    viewport_width: f32,
    root_font_px: f32,
    fresh_base_cascade: bool,
    hover_reuses_geometry: bool,
    hover_geometry: Option<std::borrow::Cow<'a, HoverGeometrySnapshot>>,
    profile_hover_reuse: bool,
    scroll_anchor: Option<scroll_anchor::ViewportAnchor>,
    element_anchors: scroll_anchor::ElementAnchors,
    trace_start: Option<std::time::Instant>,
    cascade_profile_start: Option<std::time::Instant>,
    did_cascade: bool,
    hover_changed: bool,
    geometry_only: bool,
}

pub(crate) struct PreparedLayoutStyles<'a> {
    viewport_width: f32,
    root_font_px: f32,
    fresh_base_cascade: bool,
    hover_reuses_geometry: bool,
    hover_geometry: Option<std::borrow::Cow<'a, HoverGeometrySnapshot>>,
    profile_hover_reuse: bool,
    animation_restore: crate::css::AnimationStyleRestore,
    scroll_anchor: Option<scroll_anchor::ViewportAnchor>,
    element_anchors: scroll_anchor::ElementAnchors,
    trace_start: Option<std::time::Instant>,
    cascade_end: Option<std::time::Instant>,
    initial_font_context_applied: bool,
    // Original demand flags, only when reuse skipped the real collection.
    deferred_hover_font_demand: Option<(bool, bool)>,
    geometry_only: bool,
}

#[cfg(test)]
#[path = "ready_font_continuation_tests.rs"]
mod ready_font_continuation_tests;

#[cfg(test)]
mod layout_phase_tests {
    use super::*;

    fn assert_tree(actual: &WebCore, expected: &WebCore) {
        assert_eq!((actual.node_id, &actual.tag, &actual.text),
            (expected.node_id, &expected.tag, &expected.text));
        assert_eq!(actual.style, expected.style, "style #{}", actual.node_id);
        assert_eq!(format!("{:?}", actual.layout), format!("{:?}", expected.layout),
            "layout #{}", actual.node_id);
        assert_eq!(actual.children.len(), expected.children.len());
        for (actual, expected) in actual.children.iter().zip(&expected.children) {
            assert_tree(actual, expected);
        }
    }

    #[test]
    fn canonical_layout_phases_prepare_once_and_preserve_resize_geometry_pixels() {
        for scale in [1.0, 2.0] {
            for extra in [
                "#area{display:grid;grid-template-columns:1fr 2fr}html{font-size:calc(12px + 1vw)}@media(min-width:500px){#area{color:blue}}",
                "#area{container-type:inline-size}#item{counter-increment:item}@container(min-width:300px){#item::before{content:counter(item);color:green}}",
                "#area{writing-mode:vertical-rl;display:flex;height:150px}#item{width:40%;padding:2px}",
                "#area{display:flex;gap:4px}fieldset{min-width:0;width:60%}input{width:70px}",
            ] {
                let html = format!("<!doctype html><style>body{{margin:0;background:white;font:16px 'Rune Cache Fixture'}}\
                    #area{{--tone:red;color:var(--tone);width:90%}}#item{{font-size:2vh}}{extra}</style>\
                    <div id=area><div id=item>Wrapped words and text</div>\
                    <fieldset><legend>Legend</legend><input value=Text></fieldset>\
                    <table><tr><td>Cell</td><td>Value</td></tr></table>\
                    <details open><summary>Title</summary>Contents</details></div>");
                // Cache keys include font-owner identity; compare transactions
                // against the same font owner as well as the same source.
                let mut renderer = crate::Renderer::from_font_system(inline_layout::cache_test_font_system(false));
                let mut run = |split| {
                    let mut engine = LayoutEngine::new();
                    engine.font_system = Some(&mut renderer.font_system);
                    engine.viewport_h = 240.0;
                    engine.scale = scale;
                    let mut doc = crate::parse_html(&html);
                    doc.device_pixel_ratio = scale;
                    let mut frames = Vec::new();
                    for width in [320.0, 640.0, 410.0, 640.0] {
                        engine.reset_layout_call_count();
                        let generation = doc.layout_generation;
                        if split {
                            let (prepared, cascades) = resize_provenance_counts::measure(||
                                engine.prepare_layout_styles(&mut doc, width, false, None));
                            assert_eq!(cascades.into_iter().sum::<usize>(), 1);
                            assert_eq!(engine.layout_call_count(), 0, "style preparation must not size boxes");
                            assert_eq!(doc.layout_generation, generation);
                            let (_, cascades) = resize_provenance_counts::measure(||
                                engine.finish_prepared_layout(&mut doc, prepared.unwrap()));
                            assert_eq!(cascades, [0; 3], "completion must not recascade");
                        } else {
                            engine.layout(&mut doc, width);
                        }
                        assert!(engine.layout_call_count() > 0);
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (240.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list();
                        renderer.render(&mut doc, &mut pixels, scale);
                        frames.push((doc.root.clone(), pixels.data().to_vec(), doc.layout_generation));
                    }
                    frames
                };
                let expected = run(false);
                let actual = run(true);
                for (actual, expected) in actual.iter().zip(&expected) {
                    assert_tree(&actual.0, &expected.0);
                    assert!(actual.1 == expected.1, "DPR={scale}, styles={extra}");
                    assert_eq!(actual.2, expected.2);
                }
            }
        }
    }

    #[test]
    fn canonical_layout_phases_noop_hover_does_not_create_geometry_continuation() {
        let mut doc = crate::parse_html("<style>body{margin:0}</style><p>Static text</p>");
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 240.0;
        engine.layout(&mut doc, 320.0);
        doc.hover_changed = true;
        let generation = doc.layout_generation;
        engine.reset_layout_call_count();
        assert!(engine.prepare_layout_styles(&mut doc, 320.0, false, None).is_none());
        assert!(engine.last_layout_was_hover_noop);
        assert_eq!(engine.layout_call_count(), 0);
        assert_eq!(doc.layout_generation, generation);
    }

    #[test]
    fn canonical_layout_phases_geometry_does_not_resample_animation_runtime() {
        let mut doc = crate::parse_html("<style>@keyframes pulse{from{opacity:.2}to{opacity:.8}}\
            #item{width:40px;height:20px;animation:pulse 60s linear}</style><div id=item></div>");
        let id = doc.get_element_by_id("item").unwrap();
        let base_opacity = doc.get_node(id).unwrap().style.opacity;
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 240.0;
        let prepared = engine.prepare_layout_styles(&mut doc, 320.0, false, None).unwrap();
        let sampled = doc.animation_sample_time;
        assert!(sampled.is_some());
        assert!(!prepared.animation_restore.is_empty());
        assert_eq!(engine.layout_call_count(), 0);
        engine.finish_prepared_layout(&mut doc, prepared);
        assert_eq!(doc.animation_sample_time, sampled);
        assert_eq!(doc.get_node(id).unwrap().style.opacity, base_opacity);
    }
}

pub struct LayoutEngine {
    pub root_font_px: f32,
    /// Logical viewport width (for vw units).
    pub viewport_w: f32,
    /// Logical viewport height (for vh units).
    pub viewport_h: f32,
    query_container_sizes: Cell<QueryContainerSizes>,
    length_style: std::cell::RefCell<Option<std::sync::Arc<ComputedStyle>>>,
    root_length_basis: std::cell::RefCell<Option<RootFontLengthBasis>>,
    viewport_scroll_nodes: Cell<(Option<u32>, Option<u32>)>,
    quirks_fill_nodes: Cell<(Option<u32>, Option<u32>)>,
    quirks_body_height_basis: Cell<Option<f32>>,
    quirks_body_is_spanner: Cell<bool>,
    used_border_widths: Cell<Option<(usize, [f32; 4])>>,
    /// Reference to a font system for accurate measurement.
    pub font_system: Option<*mut cosmic_text::FontSystem>,
    /// Custom component registry for custom tags
    pub component_registry: ComponentRegistry,
    /// Device pixel ratio (e.g. 2.0 on HiDPI/Retina). Used so that char_x
    /// positions are shaped at physical pixel size — matching the renderer —
    /// giving accurate click↔caret mapping on every display density.
    pub scale: f32,
    /// Last validated style viewport, including targeted/no-op resize validation.
    last_cascade_vw: f32,
    last_cascade_vh: f32,
    /// Viewport height used in the last geometry pass, to detect vh-unit changes.
    last_geometry_viewport_h: f32,
    clip_margin_viewport: Cell<(f32, f32)>,
    /// Whether any @media rules exist — cached to avoid O(n) scan every layout.
    /// Whether any @container rules exist — cached to avoid O(n) scan every layout.
    cached_has_container_q: bool,
    /// Y cutoff for progressive layout — nodes below this are deferred.
    /// 0 = no cutoff (full layout). Set to viewport_h * 1.5 for first-screen priority.
    pub progressive_cutoff: f32,
    /// True after the first layout pass has completed. Prevents progressive
    /// layout from running on every subsequent layout (hover, image load, etc.).
    initial_layout_done: bool,
    pub(crate) last_layout_was_hover_noop: bool,
    /// Font-face sources already scheduled/loaded. Stylesheets can arrive
    /// progressively, so this cannot be a single document-wide latch.
    scheduled_font_faces: HashSet<String>,
    cached_font_families: Option<HashSet<String>>,
    scheduled_local_font_bindings: HashSet<(String, crate::css::FontFaceDecl)>,
    scheduled_remote_font_bindings: HashSet<(String, crate::css::FontFaceDecl)>,
    loaded_remote_font_ids: HashMap<String, Vec<fontdb::ID>>,
    pending_font_bindings: HashMap<String, Vec<crate::css::FontFaceDecl>>,
    font_request_pages: HashMap<String, String>,
    font_request_started: HashMap<crate::css::FontFaceDecl, std::time::Instant>,
    visible_font_requests: HashSet<crate::css::FontFaceDecl>,
    visible_font_snapshot: Option<VisibleFontDemandSnapshot>,
    visible_font_cache: Option<VisibleFontDemandCache>,
    #[cfg(test)]
    visible_font_scans: usize,
    font_task_handles: HashMap<String, crate::FontResourceTaskHandle>,
    // The final flag marks a failed-source retry, whose display window must be
    // checked again when ordinary demand/polling eventually starts it.
    deferred_font_demands: std::collections::VecDeque<(crate::css::FontFaceDecl, String, bool)>,
    /// Sources that failed preparation or registration; polling advances their successors.
    failed_font_sources: HashSet<String>,
    /// Receivers for async font data arriving from background threads.
    pending_fonts: Vec<std::sync::mpsc::Receiver<PendingFontResult>>,
    /// Number of font fetches still in flight.
    fonts_in_flight: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// Shared browser resource cache for remote font bytes.
    pub resource_cache_dir: Option<String>,
    /// Containing block rect for the nearest positioned (non-static) ancestor.
    /// Used by abs-pos children to resolve their containing block correctly.
    pub pos_cb: Cell<Rect>,
    /// Containing block rect for fixed-position descendants. Unlike abs-pos,
    /// ordinary positioned ancestors do not capture fixed descendants.
    pub fixed_cb: Cell<Rect>,
    fixed_cb_owner: Cell<Option<u32>>,
    /// Current recursion depth — prevents stack overflow on deeply nested DOMs.
    layout_depth: Cell<usize>,
    /// Total layout_box calls — detect infinite loops.
    layout_calls: Cell<usize>,
    /// Layout start time — detect long-running layout.
    layout_start: Cell<Option<std::time::Instant>>,
    /// Text measurement cache: (text_hash, font_size_bits, weight, family_hash) → width.
    /// Avoids redundant cosmic_text font shaping on re-layout.
    text_width_cache: std::cell::RefCell<HashMap<u64, f32>>,
    flex_content_height_memo: flex::ContentHeightMemo,
    intrinsic_measurement_memo: intrinsic_measurement::IntrinsicMeasurementMemo,
    visible_geometry_observer: std::cell::RefCell<Option<preparation::VisibleGeometryObserver>>,
    geometry_cancellation: Option<std::sync::Arc<preparation::GeometryCancellation>>,
    /// Only unpublished, callback-free geometry workers may defer this index.
    defer_geometry_node_index: bool,
    #[cfg(test)]
    geometry_index_builds: Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>,
    last_initial_geometry_rejection: Option<preparation::InitialGeometryRejection>,
}

pub(crate) struct QueryContainerScope<'a> {
    cell: &'a Cell<QueryContainerSizes>,
    previous: QueryContainerSizes,
}

struct FontLengthScope<'a> {
    cell: &'a std::cell::RefCell<Option<std::sync::Arc<ComputedStyle>>>,
    previous: Option<std::sync::Arc<ComputedStyle>>,
}

struct RootFontLengthBasis {
    style: std::sync::Arc<ComputedStyle>,
    size: f32,
    fonts: Option<inline_layout::FontCacheScope>,
}

impl Drop for FontLengthScope<'_> {
    fn drop(&mut self) {
        self.cell.replace(self.previous.take());
    }
}

struct UsedBorderScope<'a> {
    cell: &'a Cell<Option<(usize, [f32; 4])>>,
    previous: Option<(usize, [f32; 4])>,
}

impl Drop for UsedBorderScope<'_> {
    fn drop(&mut self) {
        self.cell.set(self.previous);
    }
}

impl Drop for QueryContainerScope<'_> {
    fn drop(&mut self) {
        self.cell.set(self.previous);
    }
}

/// Maximum layout recursion depth to prevent stack overflow.
const MAX_LAYOUT_DEPTH: usize = 400;
const MAX_TEXT_WIDTH_CACHE_ENTRIES: usize = 65_536;

impl LayoutEngine {
    fn enter_used_borders(&self, node: &WebCore, widths: [f32; 4]) -> UsedBorderScope<'_> {
        let previous = self.used_border_widths.replace(Some((node as *const WebCore as usize, widths)));
        UsedBorderScope { cell: &self.used_border_widths, previous }
    }

    fn used_borders_for(&self, node: &WebCore) -> Option<[f32; 4]> {
        self.used_border_widths.get().and_then(|(address, widths)|
            (address == node as *const WebCore as usize).then_some(widths))
    }

    fn apply_used_borders(&self, node: &WebCore, rb: &mut ResolvedBox) {
        if let Some(widths) = self.used_borders_for(node) {
            rb.use_border_widths(widths, node.style.box_sizing == BoxSizing::BorderBox);
        }
    }

    fn res_box_for_node(&self, node: &WebCore, font_px: f32, containing_w: f32, root_font_px: f32) -> ResolvedBox {
        let mut rb = self.res_box(&node.style, font_px, containing_w, root_font_px);
        self.apply_used_borders(node, &mut rb);
        rb
    }

    pub(crate) fn reset_layout_call_count(&self) {
        self.layout_calls.set(0);
    }

    pub(crate) fn layout_call_count(&self) -> usize {
        self.layout_calls.get()
    }

    fn contained_intrinsic_width(
        &self,
        style: &ComputedStyle,
        font_px: f32,
        root_font_px: f32,
    ) -> f32 {
        if style.contain_intrinsic_width.is_none() || style.contain_intrinsic_width.is_auto() {
            0.0
        } else {
            self.res_len(&style.contain_intrinsic_width, font_px, 0.0, root_font_px)
                .max(0.0)
        }
    }

    fn contained_intrinsic_width_for_node(
        &self,
        node: &WebCore,
        font_px: f32,
        root_font_px: f32,
    ) -> f32 {
        if node.style.rare().contain_intrinsic_width_auto {
            if let Some(size) = &node.layout.last_uncontained_content_size {
                return size.0;
            }
        }
        self.contained_intrinsic_width(&node.style, font_px, root_font_px)
    }

    pub(crate) fn contained_intrinsic_height(
        &self,
        style: &ComputedStyle,
        font_px: f32,
        root_font_px: f32,
    ) -> f32 {
        if style.contain_intrinsic_height.is_none() || style.contain_intrinsic_height.is_auto() {
            0.0
        } else {
            self.res_len(&style.contain_intrinsic_height, font_px, 0.0, root_font_px)
                .max(0.0)
        }
    }
    pub(crate) fn contained_intrinsic_height_for_node(
        &self,
        node: &WebCore,
        font_px: f32,
        root_font_px: f32,
    ) -> f32 {
        if node.style.rare().contain_intrinsic_height_auto {
            if let Some(size) = &node.layout.last_uncontained_content_size {
                return size.1;
            }
        }
        self.contained_intrinsic_height(&node.style, font_px, root_font_px)
    }

    fn enter_query_writing_mode(&self, style: &ComputedStyle) -> QueryContainerScope<'_> {
        let previous = self.query_container_sizes.get();
        let mut current = previous;
        current.fallback_vertical = style.writing_mode != WritingMode::HorizontalTB;
        self.query_container_sizes.set(current);
        QueryContainerScope {
            cell: &self.query_container_sizes,
            previous,
        }
    }

    fn enter_font_length_style(&self, style: &std::sync::Arc<ComputedStyle>) -> FontLengthScope<'_> {
        FontLengthScope {
            cell: &self.length_style,
            previous: self.length_style.replace(Some(style.clone())),
        }
    }

    pub(crate) fn length_font_metrics(&self, style: &ComputedStyle) -> FontRelativeMetrics {
        let Some(fonts) = self.font_system else { return FontRelativeMetrics::default(); };
        let fonts = unsafe { &mut *fonts };
        FontRelativeMetrics {
            current: inline_layout::font_relative_ratios(fonts, style),
            root: self.root_length_basis.borrow().as_ref().map(|root|
                inline_layout::font_relative_ratios(fonts, &root.style)).unwrap_or_default(),
        }
    }

    pub(crate) fn control_font_metrics(&self, style: &ComputedStyle) -> FontRelativeMetrics {
        if crate::renderer::display_list_builder::control_uses_font_metrics(style) {
            self.length_font_metrics(style)
        } else { FontRelativeMetrics::default() }
    }

    fn box_font_metrics(&self, style: &ComputedStyle) -> FontRelativeMetrics {
        let uses_metrics = [
            &style.width, &style.height,
            &style.margin_left, &style.margin_right, &style.margin_top, &style.margin_bottom,
            &style.padding_left, &style.padding_right, &style.padding_top, &style.padding_bottom,
            &style.border_left_width, &style.border_right_width, &style.border_top_width, &style.border_bottom_width,
        ].iter().any(|length| length.has_font_relative());
        if uses_metrics { self.length_font_metrics(style) } else { FontRelativeMetrics::default() }
    }

    fn intrinsic_child_box(&self, node: &WebCore, font_px: f32, containing_w: f32,
        root_font_px: f32) -> ResolvedBox {
        let reuse = self.intrinsic_measurement_memo.is_active();
        #[cfg(test)]
        let reuse = reuse && !INTRINSIC_BOX_REFERENCE.with(Cell::get);
        let key = reuse.then(|| intrinsic_measurement::IntrinsicKey::new(self, node,
            font_px, root_font_px, false, Some(containing_w), IntrinsicHeightBasis::default()));
        if let Some(value) = key.and_then(|key| self.intrinsic_measurement_memo.get_box(key)) {
            #[cfg(test)]
            INTRINSIC_BOX_WORK.with(|work| { let [resolves, hits] = work.get(); work.set([resolves, hits + 1]); });
            return value;
        }
        #[cfg(test)]
        INTRINSIC_BOX_WORK.with(|work| { let [resolves, hits] = work.get(); work.set([resolves + 1, hits]); });
        let value = self.res_box(&node.style, font_px, containing_w, root_font_px);
        if let Some(key) = key { self.intrinsic_measurement_memo.insert_box(key, value); }
        value
    }

    pub(crate) fn enter_query_container(
        &self,
        node: &WebCore,
        width: f32,
        height: Option<f32>,
        font_px: f32,
        root_font_px: f32,
    ) -> QueryContainerScope<'_> {
        let previous = self.query_container_sizes.get();
        let mut current = previous;
        let vertical = node.style.writing_mode != WritingMode::HorizontalTB;
        let height = height.unwrap_or_else(|| {
            self.contained_intrinsic_height_for_node(node, font_px, root_font_px)
        });
        match node.style.container_type {
            ContainerType::Normal => {}
            ContainerType::InlineSize => {
                if vertical {
                    current.height = Some(height);
                    current.inline = Some(height);
                } else {
                    current.width = Some(width);
                    current.inline = Some(width);
                }
            }
            ContainerType::Size => {
                current.width = Some(width);
                current.height = Some(height);
                current.inline = Some(if vertical { height } else { width });
                current.block = Some(if vertical { width } else { height });
            }
        }
        self.query_container_sizes.set(current);
        QueryContainerScope {
            cell: &self.query_container_sizes,
            previous,
        }
    }

    pub fn new() -> Self {
        Self {
            root_font_px: crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX,
            viewport_w: 900.0,
            viewport_h: 700.0,
            query_container_sizes: Cell::new(QueryContainerSizes::default()),
            length_style: std::cell::RefCell::new(None),
            root_length_basis: std::cell::RefCell::new(None),
            viewport_scroll_nodes: Cell::new((None, None)),
            quirks_fill_nodes: Cell::new((None, None)),
            quirks_body_height_basis: Cell::new(None),
            quirks_body_is_spanner: Cell::new(false),
            used_border_widths: Cell::new(None),
            font_system: None,
            component_registry: ComponentRegistry::default(),
            scale: 1.0,
            last_cascade_vw: f32::NAN, // NAN forces cascade on first call
            last_cascade_vh: f32::NAN,
            last_geometry_viewport_h: f32::NAN, // NAN forces full layout on first call
            clip_margin_viewport: Cell::new((f32::NAN, f32::NAN)),
            cached_has_container_q: false,
            progressive_cutoff: 0.0,
            initial_layout_done: false,
            last_layout_was_hover_noop: false,
            scheduled_font_faces: HashSet::new(),
            cached_font_families: None,
            scheduled_local_font_bindings: HashSet::new(),
            scheduled_remote_font_bindings: HashSet::new(),
            loaded_remote_font_ids: HashMap::new(),
            pending_font_bindings: HashMap::new(),
            font_request_pages: HashMap::new(),
            font_request_started: HashMap::new(),
            visible_font_requests: HashSet::new(),
            visible_font_snapshot: None,
            visible_font_cache: None,
            #[cfg(test)]
            visible_font_scans: 0,
            font_task_handles: HashMap::new(),
            deferred_font_demands: std::collections::VecDeque::new(),
            failed_font_sources: HashSet::new(),
            text_width_cache: std::cell::RefCell::new(HashMap::new()),
            flex_content_height_memo: flex::ContentHeightMemo::default(),
            intrinsic_measurement_memo: intrinsic_measurement::IntrinsicMeasurementMemo::default(),
            visible_geometry_observer: std::cell::RefCell::new(None),
            geometry_cancellation: None,
            defer_geometry_node_index: false,
            #[cfg(test)]
            geometry_index_builds: None,
            last_initial_geometry_rejection: None,
            pending_fonts: Vec::new(),
            fonts_in_flight: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            resource_cache_dir: None,
            pos_cb: Cell::new(Rect::new(0.0, 0.0, 0.0, 0.0)),
            fixed_cb: Cell::new(Rect::new(0.0, 0.0, 0.0, 0.0)),
            fixed_cb_owner: Cell::new(None),
            layout_depth: Cell::new(0),
            layout_calls: Cell::new(0),
            layout_start: Cell::new(None),
        }
    }

    /// Consume the opt-in diagnostic from the last initial startup attempt.
    /// Validation probes do not overwrite it or perform a diagnostic traversal.
    pub(crate) fn take_initial_geometry_rejection(&mut self) -> Option<preparation::InitialGeometryRejection> {
        self.last_initial_geometry_rejection.take()
    }

    /// Measure text width with caching. Returns logical pixel width.
    pub fn measure_text_cached(
        &self,
        text: &str,
        font_px: f32,
        weight: FontWeight,
        style: FontStyle,
        font_family: &str,
    ) -> f32 {
        self.measure_text_cached_with_stretch(text, font_px, weight, style, font_family, 100.0)
    }

    /// Measure text width with all font attributes that affect shaping.
    ///
    /// Keep this in lockstep with display-list replay: paint shapes with
    /// weight/style/family/stretch, so layout must include the same attributes
    /// or shrink-to-fit and wrapping will size one face and draw another.
    pub fn measure_text_cached_with_stretch(
        &self,
        text: &str,
        font_px: f32,
        weight: FontWeight,
        style: FontStyle,
        font_family: &str,
        font_stretch: f32,
    ) -> f32 {
        self.measure_text_cached_with_features(text, font_px, weight, style,
            font_family, font_stretch, None)
    }

    pub(crate) fn measure_text_cached_with_features(
        &self,
        text: &str,
        font_px: f32,
        weight: FontWeight,
        style: FontStyle,
        font_family: &str,
        font_stretch: f32,
        features: Option<&cosmic_text::FontFeatures>,
    ) -> f32 {
        self.check_geometry_cancellation();
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        // Build a compact cache key from text + font properties
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        font_px.to_bits().hash(&mut hasher);
        weight.value().hash(&mut hasher);
        (style as u8).hash(&mut hasher);
        font_family.hash(&mut hasher);
        font_stretch.to_bits().hash(&mut hasher);
        features.hash(&mut hasher);
        self.scale.to_bits().hash(&mut hasher);
        let font_state = self.font_system.map(|fs_ptr| {
            let fs = unsafe { &*fs_ptr };
            (
                crate::layout::inline_layout::font_cache_scope(fs),
                crate::layout::inline_layout::font_size_adjust_scale(fs, font_family).to_bits(),
            )
        });
        font_state.hash(&mut hasher);
        let key = hasher.finish();

        // Check cache
        if let Some(&w) = self.text_width_cache.borrow().get(&key) {
            perf::record_text_measure(true);
            return w;
        }
        perf::record_text_measure(false);

        // Measure and cache
        let w = if let Some(fs_ptr) = self.font_system {
            let fs = unsafe { &mut *fs_ptr };
            crate::layout::inline_layout::measure_text_width_fs_attrs_features(
                fs,
                text,
                font_px,
                cosmic_text::Weight(weight.value()),
                match style {
                    FontStyle::Italic => cosmic_text::Style::Italic,
                    FontStyle::Oblique => cosmic_text::Style::Oblique,
                    FontStyle::Normal => cosmic_text::Style::Normal,
                },
                self.scale,
                font_family,
                crate::layout::inline_layout::stretch_from_percent(font_stretch),
                features,
            )
        } else {
            crate::layout::inline_layout::measure_text_width_ts(text, font_px, 8)
        };

        {
            let mut cache = self.text_width_cache.borrow_mut();
            if cache.len() >= MAX_TEXT_WIDTH_CACHE_ENTRIES {
                cache.clear();
            }
            cache.insert(key, w);
        }
        w
    }

    pub(crate) fn measure_text_for_style(&self, text: &str, font_px: f32, style: &ComputedStyle) -> f32 {
        let features = style.shaping_font_features();
        self.measure_text_cached_with_features(text, font_px, style.used_font_weight(),
            style.font_style, &style.font_family, style.font_stretch, features.as_deref())
    }

    fn measure_text_with_css_spacing(
        &self,
        text: &str,
        font_px: f32,
        style: &ComputedStyle,
        root_font_px: f32,
    ) -> f32 {
        let features = style.shaping_font_features();
        let shaped = self.measure_text_cached_with_features(
            text,
            font_px,
            style.used_font_weight(),
            style.font_style,
            &style.font_family,
            style.font_stretch,
            features.as_deref(),
        );
        let letter_spacing = self.res_len_for_style(style, &style.letter_spacing, font_px, 0.0, root_font_px);
        let word_spacing = self.res_len_for_style(style, &style.word_spacing, font_px, 0.0, root_font_px);
        let skip_zero = true;
        #[cfg(test)]
        let skip_zero = skip_zero && !INTRINSIC_TEXT_BASELINE.with(|baseline| baseline.get());
        let letters = if skip_zero && letter_spacing == 0.0 { 0.0 } else {
            #[cfg(test)]
            INTRINSIC_TEXT_WORK.with(|work| { let mut counts = work.get(); counts[1] += 1; work.set(counts); });
            text.chars().count() as f32
        };
        let words = if skip_zero && word_spacing == 0.0 { 0.0 } else {
            #[cfg(test)]
            INTRINSIC_TEXT_WORK.with(|work| { let mut counts = work.get(); counts[2] += 1; work.set(counts); });
            text.chars().filter(|ch| ch.is_ascii_whitespace()).count() as f32
        };
        shaped + letter_spacing * letters + word_spacing * words
    }

    fn field_sizing_content_width(&self, node: &WebCore, font_px: f32) -> Option<f32> {
        if !node.style.field_sizing.eq_ignore_ascii_case("content") || !node.style.width.is_auto() {
            return None;
        }
        if !crate::types::is_text_input(node) && node.tag != "textarea" {
            return None;
        }
        let value = crate::types::input_value(node);
        let text = if value.is_empty() {
            node.attributes
                .get("placeholder")
                .map(String::as_str)
                .unwrap_or("")
        } else {
            value.as_str()
        };
        let text_style = if value.is_empty() {
            node.style.placeholder_style.as_deref().unwrap_or(&node.style)
        } else {
            &node.style
        };
        let text_font_px = if std::ptr::eq(text_style, node.style.as_ref()) {
            font_px
        } else {
            text_style.font_size_px(font_px, self.root_font_px)
        };
        let measure = |line: &str| {
            self.measure_text_with_css_spacing(line, text_font_px, text_style, self.root_font_px)
        };
        let width = if node.tag == "textarea" {
            text.split('\n').map(measure).fold(0.0, f32::max)
        } else {
            measure(text)
        };
        Some(width.ceil().max(font_px))
    }

    fn text_control_intrinsic_content_width(
        &self,
        node: &WebCore,
        font_px: f32,
        _root_font_px: f32,
    ) -> Option<f32> {
        if node.tag == "select" {
            let mut label_width: f32 = 0.0;
            let mut measure = |option: &WebCore| {
                label_width = label_width.max(self.measure_text_for_style(
                    &crate::html::forms::option_label(option), font_px, &node.style));
            };
            #[cfg(test)]
            if crate::html::forms::select_option_iteration_tests::legacy_enabled() {
                for option in crate::html::forms::list_of_options(node) { measure(option); }
            } else {
                crate::html::forms::for_each_option(node, &mut |option, _| measure(option));
            }
            #[cfg(not(test))]
            crate::html::forms::for_each_option(node, &mut |option, _| measure(option));
            let indicator_width =
                if node.style.appearance == "none" || crate::html::forms::is_list_box(node) {
                    0.0
                } else {
                    crate::widgets::select::indicator_inline_size(font_px)
                        + crate::widgets::select::label_inline_inset(font_px) * 2.0
                };
            let scrollbar = if crate::html::forms::is_list_box(node) {
                node.style.scrollbar_width_px()
            } else {
                0.0
            };
            return Some(label_width + indicator_width + scrollbar);
        }
        if node.tag != "textarea" && (node.tag != "input" || !crate::types::is_text_input(node)) {
            return None;
        }
        if let Some(w) = self.field_sizing_content_width(node, font_px) {
            return Some(w);
        }
        let (average, maximum) = self.text_control_character_widths(node, font_px);
        if node.tag == "textarea" {
            return Some(
                crate::html::forms::textarea_character_width(node) as f32 * average
                    + node.style.scrollbar_width_px(),
            );
        }
        const DEFAULT_INPUT_CHARACTER_WIDTH: u32 = 20;
        let characters = node
            .attributes
            .get("size")
            .and_then(|size| crate::html::forms::parse_non_negative_integer(size))
            .unwrap_or(DEFAULT_INPUT_CHARACTER_WIDTH);
        Some(((characters as f32 - 1.0) * average + maximum).max(0.0))
    }

    fn text_control_character_widths(&self, node: &WebCore, font_px: f32) -> (f32, f32) {
        let metrics = self.font_system.and_then(|fonts| {
            inline_layout::control_character_widths(
                unsafe { &mut *fonts },
                &node.style.font_family,
                font_px,
                node.style.used_font_weight(),
                node.style.font_style,
                node.style.font_stretch,
            )
        });
        // Fontless layout callers retain the engine's text-measurement fallback.
        metrics.unwrap_or_else(|| {
            (
                self.measure_text_cached_with_stretch(
                    "0",
                    font_px,
                    node.style.used_font_weight(),
                    node.style.font_style,
                    &node.style.font_family,
                    node.style.font_stretch,
                ),
                self.measure_text_cached_with_stretch(
                    "W",
                    font_px,
                    node.style.used_font_weight(),
                    node.style.font_style,
                    &node.style.font_family,
                    node.style.font_stretch,
                ),
            )
        })
    }

    fn text_control_line_height(&self, node: &WebCore, font_px: f32, root_font_px: f32) -> f32 {
        if node.style.line_height.is_auto() {
            let fonts = unsafe { self.font_system.map(|fonts| &mut *fonts) };
            inline_layout::font_metrics_for_style(fonts, &node.style, font_px).2
        } else {
            self.res_len(&node.style.line_height, font_px, font_px, root_font_px)
                .max(0.0)
        }
    }

    fn field_sizing_content_height(
        &self,
        node: &WebCore,
        font_px: f32,
        root_font_px: f32,
        width: f32,
    ) -> Option<f32> {
        if !node.style.field_sizing.eq_ignore_ascii_case("content") || !node.style.height.is_auto()
        {
            return None;
        }
        if node.tag != "textarea" {
            return None;
        }
        let value = crate::types::input_value(node);
        let text = if value.is_empty() {
            node.attributes
                .get("placeholder")
                .map(String::as_str)
                .unwrap_or("")
        } else {
            value.as_str()
        };
        Some(
            self.text_control_extent(node, text, width, font_px, root_font_px)
                .1
                .ceil(),
        )
    }

    fn text_control_extent(
        &self,
        node: &WebCore,
        text: &str,
        width: f32,
        font_px: f32,
        root_font_px: f32,
    ) -> (f32, f32) {
        let metrics = self.control_font_metrics(&node.style);
        if let Some(fonts) = unsafe { self.font_system.map(|fonts| &mut *fonts) } {
            let typography = crate::renderer::display_list_builder::native_control_typography(
                node,
                &node.style,
                root_font_px,
                root_font_px,
                width,
                &metrics,
            );
            let text = crate::renderer::display_list_builder::apply_text_transform(
                text,
                typography.text_transform,
            );
            let line_height = typography.used_line_height(fonts, false);
            crate::renderer::display_list_replay::painted_control_extent(
                fonts,
                &text,
                &typography,
                line_height,
                1.0,
            )
        } else {
            (
                text.split('\n')
                    .map(|line| {
                        self.measure_text_for_style(line, font_px, &node.style)
                    })
                    .fold(0.0_f32, f32::max),
                text.split('\n').count() as f32
                    * self.text_control_line_height(node, font_px, root_font_px),
            )
        }
    }

    /// Resolve a box's styles using the engine's viewport dimensions.
    #[inline]
    pub fn res_box(
        &self,
        style: &ComputedStyle,
        font_px: f32,
        containing_w: f32,
        root_font_px: f32,
    ) -> ResolvedBox {
        resolve_box_vp_query(
            style,
            font_px,
            containing_w,
            root_font_px,
            self.viewport_w,
            self.viewport_h,
            None,
            self.query_container_sizes.get(),
            self.box_font_metrics(style),
        )
    }

    /// Resolve a single CSS length using the engine's viewport dimensions.
    #[inline]
    pub fn res_len(
        &self,
        len: &CssLength,
        font_px: f32,
        containing: f32,
        root_font_px: f32,
    ) -> f32 {
        let fonts = if len.has_font_relative() {
            self.length_style.borrow().as_ref().map(|style|
                self.length_font_metrics(style)).unwrap_or_default()
        } else { FontRelativeMetrics::default() };
        len.resolve_font_query_vp(
            font_px,
            containing,
            root_font_px,
            self.viewport_w,
            self.viewport_h,
            self.query_container_sizes.get(),
            &fonts,
        )
    }

    pub(crate) fn res_len_for_style(
        &self, style: &ComputedStyle, length: &CssLength, font_px: f32,
        containing: f32, root_font_px: f32,
    ) -> f32 {
        let fonts = if length.has_font_relative() {
            self.length_font_metrics(style)
        } else { FontRelativeMetrics::default() };
        length.resolve_font_query_vp(font_px, containing, root_font_px,
            self.viewport_w, self.viewport_h, self.query_container_sizes.get(), &fonts)
    }

    /// Compute both min-content and max-content intrinsic widths.
    /// Supported paired paths share collection inside an immutable scope. Use
    /// this when both are needed; otherwise request only the consumed scalar.
    pub fn intrinsic_sizes(
        &self,
        node: &WebCore,
        parent_font_px: f32,
        root_font_px: f32,
    ) -> IntrinsicSizes {
        let _profile = crate::profile::span(crate::profile::Phase::LayoutIntrinsic);
        let _measurements = self.intrinsic_measurement_memo.begin(self, node);
        if let Some(sizes) = self.nowrap_flex_intrinsic_sizes(node, parent_font_px,
            root_font_px, true, None, IntrinsicHeightBasis::default()) {
            return sizes;
        }
        IntrinsicSizes {
            min_content: self.min_content_width(node, parent_font_px, root_font_px),
            max_content: self.max_content_width(node, parent_font_px, root_font_px),
        }
    }

    pub(crate) fn intrinsic_sizes_with_width_basis(
        &self,
        node: &WebCore,
        parent_font_px: f32,
        root_font_px: f32,
        width_basis: f32,
    ) -> IntrinsicSizes {
        let _profile = crate::profile::span(crate::profile::Phase::LayoutIntrinsic);
        let _measurements = self.intrinsic_measurement_memo.begin(self, node);
        if let Some(sizes) = self.nowrap_flex_intrinsic_sizes(node, parent_font_px,
            root_font_px, true, Some(width_basis), IntrinsicHeightBasis::default()) {
            return sizes;
        }
        IntrinsicSizes {
            min_content: self.min_content_width_inner(
                node,
                parent_font_px,
                root_font_px,
                true,
                Some(width_basis),
                IntrinsicHeightBasis::default(),
            ),
            max_content: self.max_content_width_inner(
                node,
                parent_font_px,
                root_font_px,
                true,
                Some(width_basis),
                IntrinsicHeightBasis::default(),
            ),
        }
    }

    pub(crate) fn intrinsic_sizes_with_stretched_height(
        &self,
        node: &WebCore,
        parent_font_px: f32,
        root_font_px: f32,
        width_basis: Option<f32>,
        content_height: f32,
    ) -> IntrinsicSizes {
        let height = IntrinsicHeightBasis {
            containing: None,
            forced_content: Some(content_height),
        };
        let _measurements = self.intrinsic_measurement_memo.begin(self, node);
        if let Some(sizes) = self.nowrap_flex_intrinsic_sizes(node, parent_font_px,
            root_font_px, true, width_basis, height) {
            return sizes;
        }
        IntrinsicSizes {
            min_content: self.min_content_width_inner(
                node, parent_font_px, root_font_px, true, width_basis, height,
            ),
            max_content: self.max_content_width_inner(
                node, parent_font_px, root_font_px, true, width_basis, height,
            ),
        }
    }

    fn intrinsic_content_height(
        &self,
        node: &WebCore,
        font_px: f32,
        root_font_px: f32,
        width_basis: Option<f32>,
        height: IntrinsicHeightBasis,
    ) -> Option<f32> {
        if height.forced_content.is_none() && node.style.height.is_auto() {
            return None;
        }
        let rb = resolve_box_vp_query(
            &node.style, font_px, width_basis.unwrap_or(0.0), root_font_px,
            self.viewport_w, self.viewport_h, height.containing,
            self.query_container_sizes.get(),
            self.box_font_metrics(&node.style),
        );
        let value = height.forced_content.or(rb.content_height)?;
        let (min, max) = self.resolved_content_height_limits(
            &node.style, &rb, height.containing, font_px, root_font_px,
        );
        Some(value.clamp(min, max))
    }

    /// Intrinsic dimensions of a replaced element: the decoded image/canvas
    /// bitmap, else the `width`/`height` content attributes. An SVG viewBox
    /// supplies a ratio but not natural dimensions. Media elements use fallback dimensions until a
    /// decoder can report stream metadata. `None` when the box is not replaced
    /// or its natural size is unknown.
    ///
    /// Layout and the intrinsic-width walk both size replaced boxes, so they
    /// read the natural size from here and cannot disagree about it.
    pub(crate) fn intrinsic_dimensions(&self, node: &WebCore) -> Option<(f32, f32)> {
        if node.uses_html_image_alt_flow() { return None; }
        if node.has_css_replacement_image() {
            if let Some(image) = node.current_content_image() {
                if image.status == ContentImageStatus::Failed { return Some((0.0, 0.0)); }
                let (width, height) = image.natural_dimensions();
                if image.status == ContentImageStatus::Ready || width > 0.0 && height > 0.0 {
                    if width > 0.0 && height > 0.0
                        && image.svg_document.as_deref().is_some_and(crate::svg::has_ratio_only)
                    {
                        let ratio = width / height;
                        let width = DEFAULT_REPLACED_OBJECT_SIZE.0.min(DEFAULT_REPLACED_OBJECT_SIZE.1 * ratio);
                        return Some((width, width / ratio));
                    }
                    return Some((width, height));
                }
            }
            return Some(if node.terminal_invalid_content_image() { (0.0, 0.0) }
                else { DEFAULT_REPLACED_OBJECT_SIZE });
        }
        if node.terminal_invalid_content_image() {
            return Some((0.0, 0.0));
        }
        if node.terminal_empty_image() {
            // Quirks-mode images with an established size retain the replaced
            // fallback. In standards modes an empty alternative has no natural
            // dimensions; author CSS sizing still applies independently.
            let quirks_sized = self.quirks_fill_nodes.get().0.is_some()
                && (node.image_width > 0 || node.image_height > 0
                    || !node.style.width.is_auto() || !node.style.height.is_auto()
                    || ["width", "height"].iter().any(|key|
                        node.attributes.get(key).and_then(|value|
                            crate::html::parse_html_dimension(value)).is_some()));
            if !quirks_sized { return Some((0.0, 0.0)); }
        }
        if node.is_image_element()
            || node.tag == "canvas"
            || matches!(node.tag.as_str(), "audio" | "video")
        {
            if node.counter_symbol_image {
                let em = node.style.font_size_px(self.root_font_px, self.root_font_px);
                if node.image_load_failed { return Some((em, em)); }
                if let Some(svg) = &node.svg_document {
                    let natural = |name| svg.root.attr_ascii_case_insensitive(name)
                        .and_then(crate::svg::geometry::parse_svg_length)
                        .and_then(crate::svg::geometry::definite_intrinsic_length);
                    let ratio = crate::svg::geometry::parse_view_box(svg.root.attr_ascii_case_insensitive("viewBox"))
                        .filter(|view| view.width > 0.0 && view.height > 0.0)
                        .map(|view| view.width / view.height);
                    return Some(match (natural("width"), natural("height"), ratio) {
                        (Some(w), Some(h), _) => (w, h),
                        (Some(w), None, Some(r)) => (w, w / r),
                        (None, Some(h), Some(r)) => (h * r, h),
                        (Some(w), None, None) => (w, em),
                        (None, Some(h), None) => (em, h),
                        (None, None, Some(r)) if r >= 1.0 => (em, em / r),
                        (None, None, Some(r)) => (em * r, em),
                        _ => (em, em),
                    });
                }
                if node.image_width == 0 && node.image_height == 0 { return Some((em, em)); }
            }
            if node.image_width > 0 && node.image_height > 0 {
                return Some((node.image_width as f32, node.image_height as f32));
            }
            // Nothing decoded/allocated yet: the attributes stand in so the
            // box reserves the right shape before the bytes arrive. A canvas
            // has spec defaults even with no attributes.
            let attr = |k: &str| {
                if node.is_image_element() {
                    let hint = if node.tag == "img" && let Some(source) = &node.selected_source_dimensions {
                        if k == "width" { source.width.clone() } else { source.height.clone() }
                    } else {
                        node.attributes.get(k).and_then(|value|
                            crate::html::parse_html_dimension(value)).map(|dimension| dimension.css_length())
                    };
                    return match hint { Some(CssLength::Px(value)) => value, _ => 0.0 };
                }
                node.attributes
                    .get(k)
                    // Percentage attributes size the CSS box, not its natural bitmap.
                    .filter(|value| !value.contains('%'))
                    .and_then(|s| crate::html::forms::parse_non_negative_integer(s))
                    .map(|value| value as f32)
                    .unwrap_or(0.0)
            };
            let (attr_w, attr_h) = (attr("width"), attr("height"));
            if node.tag == "video" {
                let w = if attr_w > 0.0 { attr_w } else { 300.0 };
                let h = if attr_h > 0.0 { attr_h } else { 150.0 };
                return Some((w, h));
            }
            if node.tag == "audio" {
                let w = if attr_w > 0.0 { attr_w } else { 300.0 };
                let h = if attr_h > 0.0 { attr_h } else { 54.0 };
                return Some((w, h));
            }
            if node.tag == "canvas" {
                let w = if attr_w > 0.0 { attr_w } else { 300.0 };
                let h = if attr_h > 0.0 { attr_h } else { 150.0 };
                return Some((w, h));
            }
            if node.image_load_failed {
                let size = crate::images::BROKEN_IMAGE_ICON_SIZE;
                let (fallback_w, fallback_h) = if let Some(text) = node.html_image_alternative_text() {
                    let font_px = node.style.font_size_px(self.root_font_px, self.root_font_px);
                    let text = if node.style.text_transform == TextTransform::None {
                        std::borrow::Cow::Borrowed(text)
                    } else {
                        std::borrow::Cow::Owned(crate::renderer::display_list_builder::apply_text_transform(
                            text, node.style.text_transform))
                    };
                    let normal = crate::layout::inline_layout::font_metrics_for_style(
                        unsafe { self.font_system.map(|fonts| &mut *fonts) }, &node.style, font_px).2;
                    let line_height = if node.style.line_height.is_auto() { normal }
                        else { self.res_len_for_style(&node.style, &node.style.line_height,
                            font_px, font_px, self.root_font_px) };
                    (size + self.measure_text_with_css_spacing(&text, font_px, &node.style, self.root_font_px),
                        size.max(line_height))
                } else { (size, size) };
                return Some((if attr_w > 0.0 { attr_w } else { fallback_w },
                    if attr_h > 0.0 { attr_h } else { fallback_h }));
            }
            return match (attr_w > 0.0, attr_h > 0.0) {
                (true, true) => Some((attr_w, attr_h)),
                (true, false) => Some((attr_w, attr_w * 0.75)),
                (false, true) => Some((attr_h * 1.333, attr_h)),
                (false, false) => None,
            };
        }
        if node.tag == "svg" && node.svg_viewbox_w > 0.0 && node.svg_viewbox_h > 0.0 {
            let (width, height) = Self::svg_natural_dimensions(node);
            let ratio = node.svg_viewbox_w / node.svg_viewbox_h;
            match (width, height) {
                (Some(w), Some(h)) => return Some((w, h)),
                (Some(w), None) => return Some((w, w / ratio)),
                (None, Some(h)) => return Some((h * ratio, h)),
                (None, None) => {}
            }
            // Keep the ratio available to the shared replaced sizing path.
            return Some((node.svg_viewbox_w, node.svg_viewbox_h));
        }
        if node.tag == "svg" {
            let (width, height) = Self::svg_natural_dimensions(node);
            return Some((
                width.unwrap_or(DEFAULT_SVG_VIEWPORT.0),
                height.unwrap_or(DEFAULT_SVG_VIEWPORT.1),
            ));
        }
        None
    }

    fn replaced_lacks_intrinsic_ratio(node: &WebCore) -> bool {
        if node.uses_html_image_alt_flow() { return false; }
        if node.has_css_replacement_image() {
            return node.current_content_image().is_none_or(|image| {
                let (width, height) = image.natural_dimensions();
                width <= 0.0 || height <= 0.0
            });
        }
        if node.is_image_element() && node.image_load_failed
            && (node.image_width == 0 || node.image_height == 0)
        {
            return true;
        }
        node.tag == "svg"
            && !(node.svg_viewbox_w > 0.0 && node.svg_viewbox_h > 0.0)
            && !matches!(Self::svg_natural_dimensions(node), (Some(w), Some(h)) if w > 0.0 && h > 0.0)
    }

    fn svg_natural_dimensions(node: &WebCore) -> (Option<f32>, Option<f32>) {
        let dimension = |name| {
            node.attributes
                .get(name)
                .and_then(|value| crate::svg::geometry::parse_svg_length(value))
                .and_then(crate::svg::geometry::definite_intrinsic_length)
        };
        (dimension("width"), dimension("height"))
    }

    fn is_ratio_only_svg(node: &WebCore) -> bool {
        !node.has_css_replacement_image() && node.tag == "svg"
            && node.svg_viewbox_w > 0.0
            && node.svg_viewbox_h > 0.0
            && Self::svg_natural_dimensions(node) == (None, None)
    }

    /// **A replaced element contributes the size it is DISPLAYED at, not its
    /// natural size** (CSS2.1 §10.4). With `width: auto` and a definite height
    /// the used width follows the height through the intrinsic ratio, so a
    /// 1024×1024 photo shown at `height: 150px` contributes 150 — reading the
    /// natural width instead made every card in a wrapping flex row as wide as
    /// the photo behind it.
    ///
    /// The result is a CONTENT-box width; the caller adds padding and border.
    fn replaced_intrinsic_width(
        &self,
        node: &WebCore,
        font_px: f32,
        root_font_px: f32,
        content_height: Option<f32>,
    ) -> Option<f32> {
        // Iframes have no natural dimensions or intrinsic aspect ratio.
        if node.tag == "iframe" && !node.has_css_replacement_image() {
            let max = &node.style.max_width;
            return Some(
                if matches!(max, CssLength::None) || max.is_auto() || max.has_percentage() {
                    300.0
                } else {
                    let edges = if node.style.box_sizing == BoxSizing::BorderBox {
                        let rb = self.res_box(&node.style, font_px, 0.0, root_font_px);
                        rb.padding_left + rb.padding_right + rb.border_left + rb.border_right
                    } else {
                        0.0
                    };
                    300.0_f32.min((self.res_len(max, font_px, 0.0, root_font_px) - edges).max(0.0))
                },
            );
        }
        let (iw, ih) = self.intrinsic_dimensions(node)?;
        if iw <= 0.0 || ih <= 0.0 {
            return node.has_css_replacement_image().then_some(iw.max(0.0));
        }
        if Self::replaced_lacks_intrinsic_ratio(node) {
            return Some(iw);
        }
        // A percentage has no containing block to resolve against while
        // measuring intrinsics, so it counts as indefinite.
        let definite = |len: &CssLength| -> f32 {
            if len.is_auto() || len.has_percentage() {
                return 0.0;
            }
            self.res_len(len, font_px, 0.0, root_font_px)
        };
        if let Some(h) = content_height {
            let rb = self.res_box(&node.style, font_px, 0.0, root_font_px);
            return Some(self.clamp_intrinsic_content_width(
                node, &rb, font_px, root_font_px, None, (h * iw / ih).max(0.0),
            ));
        }
        let h = definite(&node.style.height);
        if h > 0.0 {
            let rb = self.res_box(&node.style, font_px, 0.0, root_font_px);
            return Some(self.clamp_intrinsic_content_width(
                node, &rb, font_px, root_font_px, None, (h * iw / ih).max(0.0),
            ));
        }
        if Self::is_ratio_only_svg(node) {
            // No natural inline size: do not shrink an already laid-out atomic
            // SVG to the viewBox width during inline prelayout.
            return Some(0.0);
        }
        let (mut w, mut h) = (iw, ih);
        let max_w = definite(&node.style.max_width);
        if max_w > 0.0 && w > max_w {
            h = max_w * ih / iw;
            w = max_w;
        }
        let max_h = definite(&node.style.max_height);
        if max_h > 0.0 && h > max_h {
            w = max_h * iw / ih;
        }
        Some(w.max(0.0))
    }

    /// Compute the min-content width of a node (the smallest width it can take
    /// without overflowing).  For text, this is the width of the longest word.
    pub fn min_content_width(&self, node: &WebCore, parent_font_px: f32, root_font_px: f32) -> f32 {
        self.min_content_width_inner(node, parent_font_px, root_font_px, true, None, IntrinsicHeightBasis::default())
    }

    fn intrinsic_min_width_floor(
        &self,
        node: &WebCore,
        parent_font_px: f32,
        root_font_px: f32,
        height_basis: IntrinsicHeightBasis,
    ) -> Option<f32> {
        match node.style.min_width {
            CssLength::MaxContent => Some(self.max_content_width_inner(
                node, parent_font_px, root_font_px, false, None, height_basis)),
            CssLength::MinContent => Some(self.min_content_width_inner(
                node, parent_font_px, root_font_px, false, None, height_basis)),
            _ => None,
        }
    }

    /// Min-content width with the element's own `width` ignored. This is the
    /// CONTENT size suggestion of Flexbox §4.5 — the automatic minimum is the
    /// smaller of it and the specified size, so reading the specified width
    /// here would make the two the same number and stop the item shrinking.
    /// The width a definite height gives a box through its `aspect-ratio` —
    /// css-sizing-4 §4, the height→width direction of the transfer.
    ///
    /// `None` when the box has no ratio or no definite height, which leaves
    /// the caller's own measurement in charge.
    fn aspect_ratio_transferred_width(
        &self,
        node: &WebCore,
        font_px: f32,
        root_font_px: f32,
    ) -> Option<f32> {
        // An auto fallback ratio yields to the replaced element's natural
        // ratio once metadata is available, just as its actual layout does.
        if node.style.aspect_ratio_auto
            && (((node.is_image_element() || node.tag == "video")
                    && node.image_width > 0 && node.image_height > 0)
                || (matches!(node.tag.as_str(), "canvas" | "svg")
                    && self.intrinsic_dimensions(node).is_some()))
        {
            return None;
        }
        let ratio = node.style.aspect_ratio.filter(|r| *r > 0.0)?;
        // A percentage height is not definite during intrinsic measurement:
        // there is no containing height to resolve it against here.
        if node.style.height.is_auto() || node.style.height.has_percentage() {
            return None;
        }
        let mut h = self.res_len(&node.style.height, font_px, 0.0, root_font_px);
        if node.style.box_sizing == BoxSizing::BorderBox {
            let rb = self.res_box(&node.style, font_px, 0.0, root_font_px);
            h = (h - rb.padding_top - rb.padding_bottom - rb.border_top - rb.border_bottom)
                .max(0.0);
        }
        if h > 0.0 { Some(h * ratio) } else { None }
    }

    /// A sizing length that may be an INTRINSIC KEYWORD rather than a length.
    ///
    /// `min-width` and `max-width` accept `min-content`/`max-content`/
    /// `fit-content` too (css-sizing-3 §5), and `res_len` answers 0 for those
    /// — so `min-width: max-content` on a narrow box was simply a floor of
    /// zero, and `max-width: max-content` read as "no maximum".
    pub fn res_len_sizing(
        &self,
        len: &CssLength,
        node: &WebCore,
        avail: f32,
        font_px: f32,
        containing_w: f32,
        root_font_px: f32,
    ) -> Option<f32> {
        len.intrinsic().map(|kind| {
            self.intrinsic_width(&kind, node, avail, font_px, root_font_px, containing_w)
        })
    }

    fn clamp_resolved_content_width(
        &self,
        rbox: &mut ResolvedBox,
        node: &WebCore,
        containing_w: f32,
        font_px: f32,
        root_font_px: f32,
    ) {
        let Some(raw_w) = rbox.content_width else {
            return;
        };
        let bb_extra = if node.style.box_sizing == crate::types::BoxSizing::BorderBox {
            rbox.padding_left + rbox.padding_right + rbox.border_left + rbox.border_right
        } else {
            0.0
        };
        let avail_w = (containing_w - rbox.h_space()).max(0.0);
        // Keep both intrinsic constraints in one immutable measurement scope.
        // Definite constraints and leaf boxes do not need a subtree prewalk.
        let _measurements = (node.style.min_width.intrinsic().is_some()
            && node.style.max_width.intrinsic().is_some()
            && (!node.children.is_empty() || node.shadow_root.is_some()))
            .then(|| self.intrinsic_measurement_memo.begin(self, node));
        let min_w = match self.res_len_sizing(
            &node.style.min_width,
            node,
            avail_w,
            font_px,
            containing_w,
            root_font_px,
        ) {
            Some(v) => v,
            None => {
                let v = self.res_len(&node.style.min_width, font_px, containing_w, root_font_px);
                (v - bb_extra).max(0.0)
            }
        };
        let max_w = match self.res_len_sizing(
            &node.style.max_width,
            node,
            avail_w,
            font_px,
            containing_w,
            root_font_px,
        ) {
            Some(v) => v,
            None if node.style.max_width.is_none() || node.style.max_width.is_auto() => f32::MAX,
            None => {
                let v = self.res_len(&node.style.max_width, font_px, containing_w, root_font_px);
                (v - bb_extra).max(0.0)
            }
        };
        let max_w = max_w.max(min_w);
        rbox.content_width = Some(raw_w.max(min_w).min(max_w));
    }

    pub(crate) fn resolved_content_height_limits(
        &self,
        style: &ComputedStyle,
        rbox: &ResolvedBox,
        height_basis: Option<f32>,
        font_px: f32,
        root_font_px: f32,
    ) -> (f32, f32) {
        let extra = if style.box_sizing == BoxSizing::BorderBox {
            rbox.inner_v_space()
        } else {
            0.0
        };
        let resolve = |length: &CssLength, fallback| {
            if length.is_auto()
                || length.is_none()
                || height_basis.is_none() && length.has_percentage()
            {
                fallback
            } else {
                (self.res_len(length, font_px, height_basis.unwrap_or(0.0), root_font_px) - extra)
                    .max(0.0)
            }
        };
        let minimum = resolve(&style.min_height, 0.0).max(rbox.minimum_content_height);
        let maximum = resolve(&style.max_height, f32::INFINITY).max(minimum);
        (minimum, maximum)
    }

    /// Turn an intrinsic sizing keyword into a width — css-sizing-3 §5, §6.1.
    ///
    /// One definition, shared by block, inline and flex container sizing. Each
    /// of the three had its own copy of the same three-arm match, so a form the
    /// spec added later — `fit-content(<length>)` — had to be taught to all
    /// three or silently behave as the bare keyword in whichever was missed.
    pub fn intrinsic_width(
        &self,
        kind: &CssLength,
        node: &WebCore,
        avail: f32,
        font_px: f32,
        root_font_px: f32,
        containing_w: f32,
    ) -> f32 {
        let _font_length_scope = self.enter_font_length_style(&node.style);
        let _measurements = (!matches!(kind, CssLength::MinContent | CssLength::MaxContent))
            .then(|| self.intrinsic_measurement_memo.begin(self, node));
        match kind {
            CssLength::MinContent => self.min_content_width_of_content(node, font_px, root_font_px),
            CssLength::MaxContent => self.max_content_width_of_content(node, font_px, root_font_px),
            // The function form substitutes its argument for the available
            // space: max(min-content, min(max-content, argument)).
            CssLength::FitContentArg(a) => {
                let mn = self.min_content_width_of_content(node, font_px, root_font_px);
                let mx = self.max_content_width_of_content(node, font_px, root_font_px);
                let x = self.res_len(a, font_px, containing_w, root_font_px);
                mx.min(x).max(mn)
            }
            // `fit-content` is max-content clamped to what is available,
            // floored by min-content.
            _ => {
                let mn = self.min_content_width_of_content(node, font_px, root_font_px);
                let mx = self.max_content_width_of_content(node, font_px, root_font_px);
                mx.min(avail).max(mn)
            }
        }
    }

    pub fn min_content_width_of_content(
        &self,
        node: &WebCore,
        parent_font_px: f32,
        root_font_px: f32,
    ) -> f32 {
        self.min_content_width_inner(node, parent_font_px, root_font_px, false, None, IntrinsicHeightBasis::default())
    }

    fn empty_pseudo_lacks_intrinsic_contribution(
        &self,
        node: &WebCore,
        parent_font_px: f32,
        root_font_px: f32,
    ) -> bool {
        if !node.is_pseudo_element()
            || !node.text.is_empty()
            || !node.effective_children().is_empty()
        {
            return false;
        }
        if !node.style.width.is_auto() || !node.style.height.is_auto() {
            return false;
        }
        let font_px = node.style.font_size_px(parent_font_px, root_font_px);

        let rb = self.res_box(&node.style, font_px, 0.0, root_font_px);
        let edges = rb.padding_left
            + rb.padding_right
            + rb.padding_top
            + rb.padding_bottom
            + rb.border_left
            + rb.border_right
            + rb.border_top
            + rb.border_bottom
            + rb.margin_left
            + rb.margin_right
            + rb.margin_top
            + rb.margin_bottom;
        edges <= 0.0
    }

    fn explicit_empty_pseudo_intrinsic_width(
        &self,
        node: &WebCore,
        parent_font_px: f32,
        root_font_px: f32,
    ) -> Option<f32> {
        if !node.is_pseudo_element()
            || !node.text.is_empty()
            || node.style.width.is_auto()
            || node.used_display() == Display::Inline
        {
            return None;
        }
        if node.style.width.has_percentage() {
            return None;
        }
        let font_px = node.style.font_size_px(parent_font_px, root_font_px);
        let mut width = self
            .res_len(&node.style.width, font_px, 0.0, root_font_px)
            .max(0.0);
        if node.style.box_sizing == BoxSizing::BorderBox {
            let rb = self.res_box(&node.style, font_px, 0.0, root_font_px);
            let edges = rb.padding_left + rb.padding_right + rb.border_left + rb.border_right;
            width = (width - edges).max(0.0);
        }
        Some(width)
    }

    // Numeric reuse ends with the caller's immutable measurement scope. The
    // document-pass eligibility proof excludes callback and subgrid subtrees.
    fn can_reuse_flex_content_auto_max(&self, child: &WebCore) -> bool {
        #[cfg(test)]
        if FLEX_CONTENT_AUTO_REUSE_DISABLED.with(Cell::get) { return false; }
        let eligible = matches!(child.style.flex_basis, CssLength::Content)
            && child.style.width.is_auto()
            && self.flex_content_height_memo.is_eligible(child.node_id);
        if eligible {
            self.check_geometry_cancellation();
            #[cfg(test)]
            FLEX_CONTENT_AUTO_REUSE_COUNT.with(|count| count.set(count.get() + 1));
        }
        eligible
    }

    fn nowrap_flex_intrinsic_sizes(
        &self, node: &WebCore, parent_font_px: f32, root_font_px: f32,
        honor_width: bool, width_basis: Option<f32>, height_basis: IntrinsicHeightBasis,
    ) -> Option<IntrinsicSizes> {
        #[cfg(test)]
        if FLEX_INTRINSIC_PAIR_DISABLED.with(Cell::get) { return None; }
        if !self.intrinsic_measurement_memo.is_active()
            || !matches!(node.used_display(), Display::Flex | Display::InlineFlex)
            || !matches!(node.style.flex_direction, FlexDirection::Row | FlexDirection::RowReverse)
            || node.style.flex_wrap != FlexWrap::Nowrap
            || !matches!(node.tag.as_str(), "div" | "span" | "section" | "article" | "ul" | "ol")
            || !node.style.width.is_auto() || node.style.aspect_ratio.is_some()
            || node.has_width_containment() || node.skips_contents()
            || !node.text.is_empty() || !node.style.before_content.is_empty()
            || !node.style.after_content.is_empty()
            || !self.flex_content_height_memo.is_eligible(node.node_id)
        { return None; }
        self.check_geometry_cancellation();
        let key = intrinsic_measurement::IntrinsicKey::new(self, node,
            parent_font_px, root_font_px, honor_width, width_basis, height_basis);
        use intrinsic_measurement::IntrinsicKind::{Minimum, Maximum};
        let cached = (
            self.intrinsic_measurement_memo.get_scalar(key, Minimum),
            self.intrinsic_measurement_memo.get_scalar(key, Maximum),
        );
        match cached {
            (Some(min_content), Some(max_content)) =>
                return Some(IntrinsicSizes { min_content, max_content }),
            (Some(min_content), None) => return Some(IntrinsicSizes {
                min_content,
                max_content: self.max_content_width_inner(node, parent_font_px,
                    root_font_px, honor_width, width_basis, height_basis),
            }),
            (None, Some(max_content)) => return Some(IntrinsicSizes {
                min_content: self.min_content_width_inner(node, parent_font_px,
                    root_font_px, honor_width, width_basis, height_basis),
                max_content,
            }),
            (None, None) => {}
        }
        let font_px = node.style.font_size_px(parent_font_px, root_font_px);
        let content_height = self.intrinsic_content_height(node, font_px, root_font_px, width_basis, height_basis);
        let child_height_basis = IntrinsicHeightBasis { containing: content_height, forced_content: None };
        let gap = self.res_len(&node.style.column_gap, font_px, 0.0, root_font_px);
        let mut minimum = 0.0f32;
        let mut maximum = 0.0f32;
        let mut count = 0usize;
        for ch in node.effective_children() {
            self.check_geometry_cancellation();
            if ch.used_display() == Display::None
                || matches!(ch.style.position, Position::Absolute | Position::Fixed)
                || self.empty_pseudo_lacks_intrinsic_contribution(ch, font_px, root_font_px)
                || ch.tag == "#text" && ch.text.chars().all(|c| c.is_ascii_whitespace())
            { continue; }
            #[cfg(test)]
            FLEX_INTRINSIC_PAIR_WORK.with(|work| {
                let [visits, boxes] = work.get(); work.set([visits + 1, boxes + 1]);
            });
            let child_font = ch.style.font_size_px(font_px, root_font_px);
            let rb = self.intrinsic_child_box(ch, child_font, 0.0, root_font_px);
            let outer = rb.padding_left + rb.padding_right + rb.border_left
                + rb.border_right + rb.margin_left + rb.margin_right;
            let basis_definite = !ch.style.flex_basis.is_auto()
                && !matches!(ch.style.flex_basis, CssLength::Content)
                && !ch.style.flex_basis.has_percentage();
            let pair = (!matches!(ch.style.flex_basis, CssLength::Content)
                && (!basis_definite || ch.style.flex_grow > 0.0))
                .then(|| self.nowrap_flex_intrinsic_sizes(ch, font_px, root_font_px,
                    true, None, child_height_basis)).flatten();
            let content = pair.map_or_else(|| self.min_content_width_inner(
                ch, font_px, root_font_px, true, None, child_height_basis), |sizes| sizes.min_content);
            let content = self.intrinsic_min_width_floor(ch, font_px, root_font_px, child_height_basis)
                .map_or(content, |floor| content.max(floor));
            if count > 0 { minimum += gap; }
            minimum += content + outer;
            let mut main = if basis_definite {
                self.res_len(&ch.style.flex_basis, child_font, 0.0, root_font_px).max(0.0)
            } else if matches!(ch.style.flex_basis, CssLength::Content) {
                self.max_content_width_inner(ch, font_px, root_font_px, false, None, child_height_basis)
            } else {
                pair.map_or_else(|| self.max_content_width_inner(ch, font_px, root_font_px,
                    true, None, child_height_basis), |sizes| sizes.max_content)
            };
            if ch.style.flex_grow > 0.0
                && (basis_definite || matches!(ch.style.flex_basis, CssLength::Content)) {
                // Auto preferred width makes these two requests identical.
                // Pass eligibility excludes callbacks and subgrid subtrees.
                let mc = if self.can_reuse_flex_content_auto_max(ch) { main } else {
                    pair.map_or_else(|| self.max_content_width_inner(ch, font_px, root_font_px,
                        true, None, child_height_basis), |sizes| sizes.max_content)
                };
                if mc > main { main = mc; }
            }
            if !ch.style.min_width.is_auto() {
                let mut floor = self.res_len(&ch.style.min_width, child_font, 0.0, root_font_px);
                if ch.style.box_sizing == BoxSizing::BorderBox {
                    let edges = rb.padding_left + rb.padding_right + rb.border_left + rb.border_right;
                    floor = (floor - edges).max(0.0);
                }
                if floor > main { main = floor; }
            }
            maximum += main + outer;
            if count > 0 { maximum += gap; }
            count += 1;
        }
        self.intrinsic_measurement_memo.insert_scalar(key, Minimum, minimum);
        self.intrinsic_measurement_memo.insert_scalar(key, Maximum, maximum);
        Some(IntrinsicSizes { min_content: minimum, max_content: maximum })
    }

    fn min_content_width_inner(
        &self,
        node: &WebCore,
        parent_font_px: f32,
        root_font_px: f32,
        honor_width: bool,
        width_basis: Option<f32>,
        height_basis: IntrinsicHeightBasis,
    ) -> f32 {
        #[cfg(test)]
        crate::frame::inset_animation_work_tests::record("min-request", node.node_id);
        let _font_length_scope = self.enter_font_length_style(&node.style);
        self.check_geometry_cancellation();
        if !self.intrinsic_measurement_memo.is_active() {
            return self.min_content_width_uncached(node, parent_font_px, root_font_px,
                honor_width, width_basis, height_basis);
        }
        let key = intrinsic_measurement::IntrinsicKey::new(self, node,
            parent_font_px, root_font_px, honor_width, width_basis, height_basis);
        let kind = intrinsic_measurement::IntrinsicKind::Minimum;
        if let Some(value) = self.intrinsic_measurement_memo.get_scalar(key, kind) {
            return value;
        }
        let value = self.min_content_width_uncached(node, parent_font_px, root_font_px,
            honor_width, width_basis, height_basis);
        self.intrinsic_measurement_memo.insert_scalar(key, kind, value);
        value
    }

    fn min_content_width_uncached(
        &self,
        node: &WebCore,
        parent_font_px: f32,
        root_font_px: f32,
        honor_width: bool,
        width_basis: Option<f32>,
        height_basis: IntrinsicHeightBasis,
    ) -> f32 {
        let _hot = perf::node_span("intrinsic-min-evaluate", node.node_id);
        #[cfg(test)]
        MIN_CONTENT_EVALUATIONS.with(|count| count.set(count.get() + 1));
        if matches!(node.used_display(), Display::None) {
            return 0.0;
        }

        let font_px = node.style.font_size_px(parent_font_px, root_font_px);

        let content_height = self.intrinsic_content_height(node, font_px, root_font_px, width_basis, height_basis);
        let child_height_basis = IntrinsicHeightBasis { containing: content_height, forced_content: None };

        if let Some(w) =
            self.explicit_empty_pseudo_intrinsic_width(node, parent_font_px, root_font_px)
        {
            return w;
        }

        if node.used_display() == Display::Table && !node.has_css_replacement_image() {
            let content_min = if node.has_width_containment() {
                self.contained_intrinsic_width_for_node(node, font_px, root_font_px)
            } else {
                table::intrinsic_min_content_width(self, node, font_px, root_font_px)
            };
            if honor_width
                && !node.style.width.is_auto()
                && !node.style.width.has_percentage()
                && node.style.width.intrinsic().is_none()
            {
                let mut specified = self.res_len(&node.style.width, font_px, 0.0, root_font_px);
                if node.style.box_sizing == BoxSizing::BorderBox {
                    let rb = self.res_box(&node.style, font_px, 0.0, root_font_px);
                    specified = (specified
                        - rb.padding_left
                        - rb.padding_right
                        - rb.border_left
                        - rb.border_right)
                        .max(0.0);
                }
                return content_min.max(specified);
            }
            return content_min;
        }

        if honor_width && matches!(node.style.width, CssLength::MaxContent) {
            return self.max_content_width_inner(node, parent_font_px, root_font_px, false, width_basis, height_basis);
        }

        // CSS Sizing §5.2.2: cyclic percentages compress replaced elements,
        // including the form controls listed in §5.2.2.1, not button-like inputs.
        let compressible_replaced = node.has_css_replacement_image()
            || (node.is_image_element() && !node.uses_html_image_alt_flow())
            || matches!(node.tag.as_str(), "video" | "canvas" | "iframe" | "select"
                | "textarea" | "progress" | "meter" | "marquee")
            || (node.tag == "input" && !matches!(
                crate::html::forms::normalized_input_type(
                    node.attributes.get("type").map(String::as_str).unwrap_or("text")
                ),
                "button" | "reset" | "submit" | "color" | "file"
            ));
        if compressible_replaced && node.style.max_width.has_percentage() && width_basis.is_none()
        {
            return self
                .res_len(&node.style.max_width, font_px, 0.0, root_font_px)
                .max(0.0);
        }

        // Explicit width → use that directly
        if honor_width
            && !(node.is_pseudo_element() && node.used_display() == Display::Inline)
            && !node.style.width.is_auto()
            && node.style.width.intrinsic().is_none()
            && (!node.style.width.has_percentage() || width_basis.is_some())
        {
            return self.preferred_intrinsic_content_width(node, font_px, root_font_px, width_basis);
        }

        // css-sizing-4 §4: a box with a preferred aspect ratio and a DEFINITE
        // block size transfers that size through the ratio — in BOTH
        // directions. Only the width→height direction was implemented, so
        // `display:inline-block; aspect-ratio:2/1; height:100px` measured as
        // zero wide and collapsed, instead of 200.
        if honor_width {
            if let Some(w) = self.aspect_ratio_transferred_width(node, font_px, root_font_px) {
                return w;
            }
        }

        if node.has_width_containment() {
            return self.contained_intrinsic_width_for_node(node, font_px, root_font_px);
        }

        // A cyclic percentage width cannot make its containing block's
        // min-content size definite. Its fixed component still contributes.
        if compressible_replaced && node.style.width.has_percentage() && width_basis.is_none() {
            return self
                .res_len(&node.style.width, font_px, 0.0, root_font_px)
                .max(0.0);
        }

        // Replaced elements: the size they are shown at, ratio included.
        if let Some(w) = self.replaced_intrinsic_width(node, font_px, root_font_px, content_height) {
            return w;
        }

        if let Some(w) = self.text_control_intrinsic_content_width(node, font_px, root_font_px) {
            return w;
        }

        // Custom component: use cached dimensions (like a replaced element)
        if self.component_registry.get_component(&node.tag).is_some()
            || self.component_registry.map.contains_key(&node.tag)
        {
            return if node.component_width > 0.0 {
                node.component_width
            } else {
                // First call before layout — measure to get initial size
                if let Some(c) = self.component_registry.get_component(&node.tag) {
                    c.measure(node, 0.0).0
                } else if let Some(cb) = self.component_registry.map.get(&node.tag) {
                    (cb.measure)(node, 0.0).0
                } else {
                    0.0
                }
            };
        }

        #[cfg(test)]
        let eager_fallback = self.eager_intrinsic_fallback(node, font_px, root_font_px, true);

        // Text node or pseudo-element (::before/::after) with direct text content.
        // Pseudo-elements store content in node.text, not as #text children.
        let is_pseudo = matches!(node.tag.as_str(), "::before" | "::after");
        let has_direct_text = node.is_text_node() || (is_pseudo && !node.text.is_empty());
        if has_direct_text {
            let text = &node.text;
            if text.is_empty() {
                return 0.0;
            }
            if node.style.overflow_wrap == OverflowWrap::Anywhere
                || node.style.word_break == WordBreak::BreakWord
            {
                if let Some(width) =
                    self.inline_items_min_content_width(node, font_px, root_font_px)
                {
                    return width;
                }
            }
            if matches!(node.style.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre) {
                let text = if matches!(node.style.white_space, WhiteSpace::Nowrap) {
                    text.split_whitespace().collect::<Vec<_>>().join(" ")
                } else {
                    text.clone()
                };
                if text.is_empty() {
                    return 0.0;
                }
                let text = intrinsic_transformed_text(
                    &text,
                    node.style.text_transform,
                );
                return self.measure_text_with_css_spacing(
                    &text,
                    font_px,
                    &node.style,
                    root_font_px,
                );
            }
            let mut max_word = 0.0f32;
            for word in text.split(|c: char| c.is_ascii_whitespace()) {
                self.check_geometry_cancellation();
                if word.is_empty() {
                    continue;
                }
                let word = intrinsic_transformed_text(
                    word,
                    node.style.text_transform,
                );
                let w =
                    self.measure_text_with_css_spacing(&word, font_px, &node.style, root_font_px);
                if w > max_word {
                    max_word = w;
                }
            }
            return max_word;
        }

        // ⛔ A SINGLE-LINE ROW FLEX CONTAINER SUMS ITS ITEMS (css-flexbox-1
        // §9.9). Its min-content main size is computed exactly like the
        // max-content main size, but from the items' MIN-content
        // contributions — so the items sit side by side and their widths add.
        // Taking the max here reported `min-content` on a nowrap row flex as
        // the widest single item, which is what a wrap container does.
        let single_line_row_flex =
            matches!(node.used_display(), Display::Flex | Display::InlineFlex)
                && matches!(
                    node.style.flex_direction,
                    FlexDirection::Row | FlexDirection::RowReverse
                )
                && matches!(node.style.flex_wrap, FlexWrap::Nowrap);
        if single_line_row_flex {
            let gap = self.res_len(&node.style.column_gap, font_px, 0.0, root_font_px);
            let mut total = 0.0f32;
            let mut count = 0usize;
            for ch in node.effective_children() {
                self.check_geometry_cancellation();
                if matches!(ch.used_display(), Display::None) {
                    continue;
                }
                if matches!(ch.style.position, Position::Absolute | Position::Fixed) {
                    continue;
                }
                if self.empty_pseudo_lacks_intrinsic_contribution(ch, font_px, root_font_px) {
                    continue;
                }
                if ch.tag == "#text" && ch.text.chars().all(|c| c.is_ascii_whitespace()) {
                    continue;
                }
                let child_font = ch.style.font_size_px(font_px, root_font_px);
                let child_rbox = self.intrinsic_child_box(ch, child_font, 0.0, root_font_px);
                let child_outer = child_rbox.padding_left
                    + child_rbox.padding_right
                    + child_rbox.border_left
                    + child_rbox.border_right
                    + child_rbox.margin_left
                    + child_rbox.margin_right;
                if count > 0 {
                    total += gap;
                }
                #[cfg(test)]
                FLEX_INTRINSIC_PAIR_WORK.with(|work| {
                    let [visits, boxes] = work.get(); work.set([visits + 1, boxes + 1]);
                });
                let _measurements = (!self.intrinsic_measurement_memo.is_active()
                    && matches!(ch.style.min_width, CssLength::MinContent | CssLength::MaxContent)
                    && !ch.children.is_empty())
                    .then(|| self.intrinsic_measurement_memo.begin(self, ch));
                let content = self.min_content_width_inner(ch, font_px, root_font_px, true, None, child_height_basis);
                let content = self.intrinsic_min_width_floor(ch, font_px, root_font_px, child_height_basis)
                    .map_or(content, |minimum| content.max(minimum));
                total += content + child_outer;
                count += 1;
            }
            return total;
        }

        if let Some(sizes) = self.grid_intrinsic_column_sizes(node, font_px, root_font_px) {
            return sizes.min_content;
        }

        if matches!(node.style.white_space, WhiteSpace::Nowrap | WhiteSpace::Pre) {
            return self.max_content_width_inner(node, font_px, root_font_px, false, width_basis, height_basis);
        }

        if let Some(width) = inline_layout::vertical_intrinsic_physical_width(
            self, node, font_px, root_font_px, content_height, height_basis.containing,
        ) {
            let rb = self.res_box(&node.style, font_px, width_basis.unwrap_or(0.0), root_font_px);
            return self.clamp_intrinsic_content_width(node, &rb, font_px, root_font_px, width_basis, width);
        }

        if let Some(w) = self.inline_items_min_content_width(node, font_px, root_font_px) {
            return w;
        }

        // For containers: max of children's min-content widths
        let (generated_inline_w, own_text_w) = {
            #[cfg(test)]
            { eager_fallback.unwrap_or_else(|| self.intrinsic_fallback_widths(node, font_px, root_font_px, true)) }
            #[cfg(not(test))]
            { self.intrinsic_fallback_widths(node, font_px, root_font_px, true) }
        };
        let mut max_w = generated_inline_w.max(own_text_w);
        for ch in node.effective_children() {
            self.check_geometry_cancellation();
            if matches!(ch.used_display(), Display::None) {
                continue;
            }
            if matches!(ch.style.position, Position::Absolute | Position::Fixed) {
                continue;
            }
            if self.empty_pseudo_lacks_intrinsic_contribution(ch, font_px, root_font_px) {
                continue;
            }
            let child_font = ch.style.font_size_px(font_px, root_font_px);
            let child_rbox = self.intrinsic_child_box(ch, child_font, 0.0, root_font_px);
            let child_outer = child_rbox.padding_left
                + child_rbox.padding_right
                + child_rbox.border_left
                + child_rbox.border_right
                + child_rbox.margin_left
                + child_rbox.margin_right;
            let _measurements = (!self.intrinsic_measurement_memo.is_active()
                && matches!(ch.style.min_width, CssLength::MinContent | CssLength::MaxContent)
                && !ch.children.is_empty())
                .then(|| self.intrinsic_measurement_memo.begin(self, ch));
            let mut cw = self.min_content_width_inner(ch, font_px, root_font_px, true, None, child_height_basis) + child_outer;
            if let Some(minimum) = self.intrinsic_min_width_floor(ch, font_px, root_font_px, child_height_basis) {
                cw = cw.max(minimum + child_outer);
            } else if !ch.style.min_width.is_auto() && !ch.style.min_width.has_percentage() {
                let min_w = self.res_len(&ch.style.min_width, child_font, 0.0, root_font_px);
                cw = cw.max(if ch.style.box_sizing == BoxSizing::BorderBox {
                    min_w + child_rbox.margin_left + child_rbox.margin_right
                } else {
                    min_w + child_outer
                });
            }
            if cw > max_w {
                max_w = cw;
            }
        }
        max_w
    }

    pub fn max_content_width(&self, node: &WebCore, parent_font_px: f32, root_font_px: f32) -> f32 {
        self.max_content_width_inner(node, parent_font_px, root_font_px, true, None, IntrinsicHeightBasis::default())
    }

    /// Max-content width with the element's own `width` ignored, which is what
    /// `flex-basis: content` asks for (Flexbox §7.2.3): size from the content
    /// and disregard the specified size.
    pub fn max_content_width_of_content(
        &self,
        node: &WebCore,
        parent_font_px: f32,
        root_font_px: f32,
    ) -> f32 {
        self.max_content_width_inner(node, parent_font_px, root_font_px, false, None, IntrinsicHeightBasis::default())
    }

    fn preferred_intrinsic_content_width(
        &self,
        node: &WebCore,
        font_px: f32,
        root_font_px: f32,
        width_basis: Option<f32>,
    ) -> f32 {
        let basis = width_basis.unwrap_or(0.0);
        let rb = self.res_box(&node.style, font_px, basis, root_font_px);
        let edges = if node.style.box_sizing == BoxSizing::BorderBox {
            rb.padding_left + rb.padding_right + rb.border_left + rb.border_right
        } else {
            0.0
        };
        let content = |length: &CssLength| {
            (self.res_len(length, font_px, basis, root_font_px) - edges).max(0.0)
        };
        self.clamp_intrinsic_content_width(
            node, &rb, font_px, root_font_px, width_basis, content(&node.style.width),
        )
    }

    fn clamp_intrinsic_content_width(
        &self,
        node: &WebCore,
        rb: &ResolvedBox,
        font_px: f32,
        root_font_px: f32,
        width_basis: Option<f32>,
        width: f32,
    ) -> f32 {
        let basis = width_basis.unwrap_or(0.0);
        let edges = if node.style.box_sizing == BoxSizing::BorderBox {
            rb.padding_left + rb.padding_right + rb.border_left + rb.border_right
        } else {
            0.0
        };
        let content = |length: &CssLength| {
            (self.res_len(length, font_px, basis, root_font_px) - edges).max(0.0)
        };
        // Cyclic percentages and intrinsic keywords cannot be resolved from
        // the preferred width itself. Definite constraints still apply.
        let definite = |length: &CssLength| {
            !length.is_auto() && !length.is_none() && length.intrinsic().is_none()
                && (!length.has_percentage() || width_basis.is_some())
        };
        let min = if definite(&node.style.min_width) { content(&node.style.min_width) } else { 0.0 };
        let max = if definite(&node.style.max_width) { content(&node.style.max_width) } else { f32::MAX };
        width.max(min).min(max.max(min))
    }

    fn max_content_width_inner(
        &self,
        node: &WebCore,
        parent_font_px: f32,
        root_font_px: f32,
        honor_width: bool,
        width_basis: Option<f32>,
        height_basis: IntrinsicHeightBasis,
    ) -> f32 {
        #[cfg(test)]
        crate::frame::inset_animation_work_tests::record("max-request", node.node_id);
        let _font_length_scope = self.enter_font_length_style(&node.style);
        self.check_geometry_cancellation();
        if !self.intrinsic_measurement_memo.is_active() {
            return self.max_content_width_uncached(node, parent_font_px, root_font_px,
                honor_width, width_basis, height_basis);
        }
        let key = intrinsic_measurement::IntrinsicKey::new(self, node,
            parent_font_px, root_font_px, honor_width, width_basis, height_basis);
        let kind = intrinsic_measurement::IntrinsicKind::Maximum;
        if let Some(value) = self.intrinsic_measurement_memo.get_scalar(key, kind) {
            return value;
        }
        let value = self.max_content_width_uncached(node, parent_font_px, root_font_px,
            honor_width, width_basis, height_basis);
        self.intrinsic_measurement_memo.insert_scalar(key, kind, value);
        value
    }

    fn max_content_width_uncached(
        &self,
        node: &WebCore,
        parent_font_px: f32,
        root_font_px: f32,
        honor_width: bool,
        width_basis: Option<f32>,
        height_basis: IntrinsicHeightBasis,
    ) -> f32 {
        #[cfg(test)]
        MAX_CONTENT_EVALUATIONS.with(|count| count.set(count.get() + 1));
        if matches!(node.used_display(), Display::None) {
            return 0.0;
        }

        // Explicit width → use that directly (but skip percentages — they can't
        // resolve without a known containing width during intrinsic measurement).
        let font_px = node.style.font_size_px(parent_font_px, root_font_px);
        let content_height = self.intrinsic_content_height(node, font_px, root_font_px, width_basis, height_basis);
        let child_height_basis = IntrinsicHeightBasis { containing: content_height, forced_content: None };
        if let Some(w) =
            self.explicit_empty_pseudo_intrinsic_width(node, parent_font_px, root_font_px)
        {
            return w;
        }

        if honor_width
            && !(node.is_pseudo_element() && node.used_display() == Display::Inline)
            && !node.style.width.is_auto()
            && node.style.width.intrinsic().is_none()
            && (!node.style.width.has_percentage() || width_basis.is_some())
        {
            return self.preferred_intrinsic_content_width(node, font_px, root_font_px, width_basis);
        }

        // css-sizing-4 §4: a box with a preferred aspect ratio and a DEFINITE
        // block size transfers that size through the ratio — in BOTH
        // directions. Only the width→height direction was implemented, so
        // `display:inline-block; aspect-ratio:2/1; height:100px` measured as
        // zero wide and collapsed, instead of 200.
        if let Some(w) = self.aspect_ratio_transferred_width(node, font_px, root_font_px) {
            return w;
        }

        if node.has_width_containment() {
            return self.contained_intrinsic_width_for_node(node, font_px, root_font_px);
        }

        if node.used_display() == Display::Table && !node.has_css_replacement_image() {
            return table::intrinsic_max_content_width(self, node, font_px, root_font_px);
        }

        // Replaced elements: the size they are shown at, ratio included.
        if let Some(w) = self.replaced_intrinsic_width(node, font_px, root_font_px, content_height) {
            return w;
        }

        if let Some(w) = self.text_control_intrinsic_content_width(node, font_px, root_font_px) {
            return w;
        }

        // **An `<input>` button is sized by its LABEL, which is an attribute.**
        //
        // `submit`/`reset`/`button` are void elements: no children, no line
        // boxes, so the walk below measures nothing and an auto-width button
        // collapsed to its padding — a pill a few pixels wide with the label
        // spilling out beside it. `<button>` is unaffected because its label is
        // real content and gets measured like any other text.
        //
        // The UA-supplied default matters here too: a bare `<input
        // type=submit>` reads "Submit" in a browser and must be sized for that
        // word, not for the empty string.
        if node.tag == "input" {
            let input_type = crate::html::forms::normalized_input_type(
                node.attributes.get("type").map(String::as_str).unwrap_or(""));
            if matches!(input_type, "submit" | "reset" | "button") {
                let label = match node.attributes.get("value").map(String::as_str) {
                    Some(v) => v,
                    _ => match input_type {
                        "submit" => "Submit",
                        "reset" => "Reset",
                        _ => "",
                    },
                };
                return self.measure_text_for_style(label, font_px, &node.style);
            }
        }

        // Custom component: use cached dimensions (like a replaced element)
        if self.component_registry.get_component(&node.tag).is_some()
            || self.component_registry.map.contains_key(&node.tag)
        {
            return if node.component_width > 0.0 {
                node.component_width
            } else {
                if let Some(c) = self.component_registry.get_component(&node.tag) {
                    c.measure(node, f32::MAX).0
                } else if let Some(cb) = self.component_registry.map.get(&node.tag) {
                    (cb.measure)(node, f32::MAX).0
                } else {
                    0.0
                }
            };
        }

        #[cfg(test)]
        let eager_fallback = self.eager_intrinsic_fallback(node, font_px, root_font_px, false);

        // Text node or pseudo-element (::before/::after) with direct text content.
        let is_pseudo = matches!(node.tag.as_str(), "::before" | "::after");
        let has_direct_text = node.is_text_node() || (is_pseudo && !node.text.is_empty());
        if has_direct_text {
            let text = &node.text;
            if text.is_empty() {
                return 0.0;
            }
            // Collapse whitespace for normal white-space mode (CSS §4.1.1)
            let text = if matches!(
                node.style.white_space,
                WhiteSpace::Normal | WhiteSpace::Nowrap
            ) {
                let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
                collapsed
            } else {
                text.clone()
            };
            if text.is_empty() {
                return 0.0;
            }
            let text = intrinsic_transformed_text(
                &text,
                node.style.text_transform,
            );
            let w = self.measure_text_with_css_spacing(&text, font_px, &node.style, root_font_px);
            return w;
        }

        if let Some(sizes) = self.grid_intrinsic_column_sizes(node, font_px, root_font_px) {
            return sizes.max_content;
        }

        if let Some(width) = inline_layout::vertical_intrinsic_physical_width(
            self, node, font_px, root_font_px, content_height, height_basis.containing,
        ) {
            let rb = self.res_box(&node.style, font_px, width_basis.unwrap_or(0.0), root_font_px);
            return self.clamp_intrinsic_content_width(node, &rb, font_px, root_font_px, width_basis, width);
        }

        if let Some(w) = self.inline_items_max_content_width(node, font_px, root_font_px) {
            return w;
        }

        let is_row_flex = matches!(node.used_display(), Display::Flex | Display::InlineFlex)
            && matches!(
                node.style.flex_direction,
                FlexDirection::Row | FlexDirection::RowReverse
            );
        let _is_col_flex =
            matches!(node.used_display(), Display::Flex | Display::InlineFlex) && !is_row_flex;

        if is_row_flex {
            // Row flex: sum of children's max-content widths + their box model.
            let mut total = 0.0f32;
            let gap = self.res_len(&node.style.column_gap, font_px, 0.0, root_font_px);
            let mut count = 0usize;
            for ch in node.effective_children() {
                self.check_geometry_cancellation();
                if matches!(ch.used_display(), Display::None) {
                    continue;
                }
                if matches!(ch.style.position, Position::Absolute | Position::Fixed) {
                    continue;
                }
                if self.empty_pseudo_lacks_intrinsic_contribution(ch, font_px, root_font_px) {
                    continue;
                }
                if ch.tag == "#text" && ch.text.chars().all(|c| c.is_ascii_whitespace()) {
                    continue;
                }
                let child_font = ch.style.font_size_px(font_px, root_font_px);
                let child_rbox = self.intrinsic_child_box(ch, child_font, 0.0, root_font_px);
                let child_outer = child_rbox.padding_left
                    + child_rbox.padding_right
                    + child_rbox.border_left
                    + child_rbox.border_right
                    + child_rbox.margin_left
                    + child_rbox.margin_right;
                #[cfg(test)]
                FLEX_INTRINSIC_PAIR_WORK.with(|work| {
                    let [visits, boxes] = work.get(); work.set([visits + 1, boxes + 1]);
                });
                // Use flex-basis if it gives a definite length. `content` says
                // to measure the content, and a percentage has nothing to
                // resolve against during intrinsic measurement, so both fall
                // through to the content measurement rather than reading 0.
                let basis_is_definite = !ch.style.flex_basis.is_auto()
                    && !matches!(ch.style.flex_basis, CssLength::Content)
                    && !ch.style.flex_basis.has_percentage();
                let mut child_main = if basis_is_definite {
                    self.res_len(&ch.style.flex_basis, child_font, 0.0, root_font_px)
                        .max(0.0)
                } else if matches!(ch.style.flex_basis, CssLength::Content) {
                    self.max_content_width_inner(ch, font_px, root_font_px, false, None, child_height_basis)
                } else {
                    self.max_content_width_inner(ch, font_px, root_font_px, true, None, child_height_basis)
                };
                // ⛔ A GROWABLE ITEM CONTRIBUTES ITS MAX-CONTENT SIZE. `flex-basis`
                // is where the distribution STARTS, not a ceiling on what the
                // container needs to be (css-flexbox-1 §9.9). Reading a
                // `flex: 1 1 0` item's basis as its contribution made it count for
                // nothing, so `width: max-content` on the container came out as
                // wide as the remaining items alone.
                // Auto/percentage bases already measured this exact contribution.
                if ch.style.flex_grow > 0.0
                    && (basis_is_definite || matches!(ch.style.flex_basis, CssLength::Content))
                {
                    let mc = if self.can_reuse_flex_content_auto_max(ch) { child_main } else {
                        self.max_content_width_inner(ch, font_px, root_font_px, true, None, child_height_basis)
                    };
                    if mc > child_main {
                        child_main = mc;
                    }
                }
                // The item's own minimum still floors that contribution.
                if !ch.style.min_width.is_auto() {
                    let mut mw = self.res_len(&ch.style.min_width, child_font, 0.0, root_font_px);
                    if ch.style.box_sizing == BoxSizing::BorderBox {
                        let edges = child_rbox.padding_left + child_rbox.padding_right
                            + child_rbox.border_left + child_rbox.border_right;
                        mw = (mw - edges).max(0.0);
                    }
                    if mw > child_main {
                        child_main = mw;
                    }
                }
                let contribution = child_main + child_outer;
                total += contribution;
                if count > 0 {
                    total += gap;
                }
                count += 1;
            }
            return total;
        }

        // Column flex or block: max of children's max-content widths.
        // Exception: floated children sit side by side, so sum their widths.
        // ⛔ INLINE SIBLINGS SUM, BLOCK SIBLINGS MAX. max-content is the content
        // laid out with NO soft wrap opportunity taken (css-sizing-3 §5.1), so
        // everything that shares a line contributes its width to that line. A
        // plain max over all children measured `Hello <b>World</b>` as the wider
        // single word, and any shrink-to-fit box sized from it then wrapped.
        let (generated_inline_w, own_text_w) = {
            #[cfg(test)]
            { eager_fallback.unwrap_or_else(|| self.intrinsic_fallback_widths(node, font_px, root_font_px, false)) }
            #[cfg(not(test))]
            { self.intrinsic_fallback_widths(node, font_px, root_font_px, false) }
        };
        let mut max_w = generated_inline_w;
        let mut float_sum = 0.0f32;
        let mut run = generated_inline_w + own_text_w; // the inline run being accumulated
        let mut pending_collapsed_space = false;
        let mut pending_hanging_space = 0.0;
        for ch in node.effective_children() {
            self.check_geometry_cancellation();
            if matches!(ch.used_display(), Display::None) {
                continue;
            }
            if matches!(ch.style.position, Position::Absolute | Position::Fixed) {
                continue;
            }
            if self.empty_pseudo_lacks_intrinsic_contribution(ch, font_px, root_font_px) {
                continue;
            }
            if is_collapsed_whitespace_text(ch) {
                if run > 0.0 {
                    pending_collapsed_space = true;
                }
                continue;
            }
            if ch.is_text_node() && ch.style.white_space == WhiteSpace::PreWrap
                && ch.text.chars().all(|c| matches!(c, ' ' | '\t'))
            {
                // Preserved pre-wrap spaces contribute between inline boxes,
                // but hang rather than enlarge max-content at the line end.
                pending_hanging_space += self.max_content_width_inner(
                    ch, font_px, root_font_px, true, None, child_height_basis);
                continue;
            }
            let child_font = ch.style.font_size_px(font_px, root_font_px);
            let child_rbox = self.intrinsic_child_box(ch, child_font, 0.0, root_font_px);
            let child_outer = child_rbox.padding_left
                + child_rbox.padding_right
                + child_rbox.border_left
                + child_rbox.border_right
                + child_rbox.margin_left
                + child_rbox.margin_right;
            let child_content = self.max_content_width_inner(
                ch, font_px, root_font_px, true, None, child_height_basis);
            let cw = self.clamp_intrinsic_content_width(
                ch, &child_rbox, child_font, root_font_px, None, child_content) + child_outer;
            if !matches!(ch.style.float, Float::None) {
                float_sum += cw;
                // A float shares available inline space with the current run;
                // taking only the larger width drops its inline sibling.
                max_w = max_w.max(float_sum + run);
                continue;
            }
            if ch.tag == "br" {
                max_w = max_w.max(run + float_sum);
                run = 0.0;
                pending_collapsed_space = false;
                pending_hanging_space = 0.0;
                continue;
            }
            if ch.style.is_inline_level() {
                run += pending_hanging_space;
                pending_hanging_space = 0.0;
                let starts_with_space = inline_subtree_starts_with_collapsible_space(ch);
                let ends_with_space = inline_subtree_ends_with_collapsible_space(ch);
                if (pending_collapsed_space || (starts_with_space && run > 0.0)) && cw > 0.0 {
                    run += self.measure_text_cached(
                        " ",
                        font_px,
                        node.style.used_font_weight(),
                        node.style.font_style,
                        &node.style.font_family,
                    );
                }
                pending_collapsed_space = false;
                run += cw;
                if ends_with_space && run > 0.0 {
                    pending_collapsed_space = true;
                }
            } else {
                // A block-level child ends the current line and owns its own.
                max_w = max_w.max(run + float_sum);
                run = 0.0;
                pending_collapsed_space = false;
                pending_hanging_space = 0.0;
                if cw > max_w {
                    max_w = cw;
                }
            }
        }
        if run > max_w {
            max_w = run;
        }
        // Inline content beside floats needs both contributions, not their max.
        max_w.max(float_sum + run)
    }

    fn grid_intrinsic_column_sizes(
        &self,
        node: &WebCore,
        font_px: f32,
        root_font_px: f32,
    ) -> Option<IntrinsicSizes> {
        if !matches!(node.used_display(), Display::Grid | Display::InlineGrid)
            || !self.intrinsic_measurement_memo.is_active()
        {
            return grid::intrinsic_column_sizes(self, node, font_px, root_font_px);
        }
        let key = intrinsic_measurement::IntrinsicKey::new(self, node,
            font_px, root_font_px, false, None, IntrinsicHeightBasis::default());
        let kind = intrinsic_measurement::PairedKind::Grid;
        if let Some(value) = self.intrinsic_measurement_memo.get_pair(key, kind) {
            return value;
        }
        let value = grid::intrinsic_column_sizes(self, node, font_px, root_font_px);
        self.intrinsic_measurement_memo.insert_pair(key, kind, value);
        value
    }

    fn inline_items_content_sizes_uncached(
        &self,
        node: &WebCore,
        font_px: f32,
        root_font_px: f32,
        requested: Option<intrinsic_measurement::IntrinsicKind>,
    ) -> Option<IntrinsicSizes> {
        if matches!(
            node.used_display(),
            Display::Flex
                | Display::InlineFlex
                | Display::Grid
                | Display::InlineGrid
                | Display::Table
                | Display::TableRow
                | Display::TableRowGroup
                | Display::TableHeaderGroup
                | Display::TableFooterGroup
                | Display::TableColumnGroup
                | Display::TableColumn
        ) {
            return None;
        }
        if !self.inline_subtree_can_use_item_intrinsic(node, font_px, root_font_px, true) {
            return None;
        }
        if self.is_atomic_inline_for_intrinsic(node, font_px, root_font_px)
            && (!node.text.is_empty()
                || !node.style.before_content.is_empty()
                || !node.style.after_content.is_empty())
        {
            return None;
        }

        #[cfg(test)]
        INLINE_INTRINSIC_COLLECTIONS.with(|count| count.set(count.get() + 1));
        let mut items = Vec::new();
        let mut text_offset = 0usize;
        let mut previous_collapsible_space = false;
        let mut continuations = None;
        if self.is_atomic_inline_for_intrinsic(node, font_px, root_font_px)
            || matches!(node.style.position, Position::Absolute | Position::Fixed)
        {
            for (idx, child) in node.effective_children().iter().enumerate() {
                inline_layout::collect_intrinsic_items_with_continuations::<false>(
                    self,
                    child,
                    font_px,
                    root_font_px,
                    &mut items,
                    &mut text_offset,
                    idx,
                    true,
                    &[],
                    &mut previous_collapsible_space,
                    node.style.direction, &mut continuations,
                );
            }
        } else {
            inline_layout::collect_intrinsic_items_with_continuations::<true>(
                self,
                node,
                font_px,
                root_font_px,
                &mut items,
                &mut text_offset,
                0,
                false,
                &[],
                &mut previous_collapsible_space,
                node.style.direction, &mut continuations,
            );
        }

        if items.is_empty() {
            return None;
        }
        if let Some(plan) = continuations.as_mut() { plan.finish(); }
        let indent = self.res_len(&node.style.text_indent, font_px, 0.0, root_font_px);
        Some(IntrinsicSizes {
            min_content: if requested == Some(intrinsic_measurement::IntrinsicKind::Maximum) {
                0.0
            } else if let Some(plan) = continuations.as_ref() {
                inline_items_min_content_with_continuations(&items, Some(plan))
            } else { inline_items_min_content_advance(&items) },
            max_content: if requested == Some(intrinsic_measurement::IntrinsicKind::Minimum) {
                0.0
            } else {
                let advance = if let Some(plan) = continuations.as_ref() {
                    inline_items_max_content_with_continuations(&items, indent, Some(plan))
                } else { inline_items_max_content_advance(&items, indent) };
                (advance + indent).max(0.0)
            },
        })
    }

    fn inline_items_content_sizes(
        &self,
        node: &WebCore,
        font_px: f32,
        root_font_px: f32,
        requested: intrinsic_measurement::IntrinsicKind,
    ) -> Option<IntrinsicSizes> {
        if !self.intrinsic_measurement_memo.is_active() {
            return self.inline_items_content_sizes_uncached(node, font_px, root_font_px, Some(requested));
        }
        let key = intrinsic_measurement::IntrinsicKey::new(self, node,
            font_px, root_font_px, false, None, IntrinsicHeightBasis::default());
        let kind = intrinsic_measurement::PairedKind::Inline;
        if let Some(value) = self.intrinsic_measurement_memo.get_pair(key, kind) {
            return value;
        }
        let value = self.inline_items_content_sizes_uncached(node, font_px, root_font_px, None);
        self.intrinsic_measurement_memo.insert_pair(key, kind, value);
        value
    }

    fn inline_items_min_content_width(
        &self, node: &WebCore, font_px: f32, root_font_px: f32,
    ) -> Option<f32> {
        self.inline_items_content_sizes(node, font_px, root_font_px,
            intrinsic_measurement::IntrinsicKind::Minimum).map(|sizes| sizes.min_content)
    }

    fn inline_items_max_content_width(
        &self, node: &WebCore, font_px: f32, root_font_px: f32,
    ) -> Option<f32> {
        self.inline_items_content_sizes(node, font_px, root_font_px,
            intrinsic_measurement::IntrinsicKind::Maximum).map(|sizes| sizes.max_content)
    }

    fn inline_subtree_can_use_item_intrinsic(
        &self,
        node: &WebCore,
        font_px: f32,
        root_font_px: f32,
        is_root: bool,
    ) -> bool {
        if matches!(node.used_display(), Display::None)
            || (!is_root && matches!(node.style.position, Position::Absolute | Position::Fixed))
        {
            return true;
        }
        if !matches!(node.style.float, Float::None) {
            return false;
        }
        if !is_root && self.is_atomic_inline_for_intrinsic(node, font_px, root_font_px) {
            return false;
        }
        if !is_root
            && !node.is_text_node()
            && !node.style.is_inline_level()
            && !matches!(node.used_display(), Display::Contents)
        {
            return false;
        }
        node.effective_children().iter().all(|child| {
            self.inline_subtree_can_use_item_intrinsic(child, font_px, root_font_px, false)
        })
    }

    fn is_atomic_inline_for_intrinsic(
        &self,
        node: &WebCore,
        font_px: f32,
        root_font_px: f32,
    ) -> bool {
        matches!(
            node.used_display(),
            Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
        ) || node.has_css_replacement_image()
            || (node.is_image_element() && !node.uses_html_image_alt_flow())
            || matches!(
                node.tag.as_str(),
                "svg" | "canvas" | "video" | "iframe" | "input" | "select" | "textarea" | "button"
            )
            || self
                .replaced_intrinsic_width(node, font_px, root_font_px, None)
                .is_some()
    }

    #[cfg(test)]
    fn eager_intrinsic_fallback(&self, node: &WebCore, font_px: f32, root_font_px: f32,
        minimum: bool) -> Option<(f32, f32)> {
        if !INTRINSIC_PREPARATION_BASELINE.with(|flag| flag.get()) { return None; }
        INTRINSIC_PREPARATION_WORK.with(|work| {
            let mut counts = work.get(); counts[0] += 1; work.set(counts);
        });
        let _discarded = self.res_box(&node.style, font_px, 0.0, root_font_px);
        Some(self.intrinsic_fallback_widths(node, font_px, root_font_px, minimum))
    }

    fn intrinsic_fallback_widths(&self, node: &WebCore, font_px: f32, root_font_px: f32,
        minimum: bool) -> (f32, f32) {
        #[cfg(test)]
        INTRINSIC_PREPARATION_WORK.with(|work| {
            let mut counts = work.get(); counts[1] += 1; counts[2] += 1; work.set(counts);
        });
        let generated = self.generated_inline_content_width(node, font_px, root_font_px);
        let direct = if minimum { self.min_content_width_of_direct_text(node, font_px, root_font_px) }
            else { self.max_content_width_of_direct_text(node, font_px, root_font_px) };
        (generated, direct)
    }

    fn generated_inline_content_width(
        &self,
        node: &WebCore,
        font_px: f32,
        root_font_px: f32,
    ) -> f32 {
        self.generated_content_width(
            &node.style.before_content,
            node.style.before_style.as_deref(),
            font_px,
            root_font_px,
        ) + self.generated_content_width(
            &node.style.after_content,
            node.style.after_style.as_deref(),
            font_px,
            root_font_px,
        )
    }

    fn min_content_width_of_direct_text(
        &self,
        node: &WebCore,
        font_px: f32,
        root_font_px: f32,
    ) -> f32 {
        if node.is_text_node() || node.inline_text_source().is_empty() {
            return 0.0;
        }
        node.inline_text_source()
            .split(|c: char| c.is_ascii_whitespace())
            .filter(|word| !word.is_empty())
            .map(|word| {
                let transformed = intrinsic_transformed_text(
                    word,
                    node.style.text_transform,
                );
                self.measure_text_with_css_spacing(&transformed, font_px, &node.style, root_font_px)
            })
            .fold(0.0_f32, f32::max)
    }

    fn max_content_width_of_direct_text(
        &self,
        node: &WebCore,
        font_px: f32,
        root_font_px: f32,
    ) -> f32 {
        if node.is_text_node() || node.inline_text_source().is_empty() {
            return 0.0;
        }
        let text = if matches!(
            node.style.white_space,
            WhiteSpace::Normal | WhiteSpace::Nowrap
        ) {
            node.inline_text_source().split_whitespace().collect::<Vec<_>>().join(" ")
        } else {
            node.inline_text_source().to_owned()
        };
        if text.is_empty() {
            return 0.0;
        }
        let text = intrinsic_transformed_text(
            &text,
            node.style.text_transform,
        );
        self.measure_text_with_css_spacing(&text, font_px, &node.style, root_font_px)
    }

    fn generated_content_width(
        &self,
        content: &str,
        style: Option<&ComputedStyle>,
        parent_font_px: f32,
        root_font_px: f32,
    ) -> f32 {
        let Some(style) = style else {
            if content.is_empty() {
                return 0.0;
            }
            return self.measure_text_cached_with_stretch(
                content,
                parent_font_px,
                FontWeight::Normal,
                FontStyle::Normal,
                "",
                100.0,
            );
        };
        // Boxless and out-of-flow pseudos do not contribute to intrinsic sizing.
        if !inline_layout::generated_inline_content_in_flow(style) {
            return 0.0;
        }
        let font_px = style.font_size_px(parent_font_px, root_font_px);
        let rb = self.res_box(style, font_px, 0.0, root_font_px);
        let inline_width_ignored = matches!(style.display, Display::Inline);
        let transformed = intrinsic_transformed_text(
            content,
            style.text_transform,
        );
        let content_w =
            if !inline_width_ignored && !style.width.is_auto() && !style.width.has_percentage() {
                self.res_len(&style.width, font_px, 0.0, root_font_px)
            } else if transformed.is_empty() {
                0.0
            } else {
                self.measure_text_with_css_spacing(&transformed, font_px, style, root_font_px)
            };
        content_w.max(0.0)
            + rb.margin_left
            + rb.border_left
            + rb.padding_left
            + rb.padding_right
            + rb.border_right
            + rb.margin_right
    }

    /// Detach work belonging to a replaced document, without deleting shared font data.
    pub(crate) fn reset_document_font_requests(&mut self) {
        self.pending_fonts.clear();
        self.fonts_in_flight = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        self.scheduled_font_faces.clear();
        self.scheduled_local_font_bindings.clear();
        self.scheduled_remote_font_bindings.clear();
        self.loaded_remote_font_ids.clear();
        self.pending_font_bindings.clear();
        self.font_request_pages.clear();
        self.font_request_started.clear();
        self.visible_font_requests.clear();
        self.visible_font_snapshot = None;
        self.visible_font_cache = None;
        self.font_task_handles.clear();
        self.deferred_font_demands.clear();
        self.failed_font_sources.clear();
        self.cached_font_families = None;
    }

    /// Prepare URL sources on font workers; only local(name) lookup and ready
    /// font installation touch the owning thread's font database.
    pub fn load_font_faces(
        &mut self,
        faces: &[crate::css::FontFaceDecl],
        base_url: &str,
        document_text: &str,
    ) {
        if let Some(fs_ptr) = self.font_system {
            let mut expired_retries = Vec::new();
            let mut retry_now = None;
            let started = &self.font_request_started;
            self.deferred_font_demands
                .retain(|(queued, _, retry)| {
                    if !faces.contains(queued) { return true; }
                    if *retry && !font_retry_can_start(queued, started.get(queued).copied(),
                        *retry_now.get_or_insert_with(std::time::Instant::now)) {
                        expired_retries.push(queued.clone());
                    }
                    false
                });
            let fs = unsafe { &mut *fs_ptr };
            let coverage = (!document_text.is_empty())
                .then(|| crate::css::font_face::UnicodeTextCoverage::new(document_text));

            // ── Phase 1: Resolve each @font-face to its best fetchable URL ──────
            let mut remote = Vec::new();
            let mut sorted_faces = faces.to_vec();
            sorted_faces.sort_by_key(|face| {
                (
                    !self.visible_font_requests.contains(face),
                    !is_latin_font_face(face),
                )
            });

            for face in &sorted_faces {
                if expired_retries.contains(face) { continue; }
                if coverage
                    .as_ref()
                    .is_some_and(|coverage| !coverage.intersects(face.unicode_range.as_deref()))
                {
                    continue;
                }
                self.font_request_started
                    .entry(face.clone())
                    .or_insert_with(std::time::Instant::now);
                let mut found = false;
                let parsed_sources;
                let sources = if face.sources.is_empty() {
                    parsed_sources = crate::css::font_face::parse_font_face_sources(&face.src);
                    parsed_sources.as_slice()
                } else {
                    face.sources.as_slice()
                };
                for source in sources {
                    if found {
                        break;
                    }
                    if !font_source_formats_supported(source) {
                        continue;
                    };
                    if !font_source_techs_supported(source) {
                        continue;
                    }
                    let url_inner = match &source.kind {
                        crate::css::FontFaceSourceKind::Local(name) => {
                            let key = (name.clone(), face.clone());
                            if self.scheduled_local_font_bindings.contains(&key) {
                                found = true;
                                continue;
                            }
                            found = load_local_font_face(fs, face, name);
                            if found {
                                self.scheduled_local_font_bindings.insert(key);
                            }
                            continue;
                        }
                        crate::css::FontFaceSourceKind::Url(url) => url.as_str(),
                    };

                    // Strip fragment (#iefix etc.)
                    let url_clean = url_inner.split('#').next().unwrap_or(url_inner);
                    // Strip query string for extension check
                    let url_for_ext = url_clean.split('?').next().unwrap_or(url_clean);

                    // SVG fonts were removed from browsers. EOT, WOFF and
                    // modern SFNT sources pass through the font decoder.
                    if url_for_ext
                        .get(url_for_ext.len().saturating_sub(4)..)
                        .is_some_and(|ext| ext.eq_ignore_ascii_case(".svg"))
                    {
                        continue;
                    }

                    let resolved = if url_inner.starts_with("data:") {
                        url_inner.to_string()
                    } else {
                        crate::html::resolve_url(url_clean, base_url)
                    };
                    if self.failed_font_sources.contains(&resolved) {
                        continue;
                    }
                    let key = resolved.clone();
                    if !resolved.is_empty() {
                        if self.visible_font_requests.contains(face) {
                            if let Some(handle) = self.font_task_handles.get(&resolved) {
                                handle.promote();
                            }
                        }
                        if self
                            .scheduled_remote_font_bindings
                            .insert((resolved.clone(), face.clone()))
                        {
                            if let Some(ids) = self.loaded_remote_font_ids.get(&resolved) {
                                register_css_font_face_alias(fs, face, ids);
                            } else {
                                let bindings = self
                                    .pending_font_bindings
                                    .entry(resolved.clone())
                                    .or_default();
                                let first = bindings.is_empty();
                                bindings.push(face.clone());
                                if first {
                                    remote.push((resolved.clone(), vec![face.clone()]));
                                    self.font_request_pages
                                        .insert(resolved.clone(), base_url.to_string());
                                }
                            }
                            self.scheduled_font_faces.insert(key);
                        }
                        found = true;
                    }
                }
            }

            // Preparation workers never receive the live font system.
            if !remote.is_empty() {
                let trace_fonts = std::env::var("WEBCORE_TRACE_FONTS").as_deref() == Ok("1");
                let (tx, rx) = std::sync::mpsc::channel::<PendingFontResult>();
                let in_flight = self.fonts_in_flight.clone();
                let cache_dir = self.resource_cache_dir.clone();
                in_flight.fetch_add(remote.len(), std::sync::atomic::Ordering::SeqCst);

                for (url, faces) in remote {
                    let sender = tx.clone();
                    let counter = in_flight.clone();
                    let cache_dir = cache_dir.clone();
                    let page_url = base_url.to_string();
                    let requested_at = faces
                        .iter()
                        .filter_map(|face| self.font_request_started.get(face).copied())
                        .min()
                        .unwrap_or_else(std::time::Instant::now);
                    let priority = if self
                        .pending_font_bindings
                        .get(&url)
                        .is_some_and(|bindings| {
                            bindings
                                .iter()
                                .any(|face| self.visible_font_requests.contains(face))
                        }) {
                        crate::FontResourcePriority::Visible
                    } else {
                        crate::FontResourcePriority::Background
                    };
                    trace_font_readiness!("event=schedule db={:p} url={:?} families={:?} requested_at={:?}",
                        fs.db(), url, faces.iter().map(|face| face.family.as_str()).collect::<Vec<_>>(), requested_at);
                    let task_url = url.clone();
                    let handle = crate::spawn_font_resource_task(priority, move || {
                        let _in_flight = crate::ResourceInFlightGuard(counter);
                        let result =
                            prepare_font_source_bytes(&url, cache_dir.as_deref(), &page_url);
                        if let Some(prepared) = result {
                            if trace_fonts {
                                let display_url = if url.starts_with("data:") {
                                    format!("{}...", url.chars().take(80).collect::<String>())
                                } else {
                                    url.clone()
                                };
                                eprintln!(
                                    "  Font loaded: {} face(s) ({} decoded sfnt bytes) from {}",
                                    prepared.faces.len(),
                                    prepared.bytes.len(),
                                    display_url
                                );
                            }
                            let completed_at = std::time::Instant::now();
                            let sent = sender.send(PendingFontResult {
                                faces,
                                url,
                                bytes: Some(prepared.bytes),
                                prepared_faces: Some(prepared.faces),
                                requested_at,
                                completed_at,
                            }).is_ok();
                            trace_font_readiness!("event=sent ok=true sent={} requested_at={:?} completed_at={:?}",
                                sent, requested_at, completed_at);
                        } else {
                            if trace_fonts {
                                let display_url: String = url.chars().take(160).collect();
                                eprintln!("  Font preparation failed: {display_url}");
                            }
                            let completed_at = std::time::Instant::now();
                            let sent = sender.send(PendingFontResult {
                                faces,
                                url,
                                bytes: None,
                                prepared_faces: None,
                                requested_at,
                                completed_at,
                            }).is_ok();
                            trace_font_readiness!("event=sent ok=false sent={} requested_at={:?} completed_at={:?}",
                                sent, requested_at, completed_at);
                        }
                    });
                    self.font_task_handles.insert(task_url, handle);
                }
                self.pending_fonts.push(rx);
            }
        }
    }

    pub(crate) fn prioritize_visible_font_tasks(&mut self, doc: &Document) {
        if self.font_system.is_none()
            || (self.font_task_handles.is_empty() && doc.stylesheet.font_faces.is_empty())
        {
            return;
        }
        let snapshot = VisibleFontDemandSnapshot::capture(doc);
        if self.visible_font_snapshot == Some(snapshot) {
            return;
        }
        if self.font_task_handles.is_empty()
            && self.deferred_font_demands.is_empty()
            && doc
                .stylesheet
                .font_faces
                .iter()
                .all(|face| self.font_request_started.contains_key(face))
        {
            self.visible_font_snapshot = Some(snapshot);
            self.visible_font_cache = None;
            return;
        }
        if !self.update_visible_font_demand(doc) {
            return;
        }
        for face in &doc.stylesheet.font_faces {
            if self.visible_font_requests.contains(face)
                && !self.font_request_started.contains_key(face)
            {
                self.font_request_started
                    .insert(face.clone(), std::time::Instant::now());
                self.deferred_font_demands
                    .push_back((face.clone(), doc.base_url.clone(), false));
            }
        }
        let visible = &self.visible_font_requests;
        self.deferred_font_demands
            .make_contiguous()
            .sort_by_key(|(face, _, _)| !visible.contains(face));
    }

    fn update_visible_font_demand(&mut self, doc: &Document) -> bool {
        let snapshot = VisibleFontDemandSnapshot::capture(doc);
        if self.visible_font_snapshot == Some(snapshot) {
            return false;
        }
        let incremental = self.visible_font_snapshot.is_some_and(|previous| {
            let mut unchanged = snapshot;
            unchanged.font_usage_generation = previous.font_usage_generation;
            unchanged == previous
                && snapshot.font_usage_generation >= previous.font_usage_generation
                && doc.font_usage_wide_generation <= previous.font_usage_generation
                && self
                    .visible_font_cache
                    .as_mut()
                    .is_some_and(|cache| cache.refresh_nodes(doc, previous.font_usage_generation))
        });
        if !incremental {
            self.visible_font_cache = Some(VisibleFontDemandCache::build(doc));
            #[cfg(test)]
            {
                self.visible_font_scans += 1;
            }
        }
        self.visible_font_requests = self.visible_font_cache.as_ref().unwrap().requests();
        let visible = &self.visible_font_requests;
        self.deferred_font_demands
            .make_contiguous()
            .sort_by_key(|(face, _, _)| !visible.contains(face));
        let updates: Vec<_> = self
            .pending_font_bindings
            .iter()
            .filter_map(|(url, bindings)| {
                let handle = self.font_task_handles.get(url)?;
                let priority = if bindings
                    .iter()
                    .any(|face| self.visible_font_requests.contains(face))
                {
                    crate::FontResourcePriority::Visible
                } else {
                    crate::FontResourcePriority::Background
                };
                Some((handle, priority))
            })
            .collect();
        crate::reprioritize_font_resource_tasks(&updates);
        self.visible_font_snapshot = Some(snapshot);
        true
    }

    /// Load font face bytes directly into this engine's font system.
    pub fn load_font_face_bytes(
        &mut self,
        face: &crate::css::FontFaceDecl,
        bytes: Vec<u8>,
    ) -> bool {
        self.load_font_face_bytes_for_page(face, bytes, "")
    }

    /// Register a font supplied directly by the embedder. A document URL is
    /// required when an EOT RootString restricts where the font may be used.
    pub fn load_font_face_bytes_for_page(
        &mut self,
        face: &crate::css::FontFaceDecl,
        bytes: Vec<u8>,
        page_url: &str,
    ) -> bool {
        let fs = match self.font_system {
            Some(ptr) => unsafe { &mut *ptr },
            None => return false,
        };
        load_font_face_bytes_for_page(fs, face, std::sync::Arc::new(bytes), page_url)
    }

    /// Poll for fonts that have arrived from background threads.
    /// Returns `true` if any new fonts were loaded (caller should re-layout).
    pub fn poll_pending_fonts(&mut self) -> bool {
        self.poll_pending_fonts_budgeted(usize::MAX, std::time::Duration::from_secs(60))
    }

    /// Poll a bounded amount of remote font work. Browser shells use this path
    /// so a page with many webfonts cannot monopolize a UI frame the moment
    /// those fetches complete.
    /// Returns true only when faces or metrics changed, including synchronous
    /// next-source installation; failed completions alone do not request layout.
    pub fn poll_pending_fonts_budgeted(
        &mut self,
        max_fonts: usize,
        max_time: std::time::Duration,
    ) -> bool {
        self.poll_font_results_budgeted(max_fonts, max_time, true)
    }

    /// Consume only delivered results; ordinary resource polling owns request starts.
    pub(crate) fn poll_ready_fonts_budgeted(
        &mut self, max_fonts: usize, max_time: std::time::Duration,
    ) -> bool {
        self.poll_font_results_budgeted(max_fonts, max_time, false)
    }

    fn poll_font_results_budgeted(
        &mut self, max_fonts: usize, max_time: std::time::Duration, start_requests: bool,
    ) -> bool {
        trace_font_readiness!("event=poll-enter engine={:p} db={:?} pending={} deferred={} max={}",
            self, self.font_system.map(|p| unsafe { (&*p).db() as *const _ }),
            self.pending_fonts.len(), self.deferred_font_demands.len(), max_fonts);
        if max_fonts == 0 || !self.has_pending_fonts() {
            return false;
        }
        let fs_ptr = match self.font_system {
            Some(ptr) => ptr,
            None => return false,
        };

        // Lookup-cache resets are not geometry changes. Include metric revisions
        // so a synchronous retry/alias update cannot disappear behind equal counts.
        let before_fonts = inline_layout::font_paint_cache_scope(unsafe { &*fs_ptr });
        let start = std::time::Instant::now();
        let time_limited = !max_time.is_zero();
        let mut processed = 0usize;
        // Demand changes can arrive through paint-only native input. Start
        // requests at the existing font batch boundary; local/cached aliases
        // must not be installed earlier than the caller's geometry commit.
        while start_requests && !self.deferred_font_demands.is_empty() {
            let (face, page_url, retry) = self.deferred_font_demands.pop_front().unwrap();
            if !retry || font_retry_can_start(&face,
                self.font_request_started.get(&face).copied(), std::time::Instant::now()) {
                self.load_font_faces(std::slice::from_ref(&face), &page_url, "");
            }
            processed += 1;
            if processed >= max_fonts || (time_limited && start.elapsed() >= max_time) {
                let changed = inline_layout::font_paint_cache_scope(unsafe { &*fs_ptr }) != before_fonts;
                trace_font_readiness!("event=poll-exit db={:p} changed={} processed={} deferred_budget=true",
                    unsafe { (&*fs_ptr).db() }, changed, processed);
                return changed;
            }
        }
        let fs = unsafe { &mut *fs_ptr };
        let mut stopped_early = false;
        let mut retries = Vec::new();
        let mut disconnected = Vec::new();
        for (index, rx) in self.pending_fonts.iter().enumerate() {
            loop {
                let mut result = match rx.try_recv() {
                    Ok(result) => result,
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        disconnected.push(index);
                        break;
                    }
                };
                trace_font_readiness!("event=consume db={:p} url={:?} ok={} requested_at={:?} completed_at={:?} queued_us={}",
                    fs.db(), result.url, result.bytes.is_some(), result.requested_at, result.completed_at,
                    result.completed_at.elapsed().as_micros());
                self.font_task_handles.remove(&result.url);
                if let Some(bindings) = self.pending_font_bindings.remove(&result.url) {
                    result.faces = bindings;
                }
                if let Some(bytes) = result.bytes {
                    let faces: Vec<_> = result
                        .faces
                        .into_iter()
                        .filter(|face| {
                            let requested = self
                                .font_request_started
                                .get(face)
                                .copied()
                                .unwrap_or(result.requested_at);
                            font_face_can_swap(
                                face,
                                result.completed_at.saturating_duration_since(requested),
                            )
                        })
                        .collect();
                    if !faces.is_empty() {
                        let ids = self
                            .loaded_remote_font_ids
                            .entry(result.url.clone())
                            .or_insert_with(|| {
                                if let Some(prepared) = result.prepared_faces {
                                    prepared
                                        .into_iter()
                                        .map(|mut face| {
                                            face.id = fontdb::ID::dummy();
                                            fs.db_mut().push_face_info(face)
                                        })
                                        .collect()
                                } else {
                                    load_font_bytes(fs, bytes)
                                }
                            });
                        if !ids.is_empty() {
                            for face in &faces {
                                register_css_font_face_alias(fs, face, ids);
                            }
                        } else {
                            self.scheduled_font_faces.remove(&result.url);
                            retries.push((result.url.clone(), faces));
                            self.failed_font_sources.insert(result.url);
                        }
                    }
                } else {
                    self.scheduled_font_faces.remove(&result.url);
                    retries.push((result.url.clone(), result.faces));
                    self.failed_font_sources.insert(result.url);
                }
                processed += 1;
                if processed >= max_fonts || (time_limited && start.elapsed() >= max_time) {
                    stopped_early = true;
                    break;
                }
            }
            if stopped_early {
                break;
            }
        }

        // Empty is not completion: a sender can enqueue after this poll.
        // Disconnected is observed only after that receiver's queued results drain.
        for index in disconnected.into_iter().rev() {
            self.pending_fonts.remove(index);
        }

        // Source failure must progress even when the caller uses layout_no_cascade.
        for (source, faces) in retries {
            if let Some(page_url) = self.font_request_pages.get(&source).cloned() {
                let now = std::time::Instant::now();
                let faces: Vec<_> = faces
                    .into_iter()
                    .filter(|face| {
                        font_retry_can_start(face, self.font_request_started.get(face).copied(), now)
                    })
                    .collect();
                if !faces.is_empty() {
                    if start_requests {
                        self.load_font_faces(&faces, &page_url, "");
                    } else {
                        self.deferred_font_demands.extend(faces.into_iter()
                            .map(|face| (face, page_url.clone(), true)));
                    }
                }
            }
        }

        let changed = inline_layout::font_paint_cache_scope(unsafe { &*fs_ptr }) != before_fonts;
        trace_font_readiness!("event=poll-exit db={:p} changed={} processed={} stopped_early={}",
            unsafe { (&*fs_ptr).db() }, changed, processed, stopped_early);
        changed
    }

    /// Returns `true` if there are still font fetches in flight.
    pub fn has_pending_fonts(&self) -> bool {
        !self.pending_fonts.is_empty() || !self.deferred_font_demands.is_empty()
    }

    /// Ready-only polling cannot advance deferred demand without a result receiver.
    pub(crate) fn has_font_result_receivers(&self) -> bool {
        !self.pending_fonts.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn queue_ready_font_for_test(
        &mut self,
        face: crate::css::FontFaceDecl,
        bytes: Vec<u8>,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        let now = std::time::Instant::now();
        let bytes = decode_font_bytes_for_page(std::sync::Arc::new(bytes), "https://example.test/")
            .expect("valid, permitted test font");
        tx.send(PendingFontResult {
            url: format!("https://example.test/queued-font/{}", face.family),
            faces: vec![face],
            bytes: Some(bytes),
            prepared_faces: None,
            requested_at: now,
            completed_at: now,
        })
        .unwrap();
        self.pending_fonts.push(rx);
    }

    /// Main entry point: layout the full document.
    pub fn layout(&mut self, doc: &mut Document, viewport_width: f32) {
        self.layout_impl(doc, viewport_width, false, None);
    }

    pub(crate) fn layout_with_native_paint_snapshot(&mut self, doc: &mut Document,
        viewport_width: f32, snapshot: Option<&HoverGeometrySnapshot>) {
        self.layout_impl(doc, viewport_width, false, snapshot);
    }

    /// Internal completion protocol for a validated, already-applied full cascade.
    /// The caller must validate DOM, stylesheet and interaction inputs before entry.
    #[doc(hidden)]
    pub fn layout_after_full_cascade(&mut self, doc: &mut Document, viewport_width: f32) {
        self.assert_full_cascade_inputs(doc, viewport_width);
        self.layout_impl(doc, viewport_width, true, None);
    }

    fn assert_full_cascade_inputs(&self, doc: &Document, viewport_width: f32) {
        let height = if self.viewport_h > 0.0 { self.viewport_h } else { doc.viewport_h };
        assert_eq!(doc.viewport_w, viewport_width, "prepared cascade viewport width changed");
        assert_eq!(doc.viewport_h, height, "prepared cascade viewport height changed");
        assert_eq!(doc.stylesheet.device_pixel_ratio(), doc.device_pixel_ratio,
            "prepared cascade device pixel ratio changed");
    }

    /// Synchronous owner-stack continuation, preserving any borrowed native hint.
    pub(crate) fn prepare_owner_layout_inputs<'a>(
        &mut self, doc: &mut Document, viewport_width: f32,
        mode: OwnerLayoutMode, native_hint: Option<&'a HoverGeometrySnapshot>,
    ) -> Option<LayoutInputs<'a>> {
        if mode == OwnerLayoutMode::GeometryOnly {
            return Some(self.prepare_geometry_only_inputs(doc, viewport_width));
        }
        let prepared_full_cascade = mode == OwnerLayoutMode::FullCascade;
        if prepared_full_cascade { self.assert_full_cascade_inputs(doc, viewport_width); }
        let inputs = self.prepare_layout_inputs(doc, viewport_width, prepared_full_cascade, native_hint)?;
        self.prepare_geometry_fonts(doc, inputs.did_cascade,
            inputs.hover_changed, inputs.hover_reuses_geometry);
        Some(inputs)
    }

    pub(crate) fn finish_owner_layout_inputs<'a>(
        &mut self, doc: &mut Document, inputs: LayoutInputs<'a>, fonts_changed: bool,
    ) {
        let prepared = self.sample_owner_layout_inputs(doc, inputs, fonts_changed);
        self.finish_owner_prepared_layout(doc, prepared, false);
    }

    pub(crate) fn sample_owner_layout_inputs<'a>(
        &mut self, doc: &mut Document, mut inputs: LayoutInputs<'a>, fonts_changed: bool,
    ) -> PreparedLayoutStyles<'a> {
        let mut deferred_demand = (inputs.hover_reuses_geometry && !doc.stylesheet.font_faces.is_empty())
            .then_some((inputs.did_cascade, inputs.hover_changed));
        if fonts_changed {
            inputs.hover_reuses_geometry = false;
            if let Some((did_cascade, hover_changed)) = deferred_demand.take() {
                self.prepare_geometry_fonts_with_demand(doc, did_cascade, hover_changed, false, true);
            } else if let Some(fonts) = self.font_system {
                crate::fonts::sync_css_face_order(unsafe { &mut *fonts }, &doc.stylesheet.font_faces);
            }
        }
        let mut prepared = self.sample_layout_inputs(doc, inputs);
        prepared.deferred_hover_font_demand = deferred_demand;
        prepared.initial_font_context_applied = !prepared.geometry_only && self.font_system.is_some()
            && crate::css::animation_overrides_use_font_context(&doc.animation_overrides);
        prepared
    }

    /// Only contextual scoped application reads the live font environment.
    /// Its ID-keyed restore must identify each affected light-tree node once.
    pub(crate) fn can_refresh_owner_font_context(
        &self, doc: &Document, prepared: &PreparedLayoutStyles<'_>,
    ) -> bool {
        #[cfg(test)]
        ready_font_continuation_tests::record_font_refresh_guard(0);
        if prepared.animation_restore.is_empty()
            || (!prepared.initial_font_context_applied && prepared.deferred_hover_font_demand.is_none())
        { return true; }
        let mut counts: HashMap<_, usize> = prepared.animation_restore.iter()
            .map(|(id, _)| (*id, 0)).collect();
        let mut pending = vec![&doc.root];
        while let Some(node) = pending.pop() {
            #[cfg(test)]
            ready_font_continuation_tests::record_font_refresh_guard(1);
            if let Some(count) = counts.get_mut(&node.node_id) {
                *count += 1;
                if *count > 1 { return false; }
            }
            pending.extend(&node.children);
        }
        counts.values().all(|count| *count == 1)
    }

    pub(crate) fn finish_owner_prepared_layout(
        &mut self, doc: &mut Document, mut prepared: PreparedLayoutStyles<'_>, fonts_changed: bool,
    ) {
        if fonts_changed {
            prepared.hover_reuses_geometry = false;
            let reapply = !prepared.animation_restore.is_empty()
                && (prepared.initial_font_context_applied || prepared.deferred_hover_font_demand.is_some());
            if reapply {
                crate::css::restore_animation_overrides(&mut doc.root,
                    std::mem::take(&mut prepared.animation_restore));
            }
            if let Some((did_cascade, hover_changed)) = prepared.deferred_hover_font_demand.take() {
                self.prepare_geometry_fonts_with_demand(doc, did_cascade, hover_changed, false, true);
            } else if let Some(fonts) = self.font_system {
                crate::fonts::sync_css_face_order(unsafe { &mut *fonts }, &doc.stylesheet.font_faces);
            }
            if reapply {
                let root_font_px = doc.root_font_px();
                prepared.animation_restore = crate::css::apply_animation_overrides_scoped_with_context(
                    &mut doc.root, &doc.animation_overrides,
                    self.font_system.map(|fonts| unsafe { &mut *fonts }),
                    [self.viewport_w, self.viewport_h], root_font_px);
            }
        }
        self.finish_prepared_layout(doc, prepared);
    }

    fn complete_full_cascade_bookkeeping(&mut self, doc: &mut Document, viewport_width: f32) {
        crate::css::clear_cascade_dirty(&mut doc.root);
        self.last_cascade_vw = viewport_width;
        self.last_cascade_vh = self.viewport_h;
        doc.prev_hovered_box = doc.hovered_box;
        doc.hover_sensitive_nodes.clear();
        collect_hover_sensitive(&doc.root, &mut doc.hover_sensitive_nodes);
    }

    fn prepare_stylesheet_layout_inputs(&mut self, doc: &mut Document) {
        doc.stylesheet.set_media_environment(self.viewport_w, self.viewport_h, doc.device_pixel_ratio);
        doc.stylesheet.rebuild_index();
        self.cached_has_container_q = doc.stylesheet.rules.iter().any(|r|
            !r.container_condition.is_empty() || !r.nested_container_conditions.is_empty())
            || crate::css::has_container_font_units(&doc.root, &doc.stylesheet);
    }

    fn geometry_root_font(&mut self, doc: &Document, fallback: f32) -> f32 {
        let root_font = match doc.root.style.font_size {
            crate::types::CssLength::Px(value) if value >= 0.0 => value,
            _ => fallback,
        };
        self.root_font_px = root_font;
        root_font
    }

    pub(crate) fn uses_viewport_scrollbar(&self, node: &WebCore) -> bool {
        let (root, body) = self.viewport_scroll_nodes.get();
        root == Some(node.node_id) || body == Some(node.node_id)
    }

    fn take_style_changes(doc: &mut Document) -> (bool, bool, bool) {
        let changes = (doc.hover_changed, doc.native_state_dirty, doc.style_dirty);
        doc.hover_changed = false;
        doc.native_state_dirty = false;
        doc.native_state_geometry_reusable = false;
        doc.style_dirty = false;
        changes
    }

    fn prepare_geometry_fonts(
        &mut self,
        doc: &Document,
        did_cascade: bool,
        hover_changed: bool,
        hover_reuses_geometry: bool,
    ) {
        self.prepare_geometry_fonts_with_demand(doc, did_cascade, hover_changed, hover_reuses_geometry, false);
    }

    fn prepare_geometry_fonts_with_demand(
        &mut self, doc: &Document, did_cascade: bool, hover_changed: bool,
        hover_reuses_geometry: bool, force_demand: bool,
    ) {
        trace_font_readiness!("event=demand-enter engine={:p} db={:?} url={:?} did_cascade={} hover={} reuse={} pending={} deferred={}",
            self, self.font_system.map(|p| unsafe { (&*p).db() as *const _ }), doc.base_url,
            did_cascade, hover_changed, hover_reuses_geometry, self.pending_fonts.len(), self.deferred_font_demands.len());
        // Match faces against computed families, after cascade but before text layout.
        // Remote loads remain async; unused faces never enter the fetch queue.
        if !doc.stylesheet.font_faces.is_empty()
            && !hover_reuses_geometry
            && (force_demand || did_cascade
                || hover_changed
                || self.cached_font_families.is_none()
                || doc.has_dirty_layout())
        {
            // Cascade may replace descriptors/text styles before geometry bumps
            // the generation, including an in-place stylesheet replacement.
            self.visible_font_snapshot = None;
            self.update_visible_font_demand(doc);
            let ranged_families: HashSet<String> = doc.stylesheet.font_faces.iter()
                .filter(|face| face.unicode_range.as_ref().is_some_and(|range| !range.trim().is_empty()))
                .filter_map(|face| css_font_family_name(&face.family))
                .map(|name| name.to_ascii_lowercase()).collect();
            let mut coverage_by_family = HashMap::new();
            let mut conservative_families = HashSet::new();
            let mut family_lists = HashMap::new();
            let mut referenced_lists = HashSet::new();
            collect_font_face_demand(&doc.root, &ranged_families, &mut coverage_by_family,
                &mut conservative_families, &mut family_lists, &mut referenced_lists);
            self.cached_font_families = Some(font_family_names(&referenced_lists));
            let families = self
                .cached_font_families
                .as_ref()
                .expect("font families collected");
            let candidates: Vec<_> = doc
                .stylesheet
                .font_faces
                .iter()
                .filter(|face| {
                    css_font_family_name(&face.family)
                        .is_some_and(|name| families.contains(&name.to_ascii_lowercase()))
                })
                .collect();
            if !candidates.is_empty() {
                let faces: Vec<_> = candidates
                    .into_iter()
                    .filter(|face| {
                        let Some(name) = css_font_family_name(&face.family) else {
                            return false;
                        };
                        let name = name.to_ascii_lowercase();
                        conservative_families.contains(&name)
                            || coverage_by_family.get(&name).is_none_or(|coverage| {
                                coverage.intersects(face.unicode_range.as_deref())
                            })
                    })
                    .cloned()
                    .collect();
                self.load_font_faces(&faces, &doc.base_url, "");
            }
        }
        if let Some(ptr) = self.font_system {
            crate::fonts::sync_css_face_order(unsafe { &mut *ptr }, &doc.stylesheet.font_faces);
        }
        trace_font_readiness!("event=demand-exit engine={:p} pending={} deferred={}",
            self, self.pending_fonts.len(), self.deferred_font_demands.len());
    }

    fn prepare_geometry_runtime(&mut self, doc: &mut Document, did_cascade: bool,
        hover_changed: bool, hover_reuses_geometry: bool,
    ) -> crate::css::AnimationStyleRestore {
        self.prepare_geometry_fonts(doc, did_cascade, hover_changed, hover_reuses_geometry);
        self.prepare_geometry_runtime_after_fonts(doc, did_cascade, hover_changed)
    }

    fn prepare_geometry_runtime_after_fonts(
        &mut self, doc: &mut Document, did_cascade: bool, hover_changed: bool,
    ) -> crate::css::AnimationStyleRestore {
        let animation_sync_started = crate::profile::is_enabled().then(std::time::Instant::now);
        let now = std::time::Instant::now();
        #[cfg(test)]
        let now = crate::frame::inset_animation_work_tests::now().unwrap_or(now);
        doc.sync_animations(now);
        if did_cascade || hover_changed {
            let started = crate::profile::is_enabled().then(std::time::Instant::now);
            doc.sync_transitions(now);
            if let Some(started) = started {
                crate::profile::record(crate::profile::Phase::TransitionSync, started.elapsed());
            }
        }
        doc.tick_animations(now);
        if crate::svg::tick_svg_animations(&mut doc.root, now) {
            doc.needs_animation_frame = true;
        }
        doc.tick_media(now);
        doc.tick_smooth_scrolls(now);
        let restore = if doc.animation_overrides.is_empty() {
            Vec::new()
        } else {
            let root_font_px = doc.root_font_px();
            crate::css::apply_animation_overrides_scoped_with_context(&mut doc.root, &doc.animation_overrides,
                self.font_system.map(|fonts| unsafe { &mut *fonts }),
                [self.viewport_w, self.viewport_h], root_font_px)
        };
        if let Some(started) = animation_sync_started {
            crate::profile::record(crate::profile::Phase::AnimationSync, started.elapsed());
        }
        restore
    }

    fn complete_geometry(&mut self, doc: &mut Document,
        scroll_anchor: Option<scroll_anchor::ViewportAnchor>,
        element_anchors: scroll_anchor::ElementAnchors,
    ) {
        self.last_geometry_viewport_h = self.viewport_h;
        self.initial_layout_done = true;
        self.last_layout_was_hover_noop = false;
        self.prioritize_visible_font_tasks(doc);
        // Inline/replaced boxes can receive their final size after the timeline
        // sample. Re-resolve reference-dependent paint without advancing time.
        if doc.animation_overrides.values().any(|properties| properties.iter()
            .any(|(property, _)| matches!(property.as_str(), "transform-origin" | "perspective-origin")))
            && let Some(now) = doc.animation_sample_time
        {
            let needs_frame = doc.needs_animation_frame;
            doc.tick_animations(now);
            doc.needs_animation_frame |= needs_frame;
        }
        if let Some(anchor) = scroll_anchor { anchor.adjust(doc, self.viewport_h); }
        element_anchors.adjust(doc);
        doc.check_live_regions();
    }

    /// Owner staging after a validated full cascade; never computes geometry.
    pub(crate) fn stage_initial_geometry(&mut self, doc: &mut Document, width: f32, height: f32)
        -> crate::css::AnimationStyleRestore
    {
        let hover_changed = self.stage_full_cascade_inputs(doc, width, height);
        self.prepare_geometry_runtime(doc, true, hover_changed, false)
    }

    // Shared bookkeeping boundary: the joint transaction stages only its private
    // document, without sampling live runtime state or computing geometry.
    fn stage_full_cascade_inputs(&mut self, doc: &mut Document, width: f32, height: f32) -> bool {
        self.viewport_w = width;
        self.viewport_h = height;
        self.last_layout_was_hover_noop = false;
        self.geometry_root_font(doc, self.root_font_px);
        self.prepare_stylesheet_layout_inputs(doc);
        self.complete_full_cascade_bookkeeping(doc, width);
        let (hover_changed, _, _) = Self::take_style_changes(doc);
        hover_changed
    }

    /// Complete canonical container settlement after the initial geometry pass.
    /// Runtime sampling and final publication remain the caller's responsibility.
    /// Freshness requires a full normal cascade, never an incremental update.
    pub(crate) fn settle_container_geometry(&mut self, doc: &mut Document,
        viewport_width: f32, root_font_px: f32,
        animation_restore: &mut crate::css::AnimationStyleRestore,
        fresh_base_cascade: bool,
    ) {
        #[cfg(test)]
        if container_settlement_tests::legacy_enabled() {
            container_settlement_tests::original_settlement(self, doc, viewport_width,
                root_font_px, animation_restore);
            return;
        }
        if self.cached_has_container_q {
            let container_started = crate::profile::is_enabled().then(std::time::Instant::now);
            let profile_epoch = container_started.map(|_| crate::profile::epoch());
            let mut applied_rules = std::collections::HashMap::new();
            let hover_chain = crate::css::build_hover_chain(&doc.root, doc.hovered_box);
            let active_chain = crate::css::build_hover_chain(&doc.root, doc.active_box);
            let mut container_cascade = crate::css::PreparedContainerCascade::new(&doc.stylesheet);
            if fresh_base_cascade { container_cascade.mark_fresh_base_cascade(); }
            let matching_started = profile_epoch.map(|_| std::time::Instant::now());
            let normal_matches = container_cascade.prepare_normal_matches(
                &doc.root, &doc.stylesheet, self.viewport_w, self.viewport_h,
                doc.focused_box, doc.keyboard_focus, &hover_chain, &active_chain,
                &applied_rules,
            );
            if let (Some(epoch), Some(started)) = (profile_epoch, matching_started) {
                crate::profile::record_resource_for(epoch, "container-normal-matches",
                    &format!("{} subjects:{}", doc.base_url,
                        normal_matches.as_ref().map_or(0, |matches| matches.len())),
                    "settlement", 0, started.elapsed());
            }
            for pass in 0..4 {
                #[cfg(test)]
                container_settlement_tests::record_iteration();
                let query_started = profile_epoch.map(|_| std::time::Instant::now());
                let changed = container_cascade.apply_with_normal_matches(
                    &mut doc.root, &doc.stylesheet, &[], &[], 0, 1, 0, 1,
                    root_font_px, self.viewport_w, self.viewport_h,
                    doc.focused_box, doc.keyboard_focus, &mut applied_rules,
                    &hover_chain, &active_chain, normal_matches.as_ref(),
                );
                if let (Some(epoch), Some(started)) = (profile_epoch, query_started) {
                    crate::profile::record_resource_for(epoch, "container-query-pass",
                        &format!("{} pass:{pass} fresh-base:{fresh_base_cascade} changed:{changed} geometry:{}", doc.base_url,
                            container_cascade.geometry_changed()), "settlement", 0, started.elapsed());
                }
                // Re-apply animation overrides after container-query cascade.
                if changed && !doc.animation_overrides.is_empty() {
                    if !animation_restore.is_empty() {
                        crate::css::restore_animation_overrides(
                            &mut doc.root, std::mem::take(animation_restore),
                        );
                    }
                    *animation_restore =
                        crate::css::apply_animation_overrides_scoped_with_context(&mut doc.root, &doc.animation_overrides,
                            self.font_system.map(|fonts| unsafe { &mut *fonts }),
                            [self.viewport_w, self.viewport_h], root_font_px);
                }
                // Candidate styles carry templates, not document-order counter
                // state. Replay after final overrides and before sizing text.
                if changed && (container_cascade.has_generated_content() || !doc.animation_overrides.is_empty()) {
                    crate::css::resolve_document_generated_content(&mut doc.root, &doc.stylesheet);
                }
                // A clean query result does not cancel geometry dirtied by an
                // independent resource/viewport update before this settlement.
                if doc.has_dirty_layout()
                    || changed && (container_cascade.geometry_changed()
                    || !crate::types::animation_runtime::layout_animation_values(
                        &doc.animation_overrides, doc,
                    ).is_empty())
                {
                    let geometry_started = profile_epoch.map(|_| std::time::Instant::now());
                    self.layout_geometry(doc, viewport_width, root_font_px);
                    self.last_geometry_viewport_h = self.viewport_h;
                    if let (Some(epoch), Some(started)) = (profile_epoch, geometry_started) {
                        crate::profile::record_resource_for(epoch, "container-geometry-pass",
                            &format!("{} pass:{pass}", doc.base_url), "settlement", 0, started.elapsed());
                    }
                }
                if !changed { break; }
            }
            if let Some(started) = container_started {
                crate::profile::record(crate::profile::Phase::GeometryContainerQueries,
                    started.elapsed());
            }
        }
    }

    fn layout_impl(&mut self, doc: &mut Document, viewport_width: f32, prepared_full_cascade: bool,
        native_paint_snapshot: Option<&HoverGeometrySnapshot>) {
        if let Some(prepared) = self.prepare_layout_styles(
            doc, viewport_width, prepared_full_cascade, native_paint_snapshot,
        ) {
            self.finish_prepared_layout(doc, prepared);
        }
    }

    fn prepare_layout_styles<'a>(&mut self, doc: &mut Document, viewport_width: f32,
        prepared_full_cascade: bool, native_paint_snapshot: Option<&'a HoverGeometrySnapshot>,
    ) -> Option<PreparedLayoutStyles<'a>> {
        let inputs = self.prepare_layout_inputs(doc, viewport_width,
            prepared_full_cascade, native_paint_snapshot)?;
        self.prepare_geometry_fonts(doc, inputs.did_cascade,
            inputs.hover_changed, inputs.hover_reuses_geometry);
        Some(self.sample_layout_inputs(doc, inputs))
    }

    fn prepare_layout_inputs<'a>(&mut self, doc: &mut Document, viewport_width: f32,
        prepared_full_cascade: bool, native_paint_snapshot: Option<&'a HoverGeometrySnapshot>,
    ) -> Option<LayoutInputs<'a>> {
        self.last_layout_was_hover_noop = false;
        let trace_start = std::env::var_os("WEBCORE_TRACE_IDLE")
            .is_some().then(std::time::Instant::now);
        let scroll_anchor =
            scroll_anchor::ViewportAnchor::capture(doc, viewport_width, self.viewport_h);
        let element_anchors = scroll_anchor::ElementAnchors::capture(doc);
        self.viewport_w = viewport_width;
        // Use the document's viewport_h if it was set during load_html (it knows
        // the real window height); only fall back to the engine default if the
        // document doesn't have a value yet.
        // Only use doc's viewport_h as fallback if the engine's hasn't been set.
        if self.viewport_h <= 0.0 && doc.viewport_h > 0.0 {
            self.viewport_h = doc.viewport_h;
        }
        // Keep viewport in doc so focus-change recascades use the correct size.
        doc.viewport_w = self.viewport_w;
        doc.viewport_h = self.viewport_h;
        if doc.stylesheet.device_pixel_ratio() != doc.device_pixel_ratio {
            doc.reevaluate_stylesheet_media(self.viewport_w, self.viewport_h);
            self.invalidate_cascade();
        }
        // Compute root font-size from the <html> element's computed style.
        // Used for `rem` unit resolution throughout layout.
        // ⛔ The cascade resolves `<html>`'s own font-size, so its base must be
        // the INITIAL size — not a value derived from that same element. This
        // read `<html>`'s style first and fed the result back in as the base,
        // so `html { font-size: 62.5% }` — the standard "1rem = 10px" idiom —
        // resolved to 62.5% of 10 = 6.25px, and every later layout applied the
        // percentage again: 3.9, 2.4, down to the 1px floor. Every `rem` on the
        // page collapsed with it, and with them every line height and box.
        // The cascade publishes the resolved root size itself (see the `html`
        // branch in `cascade.rs`). A full cascade must start from the CSS
        // initial root size so `html { font-size: 62.5% }` resolves against
        // 16px, but an incremental hover cascade usually starts below `<html>`;
        // for that path, `rem` must use the root size the previous full cascade
        // already computed.
        let computed_root_font_px = match doc.root.style.font_size {
            crate::types::CssLength::Px(v) if v >= 0.0 => v,
            _ => self.root_font_px,
        };
        let cascade_root_px = crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX;
        let root_font_px = cascade_root_px;

        // Anonymous blocks are layout fragments, not DOM nodes. Progressive
        // rendering may create them before the final stylesheet has arrived;
        // if they remain in the tree during a later cascade, child combinators
        // such as `.toolbar > .button` stop matching.
        let profile_hover_reuse =
            !prepared_full_cascade && doc.hover_changed
                && std::env::var_os("WEBCORE_PROFILE_HOVER_REUSE").is_some();
        let native_geometry_reusable = doc.native_state_dirty && doc.native_state_geometry_reusable;
        let hover_only = !prepared_full_cascade && (doc.hover_changed || native_geometry_reusable)
            && !doc.style_dirty
            && self.last_cascade_vw == viewport_width
            && self.last_cascade_vh == self.viewport_h
            && self.last_geometry_viewport_h == self.viewport_h
            && (!doc.has_dirty_layout() || native_geometry_reusable);
        if profile_hover_reuse {
            eprintln!(
                "[webcore hover-reuse] begin old_hover={} new_hover={} eligible={} style_dirty={} viewport_width={}->{} viewport_height={}->{} preexisting_layout_dirty={}",
                doc.prev_hovered_box,
                doc.hovered_box,
                hover_only,
                doc.style_dirty,
                self.last_cascade_vw,
                viewport_width,
                self.last_geometry_viewport_h,
                self.viewport_h,
                doc.has_dirty_layout()
            );
            if !hover_only && doc.has_dirty_layout() {
                let mut pending = vec![&doc.root];
                while let Some(node) = pending.pop() {
                    if node.layout.layout_dirty || node.has_dirty_layout_descendant {
                        eprintln!(
                            "[webcore hover-reuse] capture-skipped dirty-node={} tag={} id={:?} class={:?} layout_dirty={} dirty_descendants={}",
                            node.node_id,
                            node.tag,
                            node.attributes.get("id"),
                            node.attributes.get("class"),
                            node.layout.layout_dirty,
                            node.has_dirty_layout_descendant
                        );
                        break;
                    }
                    if let Some(shadow) = &node.shadow_root {
                        pending.extend(shadow.children.iter());
                    }
                    pending.extend(node.children.iter());
                }
            }
        }
        let mut hover_geometry = None;

        self.prepare_stylesheet_layout_inputs(doc);

        // Changed media outcomes need the complete cascade. Stable outcomes can
        // update only sources of viewport-dependent computed values.
        let needs_cascade = self.last_cascade_vw.is_nan()
            || doc.stylesheet.media_outcomes_changed(
                (self.last_cascade_vw, self.last_cascade_vh), (viewport_width, self.viewport_h));

        let viewport_style_dirty = !prepared_full_cascade && !needs_cascade && !doc.style_dirty
            && crate::css::mark_viewport_style_subjects(&mut doc.root,
                (self.last_cascade_vw, self.last_cascade_vh), (viewport_width, self.viewport_h));
        let (hover_changed, native_state_changed, dom_style_dirty) = Self::take_style_changes(doc);
        let fresh_base_cascade = prepared_full_cascade || needs_cascade || dom_style_dirty || viewport_style_dirty;

        // Normalization is for selector/cascade work. A geometry-only request
        // can retain measured anonymous blocks, just like layout_no_cascade;
        // changed constraints and dirty content still force their layout.
        if !prepared_full_cascade && !hover_only
            && (needs_cascade || dom_style_dirty || hover_changed || native_state_changed)
        {
            crate::layout::block::unwrap_all_anonymous_blocks(&mut doc.root);
        }

        let layout_path = if prepared_full_cascade || needs_cascade || dom_style_dirty {
            crate::profile::Phase::LayoutFullCascade
        } else if hover_changed || native_state_changed || viewport_style_dirty {
            crate::profile::Phase::LayoutIncrementalCascade
        } else {
            crate::profile::Phase::LayoutNoCascade
        };
        // Decision counters are separate from the inclusive Cascade timer.
        #[cfg(test)]
        resize_provenance_counts::record(layout_path);
        crate::profile::record(layout_path, std::time::Duration::ZERO);
        #[cfg(test)]
        crate::frame::inset_animation_work_tests::record(layout_path.name(), 0);
        if std::env::var_os("WEBCORE_TRACE_IDLE").is_some() {
            eprintln!(
                "[webcore layout-request] entry=layout path={} url={:?} rules={} viewport={}x{} cascade_invalidated={} media_changed={} style_dirty={} hover_changed={} layout_dirty={}",
                layout_path.name(),
                doc.base_url,
                doc.stylesheet.rules.len(),
                self.viewport_w,
                self.viewport_h,
                self.last_cascade_vw.is_nan(),
                needs_cascade && !self.last_cascade_vw.is_nan(),
                dom_style_dirty,
                hover_changed,
                doc.has_dirty_layout(),
            );
        }

        let cascade_profile_start = crate::profile::is_enabled().then(std::time::Instant::now);
        perf::start_phase();
        let did_cascade = if prepared_full_cascade || needs_cascade || dom_style_dirty {
            if hover_only {
                hover_geometry = HoverGeometrySnapshot::capture_for_layout(&doc.root, native_paint_snapshot);
            }
            // Full cascade needed (initial, viewport change, etc.)
            if !prepared_full_cascade {
                let _full_cascade = crate::profile::span(crate::profile::Phase::CascadeFull);
                let hover_chain = crate::css::build_hover_chain(&doc.root, doc.hovered_box);
                let target_id = doc.fragment_target_id();
                crate::css::apply_cascade_vp_hover_target_url_with_active(
                    &mut doc.root,
                    &doc.stylesheet,
                    None,
                    root_font_px,
                    self.viewport_w,
                    self.viewport_h,
                    doc.focused_box,
                    doc.keyboard_focus,
                    &hover_chain,
                    target_id,
                    &doc.base_url,
                    doc.active_box,
                );
            }
            self.complete_full_cascade_bookkeeping(doc, viewport_width);
            true
        } else if hover_changed || native_state_changed || viewport_style_dirty {
            // Incremental hover cascade — only re-cascade elements affected by
            // the hover change (old chain + new chain), skip everything else.
            let old_chain = crate::css::build_hover_chain(&doc.root, doc.prev_hovered_box);
            // Both samples read the same immutable tree, including its
            // first-match duplicate-ID and shadow-child lookup semantics.
            let new_chain = if doc.prev_hovered_box == doc.hovered_box { old_chain.clone() }
                else { crate::css::build_hover_chain(&doc.root, doc.hovered_box) };
            // Mark dirty flags on nodes affected by hover change
            // ⛔ The stylesheet's own flag, not a hardcoded `false`. It is set
            // when a rule styles a DESCENDANT of a hovered element — `li:hover
            // div`, which is how essentially every dropdown menu is built.
            // Passing `false` meant those descendants were never marked dirty,
            // so the incremental hover cascade skipped them and the panel never
            // opened. Hovering the element itself worked, which is why simple
            // `a:hover` colour changes looked fine while no menu did.
            let mark_dirty_started = crate::profile::is_enabled().then(std::time::Instant::now);
            let hover_preparation = hover_changed
                .then(|| crate::css::prepare_hover_match_changes(doc, &old_chain, &new_chain));
            let hover_style_changed = hover_preparation.as_ref().is_some_and(|prepared| prepared.changed());
            if let Some(started) = mark_dirty_started {
                crate::profile::record(crate::profile::Phase::CascadeMarkDirty, started.elapsed());
            }
            if hover_only && !hover_style_changed && !native_state_changed && !viewport_style_dirty
                && !doc.needs_animation_frame && doc.animation_overrides.is_empty()
            {
                doc.prev_hovered_box = doc.hovered_box;
                doc.hover_suppress_count = 1;
                self.last_layout_was_hover_noop = true;
                perf::end_cascade();
                if let Some(started) = cascade_profile_start {
                    crate::profile::record(crate::profile::Phase::Cascade, started.elapsed());
                }
                return None;
            }

            // Match invalidation changes only dirty flags. Capture styles only
            // when they will actually be recascaded, not for no-op pointer moves.
            if hover_only {
                hover_geometry = HoverGeometrySnapshot::capture_for_layout(&doc.root, native_paint_snapshot);
            }
            if let Some(prepared) = hover_preparation.filter(|_| !viewport_style_dirty) {
                prepared.apply(doc, computed_root_font_px, self.viewport_w, self.viewport_h, &new_chain);
            } else {
                let target_id = doc.fragment_target_id();
                crate::css::apply_cascade_incremental_with_context(
                    &mut doc.root,
                    &doc.stylesheet,
                    None,
                    computed_root_font_px,
                    self.viewport_w,
                    self.viewport_h,
                    doc.focused_box,
                    doc.keyboard_focus,
                    &new_chain,
                    doc.active_box,
                    target_id,
                    &doc.base_url,
                );
            }
            crate::css::clear_cascade_dirty(&mut doc.root);
            doc.hover_suppress_count = 1;
            doc.prev_hovered_box = doc.hovered_box;
            true
        } else {
            false
        };

        // The current viewport has now been checked even if no declaration
        // needed recomputation. Do not compare a later resize to an old full pass.
        self.last_cascade_vw = viewport_width;
        self.last_cascade_vh = self.viewport_h;

        // `rem` in LAYOUT resolves against what the root actually computed to,
        // which the cascade has now written as an absolute length.
        let root_font_px = self.geometry_root_font(doc, computed_root_font_px);

        let hover_reuses_geometry = hover_geometry.as_ref().is_some_and(|snapshot| {
            let mut query_replay = crate::css::has_container_style_queries(&doc.stylesheet)
                || crate::css::container_rules_require_color_replay(&doc.stylesheet);
            if !query_replay {
                Document::walk_all(&doc.root, &mut |node| {
                    if let Some(shadow) = &node.shadow_root {
                        query_replay |= crate::css::has_container_style_queries(&shadow.stylesheet)
                            || crate::css::container_rules_require_color_replay(&shadow.stylesheet);
                    }
                });
            }
            if !query_replay {
                return snapshot.can_reuse_with_paint_color(&doc.root, true);
            }
            // Retained dimensions are valid only while every intermediate
            // cascade is geometry-neutral. Shadow/scoped/pseudo query replay
            // needs the normal layout path; do not invent another matcher here.
            let unsupported_query = doc.stylesheet.rules.iter().any(|rule| {
                (!rule.container_condition.is_empty()
                    || !rule.nested_container_conditions.is_empty())
                    && (rule.pseudo_element != crate::css::PseudoElement::None
                        || rule.is_slotted
                        || !rule.scopes.is_empty()
                        || rule.scope_selector.is_some()
                        || rule.scope_limit_selector.is_some())
            });
            let mut animated = !doc.animation_overrides.is_empty();
            Document::walk_all(&doc.root, &mut |node| {
                animated |= !node.style.rare().animations.is_empty()
                    || !node.style.rare().transitions.is_empty();
            });
            if !self.cached_has_container_q
                || has_shadow_roots(&doc.root)
                || unsupported_query
                || animated
                || !snapshot.can_reuse_with_paint_color(&doc.root, true)
            {
                return snapshot.can_reuse_with_paint_color(&doc.root, false);
            }
            let Some(replay_base) = HoverGeometrySnapshot::capture(&doc.root) else {
                return false;
            };
            let hover_chain = crate::css::build_hover_chain(&doc.root, doc.hovered_box);
            let active_chain = crate::css::build_hover_chain(&doc.root, doc.active_box);
            let mut applied_rules = std::collections::HashMap::new();
            let mut prepared = crate::css::PreparedContainerCascade::new(&doc.stylesheet);
            let normal_matches = prepared.prepare_normal_matches(
                &doc.root, &doc.stylesheet, self.viewport_w, self.viewport_h,
                doc.focused_box, doc.keyboard_focus, &hover_chain, &active_chain,
                &applied_rules,
            );
            let mut settled = false;
            for _ in 0..4 {
                let changed = prepared.apply_with_normal_matches(
                    &mut doc.root,
                    &doc.stylesheet,
                    &[],
                    &[],
                    0,
                    1,
                    0,
                    1,
                    root_font_px,
                    self.viewport_w,
                    self.viewport_h,
                    doc.focused_box,
                    doc.keyboard_focus,
                    &mut applied_rules,
                    &hover_chain,
                    &active_chain,
                    normal_matches.as_ref(),
                );
                if prepared.geometry_changed() {
                    break;
                }
                if !changed {
                    settled = true;
                    break;
                }
            }
            if settled && snapshot.can_reuse_with_paint_color(&doc.root, true) {
                true
            } else {
                replay_base.restore_styles(&mut doc.root);
                false
            }
        });

        Some(LayoutInputs {
            viewport_width, root_font_px, fresh_base_cascade, hover_reuses_geometry,
            hover_geometry, profile_hover_reuse, scroll_anchor, element_anchors,
            trace_start, cascade_profile_start, did_cascade, hover_changed,
            geometry_only: false,
        })
    }

    fn sample_layout_inputs<'a>(&mut self, doc: &mut Document, inputs: LayoutInputs<'a>)
        -> PreparedLayoutStyles<'a>
    {
        let LayoutInputs {
            viewport_width, root_font_px, fresh_base_cascade, hover_reuses_geometry,
            hover_geometry, profile_hover_reuse, scroll_anchor, element_anchors,
            trace_start, cascade_profile_start, did_cascade, hover_changed,
            geometry_only,
        } = inputs;
        let animation_restore = if geometry_only { Vec::new() } else {
            self.prepare_geometry_runtime_after_fonts(doc, did_cascade, hover_changed)
        };

        // Progressive layout is disabled for now — it causes blank content
        // below the viewport. Full layout runs in a single pass.
        // TODO: implement proper deferred layout with background completion.
        if !geometry_only { perf::end_cascade(); }
        if let Some(started) = cascade_profile_start {
            crate::profile::record(crate::profile::Phase::Cascade, started.elapsed());
        }
        let cascade_end = trace_start.map(|_| std::time::Instant::now());
        PreparedLayoutStyles {
            viewport_width, root_font_px, fresh_base_cascade, hover_reuses_geometry,
            hover_geometry, profile_hover_reuse, animation_restore, scroll_anchor, element_anchors,
            trace_start, cascade_end,
            initial_font_context_applied: false,
            deferred_hover_font_demand: None,
            geometry_only,
        }
    }

    fn finish_prepared_layout(&mut self, doc: &mut Document, prepared: PreparedLayoutStyles<'_>) {
        let PreparedLayoutStyles {
            viewport_width, root_font_px, fresh_base_cascade, hover_reuses_geometry,
            hover_geometry: _hover_geometry, profile_hover_reuse, mut animation_restore, scroll_anchor, element_anchors,
            trace_start, cascade_end,
            initial_font_context_applied: _,
            deferred_hover_font_demand: _,
            geometry_only,
        } = prepared;
        if geometry_only {
            self.finish_geometry_only(doc, viewport_width, root_font_px, scroll_anchor, element_anchors);
            return;
        }
        self.initial_layout_done = true;
        if profile_hover_reuse && hover_reuses_geometry {
            let layout_overrides =
                crate::types::animation_runtime::layout_animation_values(&doc.animation_overrides, doc);
            if let Some((node, properties)) = layout_overrides.iter().next() {
                eprintln!(
                    "[webcore hover-reuse] veto reason=layout-animation node={node} properties={properties:?}"
                );
            } else {
                eprintln!("[webcore hover-reuse] accepted");
            }
        }
        if hover_reuses_geometry
            && crate::types::animation_runtime::layout_animation_values(&doc.animation_overrides, doc)
                .is_empty()
        {
            crate::css::restore_animation_overrides(&mut doc.root, animation_restore);
            crate::css::clear_descendant_dirty(&mut doc.root);
            clear_layout_dirty_flags(&mut doc.root);
            doc.rebuild_node_index();
            // Geometry is stable, but stacking/shadows/backgrounds changed.
            doc.layout_generation = doc.layout_generation.wrapping_add(1);
            self.prioritize_visible_font_tasks(doc);
            return;
        }
        let geometry_profile_start = crate::profile::is_enabled().then(std::time::Instant::now);
        self.layout_geometry(doc, viewport_width, root_font_px);
        self.last_geometry_viewport_h = self.viewport_h;

        // Container query post-pass: now that box sizes are known, apply @container rules
        // whose conditions match the computed dimensions of container ancestors, then
        // re-layout until dependent container sizes settle.
        self.settle_container_geometry(doc, viewport_width, root_font_px, &mut animation_restore,
            fresh_base_cascade);
        if !animation_restore.is_empty() {
            crate::css::restore_animation_overrides(&mut doc.root, animation_restore);
        }
        self.complete_geometry(doc, scroll_anchor, element_anchors);
        if let Some(started) = geometry_profile_start {
            crate::profile::record(crate::profile::Phase::Geometry, started.elapsed());
        }

        if let (Some(trace_start), Some(cascade_end)) = (trace_start, cascade_end) {
            eprintln!(
                "[webcore layout] rules={} cascade={}ms geometry={}ms container_queries={}",
                doc.stylesheet.rules.len(),
                cascade_end.duration_since(trace_start).as_millis(),
                cascade_end.elapsed().as_millis(),
                self.cached_has_container_q,
            );
        }
    }

    /// Force the next `layout()` call to re-run the full CSS cascade.
    ///
    /// Call this after DOM mutations (adding/removing elements, changing classes or
    /// inline styles) so the skip-cascade optimisation does not hide the change.
    pub fn invalidate_cascade(&mut self) {
        self.last_cascade_vw = f32::NAN;
        self.last_cascade_vh = f32::NAN;
        self.cached_font_families = None;
        self.visible_font_snapshot = None;
    }

    /// Layout without re-running the CSS cascade.
    ///
    /// Use this when only text content changed (e.g. keystrokes in an editable
    /// element).  Skipping the cascade saves CSS selector matching across every
    /// element in the tree; the line-cache early-stop then skips unchanged lines.
    /// Progressive layout: lay out only above-fold content first, return true
    /// if there's more to do below the fold. Caller should render, then call
    /// `layout_remainder()` to finish.
    pub fn layout_above_fold(&mut self, doc: &mut Document, viewport_width: f32) -> bool {
        self.progressive_cutoff = self.viewport_h * 1.5;
        self.layout_geometry(doc, viewport_width, self.root_font_px);
        self.progressive_cutoff = 0.0;
        // Check if document is taller than what we laid out
        doc.root.layout.margin_rect.h > self.viewport_h * 1.5
    }

    /// Finish layout for below-fold content (call after rendering first screen).
    pub fn layout_remainder(&mut self, doc: &mut Document, viewport_width: f32) {
        // Mark everything below the fold as dirty so it gets laid out
        self.progressive_cutoff = 0.0;
        doc.root.layout.layout_dirty = true;
        self.layout_geometry(doc, viewport_width, self.root_font_px);
        self.last_geometry_viewport_h = self.viewport_h;
    }

    pub fn layout_no_cascade(&mut self, doc: &mut Document, viewport_width: f32) {
        let inputs = self.prepare_geometry_only_inputs(doc, viewport_width);
        let prepared = self.sample_layout_inputs(doc, inputs);
        self.finish_prepared_layout(doc, prepared);
    }

    fn prepare_geometry_only_inputs<'a>(&mut self, doc: &Document, viewport_width: f32)
        -> LayoutInputs<'a>
    {
        self.last_layout_was_hover_noop = false;
        crate::profile::record(
            crate::profile::Phase::LayoutNoCascade,
            std::time::Duration::ZERO,
        );
        if std::env::var_os("WEBCORE_TRACE_IDLE").is_some() {
            eprintln!(
                "[webcore layout-request] entry=layout_no_cascade path=layout_no_cascade url={:?} rules={} viewport={}x{} style_dirty={} hover_changed={} layout_dirty={}",
                doc.base_url,
                doc.stylesheet.rules.len(),
                viewport_width,
                self.viewport_h,
                doc.style_dirty,
                doc.hover_changed,
                doc.has_dirty_layout(),
            );
        }
        let scroll_anchor =
            scroll_anchor::ViewportAnchor::capture(doc, viewport_width, self.viewport_h);
        let element_anchors = scroll_anchor::ElementAnchors::capture(doc);
        self.viewport_w = viewport_width;
        let root_font_px = self.root_font_px;
        LayoutInputs {
            viewport_width, root_font_px, fresh_base_cascade: false, hover_reuses_geometry: false,
            hover_geometry: None, profile_hover_reuse: false, scroll_anchor, element_anchors,
            trace_start: None, cascade_profile_start: None, did_cascade: false, hover_changed: false,
            geometry_only: true,
        }
    }

    fn finish_geometry_only(&mut self, doc: &mut Document, viewport_width: f32, root_font_px: f32,
        scroll_anchor: Option<scroll_anchor::ViewportAnchor>, element_anchors: scroll_anchor::ElementAnchors,
    ) {
        self.layout_geometry(doc, viewport_width, root_font_px);
        if let Some(anchor) = scroll_anchor {
            anchor.adjust(doc, self.viewport_h);
        }
        element_anchors.adjust(doc);
        self.last_geometry_viewport_h = self.viewport_h;
        self.prioritize_visible_font_tasks(doc);
    }

    fn layout_geometry(&self, doc: &mut Document, viewport_width: f32, root_font_px: f32) {
        let rule_count = doc.stylesheet.rules.len();
        self.layout_geometry_with_rule_count(doc, viewport_width, root_font_px, rule_count);
    }

    fn layout_geometry_with_rule_count(
        &self, doc: &mut Document, viewport_width: f32, root_font_px: f32, rule_count: usize,
    ) {
        self.check_geometry_cancellation();
        trace_font_readiness!("event=geometry-enter engine={:p} db={:?} url={:?} generation={} width={} pending={} deferred={}",
            self, self.font_system.map(|p| unsafe { (&*p).db() as *const _ }), doc.base_url,
            doc.layout_generation, viewport_width, self.pending_fonts.len(), self.deferred_font_demands.len());
        let root_style = if doc.root.tag == "html" { doc.root.style.clone() } else {
            doc.root.children.iter().find(|node| node.tag == "html")
                .map_or(&doc.root.style, |node| &node.style).clone()
        };
        let fonts = self.font_system.map(|fonts|
            inline_layout::font_paint_cache_scope(unsafe { &*fonts }));
        let previous_root = self.root_length_basis.replace(Some(RootFontLengthBasis {
            style: root_style.clone(), size: root_font_px, fonts,
        }));
        let root_metrics_changed = previous_root.as_ref().is_none_or(|previous| {
            previous.size != root_font_px || previous.fonts != fonts
                || previous.style.font_family != root_style.font_family
                || previous.style.used_font_weight() != root_style.used_font_weight()
                || previous.style.font_style != root_style.font_style
                || previous.style.font_stretch != root_style.font_stretch
        });
        if root_metrics_changed {
            mark_root_font_length_dependencies(&mut doc.root);
        }
        // Filter Effects excludes the document element, not every element with
        // an HTML-like name. Keep that identity in this view's layout state.
        let document_element_id = if doc.root.tag == "html" {
            doc.root.node_id
        } else {
            doc.root.children.iter().find(|child| child.tag == "html")
                .map_or(doc.root.node_id, |child| child.node_id)
        };
        doc.root.layout.is_document_element = doc.root.node_id == document_element_id;
        if let Some(html) = doc.root.children.iter_mut().find(|child| child.tag == "html") {
            html.layout.is_document_element = html.node_id == document_element_id;
        }
        let html = if doc.root.tag == "html" {
            Some(&doc.root)
        } else {
            doc.root.effective_children().iter().find(|child| child.tag == "html")
        };
        self.viewport_scroll_nodes.set((html.map(|node| node.node_id),
            Document::viewport_overflow_body(&doc.root)));
        let quirks_fill_nodes = if doc.quirks == crate::html::doctype::QuirksMode::Quirks {
            (html.map(|node| node.node_id), html.and_then(|node|
                node.children.iter().find(|child| child.tag == "body").map(|body| body.node_id)))
        } else { (None, None) };
        if self.quirks_fill_nodes.replace(quirks_fill_nodes) != quirks_fill_nodes {
            self.quirks_body_height_basis.set(None);
        }
        // Font installation happens before geometry. Host component callbacks can
        // mutate resources, so only callback-free passes share a resource snapshot.
        let _font_resources = if self.component_registry.map.is_empty()
            && self.component_registry.components.is_empty()
        {
            self.font_system.map(|fonts| {
                inline_layout::begin_inline_shaping_pass(unsafe { &*fonts })
            })
        } else {
            None
        };
        self.layout_calls.set(0);
        self.layout_start.set(Some(std::time::Instant::now()));
        perf::reset();
        perf::start_phase();

        // Resolve shadow DOM slots before layout (only if any shadow roots exist)
        let mut has_projected_nodes = false;
        let has_shadow = has_shadow_roots_with_projection_check(&doc.root, &mut has_projected_nodes);
        if has_shadow {
            resolve_all_slots(&mut doc.root, viewport_width, self.viewport_h);
        }

        // Layout runs on the render tree in place. The structural corrections
        // a separate fragment tree would exist to make — anonymous blocks for
        // mixed block/inline children, `display: contents`, `::before`/
        // `::after`, flex/grid blockification — are all made here, and all
        // four were checked against Chrome and agree.
        // Flex/grid parents need the same anonymous table structure during
        // intrinsic measurement that descendants will use for their layout.
        let previous_clip_viewport = self.clip_margin_viewport.replace((viewport_width, self.viewport_h));
        if previous_clip_viewport.0.is_finite()
            && previous_clip_viewport != (viewport_width, self.viewport_h)
        {
            fn invalidate_clip_margins(node: &mut WebCore) {
                if node.style.overflow_clip_margin != ComputedStyle::INITIAL_OVERFLOW_CLIP_MARGIN {
                    node.layout.layout_dirty = true;
                }
                for child in &mut node.children {
                    invalidate_clip_margins(child);
                }
                if let Some(shadow) = node.shadow_root.as_mut() {
                    for child in &mut shadow.children {
                        invalidate_clip_margins(child);
                    }
                }
            }
            invalidate_clip_margins(&mut doc.root);
        }
        doc.root.prepare_disclosure_content(false);
        self.check_geometry_cancellation();
        table::prepare_anonymous_tables(&mut doc.root);
        self.check_geometry_cancellation();
        let height_changed = self.viewport_h != self.last_geometry_viewport_h
            && !self.last_geometry_viewport_h.is_nan();
        let fuse_height = height_changed && !has_shadow && !has_projected_nodes;
        #[cfg(test)]
        let fuse_height = fuse_height && !fused_viewport_height_tests::legacy_enabled();
        propagate_dirty_with_image_context(&mut doc.root, fuse_height,
            Some(doc.quirks == crate::html::doctype::QuirksMode::Quirks));
        self.check_geometry_cancellation();
        let _flex_measurements = self.flex_content_height_memo.begin_document_pass(self, &doc.root);

        // Always mark root dirty — layout_geometry is only called when
        // cascade ran or layout is explicitly requested. The incremental
        // optimization happens INSIDE layout_box via subtree pruning.
        doc.root.layout.layout_dirty = true;

        // When viewport height changed, mark all nodes dirty
        if height_changed && !fuse_height {
            mark_viewport_height_dirty(&mut doc.root);
        }

        self.pos_cb
            .set(Rect::new(0.0, 0.0, viewport_width, self.viewport_h));
        self.fixed_cb
            .set(Rect::new(0.0, 0.0, viewport_width, self.viewport_h));
        self.fixed_cb_owner.set(None);
        // **The root's containing block is the VIEWPORT, height included.**
        // CSS 2.1 §10.1: the initial containing block has the viewport's
        // dimensions. Passing only the width made `html { height: 100% }`
        // resolve to `auto`, and since a percentage height is auto whenever its
        // containing block's is, the whole chain below it collapsed — which is
        // every app shell ever written.
        let root_c = if self.viewport_h > 0.0 {
            Constraints::with_height(
                viewport_width,
                self.viewport_h,
                0.0,
                0.0,
                root_font_px,
                root_font_px,
            )
        } else {
            Constraints::new(viewport_width, 0.0, 0.0, root_font_px, root_font_px)
        };
        let boxes_started = crate::profile::is_enabled().then(std::time::Instant::now);
        self.layout_box(&mut doc.root, &root_c);
        self.check_geometry_cancellation();
        if let Some(started) = boxes_started {
            crate::profile::record(crate::profile::Phase::GeometryBoxes, started.elapsed());
        }
        let finalize_started = crate::profile::is_enabled().then(std::time::Instant::now);
        let mut paint = self.font_system.map(|fonts|
            crate::css::fill_stroke::PaintFontFinalization::new(unsafe { &mut *fonts }, root_style)
                .with_table_spacing_viewport([self.viewport_w, self.viewport_h]));
        finalize_geometry_tree_with_paint(&mut doc.root, paint.as_mut());

        // The CSS root box, retained scrollable overflow and canvas are distinct.
        // Painting/scrolling read the retained extents and viewport independently;
        // neither may replace the root's used dimensions or decoration bounds.

        perf::end_layout();
        perf::flush_hot_nodes();
        if perf::is_enabled() {
            perf::set_counts(
                count_nodes(&doc.root) as u32,
                rule_count as u32,
            );
        }

        // Clear descendant dirty flags now that layout is complete
        crate::css::clear_descendant_dirty(&mut doc.root);

        // Rebuild O(1) node index (pointers stable until next mutation)
        if !self.defer_geometry_node_index {
            #[cfg(test)]
            if let Some(builds) = &self.geometry_index_builds {
                builds.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            doc.rebuild_node_index();
        }
        self.check_geometry_cancellation();
        if let Some(started) = finalize_started {
            crate::profile::record(crate::profile::Phase::GeometryFinalize, started.elapsed());
        }

        // Bump generation so renderer knows to rebuild display list.
        //
        // ⚠ UNCONDITIONAL, and that costs a full display-list rebuild on every
        // frame a host repaints — which for a window on a 60Hz tick is every
        // frame, however still the page is. Gating it needs the signals
        // `layout()` has (`did_cascade`, the previous viewport) and this
        // function is `&self` and does not, so the fix is a real change to who
        // owns that decision rather than a condition bolted on here.
        doc.layout_generation = doc.layout_generation.wrapping_add(1);
    }

    pub fn layout_box(&self, node: &mut WebCore, c: &Constraints) -> f32 {
        self.layout_box_with_fc(node, c, None)
    }

    #[inline]
    fn check_geometry_cancellation(&self) {
        if let Some(cancellation) = &self.geometry_cancellation { cancellation.checkpoint(); }
    }

    // Finish sizing/control work before retaining a frame across child layout.
    #[inline(never)]
    fn prepare_box_for_layout(
        &self, node: &mut WebCore, c: &Constraints, font_px: f32,
        has_parent_float_context: bool,
    ) -> Option<ResolvedBox> {
        let containing_w = c.available_width;
        let x = c.x;
        let y = c.y;
        let root_font_px = c.root_font_px;
        // <img>/<svg> aspect ratio: when one dimension is auto and the natural
        // dimensions are known, compute the auto dimension to preserve the
        // image's intrinsic aspect ratio (CSS Images §5.1).
        // For ratio-only SVGs the viewBox supplies only the aspect ratio.
        let (has_intrinsic, iw, ih) = match self.intrinsic_dimensions(node) {
            Some((w, h)) => (true, w, h),
            None => (false, 0.0, 0.0),
        };
        let specified_ratio = node.style.aspect_ratio
            .filter(|ratio| *ratio > 0.0 && !node.style.aspect_ratio_auto);
        // Compute intrinsic aspect ratio dimensions WITHOUT mutating style.
        // The resolved values are applied to rbox after resolve_box_vp.
        let (intrinsic_w_override, intrinsic_h_override) = if Self::replaced_lacks_intrinsic_ratio(node) {
            // A UA fallback size is not a natural aspect ratio.
            (node.style.width.is_auto().then_some(iw), node.style.height.is_auto().then_some(ih))
        } else if has_intrinsic {
            if node.style.width.is_auto() && !node.style.height.is_auto() {
                let containing_h = c.forced_height.or(c.available_height).unwrap_or(0.0);
                let mut h = self.res_len(&node.style.height, font_px, containing_h, root_font_px);
                let h_override = if h <= 0.0 && node.style.height.has_percentage() && ih > 0.0 {
                    h = ih;
                    Some(ih)
                } else {
                    None
                };
                let w = if ih > 0.0 {
                    h * iw / ih
                } else {
                    iw
                };
                (Some(w), h_override)
            } else if node.style.height.is_auto() && !node.style.width.is_auto() {
                let mut w = self.res_len(&node.style.width, font_px, containing_w, root_font_px);
                let max_w =
                    self.res_len(&node.style.max_width, font_px, containing_w, root_font_px);
                if max_w > 0.0 && w > max_w {
                    w = max_w;
                }
                let h = w * ih / iw;
                (None, Some(h))
            } else if node.style.width.is_auto() && node.style.height.is_auto() {
                let (mut w, mut h) = if Self::is_ratio_only_svg(node) {
                    let w = containing_w.max(0.0);
                    (w, w * ih / iw)
                } else {
                    (iw, ih)
                };
                let max_w =
                    self.res_len(&node.style.max_width, font_px, containing_w, root_font_px);
                if max_w > 0.0 && w > max_w {
                    h = max_w * ih / iw;
                    w = max_w;
                }
                let max_h = self.res_len(&node.style.max_height, font_px, 0.0, root_font_px);
                if max_h > 0.0 && h > max_h {
                    w = max_h * iw / ih;
                    h = max_h;
                }
                (Some(w), Some(h))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

        let mut rbox = resolve_box_vp_query(
            &node.style,
            font_px,
            containing_w,
            root_font_px,
            self.viewport_w,
            self.viewport_h,
            c.available_height,
            self.query_container_sizes.get(),
            self.box_font_metrics(&node.style),
        );
        self.apply_used_borders(node, &mut rbox);
        // Quirks filling is a border-box minimum, not a definite height or
        // a percentage-height basis for ordinary descendants.
        let (quirks_root, quirks_body) = self.quirks_fill_nodes.get();
        if node.style.writing_mode == WritingMode::HorizontalTB {
            if quirks_root == Some(node.node_id) {
                if node.style.height.is_auto() {
                    rbox.minimum_content_height = (self.viewport_h - rbox.v_space()).max(0.0);
                }
                let (minimum, maximum) = self.resolved_content_height_limits(
                    &node.style, &rbox, c.available_height, font_px, root_font_px,
                );
                let basis = Some(rbox.content_height.unwrap_or(minimum).clamp(minimum, maximum));
                let spanner = block::establishes_column_context(&node.style)
                    && node.children.iter().find(|body| Some(body.node_id) == quirks_body)
                        .is_some_and(|body| body.style.column_span_all);
                let basis_changed = self.quirks_body_height_basis.replace(basis) != basis;
                let spanner_changed = self.quirks_body_is_spanner.replace(spanner) != spanner;
                if basis_changed || spanner_changed {
                    if let Some(body) = node.children.iter_mut().find(|body|
                        Some(body.node_id) == quirks_body) {
                        body.layout.layout_dirty = true;
                    }
                }
            } else if quirks_body == Some(node.node_id)
                && node.style.height.is_auto()
                && !matches!(node.style.position, Position::Absolute | Position::Fixed)
                && node.style.float == Float::None
                && !node.style.is_inline_level()
                && !self.quirks_body_is_spanner.get()
            {
                if let Some(parent_height) = self.quirks_body_height_basis.get() {
                    rbox.minimum_content_height = (parent_height - rbox.v_space()).max(0.0);
                }
            }
        }
        if node.used_display() == Display::Inline
            && has_block_children(node)
            && !node.style.width.is_auto()
        {
            let mut w = self
                .res_len(&node.style.width, font_px, containing_w, root_font_px)
                .max(0.0);
            if node.style.box_sizing == BoxSizing::BorderBox {
                w = (w
                    - rbox.padding_left
                    - rbox.padding_right
                    - rbox.border_left
                    - rbox.border_right)
                    .max(0.0);
            }
            rbox.content_width = Some(w);
        }
        if node.used_display() == Display::Inline && is_inline_replaced_or_native_control(node) {
            if !node.style.width.is_auto() {
                let mut w = self
                    .res_len(&node.style.width, font_px, containing_w, root_font_px)
                    .max(0.0);
                if node.style.box_sizing == BoxSizing::BorderBox {
                    w = (w
                        - rbox.padding_left
                        - rbox.padding_right
                        - rbox.border_left
                        - rbox.border_right)
                        .max(0.0);
                }
                rbox.content_width = Some(w);
            }
            if !node.style.height.is_auto() {
                let basis_h = c.forced_height.or(c.available_height).unwrap_or(0.0);
                let mut h = self
                    .res_len(&node.style.height, font_px, basis_h, root_font_px)
                    .max(0.0);
                if node.style.box_sizing == BoxSizing::BorderBox {
                    h = (h
                        - rbox.padding_top
                        - rbox.padding_bottom
                        - rbox.border_top
                        - rbox.border_bottom)
                        .max(0.0);
                }
                rbox.content_height = Some(h);
            }
        }

        if let Some(w) = self.field_sizing_content_width(node, font_px) {
            rbox.content_width = Some(w);
        }

        // Apply intrinsic aspect ratio overrides to rbox (not to style)
        if let Some(w) = intrinsic_w_override {
            rbox.content_width = Some(w);
        }
        if let Some(h) = intrinsic_h_override {
            rbox.content_height = Some(h);
        }
        if node.style.width.is_auto() && !node.style.height.is_auto() {
            if let Some(ratio) = specified_ratio {
                if let Some(height) = rbox.content_height {
                    rbox.content_width = Some(if node.style.box_sizing == BoxSizing::BorderBox {
                        ((height + rbox.inner_v_space()) * ratio - rbox.inner_h_space()).max(0.0)
                    } else {
                        height * ratio
                    });
                }
            }
        }

        if !node.has_css_replacement_image() && node.tag == "select" && node.style.width.is_auto() {
            rbox.content_width =
                self.text_control_intrinsic_content_width(node, font_px, root_font_px);
        }

        // HTML button layout uses fit-content for an automatic inline size,
        // including a block-level flex/grid button inside a narrow parent.
        if node.tag == "button"
            && !node.has_css_replacement_image()
            && node.style.width.is_auto()
            && node.style.writing_mode == WritingMode::HorizontalTB
            && c.forced_width.is_none()
        {
            let available = (containing_w
                - rbox.margin_left
                - rbox.margin_right
                - rbox.padding_left
                - rbox.padding_right
                - rbox.border_left
                - rbox.border_right)
                .max(0.0);
            rbox.content_width = Some(self.intrinsic_width(
                &CssLength::FitContent,
                node,
                available,
                font_px,
                root_font_px,
                containing_w,
            ));
        }

        if node.tag == "iframe" && !node.has_css_replacement_image() {
            if node.style.width.is_auto() && !node.style.height.is_auto() {
                if let Some(width) =
                    self.aspect_ratio_transferred_width(node, font_px, root_font_px)
                {
                    rbox.content_width = Some(width);
                }
            }
            rbox.content_width.get_or_insert(300.0);
            rbox.content_height.get_or_insert(150.0);
        }
        let native_replaced = !node.has_css_replacement_image()
            && (is_native_replaced_control(node)
                || (node.is_image_element() && node.suppresses_rendered_children()));
        if native_replaced && rbox.content_width.is_none() {
            let fallback_w = match node.tag.as_str() {
                "input" => match node.attributes.get("type").map(|s| s.as_str()) {
                    Some("checkbox" | "radio") => font_px.max(13.0),
                    Some(kind @ ("submit" | "reset" | "button")) => {
                        let default_label = match kind {
                            "submit" => "Submit",
                            "reset" => "Reset",
                            _ => "",
                        };
                        let label = node.attributes.get("value")
                            .map(String::as_str).unwrap_or(default_label);
                        self.measure_text_for_style(label, font_px, &node.style)
                    }
                    _ => self.text_control_intrinsic_content_width(node, font_px, root_font_px)
                        .unwrap_or(200.0),
                },
                "select" | "textarea" => self
                    .text_control_intrinsic_content_width(node, font_px, root_font_px)
                    .unwrap_or(0.0),
                "progress" | "meter" => 160.0,
                "video" | "audio" => self.intrinsic_dimensions(node)
                    .map(|(width, _)| width).unwrap_or(300.0),
                _ => 0.0,
            };
            // Intrinsic control sizes participate in the same min/max pass as authored widths.
            rbox.content_width = Some(fallback_w);
        }
        self.clamp_resolved_content_width(&mut rbox, node, containing_w, font_px, root_font_px);

        // A percentage height in an auto-height containing block computes to
        // auto. Replaced elements still use their intrinsic ratio in that case,
        // including when CSS gives the image a definite percentage width.
        if has_intrinsic
            && !Self::replaced_lacks_intrinsic_ratio(node)
            && ih > 0.0
            && node.style.height.has_percentage()
            && c.available_height.is_none()
            && (rbox.content_height.is_none() || intrinsic_h_override.is_some())
        {
            rbox.content_height = Some(rbox.content_width.unwrap_or(iw) * ih / iw);
        }

        if c.table_cell_measurement
            && matches!(node.used_display(), Display::TableCell | Display::TableHeaderCell) {
            rbox.content_height = None;
        }
        // Apply forced dimensions from Constraints (used by flex layout).
        // These override style.width/height without mutating the DOM.
        if let Some(fw) = c.forced_width {
            rbox.content_width = Some(fw);
        }
        if let Some(fh) = c.forced_height {
            rbox.content_height = Some(fh);
        }
        // A ratio without `auto` overrides the natural ratio of a replaced
        // image. Transfer the final constrained width, not its provisional size.
        if has_intrinsic && node.style.height.is_auto() && c.forced_height.is_none() {
            if let Some(ratio) = specified_ratio {
                if let Some(width) = rbox.content_width {
                    rbox.content_height = Some(if node.style.box_sizing == BoxSizing::BorderBox {
                        ((width + rbox.inner_h_space()) / ratio - rbox.inner_v_space()).max(0.0)
                    } else {
                        width / ratio
                    });
                }
            }
        }
        if Self::is_ratio_only_svg(node) && node.style.height.is_auto() && c.forced_height.is_none()
        {
            // Transfer the final constrained/forced inline size, not the
            // viewBox width or a pre-min-width provisional size.
            if let Some(width) = rbox.content_width {
                rbox.content_height = Some(width * ih / iw);
            }
        }
        if !node.has_css_replacement_image() && node.tag == "iframe"
            && node.style.height.is_auto() && c.forced_height.is_none() {
            if let Some(ratio) = node.style.aspect_ratio.filter(|ratio| *ratio > 0.0) {
                rbox.content_height = Some(rbox.content_width.unwrap_or(300.0) / ratio);
            }
        }

        if node.skips_contents() {
            let remembered = node.layout.last_uncontained_content_size.as_deref();
            let mut content_w = rbox.content_width.unwrap_or_else(|| {
                if !inline_axis_is_horizontal(node.style.writing_mode)
                    || node.style.float != Float::None
                    || matches!(node.style.position, Position::Absolute | Position::Fixed)
                    || matches!(
                        node.used_display(),
                        Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
                    )
                {
                    remembered
                        .filter(|_| node.style.rare().contain_intrinsic_width_auto)
                        .map(|size| size.0)
                        .unwrap_or_else(|| {
                            self.contained_intrinsic_width(&node.style, font_px, root_font_px)
                        })
                } else {
                    (containing_w - rbox.h_space()).max(0.0)
                }
            });
            let mut content_h = rbox.content_height.unwrap_or_else(|| {
                remembered
                    .filter(|_| node.style.rare().contain_intrinsic_height_auto)
                    .map(|size| size.1)
                    .unwrap_or_else(|| {
                        self.contained_intrinsic_height(&node.style, font_px, root_font_px)
                    })
            });
            if rbox.content_width.is_none() {
                rbox.content_width = Some(content_w);
                self.clamp_resolved_content_width(
                    &mut rbox,
                    node,
                    containing_w,
                    font_px,
                    root_font_px,
                );
                content_w = rbox.content_width.unwrap_or(content_w);
            }
            if c.forced_height.is_none() {
                let (minimum, maximum) = self.resolved_content_height_limits(
                    &node.style,
                    &rbox,
                    c.available_height,
                    font_px,
                    root_font_px,
                );
                content_h = content_h.clamp(minimum, maximum);
            }
            node.layout.set_inline_flow_geometry(None);
            node.layout.line_cache.clear();
            node.layout.inline_runs.clear();
            block::build_box_rects(
                node,
                &rbox,
                x + rbox.margin_left + rbox.border_left + rbox.padding_left,
                y + rbox.margin_top + rbox.border_top + rbox.padding_top,
                content_w,
                content_h,
                rbox.margin_left,
                rbox.margin_right,
            );
            node.layout.baseline = node.layout.border_rect.bottom() + rbox.margin_bottom;
            // Skipped contents do not contribute descendant margins, but the
            // containing box's own margins still adjoin its flow siblings.
            node.layout.set_collapsed_margins(rbox.margin_top, rbox.margin_bottom);
            node.layout.scroll_width = content_w;
            node.layout.scroll_height = content_h;
            node.layout.scroll_left = 0.0;
            node.layout.scroll_top = 0.0;
            node.layout.layout_dirty = false;
            node.layout.intrinsic_dirty = false;
            remember_box_constraints(node, c);
            return None;
        }

        // CSS 2.1 §10.5: when this element has a definite content height,
        // children with percentage heights need to resolve against it.
        // Instead of mutating child.style.height, we'll pass the parent's
        // content height via Constraints.available_height when laying out children.
        // This is handled by the layout functions (block, flex, grid) that
        // create child Constraints with available_height set.

        // Auto-margin centering (CSS 2.1 §10.3.3) — applies to block-level elements
        // in normal flow. For inline-level elements (inline-block, inline-flex, etc.),
        // auto margins evaluate to 0 (CSS 2.1 §10.3.10).
        let is_block_level = node.style.is_block_level()
            && !matches!(
                node.used_display(),
                Display::InlineBlock | Display::Inline | Display::InlineFlex | Display::InlineGrid
            );
        if is_block_level {
            if let Some(content_w) = rbox.content_width {
                let left_auto = node.style.margin_left.is_auto();
                let right_auto = node.style.margin_right.is_auto();
                if left_auto || right_auto {
                    let non_margin = rbox.border_left
                        + rbox.padding_left
                        + content_w
                        + rbox.padding_right
                        + rbox.border_right;
                    let available = (containing_w - non_margin).max(0.0);
                    if left_auto && right_auto {
                        let ml = (available / 2.0).floor();
                        rbox.margin_left = ml;
                        rbox.margin_right = available - ml;
                    } else if left_auto {
                        rbox.margin_left = available - rbox.margin_right;
                    } else {
                        rbox.margin_right = available - rbox.margin_left;
                    }
                }
            }
        }

        if node.has_css_replacement_image() {
            clear_layout_children(node);
            node.layout.set_inline_flow_geometry(None);
            node.layout.line_cache.clear();
            node.layout.inline_runs.clear();
            let width = rbox.content_width.unwrap_or(DEFAULT_REPLACED_OBJECT_SIZE.0).max(0.0);
            let height = rbox.content_height.unwrap_or(DEFAULT_REPLACED_OBJECT_SIZE.1).max(0.0);
            block::build_box_rects(node, &rbox,
                x + rbox.margin_left + rbox.border_left + rbox.padding_left,
                y + rbox.margin_top + rbox.border_top + rbox.padding_top,
                width, height, rbox.margin_left, rbox.margin_right);
            node.layout.baseline = node.layout.border_rect.bottom() + rbox.margin_bottom;
            node.layout.scroll_width = width;
            node.layout.scroll_height = height;
            node.layout.scroll_left = 0.0;
            node.layout.scroll_top = 0.0;
            node.layout.resolved_content_width = width;
            node.layout.layout_dirty = false;
            node.layout.intrinsic_dirty = false;
            remember_box_constraints(node, c);
            return None;
        }

        if native_replaced {
            clear_layout_children(node);
            node.layout.set_inline_flow_geometry(None);
            node.layout.line_cache.clear();
            node.layout.inline_runs.clear();
            node.layout.box_fragments.clear();
            node.layout.client_rect_publication = None;

            let fallback_h = match node.tag.as_str() {
                "input" => {
                    if matches!(
                        node.attributes.get("type").map(|s| s.as_str()),
                        Some("checkbox" | "radio")
                    ) {
                        font_px.max(13.0)
                    } else if crate::types::input_uses_minimum_normal_line_height(
                        node.attributes
                            .get("type")
                            .map(String::as_str)
                            .unwrap_or("text"),
                    ) {
                        let fonts = unsafe { self.font_system.map(|fonts| &mut *fonts) };
                        let (_, _, normal) =
                            inline_layout::font_metrics_for_style(fonts, &node.style, font_px);
                        if node.style.line_height.is_auto() {
                            normal
                        } else {
                            self.res_len(&node.style.line_height, font_px, font_px, root_font_px)
                                .max(normal)
                        }
                    } else {
                        (font_px * 1.5).ceil().max(20.0)
                    }
                }
                "select" => {
                    if crate::html::forms::is_list_box(node) {
                        let rows = if node.style.field_sizing.eq_ignore_ascii_case("content") {
                            crate::html::forms::option_ids(node).len().max(1) as f32
                        } else {
                            crate::html::forms::display_size(node).max(1) as f32
                        };
                        crate::html::forms::list_box_row_height(font_px) * rows
                            + 2.0 * crate::html::forms::LIST_BOX_PADDING
                    } else {
                        (font_px * 1.35).ceil().max(18.0)
                    }
                }
                "textarea" => {
                    crate::html::forms::textarea_character_height(node) as f32
                        * self.text_control_line_height(node, font_px, root_font_px)
                        + node.style.scrollbar_width_px()
                }
                "progress" | "meter" => 16.0,
                "video" | "audio" => self
                    .intrinsic_dimensions(node)
                    .map(|(_, height)| height)
                    .unwrap_or(150.0),
                _ => 0.0,
            };
            let final_w = rbox.content_width.unwrap_or_default().max(0.0);
            let content_height = if c.forced_height.is_none() {
                self.field_sizing_content_height(node, font_px, root_font_px, final_w)
                    .map(|height| {
                        let (minimum, maximum) = self.resolved_content_height_limits(
                            &node.style,
                            &rbox,
                            c.available_height,
                            font_px,
                            root_font_px,
                        );
                        height.clamp(minimum, maximum)
                    })
            } else {
                None
            };
            let mut final_h = content_height
                .unwrap_or_else(|| rbox.content_height.unwrap_or(fallback_h))
                .max(0.0);
            if node.tag == "iframe" && c.forced_height.is_none() {
                let (minimum, maximum) = self.resolved_content_height_limits(
                    &node.style,
                    &rbox,
                    c.available_height,
                    font_px,
                    root_font_px,
                );
                final_h = final_h.clamp(minimum, maximum);
            }
            block::build_box_rects(
                node,
                &rbox,
                x + rbox.margin_left + rbox.border_left + rbox.padding_left,
                y + rbox.margin_top + rbox.border_top + rbox.padding_top,
                final_w,
                final_h,
                rbox.margin_left,
                rbox.margin_right,
            );
            // Replaced controls have no descendant margins to collapse with,
            // but their own margins still adjoin normal-flow block siblings.
            node.layout.set_collapsed_margins(rbox.margin_top, rbox.margin_bottom);
            node.layout.scroll_width = final_w;
            node.layout.scroll_height = final_h;
            if node.tag == "select" && crate::html::forms::is_list_box(node) {
                node.layout.scroll_height = final_h.max(
                    crate::html::forms::option_ids(node).len() as f32
                        * crate::html::forms::list_box_row_height(font_px)
                        + 2.0 * crate::html::forms::LIST_BOX_PADDING,
                );
            } else if node.tag == "textarea" {
                let value = crate::types::input_value(node);
                let mut width = node.scrollport_content_width();
                let mut extent =
                    self.text_control_extent(node, &value, width, font_px, root_font_px);
                node.layout.scroll_height = final_h.max(extent.1);
                let with_gutter = node.scrollport_content_width();
                if with_gutter < width {
                    width = with_gutter;
                    extent = self.text_control_extent(node, &value, width, font_px, root_font_px);
                    node.layout.scroll_height = final_h.max(extent.1);
                }
                node.layout.scroll_width = width.max(extent.0);
            }
            if crate::html::forms::is_list_box(node) {
                node.layout.scroll_width = node.scrollport_content_width();
            }
            node.layout.scroll_left = node.layout.scroll_left.clamp(
                0.0,
                (node.layout.scroll_width - node.scrollport_content_width()).max(0.0),
            );
            node.layout.scroll_top = node
                .layout
                .scroll_top
                .clamp(0.0, (node.layout.scroll_height - final_h).max(0.0));
            node.layout.resolved_content_width = final_w;
            if node.tag == "iframe" {
                node.layout.baseline = node.layout.margin_rect.bottom();
            }
            node.layout.layout_dirty = false;
            node.layout.intrinsic_dirty = false;
            remember_box_constraints(node, c);
            return None;
        }

        // ── Layout subtree pruning ────────────────────────────────────────────
        // If this box's resolved content width is identical to the previous
        // layout AND nothing is dirty AND there is no incoming float context
        // (which could alter line widths), the entire subtree produces exactly
        // the same geometry as before.  We just shift the cached rects to the
        // new position without re-running any layout algorithm.
        //
        // This is the dominant win on resize for fixed-width components nested
        // inside a fluid viewport (grid cards, sidebar items, etc.) — their
        // content width never changes even when the viewport grows or shrinks.
        // Also disable pruning when the viewport height changed so that vh-units
        // (e.g. height: 100vh) and flex-stretch heights dependent on the viewport
        // are recalculated rather than returning stale cached geometry.
        let viewport_h_unchanged = self.viewport_h == self.last_geometry_viewport_h;
        #[cfg(test)]
        crate::frame::inset_animation_work_tests::table_trace("resolved-reuse-guard", node, Some(c),
            || serde_json::json!({
                "same_height": same_containing_height(node.layout.last_containing_height, c.available_height),
                "same_sizing": same_box_sizing_context(node, c),
                "parent_float": has_parent_float_context,
                "viewport_height_ok": viewport_h_unchanged,
                "intrinsic_width_keyword": node.style.width.intrinsic().is_some(),
                "resolved_width": node.layout.resolved_content_width,
                "requested_content_width": rbox.content_width,
                "requested_content_height": rbox.content_height,
            }));
        if !has_parent_float_context
            && same_box_sizing_context(node, c)
            && node.style.width.intrinsic().is_none()
            && !node.layout.layout_dirty
            && !node.has_dirty_descendant
            && !node.has_dirty_layout_descendant
            && node.layout.resolved_content_width > 0.0
            && same_containing_height(node.layout.last_containing_height, c.available_height)
            && viewport_h_unchanged
        {
            let new_content_w = if let Some(cw) = rbox.content_width {
                cw
            } else {
                let outer = rbox.margin_left
                    + rbox.border_left
                    + rbox.padding_left
                    + rbox.border_right
                    + rbox.padding_right
                    + rbox.margin_right;
                (containing_w - outer).max(0.0)
            };
            // Also check the explicit content height hasn't changed.
            // This catches flex-stretch re-layouts where the parent mutates
            // child.style.height before calling layout_box a second time.
            let height_ok = match rbox.content_height {
                None => true, // auto height is determined by children — safe
                Some(h) => (h - node.layout.content_rect.h).abs() < 0.5,
            };
            if (new_content_w - node.layout.resolved_content_width).abs() < 0.5 && height_ok {
                // Content size is unchanged — just move the subtree.
                let dx = (x + rbox.margin_left) - node.layout.border_rect.x;
                let dy = (y + rbox.margin_top) - node.layout.border_rect.y;
                if dx.abs() > 0.01 || dy.abs() > 0.01 {
                    shift_rects(node, dx, dy);
                }
                node.layout.layout_dirty = false;
                remember_box_constraints(node, c);
                return None;
            }
        }

        // Check for custom component — treated as replaced element with cached dimensions.
        // Only re-measure when the node is dirty (attribute changed, explicit invalidation).
        let is_trait_component = self.component_registry.get_component(&node.tag).is_some();
        let is_legacy_component =
            !is_trait_component && self.component_registry.map.contains_key(&node.tag);
        if is_trait_component || is_legacy_component {
            // Measure only on first layout or when dirty — cache the result
            if node.component_width == 0.0 || node.layout.layout_dirty {
                let (cw, ch) = if is_trait_component {
                    self.component_registry
                        .get_component(&node.tag)
                        .unwrap()
                        .measure(node, containing_w)
                } else {
                    let cb = self.component_registry.map.get(&node.tag).unwrap();
                    (cb.measure)(node, containing_w)
                };
                node.component_width = cw;
                node.component_height = ch;
            }
            let cw = node.component_width;
            let ch = node.component_height;
            let final_w = if node.style.width.is_auto() {
                cw
            } else {
                rbox.content_width.unwrap_or(cw)
            };
            let final_h = if node.style.height.is_auto() {
                ch
            } else {
                rbox.content_height.unwrap_or(ch)
            };
            block::build_box_rects(
                node,
                &rbox,
                x + rbox.margin_left + rbox.border_left + rbox.padding_left,
                y + rbox.margin_top + rbox.border_top + rbox.padding_top,
                final_w,
                final_h,
                rbox.margin_left,
                rbox.margin_right,
            );
            node.layout.layout_dirty = false;
            return None;
        }
        Some(rbox)
    }

    // Preflight returns before any descendant formatter is called.
    #[inline(never)]
    fn prepare_layout_entry(
        &self, node: &mut WebCore, c: &Constraints, has_parent_float_context: bool,
    ) -> Option<usize> {
        self.check_geometry_cancellation();
        #[cfg(test)]
        crate::frame::inset_animation_work_tests::table_trace("layout-entry", node, Some(c),
            || serde_json::json!({
                "same_height": same_containing_height(node.layout.last_containing_height, c.available_height),
                "same_sizing": same_box_sizing_context(node, c),
                "parent_float": has_parent_float_context,
                "viewport_height_ok": self.viewport_h == self.last_geometry_viewport_h
                    || self.last_geometry_viewport_h.is_nan(),
            }));
        // Fragment storage belongs to inline or table formatting, not to an
        // ordinary atomic/blockified box from a different formatting context.
        if !matches!(node.used_display(), Display::Inline | Display::Table) {
            node.layout.box_fragments.clear();
            if let Some(publication) = node.layout.client_rect_publication.as_deref_mut() {
                publication.sources = None;
                publication.edge_owners = None;
                // Cached orthogonal layout still needs its logical-to-physical map.
                if publication.flow_geometry.is_none() {
                    node.layout.client_rect_publication = None;
                }
            }
        }
        let containing_w = c.available_width;
        let x = c.x;
        let y = c.y;
        // Guard against infinite layout loops.
        #[cfg(test)]
        crate::frame::inset_animation_work_tests::record("entry", node.node_id);
        let calls = self.layout_calls.get();
        self.layout_calls.set(calls + 1);
        if calls > 5_000_000 {
            eprintln!("  [layout] ABORTING: >5M layout calls — infinite loop detected");
            node.layout.content_rect = Rect::new(x, y, containing_w, 0.0);
            node.layout.padding_rect = node.layout.content_rect;
            node.layout.border_rect = node.layout.content_rect;
            node.layout.margin_rect = node.layout.content_rect;
            return None;
        }
        // Guard against stack overflow on deeply nested DOMs.
        let depth = self.layout_depth.get();
        if depth >= MAX_LAYOUT_DEPTH {
            node.layout.content_rect = Rect::new(x, y, containing_w, 0.0);
            node.layout.padding_rect = node.layout.content_rect;
            node.layout.border_rect = node.layout.content_rect;
            node.layout.margin_rect = node.layout.content_rect;
            return None;
        }
        // Don't layout display:none
        if matches!(node.used_display(), Display::None) {
            clear_layout_subtree(node);
            return None;
        }

        if node.is_text_node()
            && node.text.chars().all(|ch| ch.is_ascii_whitespace())
            && matches!(
                node.style.white_space,
                WhiteSpace::Normal | WhiteSpace::Nowrap
            )
        {
            clear_layout_subtree(node);
            node.layout.layout_dirty = false;
            node.layout.intrinsic_dirty = false;
            node.layout.paint_dirty = false;
            node.has_dirty_layout_descendant = false;
            remember_box_constraints(node, c);
            return None;
        }

        if is_layout_inert_svg_node(node) {
            node.layout.set_inline_flow_geometry(None);
            node.layout.content_rect = Rect::default();
            node.layout.padding_rect = Rect::default();
            node.layout.border_rect = Rect::default();
            node.layout.margin_rect = Rect::default();
            return None;
        }

        // display:contents — the element itself generates no box.
        // Its children are promoted to the parent's formatting context.
        if matches!(node.used_display(), Display::Contents) {
            node.layout.set_inline_flow_geometry(None);
            node.layout.content_rect = Rect::default();
            node.layout.padding_rect = Rect::default();
            node.layout.border_rect = Rect::default();
            node.layout.margin_rect = Rect::default();
            return None;
        }

        // Fast path: skip full layout if the containing width hasn't changed
        // and the node isn't dirty. Just reposition the cached result.
        // Also skip when viewport height changed (vh-dependent elements need re-layout).
        // Note: during layout_geometry, last_geometry_viewport_h still holds the OLD value.
        if matches!(node.tag.as_str(), "input" | "textarea" | "select" | "button" | "progress" | "meter")
            && crate::renderer::display_list_builder::control_uses_length_context(&node.style)
        {
            let mut query = self.query_container_sizes.get();
            query.fallback_vertical = node.style.writing_mode != WritingMode::HorizontalTB;
            let context = ControlLengthContext { viewport: [self.viewport_w, self.viewport_h], query };
            if node.layout.control_length_context.as_deref() != Some(&context) {
                if let Some(stored) = node.layout.control_length_context.as_mut() { **stored = context; }
                else { node.layout.control_length_context = Some(Box::new(context)); }
                node.layout.layout_dirty = true;
                node.layout.intrinsic_dirty = true;
            }
        } else { node.layout.control_length_context = None; }
        let vh_ok = self.viewport_h == self.last_geometry_viewport_h
            || self.last_geometry_viewport_h.is_nan();
        if !node.layout.layout_dirty
            && !node.has_dirty_layout_descendant
            && node.layout.last_containing_width > 0.0
            && (node.layout.last_containing_width - containing_w).abs() < 0.01
            && same_containing_height(node.layout.last_containing_height, c.available_height)
            && node.layout.margin_rect.w > 0.0
            && node.layout.margin_rect.h > 0.0
            && !has_parent_float_context
            && same_box_sizing_context(node, c)
            && self.used_borders_for(node).is_none_or(|widths| widths == [
                node.layout.resolved_border_top, node.layout.resolved_border_right,
                node.layout.resolved_border_bottom, node.layout.resolved_border_left,
            ])
            && vh_ok
            && !matches!(node.used_display(), Display::None | Display::Contents)
        {
            #[cfg(test)]
            crate::frame::inset_animation_work_tests::record("skip", node.node_id);
            #[cfg(test)]
            crate::frame::inset_animation_work_tests::table_trace("layout-skip", node, Some(c),
                || serde_json::json!({}));
            perf::record_layout_skip();
            let dx = x - node.layout.margin_rect.x;
            let dy = y - node.layout.margin_rect.y;
            if dx.abs() > 0.01 || dy.abs() > 0.01 {
                shift_rects(node, dx, dy);
            }
            self.layout_depth.set(depth);
            return None;
        }

        Some(depth)
    }
    #[inline(never)]
    fn layout_table_box(
        &self, node: &mut WebCore, rbox: &ResolvedBox, c: &Constraints,
        child_c: &Constraints,
    ) -> f32 {
        let containing_w = c.available_width;
        let x = c.x;
        let y = c.y;
        let font_px = child_c.parent_font_px;
        let root_font_px = c.root_font_px;
        let mut table_rbox = *rbox;
        // Only collapsed-border tables suppress padding (CSS 2 §17.6.2).
        if node.style.border_collapse {
            if node.style.box_sizing == BoxSizing::BorderBox {
                // Content sizes were resolved using the specified padding.
                // Forced sizes are already content sizes, not border-box inputs.
                if c.forced_width.is_none() {
                    table_rbox.content_width = table_rbox.content_width.map(|width|
                        width + table_rbox.padding_left + table_rbox.padding_right);
                }
                if c.forced_height.is_none() {
                    table_rbox.content_height = table_rbox.content_height.map(|height|
                        height + table_rbox.padding_top + table_rbox.padding_bottom);
                }
            }
            table_rbox.padding_top = 0.0;
            table_rbox.padding_right = 0.0;
            table_rbox.padding_bottom = 0.0;
            table_rbox.padding_left = 0.0;
        }
        // Handle margin:auto centering for tables
        let mut table_c = if !node.style.width.is_auto()
            && (node.style.margin_left.is_auto() || node.style.margin_right.is_auto())
        {
            let tw = self.res_len(&node.style.width, font_px, containing_w, root_font_px);
            let non_margin = table_rbox.content_width.unwrap_or(tw)
                + table_rbox.inner_h_space();
            let available = (containing_w - non_margin).max(0.0);
            let (ml, _mr) =
                if node.style.margin_left.is_auto() && node.style.margin_right.is_auto() {
                    let ml = (available / 2.0).floor();
                    (ml, available - ml)
                } else if node.style.margin_left.is_auto() {
                    (available - table_rbox.margin_right, table_rbox.margin_right)
                } else {
                    (table_rbox.margin_left, available - table_rbox.margin_left)
                };
            Constraints::new(
                containing_w,
                x + ml - table_rbox.margin_left,
                y,
                font_px,
                root_font_px,
            )
        } else {
            *child_c
        };
        table_c.forced_width = c.forced_width;
        table_c.forced_height = c.forced_height;
        table_c.available_height = c.available_height;
        table::layout_table(self, node, &table_rbox, &table_c)
    }
    pub fn layout_box_with_fc(
        &self,
        node: &mut WebCore,
        c: &Constraints,
        fc: Option<&mut FloatContext>,
    ) -> f32 {
        let Some(depth) = self.prepare_layout_entry(node, c, fc.is_some()) else {
            return node.layout.margin_rect.h;
        };
        let containing_w = c.available_width;
        let x = c.x;
        let y = c.y;
        let parent_font_px = c.parent_font_px;
        let root_font_px = c.root_font_px;

        self.layout_depth.set(depth + 1);
        #[cfg(test)]
        crate::frame::inset_animation_work_tests::record("execute", node.node_id);
        let _profile_box = perf::node_span("layout-box", node.node_id);
        let _query_writing_mode_scope = self.enter_query_writing_mode(&node.style);
        let _font_length_scope = self.enter_font_length_style(&node.style);

        perf::record_layout_call();
        perf::record_depth(depth as u32);
        let font_px = node.style.font_size_px(parent_font_px, root_font_px);

        node.layout.resolved_overflow_clip_margin = if node.style.overflow_clip_margin
            == ComputedStyle::INITIAL_OVERFLOW_CLIP_MARGIN
        {
            0.0
        } else {
            crate::css::parse_overflow_clip_margin(&node.style.overflow_clip_margin)
                .map(|(_, length)| self.res_len(&length, font_px, containing_w, root_font_px))
                .unwrap_or(0.0)
        };

        if node.tag == "frame" {
            // Frames outside a frameset have no child-document viewport.
            clear_layout_subtree(node);
            self.layout_depth.set(depth);
            return 0.0;
        }
        if node.tag == "frameset" {
            let h = frameset::layout(self, node, c, font_px);
            self.layout_depth.set(depth);
            return h;
        }

        let rbox = match self.prepare_box_for_layout(node, c, font_px, fc.is_some()) {
            Some(rbox) => rbox,
            None => {
                self.layout_depth.set(depth);
                return node.layout.margin_rect.h;
            }
        };
        node.layout.set_inline_flow_geometry(None);

        // Track the nearest positioned ancestor's padding rect for abs children.
        let old_pos_cb = self.pos_cb.get();
        let old_fixed_cb = self.fixed_cb.get();
        let old_fixed_cb_owner = self.fixed_cb_owner.get();
        // CSS spec: positioned elements AND elements with transform/filter/will-change
        // create a containing block for absolute/fixed descendants.
        if establishes_positioned_containing_block(node) {
            let est_padding_x = x + rbox.margin_left + rbox.border_left;
            let est_padding_y = y + rbox.margin_top + rbox.border_top;
            let est_content_w = rbox
                .content_width
                .unwrap_or((containing_w - rbox.h_space()).max(0.0));
            let est_padding_w = est_content_w + rbox.padding_left + rbox.padding_right;
            let est_padding_h = rbox
                .content_height
                .map(|height| height + rbox.padding_top + rbox.padding_bottom)
                .unwrap_or(self.viewport_h);
            self.pos_cb.set(Rect::new(
                est_padding_x,
                est_padding_y,
                est_padding_w,
                est_padding_h,
            ));
            if establishes_fixed_positioned_containing_block(node) {
                self.fixed_cb_owner.set(Some(node.node_id));
                self.fixed_cb.set(Rect::new(
                    est_padding_x,
                    est_padding_y,
                    est_padding_w,
                    est_padding_h,
                ));
            }
        }

        // Shadow DOM: layout reads `effective_children()`, which answers the
        // shadow tree when there is one. There used to be a swap here that
        // moved the shadow children into `node.children` "so all existing
        // layout code works unchanged" — but it emptied `shadow_root.children`
        // for the duration, and `effective_children()` reads exactly that. So
        // every caller of the accessor (the formatting-context dispatch,
        // `has_block_children`, block, grid) saw an EMPTY child list and laid
        // out nothing, while flex — which read `node.children` directly —
        // worked. Shadow DOM rendered nothing, and which paths were affected
        // depended on which accessor each happened to use.

        // Replaced elements (input, select, textarea, img) cannot be flex/grid
        // containers per CSS spec — blockify for dispatch WITHOUT mutating style.
        let is_button_input = node.tag == "input"
            && matches!(
                node.attributes.get("type").map(|s| s.as_str()),
                Some("submit") | Some("button") | Some("reset")
            );
        let effective_display = if !is_button_input && !node.uses_html_image_alt_flow()
            && matches!(
                node.tag.as_str(),
                "input" | "select" | "textarea" | "img" | "video" | "canvas" | "iframe"
            ) {
            match node.used_display() {
                Display::Flex | Display::Grid => Display::Block,
                Display::InlineFlex | Display::InlineGrid => Display::InlineBlock,
                other => other,
            }
        } else {
            node.used_display()
        };

        // Build child constraints from resolved font size
        let mut child_c = Constraints::new(containing_w, x, y, font_px, root_font_px);
        child_c.force_independent_formatting_context = c.force_independent_formatting_context;
        child_c.available_height = c.available_height;
        let mut independent_rbox = rbox;
        if matches!(effective_display, Display::Flex | Display::Grid)
            && node.style.float == Float::None && node.style.width.is_auto()
            && rbox.content_width.is_none()
            && let Some(context) = fc.as_ref()
        {
            let (band_x, band_width) = block::bfc_float_band(context, &rbox, &child_c);
            if band_width < containing_w {
                // Narrow the auto outer size, not its containing block: own
                // percentage constraints and box edges keep their original basis.
                independent_rbox.content_width = Some((band_width - rbox.h_space()).max(0.0));
                child_c.x = band_x;
            }
        }

        let h = match effective_display {
            Display::Flex | Display::InlineFlex => flex::layout_flex(self, node, &independent_rbox, &child_c),
            Display::Grid | Display::InlineGrid => grid::layout_grid(self, node, &independent_rbox, &child_c),
            Display::Table => self.layout_table_box(node, &rbox, c, &child_c),
            _ => {
                table::wrap_orphan_table_boxes_in_anonymous_tables(node);

                // Determine if children are block-level or inline-level.
                // Also use block layout when ALL non-abs, non-hidden children are
                // floated (no inline content to lay out). When floats and inline
                // content coexist, inline layout handles them via Float items.
                let children = node.effective_children();
                let has_any_inline = has_in_flow_inline_children(node);
                let has_only_floats = !has_any_inline
                    && children.iter().any(|c| {
                        !matches!(c.used_display(), Display::None)
                            && !matches!(c.style.position, Position::Absolute | Position::Fixed)
                            && !matches!(c.style.float, Float::None)
                    });
                let empty_block_level_box = !matches!(
                    effective_display,
                    Display::Inline
                        | Display::InlineBlock
                        | Display::InlineFlex
                        | Display::InlineGrid
                ) && node.inline_text_source().is_empty()
                    && node.style.before_content.is_empty()
                    && node.style.after_content.is_empty()
                    && !inline_layout::is_empty_editing_host(node)
                    && children.iter().all(|c| {
                        matches!(c.used_display(), Display::None)
                            || matches!(c.style.position, Position::Absolute | Position::Fixed)
                            || is_collapsed_whitespace_text(c)
                    });
                // A flow root isolates floats, but its inline-only content
                // still uses the inline formatter and its shared line metrics.
                let split_inline_flow = node.uses_html_image_alt_flow()
                    || inline_layout::has_split_inline_flow(node);
                if block::establishes_column_context(&node.style)
                    || (!split_inline_flow
                        && (has_block_children(node)
                            || inline_layout::wraps_nested_block_flow(node)))
                    || has_only_floats
                    || empty_block_level_box
                {
                    block::layout_block_with_fc(self, node, &rbox, &child_c, fc)
                } else {
                    // Pass parent float context so inline content wraps around
                    // floats from ancestor block containers (CSS §9.5).
                    inline_layout::layout_inline_block_with_split_flow(
                        self, node, &rbox, &child_c, fc, split_inline_flow,
                    )
                }
            }
        };

        // These formatting contexts have no container inline runs. Their
        // decorations still reach in-flow items, including anonymous text.
        if matches!(effective_display, Display::Flex | Display::InlineFlex
            | Display::Grid | Display::InlineGrid | Display::Table) {
            block::propagate_box_text_decoration(self, node, font_px);
        }

        if establishes_positioned_containing_block(node) {
            relayout_positioned_descendants_against_final_cb(
                self,
                node,
                node.layout.padding_rect,
                font_px,
                root_font_px,
                false,
            );
        }

        self.pos_cb.set(old_pos_cb);
        self.fixed_cb.set(old_fixed_cb);
        self.fixed_cb_owner.set(old_fixed_cb_owner);
        self.layout_depth.set(depth);
        node.layout.layout_dirty = false;
        node.layout.intrinsic_dirty = false;
        node.layout.paint_dirty = false;
        node.has_dirty_layout_descendant = false;
        remember_box_constraints(node, c);
        if (node.style.rare().contain_intrinsic_width_auto
            || node.style.rare().contain_intrinsic_height_auto)
            && !node.style.contain_size
            && !node.style.contain_inline_size
            && node.style.container_type == ContainerType::Normal
            && !node.skips_contents()
        {
            let size = (node.layout.content_rect.w, node.layout.content_rect.h);
            match &mut node.layout.last_uncontained_content_size {
                Some(remembered) => **remembered = size,
                slot @ None => *slot = Some(Box::new(size)),
            }
        } else if !node.style.rare().contain_intrinsic_width_auto
            && !node.style.rare().contain_intrinsic_height_auto
        {
            node.layout.last_uncontained_content_size = None;
        }
        h
    }

    /// Layout a box in inline context — returns (width, height, baseline).
    pub fn layout_inline(
        &self,
        node: &mut WebCore,
        max_w: f32,
        x: f32,
        y: f32,
        parent_font_px: f32,
        root_font_px: f32,
    ) -> (f32, f32, f32) {
        let font_px = node.style.font_size_px(parent_font_px, root_font_px);
        let _rbox = self.res_box(&node.style, font_px, max_w, root_font_px);

        let h = self.layout_box(
            node,
            &Constraints::new(max_w, x, y, parent_font_px, root_font_px),
        );
        let w = node.layout.border_rect.w;
        let baseline = node.layout.baseline;
        (w, h, baseline)
    }
}

// ─── Helper: does a box have any block-level children? ────────────────────────

/// Quick check if any node in the tree has a shadow root.
fn has_shadow_roots(node: &WebCore) -> bool {
    if node.shadow_root.is_some() {
        return true;
    }
    node.children.iter().any(|c| has_shadow_roots(c))
}

fn has_shadow_roots_with_projection_check(node: &WebCore, projected: &mut bool) -> bool {
    *projected |= crate::types::is_projected_slot_subtree(node);
    if node.shadow_root.is_some() { return true; }
    node.children.iter().any(|child| has_shadow_roots_with_projection_check(child, projected))
}

/// Walk the tree and resolve `<slot>` elements in all shadow roots.
fn resolve_all_slots(node: &mut WebCore, viewport_w: f32, viewport_h: f32) {
    node.resolve_slots(viewport_w, viewport_h);
    for child in &mut node.children {
        resolve_all_slots(child, viewport_w, viewport_h);
    }
    if let Some(ref mut sr) = node.shadow_root {
        for child in &mut sr.children {
            resolve_all_slots(child, viewport_w, viewport_h);
        }
    }
}

fn count_nodes(node: &WebCore) -> usize {
    1 + node.children.iter().map(|c| count_nodes(c)).sum::<usize>()
}

fn clear_display_contents_node(node: &mut WebCore) {
    if matches!(node.used_display(), Display::Contents) {
        clear_layout_rects(node);
    }
}

#[cfg(test)]
fn clear_display_contents_boxes(node: &mut WebCore) {
    geometry_finalization_tests::record_visit();
    clear_display_contents_node(node);
    for child in &mut node.children {
        clear_display_contents_boxes(child);
    }
    if let Some(shadow_root) = node.shadow_root.as_mut() {
        for child in &mut shadow_root.children {
            clear_display_contents_boxes(child);
        }
    }
}

fn clear_layout_dirty_node(node: &mut WebCore) {
    node.layout.layout_dirty = false;
    node.layout.intrinsic_dirty = false;
    node.has_dirty_layout_descendant = false;
}

fn clear_layout_dirty_flags(node: &mut WebCore) {
    #[cfg(test)]
    geometry_finalization_tests::record_visit();
    clear_layout_dirty_node(node);
    for child in &mut node.children {
        clear_layout_dirty_flags(child);
    }
    if let Some(shadow_root) = node.shadow_root.as_mut() {
        for child in &mut shadow_root.children {
            clear_layout_dirty_flags(child);
        }
    }
}

#[cfg(test)]
fn finalize_geometry_tree(node: &mut WebCore) {
    finalize_geometry_tree_with_paint(node, None);
}

fn finalize_geometry_tree_with_paint(node: &mut WebCore,
    mut paint: Option<&mut crate::css::fill_stroke::PaintFontFinalization<'_>>) {
    #[cfg(test)]
    if paint.is_none() && geometry_finalization_tests::baseline_enabled() {
        clear_layout_inert_svg_subtrees(node, false);
        clear_display_contents_boxes(node);
        clear_layout_dirty_flags(node);
        return;
    }
    fn visit(node: &mut WebCore, inside_inert_svg: bool,
        paint: &mut Option<&mut crate::css::fill_stroke::PaintFontFinalization<'_>>) {
        #[cfg(test)]
        geometry_finalization_tests::record_visit();
        #[cfg(test)]
        crate::frame::inset_animation_work_tests::record("finalize-visit", node.node_id);
        let inert = clear_layout_inert_svg_node(node, inside_inert_svg);
        clear_display_contents_node(node);
        clear_layout_dirty_node(node);
        if let Some(paint) = paint { paint.finalize_node(node); }
        for child in &mut node.children {
            visit(child, inert, paint);
        }
        if let Some(shadow) = node.shadow_root.as_mut() {
            for child in &mut shadow.children {
                visit(child, inert, paint);
            }
        }
    }
    visit(node, false, &mut paint);
}

#[cfg(test)]
mod geometry_finalization_tests {
    use super::*;

    thread_local! {
        static BASELINE: Cell<bool> = const { Cell::new(false) };
        static VISITS: Cell<Option<usize>> = const { Cell::new(None) };
    }

    pub(super) fn baseline_enabled() -> bool { BASELINE.with(Cell::get) }
    pub(super) fn record_visit() {
        VISITS.with(|visits| {
            if let Some(count) = visits.get() { visits.set(Some(count + 1)); }
        });
    }

    struct Scope(bool, Option<usize>);
    impl Scope {
        fn enter(old: bool) -> Self {
            Self(BASELINE.with(|flag| flag.replace(old)), VISITS.with(|count| count.replace(Some(0))))
        }
    }
    impl Drop for Scope {
        fn drop(&mut self) {
            BASELINE.with(|flag| flag.set(self.0));
            VISITS.with(|count| count.set(self.1));
        }
    }

    fn compare(actual: &WebCore, expected: &WebCore) {
        assert_eq!((&actual.tag, &actual.text, actual.node_id),
            (&expected.tag, &expected.text, expected.node_id));
        // LayoutBox's derived Debug includes every retained field, including
        // line/caret caches, intrinsic cells, fragments and all dirty flags.
        assert_eq!(format!("{:?}", actual.layout), format!("{:?}", expected.layout),
            "layout of {} #{}", actual.tag, actual.node_id);
        assert_eq!((actual.cascade_dirty, actual.has_dirty_descendant, actual.has_dirty_layout_descendant),
            (expected.cascade_dirty, expected.has_dirty_descendant, expected.has_dirty_layout_descendant));
        assert_eq!(actual.children.len(), expected.children.len());
        for (actual, expected) in actual.children.iter().zip(&expected.children) {
            compare(actual, expected);
        }
        match (&actual.shadow_root, &expected.shadow_root) {
            (Some(actual), Some(expected)) => {
                assert_eq!(actual.children.len(), expected.children.len());
                for (actual, expected) in actual.children.iter().zip(&expected.children) {
                    compare(actual, expected);
                }
            }
            (None, None) => {}
            _ => panic!("shadow attachment changed"),
        }
    }

    fn populate(node: &mut WebCore, depth: usize) {
        let value = depth as f32 + 1.25;
        node.layout.content_rect = Rect::new(-value, value, 91.0, 22.0);
        node.layout.padding_rect = Rect::new(-value - 1.0, value, 93.0, 24.0);
        node.layout.border_rect = Rect::new(-value - 2.0, value, 95.0, 26.0);
        node.layout.margin_rect = Rect::new(-value - 3.0, value, 97.0, 28.0);
        node.layout.scroll_width = 123.0;
        node.layout.scroll_height = 234.0;
        node.layout.scroll_left = -3.5;
        node.layout.scroll_top = 7.25;
        node.layout.baseline = value;
        node.layout.cached_intrinsic_w.set(56.0);
        node.layout.resolved_overflow_clip_margin = 4.5;
        node.layout.box_fragments = vec![node.layout.border_rect];
        node.layout.line_cache = vec![crate::types::LayoutLine {
            width: 15.0, height: 18.0, char_x: vec![0.0, 4.5, 15.0], ..Default::default()
        }];
        node.layout.layout_dirty = true;
        node.layout.intrinsic_dirty = true;
        node.layout.paint_dirty = depth % 2 == 0;
        node.has_dirty_layout_descendant = true;
        node.has_dirty_descendant = depth % 2 == 1;
        node.cascade_dirty = depth % 2 == 0;
        for child in &mut node.children { populate(child, depth + 1); }
        if let Some(shadow) = node.shadow_root.as_mut() {
            for child in &mut shadow.children { populate(child, depth + 1); }
        }
    }

    fn fixture() -> WebCore {
        let mut root = WebCore::new("main");
        let mut contents = WebCore::new("section");
        std::sync::Arc::make_mut(&mut contents.style).display = Display::Contents;
        contents.children.push(WebCore::new("span"));
        let mut inert = WebCore::new("g");
        inert.children.push(contents.clone());
        inert.attach_shadow(crate::types::ShadowMode::Open, "");
        inert.shadow_root.as_mut().unwrap().children.push(WebCore::new("article"));
        let mut host = WebCore::new("aside");
        host.children.push(contents.clone());
        host.attach_shadow(crate::types::ShadowMode::Open, "");
        let mut projected = WebCore::new("div");
        projected.svg_tree_path = Some(vec![0, 1]);
        projected.children.push(WebCore::new("span"));
        host.shadow_root.as_mut().unwrap().children.extend([contents.clone(), projected]);
        root.children.extend([contents, inert, host, WebCore::new("p")]);
        populate(&mut root, 0);
        root
    }

    fn nodes(node: &WebCore) -> usize {
        1 + node.children.iter().map(nodes).sum::<usize>()
            + node.shadow_root.as_ref().map_or(0, |shadow| shadow.children.iter().map(nodes).sum::<usize>())
    }

    #[test]
    fn geometry_finalization_fusion_matches_all_fields_and_reduces_three_walks_to_one() {
        let source = fixture();
        for repeated in 0..3 {
            let mut expected = source.clone();
            let mut actual = source.clone();
            let old_visits = {
                let _scope = Scope::enter(true);
                for _ in 0..=repeated { finalize_geometry_tree(&mut expected); }
                VISITS.with(|count| count.get().unwrap())
            };
            let visits = {
                let _scope = Scope::enter(false);
                for _ in 0..=repeated { finalize_geometry_tree(&mut actual); }
                VISITS.with(|count| count.get().unwrap())
            };
            compare(&actual, &expected);
            assert_eq!(visits, nodes(&source) * (repeated + 1));
            assert_eq!(old_visits, visits * 3);
            let contents = &actual.children[0];
            assert_eq!(contents.layout.content_rect, Rect::default());
            assert_eq!(contents.layout.scroll_width, 123.0);
            assert_eq!(contents.layout.line_cache.len(), 1);
            let inert = &actual.children[1];
            assert!(inert.layout.line_cache.is_empty());
            assert_eq!(inert.layout.scroll_width, 0.0);
            assert_eq!(inert.shadow_root.as_ref().unwrap().children[0].layout.border_rect, Rect::default());
            assert_eq!(inert.layout.scroll_top, 7.25);
        }
    }

    #[test]
    fn geometry_finalization_fusion_preserves_css_dirty_pruning_and_light_shadow_policy() {
        for root_dirty in [false, true] {
            let mut source = fixture();
            source.has_dirty_descendant = root_dirty;
            source.children[0].has_dirty_descendant = false;
            source.children[0].children[0].has_dirty_descendant = true;
            source.children[2].has_dirty_descendant = true;
            source.children[2].shadow_root.as_mut().unwrap().children[0].has_dirty_descendant = true;
            let mut expected = source.clone();
            let mut actual = source;
            {
                let _scope = Scope::enter(true);
                finalize_geometry_tree(&mut expected);
            }
            crate::css::clear_descendant_dirty(&mut expected);
            {
                let _scope = Scope::enter(false);
                finalize_geometry_tree(&mut actual);
            }
            crate::css::clear_descendant_dirty(&mut actual);
            compare(&actual, &expected);
            assert!(actual.children[0].children[0].has_dirty_descendant, "clean ancestor prunes CSS clearing");
            assert!(actual.children[2].shadow_root.as_ref().unwrap().children[0].has_dirty_descendant,
                "CSS clearing does not enter shadow trees");
            assert_eq!(actual.children[2].has_dirty_descendant, !root_dirty);
        }
    }

    #[test]
    fn geometry_finalization_fusion_matches_cold_resize_and_repeated_layout() {
        let html = "<style>body{margin:0;font:18px/24px 'Rune Cache Fixture'}\
            .contents{display:contents}p{margin:0}svg{width:60px;height:30px}</style>\
            <main><section class=contents>before <b>nested words wrap</b><p>block words</p></section>\
            <svg viewBox='0 0 60 30'><g><rect width='20' height='15'/></g></svg>\
            <aside id=host><span>light child</span></aside><p>after text</p></main>";
        for scale in [1.0, 2.0] {
            let mut renderer = crate::Renderer::from_font_system(inline_layout::cache_test_font_system(false));
            let mut seed = renderer.load_html_vp(html, 320.0, 200.0);
            let host_id = seed.query_selector("#host").unwrap();
            seed.get_box_by_id_mut(host_id).unwrap().attach_shadow(crate::types::ShadowMode::Open,
                "<section style='display:contents'><span>shadow words</span></section>");
            {
                let engine = renderer.layout_engine();
                engine.viewport_h = 200.0;
                engine.scale = scale;
                engine.layout(&mut seed, 320.0);
            }
            let mut warm = tiny_skia::Pixmap::new((320.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
            renderer.render(&mut seed, &mut warm, scale);
            // Both sequences share font/database identity and the same authored
            // IDs; only the finalization algorithm differs.
            let mut run = |old| {
                let _scope = Scope::enter(old);
                let mut doc = seed.clone();
                let mut snapshots = Vec::new();
                for width in [320.0, 96.0, 180.0, 320.0, 320.0] {
                    {
                        let engine = renderer.layout_engine();
                        engine.viewport_h = 200.0;
                        engine.scale = scale;
                        engine.layout_no_cascade(&mut doc, width);
                    }
                    let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (200.0 * scale) as u32).unwrap();
                    renderer.invalidate_display_list();
                    renderer.render(&mut doc, &mut pixels, scale);
                    snapshots.push((doc.root.clone(), pixels.data().to_vec(), doc.layout_generation));
                }
                snapshots
            };
            let expected = run(true);
            let actual = run(false);
            for (actual, expected) in actual.iter().zip(&expected) {
                compare(&actual.0, &expected.0);
                assert_eq!(actual.1, expected.1, "cold pixels at DPR {scale}");
                assert_eq!(actual.2, expected.2);
            }
        }
    }
}

fn is_collapsed_whitespace_text(node: &WebCore) -> bool {
    node.is_text_node() && node.text.chars().all(|ch| ch.is_ascii_whitespace())
        && (node.text.is_empty() || match node.style.white_space {
            WhiteSpace::Normal | WhiteSpace::Nowrap => true,
            WhiteSpace::PreLine => !node.text.contains(['\n', '\r']),
            WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::BreakSpaces => false,
        })
}

/// Query direct children in the generated box tree without allocating paths.
pub(super) fn any_generated_box_child<F: FnMut(&WebCore) -> bool>(
    node: &WebCore,
    predicate: &mut F,
) -> bool {
    if node.used_display() == Display::None || is_layout_inert_svg_node(node) {
        return false;
    }
    node.effective_children().iter().any(|child| {
        match child.used_display() {
            Display::None => false,
            _ if is_layout_inert_svg_node(child) => false,
            Display::Contents => any_generated_box_child(child, predicate),
            _ => predicate(child),
        }
    })
}

fn has_in_flow_inline_children(node: &WebCore) -> bool {
    any_generated_box_child(node, &mut |child| {
        !matches!(child.style.position, Position::Absolute | Position::Fixed)
            && child.style.float == Float::None
            && child.style.is_inline_level()
            && !is_collapsed_whitespace_text(child)
    })
}

pub fn has_block_children(node: &WebCore) -> bool {
    any_generated_box_child(node, &mut |c| {
        matches!(
            c.style.position,
            Position::Static | Position::Relative | Position::Sticky
        ) && (c.style.is_block_level() || inline_layout::wraps_only_block_flow(c))
            && matches!(c.style.float, Float::None)
    })
}

fn is_inline_replaced_or_native_control(node: &WebCore) -> bool {
    node.is_atomic_inline_replaced()
}

// ─── Absolute / fixed positioning pass ───────────────────────────────────────

pub fn layout_positioned(
    engine: &LayoutEngine,
    node: &mut WebCore,
    containing_rect: Rect,
    parent_font_px: f32,
    root_font_px: f32,
) {
    layout_positioned_static(
        engine,
        node,
        containing_rect,
        parent_font_px,
        root_font_px,
        None,
        None,
    );
}

#[derive(Clone, Copy)]
struct PositionedDescendantSearch {
    absolute: bool,
    fixed: bool,
    direct_child_of_cb: bool,
    relayout_direct_children: bool,
}

pub(super) fn relayout_positioned_descendants_against_final_cb(
    engine: &LayoutEngine,
    node: &mut WebCore,
    containing_rect: Rect,
    font_px: f32,
    root_font_px: f32,
    relayout_direct_children: bool,
) {
    let old_fixed_cb = engine.fixed_cb.get();
    let old_fixed_cb_owner = engine.fixed_cb_owner.get();
    let captures_fixed =
        establishes_fixed_positioned_containing_block(node)
            && (old_fixed_cb != containing_rect || old_fixed_cb_owner != Some(node.node_id));
    if captures_fixed {
        engine.fixed_cb.set(containing_rect);
        engine.fixed_cb_owner.set(Some(node.node_id));
    }
    relayout_positioned_descendants_against_final_cb_impl(
        engine,
        node,
        containing_rect,
        font_px,
        root_font_px,
        PositionedDescendantSearch {
            absolute: true,
            fixed: captures_fixed,
            direct_child_of_cb: true,
            relayout_direct_children,
        },
    );
    engine.fixed_cb.set(old_fixed_cb);
    engine.fixed_cb_owner.set(old_fixed_cb_owner);
}

fn relayout_positioned_descendants_against_final_cb_impl(
    engine: &LayoutEngine,
    node: &mut WebCore,
    containing_rect: Rect,
    font_px: f32,
    root_font_px: f32,
    search: PositionedDescendantSearch,
) -> bool {
    if node.has_css_replacement_image() { return false; }
    let mut refreshed = false;
    let marker_placement = block::outside_marker_placement(node, font_px, root_font_px);
    for child in node.effective_children_mut() {
        if matches!(child.used_display(), Display::None) {
            continue;
        }

        let child_font_px = child.style.font_size_px(font_px, root_font_px);
        if child.style.position == Position::Fixed && search.fixed {
            let static_x = child.layout.margin_rect.x - containing_rect.x;
            let static_y = child.layout.margin_rect.y - containing_rect.y;
            layout_positioned_static(
                engine,
                child,
                containing_rect,
                font_px,
                root_font_px,
                Some(static_x),
                Some(static_y),
            );
            refreshed = true;
            continue;
        }

        if child.style.position == Position::Absolute && search.absolute {
            if !search.direct_child_of_cb || search.relayout_direct_children {
                let static_position = search.direct_child_of_cb.then_some(
                    (child.layout.margin_rect.x, child.layout.margin_rect.y));
                layout_positioned_static(
                    engine,
                    child,
                    containing_rect,
                    font_px,
                    root_font_px,
                    static_position.map(|(x, _)| x),
                    static_position.map(|(_, y)| y),
                );
                // Generated outside markers belong to the list item's principal
                // box, not the ancestor's absolute-positioning static slot.
                if let Some(placement) = marker_placement { placement.place(child); }
                refreshed = true;
            }
        }

        // Relative boxes intercept absolute descendants, but not fixed descendants.
        let search_absolute = search.absolute && !establishes_positioned_containing_block(child);
        let search_fixed = search.fixed && !establishes_fixed_positioned_containing_block(child);
        if !search_absolute && !search_fixed {
            continue;
        }

        refreshed |= relayout_positioned_descendants_against_final_cb_impl(
            engine,
            child,
            containing_rect,
            child_font_px,
            root_font_px,
            PositionedDescendantSearch {
                absolute: search_absolute,
                fixed: search_fixed,
                direct_child_of_cb: false,
                relayout_direct_children: false,
            },
        );
    }
    if refreshed {
        // A descendant's final containing block can differ from the temporary
        // origin used to measure its inline ancestors. Rebuild local extents
        // bottom-up rather than carrying those temporary bounds into the page.
        let rect = node.layout.content_rect;
        let auto_vertical = node.used_overflow().1 == Overflow::Auto
            && node.layout.scroll_height > rect.h;
        let (left_gutter, right_gutter) = vertical_scrollbar_gutters(engine, node, auto_vertical);
        let scrollport_width = (rect.w - left_gutter - right_gutter).max(0.0);
        let content_x = rect.x + left_gutter;
        let flow_width = node.layout.line_cache.iter()
            .map(|line| line.x + line.width - content_x)
            .fold(scrollport_width, f32::max);
        let flow_height = node.layout.line_cache.iter()
            .map(|line| line.y + line.height - rect.y)
            .fold(rect.h, f32::max);
        let (width, height) = scroll_extents_from_children(
            engine, node, content_x, rect.y, flow_width, flow_height,
        );
        node.layout.scroll_width = width;
        node.layout.scroll_height = height;
        // Natural overflow is not the scrollport used to clamp existing offsets.
        clamp_scroll_offsets(node, scrollport_width, rect.h);
    }
    refreshed
}

#[cfg(test)]
mod positioned_prelayout_box_tests {
    use super::*;
    thread_local! {
        static BASELINE: Cell<bool> = const { Cell::new(false) };
        static CALLS: Cell<Option<usize>> = const { Cell::new(None) };
    }
    pub(super) fn baseline_enabled() -> bool { BASELINE.with(Cell::get) }
    pub(super) fn record_resolution() {
        CALLS.with(|calls| { if let Some(count) = calls.get() { calls.set(Some(count + 1)); } });
    }
    struct Scope(bool, Option<usize>);
    impl Scope {
        fn enter(old: bool) -> Self {
            Self(BASELINE.with(|flag| flag.replace(old)), CALLS.with(|calls| calls.replace(Some(0))))
        }
    }
    impl Drop for Scope {
        fn drop(&mut self) {
            BASELINE.with(|flag| flag.set(self.0)); CALLS.with(|calls| calls.set(self.1));
        }
    }

    #[test]
    fn positioned_stretch_clamped_width_needs_only_one_layout() {
        for display in [Display::Block, Display::Flex, Display::Grid] {
            let mut node = WebCore::new("div");
            let style = std::sync::Arc::make_mut(&mut node.style);
            style.display = display;
            style.position = Position::Absolute;
            style.left = CssLength::Zero;
            style.right = CssLength::Zero;
            style.max_width = CssLength::Px(100.0);
            style.padding_left = CssLength::Px(10.0);
            style.padding_right = CssLength::Px(10.0);
            let enabled = perf::is_enabled();
            perf::enable();
            perf::reset();
            let engine = LayoutEngine::new();
            layout_positioned_static(&engine, &mut node, Rect::new(0.0, 0.0, 400.0, 200.0),
                16.0, 16.0, None, None);
            let calls = perf::counters().layout_calls;
            if !enabled { perf::disable(); }
            assert_eq!(node.layout.content_rect.w, 100.0, "{display:?}");
            assert_eq!(calls, 1, "a clamped forced width is final: {display:?}");
        }
    }

    #[test]
    fn positioned_prelayout_box_reuse_exact_resolution_counts_and_constraints() {
        for (tag, axes, definite, natural, expected_calls) in [
            ("div", 3, false, false, 2),
            ("div", 1, false, false, 1),
            ("div", 2, false, false, 2),
            ("div", 0, false, false, 1),
            ("div", 3, true, false, 0),
            // Replaced sizing no longer enters opposing-inset pre-resolution.
            ("img", 3, false, true, 0),
            ("input", 3, false, false, 0),
        ] {
            for position in [Position::Absolute, Position::Fixed] {
                let mut seed = WebCore::new(tag);
                let style = std::sync::Arc::make_mut(&mut seed.style);
                style.display = Display::Block; style.position = position;
                if axes & 1 != 0 { style.left = CssLength::Px(3.125); style.right = CssLength::Percent(7.5); }
                if axes & 2 != 0 { style.top = CssLength::Px(5.25); style.bottom = CssLength::Percent(12.5); }
                style.margin_left = CssLength::Percent(1.25);
                style.padding_top = CssLength::Px(2.25);
                style.padding_right = CssLength::Percent(3.25);
                if definite { style.width = CssLength::Px(31.25); style.height = CssLength::Px(17.5); }
                if natural { seed.image_width = 200; seed.image_height = 100; }
                let run = |old| {
                    let _scope = Scope::enter(old);
                    let mut node = seed.clone();
                    let mut engine = LayoutEngine::new();
                    engine.viewport_w = 421.25; engine.viewport_h = 241.5;
                    let containing = Rect::new(13.125, -7.25, 201.5, 103.75);
                    engine.fixed_cb.set(containing); engine.pos_cb.set(containing);
                    layout_positioned_static(&engine, &mut node, containing, 16.0, 16.0, Some(4.5), Some(7.25));
                    (format!("{:?}", node.layout), CALLS.with(|calls| calls.get().unwrap()))
                };
                let expected = run(true);
                let actual = run(false);
                assert_eq!(actual.0, expected.0, "{tag}/{axes}/{position:?}");
                assert_eq!(expected.1, expected_calls);
                assert_eq!(actual.1, expected_calls.min(1));
            }
        }
    }

    fn compare(actual: &WebCore, expected: &WebCore) {
        assert_eq!((&actual.tag, &actual.text, actual.node_id, &actual.style),
            (&expected.tag, &expected.text, expected.node_id, &expected.style));
        assert_eq!(format!("{:?}", actual.layout), format!("{:?}", expected.layout),
            "{} #{}", actual.tag, actual.node_id);
        assert_eq!(actual.children.len(), expected.children.len());
        for (actual, expected) in actual.children.iter().zip(&expected.children) { compare(actual, expected); }
    }

    fn run(renderer: &mut crate::Renderer, seed: &Document, old: bool, scale: f32, callbacks: bool)
        -> (Vec<(WebCore, Vec<u8>)>, Vec<(u32, u32)>, usize) {
        let _scope = Scope::enter(old);
        let mut doc = seed.clone();
        crate::html::rebuild_arena_from_tree(&mut doc.arena, &mut doc.root);
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut renderer.font_system);
        engine.viewport_h = 240.0; engine.scale = scale;
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        if callbacks {
            let capture = calls.clone();
            engine.component_registry.register("widget", std::sync::Arc::new(move |node, width| {
                capture.lock().unwrap().push((node.node_id, width.to_bits())); (23.25, 19.5)
            }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
        }
        let mut snapshots = Vec::new();
        for (pass, width) in [420.0, 420.0, 260.0, 420.0].into_iter().enumerate() {
            if pass == 2 {
                let host = doc.get_element_by_id("host").unwrap();
                doc.set_attribute(host, "style", "direction:rtl;transform:translate(3.125px,-1.25px);font-size:19px");
                let target = doc.get_element_by_id("target").unwrap();
                doc.set_attribute(target, "style", "left:7.5%;right:2.25px;top:3.125px;bottom:9.5%;box-sizing:border-box");
            }
            engine.layout(&mut doc, width);
            let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (240.0 * scale) as u32).unwrap();
            renderer.invalidate_display_list(); renderer.render(&mut doc, &mut pixels, scale);
            snapshots.push((doc.root.clone(), pixels.data().to_vec()));
        }
        let calls = calls.lock().unwrap().clone();
        (snapshots, calls, CALLS.with(|calls| calls.get().unwrap()))
    }

    #[test]
    fn positioned_prelayout_box_reuse_resize_fonts_callbacks_and_exact_pixels() {
        let _environment = inline_layout::capture_font_metric_environment().install();
        inline_layout::set_font_metric_override("Later Positioned Box",
            inline_layout::FontMetricOverride { size_adjust: Some(1.25), ..Default::default() });
        for formatter in ["block", "flex", "grid"] {
            let seed = crate::parse_html(&format!("<style>html{{scrollbar-width:none}}body{{margin:0;font:16px/20px 'Later Positioned Box','Rune Cache Fixture'}}\
                #host{{position:relative;width:80%;height:180px;margin:5px;padding:3px;border:1px solid}}\
                #target{{position:absolute;display:{formatter};left:3.125px;right:7.5%;top:2.25px;bottom:12.5%;\
                padding:2.5%;margin:1.25%;border:1px solid;background:#ddeeff;grid-template-columns:auto 1fr;gap:2px}}\
                #fixed{{position:fixed;left:8px;right:9px;top:10px;bottom:11px;pointer-events:none}}\
                .float{{float:left;width:19px;height:31px}}p{{margin:0}}widget{{display:block}}\
                img{{position:absolute;left:0;right:0;top:0;bottom:0}}</style>\
                <section id=host><div id=target><span class=float></span><p>Neutral words ffi</p><widget></widget></div>\
                <i id=fixed></i><img width=11 height=7></section>"));
            for scale in [1.0, 2.0] {
                for tiled in [false, true] {
                    for callbacks in [false, true] {
                        let mut renderer = crate::Renderer::from_font_system(inline_layout::cache_test_font_system(false));
                        renderer.use_tiles = tiled;
                        let mut metrics = Vec::new();
                        for arrived in [false, true] {
                            if arrived {
                                let mut face = renderer.font_system.db().faces().next().unwrap().clone();
                                face.id = fontdb::ID::dummy();
                                face.families = vec![("Later Positioned Box".into(), fontdb::Language::English_UnitedStates)];
                                renderer.font_system.db_mut().push_face_info(face);
                            }
                            let expected = run(&mut renderer, &seed, true, scale, callbacks);
                            let actual = run(&mut renderer, &seed, false, scale, callbacks);
                            assert!(actual.2 < expected.2, "prelayout resolutions {} vs {}", actual.2, expected.2);
                            assert_eq!(actual.1, expected.1);
                            if callbacks {
                                assert!(!actual.1.is_empty(),
                                    "component measurement must run: {formatter}/DPR{scale}/tiles{tiled}/font{arrived}");
                            }
                            for (pass, (actual, expected)) in actual.0.iter().zip(&expected.0).enumerate() {
                                compare(&actual.0, &expected.0);
                                assert!(actual.1 == expected.1,
                                    "pixels {formatter}/DPR{scale}/tiles{tiled}/font{arrived}/pass{pass}");
                            }
                            let mut engine = LayoutEngine::new();
                            engine.font_system = Some(&mut renderer.font_system);
                            let mut style = ComputedStyle::default();
                            style.font_family = "Later Positioned Box, Rune Cache Fixture".into();
                            metrics.push(engine.measure_text_for_style("Neutral words ffi", 16.0, &style).to_bits());
                        }
                        assert_ne!(metrics[0], metrics[1], "installed face must change actual metrics");
                    }
                }
            }
        }
    }
}

/// Layout an absolutely/fixed positioned element, with optional static position.
/// `static_x` is the document-space x where the element would appear in normal
/// flow — used when `left` and `right` are both `auto`.
/// `static_y` is the document-space y where the element would appear in normal
/// flow — used when `top` and `bottom` are both `auto`.
pub fn layout_positioned_static(
    engine: &LayoutEngine,
    node: &mut WebCore,
    containing_rect: Rect,
    parent_font_px: f32,
    root_font_px: f32,
    static_x: Option<f32>,
    static_y: Option<f32>,
) {
    if matches!(node.used_display(), Display::None) {
        clear_layout_subtree(node);
        return;
    }

    let font_px = node.style.font_size_px(parent_font_px, root_font_px);
    // By default the containing block is the passed containing_rect. For `fixed`
    // positioned elements, use the fixed-position containing block stack: the
    // viewport unless a transform/filter/contain/will-change ancestor captured it.
    let mut containing_w = containing_rect.w;
    let mut containing_h = containing_rect.h;
    let mut containing_x = containing_rect.x;
    let mut containing_y = containing_rect.y;
    if node.style.position == Position::Fixed {
        node.layout.fixed_captured = engine.fixed_cb_owner.get().is_some();
        let fixed_cb = engine.fixed_cb.get();
        containing_w = fixed_cb.w;
        containing_h = fixed_cb.h;
        containing_x = fixed_cb.x;
        containing_y = fixed_cb.y;
    }

    let left_auto = node.style.left.is_auto();
    let right_auto = node.style.right.is_auto();
    let top_auto = node.style.top.is_auto();
    let bot_auto = node.style.bottom.is_auto();
    // Match the existing natural-dimension/native-control sizing paths.
    // Pending images remain replaced before intrinsic dimensions are known.
    let replaced = (node.style.width.is_auto() || node.style.height.is_auto())
        && (node.has_css_replacement_image()
            || (node.is_image_element() && !node.uses_html_image_alt_flow())
            || is_native_replaced_control(node) || engine.intrinsic_dimensions(node).is_some());
    let resolve_inset = |length: &CssLength, basis| engine.res_len_for_style(
        &node.style, length, font_px, basis, root_font_px);
    let res_l = resolve_inset(&node.style.left, containing_w);
    let res_r = resolve_inset(&node.style.right, containing_w);
    let res_t = resolve_inset(&node.style.top, containing_h);
    let res_b = resolve_inset(&node.style.bottom, containing_h);

    // Both opposing-inset calculations use the same immutable pre-layout inputs.
    let mut prelayout_box = None;
    let mut resolve_prelayout_box = || {
        #[cfg(test)]
        if positioned_prelayout_box_tests::baseline_enabled() { prelayout_box = None; }
        *prelayout_box.get_or_insert_with(|| {
            #[cfg(test)]
            positioned_prelayout_box_tests::record_resolution();
            resolve_box_vp(&node.style, font_px, containing_w, root_font_px,
                engine.viewport_w, engine.viewport_h, Some(containing_h))
        })
    };

    // If both horizontal sides are set AND width is auto, compute width from stretch.
    // If width is explicit (or the element has intrinsic size), don't stretch —
    // auto margins will center it instead (CSS 2.1 §10.3.7).
    let constrained_w = if !left_auto
        && !right_auto
        && node.style.width.is_auto()
        && !replaced
    {
        let rbox_inner = resolve_prelayout_box();
        let w = (containing_w
            - res_l
            - res_r
            - rbox_inner.margin_left
            - rbox_inner.margin_right
            - rbox_inner.inner_h_space())
        .max(0.0);
        Some(w)
    } else {
        None
    };

    // Replaced boxes resolve their own auto size, not opposing-inset stretch.
    let constrained_h = if !top_auto
        && !bot_auto
        && node.style.height.is_auto()
        && !replaced
    {
        let rbox_inner = resolve_prelayout_box();
        let h = (containing_h
            - res_t
            - res_b
            - rbox_inner.margin_top
            - rbox_inner.margin_bottom
            - rbox_inner.inner_v_space())
        .max(0.0);
        Some(h)
    } else {
        None
    };

    // Pass abspos stretch constraints into layout itself. If `top` and
    // `bottom` establish a definite used height for an auto-height element,
    // descendants need that height during flex/grid/block layout; patching the
    // parent rect afterward leaves children aligned against the pre-stretch box.
    let shrink_available = if !replaced && constrained_w.is_none() && node.style.width.is_auto() {
        Some(positioned_shrink_available_width(&resolve_prelayout_box(), containing_w, [res_l, res_r]))
    } else { None };
    let mut layout_c = Constraints::with_forced(
        containing_w,
        0.0,
        0.0,
        font_px,
        root_font_px,
        constrained_w,
        constrained_h,
    );
    if containing_h > 0.0 {
        layout_c.available_height = Some(containing_h);
    }
    if let Some(prepared) = prepared_positioned_shrink_to_fit(engine, node, &layout_c, [res_l, res_r]) {
        engine.layout_box(node, &prepared);
    } else {
        engine.layout_box(node, &layout_c);

        // Shrink-to-fit: retain provisional geometry for dependent inputs.
        if let Some(available) = shrink_available {
            let intrinsic = engine.intrinsic_sizes(node, font_px, root_font_px);
            let intrinsic_w = intrinsic.max_content.min(available.max(intrinsic.min_content));
            if (intrinsic_w - node.layout.content_rect.w).abs() > 0.5 {
                // Shrink the content, not the containing block used by percentage
                // limits, edges and descendant height resolution.
                let mut retry = layout_c;
                retry.forced_width = Some(intrinsic_w);
                engine.layout_box(node, &retry);
            }
        }
    }

    // Now resolve position offsets
    let rbox = resolve_box_vp(
        &node.style,
        font_px,
        containing_w,
        root_font_px,
        engine.viewport_w,
        engine.viewport_h,
        Some(containing_h),
    );
    let mut margin_left = if node.style.margin_left.is_auto() { 0.0 } else { rbox.margin_left };
    let mut margin_right = if node.style.margin_right.is_auto() { 0.0 } else { rbox.margin_right };
    let mut margin_top = if node.style.margin_top.is_auto() { 0.0 } else { rbox.margin_top };
    let mut margin_bottom = if node.style.margin_bottom.is_auto() { 0.0 } else { rbox.margin_bottom };
    if !left_auto && !right_auto && !node.style.width.is_auto() {
        let remaining = containing_w - res_l - res_r - node.layout.border_rect.w;
        match (node.style.margin_left.is_auto(), node.style.margin_right.is_auto()) {
            (true, true) if remaining >= 0.0 => {
                margin_left = remaining / 2.0;
                margin_right = remaining / 2.0;
            }
            (true, true) if node.style.direction == Direction::RTL => margin_left = remaining,
            (true, true) => margin_right = remaining,
            (true, false) => margin_left = remaining - margin_right,
            (false, true) => margin_right = remaining - margin_left,
            (false, false) => {},
        }
    }
    if !top_auto && !bot_auto && !node.style.height.is_auto() {
        let remaining = containing_h - res_t - res_b - node.layout.border_rect.h;
        match (node.style.margin_top.is_auto(), node.style.margin_bottom.is_auto()) {
            (true, true) => {
                margin_top = remaining / 2.0;
                margin_bottom = remaining / 2.0;
            }
            (true, false) => margin_top = remaining - margin_bottom,
            (false, true) => margin_bottom = remaining - margin_top,
            (false, false) => {},
        }
    }

    let x = if !left_auto
        && !right_auto
        && (node.style.margin_left.is_auto() || node.style.margin_right.is_auto())
        && !node.style.width.is_auto()
    {
        containing_x + res_l + margin_left
    } else if !left_auto {
        if !right_auto && !node.style.width.is_auto() && node.style.direction == Direction::RTL {
            (containing_x + containing_w) - res_r - node.layout.border_rect.w - rbox.margin_right
        } else {
            containing_x + res_l + rbox.margin_left
        }
    } else if !right_auto {
        (containing_x + containing_w) - res_r - node.layout.border_rect.w - rbox.margin_right
    } else if let Some(abs_sx) = static_x {
        abs_sx + rbox.margin_left
    } else if let Some(abs_sx) = node.layout.abs_static_x {
        if node.layout.abs_static_x_is_right_edge {
            abs_sx - node.layout.border_rect.w - margin_right
        } else {
            abs_sx + margin_left
        }
    } else {
        if node.style.direction == Direction::RTL {
            (containing_x + containing_w) - node.layout.border_rect.w - rbox.margin_right
        } else {
            containing_x + rbox.margin_left
        }
    };

    let y = if !top_auto
        && !bot_auto
        && (node.style.margin_top.is_auto() || node.style.margin_bottom.is_auto())
        && !node.style.height.is_auto()
    {
        containing_y + res_t + margin_top
    } else if !top_auto {
        containing_y + res_t + rbox.margin_top
    } else if !bot_auto {
        (containing_y + containing_h) - res_b - node.layout.border_rect.h - rbox.margin_bottom
    } else if let Some(abs_sy) = static_y {
        // Static position: absolute document-space y where the element would
        // appear in normal flow. Already accounts for parent offsets.
        abs_sy + rbox.margin_top
    } else if let Some(abs_sy) = node.layout.abs_static_y {
        // Static position recorded on the node itself (set during parent's
        // inline/block layout for deeply nested absolute elements).
        abs_sy + rbox.margin_top
    } else {
        // Fallback: containing block content start.
        containing_y + rbox.margin_top
    };

    // Shift all rects to final position
    let dx = x - node.layout.border_rect.x;
    let dy = y - node.layout.border_rect.y;
    shift_rects(node, dx, dy);

    // Apply constrained height when both top and bottom are set and height is auto.
    // Without this, inset:0 (top:0 bottom:0) leaves height at 0 because layout_box
    // has no content to fill the space.
    if let Some(ch) = constrained_h {
        if node.style.height.is_auto() && (node.layout.content_rect.h - ch).abs() > 0.5 {
            let diff = ch - node.layout.content_rect.h;
            node.layout.content_rect.h += diff;
            node.layout.padding_rect.h += diff;
            node.layout.border_rect.h += diff;
            node.layout.margin_rect.h += diff;
        }
    }
    // Used margins belong to the positioned inset equation, not normal-flow
    // auto-margin distribution performed while measuring this box.
    node.layout.resolved_margin_left = margin_left;
    node.layout.resolved_margin_right = margin_right;
    node.layout.resolved_margin_top = margin_top;
    node.layout.resolved_margin_bottom = margin_bottom;
    let border = node.layout.border_rect;
    node.layout.margin_rect = Rect::new(
        border.x - margin_left,
        border.y - margin_top,
        border.w + margin_left + margin_right,
        border.h + margin_top + margin_bottom,
    );
}

#[cfg(test)]
thread_local! {
    static POSITIONED_TWO_PASS: Cell<bool> = const { Cell::new(false) };
    // [prepared intrinsic queries, provisional layouts elided].
    static POSITIONED_PREPARATION_WORK: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
}

fn prepared_positioned_shrink_to_fit(
    engine: &LayoutEngine, node: &WebCore, original: &Constraints, insets: [f32; 2],
) -> Option<Constraints> {
    #[cfg(test)]
    if POSITIONED_TWO_PASS.with(|flag| flag.get()) { return None; }
    if original.forced_width.is_some() || original.forced_height.is_some()
        || !original.available_width.is_finite() || original.available_width < 0.0
        || !node.style.width.is_auto() || node.style.float != Float::None
        || !matches!(node.style.position, Position::Absolute | Position::Fixed)
        || !matches!(node.used_display(), Display::Block | Display::FlowRoot)
        || !(node.style.min_width.is_auto() || matches!(node.style.min_width, CssLength::Px(value) if value == 0.0))
        || !(node.style.max_width.is_none() || node.style.max_width.is_auto())
        || !engine.component_registry.map.is_empty()
        || !engine.component_registry.components.is_empty()
        || !block::shrink_to_fit_inputs_are_layout_independent(node, true, 0, true)
    { return None; }
    let font_px = node.style.font_size_px(original.parent_font_px, original.root_font_px);
    let rbox = engine.res_box_for_node(node, font_px, original.available_width, original.root_font_px);
    if [rbox.margin_left, rbox.margin_right, rbox.padding_left, rbox.padding_right,
        rbox.border_left, rbox.border_right].iter().any(|&edge| edge != 0.0)
    { return None; }
    // Cold boxes with zero horizontal edges and no width limits have provisional content
    // width is exactly the available width. The shared guard rules out intrinsic
    // inputs produced by that provisional geometry or anonymous normalization.
    let sizes = engine.intrinsic_sizes(node, original.parent_font_px, original.root_font_px);
    if !sizes.min_content.is_finite() || !sizes.max_content.is_finite()
        || sizes.min_content < 0.0 || sizes.max_content < 0.0
    { return None; }
    let available = positioned_shrink_available_width(&rbox, original.available_width, insets);
    let width = sizes.max_content.min(available.max(sizes.min_content));
    let retry = (width - original.available_width).abs() > 0.5;
    #[cfg(test)]
    POSITIONED_PREPARATION_WORK.with(|work| {
        let mut value = work.get(); value[0] += 1; value[1] += usize::from(retry); work.set(value);
    });
    // Preserve the containing block while supplying the measured content width.
    Some(if retry {
        let mut prepared = *original;
        prepared.forced_width = Some(width);
        prepared
    } else { *original })
}

fn positioned_shrink_available_width(
    rbox: &ResolvedBox, containing_w: f32, insets: [f32; 2],
) -> f32 {
    // CSS 2 section 10.3.7: solve the inset equation with the auto side zero.
    // This is a content-space budget, not a new percentage containing block.
    (containing_w - rbox.h_space() - insets[0] - insets[1]).max(0.0)
}

pub fn shift_rects(node: &mut WebCore, dx: f32, dy: f32) {
    if dx == 0.0 && dy == 0.0 { return; }
    // The root's own static position belongs to its parent's flow. Moving the
    // root (including its relative offset) only translates descendants' flow.
    shift_rects_with_fixed_containment(node, dx, dy, false, false);
}

fn shift_rects_with_fixed_containment(
    node: &mut WebCore,
    dx: f32,
    dy: f32,
    fixed_cb_moved: bool,
    translate_static_position: bool,
) {
    #[cfg(test)]
    SHIFT_RECT_VISITS.with(|visits| visits.set(visits.get() + 1));
    if matches!(node.used_display(), Display::None) {
        return;
    }
    let fixed_cb_moved = fixed_cb_moved || establishes_fixed_positioned_containing_block(node);
    if translate_static_position {
        if let Some(x) = &mut node.layout.abs_static_x {
            *x += dx;
        }
        if let Some(y) = &mut node.layout.abs_static_y {
            *y += dy;
        }
    }
    node.layout.content_rect.x += dx;
    node.layout.content_rect.y += dy;
    node.layout.padding_rect.x += dx;
    node.layout.padding_rect.y += dy;
    node.layout.border_rect.x += dx;
    node.layout.border_rect.y += dy;
    node.layout.margin_rect.x += dx;
    node.layout.margin_rect.y += dy;
    // Baselines are document-space Y; keep atomic-inline ascent box-local.
    node.layout.baseline += dy;
    for segment in &mut node.layout.collapsed_border_segments {
        segment.rect.x += dx;
        segment.rect.y += dy;
    }
    if node.layout.inline_flow_geometry().is_none() {
        for line in &mut node.layout.line_cache {
            line.x += dx;
            line.y += dy;
        }
    }
    for rect in &mut node.layout.box_fragments {
        rect.x += dx;
        rect.y += dy;
    }
    // `effective_children_mut`, not `children`: a shadow host's subtree lives in
    // `shadow_root.children`, which layout reaches through the accessor. Moving
    // a host by `children` alone left its shadow content where it was — a
    // parent that collapsed its first child's margin moved down and its shadow
    // child did not, landing 16px above the host it lives in.
    for child in node.effective_children_mut() {
        // Only viewport-fixed descendants stay stationary. Locally captured
        // fixed boxes move with their containing block, through relative wrappers.
        if child.style.position == Position::Fixed && !fixed_cb_moved {
            continue;
        }
        shift_rects_with_fixed_containment(child, dx, dy, fixed_cb_moved, true);
    }
}

#[cfg(test)]
thread_local! {
    static SHIFT_RECT_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod zero_translation_tests {
    use super::*;

    fn geometry(root: &WebCore) -> Vec<String> {
        let mut result = Vec::new();
        crate::types::Document::walk_all(root, &mut |node| {
            result.push(format!("{}:{:?}", node.node_id, node.layout));
        });
        result
    }

    #[test]
    fn zero_translation_skips_tree_walk_with_geometry_parity() {
        let mut doc = crate::parse_html(&format!(
            "<style>body{{margin:0}}section{{display:flex}}p{{margin:1px}}\
             .fixed{{position:fixed;top:3px;left:4px}}</style>\
             <section>{}<span class=fixed>Fixed</span></section>",
            "<p>Some measured text</p>".repeat(64)));
        let mut engine = LayoutEngine::new();
        engine.viewport_h = 240.0;
        engine.layout(&mut doc, 320.0);
        for (dx, dy) in [(0.0, 0.0), (-0.0, 0.0), (0.0, -0.0), (3.0, 0.0), (0.0, 4.0), (3.0, 4.0)] {
            let mut actual = doc.root.clone();
            let mut expected = actual.clone();
            SHIFT_RECT_VISITS.with(|visits| visits.set(0));
            shift_rects(&mut actual, dx, dy);
            let visited = SHIFT_RECT_VISITS.with(std::cell::Cell::get);
            shift_rects_with_fixed_containment(&mut expected, dx, dy, false, false);
            assert_eq!(geometry(&actual), geometry(&expected), "delta={dx},{dy}");
            if dx == 0.0 && dy == 0.0 {
                assert_eq!(visited, 0);
                assert!(SHIFT_RECT_VISITS.with(std::cell::Cell::get) > 64);
            } else {
                assert!(visited > 64);
            }
        }
    }
}

impl Default for LayoutEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod positioned_shrink_preparation_tests {
    use super::*;

    fn reference<R>(enabled: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { POSITIONED_TWO_PASS.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(POSITIONED_TWO_PASS.with(|flag| flag.replace(enabled)));
        run()
    }

    fn geometry(root: &WebCore) -> Vec<String> {
        let mut result = Vec::new();
        Document::walk_all(root, &mut |node| {
            let l = &node.layout;
            result.push(format!("{:?}", (&node.tag, &node.text,
                (l.content_rect, l.padding_rect, l.border_rect, l.margin_rect),
                (l.baseline.to_bits(), l.scroll_width.to_bits(), l.scroll_height.to_bits(),
                    l.collapsed_margin_top.to_bits(), l.collapsed_margin_bottom.to_bits()),
                (l.last_containing_width.to_bits(), l.last_containing_height.map(f32::to_bits),
                    l.abs_static_x.map(f32::to_bits), l.abs_static_y.map(f32::to_bits)),
                (&l.box_fragments, &l.inline_runs))));
            for line in &l.line_cache {
                result.push(format!("{:?}", ((line.text_start, line.text_length),
                    [line.x, line.y, line.width, line.height, line.ascent, line.descent,
                        line.extra_space_per_word, line.text_x_offset].map(f32::to_bits),
                    line.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                    line.visual_segments.iter().map(|segment| (segment.logical_start, segment.length,
                        segment.level, segment.x.to_bits(), segment.width.to_bits())).collect::<Vec<_>>(),
                    line.has_clamped_continuation)));
            }
        });
        result
    }

    fn fonts() -> cosmic_text::FontSystem {
        let mut fonts = inline_layout::cache_test_font_system(false);
        fonts.db_mut().set_serif_family("Rune Cache Fixture");
        fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
        fonts
    }

    fn source(position: &str, direction: &str, insets: &str, margins: &str) -> String {
        format!("<!doctype html><style>body{{margin:0}}#cb{{position:relative;width:80%;\
            transform:translateX(3.125px)}}#target{{position:{position};direction:{direction};\
            width:auto;height:auto;margin:0;padding:0;border:0;font:20px 'Rune Cache Fixture';{insets}}}\
            p{{margin:{margins}}}</style><section id=cb><div id=target><p>office ffi</p>\
            <p>a\u{301} \u{05d0}\u{05d1} abc</p><p>last line</p></div></section>")
    }

    #[test]
    fn positioned_shrink_preparation_elides_cold_layout_with_exact_carets_and_bidi() {
        for scale in [1.0, 2.0] {
            for position in ["absolute", "fixed"] {
                for direction in ["ltr", "rtl"] {
                    for insets in ["", "left:7.375px;top:9.125px", "right:3.625px;bottom:4.375px"] {
                        let html = source(position, direction, insets, "0");
                        let run = |baseline| reference(baseline, || {
                            let mut fonts = fonts();
                            let mut doc = crate::parse_html(&html);
                            let mut engine = LayoutEngine::new();
                            engine.font_system = Some(&mut fonts);
                            engine.scale = scale;
                            engine.viewport_h = 400.0;
                            POSITIONED_PREPARATION_WORK.with(|work| work.set([0; 2]));
                            engine.layout(&mut doc, 640.0);
                            let target = doc.get_node(doc.get_element_by_id("target").unwrap()).unwrap();
                            let mut caret_lines = 0;
                            Document::walk_all(target, &mut |node| {
                                for line in &node.layout.line_cache {
                                    assert_eq!(line.char_x.len(), line.text_length + 1);
                                    assert!(line.char_x.iter().all(|x| x.is_finite()));
                                    caret_lines += 1;
                                }
                            });
                            assert!(caret_lines >= 3);
                            (geometry(&doc.root), engine.layout_call_count(),
                                POSITIONED_PREPARATION_WORK.with(|work| work.get()))
                        });
                        let expected = run(true);
                        let actual = run(false);
                        assert_eq!(actual.0, expected.0, "{position}/{direction}/{insets}/DPR={scale}");
                        assert!(actual.2[1] > 0, "a provisional layout must be elided");
                        assert!(actual.1 < expected.1,
                            "cold subtree layout calls must decrease: {} vs {}", actual.1, expected.1);
                        assert_eq!(expected.2, [0; 2]);
                    }
                }
            }
        }
    }

    #[test]
    fn positioned_shrink_preparation_retains_margin_and_warm_baseline_history() {
        for scale in [1.0, 2.0] {
            for position in ["absolute", "fixed"] {
                for direction in ["ltr", "rtl"] {
                    for (insets, margins) in [("", "0"), ("", "1.125px 0"),
                        ("left:7.375px;top:9.125px", "0"),
                        ("left:7.375px;top:9.125px", "1.125px 0")] {
                        let run = |baseline| reference(baseline, || {
                            let mut fonts = fonts();
                            let mut doc = crate::parse_html(&source(position, direction, insets, margins));
                            let mut engine = LayoutEngine::new();
                            engine.font_system = Some(&mut fonts);
                            engine.scale = scale;
                            engine.viewport_h = 400.0;
                            let mut result = Vec::new();
                            for pass in 0..3 {
                                POSITIONED_PREPARATION_WORK.with(|work| work.set([0; 2]));
                                engine.layout(&mut doc, if pass == 2 { 360.0 } else { 640.0 });
                                let work = POSITIONED_PREPARATION_WORK.with(|work| work.get());
                                if pass > 0 || margins != "0" {
                                    assert_eq!(work, [0; 2], "historical translations require canonical replay");
                                }
                                result.push((geometry(&doc.root), engine.layout_call_count(), work));
                            }
                            result
                        });
                        let expected = run(true);
                        let actual = run(false);
                        for (pass, (a, e)) in actual.iter().zip(&expected).enumerate() {
                            assert_eq!(a.0, e.0, "{position}/{direction}/DPR={scale}/margin={margins}/pass={pass}");
                            if pass > 0 || margins != "0" { assert_eq!(a.1, e.1); }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn positioned_shrink_preparation_preserves_resize_text_style_and_font_mutation() {
        for scale in [1.0, 2.0] {
            for position in ["absolute", "fixed"] {
                for direction in ["ltr", "rtl"] {
                    let run = |baseline| reference(baseline, || {
                        let mut fonts = fonts();
                        let mut doc = crate::parse_html(&source(position, direction, "", "1.125px 0"));
                        let mut engine = LayoutEngine::new();
                        engine.font_system = Some(&mut fonts);
                        engine.scale = scale;
                        engine.viewport_h = 400.0;
                        let mut snapshots = Vec::new();
                        for (pass, width) in [640.0, 96.0, 360.0, 180.0, 640.0, 640.0].into_iter().enumerate() {
                            if pass == 2 {
                                let id = doc.get_element_by_id("target").unwrap();
                                doc.set_style_property(id, "font-size", "23px");
                            } else if pass == 3 {
                                let id = doc.get_element_by_id("target").unwrap();
                                doc.set_text_content(id, "changed office ffi \u{05d0}\u{05d1} text");
                            } else if pass == 4 {
                                fonts = inline_layout::cache_test_font_system(true);
                                fonts.db_mut().set_serif_family("Rune Cache Fixture");
                                fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
                                inline_layout::reset_font_family_caches();
                            }
                            engine.layout(&mut doc, width);
                            snapshots.push(geometry(&doc.root));
                        }
                        snapshots
                    });
                    assert_eq!(run(false), run(true), "{position}/{direction}/DPR={scale}");
                }
            }
        }
    }

    fn fixture() -> WebCore {
        let mut node = WebCore::new("div");
        let mut style = ComputedStyle::default();
        style.display = Display::Block;
        style.position = Position::Absolute;
        node.style = std::sync::Arc::new(style);
        node.text = "short words".into();
        node
    }

    #[test]
    fn positioned_shrink_preparation_preserves_threshold_and_signed_zero_edges() {
        let engine = LayoutEngine::new();
        let mut node = fixture();
        std::sync::Arc::make_mut(&mut node.style).margin_left = CssLength::Px(-0.0);
        let intrinsic = engine.intrinsic_sizes(&node, 16.0, 16.0);
        for delta in [-1.0, -0.5, -0.25, 0.0, 0.25, 0.5, 0.75] {
            let width = intrinsic.max_content + delta;
            let mut constraints = Constraints::new(width, 0.0, 0.0, 16.0, 16.0);
            constraints.available_height = Some(300.0);
            let prepared = prepared_positioned_shrink_to_fit(&engine, &node, &constraints, [0.0; 2]).unwrap();
            let candidate = intrinsic.max_content.min(width.max(intrinsic.min_content));
            let retry = (candidate - width).abs() > 0.5;
            assert_eq!(prepared.available_height, Some(300.0));
            assert_eq!(prepared.available_width, width);
            assert_eq!(prepared.forced_width, retry.then_some(candidate));
            let run = |baseline| reference(baseline, || {
                let mut actual = node.clone();
                layout_positioned_static(&engine, &mut actual, Rect::new(0.0, 0.0, width, 300.0),
                    16.0, 16.0, None, None);
                geometry(&actual)
            });
            assert_eq!(run(false), run(true), "delta={delta}");
        }
    }

    #[test]
    fn positioned_shrink_preparation_rejects_dependent_roots_and_subtrees() {
        let engine = LayoutEngine::new();
        let original = Constraints::new(600.0, 0.0, 0.0, 16.0, 16.0);
        assert!(prepared_positioned_shrink_to_fit(&engine, &fixture(), &original, [0.0; 2]).is_some());
        for mutation in 0..47 {
            let mut node = fixture();
            let mut constraints = original;
            let style = std::sync::Arc::make_mut(&mut node.style);
            match mutation {
                0 => constraints.forced_width = Some(100.0),
                1 => constraints.forced_height = Some(100.0),
                2 => constraints.available_width = f32::NAN,
                3 => constraints.available_width = -1.0,
                4 => style.width = CssLength::Px(100.0),
                5 => style.float = Float::Left,
                6 => style.position = Position::Relative,
                7 => style.display = Display::Flex,
                8 => style.min_width = CssLength::Px(10.0),
                9 => style.max_width = CssLength::Px(100.0),
                10 => style.margin_left = CssLength::Px(1.0),
                11 => style.margin_right = CssLength::Px(1.0),
                12 => style.padding_left = CssLength::Percent(1.0),
                13 => style.padding_right = CssLength::Px(1.0),
                14 => { style.border_left_width = CssLength::Px(1.0); style.border_left_style = BorderStyle::Solid; }
                15 => { style.border_right_width = CssLength::Px(1.0); style.border_right_style = BorderStyle::Solid; }
                16 => style.writing_mode = WritingMode::VerticalRL,
                17 => style.aspect_ratio = Some(2.0),
                18 => style.height = CssLength::Percent(50.0),
                19 => style.min_height = CssLength::Percent(50.0),
                20 => style.max_height = CssLength::Percent(50.0),
                21 => style.overflow_x = Overflow::Auto,
                22 => style.overflow_y = Overflow::Hidden,
                23 => style.contain_layout = true,
                24 => style.column_count = Some(2),
                25 => style.before_content = "generated".into(),
                26 => style.after_content = "generated".into(),
                27 => style.before_style = Some(Box::new(ComputedStyle::default())),
                28 => style.after_style = Some(Box::new(ComputedStyle::default())),
                29 => node.tag = "anonymous-block".into(),
                30 => style.contain_size = true,
                31 => style.contain_inline_size = true,
                32 => style.content_visibility = ContentVisibility::Hidden,
                33 => node.attach_shadow(ShadowMode::Open, "<span>shadow text</span>"),
                34 => style.column_width = CssLength::Px(100.0),
                35 => style.margin_top = CssLength::Px(1.125),
                36 => style.margin_bottom = CssLength::Px(1.125),
                37 => style.padding_top = CssLength::Px(1.125),
                38 => style.padding_bottom = CssLength::Px(1.125),
                39 => style.border_top_style = BorderStyle::Solid,
                40 => style.border_bottom_style = BorderStyle::Solid,
                41 => style.align_content = AlignContent::Center,
                42 => style.vertical_align = VerticalAlign::Super,
                43 => style.margin_trim = "block".into(),
                44 => style.min_height = CssLength::Px(100.0),
                45 => style.max_height = CssLength::Px(100.0),
                _ => node.layout.last_containing_width = 600.0,
            }
            assert!(prepared_positioned_shrink_to_fit(&engine, &node, &constraints, [0.0; 2]).is_none(),
                "root rejection {mutation}");
            if mutation >= 4 {
                let run = |baseline| reference(baseline, || {
                    let mut actual = node.clone();
                    layout_positioned_static(&engine, &mut actual, Rect::new(0.0, 0.0, 600.0, 300.0),
                        16.0, 16.0, None, None);
                    geometry(&actual)
                });
                assert_eq!(run(false), run(true), "root fallback geometry {mutation}");
            }
        }
        for mutation in 0..10 {
            let mut node = fixture();
            let mut child = fixture();
            child.text.clear();
            let style = std::sync::Arc::make_mut(&mut child.style);
            style.position = Position::Static;
            match mutation {
                0 => style.position = Position::Absolute,
                1 => style.float = Float::Right,
                2 => style.width = CssLength::Percent(50.0),
                3 => style.width = CssLength::MinContent,
                4 => style.min_width = CssLength::MaxContent,
                5 => style.max_width = CssLength::MaxContent,
                6 => child.tag = "img".into(),
                7 => {
                    let mut inline = fixture();
                    std::sync::Arc::make_mut(&mut inline.style).display = Display::Inline;
                    std::sync::Arc::make_mut(&mut inline.style).position = Position::Static;
                    node.children.push(inline);
                }
                8 => style.margin_top = CssLength::Px(1.125),
                _ => style.vertical_align = VerticalAlign::Super,
            }
            node.children.push(child);
            assert!(prepared_positioned_shrink_to_fit(&engine, &node, &original, [0.0; 2]).is_none(),
                "subtree rejection {mutation}");
            let run = |baseline| reference(baseline, || {
                let mut actual = node.clone();
                layout_positioned_static(&engine, &mut actual, Rect::new(0.0, 0.0, 600.0, 300.0),
                    16.0, 16.0, None, None);
                geometry(&actual)
            });
            assert_eq!(run(false), run(true), "subtree fallback geometry {mutation}");
        }
        let mut node = fixture();
        for _ in 0..64 {
            let mut parent = fixture();
            std::sync::Arc::make_mut(&mut node.style).position = Position::Static;
            parent.children.push(node);
            node = parent;
        }
        assert!(prepared_positioned_shrink_to_fit(&engine, &node, &original, [0.0; 2]).is_none());
        let mut node = fixture();
        let style = std::sync::Arc::make_mut(&mut node.style);
        style.position = Position::Static;
        style.margin_top = CssLength::Px(1.125);
        assert!(block::shrink_to_fit_inputs_are_layout_independent(&node, true, 0, false),
            "the float contract must remain unchanged");
        assert!(!block::shrink_to_fit_inputs_are_layout_independent(&node, true, 0, true));
    }

    #[test]
    fn positioned_shrink_preparation_retains_component_callback_sequence() {
        let run = |baseline| reference(baseline, || {
            let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let measured = calls.clone();
            let mut engine = LayoutEngine::new();
            engine.component_registry.register("position-probe", std::sync::Arc::new(move |_, width| {
                measured.lock().unwrap().push(width.to_bits());
                (80.0, 20.0)
            }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
            let mut node = fixture();
            node.text.clear();
            let mut child = fixture();
            child.tag = "position-probe".into();
            child.text.clear();
            std::sync::Arc::make_mut(&mut child.style).position = Position::Static;
            node.children.push(child);
            POSITIONED_PREPARATION_WORK.with(|work| work.set([0; 2]));
            layout_positioned_static(&engine, &mut node, Rect::new(0.0, 0.0, 600.0, 300.0),
                16.0, 16.0, None, None);
            let sequence = calls.lock().unwrap().clone();
            assert!(!sequence.is_empty());
            assert_eq!(POSITIONED_PREPARATION_WORK.with(|work| work.get()), [0; 2]);
            (geometry(&node), sequence, engine.layout_call_count())
        });
        assert_eq!(run(false), run(true));
    }
}

#[cfg(test)]
#[path = "../tests/test_positioned_replaced_sizing.rs"]
mod positioned_replaced_sizing_regressions;

#[cfg(test)]
mod positioned_image_sizing_tests {
    use super::*;

    #[test]
    fn positioned_image_auto_height_keeps_ratio_with_opposing_insets() {
        for position in ["absolute", "fixed"] {
            for insets in ["top:50%;bottom:50%", "top:0;bottom:0"] {
                for height in ["auto", "40px"] {
                    let mut doc = crate::html::parse_html(&format!(
                        "<style>body{{margin:0}}#container{{position:relative;width:96px;height:96px}}img{{position:{position};width:171px;height:{height};{insets}}}</style><div id=container><img id=target></div>"
                    ));
                    let id = doc.get_element_by_id("target").unwrap();
                    let image = doc.find_webcore_mut(id).unwrap();
                    image.image_width = 199;
                    image.image_height = 112;
                    let mut engine = LayoutEngine::new();
                    engine.viewport_h = 900.0;
                    engine.layout(&mut doc, 1280.0);
                    let rect = doc.find_webcore(id).unwrap().layout.content_rect;
                    let expected = if height == "auto" { 171.0_f32 * 112.0 / 199.0 } else { 40.0 };
                    assert!((rect.w - 171.0).abs() < 0.02, "{rect:?}");
                    assert!((rect.h - expected).abs() < 0.02,
                        "{position} {insets} height:{height}: {rect:?}");
                }
            }
        }
    }

    #[test]
    fn positioned_nonreplaced_auto_height_still_stretches() {
        let mut doc = crate::html::parse_html(
            "<style>body{margin:0}#container{position:relative;width:96px;height:96px}#target{position:absolute;top:10px;bottom:20px;width:50px}</style><div id=container><div id=target></div></div>"
        );
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 1280.0);
        let id = doc.get_element_by_id("target").unwrap();
        let rect = doc.find_webcore(id).unwrap().layout.content_rect;
        assert!((rect.h - 66.0).abs() < 0.02, "{rect:?}");
    }
}

#[cfg(test)]
mod svg_sizing_tests {
    #[test]
    fn svg_without_viewbox_keeps_independent_fallback_dimensions() {
        for (attributes, css, expected) in [
            ("", "", (300.0, 150.0)),
            ("width='40'", "", (40.0, 150.0)),
            ("height='24'", "", (300.0, 24.0)),
            ("", "width:24px", (24.0, 150.0)),
            ("", "height:24px", (300.0, 24.0)),
            ("", "width:24px;height:24px", (24.0, 24.0)),
            ("", "max-width:24px", (24.0, 150.0)),
            ("width='0'", "", (0.0, 150.0)),
            ("height='0'", "", (300.0, 0.0)),
        ] {
            let mut renderer = crate::Renderer::new();
            let document = renderer.load_html_vp(&format!(
                "<style>#target{{{css}}}</style><button><svg id=target {attributes}><rect width='100%' height='100%'/></svg></button>"
            ), 1200.0, 800.0);
            let node = document.get_box_by_id(document.get_element_by_id("target").unwrap()).unwrap();
            assert_size((node.layout.content_rect.w, node.layout.content_rect.h), expected, css);
        }
    }

    fn size(container: f32, attributes: &str, css: &str, viewbox: &str) -> (f32, f32) {
        let mut renderer = crate::Renderer::new();
        let html = format!(
            "<style>#container{{width:{container}px}}#target{{{css}}}</style><div id=container><svg id=target viewBox='{viewbox}' {attributes}><rect width='100%' height='100%'/></svg></div>"
        );
        let document = renderer.load_html_vp(&html, 1200.0, 800.0);
        let node = document
            .get_box_by_id(document.get_element_by_id("target").unwrap())
            .unwrap();
        (node.layout.content_rect.w, node.layout.content_rect.h)
    }

    fn assert_size(actual: (f32, f32), expected: (f32, f32), case: &str) {
        assert!(
            (actual.0 - expected.0).abs() < 0.02 && (actual.1 - expected.1).abs() < 0.02,
            "{case}: actual {actual:?}, expected {expected:?}"
        );
    }

    #[test]
    fn inline_ratio_only_svg_uses_containing_width() {
        assert_size(
            size(836.0, "", "", "0 0 220 20"),
            (836.0, 76.0),
            "Latest Articles",
        );
        assert_size(
            size(300.0, "", "", "0 0 175 35"),
            (300.0, 60.0),
            "Quick Hits",
        );
        assert_size(
            size(240.0, "", "", "10 20 220 20"),
            (240.0, 240.0 / 11.0),
            "viewBox origin is not a size",
        );
        assert_size(
            size(836.0, "preserveAspectRatio='none'", "", "0 0 220 20"),
            (836.0, 76.0),
            "preserveAspectRatio does not change sizing ratio",
        );
        assert_size(
            size(836.0, "", "display:block", "0 0 220 20"),
            (836.0, 76.0),
            "block SVG uses the shared ratio path",
        );
    }

    #[test]
    fn inline_svg_explicit_and_constrained_dimensions_preserve_ratio() {
        for (attributes, css, expected) in [
            ("width='264'", "", (264.0, 24.0)),
            ("height='40'", "", (440.0, 40.0)),
            ("width='264' height='48'", "", (264.0, 48.0)),
            (
                "width='264' height='48'",
                "width:auto;height:auto",
                (264.0, 48.0),
            ),
            ("", "width:330px", (330.0, 30.0)),
            ("", "height:30px", (330.0, 30.0)),
            ("", "width:330px;height:50px", (330.0, 50.0)),
            (
                "width='220' height='20'",
                "width:440px;height:auto",
                (440.0, 40.0),
            ),
            ("", "max-width:330px", (330.0, 30.0)),
            ("", "width:330px;max-width:220px", (220.0, 20.0)),
        ] {
            assert_size(
                size(836.0, attributes, css, "0 0 220 20"),
                expected,
                &format!("attributes={attributes} CSS={css}"),
            );
        }
        assert_size(
            size(300.0, "", "min-width:440px", "0 0 220 20"),
            (440.0, 40.0),
            "minimum width transfers to auto height",
        );
        assert_size(
            size(836.0, "", "max-width:330px;min-width:440px", "0 0 220 20"),
            (440.0, 40.0),
            "minimum width wins",
        );
    }
}

#[cfg(test)]
mod reference_box_sample_tests {
    use super::*;

    #[test]
    fn origin_resampling_preserves_other_subsystems_frame_requests() {
        let mut doc = crate::html::parse_html(r#"<!doctype html><style>
            div { width:100px; height:80px; animation:origin 1s linear -0.5s both paused; }
            @keyframes origin { to { transform-origin:right top; } }
        </style><div></div>"#);
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 800.0);
        assert!(!doc.needs_animation_frame);
        assert!(!doc.animation_overrides.is_empty());
        let anchors = scroll_anchor::ElementAnchors::capture(&doc);
        doc.needs_animation_frame = true;
        engine.complete_geometry(&mut doc, None, anchors);
        assert!(doc.needs_animation_frame);
        assert!(!doc.has_dirty_layout());
    }
}

#[cfg(test)]
mod nested_slot_geometry_lifecycle_tests {
    use super::*;

    fn source() -> &'static str {
        "<!doctype html><style>html{scrollbar-width:none}body{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}</style>\
         <div style='height:400px'></div><x-feed style='display:block'>\
         <template shadowrootmode=open><div><x-pool style='display:block'>\
         <template shadowrootmode=open><link rel=stylesheet href='https://example.test/pool.css'><slot style='display:contents'></slot></template>\
         <article><x-card style='display:block'><template shadowrootmode=open><div><slot style='display:contents'></slot></div></template>\
         <p id=caption style='margin:0'>Neutral nested slotted caption with wrapping words.</p>\
         <video style='display:inline-block;width:48px;height:24px'></video></x-card></article>\
         <article><p id=second style='margin:0'>Second projected caption.</p></article>\
         </x-pool></div></template></x-feed>"
    }

    fn geometry(node: &WebCore, out: &mut Vec<String>) {
        let l = &node.layout;
        out.push(format!("{:?}", (&node.tag, &node.text, node.attributes.get("id"),
            (l.content_rect, l.padding_rect, l.border_rect, l.margin_rect),
            (l.baseline, l.scroll_width, l.scroll_height), &l.box_fragments)));
        for line in &l.line_cache {
            out.push(format!("{:?}", (line.text_start, line.text_length,
                [line.x, line.y, line.width, line.height, line.ascent, line.descent,
                    line.extra_space_per_word, line.text_x_offset].map(f32::to_bits),
                &line.char_x, &line.visual_segments)));
        }
        for child in node.effective_children() { geometry(child, out); }
    }

    fn placed(node: &WebCore, captions: &mut usize, videos: &mut usize,
        ancestry: &mut Vec<String>, stage: &str) {
        let l = &node.layout;
        ancestry.push(format!("{}#{:?} display={:?} position={:?} rect={:?} dirty={}/{}/{} last={:?}/{:?} lines={} children={}/{} skipped={}",
            node.tag, node.attributes.get("id"), node.used_display(), node.style.position,
            l.content_rect, l.layout_dirty, node.has_dirty_layout_descendant, l.intrinsic_dirty,
            l.last_containing_width, l.last_containing_height, l.line_cache.len(),
            node.children.len(), node.effective_children().len(), node.skips_contents()));
        if node.attributes.get("id").is_some_and(|id| id == "caption" || id == "second") {
            assert!(node.layout.content_rect.y >= 400.0,
                "projected caption must remain below-fold: stage={stage}\n{}", ancestry.join("\n"));
            assert!(node.layout.content_rect.w > 0.0 && node.layout.content_rect.h > 0.0);
            assert!(!node.layout.line_cache.is_empty());
            *captions += 1;
        }
        if node.tag == "video" {
            assert!(node.layout.content_rect.y >= 400.0,
                "projected video must remain below-fold: stage={stage}\n{}", ancestry.join("\n"));
            assert_eq!([node.layout.content_rect.w, node.layout.content_rect.h], [48.0, 24.0]);
            *videos += 1;
        }
        for child in node.effective_children() { placed(child, captions, videos, ancestry, stage); }
        ancestry.pop();
    }

    fn capture(doc: &mut Document, renderer: &mut crate::Renderer, width: f32, scale: f32, stage: &str)
        -> (Vec<String>, Vec<u8>) {
        let (mut captions, mut videos) = (0, 0);
        placed(&doc.root, &mut captions, &mut videos, &mut Vec::new(), stage);
        assert_eq!((captions, videos), (2, 1), "test must inspect rendered projected copies");
        let mut state = Vec::new();
        geometry(&doc.root, &mut state);
        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (600.0 * scale) as u32).unwrap();
        renderer.invalidate_display_list();
        renderer.render(doc, &mut pixels, scale);
        let row_bytes = pixels.width() as usize * 4;
        assert!(pixels.data()[..row_bytes * (200.0 * scale) as usize]
            .chunks_exact(4).all(|p| p == [255, 255, 255, 255]),
            "slotted descendants must not leak into the top viewport");
        assert!(pixels.data().chunks_exact(4).any(|p| p != [255, 255, 255, 255]));
        (state, pixels.data().to_vec())
    }

    fn run(delivery: bool) {
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                let mut fonts = inline_layout::cache_test_font_system(false);
                fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
                fonts.db_mut().set_serif_family("Rune Cache Fixture");
                let mut renderer = crate::Renderer::from_font_system(fonts);
                renderer.use_tiles = tiled;
                let mut engine = LayoutEngine::new();
                engine.font_system = Some(&mut renderer.font_system);
                engine.viewport_h = 200.0;
                engine.scale = scale;
                let mut doc = crate::parse_html(source());
                let (sender, receiver) = std::sync::mpsc::channel::<crate::types::PendingStylesheetResult>();
                doc.pending_stylesheets = Some(receiver);
                engine.layout(&mut doc, 320.0);
                capture(&mut doc, &mut renderer, 320.0, scale, "initial layout, before first render");
                for (pass, width) in [320.0, 180.0, 480.0, 480.0].into_iter().enumerate() {
                    if delivery && pass == 1 {
                        // Deliver an empty linked sheet through the same owned
                        // shadow-sheet publication path; no network is started.
                        doc.loaded_linked_stylesheets.insert("https://example.test/pool.css".into(),
                            crate::css::Stylesheet::default());
                        doc.refresh_shadow_linked_stylesheets();
                        engine.layout(&mut doc, width);
                    } else {
                        engine.layout_no_cascade(&mut doc, width);
                    }
                    let actual = capture(&mut doc, &mut renderer, width, scale, &format!("retained pass {pass}"));
                    let mut cold = crate::parse_html(source());
                    if delivery && pass >= 1 {
                        cold.loaded_linked_stylesheets.insert("https://example.test/pool.css".into(),
                            crate::css::Stylesheet::default());
                        cold.refresh_shadow_linked_stylesheets();
                    }
                    let mut reference = LayoutEngine::new();
                    reference.font_system = Some(&mut renderer.font_system);
                    reference.viewport_h = 200.0;
                    reference.scale = scale;
                    reference.layout(&mut cold, width);
                    let expected = capture(&mut cold, &mut renderer, width, scale, &format!("cold pass {pass}"));
                    let context = format!("delivery={delivery} pass={pass} width={width} DPR={scale} tiled={tiled}");
                    assert_eq!(actual.0.len(), expected.0.len(), "{context}");
                    for (index, (a, b)) in actual.0.iter().zip(&expected.0).enumerate() {
                        assert_eq!(a, b, "geometry entry {index}: {context}");
                    }
                    assert!(actual.1 == expected.1, "first pixel difference {:?}: {context}",
                        actual.1.chunks_exact(4).zip(expected.1.chunks_exact(4))
                            .enumerate().find(|(_, (a, b))| a != b));
                }
                drop(sender);
            }
        }
    }

    #[test]
    fn nested_slot_geometry_repeated_publication_and_resize_matches_cold() {
        run(false);
    }

    #[test]
    fn nested_slot_geometry_linked_sheet_publication_matches_cold() {
        run(true);
    }
}

#[cfg(test)]
mod fox_menu_inline_intrinsic_tests {
    use super::*;
    use std::sync::Arc;

    fn fixture(float: &str) -> String {
        format!(r#"<style>
            body {{ margin:0; font:14px/50px monospace }}
            header {{ display:flex; align-items:center; height:100px }}
            ul {{ margin:0; padding:0; list-style:none }}
            #menu {{ display:flex; width:2000px }}
            #menu>li {{ float:{float}; position:relative }}
            a {{ padding:8px 9px; line-height:18px }}
            a::after {{ content:'v'; margin-left:4px; font-size:10px }}
            .dropdown {{ display:none; position:absolute }}
            </style><header><ul id=menu><li><a>U.S.</a><ul class=dropdown><li>hidden</li></ul></li><li><a>Politics</a></li><li><a>OutKick Sports</a></li><li><a>Entertainment</a></li></ul></header>"#)
    }

    fn menu(doc: &Document) -> &WebCore {
        doc.find_webcore(doc.get_element_by_id("menu").unwrap()).unwrap()
    }

    #[test]
    fn fox_menu_inline_intrinsic_floated_flex_items_match_normal_items_and_stay_single_line() {
        let mut actual = crate::parse_html(&fixture("left"));
        let mut reference = crate::parse_html(&fixture("none"));
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        engine.layout(&mut actual, 2200.0);
        reference_engine.layout(&mut reference, 2200.0);
        let fitted_width = menu(&reference).children.iter()
            .map(|item| item.layout.border_rect.w).sum::<f32>() + 1.0;
        for width in [2000.0, fitted_width, fitted_width + 40.0, fitted_width] {
            for doc in [&mut actual, &mut reference] {
                let id = doc.get_element_by_id("menu").unwrap();
                Arc::make_mut(&mut doc.find_webcore_mut(id).unwrap().style).width = CssLength::Px(width);
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
            }
            engine.layout_no_cascade(&mut actual, 2200.0);
            reference_engine.layout_no_cascade(&mut reference, 2200.0);
            for (index, (item, expected)) in menu(&actual).children.iter()
                .zip(&menu(&reference).children).enumerate()
            {
                assert_eq!(item.layout.border_rect, expected.layout.border_rect,
                    "item {index}, menu width {width}: float must not change flex sizing");
                assert_eq!(item.layout.content_rect.h, 50.0, "item {index}, width {width}");
                assert_eq!(item.layout.border_rect.y, 25.0, "centered single-line menu");
                assert_eq!(item.layout.line_cache.len(), 1, "item {index}, width {width}");
            }
        }
    }

    #[test]
    fn fox_menu_inline_intrinsic_content_root_excludes_own_edges_keeps_nested_edges() {
        let mut doc = crate::parse_html(r#"<style>
            body { font:14px/50px monospace }
            #item { float:left }
            #link { padding:8px 9px; border:2px solid; margin:0 3px; line-height:18px }
            #link span { padding:0 5px }
            </style><div id=item><a id=link><span>Sports</span></a></div>"#);
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 800.0);
        let node = |id| doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap();
        let link = node("link");
        let item = node("item");
        let text = &link.children[0].children[0];
        let text_width = engine.max_content_width_of_content(text, 14.0, 16.0);
        for minimum in [false, true] {
            let measure = |node| if minimum {
                engine.min_content_width_of_content(node, 14.0, 16.0)
            } else { engine.max_content_width_of_content(node, 14.0, 16.0) };
            // Nested span edges are content; link's own 28px outer edges are not.
            assert!((measure(link) - (text_width + 10.0)).abs() < 0.01,
                "minimum={minimum}: link content width {}", measure(link));
            assert!((measure(item) - (text_width + 10.0 + 28.0)).abs() < 0.01,
                "minimum={minimum}: enclosing float width {}", measure(item));
        }
    }
}

#[cfg(test)]
mod replaced_auto_ratio_intrinsic_metadata_tests {
    use super::*;

    fn assert_intrinsics(engine: &LayoutEngine, doc: &Document, expected: f32, context: &str) {
        let image = doc.find_webcore(doc.get_element_by_id("image").unwrap()).unwrap();
        let mark = doc.find_webcore(doc.get_element_by_id("mark").unwrap()).unwrap();
        for (name, node) in [("image", image), ("enclosing flex", mark)] {
            for (bound, actual) in [
                ("minimum", engine.min_content_width(node, 16.0, 16.0)),
                ("maximum", engine.max_content_width(node, 16.0, 16.0)),
            ] {
                assert!((actual - expected).abs() < 0.01,
                    "{context}: {name} {bound} width {actual} != {expected}");
            }
        }
        // Fit-content opens a scoped paired query; it must choose the same
        // ratio as the standalone minimum and maximum walks above.
        for kind in [CssLength::MinContent, CssLength::MaxContent, CssLength::FitContent] {
            let actual = engine.intrinsic_width(&kind, mark, 320.0, 16.0, 16.0, 320.0);
            assert!((actual - expected).abs() < 0.01,
                "{context}: enclosing {kind:?} width {actual} != {expected}");
        }
    }

    #[test]
    fn metadata_replaces_auto_fallback_but_preserves_explicit_intrinsic_ratio() {
        for (css, fallback_width, decoded_width, auto) in [
            ("", 32.0 * 50.0 / 240.0, 153.6, true),
            ("aspect-ratio:auto 2/1", 64.0, 153.6, true),
            ("aspect-ratio:2/1", 64.0, 64.0, false),
        ] {
            for dimensions_only in [true, false] {
                let mut doc = crate::html::parse_html(&format!(
                    "<!doctype html><style>body{{margin:0}}\
                     #mark{{display:flex;width:fit-content;height:32px;overflow:hidden}}\
                     picture{{display:flex;width:auto;height:32px}}\
                     img{{display:block;width:auto;height:32px;{css}}}</style>\
                     <body><a id=mark><picture><img id=image src='memory:intrinsic-ratio' alt=Mark width=50 height=240></picture></a>"
                ));
                let mut engine = LayoutEngine::new();
                engine.viewport_h = 160.0;
                engine.layout(&mut doc, 320.0);
                let id = doc.get_element_by_id("image").unwrap();
                let image = doc.find_webcore(id).unwrap();
                assert_eq!((image.image_width, image.image_height), (0, 0));
                assert_eq!(image.style.aspect_ratio_auto, auto);
                let context = format!("CSS={css:?} dimensions_only={dimensions_only}");
                assert_intrinsics(&engine, &doc, fallback_width, &format!("before {context}"));

                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                doc.pending_images = Some(rx);
                let result = if dimensions_only {
                    crate::types::PendingImageResult::Dimensions {
                        node_id: id, path: Vec::new(),
                        target: crate::types::PendingImageTarget::Element,
                        url: "memory:intrinsic-ratio".into(), width: 240, height: 50,
                    }
                } else {
                    crate::types::PendingImageResult::Loaded {
                        node_id: id, path: Vec::new(),
                        target: crate::types::PendingImageTarget::Element,
                        url: "memory:intrinsic-ratio".into(),
                        decoded: crate::html::DecodedImage::Raster(
                            std::sync::Arc::new(vec![255, 0, 0, 255].repeat(240 * 50)), 240, 50),
                    }
                };
                tx.send(result).unwrap();
                drop(tx);
                let arrival = doc.poll_pending_images_detailed();
                assert!(arrival.loaded_any && arrival.needs_relayout, "{context}");
                let image = doc.find_webcore(id).unwrap();
                assert_eq!((image.image_width, image.image_height), (240, 50));
                assert_eq!(image.style.aspect_ratio_auto, auto,
                    "metadata must not rewrite the authored fallback mode: {context}");
                assert!(doc.find_webcore(doc.get_element_by_id("mark").unwrap()).unwrap().layout.intrinsic_dirty);
                assert_intrinsics(&engine, &doc, decoded_width, &format!("after {context}"));
                let cold = LayoutEngine::new();
                assert_intrinsics(&cold, &doc, decoded_width, &format!("cold {context}"));
            }
        }
    }
}
