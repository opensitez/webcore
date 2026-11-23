use super::*;

thread_local! {
    static EXPERIMENT: Cell<bool> = const { Cell::new(false) };
    static WORK: Cell<[usize; 2]> = const { Cell::new([0; 2]) };
    static COUNT_WORK: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn experiment_enabled() -> bool { EXPERIMENT.with(Cell::get) }
pub(super) fn record_resolution() {
    if !COUNT_WORK.with(Cell::get) { return; }
    WORK.with(|work| { let [resolves, hits] = work.get(); work.set([resolves + 1, hits]); });
}
pub(super) fn record_hit() {
    if !COUNT_WORK.with(Cell::get) { return; }
    WORK.with(|work| { let [resolves, hits] = work.get(); work.set([resolves, hits + 1]); });
}

struct Scope(bool, bool, [usize; 2]);
impl Scope {
    fn enter(reference: bool) -> Self {
        Self(EXPERIMENT.with(|v| v.replace(!reference)),
            COUNT_WORK.with(|v| v.replace(true)), WORK.with(|v| v.replace([0; 2])))
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        EXPERIMENT.with(|v| v.set(self.0));
        COUNT_WORK.with(|v| v.set(self.1));
        WORK.with(|v| v.set(self.2));
    }
}

// Rejected after release measurements: paired medians regressed approximately
// 15% shallow, 17% deep and 10% combined. Keep the experiment test-only.
pub(super) fn cached_height(engine: &LayoutEngine, node: &WebCore, font_px: f32,
    root_font_px: f32, width: Option<f32>, height: IntrinsicHeightBasis) -> Option<f32> {
    let key = engine.intrinsic_measurement_memo.is_active().then(||
        intrinsic_measurement::IntrinsicKey::new(
            engine, node, font_px, root_font_px, false, width, height));
    let kind = intrinsic_measurement::IntrinsicKind::ContentHeight;
    if let Some(value) = key.and_then(|key| engine.intrinsic_measurement_memo.get_scalar(key, kind)) {
        record_hit();
        return Some(value);
    }
    record_resolution();
    let value = reference_height(engine, node, font_px, root_font_px, width, height)?;
    if let Some(key) = key { engine.intrinsic_measurement_memo.insert_scalar(key, kind, value); }
    Some(value)
}

// Independent copy of the canonical original calculation for oracle checks.
fn oracle(engine: &LayoutEngine, node: &WebCore, width: Option<f32>,
    height: IntrinsicHeightBasis) -> Option<f32> {
    reference_height(engine, node, 16.0, 16.0, width, height)
}

pub(super) fn reference_height(engine: &LayoutEngine, node: &WebCore, font_px: f32,
    root_font_px: f32, width: Option<f32>, height: IntrinsicHeightBasis) -> Option<f32> {
    if height.forced_content.is_none() && node.style.box_.height.is_auto() { return None; }
    let rb = resolve_box_vp_query(&node.style, font_px, width.unwrap_or(0.0), root_font_px,
        engine.viewport_w, engine.viewport_h, height.containing,
        engine.query_container_sizes.get(), engine.box_font_metrics(&node.style));
    let value = height.forced_content.or(rb.content_height)?;
    let (min, max) = engine.resolved_content_height_limits(
        &node.style, &rb, height.containing, font_px, root_font_px);
    Some(value.clamp(min, max))
}

#[test]
fn intrinsic_height_reuse_exact_keys_clamps_scope_and_work() {
    let _work = Scope::enter(false);
    let engine = LayoutEngine::new();
    let mut root = WebCore::new("div");
    let style = std::sync::Arc::make_mut(&mut root.style);
    style.box_.display = Display::Block;
    style.box_.height = CssLength::Percent(50.0);
    style.box_.min_height = CssLength::Px(30.0);
    style.box_.max_height = CssLength::Px(90.0);
    style.spacing.padding_top = CssLength::Percent(10.0);
    style.spacing.padding_bottom = CssLength::Px(5.0);
    style.box_.box_sizing = BoxSizing::BorderBox;
    let cases = [
        (Some(100.0), IntrinsicHeightBasis { containing: Some(100.0), forced_content: None }),
        (Some(200.0), IntrinsicHeightBasis { containing: Some(100.0), forced_content: None }),
        (Some(100.0), IntrinsicHeightBasis { containing: Some(200.0), forced_content: None }),
        (Some(100.0), IntrinsicHeightBasis { containing: None, forced_content: Some(150.0) }),
        (Some(100.0), IntrinsicHeightBasis { containing: None, forced_content: Some(10.0) }),
    ];
    {
        let _scope = engine.intrinsic_measurement_memo.begin(&engine, &root);
        for ((width, height), known_height) in cases.into_iter().zip([35.0, 25.0, 75.0, 75.0, 15.0]) {
            let expected = oracle(&engine, &root, width, height);
            assert_eq!(expected, Some(known_height), "fixture must produce a definite clamped height");
            for _ in 0..3 {
                assert_eq!(engine.intrinsic_content_height(&root, 16.0, 16.0, width, height), expected);
            }
            let key = intrinsic_measurement::IntrinsicKey::new(
                &engine, &root, 16.0, 16.0, false, width, height);
            assert_eq!(engine.intrinsic_measurement_memo.get_scalar(
                key, intrinsic_measurement::IntrinsicKind::ContentHeight), expected,
                "the finite height must be admitted, not merely recomputed correctly");
        }
        assert_eq!(WORK.with(Cell::get), [5, 10]);
    }
    let (width, height) = cases[0];
    let _scope = engine.intrinsic_measurement_memo.begin(&engine, &root);
    assert_eq!(engine.intrinsic_content_height(&root, 16.0, 16.0, width, height),
        oracle(&engine, &root, width, height));
    assert_eq!(WORK.with(Cell::get), [6, 10]);
}

#[test]
fn intrinsic_height_reuse_pairs_match_original_across_layout_families() {
    for display in [Display::Block, Display::Flex, Display::Grid, Display::Table] {
        let run = |reference| {
            let _work = Scope::enter(reference);
            let engine = LayoutEngine::new();
            let mut root = WebCore::new("div");
            let style = std::sync::Arc::make_mut(&mut root.style);
            style.box_.display = display;
            style.box_.height = CssLength::Px(80.0);
            style.box_.min_height = CssLength::Px(20.0);
            style.box_.max_height = CssLength::Px(60.0);
            let sizes = engine.intrinsic_sizes(&root, 16.0, 16.0);
            ([sizes.min_content.to_bits(), sizes.max_content.to_bits()], WORK.with(Cell::get))
        };
        let (expected, original_work) = run(true);
        let (actual, work) = run(false);
        assert_eq!(actual, expected, "{display:?}");
        assert_eq!(original_work, [2, 0], "{display:?}");
        assert_eq!(work, [1, 1], "{display:?}");
    }
}

#[test]
fn intrinsic_height_reuse_keeps_component_callback_sequence_and_exclusion() {
    let run = |reference| {
        let _work = Scope::enter(reference);
        let mut engine = LayoutEngine::new();
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let measured = calls.clone();
        engine.component_registry.register("widget",
            std::sync::Arc::new(move |_, width| {
                let mut calls = measured.lock().unwrap();
                calls.push(width.to_bits());
                (calls.len() as f32 * 10.0, 20.0)
            }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
        let mut root = WebCore::new("div");
        let mut child = WebCore::new("widget");
        for node in [&mut root, &mut child] {
            let style = std::sync::Arc::make_mut(&mut node.style);
            style.box_.display = Display::Block;
            style.box_.width = CssLength::Auto;
        }
        std::sync::Arc::make_mut(&mut root.style).box_.height = CssLength::Px(80.0);
        std::sync::Arc::make_mut(&mut child.style).box_.height = CssLength::Px(40.0);
        root.children.push(child);
        let sizes = engine.intrinsic_sizes(&root, 16.0, 16.0);
        let sequence = calls.lock().unwrap().clone();
        ([sizes.min_content.to_bits(), sizes.max_content.to_bits()], sequence, WORK.with(Cell::get))
    };
    let expected = run(true);
    let actual = run(false);
    assert_eq!(actual, expected);
    assert_eq!(actual.1, [0.0f32.to_bits(), f32::MAX.to_bits()],
        "must exercise canonical minimum and maximum callbacks exactly once each");
    assert_eq!(actual.0, [10.0f32.to_bits(), 20.0f32.to_bits()],
        "both stateful callback results must contribute to the paired widths");
    assert_eq!(actual.2[1], 0, "excluded subtree must not reuse heights");
}

fn compare_tree(actual: &WebCore, expected: &WebCore) {
    assert_eq!((&actual.tag, &actual.text), (&expected.tag, &expected.text));
    assert_eq!(actual.style.as_ref(), expected.style.as_ref());
    assert_eq!(format!("{:?}", actual.layout), format!("{:?}", expected.layout));
    assert_eq!(actual.children.len(), expected.children.len());
    for (a, b) in actual.children.iter().zip(&expected.children) { compare_tree(a, b); }
    assert!(actual.shadow_root.is_none() && expected.shadow_root.is_none());
}

#[test]
fn intrinsic_height_reuse_resize_mutation_geometry_matches_original() {
    let source = "<style>body{margin:0}.row{display:flex;align-items:stretch;gap:7px}\
        .grid{display:grid;grid-template-columns:minmax(min-content,1fr) auto;gap:3px}\
        .sized{height:80px;min-height:30px;max-height:70px;padding:4px;box-sizing:border-box}\
        .ratio{height:50%;aspect-ratio:2/1}td{padding:2px;border:1px solid}\
        table{border-collapse:collapse}</style>\
        <div class=row><div class='grid sized'><div class=ratio></div>\
        <div id=leaf>short words</div><div>wrapping content words</div></div>\
        <table class=sized><caption>caption words</caption><tr><td>cell words</td>\
        <td><div class='row sized'><div class=ratio></div><div>nested words</div></div>\
        </td></tr><tr><td colspan=2>spanning words</td></tr></table></div>";
    let run = |reference| {
        let _work = Scope::enter(reference);
        let mut doc = crate::parse_html(source);
        let mut engine = LayoutEngine::new();
        let mut snapshots = Vec::new();
        for (width, text, height) in [(480.0, "short words", 80),
            (220.0, "longer replacement wrapping words", 45),
            (640.0, "longer replacement wrapping words", 120),
            (480.0, "short words", 80)] {
            let id = doc.get_element_by_id("leaf").unwrap();
            doc.set_text_content(id, text);
            doc.set_attribute(id, "style", &format!("height:{height}px;min-height:25px;max-height:95px"));
            engine.layout(&mut doc, width);
            assert!(!engine.intrinsic_measurement_memo.is_active());
            snapshots.push(doc.root.clone());
        }
        snapshots
    };
    let expected = run(true);
    let actual = run(false);
    for (a, b) in actual.iter().zip(&expected) { compare_tree(a, b); }
}

#[test]
fn intrinsic_height_reuse_does_not_retain_nonfinite_or_indefinite_results() {
    let _work = Scope::enter(false);
    let engine = LayoutEngine::new();
    let root = WebCore::new("div");
    let _scope = engine.intrinsic_measurement_memo.begin(&engine, &root);
    for _ in 0..2 {
        assert_eq!(engine.intrinsic_content_height(&root, 16.0, 16.0, None,
            IntrinsicHeightBasis::default()), None);
        let height = IntrinsicHeightBasis { containing: None, forced_content: Some(f32::INFINITY) };
        assert_eq!(engine.intrinsic_content_height(&root, 16.0, 16.0, None, height),
            Some(f32::INFINITY));
    }
    assert_eq!(WORK.with(Cell::get), [2, 0]);
}

fn bench_fixture(display: Display, depth: usize, breadth: usize, complex: bool) -> WebCore {
    let mut root = WebCore::new("img");
    root.image_width = 37;
    root.image_height = 19;
    for level in 0..depth {
        let family = if level % 3 == 0 { display } else { Display::Block };
        let mut parent = WebCore::new(if family == Display::Table { "table" } else { "div" });
        let style = std::sync::Arc::make_mut(&mut parent.style);
        style.box_.display = family;
        style.box_.height = CssLength::Px(80.0 + level as f32);
        if complex {
            style.box_.box_sizing = BoxSizing::BorderBox;
            style.spacing.padding_top = CssLength::Percent(3.0);
            style.spacing.padding_bottom = CssLength::Em(0.25);
            style.box_.min_height = CssLength::Percent(20.0);
            style.box_.max_height = CssLength::Px(100.0);
        }
        let mut children = vec![root];
        for index in 1..breadth {
            let mut leaf = WebCore::new("img");
            leaf.image_width = 20 + index as u32;
            leaf.image_height = 10 + index as u32;
            children.push(leaf);
        }
        if family == Display::Table {
            let mut row = WebCore::new("tr");
            std::sync::Arc::make_mut(&mut row.style).box_.display = Display::TableRow;
            for child in children {
                let mut cell = WebCore::new("td");
                std::sync::Arc::make_mut(&mut cell.style).box_.display = Display::TableCell;
                cell.children.push(child);
                row.children.push(cell);
            }
            parent.children.push(row);
        } else {
            parent.children = children;
        }
        root = parent;
    }
    root
}

fn bench_queries(engine: &LayoutEngine, roots: &[WebCore], rounds: usize) -> u64 {
    use std::hint::black_box;
    let mut checksum = 0u64;
    for _ in 0..rounds {
        for root in roots {
            for width in [160.0, 480.0] {
                // No enclosing scope: every pair pays fresh admission, cold
                // scalar misses, insertion and teardown, not just warm hits.
                for query in 0..3 {
                    let sizes = match black_box(query) {
                        0 => engine.intrinsic_sizes(black_box(root), 16.0, 16.0),
                        1 => engine.intrinsic_sizes_with_width_basis(
                            black_box(root), 16.0, 16.0, black_box(width)),
                        _ => engine.intrinsic_sizes_with_stretched_height(
                            black_box(root), 16.0, 16.0, Some(black_box(width)), 65.0),
                    };
                    let bits = (sizes.min_content.to_bits() as u64) << 32
                        | sizes.max_content.to_bits() as u64;
                    checksum = checksum.wrapping_mul(31).wrapping_add(black_box(bits));
                }
            }
        }
    }
    black_box(checksum)
}

fn bench_work(reference: bool, roots: &[WebCore]) -> ([usize; 2], u64) {
    let _scope = Scope::enter(reference);
    let engine = LayoutEngine::new();
    let checksum = bench_queries(&engine, roots, 1);
    assert!(!engine.intrinsic_measurement_memo.is_active());
    (WORK.with(Cell::get), checksum)
}

fn bench_sample(reference: bool, engine: &LayoutEngine, roots: &[WebCore], rounds: usize)
    -> (f64, u64) {
    struct Counting(bool);
    impl Drop for Counting {
        fn drop(&mut self) { COUNT_WORK.with(|flag| flag.set(self.0)); }
    }
    let _scope = Scope::enter(reference);
    let _counting = Counting(COUNT_WORK.with(|flag| flag.replace(false)));
    let start = std::time::Instant::now();
    let checksum = bench_queries(engine, roots, rounds);
    let elapsed = start.elapsed();
    assert!(!engine.intrinsic_measurement_memo.is_active());
    assert_eq!(WORK.with(Cell::get), [0, 0]);
    (elapsed.as_secs_f64() * 1e9 / (rounds * roots.len() * 6) as f64, checksum)
}

fn bench_distribution(label: &str, samples: &[f64]) {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    eprintln!("{label}: min={:.2} p50={:.2} p90={:.2} p95={:.2} max={:.2}",
        sorted[0], sorted[sorted.len() / 2], sorted[(sorted.len() - 1) * 90 / 100],
        sorted[(sorted.len() - 1) * 95 / 100], sorted[sorted.len() - 1]);
    eprintln!("{label} raw={samples:?}");
}

#[test]
#[ignore = "release-only paired-query timing distributions; run serially with --nocapture"]
fn intrinsic_height_reuse_release_microbenchmark() {
    assert!(!cfg!(debug_assertions), "run this benchmark with --release");
    let rounds = std::env::var("WEBCORE_INTRINSIC_HEIGHT_BENCH_ROUNDS")
        .map(|value| value.parse::<usize>().expect("rounds must be an integer"))
        .unwrap_or(64);
    assert!(rounds > 0);
    let families = [Display::Block, Display::Flex, Display::Grid, Display::Table];
    let shallow: Vec<_> = families.iter().map(|&display|
        bench_fixture(display, 1, 1, false)).collect();
    let deep: Vec<_> = families.iter().map(|&display|
        bench_fixture(display, 18, 2, true)).collect();
    let mut mixed = shallow.clone();
    mixed.extend(deep.iter().cloned());
    mixed.extend(families.iter().map(|&display| bench_fixture(display, 3, 12, false)));
    eprintln!("height reuse: 21 alternating-order samples, {rounds} rounds/sample; ns/complete pair");
    eprintln!("reference disables only height reuse; other intrinsic caches remain identical");
    eprintln!("fresh scope per pair; warm engine; height counters disabled during timing");
    eprintln!("other cfg(test) instrumentation unchanged; not a native-browser benchmark");
    for (name, roots) in [("shallow-fixed", shallow), ("deep-mixed", deep), ("combined", mixed)] {
        // Check each result, not just the aggregate checksum, outside timing.
        for root in &roots {
            for width in [160.0, 480.0] {
                for stretched in [false, true] {
                    let evaluate = |reference| {
                        let _scope = Scope::enter(reference);
                        let engine = LayoutEngine::new();
                        let sizes = if stretched {
                            engine.intrinsic_sizes_with_stretched_height(root, 16.0, 16.0, Some(width), 65.0)
                        } else {
                            engine.intrinsic_sizes_with_width_basis(root, 16.0, 16.0, width)
                        };
                        [sizes.min_content.to_bits(), sizes.max_content.to_bits()]
                    };
                    assert_eq!(evaluate(false), evaluate(true), "{name}");
                }
            }
        }
        let (old_work, old_sum) = bench_work(true, &roots);
        let (new_work, new_sum) = bench_work(false, &roots);
        assert_eq!(new_sum, old_sum);
        assert!(new_work[1] > 0 && new_work[0] < old_work[0], "{name}: must exercise reuse");
        eprintln!("{name}: untimed resolves/hits per {} complete pairs: reference={old_work:?} reuse={new_work:?}",
            roots.len() * 6);
        let reference_engine = LayoutEngine::new();
        let reuse_engine = LayoutEngine::new();
        for _ in 0..4 {
            assert_eq!(bench_sample(true, &reference_engine, &roots, 2).1,
                bench_sample(false, &reuse_engine, &roots, 2).1);
        }
        let mut reference = Vec::new();
        let mut reuse = Vec::new();
        let mut ratios = Vec::new();
        for sample in 0..21 {
            let (old, new) = if sample % 2 == 0 {
                (bench_sample(true, &reference_engine, &roots, rounds),
                    bench_sample(false, &reuse_engine, &roots, rounds))
            } else {
                let new = bench_sample(false, &reuse_engine, &roots, rounds);
                (bench_sample(true, &reference_engine, &roots, rounds), new)
            };
            assert_eq!(new.1, old.1, "{name} sample {sample}");
            reference.push(old.0);
            reuse.push(new.0);
            ratios.push(new.0 / old.0);
        }
        bench_distribution(&format!("{name} reference ns/pair"), &reference);
        bench_distribution(&format!("{name} reuse ns/pair"), &reuse);
        bench_distribution(&format!("{name} paired reuse/reference ratio (>1 is regression)"), &ratios);
    }
}
