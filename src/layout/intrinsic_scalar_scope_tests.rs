use super::*;
use intrinsic_measurement::{IntrinsicKey, IntrinsicKind};
use std::hint::black_box;
use std::time::{Duration, Instant};

thread_local! {
    static ORIGINAL: Cell<bool> = const { Cell::new(false) };
    static ENTRIES: Cell<Option<usize>> = const { Cell::new(None) };
}

pub(super) fn original_enabled() -> bool { ORIGINAL.with(Cell::get) }
pub(super) fn counting_enabled() -> bool { ENTRIES.with(|entries| entries.get().is_some()) }

// Counts only scopes created by scalar wrappers, not general layout scopes.
pub(super) fn record_scope_entry() {
    ENTRIES.with(|entries| {
        if let Some(count) = entries.get() { entries.set(Some(count + 1)); }
    });
}

struct Mode(bool, Option<usize>);
impl Mode {
    fn enter(original: bool, count: bool) -> Self {
        Self(ORIGINAL.with(|value| value.replace(original)),
            ENTRIES.with(|value| value.replace(count.then_some(0))))
    }
}
impl Drop for Mode {
    fn drop(&mut self) {
        ORIGINAL.with(|value| value.set(self.0));
        ENTRIES.with(|value| value.set(self.1));
    }
}

// Frozen pre-elision scalar wrapper. The caller's request observer still runs
// exactly once; recursive requests use the same selected reference path.
#[inline]
pub(super) fn original_scalar<const COUNT: bool>(
    engine: &LayoutEngine, node: &WebCore, parent_font: f32, root_font: f32,
    honor_width: bool, width: Option<f32>, height: IntrinsicHeightBasis, kind: IntrinsicKind,
) -> f32 {
    if COUNT { record_scope_entry(); }
    let _style = engine.enter_font_length_style(&node.style);
    engine.check_geometry_cancellation();
    let evaluate = || match kind {
        IntrinsicKind::Minimum => engine.min_content_width_uncached(
            node, parent_font, root_font, honor_width, width, height),
        IntrinsicKind::Maximum => engine.max_content_width_uncached(
            node, parent_font, root_font, honor_width, width, height),
        IntrinsicKind::ContentHeight => unreachable!(),
    };
    if !engine.intrinsic_measurement_memo.is_active() { return evaluate(); }
    let key = IntrinsicKey::new(engine, node, parent_font, root_font, honor_width, width, height);
    if let Some(value) = engine.intrinsic_measurement_memo.get_scalar(key, kind) { return value; }
    let value = evaluate();
    engine.intrinsic_measurement_memo.insert_scalar(key, kind, value);
    value
}

fn query(engine: &LayoutEngine, node: &WebCore, parent: f32, root: f32,
    width: Option<f32>, height: IntrinsicHeightBasis) -> [u32; 2] {
    [engine.min_content_width_inner(node, parent, root, true, width, height).to_bits(),
        engine.max_content_width_inner(node, parent, root, true, width, height).to_bits()]
}

#[test]
fn intrinsic_scalar_scope_does_not_reuse_a_depth_truncated_width() {
    let doc = crate::html::parse_html(
        "<div id=target><div><div><div style='width:64px'></div></div></div></div>",
    );
    let node = doc.get_node(doc.get_element_by_id("target").unwrap()).unwrap();
    let fresh = LayoutEngine::new();
    let measure = |engine: &LayoutEngine| {
        query(engine, node, 16.0, 16.0, None, IntrinsicHeightBasis::default())
    };
    let complete = measure(&fresh);
    assert_eq!(complete, [64.0f32.to_bits(); 2]);

    let engine = LayoutEngine::new();
    let _memo = engine.intrinsic_measurement_memo.begin(&engine, node);
    let before = engine.intrinsic_truncations.get();
    let truncated = stack_guard::with_test_depth_limit(2, || measure(&engine));
    assert_ne!(engine.intrinsic_truncations.get(), before);
    assert_ne!(truncated, complete);
    assert_eq!(measure(&engine), complete);
}

#[test]
fn intrinsic_scalar_scope_exact_hit_miss_and_inactive_counts() {
    for original in [true, false] {
        let engine = LayoutEngine::new();
        let mut node = WebCore::new("div");
        // A block: `width` does not apply to the default inline display
        // (CSS 2.1 §10.2), which a bare `WebCore::new` node has.
        std::sync::Arc::make_mut(&mut node.style).box_.display = Display::Block;
        std::sync::Arc::make_mut(&mut node.style).box_.width = CssLength::Px(64.0);
        let outer = std::sync::Arc::new(ComputedStyle::default());
        let _outer = engine.enter_font_length_style(&outer);
        {
            let _mode = Mode::enter(original, true);
            for _ in 0..2 {
                assert_eq!(query(&engine, &node, 16.0, 16.0, None, IntrinsicHeightBasis::default()),
                    [64.0f32.to_bits(); 2]);
            }
            assert_eq!(ENTRIES.with(Cell::get), Some(4), "no memo retains full scopes");
        }
        {
            let _mode = Mode::enter(original, true);
            let _memo = engine.intrinsic_measurement_memo.begin(&engine, &node);
            for _ in 0..2 {
                assert_eq!(query(&engine, &node, 16.0, 16.0, None, IntrinsicHeightBasis::default()),
                    [64.0f32.to_bits(); 2]);
                assert!(std::sync::Arc::ptr_eq(engine.length_style.borrow().as_ref().unwrap(), &outer));
            }
            assert_eq!(ENTRIES.with(Cell::get), Some(if original { 4 } else { 2 }),
                "one scope per evaluation; only memo hits elide it");
        }
        assert!(std::sync::Arc::ptr_eq(engine.length_style.borrow().as_ref().unwrap(), &outer));
    }
}

#[test]
fn intrinsic_scalar_scope_seeded_hits_preserve_all_layout_families_and_keys() {
    for display in [Display::Block, Display::Flex, Display::Grid, Display::Table] {
        for original in [true, false] {
            let engine = LayoutEngine::new();
            let mut node = WebCore::new("div");
            std::sync::Arc::make_mut(&mut node.style).box_.display = display;
            let _mode = Mode::enter(original, true);
            let _memo = engine.intrinsic_measurement_memo.begin(&engine, &node);
            // Distinct font, width, height and query-container inputs must still
            // select their exact entries; scope elision must not weaken keys.
            for (index, (parent, root, width, containing, forced, query_width)) in [
                (16.0, 16.0, None, None, None, 200.0),
                (19.0, 16.0, None, None, None, 200.0),
                (16.0, 21.0, None, None, None, 200.0),
                (16.0, 16.0, Some(240.0), None, None, 200.0),
                (16.0, 16.0, None, Some(120.0), None, 200.0),
                (16.0, 16.0, None, None, Some(80.0), 200.0),
                (16.0, 16.0, None, None, None, 400.0),
            ].into_iter().enumerate() {
                engine.query_container_sizes.set(QueryContainerSizes {
                    width: Some(query_width), inline: Some(query_width), ..Default::default()
                });
                let height = IntrinsicHeightBasis { containing, forced_content: forced };
                let key = IntrinsicKey::new(&engine, &node, parent, root, true, width, height);
                let values = [index as f32 + 1.0, index as f32 + 101.0];
                for (kind, value) in [IntrinsicKind::Minimum, IntrinsicKind::Maximum].into_iter().zip(values) {
                    assert!(engine.intrinsic_measurement_memo.get_scalar(key, kind).is_none());
                    engine.intrinsic_measurement_memo.insert_scalar(key, kind, value);
                }
                assert_eq!(query(&engine, &node, parent, root, width, height), values.map(f32::to_bits));
                assert!(engine.length_style.borrow().is_none());
            }
            assert_eq!(ENTRIES.with(Cell::get), Some(if original { 14 } else { 0 }));
        }
    }
}

fn source(display: &str) -> String {
    let tag = if display == "table" { "table" } else { "div" };
    let children = if display == "table" {
        "<caption>caption words</caption><tr><td class=leaf>one two three</td><td>long words here</td></tr>"
    } else { "<div class=leaf>one two three</div><div>long words here</div>" };
    format!("<style>body{{margin:0}}#target{{display:{display};width:auto;gap:3px;\
        grid-template-columns:auto minmax(min-content,1fr);height:90px;min-height:30px;\
        padding:1ch;border:1px solid}}.leaf{{min-width:2ch;width:calc(3em + 10cqw);\
        padding:0.5ch;max-width:20rem}}td{{padding:2px}}</style><{tag} id=target>{children}</{tag}>")
}

fn same<T: PartialEq + std::fmt::Debug>(actual: &T, expected: &T, context: &str, field: &str) {
    if actual == expected { return; }
    // Find the first difference, but never dump an entire tree/style/vector.
    let a: Vec<_> = format!("{actual:?}").chars().collect();
    let b: Vec<_> = format!("{expected:?}").chars().collect();
    let index = a.iter().zip(&b).position(|(a, b)| a != b).unwrap_or(a.len().min(b.len()));
    let window = |value: &[char]| value[index.saturating_sub(48).min(value.len())
        ..(index + 96).min(value.len())].iter().collect::<String>();
    panic!("{context} field={field} first difference at char {index}: actual {:?}, original {:?}",
        window(&a), window(&b));
}

fn compare_tree(actual: &WebCore, expected: &WebCore, context: &str) {
    same(&actual.tag, &expected.tag, context, "tag");
    same(&actual.text, &expected.text, context, "text");
    same(&actual.style, &expected.style, context, "computed style");
    let a = &actual.layout;
    let b = &expected.layout;
    macro_rules! fields {
        ($($field:ident),* $(,)?) => { $(same(&a.$field, &b.$field, context, stringify!($field));)* };
    }
    macro_rules! floats {
        ($($field:ident),* $(,)?) => { $(same(&a.$field.to_bits(), &b.$field.to_bits(), context, stringify!($field));)* };
    }
    fields!(content_rect, padding_rect, border_rect, margin_rect, box_fragments,
        control_length_context, multicol, is_document_element, replaced_flags, image_in_standards_mode, fixed_captured,
        abs_static_x_is_right_edge, layout_dirty, intrinsic_dirty, paint_dirty,
        disclosure_content_skipped, last_independent_formatting_context, last_table_cell_measurement,
        last_width_was_auto, last_height_was_auto, escaping_float_count);
    floats!(baseline, collapsed_margin_top, collapsed_margin_bottom, scroll_height, scroll_width,
        scroll_top, scroll_left, last_containing_width, resolved_margin_top, resolved_margin_right,
        resolved_margin_bottom, resolved_margin_left, resolved_border_top, resolved_border_right,
        resolved_border_bottom, resolved_border_left, resolved_pad_top, resolved_pad_right,
        resolved_pad_bottom, resolved_pad_left, resolved_content_width, resolved_overflow_clip_margin);
    same(&a.collapsed_margin_top_group(), &b.collapsed_margin_top_group(), context, "top margin group");
    same(&a.collapsed_margin_bottom_group(), &b.collapsed_margin_bottom_group(), context, "bottom margin group");
    for (field, x, y) in [
        ("abs_static_x", a.abs_static_x, b.abs_static_x), ("abs_static_y", a.abs_static_y, b.abs_static_y),
        ("last_containing_height", a.last_containing_height, b.last_containing_height),
        ("last_forced_width", a.last_forced_width, b.last_forced_width),
        ("last_forced_height", a.last_forced_height, b.last_forced_height),
    ] { same(&x.map(f32::to_bits), &y.map(f32::to_bits), context, field); }
    same(&a.last_uncontained_content_size.as_deref().map(|v| [v.0.to_bits(), v.1.to_bits()]),
        &b.last_uncontained_content_size.as_deref().map(|v| [v.0.to_bits(), v.1.to_bits()]), context, "uncontained size");
    same(&a.cached_intrinsic_w.get().to_bits(), &b.cached_intrinsic_w.get().to_bits(), context, "cached intrinsic width");
    same(&a.inline_flow_geometry().map(|v| (v.writing_mode, v.logical_content)),
        &b.inline_flow_geometry().map(|v| (v.writing_mode, v.logical_content)), context, "inline flow geometry");
    same(&a.collapsed_border_segments.len(), &b.collapsed_border_segments.len(), context, "collapsed borders length");
    for (index, (x, y)) in a.collapsed_border_segments.iter().zip(&b.collapsed_border_segments).enumerate() {
        same(&(x.rect, x.width.to_bits(), x.color, x.style, x.axis),
            &(y.rect, y.width.to_bits(), y.color, y.style, y.axis), context, &format!("collapsed border {index}"));
    }
    same(&a.line_cache.len(), &b.line_cache.len(), context, "line count");
    for (index, (x, y)) in a.line_cache.iter().zip(&b.line_cache).enumerate() {
        let context = format!("{context}/line[{index}]");
        same(&(x.text_start, x.text_length, x.has_clamped_continuation),
            &(y.text_start, y.text_length, y.has_clamped_continuation), &context, "text range/clamp");
        same(&[x.x, x.y, x.width, x.height, x.ascent, x.descent, x.extra_space_per_word, x.text_x_offset].map(f32::to_bits),
            &[y.x, y.y, y.width, y.height, y.ascent, y.descent, y.extra_space_per_word, y.text_x_offset].map(f32::to_bits),
            &context, "geometry/metrics");
        same(&x.strut.map(|v| [v.ascent.to_bits(), v.height.to_bits()]),
            &y.strut.map(|v| [v.ascent.to_bits(), v.height.to_bits()]), &context, "strut metrics");
        same(&x.char_x.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            &y.char_x.iter().map(|v| v.to_bits()).collect::<Vec<_>>(), &context, "caret positions");
        let segments = |line: &LayoutLine| line.visual_segments.iter().map(|v|
            (v.logical_start, v.length, v.level, v.x.to_bits(), v.width.to_bits())).collect::<Vec<_>>();
        same(&segments(x), &segments(y), &context, "bidi segments");
    }
    same(&a.inline_runs.len(), &b.inline_runs.len(), context, "inline run count");
    for (index, (x, y)) in a.inline_runs.iter().zip(&b.inline_runs).enumerate() {
        let context = format!("{context}/run[{index}]");
        same(&(x.text_offset, x.length, &x.path), &(y.text_offset, y.length, &y.path), &context, "text range/path");
        same(&x.style, &y.style, &context, "style");
        let metrics = |run: &InlineRun| run.metrics.map(|v|
            [v.font_size, v.ascent, v.line_height, v.letter_spacing, v.word_spacing].map(f32::to_bits));
        same(&metrics(x), &metrics(y), &context, "used font metrics");
    }
    // inline_input_key and line.char_x_key authenticate cache inputs, including
    // owner/font-scope identity. Compare their resulting geometry, not tokens.
    same(&actual.effective_children().len(), &expected.effective_children().len(), context, "child count");
    for (index, (x, y)) in actual.effective_children().iter().zip(expected.effective_children()).enumerate() {
        compare_tree(x, y, &format!("{context}/child[{index}]"));
    }
}

fn mutation_run(original: bool, display: &str) -> (Vec<WebCore>, Vec<[u32; 2]>, usize) {
    let _mode = Mode::enter(original, true);
    let mut fonts = inline_layout::cache_test_font_system(false);
    let mut engine = LayoutEngine::new();
    engine.font_system = Some(&mut fonts);
    let mut doc = crate::parse_html(&source(display));
    let mut snapshots = Vec::new();
    let mut values = Vec::new();
    for (width, text, scale) in [(480.0, "one two three", 1.0),
        (240.0, "changed longer wrapping text", 2.0), (640.0, "one two three", 1.0)] {
        let leaf = crate::dom::query_selector(&doc.root, ".leaf").map(|node| node.node_id);
        if let Some(id) = leaf { doc.set_text_content(id, text); }
        engine.scale = scale;
        engine.layout(&mut doc, width);
        snapshots.push(doc.root.clone());
        let target = crate::dom::query_selector(&doc.root, "#target").unwrap();
        let _memo = engine.intrinsic_measurement_memo.begin(&engine, target);
        let before_query = engine.query_container_sizes.get();
        for container in [200.0, 400.0, 200.0] {
            engine.query_container_sizes.set(QueryContainerSizes {
                width: Some(container), height: Some(150.0), inline: Some(container),
                block: Some(150.0), fallback_vertical: false,
            });
            for (parent, root, basis) in [(16.0, 16.0, None), (20.0, 18.0, Some(width))] {
                let first = query(&engine, target, parent, root, basis, IntrinsicHeightBasis::default());
                assert_eq!(query(&engine, target, parent, root, basis, IntrinsicHeightBasis::default()), first);
                values.push(first);
            }
        }
        engine.query_container_sizes.set(before_query);
    }
    (snapshots, values, ENTRIES.with(Cell::get).unwrap())
}

#[test]
fn intrinsic_scalar_scope_geometry_mutation_query_and_font_relative_parity() {
    for display in ["block", "flex", "grid", "table"] {
        let expected = mutation_run(true, display);
        let actual = mutation_run(false, display);
        same(&actual.0.len(), &expected.0.len(), display, "snapshot count");
        for (pass, (a, b)) in actual.0.iter().zip(&expected.0).enumerate() {
            compare_tree(a, b, &format!("{display}/pass[{pass}]"));
        }
        same(&actual.1, &expected.1, display, "exact scalar bits");
        assert!(actual.2 < expected.2, "{display}: actual memo-hit scope elision");
    }
}

#[test]
fn intrinsic_scalar_scope_real_font_and_container_lengths_survive_hits_and_mutation() {
    let run = |original| {
        let _mode = Mode::enter(original, true);
        let mut fonts = inline_layout::cache_test_font_system(false);
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        let mut node = WebCore::new("div");
        let mut results = Vec::new();
        for length in [CssLength::FontRelative(3.0, FontRelativeUnit::Ch),
            CssLength::FontRelative(5.0, FontRelativeUnit::Ch), CssLength::Cqw(10.0)] {
            // Mutate only after the preceding immutable memo has ended.
            let style = std::sync::Arc::make_mut(&mut node.style);
            style.box_.display = Display::Block;
            style.font.font_family = "Rune Cache Fixture".into();
            style.box_.width = length;
            let _memo = engine.intrinsic_measurement_memo.begin(&engine, &node);
            for container in [200.0, 400.0, 200.0] {
                engine.query_container_sizes.set(QueryContainerSizes {
                    width: Some(container), ..Default::default()
                });
                let font = node.style.font_size_px(16.0, 16.0);
                let expected = engine.res_len_for_style(&node.style, &node.style.box_.width, font, 0.0, 16.0);
                assert!(expected > 0.0);
                for _ in 0..2 {
                    assert_eq!(query(&engine, &node, 16.0, 16.0, None, IntrinsicHeightBasis::default()),
                        [expected.to_bits(); 2]);
                    assert!(engine.length_style.borrow().is_none());
                }
                results.push(expected.to_bits());
            }
        }
        assert_ne!(results[0], results[3], "changed ch coefficient must actually alter width");
        assert_eq!(&results[6..], &[20.0f32.to_bits(), 40.0f32.to_bits(), 20.0f32.to_bits()]);
        results
    };
    assert_eq!(run(false), run(true));
}

#[test]
fn intrinsic_scalar_scope_nested_component_misses_preserve_callback_order_and_restore() {
    let run = |original| {
        let _mode = Mode::enter(original, true);
        let mut engine = LayoutEngine::new();
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = calls.clone();
        engine.component_registry.register("widget", std::sync::Arc::new(move |_, width| {
            let mut calls = recorded.lock().unwrap();
            calls.push(width.to_bits());
            (calls.len() as f32 * 10.0, 20.0)
        }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
        let mut root = WebCore::new("div");
        root.children.push(WebCore::new("widget"));
        std::sync::Arc::make_mut(&mut root.style).box_.display = Display::Block;
        std::sync::Arc::make_mut(&mut root.children[0].style).box_.display = Display::Block;
        let mut result = Vec::new();
        let _memo = engine.intrinsic_measurement_memo.begin(&engine, &root);
        for _ in 0..2 {
            result.push(query(&engine, &root, 16.0, 16.0, None, IntrinsicHeightBasis::default()));
            assert!(engine.length_style.borrow().is_none());
        }
        let recorded = calls.lock().unwrap().clone();
        (result, recorded, ENTRIES.with(Cell::get).unwrap())
    };
    let expected = run(true);
    let actual = run(false);
    assert_eq!(actual, expected, "callback-bearing subtrees remain excluded and fully scoped");
    assert_eq!(actual.1.len(), 4, "nested callbacks must actually execute twice per kind");
    assert!(actual.2 >= 8, "both parent and child misses enter scopes");
}

fn sample(original: bool, display: &str, operation: &str) -> (Duration, u64) {
    let _mode = Mode::enter(original, false);
    let mut engine = LayoutEngine::new();
    let mut doc = crate::parse_html(&source(display));
    engine.layout(&mut doc, 480.0);
    let target = crate::dom::query_selector(&doc.root, "#target").unwrap();
    let mut checksum = 0u64;
    if operation == "scalar-hit" {
        let _memo = engine.intrinsic_measurement_memo.begin(&engine, target);
        black_box(query(&engine, target, 16.0, 16.0, None, IntrinsicHeightBasis::default()));
        let started = Instant::now();
        for _ in 0..20_000 {
            for value in black_box(query(black_box(&engine), black_box(target), 16.0, 16.0,
                None, IntrinsicHeightBasis::default())) { checksum = checksum.wrapping_add(u64::from(value)); }
        }
        return (started.elapsed(), black_box(checksum));
    }
    if operation == "paired-query" {
        let started = Instant::now();
        for _ in 0..2_000 {
            let sizes = black_box(engine.intrinsic_sizes(black_box(target), 16.0, 16.0));
            checksum = checksum.wrapping_add(u64::from(sizes.min_content.to_bits()))
                .wrapping_add(u64::from(sizes.max_content.to_bits()));
        }
        return (started.elapsed(), black_box(checksum));
    }
    let started = Instant::now();
    for index in 0..128 {
        engine.layout(black_box(&mut doc), black_box(if index % 2 == 0 { 240.0 } else { 480.0 }));
        let target = crate::dom::query_selector(&doc.root, "#target").unwrap();
        checksum = checksum.wrapping_add(u64::from(black_box(target.layout.border_rect.w.to_bits())))
            .wrapping_add(u64::from(black_box(target.layout.border_rect.h.to_bits())));
    }
    (started.elapsed(), black_box(checksum))
}

#[test]
#[ignore = "manual optimized original/new ABBA complete-operation benchmark; parent sole builder"]
fn intrinsic_scalar_scope_complete_operation_abba_benchmark() {
    for display in ["block", "flex", "grid", "table"] {
        for operation in ["scalar-hit", "paired-query", "geometry-layout"] {
            let mut times = [Vec::new(), Vec::new()];
            let mut checksum = None;
            for _ in 0..7 {
                for original in [true, false, false, true] {
                    let (elapsed, result) = sample(original, display, operation);
                    assert_eq!(*checksum.get_or_insert(result), result, "{display}/{operation}: checksum parity");
                    times[usize::from(!original)].push(elapsed.as_secs_f64());
                }
            }
            for samples in &mut times { samples.sort_by(f64::total_cmp); }
            let old = times[0][times[0].len() / 2];
            let new = times[1][times[1].len() / 2];
            eprintln!("intrinsic scalar scope {display}/{operation}: original={old:.6}s new={new:.6}s change={:.3}% checksum={:?}",
                (new / old - 1.0) * 100.0, checksum);
        }
    }
    eprintln!("Setup excluded. Scalar-hit excludes admission/seeding; paired-query includes admission, evaluation and teardown; geometry-layout includes each full layout call and result lookup. Both paths and recursive scalar calls select COUNT=false: no scope-entry counter probes in timed bodies. Common test-only mode dispatch remains. No real-font backend or browser speed claim.");
}
