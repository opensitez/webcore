use super::Constraints;
use crate::layout::block::unwrap_anonymous_children;
use crate::layout::{
    LayoutEngine, ResolvedBox, clear_layout_subtree, layout_positioned, shift_rects,
};
use crate::types::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};
use crate::stack_frames::own_frame;

const MAX_CONTENT_HEIGHT_MEMO_ENTRIES: usize = 2048;
const MAX_CONTENT_HEIGHT_CONTEXTS: usize = 4;
const MAX_CONTENT_HEIGHT_INPUT_BYTES: usize = 16_384;
const MAX_CONTENT_HEIGHT_CAPTURE_NODES: usize = 16_384;

#[cfg(test)]
#[path = "flex_unused_stretch_box_tests.rs"]
mod unused_stretch_box_tests;

#[cfg(test)]
thread_local! {
    static FLEX_MULTI_COLUMN_REUSE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// `layout_flex_pass` runs, for the auto-scrollbar re-pass bound test.
    static FLEX_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FLEX_MULTI_COLUMN_REUSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FLEX_COLD_REJECTION_COUNTS: std::cell::Cell<[usize; 16]> = const { std::cell::Cell::new([0; 16]) };
    static CONTENT_MIN_WIDTH_REUSE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CONTENT_MIN_WIDTH_EVALUATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CONTENT_HEIGHT_ATTRIBUTE_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CONTENT_HEIGHT_SOURCE_SNAPSHOTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CONTENT_HEIGHT_SOURCE_VALIDATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CONTENT_HEIGHT_CAPTURE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CONTENT_HEIGHT_SOURCE_COPIED_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static STYLE_RESTORE_ELISION_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_RESOLVE_SCRATCH_REUSE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_EARLY_STRETCH_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_WIDTH_LIMIT_REUSE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_WIDTH_LIMIT_EVALUATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FLEX_CONTENT_HEIGHT_REQUESTS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
    static FLEX_ROW_SIZING_MEMO_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_ROW_SIZING_PREWALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FLEX_INLINE_PATHS_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_FUSED_RESTORE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_PATH_HEAP_COPIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FLEX_PATH_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CONTENT_HEIGHT_SOURCE_DEDUP_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_ZERO_MINIMUM_ELISION_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_STYLE_SOURCE_REUSE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_STYLE_RESTORE_COW_COPIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FLEX_UNUSED_HEIGHT_BASIS_REUSE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_COLD_ROW_GEOMETRY_REUSE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_COLD_ROW_GEOMETRY_REUSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FLEX_COLD_COLUMN_GEOMETRY_REUSE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_COLD_COLUMN_GEOMETRY_REUSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FLEX_INERT_ROW_MINIMUM_ELISION_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_LINE_BASELINE_REUSE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_LINE_BASELINE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FLEX_COLUMN_GRID_PAIR_REUSE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_COLUMN_GRID_PAIR_REUSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FLEX_INERT_COLUMN_MINIMUM_ELISION_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_FORCED_HEIGHT_BASIS_REUSE_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_FORCED_HEIGHT_BASIS_REUSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CONTENT_HEIGHT_DOCUMENT_PASS_REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CONTENT_HEIGHT_MEMO_PREPARATION: std::cell::Cell<[usize; 4]> = const { std::cell::Cell::new([0; 4]) };
    static FLEX_COLD_TICKET_BEFORE_HEIGHT_NORMALIZATION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_MINIMUM_MEASUREMENT_TICKET_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Capacity only is reused, within one flex invocation. No item state survives
/// a line boundary, and no clamp violations survive a resolution round.
#[derive(Default)]
struct FlexResolveScratch {
    frozen: Vec<bool>,
    min_violators: Vec<usize>,
    max_violators: Vec<usize>,
}

struct FlexStyleSource {
    original: Arc<ComputedStyle>,
    temporary: Weak<ComputedStyle>,
}

impl FlexResolveScratch {
    fn begin_line(&mut self, count: usize) {
        #[cfg(test)]
        if FLEX_RESOLVE_SCRATCH_REUSE_DISABLED.with(|disabled| disabled.get()) {
            self.frozen = Vec::new();
        }
        self.frozen.clear();
        self.frozen.reserve(count);
        self.min_violators.clear();
        self.max_violators.clear();
    }

    fn begin_round(&mut self) {
        #[cfg(test)]
        if FLEX_RESOLVE_SCRATCH_REUSE_DISABLED.with(|disabled| disabled.get()) {
            self.min_violators = Vec::new();
            self.max_violators = Vec::new();
        }
        self.min_violators.clear();
        self.max_violators.clear();
    }
}

/// Prefix sums for the balancing runs: `sum[i]` is the size of the first `i`
/// items and `shown[i]` how many of them are visible (gaps sit between
/// visible items only).
struct BalanceRuns {
    sum: Vec<f64>,
    shown: Vec<usize>,
    gap: f64,
}

impl BalanceRuns {
    fn new(sizes: &[f32], visible: &[bool], gap: f32) -> Self {
        let mut sum = Vec::with_capacity(sizes.len() + 1);
        let mut shown = Vec::with_capacity(sizes.len() + 1);
        sum.push(0.0);
        shown.push(0);
        for (i, size) in sizes.iter().enumerate() {
            sum.push(sum[i] + size.max(0.0) as f64);
            shown.push(shown[i] + usize::from(visible.get(i).copied().unwrap_or(true)));
        }
        Self { sum, shown, gap: gap.max(0.0) as f64 }
    }

    /// The line size of items `a..b`.
    fn run(&self, a: usize, b: usize) -> f64 {
        self.sum[b] - self.sum[a] + self.gap * (self.shown[b] - self.shown[a]).saturating_sub(1) as f64
    }
}

/// Item count and line count above which balancing falls back to greedy
/// collection (the dynamic programme is quadratic in the item count).
const BALANCE_ITEM_LIMIT: usize = 4000;
const BALANCE_TABLE_LIMIT: usize = 4_000_000;

/// The smallest possible longest line when `sizes` are divided into exactly
/// `lines` contiguous non-empty lines. This is the main size a balanced flex
/// container with an indefinite main size takes, and its max-content size
/// (css-flexbox-2 §6.1: WPT `balance-line-count-intrinsic-*`).
pub(crate) fn balanced_longest_line(sizes: &[f32], visible: &[bool], gap: f32, lines: usize) -> Option<f32> {
    let n = sizes.len();
    if n == 0 || n > BALANCE_ITEM_LIMIT { return None; }
    let lines = lines.clamp(1, n);
    if lines.saturating_mul(n + 1) > BALANCE_TABLE_LIMIT { return None; }
    let runs = BalanceRuns::new(sizes, visible, gap);
    // best[i]: the smallest longest line for items i.. in the current number
    // of lines.
    let mut best: Vec<f64> = (0..=n).map(|i| if i < n { runs.run(i, n) } else { f64::INFINITY }).collect();
    for k in 2..=lines {
        let mut next = vec![f64::INFINITY; n + 1];
        for i in 0..=n.saturating_sub(k) {
            let mut value = f64::INFINITY;
            for e in i + 1..=n + 1 - k {
                let candidate = runs.run(i, e).max(best[e]);
                value = value.min(candidate);
            }
            next[i] = value;
        }
        best = next;
    }
    best[0].is_finite().then_some(best[0] as f32)
}

/// Divide flex items into exactly `lines` lines (css-flexbox-2 §9.7): every
/// line holds at least one item and fits `inner` unless it is a single item,
/// the sum of squared differences between each line size and `inner` is
/// minimised, and among equal minima the earliest lines take the most items.
/// `sizes` are outer hypothetical main sizes, floored at zero here. An
/// infinite `inner` balances against the smallest possible longest line.
/// Returns the item count of each line, or `None` past the size limits.
pub(crate) fn balance_flex_lines(sizes: &[f32], visible: &[bool], gap: f32, inner: f32, lines: usize)
    -> Option<Vec<usize>>
{
    let n = sizes.len();
    if n == 0 || n > BALANCE_ITEM_LIMIT { return None; }
    let lines = lines.clamp(1, n);
    if lines.saturating_mul(n + 1) > BALANCE_TABLE_LIMIT { return None; }
    let inner = if inner.is_finite() { inner } else { balanced_longest_line(sizes, visible, gap, lines)? };
    let runs = BalanceRuns::new(sizes, visible, gap);
    let inner = inner as f64;
    let fits = |a: usize, b: usize| b - a == 1 || runs.run(a, b) <= inner + 1e-3;
    let cost = |a: usize, b: usize| { let error = inner - runs.run(a, b); error * error };
    // table[k][i]: the least error for items i.. in exactly k lines.
    let mut table: Vec<Vec<f64>> = Vec::with_capacity(lines + 1);
    table.push((0..=n).map(|i| if i == n { 0.0 } else { f64::INFINITY }).collect());
    for k in 1..=lines {
        let previous = &table[k - 1];
        let mut row = vec![f64::INFINITY; n + 1];
        for i in 0..=n.saturating_sub(k) {
            let mut value = f64::INFINITY;
            for e in i + 1..=n + 1 - k {
                if !fits(i, e) { break; }
                if previous[e].is_finite() { value = value.min(cost(i, e) + previous[e]); }
            }
            row[i] = value;
        }
        table.push(row);
    }
    if !table[lines][0].is_finite() { return None; }
    let mut counts = Vec::with_capacity(lines);
    let mut i = 0;
    for k in (1..=lines).rev() {
        let target = table[k][i];
        let tolerance = 1e-3 + target.abs() * 1e-9;
        let mut chosen = None;
        for e in i + 1..=n + 1 - k {
            if !fits(i, e) { break; }
            if table[k - 1][e].is_finite() && cost(i, e) + table[k - 1][e] <= target + tolerance {
                chosen = Some(e);
            }
        }
        let e = chosen?;
        counts.push(e - i);
        i = e;
    }
    Some(counts)
}

fn unfrozen_factor_sums(
    frozen: &[bool], growing: bool, factors: impl Fn(usize) -> (f32, f32, f32),
) -> (f32, f32) {
    #[cfg(test)]
    if factor_sum_tests::reference_enabled() {
        return factor_sum_tests::original_sums(frozen, growing, factors);
    }
    // Keep each accumulator's canonical Sum identity and contribution order.
    let mut total = std::iter::empty::<f32>().sum::<f32>();
    let mut factor_sum = std::iter::empty::<f32>().sum::<f32>();
    for (index, &is_frozen) in frozen.iter().enumerate() {
        #[cfg(test)]
        factor_sum_tests::record_visit();
        if !is_frozen {
            let (grow, shrink, base) = factors(index);
            total += if growing { grow } else { shrink * base };
            factor_sum += if growing { grow } else { shrink };
        }
    }
    (total, factor_sum)
}

#[cfg(test)]
mod factor_sum_tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static REFERENCE: Cell<bool> = const { Cell::new(false) };
        static VISITS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn reference_enabled() -> bool { REFERENCE.with(Cell::get) }
    pub(super) fn record_visit() { VISITS.with(|count| count.set(count.get() + 1)); }

    pub(super) fn original_sums(
        frozen: &[bool], growing: bool, factors: impl Fn(usize) -> (f32, f32, f32),
    ) -> (f32, f32) {
        let total = frozen.iter().enumerate().inspect(|_| record_visit())
            .filter(|(_, frozen)| !**frozen).map(|(index, _)| {
                let (grow, shrink, base) = factors(index);
                if growing { grow } else { shrink * base }
            }).sum();
        let factor_sum = frozen.iter().enumerate().inspect(|_| record_visit())
            .filter(|(_, frozen)| !**frozen).map(|(index, _)| {
                let (grow, shrink, _) = factors(index);
                if growing { grow } else { shrink }
            }).sum();
        (total, factor_sum)
    }

    fn measured<R>(reference: bool, run: impl FnOnce() -> R) -> (R, usize) {
        struct Restore(bool, usize);
        impl Drop for Restore {
            fn drop(&mut self) {
                REFERENCE.with(|flag| flag.set(self.0));
                VISITS.with(|count| count.set(self.1));
            }
        }
        let _restore = Restore(REFERENCE.with(|flag| flag.replace(reference)),
            VISITS.with(|count| count.replace(0)));
        let result = run();
        (result, VISITS.with(Cell::get))
    }

    #[test]
    fn flex_unfrozen_factor_sums_match_original_bits_and_halve_scans() {
        let values = [0.0, -0.0, 1.0, -1.0, f32::from_bits(1), -f32::from_bits(1),
            f32::MIN_POSITIVE, f32::MAX, f32::INFINITY, f32::NEG_INFINITY,
            f32::from_bits(0x7fc0_0001), f32::from_bits(0xffc0_1234),
            f32::from_bits(0x7f80_0001), 16_777_216.0, -16_777_216.0, 0.125];
        for length in [0, 1, 2, 5, 17] {
            for seed in 0..values.len() * values.len() {
                let factors: Vec<_> = (0..length).map(|index| (
                    values[(seed + index) % values.len()],
                    values[(seed / values.len() + 3 * index) % values.len()],
                    values[(seed + 7 * index + 1) % values.len()],
                )).collect();
                for growing in [false, true] {
                    for mask in 0..8 {
                        let frozen: Vec<_> = (0..length)
                            .map(|index| mask & (1 << (index % 3)) != 0).collect();
                        let (actual, visits) = measured(false, ||
                            unfrozen_factor_sums(&frozen, growing, |index| factors[index]));
                        let (expected, old_visits) = measured(true, ||
                            unfrozen_factor_sums(&frozen, growing, |index| factors[index]));
                        assert_eq!([actual.0.to_bits(), actual.1.to_bits()],
                            [expected.0.to_bits(), expected.1.to_bits()],
                            "length={length} seed={seed} growing={growing} mask={mask}");
                        assert_eq!(visits, length);
                        assert_eq!(old_visits, 2 * length);
                    }
                }
            }
        }
    }

    fn state(node: &WebCore, out: &mut Vec<String>) {
        let l = &node.layout;
        out.push(format!("{:?}", (&node.tag, &node.text, &node.style,
            (l.content_rect, l.padding_rect, l.border_rect, l.margin_rect),
            (l.baseline.to_bits(), l.scroll_width.to_bits(), l.scroll_height.to_bits()),
            &l.box_fragments)));
        for line in &l.line_cache {
            out.push(format!("{:?}", (line.text_start, line.text_length,
                [line.x, line.y, line.width, line.height, line.ascent, line.descent]
                    .map(f32::to_bits), &line.char_x, &line.visual_segments)));
        }
        for child in node.effective_children() { state(child, out); }
    }

    fn allocation_run(reference: bool, direction: &str, scale: f32, callbacks: bool)
        -> (Vec<(Vec<String>, Vec<u8>)>, Vec<u32>, usize) {
        let ((snapshots, callbacks), visits) = measured(reference, || {
            let mut fonts = super::super::inline_layout::cache_test_font_system(false);
            fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
            let mut renderer = crate::Renderer::from_font_system(fonts);
            renderer.use_tiles = false;
            let mut engine = LayoutEngine::new();
            engine.font_system = Some(&mut renderer.font_system);
            engine.scale = scale;
            engine.viewport_h = 240.0;
            let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
            if callbacks {
                let capture = calls.clone();
                engine.component_registry.register("widget", Arc::new(move |_, width| {
                    capture.lock().unwrap().push(width.to_bits()); (31.0, 23.0)
                }), Arc::new(|_, _, _, _, _, _, _| {}));
            }
            let mut doc = crate::parse_html(&format!("<style>html{{scrollbar-width:none}}body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}main{{display:flex;flex-direction:{direction};height:190px;gap:3px}}main>div,main>widget{{flex:1 1 70px;min-width:0;min-height:0}}#a{{flex-grow:.25;max-width:43px;max-height:39px}}#b{{flex-grow:.5;min-width:37px;min-height:29px}}#c{{flex-shrink:2;min-width:51px;max-height:61px}}</style><main><div id=a>Alpha words</div><div id=b>Beta words</div><div id=c>Gamma words</div><div>Delta words</div>{}</main>",
                if callbacks { "<widget></widget>" } else { "<div>Epsilon words</div>" }));
            let mut snapshots = Vec::new();
            for (pass, width) in [480.0, 160.0, 340.0].into_iter().enumerate() {
                if pass == 2 {
                    let b = doc.get_element_by_id("b").unwrap();
                    doc.set_attribute(b, "style", "flex:2 3 110px;min-width:63px;max-width:89px;min-height:41px;max-height:67px");
                }
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                engine.layout(&mut doc, width);
                let mut snapshot = Vec::new();
                state(&doc.root, &mut snapshot);
                let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32,
                    (240.0 * scale) as u32).unwrap();
                renderer.invalidate_display_list();
                renderer.render(&mut doc, &mut pixels, scale);
                snapshots.push((snapshot, pixels.data().to_vec()));
            }
            let callbacks = calls.lock().unwrap().clone();
            (snapshots, callbacks)
        });
        (snapshots, callbacks, visits)
    }

    fn assert_allocation_parity(callbacks: bool) {
        for direction in ["row", "column"] {
            for scale in [1.0, 2.0] {
                let (actual, calls, visits) = allocation_run(false, direction, scale, callbacks);
                let (expected, old_calls, old_visits) = allocation_run(true, direction, scale, callbacks);
                assert!(visits > 0, "fixture must resolve unfrozen factors");
                assert_eq!(old_visits, 2 * visits, "every resolution round must halve its scans");
                assert_eq!(calls, old_calls);
                if callbacks { assert!(!calls.is_empty()); }
                for (pass, ((state, pixels), (old_state, old_pixels))) in
                    actual.iter().zip(&expected).enumerate() {
                    assert_eq!(state, old_state, "{direction} DPR={scale} pass={pass}");
                    assert!(pixels == old_pixels, "{direction} DPR={scale} pass={pass} first pixel {:?}",
                        pixels.chunks_exact(4).zip(old_pixels.chunks_exact(4))
                            .enumerate().find(|(_, (a, b))| a != b));
                }
            }
        }
    }

    #[test]
    fn flex_unfrozen_factor_sums_preserve_allocation_resize_mutation_and_pixels() {
        assert_allocation_parity(false);
    }

    #[test]
    fn flex_unfrozen_factor_sums_preserve_callback_order_geometry_and_pixels() {
        assert_allocation_parity(true);
    }
}

fn measure_content_min_width(
    engine: &LayoutEngine, child: &WebCore, font_px: f32, root_font_px: f32,
) -> f32 {
    let _hot = crate::layout::perf::node_span("flex-min-content-only", child.node_id);
    #[cfg(test)]
    CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.set(count.get() + 1));
    engine.min_content_width_of_content(child, font_px, root_font_px)
}

#[inline]
fn measure_flex_max_width(
    engine: &LayoutEngine, child: &WebCore, font_px: f32, root_font_px: f32, content_only: bool,
) -> f32 {
    let kind = if content_only { "flex-max-content-only" } else { "flex-max-content" };
    let _hot = crate::layout::perf::node_span(kind, child.node_id);
    if content_only {
        engine.max_content_width_of_content(child, font_px, root_font_px)
    } else {
        engine.max_content_width(child, font_px, root_font_px)
    }
}

/// An image's max-content width for its flex base size: the natural width,
/// before its own `min-width`/`max-width`, which clamp the hypothetical size
/// and not the base size (Flexbox §9.2 step 3E). The flex algorithm then
/// distributes free space from the unclamped base (WPT
/// `flex-aspect-ratio-img-row-007`: a 1px image with `min-width:100px;
/// flex:1 0 auto` beside a `flex:1 0 1px` item ends 100px wide, not 149.5).
/// Only taken when a width limit is set, the height is free and the ratio
/// is natural, where it is the only difference from `max_content_width`.
fn unclamped_image_max_content_width(engine: &LayoutEngine, child: &WebCore) -> Option<f32> {
    let box_ = &child.style.box_;
    let limited = |len: &CssLength| !len.is_auto() && !len.is_none();
    if !child.is_image_element() || !box_.width.is_auto() || !box_.height.is_auto()
        || box_.aspect_ratio.is_some_and(|_| !box_.aspect_ratio_auto)
        || !(limited(&box_.min_width) || limited(&box_.max_width))
        || limited(&box_.min_height) || limited(&box_.max_height)
    {
        return None;
    }
    let (width, height) = engine.intrinsic_dimensions(child)?;
    (width > 0.0 && height > 0.0).then_some(width)
}

fn measure_flex_width_limit(
    engine: &LayoutEngine, child: &WebCore, length: &CssLength,
    content_w: f32, child_font: f32, root_font_px: f32,
) -> Option<f32> {
    let _hot = (crate::profile::is_enabled() && length.intrinsic().is_some()).then(||
        crate::layout::perf::node_span("flex-intrinsic-width-limit", child.node_id));
    #[cfg(test)]
    if length.intrinsic().is_some() {
        FLEX_WIDTH_LIMIT_EVALUATIONS.with(|count| count.set(count.get() + 1));
    }
    engine.res_len_sizing(length, child, content_w, child_font, content_w, root_font_px)
}

/// A descendant (to `depth` levels) with a percentage `height`, `min-height`
/// or `max-height`, whose intrinsic width can depend on a height basis.
fn has_percentage_height_descendant(node: &WebCore, depth: usize) -> bool {
    depth > 0 && node.effective_children().iter().any(|child| {
        let box_ = &child.style.box_;
        box_.height.has_percentage() || box_.max_height.has_percentage() || box_.min_height.has_percentage()
            || has_percentage_height_descendant(child, depth - 1)
    })
}

fn column_fit_content_width(
    engine: &LayoutEngine, child: &WebCore, available_content: f32,
    font_px: f32, root_font_px: f32,
) -> f32 {
    let child_font = child.style.font_size_px(font_px, root_font_px);
    let style = &child.style;
    let tracks = &style.rare().grid_template_columns;
    // A fixed track supplies an overflow floor without measuring descendants.
    // The direct-item guards guarantee the existing paired grid path applies;
    // no admission prewalk or scope is introduced when the maximum fits.
    let reuse_pair = matches!(child.used_display(), Display::Grid | Display::InlineGrid)
        && matches!(child.tag.as_str(), "div" | "span" | "section" | "article" | "ul" | "ol")
        && style.box_.width.is_auto() && style.box_.aspect_ratio.is_none()
        && !child.has_width_containment() && !child.skips_contents()
        && style.layout.grid_auto_flow == GridAutoFlow::Row
        && !style.layout.subgrid_columns && !style.layout.subgrid_rows
        && style.rare().auto_repeat_columns.is_empty()
        && style.rare().auto_repeat_rows.is_empty()
        && style.rare().grid_template_areas.is_empty()
        && !style.layout.column_gap.has_percentage()
        && tracks.iter().any(|track| track.kind == GridTrackKind::Fixed && track.value > available_content)
        && tracks.iter().all(|track| matches!(track.kind, GridTrackKind::Fixed | GridTrackKind::Auto))
        && engine.res_len(&style.layout.column_gap, child_font, 0.0, root_font_px) >= 0.0
        && engine.flex_content_height_memo.0.borrow().as_ref()
            .is_some_and(|memo| memo.eligible.contains(&child.node_id));
    #[cfg(test)]
    let reuse_pair = reuse_pair
        && !FLEX_COLUMN_GRID_PAIR_REUSE_DISABLED.with(|disabled| disabled.get());
    let reuse_pair = reuse_pair && child.effective_children().iter().all(|item| {
        item.used_display() != Display::Contents
            && !item.style.box_.min_width.has_percentage()
            && item.style.layout.grid_column_start == 0 && item.style.layout.grid_column_end == 0
            && item.style.layout.grid_row_start == 0 && item.style.layout.grid_row_end == 0
            && item.style.layout.grid_column_start_name.is_empty() && item.style.layout.grid_column_end_name.is_empty()
            && item.style.layout.grid_row_start_name.is_empty() && item.style.layout.grid_row_end_name.is_empty()
            && item.style.layout.grid_area.is_empty()
    });
    if reuse_pair {
        engine.check_geometry_cancellation();
        let _hot = crate::layout::perf::node_span("flex-column-grid-fit-content", child.node_id);
        if let Some(sizes) = engine.grid_intrinsic_column_sizes(child, child_font, root_font_px) {
            if sizes.max_content > available_content {
                #[cfg(test)]
                FLEX_COLUMN_GRID_PAIR_REUSES.with(|count| count.set(count.get() + 1));
                return sizes.max_content.min(available_content.max(sizes.min_content));
            }
            return sizes.max_content;
        }
    }
    let reuse_row_pair = certified_row_fit_content_overflow(engine, child, available_content);
    #[cfg(test)]
    let reuse_row_pair = reuse_row_pair
        && !FLEX_COLUMN_ROW_PAIR_DISABLED.with(|flag| flag.get());
    if reuse_row_pair {
        let _measurements = engine.intrinsic_measurement_memo.begin(engine, child);
        if let Some(sizes) = engine.nowrap_flex_intrinsic_sizes(child, font_px, root_font_px,
            true, None, super::IntrinsicHeightBasis::default()) {
            #[cfg(test)]
            FLEX_COLUMN_ROW_PAIR_REUSES.with(|count| count.set(count.get() + 1));
            return sizes.max_content.min(available_content.max(sizes.min_content));
        }
    }
    let max_content = measure_flex_max_width(engine, child, font_px, root_font_px, false);
    if max_content <= available_content {
        max_content
    } else {
        let min_content = engine.min_content_width(child, font_px, root_font_px);
        max_content.min(available_content.max(min_content))
    }
}

fn certified_row_fit_content_overflow(
    engine: &LayoutEngine, child: &WebCore, available: f32,
) -> bool {
    let style = &child.style;
    if !available.is_finite() || available < 0.0
        || !matches!(child.used_display(), Display::Flex | Display::InlineFlex)
        || !matches!(style.layout.flex_direction, FlexDirection::Row | FlexDirection::RowReverse)
        || style.layout.flex_wrap != FlexWrap::Nowrap
        || !matches!(child.tag.as_str(), "div" | "span" | "section" | "article" | "ul" | "ol")
        || !style.box_.width.is_auto() || style.box_.aspect_ratio.is_some()
        || child.has_width_containment() || child.skips_contents()
        || !child.text.is_empty() || !style.before_content.is_empty() || !style.after_content.is_empty()
        || !engine.flex_content_height_memo.is_eligible(child.node_id)
    { return false; }
    let nonnegative = |length: &CssLength| matches!(length, CssLength::Zero)
        || matches!(length, CssLength::Px(value) if value.is_finite() && *value >= 0.0);
    if !nonnegative(&style.layout.column_gap) { return false; }
    // The scalar maximum sums these definite bases, nonnegative outer edges
    // and gaps. One oversized basis proves both scalar queries are consumed.
    let mut oversized = false;
    for item in child.effective_children() {
        engine.check_geometry_cancellation();
        if item.used_display() == Display::None
            || matches!(item.style.box_.position, Position::Absolute | Position::Fixed)
            || item.is_text_node() && item.text.chars().all(|c| c.is_ascii_whitespace())
        { continue; }
        if !matches!(item.tag.as_str(), "div" | "span" | "section" | "article" | "li") {
            return false;
        }
        let CssLength::Px(basis) = item.style.layout.flex_basis else { return false; };
        if !basis.is_finite() || basis < 0.0 || !item.style.layout.flex_grow.is_finite()
            || item.style.layout.flex_grow < 0.0
            || ![&item.style.spacing.margin_left, &item.style.spacing.margin_right,
                &item.style.spacing.padding_left, &item.style.spacing.padding_right,
                &item.style.border.border_left_width, &item.style.border.border_right_width]
                .into_iter().all(nonnegative)
        { return false; }
        oversized |= basis > available;
    }
    oversized
}

#[cfg(test)]
thread_local! {
    static FLEX_COLUMN_ROW_PAIR_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FLEX_COLUMN_ROW_PAIR_REUSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod column_row_pair_tests {
    use super::*;

    fn reference<R>(disabled: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool, usize);
        impl Drop for Restore {
            fn drop(&mut self) {
                FLEX_COLUMN_ROW_PAIR_DISABLED.with(|flag| flag.set(self.0));
                FLEX_COLUMN_ROW_PAIR_REUSES.with(|count| count.set(self.1));
            }
        }
        let _restore = Restore(FLEX_COLUMN_ROW_PAIR_DISABLED.with(|flag| flag.replace(disabled)),
            FLEX_COLUMN_ROW_PAIR_REUSES.with(|count| count.replace(0)));
        run()
    }

    fn source(count: usize) -> String {
        format!("<!doctype html><style>html{{scrollbar-width:none}}body{{margin:0;background:white;font:16px/20px 'Rune Cache Fixture'}}\
            #outer{{display:flex;align-items:flex-start}}#column{{display:flex;flex-direction:column;align-items:center;width:100%}}\
            #row{{display:flex;flex-wrap:nowrap;gap:3.125px}}.item{{flex:0 1 768px;margin:0px;padding:0px;border:0px none}}</style>\
            <main id=outer><section id=column><div id=row>{}</div></section></main>",
            (0..count).map(|i| format!("<div class=item><span id=text{i}>office ffi mixed אבג words {i}</span></div>")).collect::<String>())
    }

    fn geometry(node: &WebCore, out: &mut Vec<String>) {
        let l = &node.layout;
        out.push(format!("{:?}", (&node.tag, &node.text,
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

    #[test]
    fn flex_column_row_pair_strict_visits_and_boxes_match_scalar_order() {
        let mut doc = crate::parse_html(&source(120));
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 320.0);
        let row = crate::dom::query_selector(&doc.root, "#row").unwrap();
        let _pass = engine.flex_content_height_memo.begin(&engine, row);
        let run = |disabled| reference(disabled, || {
            super::super::FLEX_INTRINSIC_PAIR_WORK.with(|work| work.set([0; 2]));
            let value = column_fit_content_width(&engine, row, 300.0, 16.0, 16.0);
            (value.to_bits(), super::super::FLEX_INTRINSIC_PAIR_WORK.with(|work| work.get()),
                FLEX_COLUMN_ROW_PAIR_REUSES.with(|count| count.get()))
        });
        let expected = run(true);
        let actual = run(false);
        assert_eq!(actual.0, expected.0);
        assert_eq!(expected.1, [240, 240]);
        assert_eq!(actual.1, [120, 120]);
        assert_eq!(actual.2, 1);
        assert!(!engine.intrinsic_measurement_memo.is_active());
        // Fitting content must not start a paired query or admission prewalk.
        reference(false, || {
            assert!(!certified_row_fit_content_overflow(&engine, row, 200_000.0));
            let actual = column_fit_content_width(&engine, row, 200_000.0, 16.0, 16.0);
            let expected = reference(true, || column_fit_content_width(&engine, row, 200_000.0, 16.0, 16.0));
            assert_eq!(actual.to_bits(), expected.to_bits());
            assert_eq!(FLEX_COLUMN_ROW_PAIR_REUSES.with(|count| count.get()), 0);
        });
    }

    #[test]
    fn flex_column_row_pair_nested_cold_resize_mutation_pixels_match_legacy() {
        for scale in [1.0, 2.0] {
            for tiled in [false, true] {
                let run = |disabled| reference(disabled, || {
                    let mut fonts = super::super::inline_layout::cache_test_font_system(false);
                    fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
                    fonts.db_mut().set_serif_family("Rune Cache Fixture");
                    let mut renderer = crate::Renderer::from_font_system(fonts);
                    renderer.use_tiles = tiled;
                    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source(8)), 320.0, 400.0);
                    frame.engine.font_system = Some(&mut renderer.font_system);
                    frame.engine.scale = scale;
                    let mut result = Vec::new();
                    for (pass, width) in [320.0, 180.0, 480.0, 320.0, 240.0].into_iter().enumerate() {
                        if pass > 0 {
                            let row_id = frame.doc.get_element_by_id("row").unwrap();
                            frame.doc.set_attribute(row_id, "style", match pass {
                                1 => "direction:rtl;gap:6.25px",
                                2 => "flex-wrap:wrap;gap:2px",
                                _ => "direction:ltr;gap:3.125px",
                            });
                            let text = frame.doc.get_element_by_id("text0").unwrap();
                            frame.set_text_content(text, "changed office אבג longer wrapping words");
                            if pass == 4 {
                                let changed = super::super::inline_layout::cache_test_font_system(true);
                                let mut face = changed.db().faces().next().unwrap().clone();
                                face.id = fontdb::ID::dummy();
                                face.families = vec![("Rune Changed Fixture".into(), fontdb::Language::English_UnitedStates)];
                                renderer.font_system.db_mut().push_face_info(face);
                                frame.doc.set_style_property(row_id, "font-family", "'Rune Changed Fixture'");
                                frame.doc.mark_font_usage_changed();
                            }
                            frame.resize(width, 400.0);
                            frame.mark_layout_dirty();
                        }
                        frame.update_frame();
                        let mut state = Vec::new();
                        geometry(&frame.doc.root, &mut state);
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (400.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list();
                        renderer.render(&mut frame.doc, &mut pixels, scale);
                        assert!(pixels.data().chunks_exact(4).any(|p| p != [255, 255, 255, 255]));
                        result.push((state, pixels.data().to_vec()));
                    }
                    (result, FLEX_COLUMN_ROW_PAIR_REUSES.with(|count| count.get()))
                });
                let (expected, _) = run(true);
                let (actual, reuses) = run(false);
                assert!(reuses > 0, "fixture must use paired sizing: DPR={scale} tiled={tiled}");
                for (pass, ((a, pixels), (b, reference_pixels))) in actual.iter().zip(&expected).enumerate() {
                    assert_eq!(a.len(), b.len());
                    for (index, (a, b)) in a.iter().zip(b).enumerate() {
                        assert_eq!(a, b, "geometry {index} pass={pass} DPR={scale} tiled={tiled}");
                    }
                    assert!(pixels == reference_pixels, "first pixel difference {:?}, pass={pass} DPR={scale} tiled={tiled}",
                        pixels.chunks_exact(4).zip(reference_pixels.chunks_exact(4)).enumerate().find(|(_, (a, b))| a != b));
                }
            }
        }
    }

    #[test]
    fn flex_column_row_pair_rejects_unproven_overflow_and_dependencies() {
        let mut doc = crate::parse_html(&source(2));
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 320.0);
        let original = crate::dom::query_selector(&doc.root, "#row").unwrap();
        for mutation in 0..7 {
            let mut row = original.clone();
            match mutation {
                0 => std::sync::Arc::make_mut(&mut row.style).layout.flex_wrap = FlexWrap::Wrap,
                1 => std::sync::Arc::make_mut(&mut row.style).layout.column_gap = CssLength::Px(-1.0),
                2 => std::sync::Arc::make_mut(&mut row.children[0].style).spacing.margin_left = CssLength::Percent(10.0),
                3 => std::sync::Arc::make_mut(&mut row.children[0].style).layout.flex_basis = CssLength::Percent(100.0),
                4 => std::sync::Arc::make_mut(&mut row.children[0].style).layout.flex_basis = CssLength::Px(f32::NAN),
                5 => std::sync::Arc::make_mut(&mut row.children[0].style).layout.subgrid_columns = true,
                _ => row.children[0].tag = "widget".into(),
            }
            engine.component_registry.register("widget", std::sync::Arc::new(|_, _| (80.0, 20.0)),
                std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
            let _pass = engine.flex_content_height_memo.begin(&engine, &row);
            assert!(!certified_row_fit_content_overflow(&engine, &row, 300.0), "mutation={mutation}");
            let expected = reference(true, || column_fit_content_width(&engine, &row, 300.0, 16.0, 16.0));
            reference(false, || {
                assert_eq!(column_fit_content_width(&engine, &row, 300.0, 16.0, 16.0).to_bits(), expected.to_bits(), "mutation={mutation}");
                assert_eq!(FLEX_COLUMN_ROW_PAIR_REUSES.with(|count| count.get()), 0);
            });
        }
    }

    #[test]
    fn flex_column_row_pair_callback_layout_sequence_retains_canonical_fallback() {
        let run = |disabled| reference(disabled, || {
            let html = source(2).replacen("<span id=text0>office ffi mixed אבג words 0</span>",
                "<widget style='display:block'></widget>", 1);
            let mut doc = crate::parse_html(&html);
            let mut engine = LayoutEngine::new();
            let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let measured = calls.clone();
            engine.component_registry.register("widget", std::sync::Arc::new(move |_, width| {
                measured.lock().unwrap().push(width.to_bits());
                (80.0, 20.0)
            }), std::sync::Arc::new(|_, _, _, _, _, _, _| {}));
            let mut states = Vec::new();
            for width in [320.0, 180.0, 480.0] {
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                engine.layout(&mut doc, width);
                geometry(&doc.root, &mut states);
            }
            let calls = calls.lock().unwrap().clone();
            assert!(!calls.is_empty(), "fixture must encounter the actual registered component");
            assert_eq!(FLEX_COLUMN_ROW_PAIR_REUSES.with(|count| count.get()), 0);
            (states, calls)
        });
        assert_eq!(run(false), run(true));
    }
}

struct RowItemSizing {
    content_w: f32,
    font_px: f32,
    root_font_px: f32,
    child_font: f32,
    intrinsic_basis: Option<CssLength>,
    basis_is_content: bool,
    transferred_main: Option<f32>,
    height_constrained_image_width: Option<f32>,
    /// An image's content size suggestion from a definite height when its
    /// own `width` or `flex-basis` kept `height_constrained_image_width` out.
    image_min_suggestion: Option<f32>,
    /// Content height of an item stretched in a definite single-line row,
    /// which is definite (Flexbox §9.8 item 1), so percentage heights in its
    /// content resolve while its max-content flex base size is measured.
    stretched_height: Option<f32>,
    /// Compat: items of a legacy `-webkit-box` have no automatic minimum
    /// size (WPT compat `webkit-box-item-shrink-001`).
    no_auto_minimum: bool,
}

/// Whether `flex-basis` names the item's own main size: `auto`, or a
/// `calc-size(auto, …)` (css-values-5 §6.2), whose basis is that `auto`.
fn flex_basis_defers_to_size(basis: &CssLength) -> bool {
    match basis {
        CssLength::CalcSize(value) => value.basis == crate::types::CalcSizeBasis::Auto,
        CssLength::Auto | CssLength::Anchor(_) => basis.is_auto(),
        _ => false,
    }
}

/// The sizing keyword an intrinsic `calc-size()` basis names; other
/// intrinsic keywords unchanged.
fn calc_size_basis_keyword(kind: CssLength) -> CssLength {
    match kind {
        CssLength::CalcSize(value) => value.intrinsic_basis().unwrap_or(CssLength::FitContent),
        kind => kind,
    }
}

/// css-values-5 §6.2: the flex base size `base`, sized for the basis
/// keyword, through a `calc-size()` on `flex-basis` (WPT
/// `calc-size-flex-basis-on-row/column`). With `own_size`, the item's own
/// intrinsic-basis `calc-size()` main size, which the base was sized as the
/// keyword of, passes it through first (a row's measurement does not apply
/// it; a column's layout measurement already has). A `stretch` basis is the
/// item's stretch-fit size, `stretch_size`. Content-box px throughout.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn calc_size_flex_base(engine: &LayoutEngine, child: &WebCore, is_row: bool, own_size: bool, base: f32,
    stretch_size: Option<f32>, irb: &ResolvedBox, container_main: f32, child_font: f32, root_font_px: f32) -> f32 {
    let (main, inner) = if is_row { (&child.style.box_.width, irb.inner_h_space()) }
        else { (&child.style.box_.height, irb.inner_v_space()) };
    let basis = &child.style.layout.flex_basis;
    let mut size = base;
    if own_size && flex_basis_defers_to_size(basis) && main.intrinsic().is_some() {
        size = super::calc_size_through(engine, main, &child.style, size, inner, container_main, child_font,
            root_font_px);
    }
    if let CssLength::CalcSize(value) = basis {
        if value.basis == crate::types::CalcSizeBasis::Stretch && let Some(stretch) = stretch_size {
            size = stretch;
        }
        size = super::calc_size_through(engine, basis, &child.style, size, inner, container_main, child_font,
            root_font_px);
    }
    size
}

// The immutable item borrow ends with this function, before any item layout.
fn measure_row_item_main_sizes(
    engine: &LayoutEngine, child: &WebCore, irb: &ResolvedBox, input: RowItemSizing,
) -> (f32, f32, f32) {
    let RowItemSizing { content_w, font_px, root_font_px, child_font,
        intrinsic_basis, basis_is_content, transferred_main, height_constrained_image_width,
        image_min_suggestion, stretched_height, no_auto_minimum } = input;
    let eligible = engine.flex_content_height_memo.0.borrow().as_ref()
        .is_some_and(|memo| memo.eligible.contains(&child.node_id));
    let reuse_content_min_width = eligible && intrinsic_basis.as_ref()
        .is_some_and(|kind| !matches!(kind, CssLength::MaxContent));
    #[cfg(test)]
    let reuse_content_min_width = reuse_content_min_width
        && !CONTENT_MIN_WIDTH_REUSE_DISABLED.with(|disabled| disabled.get());
    let reuse_max_width = eligible && child.style.box_.min_width == child.style.box_.max_width;
    #[cfg(test)]
    let reuse_max_width = reuse_max_width
        && !FLEX_WIDTH_LIMIT_REUSE_DISABLED.with(|disabled| disabled.get());

    let bb_main = if child.style.box_.box_sizing == BoxSizing::BorderBox {
        irb.padding_left + irb.padding_right + irb.border_left + irb.border_right
    } else { 0.0 };
    let specified_minimum_cap = (child.style.box_.min_width.is_auto()
        && !child.style.box_.width.is_auto()
        && child.style.box_.width.intrinsic().is_none()).then(|| {
            (engine.res_len(&child.style.box_.width, child_font, content_w, root_font_px) - bb_main).max(0.0)
        });
    let definite_maximum = (!child.style.box_.max_width.is_auto() && !child.style.box_.max_width.is_none()
        && child.style.box_.max_width.intrinsic().is_none()).then(|| {
            (engine.res_len(&child.style.box_.max_width, child_font, content_w, root_font_px) - bb_main).max(0.0)
        });
    // Resolve only scalar inputs, once. A zero cap annihilates both content and
    // ratio suggestions, even for shrinkable items. Excluding that request
    // before memo admission also avoids a now-unused subtree prewalk.
    let zero_auto_minimum = no_auto_minimum || (eligible
        && (specified_minimum_cap == Some(0.0) || definite_maximum == Some(0.0)));
    #[cfg(test)]
    let zero_auto_minimum = zero_auto_minimum
        && !FLEX_ZERO_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.get());

    let basis_queries = if let Some(kind) = &intrinsic_basis {
        if matches!(kind, CssLength::MinContent | CssLength::MaxContent) { 1 } else { 2 }
    } else if height_constrained_image_width.is_some() {
        0
    } else if basis_is_content {
        1
    } else if !child.style.layout.flex_basis.is_auto()
        || !child.style.box_.width.is_auto() || transferred_main.is_some()
    { 0 } else { 1 };
    let max_query = child.style.box_.max_width.intrinsic().is_some();
    let min_query = if child.style.box_.min_width.intrinsic().is_some() {
        !(max_query && reuse_max_width)
    } else {
        child.style.box_.min_width.is_auto() && matches!(child.style.box_.overflow_x, Overflow::Visible | Overflow::Clip)
            && height_constrained_image_width.is_none() && !reuse_content_min_width
            && !zero_auto_minimum
    };
    // Admission is constant-time. The existing pass eligibility excludes
    // callback/subgrid subtrees; a single scalar or a leaf needs no prewalk.
    let use_memo = eligible && !child.effective_children().is_empty()
        && basis_queries + usize::from(max_query) + usize::from(min_query) >= 2;
    #[cfg(test)]
    let use_memo = use_memo && !FLEX_ROW_SIZING_MEMO_DISABLED.with(|disabled| disabled.get());
    let _measurements = use_memo.then(|| {
        #[cfg(test)]
        if !engine.intrinsic_measurement_memo.is_active() {
            FLEX_ROW_SIZING_PREWALKS.with(|count| count.set(count.get() + 1));
        }
        engine.intrinsic_measurement_memo.begin(engine, child)
    });

    let basis_needs_max = intrinsic_basis.as_ref()
        .map_or(basis_queries > 0, |kind| !matches!(kind, CssLength::MinContent));
    if use_memo && basis_needs_max && min_query && child.style.layout.flex_shrink != 0.0 {
        if let Some(sizes) = engine.nowrap_flex_intrinsic_sizes(child, font_px, root_font_px,
            false, None, super::IntrinsicHeightBasis::default()) {
            // Admission requires an automatic preferred width, so honoring it
            // cannot change the maximum used by an automatic flex basis.
            let key = super::intrinsic_measurement::IntrinsicKey::new(engine, child,
                font_px, root_font_px, true, None, super::IntrinsicHeightBasis::default());
            engine.intrinsic_measurement_memo.insert_scalar(key,
                super::intrinsic_measurement::IntrinsicKind::Maximum, sizes.max_content);
        }
    }

    // Both the max-content base size and the content size suggestion see the
    // stretched height (WPT `flex-item-percentage-height-img-001`: a canvas
    // with `height:100%` in a `flex-basis:0` item is 200px wide, not its
    // natural 400px). Measured once, on first use.
    let stretched = std::cell::OnceCell::new();
    let stretched_sizes = || stretched_height.map(|height| *stretched.get_or_init(|| {
        let _profile = crate::profile::span(crate::profile::Phase::LayoutIntrinsic);
        engine.intrinsic_sizes_with_stretched_height(child, font_px, root_font_px, None, height)
    }));
    let mut measured_content_min_width = None;
    let basis_main = if let Some(kind) = intrinsic_basis {
        match kind {
            CssLength::MinContent => {
                let width = measure_content_min_width(engine, child, font_px, root_font_px);
                measured_content_min_width = reuse_content_min_width.then_some(width);
                width
            }
            CssLength::MaxContent if !inline_axis_is_horizontal(child.style.text.writing_mode)
                && !flex_basis_defers_to_size(&child.style.layout.flex_basis)
                && stretched_height.is_some() =>
            {
                // An explicit basis replaces the item's preferred width.
                engine.max_content_width_inner(child, font_px, root_font_px, false, None,
                    super::IntrinsicHeightBasis { containing: None, forced_content: stretched_height })
            }
            CssLength::MaxContent => stretched_sizes().map(|sizes| sizes.max_content)
                .unwrap_or_else(|| measure_flex_max_width(engine, child, font_px, root_font_px, true)),
            // The cross size determines the orthogonal item's wrap and
            // both physical width contributions. Keep that same basis
            // when fitting the item between its min and max widths.
            CssLength::FitContent if !inline_axis_is_horizontal(child.style.text.writing_mode)
                && stretched_height.is_some() =>
            {
                let sizes = stretched_sizes().unwrap();
                measured_content_min_width = reuse_content_min_width.then_some(sizes.min_content);
                sizes.max_content.min((content_w - irb.h_space()).max(0.0)).max(sizes.min_content)
            }
            _ => {
                let mn = measure_content_min_width(engine, child, font_px, root_font_px);
                measured_content_min_width = reuse_content_min_width.then_some(mn);
                let mx = measure_flex_max_width(engine, child, font_px, root_font_px, true);
                mx.min((content_w - irb.h_space()).max(0.0)).max(mn)
            }
        }
    } else if let Some(width) = height_constrained_image_width {
        // A stretched canvas under `flex-basis: content` sizes from the
        // transferred height too (Chrome 154; WPT `flexbox-flex-basis-content-001a`).
        width
    } else if basis_is_content {
        measure_flex_max_width(engine, child, font_px, root_font_px, true)
    } else if !child.style.layout.flex_basis.is_auto() {
        let raw = engine.res_len(&child.style.layout.flex_basis, child_font, content_w, root_font_px);
        if child.style.box_.box_sizing == BoxSizing::BorderBox {
            (raw - irb.border_left - irb.border_right - irb.padding_left - irb.padding_right).max(0.0)
        } else { raw.max(0.0) }
    } else if !child.style.box_.width.is_auto() {
        let raw = engine.res_len(&child.style.box_.width, child_font, content_w, root_font_px);
        if child.style.box_.box_sizing == BoxSizing::BorderBox {
            (raw - irb.border_left - irb.border_right - irb.padding_left - irb.padding_right).max(0.0)
        } else { raw.max(0.0) }
    } else if let Some(transferred) = transferred_main {
        transferred
    } else if let Some(sizes) = stretched_sizes() {
        sizes.max_content
    } else if let Some(natural) = unclamped_image_max_content_width(engine, child) {
        natural
    } else {
        let _profile = crate::profile::span(crate::profile::Phase::LayoutIntrinsic);
        measure_flex_max_width(engine, child, font_px, root_font_px, false)
    };
    let basis_main = if matches!(child.style.layout.flex_basis, CssLength::CalcSize(_))
        || matches!(child.style.box_.width, CssLength::CalcSize(_)) {
        calc_size_flex_base(engine, child, true, true, basis_main, Some((content_w - irb.h_space()).max(0.0)),
            irb, content_w, child_font, root_font_px)
    } else { basis_main };
    let mut measured_max_width = None;
    let max_main = if let Some(maximum) = definite_maximum {
        maximum
    } else if child.style.box_.max_width.intrinsic().is_some()
        || (!child.style.box_.max_width.is_none() && !child.style.box_.max_width.is_auto())
    {
        measured_max_width = measure_flex_width_limit(
            engine, child, &child.style.box_.max_width, content_w, child_font, root_font_px,
        );
        measured_max_width.unwrap_or_else(|| {
            (engine.res_len(&child.style.box_.max_width, child_font, content_w, root_font_px) - bb_main).max(0.0)
        })
    } else { f32::MAX };
    let automatic_minimum_cap = specified_minimum_cap.unwrap_or(f32::MAX).min(max_main);
    // With no shrinking, a minimum bounded by the flex base cannot change the
    // hypothetical size, wrapping, freezing, or the final size. Keep basis and
    // maximum queries intact; only the otherwise-unused content suggestion is
    // elided. Pass eligibility retains callback/subgrid evaluation semantics.
    // A `calc-size()` minimum can exceed the base, so it is never inert.
    let inert_auto_minimum = eligible && child.style.layout.flex_shrink == 0.0
        && !matches!(child.style.box_.min_width, CssLength::CalcSize(_))
        && child.style.layout.flex_grow >= 0.0 && basis_main.is_finite()
        && automatic_minimum_cap.is_finite() && automatic_minimum_cap <= basis_main;
    #[cfg(test)]
    let inert_auto_minimum = inert_auto_minimum
        && !FLEX_INERT_ROW_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.get());
    let min_main = if child.style.box_.min_width.intrinsic().is_some() || !child.style.box_.min_width.is_auto() {
        // Only the limits share child_font/available width; the basis can differ.
        measured_max_width.filter(|_| reuse_max_width)
            .or_else(|| measure_flex_width_limit(
                engine, child, &child.style.box_.min_width, content_w, child_font, root_font_px,
            )).unwrap_or_else(|| {
                (engine.res_len(&child.style.box_.min_width, child_font, content_w, root_font_px) - bb_main).max(0.0)
            })
    } else {
        let automatic = if !matches!(child.style.box_.overflow_x, Overflow::Visible | Overflow::Clip) {
            0.0
        } else if zero_auto_minimum || inert_auto_minimum {
            0.0
        } else {
            let mut minimum = height_constrained_image_width.or(image_min_suggestion).unwrap_or_else(|| {
                measured_content_min_width.unwrap_or_else(|| {
                    if let Some(height) = stretched_height
                        && matches!(child.used_display(), Display::Table | Display::InlineTable)
                        && !inline_axis_is_horizontal(child.style.text.writing_mode)
                    {
                        // Measure the vertical table's content at the row's
                        // inline size. Its preferred width caps this minimum below.
                        engine.min_content_width_inner(child, font_px, root_font_px, false, None,
                            super::IntrinsicHeightBasis { containing: None, forced_content: Some(height) })
                    } else {
                        stretched_sizes().map(|sizes| sizes.min_content)
                            .unwrap_or_else(|| measure_content_min_width(engine, child, font_px, root_font_px))
                    }
                })
            });
            if let Some(transferred) = transferred_main {
                minimum = if child.is_image_element() { minimum.min(transferred) } else { minimum.max(transferred) };
            }
            if let Some(specified) = specified_minimum_cap {
                minimum = minimum.min(specified);
            }
            minimum.min(max_main).max(0.0)
        };
        // css-values-5 §6.2: `min-width: calc-size(auto, …)` passes the
        // automatic minimum through (WPT `calc-size-flex-001…003`, `-009`).
        if let CssLength::CalcSize(_) = &child.style.box_.min_width {
            super::calc_size_through(engine, &child.style.box_.min_width, &child.style, automatic,
                irb.inner_h_space(), content_w, child_font, root_font_px)
        } else { automatic }
    };
    (basis_main, min_main, max_main)
}

#[derive(Clone, PartialEq, Eq)]
struct ContentHeightContext {
    lengths: [u32; 17],
    query: [Option<u32>; 4],
    query_vertical: bool,
}

#[derive(PartialEq)]
struct ContentHeightCapture {
    display: Display,
    position: Position,
    positioned_cb: bool,
    fixed_cb: bool,
    visibility: ContentVisibility,
    parent: Option<(u32, bool, usize)>,
    children: usize,
    shadow_children: usize,
}

impl ContentHeightCapture {
    fn new(node: &WebCore, parent: Option<(u32, bool, usize)>) -> Self {
        Self {
            display: node.used_display(), position: node.style.box_.position,
            positioned_cb: super::establishes_positioned_containing_block(node),
            fixed_cb: super::establishes_fixed_positioned_containing_block(node),
            visibility: node.style.box_.content_visibility, parent,
            children: node.children.len(),
            shadow_children: node.shadow_root.as_ref().map_or(0, |shadow| shadow.children.len()),
        }
    }
}

struct ContentHeightEntry {
    context: ContentHeightContext,
    source: Arc<ContentHeightSource>,
    height: f32,
    translation_admitted: bool,
}

struct ContentHeightSource {
    tag: String,
    style: Arc<ComputedStyle>,
    attributes: crate::dom::attrs::AttrMap,
    text: String,
    value: Option<String>,
    state: [bool; 5],
    dimensions: Option<[u32; 2]>,
    children: Vec<u32>,
}

impl ContentHeightSource {
    fn matches(&self, engine: &LayoutEngine, node: &WebCore) -> bool {
        #[cfg(test)]
        CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.set(count.get() + 1));
        self.tag == node.tag
            && (Arc::ptr_eq(&self.style, &node.style) || self.style.as_ref() == node.style.as_ref())
            && self.attributes == node.attributes && self.text == node.text
            && self.value == node.value_state
            && self.state == [node.checkedness, node.selectedness,
                node.dirty_checked, node.dirty_selectedness, node.dirty_value]
            && self.dimensions == ContentHeightMemo::dimensions(engine, node)
            && self.children.iter().copied().eq(node.children.iter().map(|child| child.node_id))
    }

    fn capture(engine: &LayoutEngine, node: &WebCore) -> Arc<Self> {
        #[cfg(test)]
        {
            CONTENT_HEIGHT_SOURCE_SNAPSHOTS.with(|count| count.set(count.get() + 1));
            CONTENT_HEIGHT_SOURCE_COPIED_BYTES.with(|count| count.set(count.get()
                + node.tag.len() + node.text.len() + node.value_state.as_ref().map_or(0, String::len)
                + node.children.len() * std::mem::size_of::<u32>()));
        }
        Arc::new(Self {
            tag: node.tag.clone(), style: node.style.clone(), attributes: node.attributes.clone(),
            text: node.text.clone(), value: node.value_state.clone(),
            state: [node.checkedness, node.selectedness,
                node.dirty_checked, node.dirty_selectedness, node.dirty_value],
            dimensions: ContentHeightMemo::dimensions(engine, node),
            children: node.children.iter().map(|child| child.node_id).collect(),
        })
    }
}

#[derive(Default)]
struct ContentHeightMemoState {
    eligible: HashSet<u32>,
    positioning_independent: HashSet<u32>,
    captures: HashMap<u32, ContentHeightCapture>,
    entries: HashMap<u32, Vec<ContentHeightEntry>>,
    count: usize,
}

/// Numeric measurements only, owned by one geometry pass. No geometry or
/// pointers survive the pass; callbacks/subgrids retain the uncached path.
#[derive(Default)]
pub(super) struct ContentHeightMemo(
    RefCell<Option<ContentHeightMemoState>>,
    #[cfg(test)] std::cell::Cell<bool>,
    #[cfg(test)] std::cell::Cell<bool>,
);

pub(super) struct ContentHeightMemoScope<'a> {
    memo: &'a ContentHeightMemo,
}

impl Drop for ContentHeightMemoScope<'_> {
    fn drop(&mut self) {
        *self.memo.0.borrow_mut() = None;
    }
}

impl ContentHeightMemo {
    pub(super) fn is_eligible(&self, node_id: u32) -> bool {
        self.0.borrow().as_ref().is_some_and(|memo| memo.eligible.contains(&node_id))
    }

    pub(super) fn begin<'a>(&'a self, engine: &LayoutEngine, root: &WebCore)
        -> ContentHeightMemoScope<'a> {
        self.begin_scoped(engine, root, false)
    }

    pub(super) fn begin_document_pass<'a>(&'a self, engine: &LayoutEngine, root: &WebCore)
        -> ContentHeightMemoScope<'a> {
        #[cfg(test)]
        if CONTENT_HEIGHT_DOCUMENT_PASS_REFERENCE.with(|flag| flag.get()) {
            return self.begin(engine, root);
        }
        self.begin_scoped(engine, root, true)
    }

    fn begin_scoped<'a>(&'a self, engine: &LayoutEngine, root: &WebCore, document_pass: bool)
        -> ContentHeightMemoScope<'a> {
        fn capture(node: &WebCore, state: &mut ContentHeightMemoState,
            parent: Option<(u32, bool, usize)>) {
            if node.node_id != 0 && state.captures.len() < MAX_CONTENT_HEIGHT_CAPTURE_NODES {
                state.captures.insert(node.node_id, ContentHeightCapture::new(node, parent));
                #[cfg(test)]
                CONTENT_HEIGHT_MEMO_PREPARATION.with(|counts| {
                    let mut value = counts.get(); value[1] += 1; counts.set(value);
                });
            }
        }
        fn collect(engine: &LayoutEngine, node: &WebCore, state: &mut ContentHeightMemoState,
            parent: Option<(u32, bool, usize)>, document_pass: bool, flex_scope: bool) -> (bool, bool, bool) {
            #[cfg(test)]
            CONTENT_HEIGHT_MEMO_PREPARATION.with(|counts| {
                let mut value = counts.get(); value[0] += 1; counts.set(value);
            });
            let mut has_flex = matches!(node.used_display(), Display::Flex | Display::InlineFlex);
            let consumer_scope = !document_pass || flex_scope || has_flex;
            if consumer_scope { capture(node, state, parent); }
            let mut excluded = engine.component_registry.get_component(&node.tag).is_some()
                || engine.component_registry.map.contains_key(&node.tag)
                || node.style.layout.subgrid_columns || node.style.layout.subgrid_rows;
            let mut positioned = matches!(node.style.box_.position,
                Position::Absolute | Position::Fixed | Position::Sticky);
            for (index, child) in node.children.iter().enumerate() {
                let (child_excluded, child_positioned, child_flex) = collect(engine, child, state,
                    Some((node.node_id, false, index)), document_pass, consumer_scope);
                excluded |= child_excluded;
                positioned |= child_positioned;
                has_flex |= child_flex;
            }
            if let Some(shadow) = &node.shadow_root {
                for (index, child) in shadow.children.iter().enumerate() {
                    let (child_excluded, child_positioned, child_flex) = collect(engine, child, state,
                        Some((node.node_id, true, index)), document_pass, consumer_scope);
                    excluded |= child_excluded;
                    positioned |= child_positioned;
                    has_flex |= child_flex;
                }
            }
            // Preserve island ancestor structure without admitting unrelated
            // siblings or ancestors as new numeric/geometry-reuse consumers.
            if !consumer_scope && has_flex { capture(node, state, parent); }
            if consumer_scope && !excluded && node.node_id != 0 {
                state.eligible.insert(node.node_id);
                #[cfg(test)]
                CONTENT_HEIGHT_MEMO_PREPARATION.with(|counts| {
                    let mut value = counts.get(); value[2] += 1; counts.set(value);
                });
                if !positioned {
                    state.positioning_independent.insert(node.node_id);
                    #[cfg(test)]
                    CONTENT_HEIGHT_MEMO_PREPARATION.with(|counts| {
                        let mut value = counts.get(); value[3] += 1; counts.set(value);
                    });
                }
            }
            (excluded, positioned, has_flex)
        }
        let mut state = ContentHeightMemoState::default();
        collect(engine, root, &mut state, None, document_pass, false);
        // A reentrant geometry pass also discards the outer memo. On exit it
        // leaves reuse disabled rather than restoring potentially stale data.
        let _ = self.0.replace(Some(state));
        ContentHeightMemoScope { memo: self }
    }

    fn context(engine: &LayoutEngine, width: f32, x: f32, y: f32,
        font: f32, root_font: f32) -> ContentHeightContext {
        let pos = engine.pos_cb.get();
        let fixed = engine.fixed_cb.get();
        let query = engine.query_container_sizes.get();
        ContentHeightContext {
            lengths: [width, x, y, font, root_font, engine.viewport_w, engine.viewport_h,
                engine.scale, engine.progressive_cutoff.get(), pos.x, pos.y, pos.w, pos.h,
                fixed.x, fixed.y, fixed.w, fixed.h].map(f32::to_bits),
            query: [query.width, query.height, query.inline, query.block]
                .map(|value| value.map(f32::to_bits)),
            query_vertical: query.fallback_vertical,
        }
    }

    fn dimensions(engine: &LayoutEngine, node: &WebCore) -> Option<[u32; 2]> {
        engine.intrinsic_dimensions(node).map(|(w, h)| [w.to_bits(), h.to_bits()])
    }

    fn translation_invariant(engine: &LayoutEngine, state: &ContentHeightMemoState,
        node: &WebCore, context: &ContentHeightContext) -> bool {
        if context.lengths[8] != 0.0_f32.to_bits()
            || engine.used_border_widths.get().is_some()
            || node.layout.layout_dirty || node.has_dirty_layout_descendant
            || node.has_dirty_descendant
            || matches!(node.style.box_.position, Position::Absolute | Position::Fixed | Position::Sticky)
            || node.style.box_.content_visibility != ContentVisibility::Visible
            || node.style.layout.subgrid_columns || node.style.layout.subgrid_rows
            || !state.captures.contains_key(&node.node_id) { return false; }
        fn visit(engine: &LayoutEngine, state: &ContentHeightMemoState, node: &WebCore,
            parent: Option<(u32, bool, usize)>, positioned: bool, fixed: bool,
            hidden: bool) -> bool {
            #[cfg(test)]
            CONTENT_HEIGHT_CAPTURE_VISITS.with(|count| count.set(count.get() + 1));
            let Some(capture) = state.captures.get(&node.node_id) else { return false; };
            if *capture != ContentHeightCapture::new(node, parent)
                || engine.component_registry.get_component(&node.tag).is_some()
                || engine.component_registry.map.contains_key(&node.tag)
                || node.style.layout.subgrid_columns || node.style.layout.subgrid_rows
                || node.style.box_.content_visibility != ContentVisibility::Visible
                || node.style.box_.position == Position::Sticky { return false; }
            let hidden = hidden || capture.display == Display::None;
            if !hidden && (node.layout.layout_dirty || node.has_dirty_layout_descendant
                || node.has_dirty_descendant) { return false; }
            if !hidden && ((capture.position == Position::Absolute && !positioned)
                || (capture.position == Position::Fixed && !fixed)) { return false; }
            // A positioned box's own containing block is established by an
            // ancestor, not by itself. Contents wrappers generate no CB box.
            let boxed = !hidden && capture.display != Display::Contents;
            let positioned = positioned || (boxed && capture.positioned_cb);
            let fixed = fixed || (boxed && capture.fixed_cb);
            node.children.iter().enumerate().all(|(index, child)| visit(engine, state, child,
                Some((node.node_id, false, index)), positioned, fixed, hidden))
                && node.shadow_root.as_ref().is_none_or(|shadow| {
                    shadow.children.iter().enumerate().all(|(index, child)| visit(engine, state, child,
                        Some((node.node_id, true, index)), positioned, fixed, hidden))
                })
        }
        let parent = state.captures.get(&node.node_id).and_then(|capture| capture.parent);
        visit(engine, state, node, parent, false, false, false)
    }

    fn context_key(&self, state: &ContentHeightMemoState, node: &WebCore,
        context: &ContentHeightContext) -> ContentHeightContext {
        let mut key = context.clone();
        #[cfg(test)]
        if self.2.get() { return key; }
        if state.positioning_independent.contains(&node.node_id)
            && !matches!(node.style.box_.position, Position::Absolute | Position::Fixed | Position::Sticky)
        {
            // Only positioned layout reads these inherited rectangles. Keep
            // the actual content origin and every sizing/font/query input.
            key.lengths[9..].fill(0);
        }
        key
    }

    fn translated_context(context: &ContentHeightContext) -> ContentHeightContext {
        let mut key = context.clone();
        key.lengths[1..3].fill(0);
        key.lengths[9..].fill(0);
        key
    }

    fn get(&self, engine: &LayoutEngine, node: &WebCore, context: &ContentHeightContext) -> Option<f32> {
        #[cfg(test)]
        if self.1.get() { return None; }
        let mut state = self.0.borrow_mut();
        let state = state.as_mut()?;
        if !state.eligible.contains(&node.node_id) { return None; }
        if node.has_dirty_layout_descendant || node.has_dirty_descendant {
            if let Some(entries) = state.entries.remove(&node.node_id) {
                state.count -= entries.len();
                // A changed subtree may have acquired positioned descendants.
                state.positioning_independent.remove(&node.node_id);
            }
            return None;
        }
        if state.entries.get(&node.node_id).is_none_or(Vec::is_empty) { return None; }
        if node.layout.layout_dirty {
            for entry in state.entries.get_mut(&node.node_id)? {
                entry.translation_admitted = false;
            }
        }
        let key = self.context_key(state, node, context);
        let entries = state.entries.get(&node.node_id)?;
        if let Some(entry) = entries.iter().find(|entry| entry.context == key) {
            return entry.source.matches(engine, node).then_some(entry.height);
        }
        #[cfg(test)]
        if self.2.get() { return None; }
        let translated = Self::translated_context(&key);
        if !entries.iter().any(|entry| entry.translation_admitted
            && Self::translated_context(&entry.context) == translated) { return None; }
        if !Self::translation_invariant(engine, state, node, context) {
            // Revoke only the extra origin-reuse path. Temporary root dirtiness
            // must not evict the established exact-context numeric measurement.
            for entry in state.entries.get_mut(&node.node_id)? {
                entry.translation_admitted = false;
            }
            return None;
        }
        let mut seen = [std::ptr::null(); MAX_CONTENT_HEIGHT_CONTEXTS];
        let mut seen_count = 0;
        state.entries.get(&node.node_id)?.iter().find_map(|entry| {
            if !entry.translation_admitted
                || Self::translated_context(&entry.context) != translated { return None; }
            let pointer = Arc::as_ptr(&entry.source);
            let duplicate = seen[..seen_count].contains(&pointer);
            #[cfg(test)]
            let duplicate = duplicate
                && !CONTENT_HEIGHT_SOURCE_DEDUP_DISABLED.with(|disabled| disabled.get());
            if duplicate { return None; }
            seen[seen_count] = pointer;
            seen_count += 1;
            entry.source.matches(engine, node).then_some(entry.height)
        })
    }

    fn insert(&self, engine: &LayoutEngine, node: &WebCore, context: ContentHeightContext, height: f32) {
        #[cfg(test)]
        if self.1.get() { return; }
        let mut state = self.0.borrow_mut();
        let Some(state) = state.as_mut() else { return; };
        if !state.eligible.contains(&node.node_id) || !height.is_finite()
            || node.children.len() > 1024
            || node.has_dirty_layout_descendant || node.has_dirty_descendant { return; }
        if state.count >= MAX_CONTENT_HEIGHT_MEMO_ENTRIES
            && !state.entries.contains_key(&node.node_id) {
            return;
        }
        // Rejected measurements need no attribute scan; retain all admission
        // checks before touching an existing entry or its eviction order.
        // Sources are shared only within this node's bounded contexts. Distinct
        // retained versions keep the old lookup/reversion and eviction semantics.
        let mut seen = [std::ptr::null(); MAX_CONTENT_HEIGHT_CONTEXTS];
        let mut seen_count = 0;
        let source = state.entries.get(&node.node_id).and_then(|entries| {
            entries.iter().find_map(|entry| {
                let pointer = Arc::as_ptr(&entry.source);
                if seen[..seen_count].contains(&pointer) { return None; }
                seen[seen_count] = pointer;
                seen_count += 1;
                entry.source.matches(engine, node).then(|| entry.source.clone())
            })
        });
        if source.is_none() {
            let input_bytes = node.text.len() + node.value_state.as_ref().map_or(0, String::len)
                + node.attributes.iter().map(|(key, value)| {
                    #[cfg(test)]
                    CONTENT_HEIGHT_ATTRIBUTE_SCANS.with(|count| count.set(count.get() + 1));
                    key.len() + value.len()
                }).sum::<usize>();
            if input_bytes > MAX_CONTENT_HEIGHT_INPUT_BYTES { return; }
        }
        let translation_admitted = Self::translation_invariant(engine, state, node, &context);
        let context = self.context_key(state, node, &context);
        let entries = state.entries.entry(node.node_id).or_default();
        if let Some(index) = entries.iter().position(|entry| entry.context == context) {
            entries.remove(index);
            state.count -= 1;
        }
        if entries.len() == MAX_CONTENT_HEIGHT_CONTEXTS {
            entries.remove(0);
            state.count -= 1;
        }
        if state.count == MAX_CONTENT_HEIGHT_MEMO_ENTRIES { return; }
        entries.push(ContentHeightEntry {
            context, source: source.unwrap_or_else(|| ContentHeightSource::capture(engine, node)), height,
            translation_admitted,
        });
        state.count += 1;
    }
}

/// Resolve a child by path through `display: contents` wrappers.
// Paths are collected through `effective_children()` at every display:contents
// depth, so dereference them in the same coordinate space.
enum FlexChildPath {
    Direct([usize; 1]),
    Nested(Vec<usize>),
}

impl FlexChildPath {
    fn new(path: &[usize]) -> Self {
        let direct = path.len() == 1;
        #[cfg(test)]
        let direct = direct && !FLEX_INLINE_PATHS_DISABLED.with(|disabled| disabled.get());
        if direct {
            Self::Direct([path[0]])
        } else {
            #[cfg(test)]
            FLEX_PATH_HEAP_COPIES.with(|count| count.set(count.get() + 1));
            Self::Nested(path.to_vec())
        }
    }

    fn as_slice(&self) -> &[usize] {
        match self {
            Self::Direct(path) => path,
            Self::Nested(path) => path,
        }
    }
}

fn child_ref<'a>(node: &'a WebCore, path: &FlexChildPath) -> &'a WebCore {
    let mut n = node;
    for &i in path.as_slice() {
        #[cfg(test)]
        FLEX_PATH_STEPS.with(|count| count.set(count.get() + 1));
        n = &n.effective_children()[i];
    }
    n
}
fn child_mut<'a>(node: &'a mut WebCore, path: &FlexChildPath) -> &'a mut WebCore {
    let mut n = node;
    for &i in path.as_slice() {
        #[cfg(test)]
        FLEX_PATH_STEPS.with(|count| count.set(count.get() + 1));
        n = &mut n.effective_children_mut()[i];
    }
    n
}

#[cfg(test)]
mod positioned_path_reuse_tests {
    use super::*;

    thread_local! {
        static BASELINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        // [effective-child visits, all collections, late collections].
        static WORK: std::cell::Cell<Option<[usize; 3]>> = const { std::cell::Cell::new(None) };
    }
    pub(super) fn baseline_enabled() -> bool { BASELINE.with(|flag| flag.get()) }
    fn record(index: usize) {
        WORK.with(|work| {
            if let Some(mut counts) = work.get() { counts[index] += 1; work.set(Some(counts)); }
        });
    }
    pub(super) fn record_collection(positioned: bool) { record(if positioned { 2 } else { 1 }); }
    pub(super) fn record_visit() { record(0); }
    struct Scope(bool, Option<[usize; 3]>);
    impl Scope {
        fn enter(old: bool) -> Self {
            Self(BASELINE.with(|flag| flag.replace(old)), WORK.with(|work| work.replace(Some([0; 3]))))
        }
    }
    impl Drop for Scope {
        fn drop(&mut self) {
            BASELINE.with(|flag| flag.set(self.0)); WORK.with(|work| work.set(self.1));
        }
    }

    fn compare(actual: &WebCore, expected: &WebCore) {
        assert_eq!((&actual.tag, &actual.text, actual.node_id, &actual.style),
            (&expected.tag, &expected.text, expected.node_id, &expected.style));
        assert_eq!(format!("{:?}", actual.layout), format!("{:?}", expected.layout),
            "{} #{}", actual.tag, actual.node_id);
        assert_eq!(actual.children.len(), expected.children.len());
        for (actual, expected) in actual.children.iter().zip(&expected.children) { compare(actual, expected); }
        match (&actual.shadow_root, &expected.shadow_root) {
            (Some(actual), Some(expected)) => {
                assert_eq!(actual.children.len(), expected.children.len());
                for (actual, expected) in actual.children.iter().zip(&expected.children) { compare(actual, expected); }
            }
            (None, None) => {}
            _ => panic!("shadow topology changed"),
        }
    }

    #[test]
    fn flex_positioned_path_reuse_halves_visits_and_moves_nested_paths() {
        for (count, positioned) in [(0, false), (0, true), (128, false), (128, true)] {
            let mut seed = WebCore::new("div");
            let style = Arc::make_mut(&mut seed.style);
            style.box_.display = Display::Flex; style.box_.width = CssLength::Px(320.0);
            style.box_.height = CssLength::Px(80.0); style.box_.position = Position::Relative;
            for _ in 0..count {
                let mut child = WebCore::new("div");
                let style = Arc::make_mut(&mut child.style);
                style.box_.width = CssLength::Px(2.0); style.box_.height = CssLength::Px(5.0);
                style.layout.flex_shrink = 0.0; style.box_.min_width = CssLength::Px(0.0);
                seed.children.push(child);
            }
            let mut contents = WebCore::new("span");
            Arc::make_mut(&mut contents.style).box_.display = Display::Contents;
            for (position, display) in [(Position::Absolute, Display::Block),
                (Position::Fixed, Display::Block), (Position::Absolute, Display::None)] {
                let mut child = WebCore::new("div");
                let style = Arc::make_mut(&mut child.style);
                style.box_.position = position; style.box_.display = display;
                style.box_.width = CssLength::Px(10.0); style.box_.height = CssLength::Px(8.0);
                contents.children.push(child);
            }
            if positioned { seed.children.push(contents); }
            let run = |old| {
                let _scope = Scope::enter(old);
                FLEX_PATH_HEAP_COPIES.with(|copies| copies.set(0));
                let mut node = seed.clone();
                let engine = LayoutEngine::new();
                engine.layout_box(&mut node, &Constraints::new(320.0, 0.0, 0.0, 16.0, 16.0));
                (node, WORK.with(|work| work.get().unwrap()), FLEX_PATH_HEAP_COPIES.with(|copies| copies.get()))
            };
            let expected = run(true);
            let actual = run(false);
            compare(&actual.0, &expected.0);
            let visits = count + if positioned { 4 } else { 0 };
            assert_eq!(actual.1, [visits, 1, 0]);
            assert_eq!(expected.1, [2 * visits, 1, 1]);
            assert_eq!(actual.2, if positioned { 3 } else { 0 });
            assert_eq!(expected.2, if positioned { 6 } else { 0 });
        }
    }

    fn source(writing: &str, direction: &str) -> String {
        format!("<style>html{{scrollbar-width:none}}body{{margin:0;font:16px/20px 'Rune Cache Fixture'}}\
            #host{{display:flex;position:relative;width:65%;max-width:220px;height:150px;padding:7px;border:2px solid;\
            writing-mode:{writing};flex-direction:{direction};flex-wrap:wrap;justify-content:center;align-items:center}}\
            .contents{{display:contents}}.flow{{width:40px;height:25px;flex:none}}\
            .abs{{position:absolute;width:19px;height:13px;margin:3px}}\
            .fixed{{position:fixed;left:4px;top:5px;width:9px;height:11px}}\
            #hidden{{display:none}}#inset{{left:6px;bottom:3px}}</style>\
            <div id=host><span class=contents><div class=flow>flow</div>\
            <span class=contents><b id=moving class=abs>abs</b><i id=hidden class=abs></i>\
            <i id=inset class=abs></i><i class=fixed></i></span></span><widget></widget></div>")
    }

    struct Probe(Arc<std::sync::Mutex<Vec<u32>>>);
    impl Component for Probe {
        fn measure(&self, _: &WebCore, width: f32) -> (f32, f32) {
            self.0.lock().unwrap().push(width.to_bits()); (23.0, 17.0)
        }
        fn paint(&self, _: &WebCore, _: &mut tiny_skia::Pixmap,
            _: f32, _: f32, _: f32, _: f32, _: f32) {}
    }

    fn run(renderer: &mut crate::Renderer, seed: &Document, old: bool, scale: f32, tiled: bool, callbacks: u8)
        -> (Vec<(WebCore, Vec<u8>)>, Vec<u32>, [usize; 3]) {
        let _scope = Scope::enter(old);
        renderer.use_tiles = tiled;
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut renderer.font_system);
        engine.scale = scale; engine.viewport_h = 260.0;
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        if callbacks == 1 {
            let capture = calls.clone();
            engine.component_registry.register("widget", Arc::new(move |_, width| {
                capture.lock().unwrap().push(width.to_bits()); (23.0, 17.0)
            }), Arc::new(|_, _, _, _, _, _, _| {}));
        } else if callbacks == 2 {
            engine.component_registry.register_component("widget", Probe(calls.clone()));
        }
        let mut doc = seed.clone();
        // Document clones retain the box tree but intentionally start with an
        // empty arena. Attribute mutations below require a live DOM fixture.
        crate::html::rebuild_arena_from_tree(&mut doc.arena, &mut doc.root);
        let mut snapshots = Vec::new();
        for (pass, width) in [420.0, 420.0, 260.0, 420.0].into_iter().enumerate() {
            if pass == 2 {
                let id = doc.get_element_by_id("moving").unwrap();
                assert!(doc.arena.is_alive(crate::dom::arena::NodeId(id)));
                doc.set_attribute(id, "style", "position:fixed;left:12px;top:9px;font-size:21px");
                let host = doc.get_element_by_id("host").unwrap();
                assert!(doc.arena.is_alive(crate::dom::arena::NodeId(host)));
                doc.set_attribute(host, "style", "transform:translate(3px,4px);direction:rtl");
                let hidden = doc.get_element_by_id("hidden").unwrap();
                assert!(doc.arena.is_alive(crate::dom::arena::NodeId(hidden)));
                doc.set_attribute(hidden, "style", "display:block;position:absolute;right:2px;top:4px");
            }
            if pass != 1 { crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root); }
            engine.layout(&mut doc, width);
            let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (260.0 * scale) as u32).unwrap();
            renderer.invalidate_display_list(); renderer.render(&mut doc, &mut pixels, scale);
            snapshots.push((doc.root.clone(), pixels.data().to_vec()));
        }
        let calls = calls.lock().unwrap().clone();
        (snapshots, calls, WORK.with(|work| work.get().unwrap()))
    }

    #[test]
    fn flex_positioned_path_reuse_shadow_slots_resize_styles_and_pixels() {
        let _environment = super::super::inline_layout::capture_font_metric_environment().install();
        for (writing, direction) in [("horizontal-tb", "row"), ("horizontal-tb", "row-reverse"),
            ("vertical-rl", "column"), ("vertical-lr", "column-reverse")] {
            let mut seed = crate::parse_html(&source(writing, direction));
            let host = seed.get_element_by_id("host").unwrap();
            seed.get_box_by_id_mut(host).unwrap().attach_shadow(ShadowMode::Open,
                "<span style='display:contents'><slot></slot><i style='position:absolute;right:3px;top:7px;width:8px;height:10px'></i></span>");
            for scale in [1.0, 2.0] {
                for tiled in [false, true] {
                    let mut renderer = crate::Renderer::from_font_system(
                        super::super::inline_layout::cache_test_font_system(false));
                    let expected = run(&mut renderer, &seed, true, scale, tiled, 0);
                    let actual = run(&mut renderer, &seed, false, scale, tiled, 0);
                    assert_eq!(actual.2[2], 0);
                    assert!(expected.2[2] > 0 && actual.2[0] < expected.2[0]);
                    for (pass, (actual, expected)) in actual.0.iter().zip(&expected.0).enumerate() {
                        compare(&actual.0, &expected.0);
                        assert!(actual.1 == expected.1,
                            "pixels {writing}/{direction}/DPR{scale}/tiles{tiled}/pass{pass}");
                    }
                }
            }
        }
    }

    #[test]
    fn flex_positioned_path_reuse_component_fallback_preserves_measurement_sequence() {
        let seed = crate::parse_html(&source("horizontal-tb", "row"));
        let mut renderer = crate::Renderer::from_font_system(
            super::super::inline_layout::cache_test_font_system(false));
        for callbacks in [1, 2] {
            let expected = run(&mut renderer, &seed, true, 1.0, false, callbacks);
            let actual = run(&mut renderer, &seed, false, 1.0, false, callbacks);
            assert!(!actual.1.is_empty());
            assert_eq!(actual.1, expected.1);
            assert_eq!(actual.2, expected.2);
            for (actual, expected) in actual.0.iter().zip(&expected.0) {
                compare(&actual.0, &expected.0);
                assert!(actual.1 == expected.1);
            }
        }
    }
}

/// Collect effective flex children, flattening `display: contents`.
fn collect_flex_children(node: &WebCore) -> Vec<FlexChildPath> {
    collect_flex_children_filtered(node, false)
}

fn collect_flex_children_filtered(node: &WebCore, positioned_only: bool) -> Vec<FlexChildPath> {
    #[cfg(test)]
    positioned_path_reuse_tests::record_collection(positioned_only);
    let mut result = if positioned_only { Vec::new() }
        else { Vec::with_capacity(node.effective_children().len()) };
    let mut path = Vec::new();
    for (idx, child) in node.effective_children().iter().enumerate() {
        #[cfg(test)]
        positioned_path_reuse_tests::record_visit();
        if matches!(child.used_display(), Display::Contents) {
            path.push(idx);
            collect_inner(child, &mut path, &mut result, positioned_only);
            path.pop();
        } else if !positioned_only
            || matches!(child.style.box_.position, Position::Absolute | Position::Fixed) {
            result.push(FlexChildPath::new(&[idx]));
        }
    }
    result
}
fn collect_inner(node: &WebCore, path: &mut Vec<usize>, result: &mut Vec<FlexChildPath>,
    positioned_only: bool,
) {
    for (idx, child) in node.effective_children().iter().enumerate() {
        #[cfg(test)]
        positioned_path_reuse_tests::record_visit();
        path.push(idx);
        if matches!(child.used_display(), Display::Contents) {
            collect_inner(child, path, result, positioned_only);
        } else if !positioned_only
            || matches!(child.style.box_.position, Position::Absolute | Position::Fixed) {
            result.push(FlexChildPath::new(path));
        }
        path.pop();
    }
}

// A content-sized flex item with a definite height can transfer that height
// through a percentage-height replaced descendant's intrinsic ratio. Intrinsic
// widths measured without a height basis would otherwise use the natural image
// width even though layout displays it at a much smaller height.
/// An image's width at its own definite `height` (resolved against
/// `height_basis`), sent through its ratio, whatever its `width` says.
fn image_width_at_specified_height(
    engine: &LayoutEngine,
    node: &WebCore,
    height_basis: f32,
    font_px: f32,
    root_font_px: f32,
) -> Option<f32> {
    let (natural_w, natural_h) = engine.intrinsic_dimensions(node)?;
    // A border-box height loses the padding and border, and min/max
    // clamp it, before it transfers (css-ui-3 §5.1, CSS 2.1 §10.7; WPT
    // `image-as-flexitem-size-007`: `height:30px` with 4px of vertical
    // padding is a 26px content box, so 26px wide).
    let rb = engine.res_box(&node.style, font_px, 0.0, root_font_px);
    let edges = if node.style.box_.box_sizing == BoxSizing::BorderBox { rb.inner_v_space() } else { 0.0 };
    let (minimum, maximum) = engine.resolved_content_height_limits(
        &node.style, &rb, Some(height_basis), font_px, root_font_px);
    let used_h = (engine.res_len(&node.style.box_.height, font_px, height_basis, root_font_px) - edges)
        .max(0.0).min(maximum).max(minimum);
    let ratio = node.style.box_.aspect_ratio
        .filter(|ratio| *ratio > 0.0 && !node.style.box_.aspect_ratio_auto)
        .or_else(|| (natural_h > 0.0).then_some(natural_w / natural_h))?;
    Some(used_h * ratio)
}

fn single_replaced_width_at_height(
    engine: &LayoutEngine,
    node: &WebCore,
    height: f32,
    font_px: f32,
    root_font_px: f32,
) -> Option<f32> {
    let child = if node.is_image_element() {
        if !node.style.box_.width.is_auto() || node.style.box_.height.is_auto() {
            return None;
        }
        return image_width_at_specified_height(engine, node, height, font_px, root_font_px);
    } else {
        if !node.style.box_.width.is_auto() {
            return None;
        }
        let mut visible = node.effective_children().iter().filter(|child| {
            child.used_display() != Display::None
                && !(child.tag == "#text" && child.text.trim().is_empty())
        });
        let child = visible.next()?;
        if visible.next().is_some() {
            return None;
        }
        if engine
            .res_box(&child.style, font_px, 0.0, root_font_px)
            .h_space()
            != 0.0
        {
            return None;
        }
        child
    };
    let width = single_replaced_width_at_height(engine, child, height, font_px, root_font_px)?;
    // Descendant constraints affect this wrapper's content contribution. The
    // direct flex item's own base remains unclamped for flex distribution.
    let rb = engine.res_box(&child.style, font_px, 0.0, root_font_px);
    Some(engine.clamp_intrinsic_content_width(
        child, &rb, font_px, root_font_px, None, width,
    ))
}

/// The content height an item takes when nothing forces its main size — the
/// measurement behind a content-based flex base size and the column
/// content-based minimum.
///
/// The item's own `height` is set aside for the measurement. Both callers want
/// a size derived from the CONTENT: `flex-basis: content` is defined to ignore
/// the specified size (Flexbox §7.2.3), and §4.5's content size suggestion is
/// the min-content size, which the specified size only CAPS afterwards. Reading
/// the declared height back made `flex-basis: 50%` in an auto-height column
/// report that height instead of the content's.
///
/// An unchanged auto height can reuse layout's constraint-aware cache. A
/// temporary height override invalidates the item before and after measurement;
/// forced flex dimensions are independently checked by layout_box's cache key.
#[cfg(test)]
fn measure_content_height(
    engine: &LayoutEngine,
    child: &mut WebCore,
    content_w: f32,
    content_x: f32,
    content_y: f32,
    font_px: f32,
    root_font_px: f32,
) -> f32 {
    measure_content_height_with_geometry(engine, child, content_w, content_x, content_y,
        font_px, root_font_px).0
}

fn measure_content_height_with_geometry(
    engine: &LayoutEngine,
    child: &mut WebCore,
    content_w: f32,
    content_x: f32,
    content_y: f32,
    font_px: f32,
    root_font_px: f32,
) -> (f32, bool) {
    measure_content_height_core(engine, child, content_w, content_x, content_y, font_px, root_font_px, false)
}

/// A column item's content-based flex base size: its content height before
/// its own `min-height` clamps it. The flex base size is the max-content
/// size and the hypothetical main size applies the minimum (§9.2 step 3E,
/// 3; Chrome 154: a `min-height:80px; flex:1 0 auto` item with 1px of
/// content in a 200px column next to a `flex:1 0 1px` sibling is 100px;
/// WPT `flex-aspect-ratio-img-column-012`, `table-as-item-min-height-1`).
/// Zero and intrinsic minimums keep the style untouched; otherwise the
/// original style `Arc` is put back and no geometry ticket is issued.
#[inline]
fn measure_column_content_basis(
    engine: &LayoutEngine,
    child: &mut WebCore,
    content_w: f32,
    content_x: f32,
    content_y: f32,
    font_px: f32,
    root_font_px: f32,
) -> (f32, bool) {
    let min = &child.style.box_.min_height;
    let reset_min = !(matches!(min, CssLength::Auto | CssLength::Zero | CssLength::Px(0.0)) || min.intrinsic().is_some());
    measure_content_height_core(engine, child, content_w, content_x, content_y, font_px, root_font_px, reset_min)
}

/// A horizontal column whose item is orthogonal sizes its flex basis in
/// the item's inline axis. Measure that minimum on a copy: the real item's
/// subsequent natural and final layouts need its actual style and ticket.
#[inline(never)]
fn measure_orthogonal_column_basis_minimum(engine: &LayoutEngine, child: &WebCore,
    content_w: f32, font_px: f32, root_font_px: f32) -> f32
{
    let mut minimum = child.clone();
    std::sync::Arc::make_mut(&mut minimum.style).box_.height = CssLength::MinContent;
    minimum.layout.layout_dirty = true;
    minimum.layout.intrinsic_dirty = true;
    engine.layout_box(&mut minimum, &Constraints::new(content_w, 0.0, 0.0, font_px, root_font_px));
    minimum.layout.content_rect.h
}

/// The content height of `child` laid out at `content_w`, through the
/// per-pass numeric memo. With `reset_min`, measured without its
/// `min-height` (the original style `Arc` is put back and no geometry
/// ticket is issued). On the recursive path of nested columns, so the memo
/// work and the style save and restore stay in frames of their own
/// (`crate::stack_frames`).
#[allow(clippy::too_many_arguments)]
fn measure_content_height_core(
    engine: &LayoutEngine,
    child: &mut WebCore,
    content_w: f32,
    content_x: f32,
    content_y: f32,
    font_px: f32,
    root_font_px: f32,
    reset_min: bool,
) -> (f32, bool) {
    let original = if reset_min { reset_min_height(child) } else { None };
    let measure = match begin_content_height_measure(engine, child, content_w, content_x, content_y,
        font_px, root_font_px) {
        Ok(height) => {
            if let Some(original) = original { restore_min_height(child, original); }
            return (height, false);
        }
        Err(measure) => measure,
    };
    engine.layout_box(
        child,
        &Constraints::new(content_w, content_x, content_y, font_px, root_font_px)
            .with_independent_formatting_context(),
    );
    let (height, retains_geometry) = finish_content_height_measure(engine, child, measure);
    match original {
        Some(original) => {
            restore_min_height(child, original);
            (height, false)
        }
        None => (height, retains_geometry),
    }
}

#[inline(never)]
fn reset_min_height(child: &mut WebCore) -> Option<Arc<ComputedStyle>> {
    let original = child.style.clone();
    Arc::make_mut(&mut child.style).box_.min_height = CssLength::Auto;
    child.layout.layout_dirty = true;
    Some(original)
}

#[inline(never)]
fn restore_min_height(child: &mut WebCore, original: Arc<ComputedStyle>) {
    child.style = original;
    child.layout.layout_dirty = true;
}

/// A memo hit, or `None` after counting the miss (tests).
#[inline(never)]
fn content_height_memo_hit(engine: &LayoutEngine, child: &WebCore, context: &ContentHeightContext)
    -> Option<f32> {
    if let Some(height) = engine.flex_content_height_memo.get(engine, child, context) {
        let _hot = crate::layout::perf::node_span("flex-height-memo-hit", child.node_id);
        #[cfg(test)]
        FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| {
            let (hits, misses) = count.get();
            count.set((hits + 1, misses));
        });
        return Some(height);
    }
    #[cfg(test)]
    FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| {
        let (hits, misses) = count.get();
        count.set((hits, misses + 1));
    });
    None
}

/// A measurement in progress: the memo key and the saved `height` wait on
/// the heap, out of the recursive frame, while the item lays out.
struct HeightMeasure {
    context: ContentHeightContext,
    saved: Option<CssLength>,
    _hot: crate::layout::perf::LayoutNodeSpan,
}

/// The memo hit, or the measurement to make (its `height` set to `auto`).
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn begin_content_height_measure(engine: &LayoutEngine, child: &mut WebCore, content_w: f32,
    content_x: f32, content_y: f32, font_px: f32, root_font_px: f32) -> Result<f32, Box<HeightMeasure>> {
    let context = ContentHeightMemo::context(engine, content_w, content_x, content_y, font_px, root_font_px);
    if let Some(height) = content_height_memo_hit(engine, child, &context) { return Ok(height); }
    let _hot = crate::layout::perf::node_span("flex-height-measure", child.node_id);
    let saved = take_fixed_height(child);
    Err(Box::new(HeightMeasure { context, saved, _hot }))
}

/// Measures with a fixed `height` set to `auto`; returns the saved length.
#[inline(never)]
fn take_fixed_height(child: &mut WebCore) -> Option<CssLength> {
    if child.style.box_.height.is_auto() { return None; }
    let saved = std::mem::replace(&mut Arc::make_mut(&mut child.style).box_.height, CssLength::Auto);
    child.layout.layout_dirty = true;
    Some(saved)
}

#[inline(never)]
fn finish_content_height_measure(engine: &LayoutEngine, child: &mut WebCore,
    measure: Box<HeightMeasure>) -> (f32, bool) {
    let HeightMeasure { context, saved, _hot } = *measure;
    let h = child.layout.content_rect.h;
    let retains_geometry = saved.is_none();
    if let Some(sh) = saved {
        Arc::make_mut(&mut child.style).box_.height = sh;
        child.layout.layout_dirty = true;
    }
    engine.flex_content_height_memo.insert(engine, child, context, h);
    (h, retains_geometry)
}

/// Flexbox §4.5, the automatic (content-based) minimum size of a column
/// item, from three content-box suggestions:
///   * the SPECIFIED size suggestion — the item's own definite `height`. It
///     CAPS the result, so an item that declares a size is never forced
///     taller than it asked for (`flex: 0 1 200px; width: 30px` stops at 30
///     in a row, not at its min-content).
///   * the TRANSFERRED size suggestion — a definite cross size sent through
///     `aspect-ratio`.
///   * the CONTENT size suggestion — the content height, measured ignoring
///     the item's own size, or the cap above is a no-op.
/// A non-replaced item takes the LARGER of the content and transferred
/// suggestions; a replaced one the smaller. The result is then clamped by
/// a definite maximum main size.
fn flex_auto_min_main(content_sugg: f32, transferred_main: Option<f32>, replaced_item: bool,
    specified_sugg: Option<f32>, max_main: f32) -> f32 {
    let mut m = content_sugg;
    if let Some(t) = transferred_main {
        m = if replaced_item { m.min(t) } else { m.max(t) };
    }
    if let Some(sp) = specified_sugg {
        m = m.min(sp);
    }
    m.min(max_main).max(0.0)
}

/// Main-size limits of a table flex item. The item is the table wrapper box
/// (css-flexbox-1 §4; css-tables-3 §3.1), and a table is never smaller than
/// its content: in a row its min-content width floors the main size; in a
/// column its block size laid out without `min-height` (its `height` acts
/// as a minimum of the grid, captions add to it) is the flex base size when
/// `flex-basis` is `auto` and floors the main size. Chrome 154 and WPT
/// `table-as-item-fixed-min-width-3`, `-min-height-1` (`min-height` is not
/// part of the base size), `-min-content-height-1/2`, `-stretch-cross-size-5`.
#[allow(clippy::too_many_arguments)]
fn table_item_main_sizes(
    engine: &LayoutEngine,
    child: &mut WebCore,
    is_row: bool,
    (basis_main, min_main, max_main): (f32, f32, f32),
    irb: &super::ResolvedBox,
    (measure_w, x, y): (f32, f32, f32),
    font_px: f32,
    root_font_px: f32,
) -> (f32, f32, f32) {
    if child.style.text.visibility_collapse {
        return (basis_main, min_main, max_main);
    }
    if is_row {
        let floor = measure_content_min_width(engine, child, font_px, root_font_px);
        let min_main = min_main.max(floor);
        return (basis_main, min_main, max_main.max(min_main));
    }
    // Laid out with `min-height` (and, for the floor, `height`) reset.
    let measure = |child: &mut WebCore, keep_height: bool| {
        let saved_min = (!child.style.box_.min_height.is_auto())
            .then(|| std::mem::replace(&mut Arc::make_mut(&mut child.style).box_.min_height, CssLength::Auto));
        let saved_h = (!keep_height && !child.style.box_.height.is_auto())
            .then(|| std::mem::replace(&mut Arc::make_mut(&mut child.style).box_.height, CssLength::Auto));
        child.layout.layout_dirty = true;
        engine.layout_box(child, &Constraints::new(measure_w, x, y, font_px, root_font_px)
            .with_independent_formatting_context());
        let natural = (child.layout.border_rect.h - irb.inner_v_space()).max(0.0);
        let captions: f32 = child.children.iter()
            .filter(|caption| caption.used_display() == Display::TableCaption)
            .map(|caption| caption.layout.border_rect.h + caption.layout.resolved_margin_top
                + caption.layout.resolved_margin_bottom)
            .sum();
        if let Some(min_height) = saved_min {
            Arc::make_mut(&mut child.style).box_.min_height = min_height;
        }
        if let Some(height) = saved_h {
            Arc::make_mut(&mut child.style).box_.height = height;
        }
        child.layout.layout_dirty = true;
        (natural, captions)
    };
    let (content, captions) = measure(child, false);
    // Captions sit outside the table box that `flex-basis`, `min-height`
    // and `max-height` size, so they add to the item's main size (WPT
    // `table-as-item-inflexible-in-column-2`); a specified `height` is not
    // an extra minimum (`table-as-item-specified-height`).
    let basis_main = if child.style.layout.flex_basis.is_auto() {
        if child.style.box_.height.is_auto() { content } else { measure(child, true).0.max(content) }
    } else {
        basis_main + captions
    };
    let min_main = (min_main + captions).max(content);
    let max_main = if max_main.is_finite() { max_main + captions } else { max_main };
    (basis_main, min_main, max_main.max(min_main))
}

/// Flexbox layout (CSS Flexible Box).
/// Faithful port of C++ LayoutFlex.
///
/// An `overflow-y: auto` scroller whose first pass overflows vertically is
/// laid out again with its items narrowed by the now-visible bar, as block
/// containers do (`block::layout_block`).
pub fn layout_flex(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
) -> f32 {
    let first = layout_flex_pass(engine, node, rbox, c, FlexAutoBars::default());
    if !matches!(node.used_overflow(), (Overflow::Auto, _) | (_, Overflow::Auto)) {
        return first;
    }
    settle_flex_auto_bars(engine, node, rbox, c, first)
}

/// The `overflow: auto` scrollbars a flex scroller's layout found shown; the
/// next pass lays its items out beside them (`flex_scrollbar_space`).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct FlexAutoBars {
    vertical: bool,
    horizontal: bool,
}

/// Lay a flex scroller out again while its `auto` bars appear, as block
/// containers do (CSS 2.1 §11.1.1: a bar takes its space from the content
/// box; Chrome 157 with 10px bars puts a 200px item of a 100px
/// `column-reverse` scroller at -110, above the bar, and the same in
/// vertical-rl). Bars only turn on, so this ends after at most two more
/// passes, and a pass runs only when the bar state changed; a nested
/// scroller re-lays out only when its own available size changed.
#[inline(never)]
fn settle_flex_auto_bars(engine: &LayoutEngine, node: &mut WebCore, rbox: &ResolvedBox,
    c: &Constraints, first: f32) -> f32 {
    let mut bars = FlexAutoBars::default();
    let mut result = first;
    for _ in 0..2 {
        let horizontal = bars.horizontal || (node.used_overflow().0 == Overflow::Auto
            && node.style.scrollbar_width_px() > 0.0
            && node.reserves_horizontal_scrollbar() && !engine.uses_viewport_scrollbar(node)
            && {
                let (left, right) = crate::layout::vertical_scrollbar_gutters(engine, node, bars.vertical);
                node.layout.scroll_width > node.layout.content_rect.w - left - right + 0.5
            });
        let vertical = bars.vertical || (super::needs_auto_scrollbar_measurement(engine, node)
            && node.layout.scroll_height > node.vertical_overflow_threshold() + 0.5);
        // The horizontal bar is judged against the port this pass laid its
        // items out in: a vertical bar found in the same pass narrows the
        // items too, so its gutter does not count until the next pass (WPT
        // css-flexbox `flexbox-overflow-horiz-001`: items narrowed beside an
        // auto vertical bar fit and bring no horizontal bar). Both turning
        // on at once, the vertical one waits a pass (`settle_auto_bars`).
        let (horizontal, vertical) = crate::layout::settle_auto_bars((bars.horizontal, bars.vertical),
            (horizontal, vertical), true);
        let shown = FlexAutoBars { vertical, horizontal };
        if shown == bars { break; }
        bars = shown;
        result = layout_flex_pass(engine, node, rbox, c, bars);
    }
    result
}

#[cfg(test)]
pub(crate) fn flex_passes_for_test() -> usize { FLEX_PASSES.with(std::cell::Cell::get) }

/// css-flexbox-1 §4: each contiguous sequence of child text runs is one
/// anonymous flex item. Text nodes, `<br>`s (text-like in Chrome) and boxless
/// children (`display: none`, comments) between them join one anonymous
/// block, so `two <span hidden></span>words` keeps its space and
/// `two<br>lines` breaks inside one item (WPT `anonymous-flex-item-001..003`,
/// the `flexbox-align-self-baseline-horiz-006` reference). A single text
/// node normally stays bare, but upright vertical flex text needs the
/// wrapper to enter vertical line layout. An out-of-flow child splits runs
/// (`anonymous-flex-item-004..006`). Unwrapped again by the next pass.
/// A multi-line column flex container, whose max-content width depends on
/// the height its lines break against.
fn is_column_wrap_flex(node: &WebCore) -> bool {
    matches!(node.used_display(), Display::Flex | Display::InlineFlex)
        && matches!(node.style.layout.flex_direction, FlexDirection::Column | FlexDirection::ColumnReverse)
        && node.style.layout.flex_wrap != FlexWrap::Nowrap
}

#[inline(never)] // stack: its anonymous wrapper (a whole WebCore) stays out of the recursive frame
pub(crate) fn wrap_contiguous_text_runs(node: &mut WebCore) {
    fn boxless(child: &WebCore) -> bool {
        child.tag == "#comment" || (!child.is_text_node() && child.used_display() == Display::None)
    }
    fn texty(child: &WebCore) -> bool {
        child.is_text_node() || (child.tag == "br" && child.used_display() != Display::None
            && child.style.box_.float == Float::None
            && matches!(child.style.box_.position, Position::Static | Position::Relative))
    }
    let upright_flex = matches!(node.used_display(), Display::Flex | Display::InlineFlex)
        && super::inline_layout::is_all_upright(&node.style);
    let qualifies = |run: &[WebCore]| {
        let multiple = run.iter().filter(|child| texty(child)).take(2).count() == 2;
        (multiple || upright_flex) && run.iter().any(|child| {
            multiple && child.tag == "br"
                || child.is_text_node() && !child.text.chars().all(|c| c.is_ascii_whitespace())
        })
    };
    // Maximal runs of text-like and boxless children, as index ranges.
    let mut runs = Vec::new();
    let children = node.effective_children();
    let mut start = None;
    for (index, child) in children.iter().enumerate() {
        if texty(child) || boxless(child) {
            start.get_or_insert(index);
        } else if let Some(begin) = start.take() {
            if qualifies(&children[begin..index]) { runs.push(begin..index); }
        }
    }
    if let Some(begin) = start && qualifies(&children[begin..]) { runs.push(begin..children.len()); }
    if runs.is_empty() { return; }
    let wrapper = crate::layout::block::make_anonymous_block(node);
    let old = std::mem::take(node.effective_children_mut());
    let mut out = Vec::with_capacity(old.len());
    let mut runs = runs.into_iter().peekable();
    let mut current: Option<WebCore> = None;
    for (index, child) in old.into_iter().enumerate() {
        while runs.peek().is_some_and(|run| index >= run.end) {
            runs.next();
            if let Some(done) = current.take() { out.push(done); }
        }
        if runs.peek().is_some_and(|run| run.contains(&index)) {
            // The run's text and `<br>`s were blockified as flex items
            // (css-display-3 §2.7); inside the anonymous item they are inline
            // content again, so the words share one line.
            let mut child = child;
            if texty(&child) && child.style.box_.display != Display::Inline {
                std::sync::Arc::make_mut(&mut child.style).box_.display = Display::Inline;
            }
            current.get_or_insert_with(|| wrapper.clone()).children.push(child);
        } else {
            out.push(child);
        }
    }
    if let Some(done) = current.take() { out.push(done); }
    *node.effective_children_mut() = out;
}

fn layout_flex_pass(
    engine: &LayoutEngine,
    node: &mut WebCore,
    rbox: &ResolvedBox,
    c: &Constraints,
    auto_gutter: FlexAutoBars,
) -> f32 {
    #[cfg(test)]
    FLEX_PASSES.with(|passes| passes.set(passes.get() + 1));
    let _profile = crate::profile::span(crate::profile::Phase::LayoutFlex);
    let _hot = crate::layout::perf::node_span("layout-flex", node.node_id);
    // Compat: a legacy `-webkit-box` laid out as a flexbox gives its items no
    // automatic minimum size (WPT compat `webkit-box-item-shrink-001/002`),
    // except a `fieldset`, which no engine compresses: HTML §15.3.13 gives it
    // `min-inline-size: min-content`, which our UA sheet lacks.
    let legacy_webkit_box = node.style.box_.webkit_box && !node.style.box_.webkit_legacy_clamp;
    unwrap_anonymous_children(node);
    wrap_contiguous_text_runs(node);
    // Flex items replace any lines measured by a previous block layout.
    node.layout.line_cache.clear();
    node.layout.inline_runs.clear();
    node.layout.inline_input_key = 0;
    if let Some(rare) = node.layout.rare_geometry.as_mut() {
        rare.gap_rules = None;
    }
    if engine.paged.is_some() {
        node.layout.set_page_flex_rows(Vec::new());
    }

    let containing_w = c.available_width;
    let x = c.x;
    let y = c.y;
    let font_px = c.parent_font_px;
    let root_font_px = c.root_font_px;
    let rule_widths = engine.used_gap_rule_widths(&node.style, font_px, root_font_px);
    let mut content_w = match rbox.content_width {
        Some(w) => w,
        None => (containing_w - rbox.h_space()).max(0.0),
    };
    // The same intrinsic keywords on the flex container's own width. See the
    // note in `block.rs`: they read as `auto` to every caller that cannot
    // measure content, so without this a `width: min-content` flex container
    // filled its containing block.
    if let Some(kind) = node
        .style
        .box_.width
        .intrinsic()
        .filter(|_| rbox.content_width.is_none())
    {
        content_w =
            engine.intrinsic_width(&kind, node, content_w, font_px, root_font_px, containing_w);
    }
    // A vertical container's width is its block size, and an automatic block
    // size is the content's (css-writing-modes-4 §7.3; css-flexbox-1 §9.2):
    // a vertical row is as wide as its widest line, a vertical column as its
    // items' sum. Filling the available width made a vertical-rl `display:
    // flex` box as wide as its horizontal parent (WPT css-flexbox
    // `css-flexbox-row*`).
    if rbox.content_width.is_none() && c.forced_width.is_none()
        && !inline_axis_is_horizontal(node.style.text.writing_mode)
        && node.style.box_.width.is_auto()
    {
        content_w = engine.max_content_width_of_content(node, font_px, root_font_px);
    }
    // css-values-5 §6.2: an `auto`/`stretch` basis is the width above (an
    // intrinsic basis resolved through `intrinsic_width`).
    if rbox.content_width.is_none() && c.forced_width.is_none()
        && let CssLength::CalcSize(value) = &node.style.box_.width && value.intrinsic_basis().is_none() {
        content_w = super::calc_size_through(engine, &node.style.box_.width, &node.style, content_w,
            rbox.inner_h_space(), containing_w, font_px, root_font_px);
    }

    // ⛔ A flex container is a block-level box, and `min-width` / `max-width`
    // clamp it like any other. This took the resolved or available width and
    // stopped, so `max-width: 150px` on a flex container did nothing at all —
    // it filled its containing block and flexed its items across the full
    // width. Mirrors the clamp in `block.rs`, border-box conversion included.
    let (clamp_min_w, clamp_max_w) = {
        let bb_extra = if node.style.box_.box_sizing == BoxSizing::BorderBox {
            rbox.padding_left + rbox.padding_right + rbox.border_left + rbox.border_right
        } else {
            0.0
        };
        let avail_w = (containing_w - rbox.h_space()).max(0.0);
        let min_w = match engine.res_len_sizing(
            &node.style.box_.min_width,
            node,
            avail_w,
            font_px,
            containing_w,
            root_font_px,
        ) {
            Some(v) => v,
            None => {
                let v = engine.res_len(&node.style.box_.min_width, font_px, containing_w, root_font_px);
                (v - bb_extra).max(0.0)
            }
        };
        let max_w = match engine.res_len_sizing(
            &node.style.box_.max_width,
            node,
            avail_w,
            font_px,
            containing_w,
            root_font_px,
        ) {
            Some(v) => v,
            None if node.style.box_.max_width.is_none() || node.style.box_.max_width.is_auto() => f32::MAX,
            None => {
                let v = engine.res_len(&node.style.box_.max_width, font_px, containing_w, root_font_px);
                (v - bb_extra).max(0.0)
            }
        };
        content_w = content_w.min(max_w).max(min_w);
        (min_w, max_w)
    };
    let height_limits = engine.resolved_content_height_limits(
        &node.style, rbox, c.available_height, font_px, root_font_px,
    );
    let mut resolved_box = *rbox;
    if let Some(height) = resolved_box.content_height {
        resolved_box.content_height = Some(height.clamp(height_limits.0, height_limits.1));
    }
    if resolved_box.content_height.is_none() && node.has_height_containment() {
        resolved_box.content_height = Some(
            engine.contained_intrinsic_height_for_node(node, font_px, root_font_px)
                .clamp(height_limits.0, height_limits.1),
        );
    }
    // Sizing §4: a ratio-derived block size is definite when its inline
    // input is definite, so column items can resolve percentage heights.
    // An auto-width inline-flex still needs its items to determine that input.
    let mut ratio_auto_minimum = false;
    if resolved_box.content_height.is_none()
        && (node.style.box_.height.is_auto()
            || (node.style.box_.height.has_percentage() && c.available_height.is_none()))
        && !(node.used_display() == Display::InlineFlex && rbox.content_width.is_none())
    {
        if let Some(ratio) = node.style.box_.aspect_ratio.filter(|ratio| *ratio > 0.0) {
            let height = if node.style.box_.box_sizing == BoxSizing::BorderBox {
                ((content_w + rbox.inner_h_space()) / ratio - rbox.inner_v_space()).max(0.0)
            } else {
                content_w / ratio
            };
            resolved_box.content_height = Some(height.clamp(height_limits.0, height_limits.1));
            ratio_auto_minimum = node.style.box_.min_height.is_auto()
                && matches!(node.style.box_.overflow_y, Overflow::Visible | Overflow::Clip);
        }
    }
    if node.used_display() == Display::Flex
        && matches!(node.style.box_.float, Float::None)
        && !c.force_independent_formatting_context
        && c.forced_width.is_none()
    {
        let left_auto = node.style.spacing.margin_left.is_auto();
        let right_auto = node.style.spacing.margin_right.is_auto();
        if left_auto || right_auto {
            let border_w = content_w
                + rbox.padding_left
                + rbox.padding_right
                + rbox.border_left
                + rbox.border_right;
            let free = (containing_w
                - border_w
                - if left_auto { 0.0 } else { rbox.margin_left }
                - if right_auto { 0.0 } else { rbox.margin_right })
            .max(0.0);
            if left_auto && right_auto {
                resolved_box.margin_left = (free / 2.0).floor();
                resolved_box.margin_right = free - resolved_box.margin_left;
            } else if left_auto {
                resolved_box.margin_left = free;
            } else {
                resolved_box.margin_right = free;
            }
        }
    }
    // Always-present scrollbars come out of the box the items are laid out
    // in (CSS 2.1 §11.1.1; css-overflow-4 §scrollbar-gutter): a vertical
    // `overflow-y: scroll` bar or stable gutter narrows it, and an
    // `overflow-x: scroll` bar shortens a definite height and the max/min
    // height limits, and grows an auto one (WPT css-flexbox
    // `content-height-with-scrollbars`). `finish_flex` adds them back.
    let (gutter_left, gutter_right, flex_hbar) = flex_scrollbar_space(engine, node, auto_gutter);
    content_w = (content_w - gutter_left - gutter_right).max(0.0);
    let height_limits = if flex_hbar > 0.0 {
        resolved_box.content_height = resolved_box.content_height.map(|h| (h - flex_hbar).max(0.0));
        ((height_limits.0 - flex_hbar).max(0.0), (height_limits.1 - flex_hbar).max(0.0))
    } else {
        height_limits
    };
    let rbox = &resolved_box;
    // An intrinsic `width` keyword already sized `content_w` above; summing
    // the items' max-content sizes again made `width:min-content` max-content.
    let shrink_to_fit = node.used_display() == Display::InlineFlex && rbox.content_width.is_none()
        && node.style.box_.width.intrinsic().is_none();
    let content_x = x + rbox.margin_left + rbox.border_left + rbox.padding_left + gutter_left;
    let content_y = y + rbox.margin_top + rbox.border_top + rbox.padding_top;

    let flex_direction_is_row = matches!(
        node.style.layout.flex_direction,
        FlexDirection::Row | FlexDirection::RowReverse
    );
    let is_row = if flex_direction_is_row {
        inline_axis_is_horizontal(node.style.text.writing_mode)
    } else {
        !inline_axis_is_horizontal(node.style.text.writing_mode)
    };
    let main_start = if flex_direction_is_row {
        flex_inline_start(&node.style)
    } else {
        block_start_side(node.style.text.writing_mode)
    };
    let cross_start = if flex_direction_is_row {
        block_start_side(node.style.text.writing_mode)
    } else {
        flex_inline_start(&node.style)
    };
    let cross_from_far_edge = matches!(cross_start, PhysicalSide::Right | PhysicalSide::Bottom);
    let inline_horizontal = inline_axis_is_horizontal(node.style.text.writing_mode);
    let is_reversed = matches!(
        node.style.layout.flex_direction,
        FlexDirection::RowReverse | FlexDirection::ColumnReverse
    ) ^ matches!(main_start, PhysicalSide::Right | PhysicalSide::Bottom);
    let can_wrap = node.style.layout.flex_wrap != FlexWrap::Nowrap;
    let wrap_reverse = node.style.layout.flex_wrap.is_reverse();

    // Main axis size of container. `None` means INDEFINITE: a column whose
    // `height` is `auto` has no main size until its content is measured
    // (Flexbox §9.2 step 3). `min-height` does NOT make it definite — it only
    // clamps the size the content produces — so it must not be substituted
    // here, or line breaking measures against it and wraps items that belong
    // on one line.
    let mut definite_main: Option<f32> = if is_row {
        Some(content_w)
    } else {
        rbox.content_height
    };
    // A height fixed by an outer flex layout without being definite
    // (`Constraints::forced_height_indefinite`) still sizes this container,
    // but is no percentage basis and does not make the items' post-flexing
    // column main sizes definite (css-flexbox-1 §9.8).
    // `c` here is the formatter's copy, which keeps the flag but not the
    // forced height itself (that is already in `rbox`).
    let own_height_indefinite = c.forced_height_indefinite && rbox.content_height.is_some();
    let column_main_definite = !is_row && rbox.content_height.is_some() && !own_height_indefinite;
    // The column main-axis clamps, applied to the content-derived size when
    // the container's own main size is indefinite. This is what keeps the
    // "holy grail" `min-height` column filling its viewport.
    let (col_min_main, col_max_main) = if is_row {
        (0.0, f32::MAX)
    } else {
        height_limits
    };

    // CSS Gaps: column/row gutters and their percentage bases follow the
    // container's inline/block axes, not physical width/height.
    // A height forced without being definite is no percentage basis for
    // the gaps either (WPT `gap-percentage-wrap`: a `gap:1%` column
    // flexed by an indefinite-height column does not wrap).
    // css-sizing-3 §5.2.1, css-writing-modes-4 §7.3: in a vertical parent a
    // vertical container's auto inline size (its height) is stretch-fit to
    // the inline space the parent hands down (`available_height`, resolved
    // when the parent lays it out again at its own auto inline size), so it
    // is the definite basis of the items' percentage margins and padding
    // from their base sizes on (WPT css-flexbox `percentage-padding-004`: a
    // column-wrap container's horizontal item with `padding-right: 10%` in
    // a vertical-rl block; its base size used to count the padding against
    // the physical width). An orthogonal container's inline size is
    // content-sized instead, and no basis until known.
    let stretch_inline_h = (!inline_horizontal && node.style.box_parent_writing_mode != WritingMode::HorizontalTB
        && rbox.content_height.is_none() && node.style.box_.height.is_auto())
        .then(|| c.available_height.map(|height| (height - rbox.v_space()).max(0.0))).flatten();
    let content_h_basis = rbox.content_height.filter(|_| !own_height_indefinite).or(stretch_inline_h).unwrap_or(0.0);
    // A vertical container's auto width is its block size, which its
    // content determines (css-writing-modes-4 §7.3, css-flexbox-1 §9.2):
    // the pre-measured max-content width above is only a start, the lines'
    // cross sizes decide it, and as an indefinite size it is no percentage
    // basis for the block-axis gap (css-align-3 §8.3; WPT css-flexbox
    // `flexbox-column-row-gap-004`: `row-gap: 20%` in a vertical-lr row
    // wrap is `normal`, `percentage-padding-003`: an item's `padding-right:
    // 10%` widens the container).
    let auto_block_width = rbox.content_width.is_none() && c.forced_width.is_none()
        && !inline_horizontal && node.style.box_.width.is_auto();
    let (inline_basis, block_basis) = if inline_horizontal {
        (content_w, content_h_basis)
    } else {
        (content_h_basis, if auto_block_width { 0.0 } else { content_w })
    };
    let column_gap = node.style.layout.column_gap.resolve_vp(
        font_px,
        inline_basis,
        root_font_px,
        engine.viewport_w,
        engine.viewport_h,
    );
    let row_gap = node.style.layout.row_gap.resolve_vp(
        font_px,
        block_basis,
        root_font_px,
        engine.viewport_w,
        engine.viewport_h,
    );
    let mut gap_main = if flex_direction_is_row { column_gap } else { row_gap };
    let gap_cross = if flex_direction_is_row { row_gap } else { column_gap };
    let _query_container_scope =
        engine.enter_query_container(node, content_w, rbox.content_height, font_px, root_font_px);

    // ── Collect flex items ────────────────────────────────────────────────────

    struct FlexItem {
        path: FlexChildPath,
        order: i32,
        flex_grow: f32,
        flex_shrink: f32,
        /// Flex base size (content-box, before min/max clamp)
        base_main: f32,
        /// Hypothetical main size (content-box, after min/max clamp)
        hyp: f32,
        /// Main-axis min/max clamps (content-box)
        min_main: f32,
        max_main: f32,
        /// Padding + border + margin on main axis
        outer_extra: f32,
        /// Final content-box main size after grow/shrink
        main_used: f32,
        /// Final margin-box cross size
        cross_size: f32,
        /// Distance from the margin-box cross-start edge to the item's first
        /// baseline, when it has one (`align-items: baseline`)
        baseline_off: Option<f32>,
        /// The item's baseline faces the line's cross-END edge (a vertical-rl
        /// item in a left-to-right horizontal column): it joins the far
        /// baseline-sharing group, `baseline_off` is measured from that edge
        /// and the group packs against it (css-align-3 §9.3).
        baseline_far: bool,
        /// `baseline_far` already says which edge a `last baseline` group
        /// packs against (a vertical item's last baseline faces its
        /// block-end side), so `last baseline` does not move it to the other.
        last_baseline_side_resolved: bool,
        /// A collapsed item's baseline from its strut layout: it still
        /// counts towards its line's cross size (Flexbox §4.4: the strut is
        /// the line's cross size with the item in it), not its alignment.
        strut_baseline: Option<f32>,
        /// Exact cross constraint already supplied by the final-item pass.
        early_stretch_height: Option<f32>,
        /// The natural cross size `two_pass_memo` kept when the final pass
        /// went straight to the remembered stretch.
        memo_cross_size: Option<f32>,
        /// Geometry produced by a fresh auto-height query in this invocation,
        /// never by a numeric memo hit or an earlier sibling's invocation.
        cold_layout_height: Option<f32>,
        /// Final main position (relative to content origin)
        main_pos: f32,
        /// Final cross position (relative to content origin)
        cross_pos: f32,
        /// `auto` margins as the AUTHOR wrote them, recorded before flexbox
        /// neutralises them on the item's own style. Order: main-start,
        /// main-end, cross-start, cross-end.
        auto_margins: [bool; 4],
        /// Used sizes of the `auto` margins, in `auto_margins` order, for
        /// `getComputedStyle` (CSSOM: a margin's resolved value is used).
        used_auto_margins: [f32; 4],
        /// The four margins as written, restored after positioning when
        /// flexbox had to neutralise an `auto` one.
        saved_margins: Option<[CssLength; 4]>,
        /// Saved CSS width/height/display before flex mutation (restored after positioning)
        saved_width: CssLength,
        saved_height: CssLength,
        saved_display: Display,
        style_source: Option<FlexStyleSource>,
        /// Viewport-first cutoff in the coordinates the item is laid out in.
        progressive_cutoff: Option<f32>,
        /// `visibility: collapse` (Flexbox §4.4): the item takes no main
        /// space and no gaps, and holds its line's cross size open as a
        /// strut measured at `strut_main`, its hypothetical main size.
        collapsed: bool,
        strut_main: f32,
        /// A column item whose post-flexing height stays indefinite: the
        /// column's height is indefinite and so is the item's flex basis
        /// (css-flexbox-1 §9.8; Blink's `IsItemMainSizeDefinite`).
        main_indefinite: bool,
    }

    /// One item's inputs from its collection stage, kept across the
    /// measuring layouts (`crate::stack_frames`).
    struct ItemPrep<'e> {
        path: FlexChildPath,
        saved_display: Display,
        progressive_cutoff: Option<f32>,
        _progressive_scope: Option<super::ProgressiveCutoffScope<'e>>,
        auto_margins: [bool; 4],
        saved_margins: Option<[CssLength; 4]>,
        style_source: Option<FlexStyleSource>,
        child_font: f32,
        irb: ResolvedBox,
        outer_extra: f32,
        transferred_main: Option<f32>,
        basis_is_percent_auto: bool,
        basis_is_content: bool,
        intrinsic_basis: Option<CssLength>,
        height_constrained_image_width: Option<f32>,
        image_min_suggestion: Option<f32>,
        basis_content_keyword: bool,
        column_stretched_main: Option<f32>,
        stretched_height: Option<f32>,
    }

    // css-flexbox-2 §6.1: `flex-line-count: N` leaves each line of a
    // multi-line column 1/N of the cross space after N-1 gaps; auto-width
    // items are measured and fit-content sized against it, while their
    // percentages still resolve against the container (WPT
    // `balance-available-size-001`, `balance-percentage-size-001`).
    let line_count_cross = (!is_row && can_wrap && inline_horizontal && node.style.layout.flex_line_count > 1)
        .then(|| {
            let n = node.style.layout.flex_line_count as f32;
            ((content_w - gap_cross * (n - 1.0)) / n).max(0.0)
        });
    // The same for a multi-line row with a definite height: an orthogonal
    // (vertical) item with an auto height measures and lays out its inline
    // content against 1/N of that height (WPT `balance-available-size-002`).
    let row_line_count_cross = (is_row && can_wrap && inline_horizontal && node.style.layout.flex_line_count > 1)
        .then_some(rbox.content_height).flatten()
        .filter(|_| !own_height_indefinite)
        .map(|height| {
            let n = node.style.layout.flex_line_count as f32;
            ((height - gap_cross * (n - 1.0)) / n).max(0.0)
        });
    let orthogonal_line_cross = |child: &WebCore| row_line_count_cross.filter(|_|
        !inline_axis_is_horizontal(child.style.text.writing_mode)
            && child.style.box_.height.is_auto() && child.style.box_.height.intrinsic().is_none());
    let child_paths = collect_flex_children(node);
    let mut items: Vec<FlexItem> = Vec::with_capacity(child_paths.len());
    // In-flow layout cannot change sibling paths without a host callback.
    let reuse_positioned_paths = engine.component_registry.map.is_empty()
        && engine.component_registry.components.is_empty();
    #[cfg(test)]
    let reuse_positioned_paths = reuse_positioned_paths
        && !positioned_path_reuse_tests::baseline_enabled();
    let mut positioned_paths = reuse_positioned_paths.then(Vec::new);
    // Viewport-first: column items stack in order at the content top while
    // measured and laid out, then move to their final offsets. An item that
    // starts below the cutoff waits for a later pass; earlier items lay out
    // their own content against the cutoff moved into their coordinates.
    let column_cutoff = (!is_row && engine.progressive_cutoff.get() > 0.0
        && engine.progressive_eligible.borrow().contains(&node.node_id))
        .then(|| engine.progressive_cutoff.get());
    let mut column_offset = 0.0f32;
    let container_align = flex_align_items(&node.style);

    // Items size against a fixed-but-indefinite container height as against
    // an indefinite one: percentages in their bases and sizes behave as
    // `auto` (WPT `percentage-heights-008`).
    let item_rbox = ResolvedBox {
        content_height: rbox.content_height.filter(|_| !own_height_indefinite),
        ..*rbox
    };
    // One item's collection-stage results at a time, reused by every item.
    let mut prep_box: Box<Option<ItemPrep<'_>>> = Box::new(None);
    for path in child_paths {
        // One item's collection, measurement and record, each in a frame of
        // its own (`crate::stack_frames`). Stage 1 is called from here, so
        // its many captures cost nothing on the measuring path.
        let prep_slot = &mut *prep_box;
        own_frame(|| {
            let rbox = &item_rbox;
            let child = child_mut(node, &path);
            if matches!(child.used_display(), Display::None) {
                clear_layout_subtree(child);
                if let Some(paths) = positioned_paths.as_mut()
                    && matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
                {
                    paths.push(path);
                }
                return;
            }
            if matches!(child.style.box_.position, Position::Absolute | Position::Fixed) {
                if let Some(paths) = positioned_paths.as_mut() { paths.push(path); }
                return;
            }
            // CSS Flexbox §4.1: whitespace-only anonymous flex items are not rendered
            if child.tag == "#text" && child.text.chars().all(|c| c.is_ascii_whitespace()) {
                // Streaming styles can replace a previous paragraph formatter.
                // Its skipped text fragments must not survive as overflow or hits.
                clear_layout_subtree(child);
                return;
            }
            if let Some(cutoff) = column_cutoff && content_y + column_offset > cutoff {
                engine.defer_progressive_child(child, content_x, content_y + column_offset, content_w);
                return;
            }
            let progressive_cutoff = column_cutoff.map(|cutoff| cutoff - column_offset);
            let _progressive_scope = progressive_cutoff.map(|cutoff| engine.scope_progressive_cutoff(cutoff));
            // CSS Flexbox §4: blockify inline-level flex items (temporary — restored after layout)
            let saved_display = child.used_display();
            let normalizes_style = (child.tag != "#text" && saved_display == Display::Inline)
                || child.style.spacing.margin_top.is_auto() || child.style.spacing.margin_right.is_auto()
                || child.style.spacing.margin_bottom.is_auto() || child.style.spacing.margin_left.is_auto();
            // Retain only an already-shared source: keeping a unique Arc would
            // introduce a copy in the normalization pass solely to save it later.
            // Explicit column heights are deliberately mutated during measurement;
            // a weak guard there would add an allocation only to reject reuse.
            let original_style = (normalizes_style && Arc::strong_count(&child.style) > 1
                && (is_row || child.style.box_.height.is_auto())
                && engine.flex_content_height_memo.0.borrow().as_ref()
                    .is_some_and(|memo| memo.eligible.contains(&child.node_id)))
                .then(|| child.style.clone());
            if child.tag != "#text" && matches!(child.used_display(), Display::Inline) {
                std::sync::Arc::make_mut(&mut child.style).box_.display = Display::Block;
            }

            // Flexbox §8.1: an `auto` margin on a flex item absorbs the line's free
            // space — it is NOT the block-level "centre me in my containing block"
            // margin. The item's own layout would resolve it that way and then
            // flexbox would add its share on top, so the item is laid out with the
            // `auto` sides at zero and flexbox does the distribution itself.
            let mut auto_margins = if is_row {
                [
                    child.style.spacing.margin_left.is_auto(),
                    child.style.spacing.margin_right.is_auto(),
                    child.style.spacing.margin_top.is_auto(),
                    child.style.spacing.margin_bottom.is_auto(),
                ]
            } else {
                [
                    child.style.spacing.margin_top.is_auto(),
                    child.style.spacing.margin_bottom.is_auto(),
                    child.style.spacing.margin_left.is_auto(),
                    child.style.spacing.margin_right.is_auto(),
                ]
            };
            if cross_from_far_edge {
                auto_margins.swap(2, 3);
            }
            let saved_margins = if auto_margins.iter().any(|&a| a) {
                let st = std::sync::Arc::make_mut(&mut child.style);
                let saved = [
                    st.spacing.margin_top.clone(),
                    st.spacing.margin_right.clone(),
                    st.spacing.margin_bottom.clone(),
                    st.spacing.margin_left.clone(),
                ];
                if st.spacing.margin_top.is_auto() {
                    st.spacing.margin_top = CssLength::Zero;
                }
                if st.spacing.margin_right.is_auto() {
                    st.spacing.margin_right = CssLength::Zero;
                }
                if st.spacing.margin_bottom.is_auto() {
                    st.spacing.margin_bottom = CssLength::Zero;
                }
                if st.spacing.margin_left.is_auto() {
                    st.spacing.margin_left = CssLength::Zero;
                }
                Some(saved)
            } else {
                None
            };

            // A weak reference makes any Arc::make_mut write change identity,
            // including writes to fields outside flex's temporary overrides.
            let style_source = original_style.map(|original| FlexStyleSource {
                original, temporary: Arc::downgrade(&child.style),
            });

            let child_font = child.style.font_size_px(font_px, root_font_px);
            let mut irb = engine.res_box(&child.style, child_font, content_w, root_font_px);
            // css-box-4 §3, §4: an item's percentage margins and padding refer to
            // the container's inline size, its height when it is vertical, not
            // its physical width (Chrome 157: `padding-top: 10%` on an item of a
            // 100px-tall vertical-rl row is 10px).
            if !inline_horizontal {
                engine.resolve_percentage_edges_against(child, &mut irb, child_font, root_font_px, inline_basis);
            }

            // Outer extra = padding + border + margin on main axis
            let outer_extra = if is_row {
                irb.padding_left
                    + irb.padding_right
                    + irb.border_left
                    + irb.border_right
                    + irb.margin_left
                    + irb.margin_right
            } else {
                irb.padding_top
                    + irb.padding_bottom
                    + irb.border_top
                    + irb.border_bottom
                    + irb.margin_top
                    + irb.margin_bottom
            };

            // Resolve flex-basis → basis_main (content-box size)
            // CSS §9.2.3: A percentage flex-basis resolves against the flex container's
            // inner main size. If that size is indefinite (auto), the percentage is
            // treated as 'auto' (content-based sizing).
            // CSS Sizing §5.1: a definite CROSS size plus an `aspect-ratio` gives a
            // transferred MAIN size, which is what the item uses as its flex base
            // size when neither `flex-basis` nor the main-axis size is set.
            let transferred_main: Option<f32> = match child.style.box_.aspect_ratio {
                Some(ratio) if ratio > 0.0 => {
                    if is_row {
                        if child.style.box_.height.is_auto() {
                            None
                        } else {
                            let raw = engine.res_len(
                                &child.style.box_.height,
                                child_font,
                                rbox.content_height.unwrap_or(0.0),
                                root_font_px,
                            );
                            let cb = if child.style.box_.box_sizing == BoxSizing::BorderBox {
                                (raw - irb.border_top
                                    - irb.border_bottom
                                    - irb.padding_top
                                    - irb.padding_bottom)
                                    .max(0.0)
                            } else {
                                raw.max(0.0)
                            };
                            Some(cb * ratio)
                        }
                    } else if child.style.box_.width.is_auto() {
                        None
                    } else {
                        let raw =
                            engine.res_len(&child.style.box_.width, child_font, content_w, root_font_px);
                        let cb = if child.style.box_.box_sizing == BoxSizing::BorderBox {
                            (raw - irb.border_left
                                - irb.border_right
                                - irb.padding_left
                                - irb.padding_right)
                                .max(0.0)
                        } else {
                            raw.max(0.0)
                        };
                        Some(cb / ratio)
                    }
                }
                _ => None,
            };

            let basis_is_percent_auto =
                !is_row && child.style.layout.flex_basis.has_percentage() && rbox.content_height.is_none();
            // `flex-basis: content` sizes from the content and IGNORES the item's
            // own `width`/`height` (Flexbox §7.2.3), so it skips straight to the
            // content-based branch rather than falling back to the specified size.
            // A percentage basis that has nothing definite to resolve against is
            // treated the same way (§9.2.3 step B): it becomes a CONTENT size, not
            // the item's own `height`, so `flex-basis: 50%` in an auto-height
            // column sizes from the content instead of reading `height`.
            // css-values-5 §6.2: a `calc-size()` basis is sized as its basis
            // keyword here, and the flex base size then passes through its
            // calculation (`calc_size_flex_base`).
            let basis_is_content = matches!(child.style.layout.flex_basis, CssLength::Content)
                || matches!(&child.style.layout.flex_basis,
                    CssLength::CalcSize(value) if value.basis == crate::types::CalcSizeBasis::Content)
                || basis_is_percent_auto;
            // An intrinsic keyword on `flex-basis`, or on the item's own size when
            // the basis is `auto` (Sizing §5). Both read as `auto` everywhere else,
            // so the flex algorithm is the one place that can honour them.
            let intrinsic_basis = child.style.layout.flex_basis.intrinsic().or_else(|| {
                // The item's own size is only the basis when `flex-basis` is
                // `auto`. Reading it unconditionally let `width: min-content`
                // override an explicit `flex-basis: 50px`.
                if flex_basis_defers_to_size(&child.style.layout.flex_basis) {
                    if is_row {
                        child.style.box_.width.intrinsic()
                    } else {
                        child.style.box_.height.intrinsic()
                    }
                } else {
                    None
                }
            }).map(calc_size_basis_keyword);

            let height_constrained_image_width = (is_row
                && child.style.layout.flex_basis.is_auto()
                && child.style.box_.width.is_auto()
                && !child.style.box_.height.is_auto()
                && (!child.style.box_.height.has_percentage() || rbox.content_height.is_some()))
            .then(|| {
                let reference_height = if child.is_image_element() {
                    rbox.content_height.unwrap_or(0.0)
                } else {
                    engine.res_len(&child.style.box_.height, child_font,
                        rbox.content_height.unwrap_or(0.0), root_font_px)
                };
                single_replaced_width_at_height(
                    engine,
                    child,
                    reference_height,
                    child_font,
                    root_font_px,
                )
            })
            .flatten();

            // A stretched image in a definite single-line row: its cross size is
            // definite (Flexbox §9.8) and transfers through the ratio, so both the
            // max-content base size and the transferred size suggestion come from
            // the stretched height, minus margins and edges and clamped by
            // `min/max-height` (WPT `flex-aspect-ratio-img-row-013`).
            let height_constrained_image_width = height_constrained_image_width.or_else(|| {
                // A canvas has a natural ratio too (WPT `relayout-intrinsic-block-size`:
                // a 200x200 canvas in a 100px row is 100px wide).
                // Chrome 154 transfers a canvas's stretched height under
                // `flex-basis: content` too (WPT `flexbox-flex-basis-content-001a`).
                // `flex-basis: content` ignores the item's own `width`.
                let canvas = child.tag == "canvas";
                let content_basis = canvas && matches!(child.style.layout.flex_basis, CssLength::Content);
                if !(is_row && !can_wrap && (child.is_image_element() || canvas)
                    && (child.style.layout.flex_basis.is_auto() || content_basis)
                    && (content_basis || child.style.box_.width.is_auto() && child.style.box_.width.intrinsic().is_none())
                    && child.style.box_.height.is_auto() && child.style.box_.height.intrinsic().is_none()
                    && !auto_margins[2] && !auto_margins[3]
                    && effective_align_self(child, container_align, wrap_reverse) == AlignItems::Stretch)
                { return None; }
                let container_h = rbox.content_height?;
                let (natural_w, natural_h) = engine.intrinsic_dimensions(child)?;
                let ratio = child.style.box_.aspect_ratio
                    .filter(|ratio| *ratio > 0.0 && !child.style.box_.aspect_ratio_auto)
                    .or_else(|| (natural_w > 0.0 && natural_h > 0.0).then(|| natural_w / natural_h))?;
                let (minimum, maximum) = engine.resolved_content_height_limits(
                    &child.style, &irb, Some(container_h), child_font, root_font_px);
                Some((container_h - irb.v_space()).max(0.0).min(maximum).max(minimum) * ratio)
            }).or_else(|| {
                // An unstretched auto-sized image whose natural height a
                // `min/max-height` clamps: its max-content width is the clamped
                // height through the ratio (CSS 2.1 §10.4 constraint table,
                // css-sizing-3 §5.2.2; WPT `percentage-max-height-003`, Chrome 154:
                // a 400x400 image under `max-height: 100%` of 100px is 100x100).
                if !(is_row && child.is_image_element() && child.style.layout.flex_basis.is_auto()
                    && child.style.box_.width.is_auto() && child.style.box_.width.intrinsic().is_none()
                    && child.style.box_.height.is_auto() && child.style.box_.height.intrinsic().is_none()
                    && (!child.style.box_.max_height.is_none() || !child.style.box_.min_height.is_auto()))
                { return None; }
                let (natural_w, natural_h) = engine.intrinsic_dimensions(child)?;
                if !(natural_w > 0.0 && natural_h > 0.0) { return None; }
                let ratio = child.style.box_.aspect_ratio
                    .filter(|ratio| *ratio > 0.0 && !child.style.box_.aspect_ratio_auto)
                    .unwrap_or(natural_w / natural_h);
                let (minimum, maximum) = engine.resolved_content_height_limits(
                    &child.style, &irb, rbox.content_height, child_font, root_font_px);
                let clamped = natural_h.min(maximum).max(minimum);
                ((clamped - natural_h).abs() > 0.01).then_some(clamped * ratio)
            });

            // Flexbox §4.5: a replaced item's content size suggestion is its
            // min-content size, which a definite height (specified, or stretched
            // in a definite single-line row) sends through the ratio whatever the
            // item's own `width` or `flex-basis` (WPT `flexbox-min-width-auto-002a`,
            // `flex-minimum-width-flex-items-013`).
            let image_min_suggestion = (is_row && child.is_image_element()
                && height_constrained_image_width.is_none()).then(|| {
                let height = &child.style.box_.height;
                if !height.is_auto() && height.intrinsic().is_none() {
                    if height.has_percentage() && rbox.content_height.is_none() { return None; }
                    return image_width_at_specified_height(engine, child,
                        rbox.content_height.unwrap_or(0.0), child_font, root_font_px);
                }
                // A percentage width makes the image compressible, which zeroes
                // only its min-content CONTRIBUTION; its min-content size, the
                // content size suggestion, is still the natural width (WPT
                // `flex-aspect-ratio-img-row-017`: `width:100%; flex:0 0 10px`
                // keeps its 100px minimum).
                let natural_for_percentage = || (child.style.box_.width.has_percentage()
                    && height.is_auto() && height.intrinsic().is_none())
                    .then(|| engine.intrinsic_dimensions(child)).flatten()
                    .filter(|(w, h)| *w > 0.0 && *h > 0.0).map(|(w, _)| w);
                if !(height.is_auto() && height.intrinsic().is_none() && !can_wrap
                    && !auto_margins[2] && !auto_margins[3]
                    && effective_align_self(child, container_align, wrap_reverse) == AlignItems::Stretch)
                { return natural_for_percentage(); }
                let Some(container_h) = rbox.content_height else { return natural_for_percentage() };
                let (natural_w, natural_h) = engine.intrinsic_dimensions(child)?;
                let ratio = child.style.box_.aspect_ratio
                    .filter(|ratio| *ratio > 0.0 && !child.style.box_.aspect_ratio_auto)
                    .or_else(|| (natural_w > 0.0 && natural_h > 0.0).then(|| natural_w / natural_h))?;
                let (minimum, maximum) = engine.resolved_content_height_limits(
                    &child.style, &irb, Some(container_h), child_font, root_font_px);
                Some((container_h - irb.v_space()).max(0.0).min(maximum).max(minimum) * ratio)
            }).flatten();

            // The same in a single-line column: a stretched replaced item with a
            // natural ratio has a definite cross size (Flexbox §9.8), so its
            // flex base size is that width, clamped by `min/max-width`, sent
            // through the ratio (§9.2 step 3B; WPT `image-as-flexitem-size-004`:
            // a 16x16 image stretched to 40px is 40px tall).
            // `flex-basis: content` takes the same path whatever the item's
            // `height` (§9.2 step 3B names a used basis of `content`; WPT
            // `flexbox-flex-basis-content-002a`: a stretched 300x20 canvas is
            // 46px wide and 3.07px tall).
            let basis_content_keyword = matches!(child.style.layout.flex_basis, CssLength::Content);
            let column_stretched_main = (!is_row && !can_wrap
                && (basis_content_keyword || child.style.layout.flex_basis.is_auto()
                    && child.style.box_.height.is_auto() && child.style.box_.height.intrinsic().is_none())
                && child.style.box_.width.is_auto() && child.style.box_.width.intrinsic().is_none()
                && child.style.box_.aspect_ratio.is_none()
                && !auto_margins[2] && !auto_margins[3]
                && !LayoutEngine::replaced_lacks_intrinsic_ratio(child)
                && effective_align_self(child, container_align, wrap_reverse) == AlignItems::Stretch)
                .then(|| engine.intrinsic_dimensions(child)).flatten()
                .filter(|(natural_w, natural_h)| *natural_w > 0.0 && *natural_h > 0.0)
                .map(|(natural_w, natural_h)| {
                    let edges = if child.style.box_.box_sizing == BoxSizing::BorderBox {
                        irb.inner_h_space()
                    } else { 0.0 };
                    let limit = |len: &CssLength| (!len.is_auto() && !len.is_none() && len.intrinsic().is_none())
                        .then(|| (engine.res_len(len, child_font, content_w, root_font_px) - edges).max(0.0));
                    let minimum = limit(&child.style.box_.min_width).unwrap_or(0.0);
                    let maximum = limit(&child.style.box_.max_width).unwrap_or(f32::INFINITY).max(minimum);
                    (content_w - irb.h_space()).max(0.0).min(maximum).max(minimum) * natural_h / natural_w
                });
            // Only content with a percentage height can see the difference.
            let stretched_height = (is_row && !can_wrap && child.style.box_.height.is_auto()
                && child.style.box_.height.intrinsic().is_none()
                && !auto_margins[2] && !auto_margins[3]
                && effective_align_self(child, container_align, wrap_reverse) == AlignItems::Stretch
                && (child.effective_children().iter().any(|grandchild| grandchild.style.box_.height.has_percentage())
                    || is_column_wrap_flex(child)))
                .then_some(rbox.content_height).flatten()
                .map(|height| (height - irb.padding_top - irb.padding_bottom - irb.border_top - irb.border_bottom
                    - irb.margin_top - irb.margin_bottom).max(0.0));
            // A percentage height against the row's definite content height is
            // definite too, and percentage-height content inside it sizes from it
            // (WPT `percentage-heights-014`: a `height:100%` canvas in a
            // `height:50%` item of a 200px row makes it 100px wide, Chrome 154).
            let stretched_height = stretched_height.or_else(|| (is_row
                && child.style.box_.height.has_percentage() && child.style.box_.height.intrinsic().is_none()
                && !child.is_text_node() && !child.is_atomic_inline_replaced()
                && child.effective_children().iter().any(|grandchild| grandchild.style.box_.height.has_percentage()))
                .then_some(rbox.content_height).flatten()
                .map(|height| {
                    let resolved = engine.res_len(&child.style.box_.height, child_font, height, root_font_px);
                    let edges = irb.padding_top + irb.padding_bottom + irb.border_top + irb.border_bottom;
                    if child.style.box_.box_sizing == BoxSizing::BorderBox { (resolved - edges).max(0.0) }
                    else { resolved.max(0.0) }
                }));
            let stretched_height = stretched_height.or_else(|| orthogonal_line_cross(child).map(|height|
                (height - irb.padding_top - irb.padding_bottom - irb.border_top - irb.border_bottom
                    - irb.margin_top - irb.margin_bottom).max(0.0)));
            // css-flexbox-1 §9.2 step 3: the available space in a row's cross
            // axis is its definite height, which is an orthogonal (vertical)
            // item's available inline size; its flex base size (its block size)
            // is measured with its lines wrapped at it, as its final layout
            // wraps them (WPT css-grid `row-explicit-placement-008` through its
            // flex reference: "This is some text" in `vertical-rl` with a 10px
            // margin in a 100px-tall row is 36px wide, two lines in 90px; Chrome
            // 157).
            // The same measurement is needed when a vertical column gives
            // a vertical item a definite stretched inline size (§9.8).
            let stretched_height = stretched_height.or_else(|| (is_row
                && !inline_axis_is_horizontal(child.style.text.writing_mode)
                && child.style.box_.height.is_auto() && child.style.box_.height.intrinsic().is_none()
                && (inline_horizontal || (!can_wrap && !auto_margins[2] && !auto_margins[3]
                    && effective_align_self(child, container_align, wrap_reverse) == AlignItems::Stretch)))
                .then_some(rbox.content_height).flatten().filter(|_| !own_height_indefinite)
                .map(|height| {
                    let available = (height - irb.padding_top - irb.padding_bottom - irb.border_top
                        - irb.border_bottom - irb.margin_top - irb.margin_bottom).max(0.0);
                    if inline_horizontal { return available; }
                    let (minimum, maximum) = engine.resolved_content_height_limits(
                        &child.style, &irb, Some(height), child_font, root_font_px);
                    available.min(maximum).max(minimum)
                }));
            *prep_slot = Some(ItemPrep {
                path, saved_display, progressive_cutoff, _progressive_scope, auto_margins, saved_margins,
                style_source, child_font, irb, outer_extra, transferred_main, basis_is_percent_auto,
                basis_is_content, intrinsic_basis, height_constrained_image_width, image_min_suggestion,
                basis_content_keyword, column_stretched_main, stretched_height,
            });
        });
        if prep_box.is_none() { continue; }
        own_frame(|| {
        let prep_slot = &mut *prep_box;
        // Used in place, on the heap: a copy in this frame would sit on the recursion.
        let Some(prep) = prep_slot.as_mut() else { return };
        // Stage 2, here: the measuring layouts (the recursion). Only `prep` and
        // the sizes live across them; the work around them has its own frames.
        let mut cold_layout_height = None;
        let (basis_main, min_main, max_main) = if is_row {
            let child = child_mut(node, &prep.path);
            let no_auto_minimum = legacy_webkit_box && child.tag != "fieldset";
            measure_row_item_main_sizes(engine, child, &prep.irb, RowItemSizing {
                content_w, font_px, root_font_px, child_font: prep.child_font,
                intrinsic_basis: prep.intrinsic_basis.take(), basis_is_content: prep.basis_is_content,
                transferred_main: prep.transferred_main,
                height_constrained_image_width: prep.height_constrained_image_width,
                image_min_suggestion: prep.image_min_suggestion, stretched_height: prep.stretched_height,
                no_auto_minimum,
            })
        } else {
            let mut measured_content_height = None;
            // The flex base size, or `None` when it is the measured content height.
            let (measure_w, basis) = own_frame(|| {
                let rbox = &item_rbox;
                let child = child_ref(node, &prep.path);
                let irb = &prep.irb;
                let child_font = prep.child_font;
                let measure_w = line_count_cross.filter(|_| child.style.box_.width.is_auto()).unwrap_or(content_w);
                // Anonymous text is a block container (Flexbox section 4): intrinsic
                // sizing handles whitespace, with no extra spaces between flex items.
                let basis = if let Some(t) = prep.column_stretched_main.filter(|_| prep.basis_content_keyword) {
                    Some(t)
                } else if prep.intrinsic_basis.is_some() || prep.basis_is_content {
                    None
                } else if !child.style.layout.flex_basis.is_auto() && !prep.basis_is_percent_auto {
                    let raw = engine.res_len(
                        &child.style.layout.flex_basis,
                        child_font,
                        rbox.content_height.unwrap_or(0.0),
                        root_font_px,
                    );
                    Some(if child.style.box_.box_sizing == BoxSizing::BorderBox {
                        (raw - irb.border_top - irb.border_bottom - irb.padding_top - irb.padding_bottom)
                            .max(0.0)
                    } else {
                        raw.max(0.0)
                    })
                } else if !child.style.box_.height.is_auto()
                    && !(child.style.box_.height.has_percentage() && rbox.content_height.is_none()) {
                    // An indefinite percentage height falls through to content sizing;
                    // a definite (including grid-forced) height is the percentage basis.
                    let main_ref = rbox.content_height.unwrap_or(0.0);
                    let raw = engine.res_len(&child.style.box_.height, child_font, main_ref, root_font_px);
                    Some(if child.style.box_.box_sizing == BoxSizing::BorderBox {
                        (raw - irb.border_top - irb.border_bottom - irb.padding_top - irb.padding_bottom)
                            .max(0.0)
                    } else {
                        raw.max(0.0)
                    })
                } else {
                    // Otherwise content-based: a column needs the actual height,
                    // so a full layout measures it.
                    prep.transferred_main.or(prep.column_stretched_main)
                };
                (measure_w, basis)
            });
            let basis_main = basis.unwrap_or_else(|| {
                let child = child_ref(node, &prep.path);
                let minimum = (inline_horizontal && !inline_axis_is_horizontal(child.style.text.writing_mode)
                    && matches!(prep.intrinsic_basis, Some(CssLength::MinContent | CssLength::FitContent))
                    && matches!(child.used_display(), Display::Block | Display::FlowRoot)
                    && !child.is_atomic_inline_replaced())
                    .then(|| measure_orthogonal_column_basis_minimum(engine, child, measure_w, font_px, root_font_px));
                if matches!(prep.intrinsic_basis, Some(CssLength::MinContent))
                    && let Some(minimum) = minimum
                {
                    return minimum;
                }
                let (height, retains_geometry) = measure_column_content_basis(
                    engine, child_mut(node, &prep.path), measure_w, content_x, content_y, font_px, root_font_px);
                measured_content_height = Some(height);
                cold_layout_height = retains_geometry.then_some(height);
                let available = item_rbox.content_height
                    .map_or(height, |height| (height - prep.irb.v_space()).max(0.0));
                minimum.map_or(height, |minimum| height.min(available).max(minimum))
            });
            let basis_main = if let CssLength::CalcSize(_) = &child_ref(node, &prep.path).style.layout.flex_basis {
                calc_size_flex_base(engine, child_ref(node, &prep.path), false, false, basis_main,
                    item_rbox.content_height.map(|height| (height - prep.irb.v_space()).max(0.0)), &prep.irb,
                    item_rbox.content_height.unwrap_or(0.0), prep.child_font, root_font_px)
            } else { basis_main };
            let (intrinsic_limit, stretched_image_height) = own_frame(|| {
                let child = child_ref(node, &prep.path);
                let irb = &prep.irb;
                let auto_margins = prep.auto_margins;
                // css-sizing-3 §3.1: in the block axis every intrinsic keyword is the
                // item's content height, so `min-height`/`max-height: min-content`
                // clamp the flexed size to it rather than reading as auto/none.
                let intrinsic_limit = child.style.box_.min_height.intrinsic().is_some()
                    || child.style.box_.max_height.intrinsic().is_some();
                // A stretched image in a single-line column has a definite width
                // (Flexbox §9.8), so its content height is that width through its
                // ratio, not its natural height (WPT `flex-minimum-height-flex-items-023`:
                // a 300x150 image in a 100px column under `min-height: min-content`
                // is 50px tall; Chrome 154).
                let stretched_image_height = (intrinsic_limit && !can_wrap && child.is_image_element()
                    && child.style.box_.width.is_auto() && child.style.box_.width.intrinsic().is_none()
                    && !auto_margins[2] && !auto_margins[3]
                    && effective_align_self(child, container_align, wrap_reverse) == AlignItems::Stretch)
                    .then(|| engine.intrinsic_dimensions(child)).flatten()
                    .filter(|&(w, h)| w > 0.0 && h > 0.0)
                    .map(|(w, h)| (content_w - irb.h_space()).max(0.0) * h / w);
                (intrinsic_limit, stretched_image_height)
            });
            let intrinsic_content = intrinsic_limit.then(|| stretched_image_height.unwrap_or_else(||
                *measured_content_height.get_or_insert_with(|| {
                let (height, fresh) = measure_content_height_with_geometry(
                    engine, child_mut(node, &prep.path), content_w, content_x, content_y, font_px, root_font_px);
                cold_layout_height = fresh.then_some(height);
                height
            })));
            // The limits, and the minimum unless it is the automatic one measured
            // from the content.
            let (max_main, min_main) = own_frame(|| {
                let rbox = &item_rbox;
                let child = child_ref(node, &prep.path);
                let irb = &prep.irb;
                let child_font = prep.child_font;
                // For border-box items, min/max refer to the border box; convert to content-box.
                let bb_main = if child.style.box_.box_sizing == BoxSizing::BorderBox {
                    irb.padding_top + irb.padding_bottom + irb.border_top + irb.border_bottom
                } else {
                    0.0
                };
                let max_main: f32 = if let (Some(content), true) =
                    (intrinsic_content, child.style.box_.max_height.intrinsic().is_some()) {
                        content
                    } else if !child.style.box_.max_height.is_none() && !child.style.box_.max_height.is_auto()
                        // A percentage against an indefinite container height is
                        // `none`; against a definite one it resolves (WPT
                        // `percentage-max-height-001`: `max-height:100%` on an image
                        // in a 100px column was resolved against zero).
                        && !(child.style.box_.max_height.has_percentage() && rbox.content_height.is_none()) {
                        let v = engine.res_len(&child.style.box_.max_height, child_font,
                            rbox.content_height.unwrap_or(0.0), root_font_px);
                        (v - bb_main).max(0.0)
                    } else {
                        f32::MAX
                };
                // Flexbox §4.5, the CONTENT-BASED MINIMUM SIZE: see `flex_auto_min_main`.
                // The SPECIFIED size suggestion: a percentage against an indefinite
                // container main size is not definite, so it is no suggestion at all.
                let specified_sugg: Option<f32> = {
                    let len = &child.style.box_.height;
                    let definite = !len.is_auto()
                        && len.intrinsic().is_none()
                        && !(len.has_percentage() && rbox.content_height.is_none());
                    if definite {
                        let basis = rbox.content_height.unwrap_or(0.0);
                        let v = engine.res_len(len, child_font, basis, root_font_px);
                        Some((v - bb_main).max(0.0))
                    } else {
                        None
                    }
                };
                let min_main: Result<f32, (Option<f32>, bool)> = if let (Some(content), true) =
                    (intrinsic_content, child.style.box_.min_height.intrinsic().is_some()) {
                        Ok(content)
                    } else if !child.style.box_.min_height.is_auto() {
                        let v = engine.res_len(&child.style.box_.min_height, child_font,
                            rbox.content_height.unwrap_or(0.0), root_font_px);
                        Ok((v - bb_main).max(0.0))
                    } else if !matches!(child.style.box_.overflow_y, Overflow::Visible | Overflow::Clip) {
                        // overflow: hidden/scroll/auto → automatic minimum is 0
                        Ok(0.0)
                    } else {
                        // In a column the content size suggestion is the item's content
                        // HEIGHT, which only a layout can report. Measuring it here puts
                        // the minimum into `min_main`, where §9.7's min-violation loop
                        // enforces it — the old deferred pass read the height back AFTER
                        // the item had already been forced to its flexed size, so it
                        // always saw that size and the minimum never applied.
                        // Either cap annihilates the content and transferred suggestions.
                        // Inspect only already-resolved values, without a subtree proof.
                        let zero_cap = max_main == 0.0 || specified_sugg == Some(0.0)
                            || (legacy_webkit_box && child.tag != "fieldset");
                        #[cfg(test)]
                        let zero_cap = zero_cap
                            && !FLEX_ZERO_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.get());
                        // As in a row, a nonshrinking item's automatic minimum cannot
                        // affect wrapping or resolution when its cap is no larger than
                        // the base. Avoid the entire mutable height measurement, while
                        // retaining it for content-based bases and callback subtrees.
                        let minimum_cap = specified_sugg.unwrap_or(f32::MAX).min(max_main);
                        // A `calc-size()` minimum can exceed the base, so it is never inert.
                        let inert_minimum = child.style.layout.flex_shrink == 0.0
                            && !matches!(child.style.box_.min_height, CssLength::CalcSize(_))
                            && child.style.layout.flex_grow >= 0.0 && child.style.layout.flex_grow.is_finite()
                            && basis_main.is_finite()
                            && minimum_cap.is_finite() && minimum_cap <= basis_main
                            && engine.flex_content_height_memo.0.borrow().as_ref()
                                .is_some_and(|memo| memo.eligible.contains(&child.node_id));
                        #[cfg(test)]
                        let inert_minimum = inert_minimum
                            && !FLEX_INERT_COLUMN_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.get());
                        if zero_cap || inert_minimum { Ok(0.0) } else { Err((specified_sugg, child.is_image_element())) }
                };
                (max_main, min_main)
            });
            let min_main = match min_main {
                Ok(min_main) => min_main,
                Err((specified_sugg, replaced_item)) => flex_auto_min_main(
                    measured_content_height.unwrap_or_else(|| {
                        let (height, fresh) = measure_content_height_with_geometry(
                            engine, child_mut(node, &prep.path), content_w, content_x, content_y, font_px, root_font_px);
                        #[cfg(test)]
                        let fresh = fresh && !FLEX_MINIMUM_MEASUREMENT_TICKET_DISABLED.with(|flag| flag.get());
                        cold_layout_height = fresh.then_some(height);
                        height
                    }),
                    prep.transferred_main, replaced_item, specified_sugg, max_main),
            };
            // css-values-5 §6.2: a `calc-size()` minimum (or intrinsic-basis
            // maximum) passes its basis' size, the automatic minimum or the
            // content height, through its calculation (WPT `calc-size-flex-004…006`).
            let child = child_ref(node, &prep.path);
            let min_main = if let CssLength::CalcSize(_) = &child.style.box_.min_height {
                super::calc_size_through(engine, &child.style.box_.min_height, &child.style, min_main,
                    prep.irb.inner_v_space(), item_rbox.content_height.unwrap_or(0.0), prep.child_font, root_font_px)
            } else { min_main };
            let max_main = if let CssLength::CalcSize(value) = &child.style.box_.max_height
                && value.intrinsic_basis().is_some() {
                super::calc_size_through(engine, &child.style.box_.max_height, &child.style, max_main,
                    prep.irb.inner_v_space(), item_rbox.content_height.unwrap_or(0.0), prep.child_font, root_font_px)
            } else { max_main };
            (basis_main, min_main, max_main)
        };
        let (basis_main, min_main, max_main) = if child_ref(node, &prep.path).used_display() == Display::Table {
            let child = child_mut(node, &prep.path);
            let measure_w = line_count_cross.filter(|_| child.style.box_.width.is_auto()).unwrap_or(content_w);
            table_item_main_sizes(engine, child, is_row, (basis_main, min_main, max_main),
                &prep.irb, (measure_w, content_x, content_y), font_px, root_font_px)
        } else { (basis_main, min_main, max_main) };
        // Stage 3, in a frame of its own: the item's record. The progressive
        // cutoff scope in `prep` ends with it, as it covered the measuring.
        own_frame(|| {
            let Some(ItemPrep { path, saved_display, progressive_cutoff, _progressive_scope, auto_margins,
                saved_margins, style_source, child_font, irb, outer_extra, stretched_height, .. }) = prep_slot.take()
                else { return };
            let child = child_mut(node, &path);
            // An inline `<svg>` with only a viewBox ratio has no natural width;
            // its max-content base size in a row is the stretch-fit width
            // (css-sizing-3 §5.1, CSS 2.1 §10.3.2), with a definite `max-height`
            // or `min-height` transferred through the ratio. A definite stretched
            // cross size is transferred by the image path instead (Chrome 154;
            // WPT `flex-aspect-ratio-img-row-015`, `svg-root-as-flex-item-002`).
            let basis_main = if is_row && stretched_height.is_none() && child.tag == "svg"
                && child.style.layout.flex_basis.is_auto() && child.style.box_.width.is_auto()
                && child.style.box_.height.is_auto()
                && LayoutEngine::is_ratio_only_svg(child)
            {
                let ratio = child.svg_viewbox_w / child.svg_viewbox_h;
                let limit = |len: &CssLength| (!len.is_auto() && !len.is_none() && !len.has_percentage()
                    && len.intrinsic().is_none())
                    .then(|| engine.res_len(len, child_font, 0.0, root_font_px).max(0.0) * ratio);
                let mut basis = (content_w - irb.h_space()).max(0.0);
                if let Some(max) = limit(&child.style.box_.max_height) { basis = basis.min(max); }
                if let Some(min) = limit(&child.style.box_.min_height) { basis = basis.max(min); }
                basis
            } else { basis_main };
            let hyp = basis_main.max(min_main).min(max_main);
            // A collapsed item is a zero-size strut on the main axis (§4.4).
            let collapsed = child.style.text.visibility_collapse;
            let strut_main = hyp;
            let (basis_main, hyp, min_main, max_main, outer_extra) = if collapsed {
                (0.0, 0.0, 0.0, 0.0, 0.0)
            } else {
                (basis_main, hyp, min_main, max_main, outer_extra)
            };
            let auto_margins = if collapsed { [false, false, auto_margins[2], auto_margins[3]] } else { auto_margins };

            items.push(FlexItem {
                path,
                order: child.style.layout.order,
                flex_grow: if collapsed { 0.0 } else { child.style.layout.flex_grow },
                flex_shrink: if collapsed { 0.0 } else { child.style.layout.flex_shrink },
                base_main: basis_main,
                hyp,
                min_main,
                max_main,
                outer_extra,
                main_used: hyp,
                cross_size: 0.0,
                baseline_off: None,
                baseline_far: false,
                last_baseline_side_resolved: false,
                strut_baseline: None,
                early_stretch_height: None,
                memo_cross_size: None,
                cold_layout_height,
                main_pos: 0.0,
                cross_pos: 0.0,
                saved_width: child.style.box_.width.clone(),
                saved_height: child.style.box_.height.clone(),
                saved_display,
                style_source,
                auto_margins,
                used_auto_margins: [0.0; 4],
                saved_margins,
                progressive_cutoff,
                collapsed,
                strut_main,
                main_indefinite: !is_row && !column_main_definite
                    && !column_flex_basis_is_definite(child),
            });
            // Eligible columns have no free space or growth: items keep their
            // hypothetical sizes.
            column_offset += hyp + outer_extra + gap_main;
        });
        });
    }

    // Sort by order (stable)
    items.sort_by(|a, b| a.order.cmp(&b.order));

    // Sizing §4.3: an automatic ratio-dependent minimum is content-based.
    // Reuse the column's hypothetical sizes, measured without a block basis.
    // Percentage main sizes/gaps and non-auto bases need a separate intrinsic
    // constraint pass; do not feed their ratio-resolved values into this floor.
    let mut auto_min_box = *rbox;
    if ratio_auto_minimum && !is_row && !can_wrap
        && !node.style.layout.row_gap.has_percentage()
        && items.iter().all(|item| {
            let child = child_ref(node, &item.path);
            !item.saved_height.has_percentage() && child.style.layout.flex_basis.is_auto()
                && !child.style.box_.min_height.has_percentage()
                && !child.style.box_.max_height.has_percentage()
        })
    {
        let minimum = items.iter().map(|item| item.hyp + item.outer_extra).sum::<f32>()
            + gap_main * items.len().saturating_sub(1) as f32;
        let height = auto_min_box.content_height.unwrap_or(0.0)
            .max(minimum).clamp(height_limits.0, height_limits.1);
        auto_min_box.content_height = Some(height);
        definite_main = Some(height);
    }
    let rbox = &auto_min_box;

    struct FlexLine {
        start: usize, // index into items
        count: usize,
        main_used: f32,
        cross_size: f32,
        cross_offset: f32,
    }

    /// Use the final flex placements. Each item gap ends at the midpoint
    /// of the adjoining line gap, which also carries the crossing rule.
    #[inline(never)]
    fn flex_gap_rules(
        items: &[FlexItem], lines: &[FlexLine], widths: [f32; 2],
        physical_row: bool, logical_row: bool, main_reversed: bool,
        wrap_reversed: bool, cross_reversed: bool, container_cross: f32,
        content: Rect,
    ) -> GapRuleGeometry {
        let main = usize::from(!logical_row);
        let cross = 1 - main;
        let main_extent = if physical_row { content.w } else { content.h };
        let mut rects = [Vec::new(), Vec::new()];
        let rect = |main, cross, main_size, cross_size| {
            let cross = if cross_reversed { container_cross - cross - cross_size } else { cross };
            if physical_row {
                Rect::new(content.x + main, content.y + cross, main_size, cross_size)
            } else {
                Rect::new(content.x + cross, content.y + main, cross_size, main_size)
            }
        };
        let line_at = |index| &lines[if wrap_reversed { lines.len() - 1 - index } else { index }];
        let mut counts = [0; 2];
        // Iterate in placement order, even when the committed line stack
        // and item coordinates run in the opposite physical direction.
        for (line_index, line) in lines.iter().enumerate() {
            let i = if wrap_reversed { lines.len() - 1 - line_index } else { line_index };
            let cross_start = line.cross_offset;
            let cross_end = cross_start + line.cross_size;
            let band_start = if i == 0 { cross_start } else {
                let preceding = line_at(i - 1);
                (preceding.cross_offset + preceding.cross_size + cross_start) * 0.5
            };
            let band_end = if i + 1 == lines.len() { cross_end }
                else { (cross_end + line_at(i + 1).cross_offset) * 0.5 };
            if line_index > 0 && widths[cross] > 0.0 && main_extent > 0.0 {
                let center = if wrap_reversed { band_end } else { band_start };
                rects[cross].push(GapRuleSegment {
                    rect: rect(0.0, center - widths[cross] * 0.5, main_extent, widths[cross]),
                    index: counts[cross],
                });
                counts[cross] += 1;
            }

            if widths[main] <= 0.0 { continue; }
            let line_items = &items[line.start..line.start + line.count];
            let mut preceding = None;
            for item in line_items.iter().filter(|item| !item.collapsed) {
                let start = item.main_pos - item.used_auto_margins[0];
                let end = item.main_pos + item.main_used + item.outer_extra + item.used_auto_margins[1];
                if let Some((previous_start, previous_end)) = preceding {
                    if band_end > band_start {
                        let center = if main_reversed { (previous_start + end) * 0.5 }
                            else { (previous_end + start) * 0.5 };
                        rects[main].push(GapRuleSegment {
                            rect: rect(center - widths[main] * 0.5, band_start, widths[main], band_end - band_start),
                            index: counts[main],
                        });
                    }
                    counts[main] += 1;
                }
                preceding = Some((start, end));
            }
        }
        GapRuleGeometry { rects, counts, widths, columns_horizontal: physical_row != logical_row }
    }
    // Main sizes and flex lines, in a frame of their own (`crate::stack_frames`).
    let (flex_min_h, flex_max_h, orthogonal_inline_h, vertical_inline_h, inline_basis, mut lines, break_limit, effective_main_size) = match own_frame(|| {
    // Shrink-to-fit for inline-flex with auto width: content_w = sum of item intrinsic sizes
    // A vertical container's auto width is its block size, here the main
    // size: the items' hypothetical sizes in one line, with their
    // percentage margins and padding resolved against the inline size
    // (css-flexbox-1 §9.9.1, css-sizing-3 §5.2.1; WPT css-flexbox
    // `percentage-padding-004`: a column-wrap container in a 100px-tall
    // vertical-rl block is 115px wide with its item's `padding-right: 10%`
    // and its own 5%, Chrome 157 too). The pre-measured max-content width
    // counted those percentages as zero, so the item overflowed.
    let auto_block_main = auto_block_width && is_row;
    if (shrink_to_fit || auto_block_main) && is_row && !items.is_empty() {
        let visible = items.iter().filter(|item| !item.collapsed).count();
        let gaps = gap_main * visible.saturating_sub(1) as f32;
        let mut total: f32 = items.iter().map(|i| i.hyp + i.outer_extra).sum::<f32>() + gaps;
        // A balanced row with a minimum line count wider than one line is
        // only as wide as its longest balanced line (css-flexbox-2 §6.1).
        let min_lines = (node.style.layout.flex_line_count.max(1) as usize).min(items.len());
        if node.style.layout.flex_wrap.is_balance() && min_lines > 1 {
            let sizes: Vec<f32> = items.iter().map(|item| (item.hyp + item.outer_extra).max(0.0)).collect();
            let visible: Vec<bool> = items.iter().map(|item| !item.collapsed).collect();
            if let Some(longest) = balanced_longest_line(&sizes, &visible, gap_main, min_lines) {
                total = total.min(longest);
            }
        }
        // Flexbox §9.9.1: each item's min-content contribution is its
        // min-content size clamped by its min/max main size (and floored at its
        // base size when it cannot shrink); a single line needs their sum, a
        // wrapping container their largest.
        let contributions = items.iter().filter(|item| !item.collapsed).map(|item| {
            let child = child_ref(node, &item.path);
            let child_font = child.style.font_size_px(font_px, root_font_px);
            let margins = [&child.style.spacing.margin_left, &child.style.spacing.margin_right].into_iter()
                .filter(|margin| !margin.is_auto())
                .map(|margin| engine.res_len(margin, child_font, containing_w, root_font_px))
                .sum::<f32>();
            let edges = (item.outer_extra - margins).max(0.0);
            let content = (engine.min_content_width(child, font_px, root_font_px) - edges).max(0.0);
            let mut size = content.max(item.min_main).min(item.max_main);
            if item.flex_shrink == 0.0 { size = size.max(item.hyp); }
            size + item.outer_extra
        });
        let min_content = if can_wrap { contributions.fold(0.0, f32::max) }
            else { contributions.sum::<f32>() + gaps };
        let max_w = (containing_w - rbox.h_space() - gutter_left - gutter_right).max(0.0);
        content_w = if auto_block_main && !shrink_to_fit {
            // The vertical bar gutters sit inside the content box, so
            // `min-width`/`max-width` limit the items and the bars together
            // (Chrome 157: a vertical-rl `column` scroller of 120px items
            // with `max-width: 100px` is 104px wide with 10px bars).
            let gutters = gutter_left + gutter_right;
            ((total + gutters).min(clamp_max_w).max(clamp_min_w) - gutters).max(0.0)
        } else {
            total.min(max_w.max(min_content))
        };
        definite_main = Some(content_w);
    }

    let (flex_min_h, flex_max_h) = height_limits;

    // css-writing-modes-4 §7.3.1: a vertical container's auto height is its
    // inline size, fit-content against the available inline space (the
    // containing block's definite height, else the limit its parent derived
    // from the ICB): its items' hypothetical main sizes in one line, floored
    // at the largest one when it wraps. That size is definite for the main
    // axis, and the inline-axis gap resolves against it (WPT css-flexbox
    // `flexbox-column-row-gap-004`: a vertical-lr row wrap of two 50px items
    // with `column-gap: 10%` is 100px tall and wraps, Chrome 157 too).
    let mut orthogonal_inline_h = None;
    if !is_row && !inline_horizontal && rbox.content_height.is_none() && !own_height_indefinite
        && node.style.box_.height.is_auto() && node.style.box_.height.intrinsic().is_none()
        && !items.is_empty()
    {
        let available = (c.available_height.or(c.orthogonal_inline_limit).unwrap_or_else(|| {
            crate::types::length::note_layout_viewport_read();
            engine.viewport_h
        }) - rbox.v_space()).max(0.0);
        let visible = items.iter().filter(|item| !item.collapsed).count();
        let sizes = items.iter().filter(|item| !item.collapsed).map(|item| item.hyp + item.outer_extra);
        let total = sizes.clone().sum::<f32>() + gap_main * visible.saturating_sub(1) as f32;
        let min_content = if can_wrap { sizes.fold(0.0, f32::max) } else { total };
        let height = total.min(available.max(min_content)).max(flex_min_h).min(flex_max_h).max(0.0);
        orthogonal_inline_h = Some(height);
        definite_main = Some(height);
        if flex_direction_is_row && node.style.layout.column_gap.has_percentage() {
            gap_main = node.style.layout.column_gap.resolve_vp(font_px, height, root_font_px,
                engine.viewport_w, engine.viewport_h);
        }
    }
    // css-sizing-3 §5.2.1: that inline size, once resolved, is the basis of
    // the items' percentage margins and padding in their layout (their
    // intrinsic contributions above treated them as zero); a definite height
    // stays the basis (test `a_vertical_flex_containers_auto_width_grows_
    // with_its_items_percentage_padding`: `padding-right: 10%` on a
    // horizontal item of a 100px-tall vertical-rl row is 10px).
    let vertical_inline_h = if inline_horizontal { None } else {
        rbox.content_height.filter(|_| !own_height_indefinite).or(orthogonal_inline_h).or(stretch_inline_h)
    };
    let inline_basis = vertical_inline_h.unwrap_or(inline_basis);

    if items.is_empty() {
        // An empty editing host still has a line (as `block.rs` gives its
        // empty editing hosts): one strut line of block size, its width in
        // a vertical mode (WPT `flex-container-line-if-empty-vertical-
        // writing-mode`; Chrome 157 gives the horizontal one 20px too).
        let editing_line = crate::layout::inline_layout::is_empty_editing_host(node).then(||
            crate::layout::inline_layout::strut_line_height(engine, node, font_px, root_font_px, 0.0));
        if let Some(line) = editing_line.filter(|_| !inline_horizontal && rbox.content_width.is_none()) {
            content_w = content_w.max(line);
        }
        let ch = if let Some(h) = rbox.content_height {
            h
        } else if let Some(line) = editing_line.filter(|_| inline_horizontal) {
            line
        } else if let Some(ratio) = node.style.box_.aspect_ratio {
            if ratio > 0.0 {
                (content_w / ratio).max(0.0)
            } else {
                0.0
            }
        } else {
            0.0
        };
        let ch = ch.max(flex_min_h).min(flex_max_h).max(0.0);
        finish_flex(node, rbox, content_x - gutter_left, content_y,
            content_w + gutter_left + gutter_right, ch + flex_hbar);
        node.layout.set_collapsed_margins(rbox.margin_top, rbox.margin_bottom);
        layout_abs_children(engine, node, font_px, root_font_px, positioned_paths.take(), auto_gutter);
        return Err(node.layout.margin_rect.h);
    }

    // ── Wrap into flex lines ──────────────────────────────────────────────────


    let mut lines: Vec<FlexLine> = Vec::new();
    // The available main size lines break against. An INDEFINITE main size
    // never forces a break: the line has infinite room, so every item stays
    // on it (Flexbox §9.2). A multi-line column whose height is indefinite
    // breaks against its `max-height` instead (Chrome 154 and WPT
    // `flexbox-flex-wrap-flexing-002`; `min-height` still never forces a
    // break, see `definite_main`).
    let break_limit = definite_main.unwrap_or(if !is_row && col_max_main < f32::MAX {
        col_max_main.max(col_min_main)
    } else {
        f32::INFINITY
    });
    // css-flexbox-2 §9.3 step 5: a balanced container takes as many lines as
    // greedy collection would with sizes floored at zero, at least its
    // minimum flex line count, then balances the items across them (§9.7).
    if node.style.layout.flex_wrap.is_balance() && items.len() > 1 {
        let sizes: Vec<f32> = items.iter().map(|item| (item.hyp + item.outer_extra).max(0.0)).collect();
        let visible: Vec<bool> = items.iter().map(|item| !item.collapsed).collect();
        let mut greedy = 0usize;
        let (mut used, mut shown, mut count) = (0.0f32, 0usize, 0usize);
        for (size, &vis) in sizes.iter().zip(&visible) {
            let gap = if shown > 0 && vis { gap_main } else { 0.0 };
            if count > 0 && used + gap + size > break_limit {
                greedy += 1;
                (used, shown, count) = (0.0, 0, 0);
            }
            let gap = if shown > 0 && vis { gap_main } else { 0.0 };
            used += gap + size;
            if vis { shown += 1; }
            count += 1;
        }
        if count > 0 { greedy += 1; }
        let line_count = greedy.max((node.style.layout.flex_line_count.max(1) as usize).min(items.len()));
        if line_count > 1
            && let Some(counts) = balance_flex_lines(&sizes, &visible, gap_main, break_limit, line_count)
        {
            let mut start = 0usize;
            for count in counts {
                let mut main_used = 0.0f32;
                let mut shown = 0usize;
                for item in &items[start..start + count] {
                    let gap = if shown > 0 && !item.collapsed { gap_main } else { 0.0 };
                    main_used += gap + item.hyp + item.outer_extra;
                    if !item.collapsed { shown += 1; }
                }
                lines.push(FlexLine { start, count, main_used, cross_size: 0.0, cross_offset: 0.0 });
                start += count;
            }
        }
    }
    if lines.is_empty() {
        let mut i = 0;
        while i < items.len() {
            let mut line = FlexLine {
                start: i,
                count: 0,
                main_used: 0.0,
                cross_size: 0.0,
                cross_offset: 0.0,
            };
            let mut count = 0usize;
            // Gaps sit between uncollapsed items only (WPT `gap-collapse`).
            let mut visible = 0usize;
            while i < items.len() {
                let item_outer = items[i].hyp + items[i].outer_extra;
                let item_gap = if visible > 0 && !items[i].collapsed { gap_main } else { 0.0 };
                let total_with_gap = line.main_used + item_gap + item_outer;
                let definite = break_limit;
                // Flexbox 9.3 packs outer hypothetical sizes, including the
                // complete margin box; flex shrinking happens after wrapping.
                if can_wrap
                    && count > 0
                    && total_with_gap > definite
                {
                    break;
                }
                line.main_used += item_gap + item_outer;
                if !items[i].collapsed { visible += 1; }
                count += 1;
                i += 1;
            }
            line.count = count;
            lines.push(line);
        }
    }

    // An indefinite main size becomes definite once the lines are known: it is
    // the largest line's main size, clamped by the container's own main-axis
    // min/max (Flexbox §9.2 step 4 + §9.9). Everything downstream — flexing,
    // `justify-content` free space — works from that resolved number.
    let effective_main_size = match definite_main {
        Some(m) => m,
        None => {
            let mut ms = 0.0f32;
            for line in &lines {
                ms = ms.max(line.main_used);
            }
            // css-values-5 §6.2: a column's `height: calc-size(…)` takes the
            // lines' size for `size` once they are collected against the
            // indefinite main size (WPT `calc-size-flex-008`: one line).
            let ms = if !is_row && let CssLength::CalcSize(_) = &node.style.box_.height {
                super::calc_size_through(engine, &node.style.box_.height, &node.style, ms, rbox.inner_v_space(),
                    c.available_height.unwrap_or(0.0), font_px, root_font_px)
            } else { ms };
            ms.max(col_min_main).min(col_max_main)
        }
    };

    Ok((flex_min_h, flex_max_h, orthogonal_inline_h, vertical_inline_h, inline_basis, lines, break_limit, effective_main_size))
    }) {
        Ok(lines) => lines,
        Err(height) => return height,
    };
    // Flexible lengths, in a frame of their own (`crate::stack_frames`).
    let (aspect_cross_size, item_available_height) = own_frame(|| {
    // ── Resolve flexible lengths per line ─────────────────────────────────────

    let mut resolve_scratch = FlexResolveScratch::default();
    for line in &lines {
        let free_space = effective_main_size - line.main_used;
        let growing = free_space > 0.0;
        let range = line.start..line.start + line.count;

        // CSS Flexbox §9.7. An item is frozen once its size is final: either it
        // has no flex factor on the active side, or its flex base size already
        // sits past the hypothetical size in the direction we would move it.
        resolve_scratch.begin_line(line.count);
        for idx in range.clone() {
            let it = &items[idx];
            let factor = if growing {
                it.flex_grow
            } else {
                it.flex_shrink
            };
            let past = if growing {
                it.base_main > it.hyp
            } else {
                it.base_main < it.hyp
            };
            resolve_scratch.frozen.push(factor <= 0.0 || past);
        }
        for idx in range.clone() {
            items[idx].main_used = items[idx].hyp;
        }

        // §9.7 step 4, the INITIAL free space: measured once, before any item
        // has flexed, and kept for the whole loop. Step 5b needs it to cap the
        // distribution when the flex factors sum to less than one.
        let initial_free = {
            let visible = items[range.clone()].iter().filter(|item| !item.collapsed).count();
            let mut used = gap_main * visible.saturating_sub(1) as f32;
            for (j, idx) in range.clone().enumerate() {
                used += items[idx].outer_extra
                    + if resolve_scratch.frozen[j] {
                        items[idx].main_used
                    } else {
                        items[idx].base_main
                    };
            }
            effective_main_size - used
        };

        // Repeat until every item is frozen: distribute the free space over the
        // unfrozen items, clamp each to its min/max, and freeze whichever items
        // violated their clamp in the direction of the total violation. Their
        // clamped size then feeds the next round's free space, so a maxed-out
        // item hands its surplus to its siblings instead of leaving overflow.
        while resolve_scratch.frozen.iter().any(|f| !f) {
            let mut used = 0.0f32;
            for (j, idx) in range.clone().enumerate() {
                used += items[idx].outer_extra
                    + if resolve_scratch.frozen[j] {
                        items[idx].main_used
                    } else {
                        items[idx].base_main
                    };
            }
            let visible = items[range.clone()].iter().filter(|item| !item.collapsed).count();
            used += gap_main * visible.saturating_sub(1) as f32;
            let mut free = effective_main_size - used;

            let (total, factor_sum) = unfrozen_factor_sums(
                &resolve_scratch.frozen, growing, |index| {
                    let item = &items[line.start + index];
                    (item.flex_grow, item.flex_shrink, item.base_main)
                },
            );

            // §9.7 step 5b: flex factors below one distribute only that
            // FRACTION of the initial free space, so `flex: 0.5 0 0` in a 300px
            // row takes 150px and leaves the rest of the line empty rather than
            // swallowing everything the way a factor of 1 would.
            if factor_sum < 1.0 {
                let scaled = initial_free * factor_sum;
                if scaled.abs() < free.abs() {
                    free = scaled;
                }
            }

            let mut violation = 0.0f32;
            resolve_scratch.begin_round();
            let min_violators = &mut resolve_scratch.min_violators;
            let max_violators = &mut resolve_scratch.max_violators;
            for (j, idx) in range.clone().enumerate() {
                if resolve_scratch.frozen[j] {
                    continue;
                }
                let unclamped = if total <= 0.0 {
                    items[idx].base_main
                } else if growing {
                    // The ratio first: `flex-grow: calc(infinity)` is the
                    // largest finite value, and `free * factor` overflowed
                    // to infinity (WPT `flex-grow-009`).
                    items[idx].base_main + free * (items[idx].flex_grow / total)
                } else {
                    items[idx].base_main
                        + free * (items[idx].flex_shrink * items[idx].base_main) / total
                };
                let clamped = unclamped
                    .max(items[idx].min_main)
                    .min(items[idx].max_main)
                    .max(0.0);
                items[idx].main_used = clamped;
                violation += clamped - unclamped;
                if clamped > unclamped {
                    min_violators.push(j);
                }
                if clamped < unclamped {
                    max_violators.push(j);
                }
            }

            if violation > 0.0 {
                for &j in min_violators.iter() {
                    resolve_scratch.frozen[j] = true;
                }
            } else if violation < 0.0 {
                for &j in max_violators.iter() {
                    resolve_scratch.frozen[j] = true;
                }
            } else {
                for f in resolve_scratch.frozen.iter_mut() {
                    *f = true;
                }
            }
        }
    }

    let aspect_cross_size = node.style.box_.aspect_ratio.and_then(|ratio| {
        if ratio <= 0.0 {
            None
        } else if is_row {
            Some((content_w / ratio).max(0.0))
        } else {
            rbox.content_height.map(|h| (h * ratio).max(0.0))
        }
    });
    let item_available_height = if own_height_indefinite {
        None
    } else if is_row {
        rbox.content_height.or(aspect_cross_size).or(vertical_inline_h)
    } else {
        rbox.content_height.or(vertical_inline_h)
    };

    (aspect_cross_size, item_available_height)
    });
    // ── Layout each item at its resolved main size, compute cross sizes ────────
    // Mirror C++: set item.box->style.width/height = {cssW/cssH, Px} before LayoutBox

    let parent_align = node.style.layout.align_items;
    let container_text = (node.style.text.writing_mode, node.style.text.text_orientation);
    let container_align_items = flex_align_items(&node.style);
    let parent_measurement_is_pure = engine.flex_content_height_memo.0.borrow().as_ref()
        .is_some_and(|memo| memo.eligible.contains(&node.node_id));
    for item in &mut items {
        let _progressive_scope = item.progressive_cutoff.map(|cutoff| engine.scope_progressive_cutoff(cutoff));
        // The per-item work around the layout call in frames of its own;
        // only the item layout recurses from this frame (`crate::stack_frames`).
        let (strut, constraints, rejection, reuse_measured_flex) = own_frame(|| {
        let child = child_mut(node, &item.path);

        // §4.4: a collapsed item's strut is the cross size it has at its
        // hypothetical main size; it is then laid out at zero main size.
        let strut = item.collapsed.then(|| {
            let (forced_w, forced_h) = if is_row { (Some(item.strut_main), None) } else { (None, Some(item.strut_main)) };
            let constraints = item_constraints(item_available_height, content_w, content_x, content_y,
                font_px, root_font_px, forced_w, forced_h);
            let constraints = canonical_flex_item_constraints(child, &constraints, engine);
            layout_flex_item_canonical(child, &constraints, engine, "flex-collapsed-strut");
            outer_cross_size(child, is_row)
        });

        // Pass resolved flex size via Constraints.forced_width/height.
        // No style mutation — forced dimensions override rbox.content_width/height.
        // Always pass CONTENT-BOX size (item.main_used) since forced_width/height
        // is applied directly to rbox.content_width which is always content-box.
        // The item's containing block is the flex container's CONTENT BOX, so
        // every percentage on the item — margin, padding, its own `width` —
        // resolves against `content_w`. Handing the item its own outer main
        // size instead made a percentage margin self-referential:
        // `margin-left: 10%` on a 150px item in a 300px row measured 18px
        // (10% of 180) where a browser gives 30.
        let (item_containing, forced_w, mut forced_h) = if is_row {
            (content_w, Some(item.main_used), None)
        } else {
            (content_w, None, Some(item.main_used))
        };

        // A definite single row has a known line cross size (section 9.4).
        // Supply the alignment pass's exact constraints now instead of laying
        // out a nested flex subtree first with an indefinite cross size. Do not
        // predict content-sized lines or callback results. Item min/max clamps
        // are handled by the same layout call that alignment would perform.
        let early_stretch = is_row && !can_wrap
            && child.style.box_.height.is_auto() && child.style.box_.height.intrinsic().is_none()
            && !item.auto_margins[2] && !item.auto_margins[3]
            && effective_align_self(child, container_align_items, wrap_reverse) == AlignItems::Stretch
            && engine.flex_content_height_memo.0.borrow().as_ref()
                .is_some_and(|memo| memo.eligible.contains(&child.node_id));
        #[cfg(test)]
        let early_stretch = early_stretch
            && !FLEX_EARLY_STRETCH_DISABLED.with(|disabled| disabled.get());
        if early_stretch {
            if let Some(line_height) = rbox.content_height {
                let child_font = child.style.font_size_px(font_px, root_font_px);
                let mut irb = engine.res_box(&child.style, child_font, content_w, root_font_px);
                if !inline_horizontal {
                    engine.resolve_percentage_edges_against(child, &mut irb, child_font, root_font_px, inline_basis);
                }
                let extra = irb.padding_top + irb.padding_bottom
                    + irb.border_top + irb.border_bottom + irb.margin_top + irb.margin_bottom;
                forced_h = Some((line_height - extra).max(0.0));
                item.early_stretch_height = forced_h;
            }
        }

        let mut constraints = item_constraints(
                orthogonal_line_cross(child).or(item_available_height),
                item_containing,
                content_x,
                content_y,
                font_px,
                root_font_px,
                forced_w,
                forced_h,
            );
        constraints.forced_height_indefinite = item.main_indefinite;
        #[cfg(test)]
        let original_constraints = constraints;
        let constraints = canonical_flex_item_constraints(child, &constraints, engine);
        let ticket_constraints = &constraints;
        #[cfg(test)]
        let ticket_constraints = if FLEX_COLD_TICKET_BEFORE_HEIGHT_NORMALIZATION.with(|flag| flag.get()) {
            &original_constraints
        } else { ticket_constraints };
        let rejection = if is_row {
            Some(ColdFlexRejection::ParentRow)
        } else if !parent_measurement_is_pure {
            Some(ColdFlexRejection::ParentExcluded)
        } else if item.cold_layout_height.is_none() {
            Some(ColdFlexRejection::NoFreshGeometry)
        } else if item.cold_layout_height != Some(item.main_used) {
            Some(ColdFlexRejection::MainAllocation)
        } else {
            cold_flex_height_geometry_rejection(engine, child, ticket_constraints)
        };
        let reuse_measured_flex = rejection.is_none();
        (strut, constraints, rejection, reuse_measured_flex)
        });
        let child = child_mut(node, &item.path);
        if reuse_measured_flex {
            engine.check_geometry_cancellation();
            super::remember_box_constraints(child, &constraints);
            #[cfg(test)]
            if child.style.layout.flex_direction == FlexDirection::Column {
                FLEX_COLD_COLUMN_GEOMETRY_REUSES.with(|count| count.set(count.get() + 1));
            } else {
                FLEX_COLD_ROW_GEOMETRY_REUSES.with(|count| count.set(count.get() + 1));
            }
        } else {
            #[cfg(test)]
            if let Some(reason) = rejection {
                FLEX_COLD_REJECTION_COUNTS.with(|counts| {
                    let mut value = counts.get(); value[reason as usize] += 1; counts.set(value);
                });
            }
            let _rejection_span = crate::profile::is_enabled().then(||
                crate::layout::perf::node_span(rejection.unwrap().profile_kind(), child.node_id));
            // A clean row item meeting the same final constraints again: lay
            // it out straight at the stretch that followed them last time
            // (a geometry-cache hit), keeping the natural cross size that
            // pass measured for the line.
            if let Some((stretched, cross)) = is_row.then(|| engine.two_pass_memo.recall(
                super::two_pass_memo::TwoPassKind::FlexStretch, child, &constraints)).flatten()
            {
                layout_flex_item_canonical(child, &stretched, engine, "flex-item-final");
                item.memo_cross_size = Some(cross);
            } else {
                layout_flex_item_canonical(child, &constraints, engine, "flex-item-final");
                if is_row {
                    engine.two_pass_memo.remember(super::two_pass_memo::TwoPassKind::FlexStretch,
                        child, &constraints, &constraints, outer_cross_size(child, is_row));
                }
            }
        }

        own_frame(|| {
        item.cross_size = item.memo_cross_size.take().unwrap_or_else(|| outer_cross_size(child, is_row));
        // Flexbox §9.4 step 7: the hypothetical cross size treats an `auto`
        // width as fit-content. Only a multi-line column sizes its lines from
        // it (a single line takes the container's width), and there the
        // block layout above filled the available width instead (WPT
        // `align-content-wrap-002`: 150px content in a 100px wrapping column
        // makes a 170px line and stretches the item to 150, not 80).
        // In a vertical container too (its cross axis is the horizontal
        // one): a horizontal item's auto width filled the container's
        // pre-measured width, whereas its hypothetical cross size is its
        // fit-content width, unlimited while the container's own block size
        // is still content-based (WPT `percentage-padding-003`: the item's
        // `padding-right: 10%` of the 100px inline size makes it 110 wide
        // and the container with it). Its percentage edges resolve against
        // the container's inline size (css-box-4 §3).
        if !is_row && (can_wrap && inline_horizontal || !inline_horizontal && (can_wrap || auto_block_width))
            && inline_axis_is_horizontal(child.style.text.writing_mode)
            && child.style.box_.width.is_auto() && child.style.box_.width.intrinsic().is_none()
            && !child.is_atomic_inline_replaced()
        {
            let child_font = child.style.font_size_px(font_px, root_font_px);
            let mut child_box = engine.res_box(&child.style, child_font, content_w, root_font_px);
            if !inline_horizontal {
                engine.resolve_percentage_edges_against(child, &mut child_box, child_font, root_font_px, inline_basis);
            }
            let limit = if !inline_horizontal && auto_block_width { f32::INFINITY }
                else { line_count_cross.unwrap_or(content_w) };
            let available = (limit - child_box.h_space()).max(0.0);
            let fit = column_fit_content_width(engine, child, available, font_px, root_font_px);
            // The hypothetical cross size is clamped by the item's own
            // `min/max-width` (§9.4 step 7): an unclamped fit-content width
            // made a `max-width: 50%` item's line twice too wide, so
            // `align-self: center` moved it off the line start (WPT
            // `flex-wrap-005`).
            let fit = engine.clamp_intrinsic_content_width(
                child, &child_box, child_font, root_font_px, Some(content_w), fit);
            item.cross_size = fit + child_box.h_space();
        }
        let wants_baseline = match child.style.layout.align_self {
            AlignSelf::Baseline | AlignSelf::LastBaseline => true,
            AlignSelf::Auto => matches!(
                parent_align,
                AlignItems::Baseline | AlignItems::LastBaseline
            ),
            _ => false,
        };
        item.baseline_off = if wants_baseline && !inline_horizontal {
            // An rtl vertical column's cross-start edge is the bottom, but its
            // items' baselines (horizontal items' alphabetic ones, synthesized
            // central ones) align from the top: the group's fallback is
            // `self-start`, a horizontal item's block-start (css-align-3 §9.3;
            // Chrome 154 keeps the group at the top), so it is measured from
            // the cross-end edge.
            // A vertical row's `last baseline` group is the far one: it
            // aligns the items' last lines and packs against the cross-end
            // edge (css-align-3 §9.1; WPT `flexbox-align-self-baseline-horiz-008`:
            // a one-line sideways-rl item aligns with a two-line one's left,
            // last, line).
            // A vertical column's `last baseline` group is the far one too:
            // its items' last baselines are measured from their cross-end
            // (self-end) margin edges and the group packs there (WPT
            // `flex-align-baseline-006`/`-007`; Chrome 154).
            let last = child.style.layout.align_self == AlignSelf::LastBaseline
                || child.style.layout.align_self == AlignSelf::Auto && parent_align == AlignItems::LastBaseline;
            item.baseline_far = if flex_direction_is_row { last } else { cross_from_far_edge != last };
            item.last_baseline_side_resolved = last;
            vertical_flex_baseline_offset(child, container_text, flex_direction_is_row, cross_from_far_edge, last)
        } else if is_row && wants_baseline && (child.style.layout.align_self == AlignSelf::LastBaseline
            || child.style.layout.align_self == AlignSelf::Auto && parent_align == AlignItems::LastBaseline)
        {
            // `last baseline` (css-align-3 §9.1): the item's last baseline,
            // measured from its cross-end margin edge, forms the far
            // baseline-sharing group, packed against the cross-end edge.
            // Without one it is synthesized from the border-box bottom
            // (WPT `flexbox-align-self-baseline-horiz-001a/007`, Chrome 154).
            item.baseline_far = true;
            let last = inline_axis_is_horizontal(child.style.text.writing_mode)
                .then(|| crate::layout::block::find_last_in_flow_baseline(child)).flatten()
                .unwrap_or(child.layout.border_rect.bottom());
            Some((child.layout.margin_rect.bottom() - last).max(0.0))
        } else if is_row && wants_baseline {
            // Flexbox §8.5: an item without a baseline parallel to the line
            // (none at all, or an orthogonal writing mode) synthesizes one
            // from its border-box bottom (Chrome 154: an empty 50px block,
            // an image and a vertical-rl box all put a text sibling's
            // baseline at their bottom edge).
            inline_axis_is_horizontal(child.style.text.writing_mode)
                .then(|| first_baseline_offset(child)).flatten()
                .or_else(|| Some(child.layout.border_rect.bottom() - child.layout.margin_rect.y))
        } else if wants_baseline {
            // A horizontal column: the cross axis is horizontal, so the item
            // needs a vertical baseline. A horizontal-tb item has none and
            // synthesizes it from its border-box left edge, in either
            // direction (WPT `align-self-baseline-with-flex-wrap`, Chrome 154).
            // A vertical item's first baseline faces its block-start side;
            // one facing away from the cross-start edge (vertical-rl when
            // that edge is the left) aligns from the cross-end edge with the
            // others that do (WPT `align-items-baseline-column-horz`).
            // Its last baseline faces its block-end side instead, and the
            // group packs against the edge it faces: a vertical-rl `last
            // baseline` item in a left-to-right column aligns its last
            // (leftmost) line at the start (css-align-3 §9.1, §9.3; WPT
            // css-grid-lanes `column-fill-reverse-justify-items-indefinite-
            // size-002-ref`, Chrome 154).
            let (margin, border) = (child.layout.margin_rect, child.layout.border_rect);
            let mode = child.style.text.writing_mode;
            let vertical = !inline_axis_is_horizontal(mode);
            let last = child.style.layout.align_self == AlignSelf::LastBaseline
                || child.style.layout.align_self == AlignSelf::Auto && parent_align == AlignItems::LastBaseline;
            let rtl_auto_width_baseline = if !is_row && !vertical && cross_from_far_edge
                && child.style.box_.width.is_auto() && child.style.box_.width.intrinsic().is_none()
                && !child.is_atomic_inline_replaced()
            {
                let child_font = child.style.font_size_px(font_px, root_font_px);
                let mut child_box = engine.res_box(&child.style, child_font, content_w, root_font_px);
                engine.resolve_percentage_edges_against(child, &mut child_box, child_font, root_font_px,
                    inline_basis);
                let available = (content_w - child_box.h_space()).max(0.0);
                let fit = column_fit_content_width(engine, child, available, font_px, root_font_px);
                let fit = engine.clamp_intrinsic_content_width(
                    child, &child_box, child_font, root_font_px, Some(content_w), fit);
                Some(fit + child_box.h_space() - child.layout.resolved_margin_left)
            } else { None };
            let x = vertical.then(|| if last { super::inline_layout::vertical_last_line_baseline_x(child) }
                else { vertical_first_baseline_x(child) }).flatten().unwrap_or(border.x);
            let block_start_right = vertical && (block_start_side(mode) == PhysicalSide::Right) != last;
            item.last_baseline_side_resolved = vertical && last;
            item.baseline_far = block_start_right != cross_from_far_edge && vertical;
            let from_right = cross_from_far_edge != item.baseline_far;
            Some(rtl_auto_width_baseline.unwrap_or_else(|| if from_right { margin.right() - x }
                else { x - margin.x }))
        } else {
            None
        };
        if let Some(strut) = strut {
            item.cross_size = strut;
            item.strut_baseline = item.baseline_off.take();
        }
        // An item with an `auto` cross-axis margin does not take part in
        // baseline alignment; its margins absorb the free space instead
        // (Flexbox §8.3, §8.1; WPT `flexbox-align-self-baseline-horiz-002`).
        if item.auto_margins[2] || item.auto_margins[3] {
            item.baseline_off = None;
        }
        });
    }

    own_frame(|| {
    // §4.4/§9.4: a collapsed item's strut is the cross size of the line it
    // was in when laid out as visible, then layout restarts. Lines are
    // collected again with each collapsed item at its hypothetical main
    // size (the other items' cross sizes stand in for their first-pass
    // ones), so a collapsed item that moves to another line carries its
    // first line's cross size (WPT `flexbox-collapsed-item-horiz-002/003`).
    // `align-content: stretch` grows those lines first (the test 003 case).
    if can_wrap && !lines.is_empty() && items.iter().any(|item| item.collapsed) {
        let mut virtual_lines = Vec::new();
        let mut start = 0;
        while start < items.len() {
            let (mut used, mut end) = (0.0f32, start);
            while end < items.len() {
                let item = &items[end];
                let outer = if item.collapsed { item.strut_main } else { item.hyp + item.outer_extra };
                let gap = if end > start { gap_main } else { 0.0 };
                if end > start && used + gap + outer > break_limit { break; }
                used += gap + outer;
                end += 1;
            }
            let cross = items[start..end].iter().map(|item| item.cross_size).fold(0.0f32, f32::max);
            virtual_lines.push((start..end, cross));
            start = end;
        }
        let definite_cross = if is_row { rbox.content_height } else { Some(content_w) };
        let stretch = definite_cross.filter(|_| node.style.layout.align_content == AlignContent::Stretch)
            .map_or(0.0, |cross| {
                let used: f32 = virtual_lines.iter().map(|(_, line)| line).sum::<f32>()
                    + gap_cross * virtual_lines.len().saturating_sub(1) as f32;
                ((cross - used) / virtual_lines.len() as f32).max(0.0)
            });
        for (range, cross) in virtual_lines {
            for item in &mut items[range] {
                if item.collapsed { item.cross_size = item.cross_size.max(cross + stretch); }
            }
        }
    }

    });
    // Line cross sizes and align-content, in a frame of their own.
    let (container_cross, align_content_offset, extra_cross_gap) = own_frame(|| {
    // ── Compute line cross sizes ──────────────────────────────────────────────

    for line in &mut lines {
        // Baseline-aligned items are stacked so their baselines coincide, so
        // the line has to be tall enough for the deepest part above any
        // baseline plus the deepest part below any baseline (Flexbox §8.3).
        // A baseline below an item's cross-end edge makes that item's
        // cross-end distance negative, which shrinks the line (§9.4 step 8;
        // WPT `baseline-outside-flex-item`).
        let mut above = [f32::NEG_INFINITY; 2];
        let mut below = [f32::NEG_INFINITY; 2];
        for j in 0..line.count {
            let cs = items[line.start + j].cross_size;
            if cs > line.cross_size {
                line.cross_size = cs;
            }
            if let Some(b) = items[line.start + j].baseline_off.or(items[line.start + j].strut_baseline) {
                let group = usize::from(items[line.start + j].baseline_far);
                above[group] = above[group].max(b);
                below[group] = below[group].max(cs - b);
            }
        }
        for group in 0..2 {
            if above[group] + below[group] > line.cross_size {
                line.cross_size = above[group] + below[group];
            }
        }
    }

    // Flexbox §9.4 step 8: a SINGLE-line container with a definite cross size
    // hands that size to its one line. Taking the largest item instead meant an
    // item taller than the container grew the line to fit it, so `align-items`
    // had no free space to work with and `center` could not overflow the way
    // the spec asks.
    if !can_wrap && lines.len() == 1 {
        let definite_cross = if is_row {
            rbox.content_height
        } else {
            (!auto_block_width).then_some(content_w)
        };
        if let Some(cs) = definite_cross {
            lines[0].cross_size = cs;
        } else if let Some(cs) = aspect_cross_size {
            lines[0].cross_size = cs;
        }
        if is_row {
            lines[0].cross_size = lines[0].cross_size.max(flex_min_h).min(flex_max_h).max(0.0);
        }
    }

    // ── Total cross size and align-content ────────────────────────────────────

    let total_cross: f32 = lines.iter().map(|l| l.cross_size).sum::<f32>()
        + gap_cross * (lines.len().saturating_sub(1)) as f32;
    // A vertical row's auto width is its lines' total cross size (clamped by
    // `min-width`/`max-width`), as a horizontal row's auto height is.
    if auto_block_width && !is_row {
        // The bar gutters count against the limits, as for a column above.
        let gutters = gutter_left + gutter_right;
        content_w = ((total_cross + gutters).min(clamp_max_w).max(clamp_min_w) - gutters).max(0.0);
    }

    let container_cross = if is_row {
        if let Some(h) = rbox.content_height {
            h
        } else if let Some(ratio) = node.style.box_.aspect_ratio {
            if ratio > 0.0 {
                (content_w / ratio).max(total_cross)
            } else {
                total_cross
            }
        } else {
            total_cross
        }
    } else {
        content_w
    };

    let container_cross = if is_row {
        container_cross.max(flex_min_h).min(flex_max_h).max(0.0)
    } else { container_cross };
    let free_cross = container_cross - total_cross;
    // The cross axis takes the same overflow fallback as the main axis. This
    // clamped the free space to zero instead, so `align-content: center` and
    // `flex-end` did nothing at all once the lines overflowed, when they should
    // move the lines up past the container's cross-start edge.
    let ac_safe = node.style.layout.align_safety & crate::css::property_defs::SAFETY_ALIGN_CONTENT != 0;
    let ac = if free_cross < 0.0 && ac_safe {
        AlignContent::FlexStart
    } else if free_cross < 0.0 {
        match node.style.layout.align_content {
            AlignContent::SpaceBetween
            | AlignContent::SpaceAround
            | AlignContent::SpaceEvenly
            | AlignContent::Stretch => AlignContent::FlexStart,
            other => other,
        }
    } else {
        node.style.layout.align_content
    };
    // `wrap-reverse` flips the cross-START edge (Flexbox §5.2), so the line
    // stack packs against the opposite side: `flex-start` puts it at the bottom
    // of a row container and `flex-end` at the top. Only the line ORDER was
    // being reversed, so both values packed the stack at the same edge.
    // `start`/`end` follow the writing mode, not the flipped cross-start
    // (css-align-3 §5.1; WPT `align-content-wrap-005`).
    // css-align-3 §4.3: `space-between` falls back to `flex-start` with a
    // single line, which `wrap-reverse` then flips (WPT
    // `align-content-horiz-002`: the lone line sits at the bottom).
    let ac = if ac == AlignContent::SpaceBetween && lines.len() == 1 { AlignContent::FlexStart } else { ac };
    let ac_edge = ac == node.style.layout.align_content && crate::css::box_alignment::writing_mode_edge(
        &node.style, crate::css::box_alignment::AlignmentProperty::AlignContent);
    // An overflowing `safe` stack aligns to the writing-mode start edge,
    // which `wrap-reverse` does not move (css-align-3 §4.4; WPT
    // `flexbox-safe-overflow-position-002`).
    let ac_safe_start = free_cross < 0.0 && ac_safe;
    let ac = if wrap_reverse && !ac_edge && !ac_safe_start {
        match ac {
            AlignContent::FlexStart => AlignContent::FlexEnd,
            AlignContent::FlexEnd => AlignContent::FlexStart,
            other => other,
        }
    } else {
        ac
    };
    let (align_content_offset, extra_cross_gap) = if free_cross != 0.0 && !lines.is_empty() {
        match ac {
            AlignContent::Center => (free_cross / 2.0, 0.0),
            AlignContent::FlexEnd => (free_cross, 0.0),
            AlignContent::SpaceBetween => {
                if lines.len() > 1 {
                    (0.0, free_cross / (lines.len() - 1) as f32)
                } else {
                    (0.0, 0.0)
                }
            }
            AlignContent::SpaceAround => {
                let g = free_cross / lines.len() as f32;
                (g / 2.0, g)
            }
            AlignContent::SpaceEvenly => {
                let g = free_cross / (lines.len() + 1) as f32;
                (g, g)
            }
            AlignContent::Stretch => {
                let extra = free_cross / lines.len() as f32;
                for line in &mut lines {
                    line.cross_size += extra;
                }
                (0.0, 0.0)
            }
            AlignContent::FlexStart => (0.0, 0.0),
        }
    } else {
        (0.0, 0.0)
    };

    (container_cross, align_content_offset, extra_cross_gap)
    });
    // ── Position items ────────────────────────────────────────────────────────

    let mut cross_offset = align_content_offset;
    // Baseline participants never enter the stretch/shrink-wrap branches below;
    // their recorded offsets and cross sizes remain fixed while positioning a
    // line. Retain the per-item scan when pass eligibility excludes callbacks.
    let reuse_line_baseline = parent_measurement_is_pure;
    #[cfg(test)]
    let reuse_line_baseline = reuse_line_baseline
        && !FLEX_LINE_BASELINE_REUSE_DISABLED.with(|disabled| disabled.get());
    // (baseline, depth) of the near and the far baseline-sharing groups.
    let baseline_group = |line_items: &[FlexItem]| {
        let mut above = [f32::NEG_INFINITY; 2];
        let mut below = [f32::NEG_INFINITY; 2];
        let mut any = [false; 2];
        for item in line_items {
            #[cfg(test)]
            FLEX_LINE_BASELINE_VISITS.with(|count| count.set(count.get() + 1));
            if let Some(b) = item.baseline_off {
                let group = usize::from(item.baseline_far);
                above[group] = above[group].max(b);
                below[group] = below[group].max(item.cross_size - b);
                any[group] = true;
            }
        }
        let group = |g: usize| if any[g] { (Some(above[g]), above[g] + below[g]) } else { (None, 0.0) };
        [group(0), group(1)]
    };

    for li in 0..lines.len() {
        let (line_idx, has_main_auto, main_extra_gap, mut main_pos, line_range, cached_baseline) = own_frame(|| {
        let line_idx = if wrap_reverse {
            lines.len() - 1 - li
        } else {
            li
        };
        lines[line_idx].cross_offset = cross_offset;

        // Main-axis: total used
        let total_items_main: f32 = items
            [lines[line_idx].start..lines[line_idx].start + lines[line_idx].count]
            .iter()
            .map(|i| i.main_used + i.outer_extra)
            .sum();
        let line_visible = items[lines[line_idx].start..lines[line_idx].start + lines[line_idx].count]
            .iter().filter(|item| !item.collapsed).count();
        let total_gaps = gap_main * line_visible.saturating_sub(1) as f32;
        let free_main = effective_main_size - total_items_main - total_gaps;

        // Check for explicit auto margins on main axis
        let has_main_auto = items
            [lines[line_idx].start..lines[line_idx].start + lines[line_idx].count]
            .iter()
            .any(|item| item.auto_margins[0] || item.auto_margins[1]);

        let (main_start, main_extra_gap) = if has_main_auto {
            // Auto margins on main axis absorb all free space,
            // overriding justify-content. Distribute evenly.
            let mut auto_count = 0usize;
            for j in 0..lines[line_idx].count {
                let am = items[lines[line_idx].start + j].auto_margins;
                if am[0] {
                    auto_count += 1;
                }
                if am[1] {
                    auto_count += 1;
                }
            }
            let auto_margin_size = if auto_count > 0 && free_main > 0.0 {
                free_main / auto_count as f32
            } else {
                0.0
            };

            let mut auto_pos = 0.0f32;
            for ii in 0..lines[line_idx].count {
                let idx = if is_reversed {
                    lines[line_idx].start + lines[line_idx].count - 1 - ii
                } else {
                    lines[line_idx].start + ii
                };
                let am = items[idx].auto_margins;
                items[idx].used_auto_margins[0] = if am[0] { auto_margin_size } else { 0.0 };
                items[idx].used_auto_margins[1] = if am[1] { auto_margin_size } else { 0.0 };
                if items[idx].auto_margins[0] {
                    auto_pos += auto_margin_size;
                }
                items[idx].main_pos = auto_pos;
                auto_pos += items[idx].main_used + items[idx].outer_extra;
                if items[idx].auto_margins[1] {
                    auto_pos += auto_margin_size;
                }
                if !items[idx].collapsed { auto_pos += gap_main; }
            }
            (0.0, gap_main) // signal that main_pos was already set
        } else {
            // css-align-3 §6.1: `left`/`right` behave as `start` when the main
            // axis is not horizontal (a column in horizontal-tb packs `right`
            // at the top; WPT `flexbox-justify-content-vert-001a`), and stay
            // physical when it is (a `sideways-lr` column packs `right` on
            // the right; WPT `justify-content-sideways-001`). The physical
            // values are never flipped, so `start` maps to the one on the
            // writing-mode start edge. Vertical-writing-mode rows keep their
            // existing handling.
            let start_far = matches!(main_start, PhysicalSide::Right | PhysicalSide::Bottom);
            let main_vertical = matches!(main_start, PhysicalSide::Top | PhysicalSide::Bottom);
            let justify = match flex_justify_content(&node.style, matches!(node.style.layout.flex_direction,
                FlexDirection::RowReverse | FlexDirection::ColumnReverse)) {
                JustifyContent::Left | JustifyContent::Right if !flex_direction_is_row && main_vertical =>
                    if start_far { JustifyContent::Right } else { JustifyContent::Left },
                other => other,
            };
            justify_spacing(
                justify,
                free_main,
                line_visible,
                gap_main,
                is_reversed,
                node.style.layout.align_safety & crate::css::property_defs::SAFETY_JUSTIFY_CONTENT != 0,
                matches!(main_start, PhysicalSide::Right | PhysicalSide::Bottom),
            )
        };

        let mut main_pos = main_start;
        let line_range = lines[line_idx].start..lines[line_idx].start + lines[line_idx].count;
        let cached_baseline = reuse_line_baseline.then(|| baseline_group(&items[line_range.clone()]));

        (line_idx, has_main_auto, main_extra_gap, main_pos, line_range, cached_baseline)
        });
        for ii in 0..lines[line_idx].count {
            // One item's cross placement, stretch relayouts included, in a
            // frame of its own (`crate::stack_frames`).
            own_frame(|| {
            let item_idx = if is_reversed {
                lines[line_idx].start + lines[line_idx].count - 1 - ii
            } else {
                lines[line_idx].start + ii
            };
            let _progressive_scope = items[item_idx].progressive_cutoff
                .map(|cutoff| engine.scope_progressive_cutoff(cutoff));

            let lc = lines[line_idx].cross_size;
            // The line's deepest baseline, and how tall the baseline-sharing
            // group is once every item hangs from it.
            let baseline_far = items[item_idx].baseline_far;
            let (line_baseline, line_baseline_group_depth) = cached_baseline
                .unwrap_or_else(|| baseline_group(&items[line_range.clone()]))[usize::from(baseline_far)];
            let eff_align = effective_align_self(
                child_ref(node, &items[item_idx].path),
                container_align_items,
                wrap_reverse,
            );
            // css-align-3 §5.1: `self-start`/`self-end` take the item's own
            // cross-axis start side (WPT `flexbox-align-self-vert-002`).
            let eff_align = if self_edge_flips(node, child_ref(node, &items[item_idx].path), cross_start, !is_row) {
                match eff_align {
                    AlignItems::FlexStart => AlignItems::FlexEnd,
                    AlignItems::FlexEnd => AlignItems::FlexStart,
                    other => other,
                }
            } else { eff_align };

            // Cross-axis: check auto margins (overrides align-items/align-self)
            let cross_start_auto = items[item_idx].auto_margins[2];
            let cross_end_auto = items[item_idx].auto_margins[3];

            // Cross-axis alignment
            let cross_extra = items[item_idx].cross_size;
            // In a horizontal column a horizontal-tb item synthesizes its
            // baseline from its cross-start edge, so the group sits at the
            // start; such an item with an `auto` width is still sized
            // fit-content, not stretched (Flexbox §9.4; WPT
            // `flexbox-align-self-vert-001`).
            let synthesized_start_baseline = !is_row && !wrap_reverse && !baseline_far && {
                let child = child_ref(node, &items[item_idx].path);
                inline_axis_is_horizontal(child.style.text.writing_mode)
                    && child.style.box_.width.is_auto() && child.style.box_.width.intrinsic().is_none()
            };
            let item_baseline = items[item_idx].baseline_off.filter(|_| !synthesized_start_baseline);
            let cross_pos = if let (Some(lb), Some(ib)) = (line_baseline, item_baseline) {
                // Shift the item down so its own baseline sits on the line's.
                let pos = (lb - ib).max(0.0);
                // `last baseline` aligns the same way, then packs the whole
                // baseline-sharing group against the line's cross-END edge
                // (Box Alignment §4.1) instead of leaving it at the start.
                // Under `wrap-reverse` the cross-start edge is the far one, and
                // a first-baseline group packs against it (WPT
                // `align-self-baseline-with-flex-wrap`).
                let packs_opposite = eff_align == AlignItems::LastBaseline
                    && !items[item_idx].last_baseline_side_resolved;
                if baseline_far {
                    // Measured from the cross-end edge: mirror into the line.
                    // A horizontal row's far group is its `last baseline`
                    // group: it already hangs from the cross-end edge, and
                    // `wrap-reverse` moves that edge to the top.
                    let pack_start = if is_row && inline_horizontal { wrap_reverse }
                        else { packs_opposite != wrap_reverse };
                    let from_end = if pack_start {
                        pos + (lc - line_baseline_group_depth).max(0.0)
                    } else { pos };
                    lc - from_end - cross_extra
                } else if packs_opposite != wrap_reverse {
                    pos + (lc - line_baseline_group_depth).max(0.0)
                } else {
                    pos
                }
            } else if (cross_start_auto || cross_end_auto) && is_row {
                // Auto margins on cross axis absorb extra space
                let extra = lc - cross_extra;
                if extra > 0.0 {
                    if cross_start_auto && cross_end_auto {
                        extra / 2.0
                    } else if cross_end_auto {
                        0.0
                    } else {
                        extra
                    }
                } else {
                    0.0
                }
            } else if eff_align == AlignItems::Stretch && !(cross_start_auto || cross_end_auto) {
                // Stretch: re-layout with explicit cross-axis size, mirrors C++
                let child = child_ref(node, &items[item_idx].path);
                let cross_size = if is_row { &child.style.box_.height } else { &child.style.box_.width };
                let cross_is_auto = cross_size.is_auto() && cross_size.intrinsic().is_none();
                #[cfg(test)]
                unused_stretch_box_tests::candidate(cross_is_auto);
                let needs_box = cross_is_auto;
                #[cfg(test)]
                let needs_box = needs_box || unused_stretch_box_tests::original_enabled();
                // Definite/intrinsic cross sizes use only the positioning below.
                if needs_box {
                    #[cfg(test)]
                    unused_stretch_box_tests::resolved();
                    let child = child_mut(node, &items[item_idx].path);
                    let child_font = child.style.font_size_px(font_px, root_font_px);
                    let mut irb = engine.res_box(&child.style, child_font, content_w, root_font_px);
                    if !inline_horizontal {
                        engine.resolve_percentage_edges_against(child, &mut irb, child_font, root_font_px, inline_basis);
                    }
                    let item_containing = content_w;
                    if is_row {
                        // Stretch cross-axis (height) via forced_height (content-box)
                        let cross_extra = irb.padding_top
                            + irb.padding_bottom
                            + irb.border_top
                            + irb.border_bottom
                            + irb.margin_top
                            + irb.margin_bottom;
                        let target_h = (lc - cross_extra).max(0.0);
                        // §9.4 step 11: the stretched size is clamped by the
                        // item's min/max cross size. Replaced items apply no
                        // height clamp of their own under a forced height
                        // (WPT `flex-aspect-ratio-img-row-013`: `min-height:100px`
                        // in a 50px row stays 100).
                        let target_h = if child.is_image_element() {
                            let (minimum, maximum) = engine.resolved_content_height_limits(
                                &child.style, &irb, rbox.content_height, child_font, root_font_px);
                            target_h.min(maximum).max(minimum)
                        } else { target_h };
                        // ⛔ `stretch` applies ONLY when the item's cross size is
                        // `auto` (Flexbox §5.2 / §9.4). This stretched regardless,
                        // so `<i style="height:20px">` in a 60px-tall flex row came
                        // out 60 tall — the declared height was simply discarded.
                        // An indefinite percentage can have an automatic used
                        // height, but its computed value is not `auto`, so it
                        // does not qualify for stretch.
                        // Equal used sizes can still differ in definiteness: the
                        // stretched size is a percentage basis for descendants.
                        if cross_is_auto
                            && items[item_idx].early_stretch_height != Some(target_h)
                            && ((target_h - child.layout.content_rect.h).abs() > 0.5
                                || child.layout.last_forced_height != Some(target_h))
                        {
                            child.layout.layout_dirty = true;
                            // ⛔ Keep the flex-resolved MAIN size. This passed
                            // `None` for the forced width, so the re-layout fell
                            // back to the item's own `width`, undoing grow and
                            // shrink. A `display:flex` row with a definite HEIGHT
                            // — which is what makes stretch re-lay at all — did not
                            // shrink its items: a 400px item in a 300px row stayed
                            // 400 instead of becoming 250.
                            let stretched = canonical_flex_item_constraints(child, &item_constraints(
                                    item_available_height,
                                    item_containing,
                                    content_x,
                                    content_y,
                                    font_px,
                                    root_font_px,
                                    Some(items[item_idx].main_used),
                                    Some(target_h),
                                ), engine);
                            // §9.8 rule 1 does not apply in a row of
                            // indefinite height; §9.4 step 11 still makes the
                            // stretched size definite, and a `layout()` item
                            // reports it as `fixedBlockSize` (Chrome 157: 50
                            // beside a 50px sibling). By that reading a lone
                            // item's unchanged size is definite too, but WPT
                            // css-layout-api `fixed-block-size-flex-none`
                            // expects null and Chrome agrees: Chrome does not
                            // redo a layout that stretching leaves the same
                            // size, so the hypothetical pass's null stands.
                            // We follow WPT/Chrome; the equal-size rule
                            // emulates that skipped relayout, which this
                            // engine still runs for percentage children
                            // (`custom::layout_custom`). Known difference:
                            // a `layout()` box in a lone stretched flex item
                            // that is itself in such a row reports the forced
                            // size where Chrome reports null.
                            let unchanged = item_available_height.is_none()
                                && (target_h - child.layout.content_rect.h).abs() <= 0.5;
                            let _stretch = engine.indefinite_stretch_scope(unchanged.then_some(child.node_id));
                            layout_flex_item_canonical(child, &stretched, engine, "flex-row-stretch");
                            drop(_stretch);
                            engine.two_pass_memo.complete(super::two_pass_memo::TwoPassKind::FlexStretch,
                                child, &stretched);
                            items[item_idx].cross_size = outer_cross_size(child, is_row);
                        }
                    } else if !is_row {
                        // Stretch cross-axis (width) via forced_width (content-box)
                        let cross_extra = irb.padding_left
                            + irb.padding_right
                            + irb.border_left
                            + irb.border_right
                            + irb.margin_left
                            + irb.margin_right;
                        let stretch_w = (lc - cross_extra).max(0.0);
                        // The same, mirrored: in a column the cross axis is width.
                        if cross_is_auto
                            && stretch_w > 0.0
                            && (stretch_w - child.layout.content_rect.w).abs() > 0.5
                        {
                            child.layout.layout_dirty = true;
                            // The same, mirrored: in a COLUMN the main axis is the
                            // height, and passing `None` for it discarded the
                            // resolved main size.
                            let mut stretch_constraints = item_constraints(
                                item_available_height,
                                stretch_w + cross_extra - irb.margin_left - irb.margin_right,
                                content_x,
                                content_y,
                                font_px,
                                root_font_px,
                                Some(stretch_w),
                                Some(items[item_idx].main_used),
                            );
                            stretch_constraints.forced_height_indefinite = items[item_idx].main_indefinite;
                            layout_flex_item(child, &stretch_constraints, engine, "flex-column-stretch");
                            items[item_idx].cross_size = outer_cross_size(child, is_row);
                        }
                    }
                }
                // ⛔ The stretch branch's own position. It returned a hardcoded
                // 0.0 — the line's cross-START — which `wrap-reverse` flips to
                // the far edge (Flexbox §5.2). An item that actually stretched
                // has `cross_size == lc`, so this stays 0 for it; one with a
                // definite cross size sits at the flipped edge, which is what
                // Chrome does.
                if wrap_reverse {
                    (lc - items[item_idx].cross_size).max(0.0)
                } else {
                    0.0
                }
            } else {
                // Column auto cross sizes use fit-content (Flexbox 9.4).
                if !is_row {
                    let child_width_is_auto = {
                        let width = &child_ref(node, &items[item_idx].path).style.box_.width;
                        width.is_auto() && width.intrinsic().is_none()
                    };
                    if child_width_is_auto {
                        let child = child_mut(node, &items[item_idx].path);
                        let child_font = child.style.font_size_px(font_px, root_font_px);
                        let mut child_box = engine.res_box(&child.style, child_font, content_w, root_font_px);
                        if !inline_horizontal {
                            engine.resolve_percentage_edges_against(child, &mut child_box, child_font, root_font_px, inline_basis);
                        }
                        // A multi-line column shrink-to-fits its items into
                        // their line's final cross size, which may exceed the
                        // container's (css-flexbox-1 §9.4 step 11, csswg
                        // issue 11784; WPT `align-self-016`).
                        let line_cross = if can_wrap { lc } else { content_w };
                        let available_content = (line_cross - child_box.h_space()).max(0.0);
                        // A replaced box with a definite main size already has
                        // its ratio-derived cross size. An intrinsic query has
                        // no percentage-height basis and can incorrectly return zero.
                        let definite_replaced_main = !child.style.box_.height.is_auto()
                            && (!child.style.box_.height.has_percentage() || item_available_height.is_some())
                            && engine.intrinsic_dimensions(child).is_some();
                        let natural_ratio_main = child.style.box_.aspect_ratio.is_none()
                            && !LayoutEngine::replaced_lacks_intrinsic_ratio(child)
                            && engine.intrinsic_dimensions(child)
                                .is_some_and(|(w, h)| w > 0.0 && h > 0.0);
                        let intrinsic_w = if natural_ratio_main {
                            // The flexed main size is definite (Flexbox §9.8)
                            // and a natural ratio transfers it to the cross
                            // size, clamped by `min/max-width`, whether the
                            // main size was given or not (WPT
                            // `image-as-flexitem-size-002/006`: `flex: 1` or
                            // `flex-basis: 30px` on a 16x16 image, and
                            // `height:30px` grown to 40px).
                            engine.intrinsic_sizes_with_stretched_height(
                                child, font_px, root_font_px, None,
                                items[item_idx].main_used,
                            ).max_content
                        } else if definite_replaced_main {
                            child.layout.content_rect.w
                        } else if LayoutEngine::is_ratio_only_svg(child) {
                            // No natural width exists, but the flex-resolved
                            // main size supplies a height for ratio transfer.
                            engine.intrinsic_sizes_with_stretched_height(
                                child, font_px, root_font_px, None,
                                items[item_idx].main_used,
                            ).max_content.min(available_content)
                        } else if let Some(main) = (column_main_definite && !items[item_idx].main_indefinite)
                            .then_some(items[item_idx].main_used)
                            .filter(|_| has_percentage_height_descendant(child, 4))
                        {
                            // The item's definite flexed height reaches the
                            // percentage heights inside it while its width is
                            // measured (WPT `percentage-max-height-003`: a
                            // 400px image under `max-height:100%` in a
                            // 100px-tall stretched row is 100px wide).
                            let sizes = engine.intrinsic_sizes_with_stretched_height(
                                child, font_px, root_font_px, None, main);
                            sizes.max_content.min(available_content.max(sizes.min_content))
                        } else {
                            column_fit_content_width(engine, child, available_content, font_px, root_font_px)
                        };
                        if (intrinsic_w - child.layout.content_rect.w).abs() > 0.5 {
                            // Keep a flex-resolved MAIN size, but let a
                            // content-sized auto-height item grow if the
                            // narrower cross size makes its text wrap. Yahoo's
                            // right dock hit exactly this: the privacy text was
                            // measured wide, then `align-items:center`
                            // shrink-wrapped it narrow enough to need another
                            // line while the old 43px height was still forced.
                            // A line wider than the container widens the
                            // item after flexing; its main size stays.
                            let keep_resolved_main = !child.style.box_.height.is_auto()
                                || (items[item_idx].main_used - items[item_idx].hyp).abs() > 0.5
                                || (can_wrap && line_cross > content_w
                                    && intrinsic_w > child.layout.content_rect.w);
                            let mut wrap_constraints = item_constraints(
                                item_available_height,
                                content_w,
                                content_x,
                                content_y,
                                font_px,
                                root_font_px,
                                Some(intrinsic_w),
                                keep_resolved_main.then_some(items[item_idx].main_used),
                            );
                            wrap_constraints.forced_height_indefinite =
                                keep_resolved_main && items[item_idx].main_indefinite;
                            layout_flex_item(child, &wrap_constraints, engine, "flex-column-shrink-wrap");
                            items[item_idx].cross_size = outer_cross_size(child, is_row);
                            if !keep_resolved_main
                                && child.layout.content_rect.h > items[item_idx].main_used
                            {
                                items[item_idx].main_used = child.layout.content_rect.h;
                            }
                        }
                    }
                }
                let cross_extra = items[item_idx].cross_size;
                // `safe` on the cross axis, same rule as the main axis: once
                // the item is taller than its line, the alignment gives way to
                // the cross-start edge rather than overflowing it.
                let safe = {
                    let ci = child_ref(node, &items[item_idx].path);
                    let bit = if matches!(ci.style.layout.align_self, AlignSelf::Auto) {
                        crate::css::property_defs::SAFETY_ALIGN_ITEMS
                    } else {
                        crate::css::property_defs::SAFETY_ALIGN_SELF
                    };
                    let style = if matches!(ci.style.layout.align_self, AlignSelf::Auto) {
                        &node.style
                    } else {
                        &ci.style
                    };
                    style.layout.align_safety & bit != 0
                };
                // An overflowing `safe` item aligns to `start`, the
                // writing-mode cross-start edge, which `wrap-reverse` does
                // not move (css-align-3 §4.4).
                if cross_start_auto || cross_end_auto {
                    // A column item's auto cross margins absorb the space
                    // left after its fit-content width above (§8.1; WPT
                    // `align-self-015`: `margin: 0 auto` centres the item
                    // in its line instead of filling it).
                    let extra = lc - cross_extra;
                    if extra <= 0.0 { 0.0 }
                    else if cross_start_auto && cross_end_auto { extra / 2.0 }
                    else if cross_end_auto { 0.0 } else { extra }
                } else if safe && cross_extra > lc {
                    0.0
                } else if synthesized_start_baseline && inline_horizontal && !can_wrap
                    && cross_from_far_edge && eff_align == AlignItems::Baseline
                    && !child_ref(node, &items[item_idx].path).is_atomic_inline_replaced()
                    && let (Some(line), Some(item)) = (line_baseline, items[item_idx].baseline_off)
                {
                    // The column's auto-width item has now been fit-content
                    // sized. Align its physical left baseline with the
                    // group's without shifting the provisional full width.
                    (line - item).max(0.0)
                } else {
                    match eff_align {
                        AlignItems::FlexEnd => lc - cross_extra,
                        AlignItems::Center => (lc - cross_extra) / 2.0,
                        // ⛔ `FlexStart` has ALREADY been flipped by
                        // `effective_align_self` when `wrap-reverse` is on, so it
                        // must NOT be flipped again here — doing so made
                        // `flex-start` and `flex-end` land in the same place.
                        AlignItems::FlexStart => 0.0,
                        // The `stretch` FALLBACK, for an item with a definite cross
                        // size that cannot stretch. `stretch` is not flipped by
                        // `effective_align_self` (it is not an edge), so the flip
                        // belongs here: `wrap-reverse` moves the cross-START to the
                        // far edge (Flexbox §5.2). An item that really did stretch
                        // has `cross_extra == lc`, so this is 0 either way for it.
                        _ => 0.0,
                    }
                }
            };

            if !has_main_auto {
                items[item_idx].main_pos = main_pos;
            }
            items[item_idx].cross_pos = cross_offset + cross_pos;
            if cross_start_auto || cross_end_auto {
                let rest = (lc - items[item_idx].cross_size - cross_pos).max(0.0);
                items[item_idx].used_auto_margins[2] = if cross_start_auto { cross_pos.max(0.0) } else { 0.0 };
                items[item_idx].used_auto_margins[3] = if cross_end_auto { rest } else { 0.0 };
            }

            if !has_main_auto {
                main_pos += items[item_idx].main_used + items[item_idx].outer_extra
                    + if items[item_idx].collapsed { 0.0 } else { main_extra_gap };
            }
            });
        }

        cross_offset += lines[line_idx].cross_size + gap_cross + extra_cross_gap;
    }

    // The final positions, restore, content height and baselines in a frame
    // of their own; abspos children lay out from here (`crate::stack_frames`).
    own_frame(|| {
    // ── Set final child positions ─────────────────────────────────────────────

    let fused_restore = true;
    #[cfg(test)]
    let fused_restore = fused_restore
        && !FLEX_FUSED_RESTORE_DISABLED.with(|disabled| disabled.get());
    // Relative offsets resolve percentage `top`/`bottom` against the
    // container's definite content height, or act as `auto` without one
    // (CSS 2.1 §9.3.2); `right` wins over `left` in an rtl container.
    let relative_cb_height = rbox.content_height;
    let relative_cb_rtl = node.style.text.direction == Direction::RTL;
    for item in &items {
        let child = child_mut(node, &item.path);
        let cross_pos = if cross_from_far_edge {
            let extent = if is_row {
                child.layout.margin_rect.h
            } else {
                child.layout.margin_rect.w
            };
            container_cross - item.cross_pos - extent
        } else {
            item.cross_pos
        };
        let (target_x, target_y) = if is_row {
            (content_x + item.main_pos, content_y + cross_pos)
        } else {
            (content_x + cross_pos, content_y + item.main_pos)
        };
        // Shift so that margin_rect origin is at (target_x, target_y)
        let dx = target_x - child.layout.margin_rect.x;
        let dy = target_y - child.layout.margin_rect.y;
        shift_rects(child, dx, dy);
        let used_auto = item.auto_margins.iter().any(|&auto| auto).then(|| {
            let m = item.used_auto_margins;
            let (cross_a, cross_b) = if cross_from_far_edge { (m[3], m[2]) } else { (m[2], m[3]) };
            // (top, right, bottom, left)
            if is_row { [cross_a, m[1], cross_b, m[0]] } else { [m[0], cross_b, m[1], cross_a] }
        });
        child.layout.set_flex_auto_margins(used_auto);

        // Apply relative offset if position:relative
        if matches!(child.style.box_.position, Position::Relative | Position::Sticky) {
            let child_font = child.style.font_size_px(font_px, root_font_px);
            crate::layout::block::apply_relative_offset_in(engine, child, child_font, content_w,
                relative_cb_height, relative_cb_rtl, root_font_px);
        }

        // No subsequent sibling positioning reads this item's temporary style.
        if fused_restore {
            restore_flex_item_style_from_source(child, &item.saved_width, &item.saved_height,
                item.saved_display, item.saved_margins.as_ref(), item.style_source.as_ref());
        }
    }

    // ── Restore original CSS dimensions so re-layout works correctly ──────────
    // Mirrors C++: item.box->style.width = item.savedWidth; etc.

    if !fused_restore {
        for item in &items {
            restore_flex_item_style_from_source(child_mut(node, &item.path), &item.saved_width,
                &item.saved_height, item.saved_display, item.saved_margins.as_ref(), item.style_source.as_ref());
        }
    }

    // ── Content height ────────────────────────────────────────────────────────

    let content_h = if let Some(h) = rbox.content_height {
        h
    } else if let Some(ratio) = node.style.box_.aspect_ratio {
        // Derive height from width via aspect-ratio when no explicit height is set
        if ratio > 0.0 {
            (content_w / ratio).max(0.0)
        } else {
            0.0
        }
    } else if let Some(h) = orthogonal_inline_h {
        h
    } else if is_row {
        // Cross axis = height, which is cross_offset minus trailing gap
        let used = cross_offset - if lines.is_empty() { 0.0 } else { gap_cross };
        used.max(0.0)
    } else {
        // Column: main axis is vertical
        let mut max_main = 0.0f32;
        for item in &items {
            let end = item.main_pos + item.main_used + item.outer_extra;
            if end > max_main {
                max_main = end;
            }
        }
        max_main.max(0.0)
    };

    // css-values-5 §6.2: `height: calc-size(…)`: a column's main size is
    // the calculated one its items were flexed in; otherwise the auto
    // height above (cross size, ratio or inline size) is `size`.
    let content_h = if rbox.content_height.is_none() && let CssLength::CalcSize(_) = &node.style.box_.height {
        if !is_row && node.style.box_.aspect_ratio.is_none() && orthogonal_inline_h.is_none() {
            effective_main_size
        } else {
            super::calc_size_through(engine, &node.style.box_.height, &node.style, content_h, rbox.inner_v_space(),
                c.available_height.unwrap_or(0.0), font_px, root_font_px)
        }
    } else { content_h };
    let content_h = if rbox.content_height.is_none() && node.has_height_containment() {
        engine.contained_intrinsic_height_for_node(node, font_px, root_font_px)
    } else {
        content_h
    };
    let content_h = content_h.max(flex_min_h).min(flex_max_h).max(0.0);
    finish_flex(node, rbox, content_x - gutter_left, content_y,
        content_w + gutter_left + gutter_right, content_h + flex_hbar);
    if rule_widths != [0.0; 2] {
        let rules = flex_gap_rules(&items, &lines, rule_widths, is_row, flex_direction_is_row,
            is_reversed, wrap_reverse, cross_from_far_edge, container_cross,
            Rect::new(gutter_left, 0.0, content_w, content_h));
        if rules.rects.iter().any(|rects| !rects.is_empty()) {
            node.layout.rare_geometry.get_or_insert_with(Default::default).gap_rules =
                Some(Box::new(rules));
        }
    }
    if is_row && inline_horizontal && engine.paged.is_some()
        && items.iter().all(|item| item.path.as_slice().len() == 1 && !item.collapsed)
        && items.iter().any(|item| child_ref(node, &item.path).layout.resolved_margin_top > 0.5)
    {
        let mut rows = vec![None; node.effective_children().len()];
        for (index, line) in lines.iter().enumerate() {
            let row = PageFlexRow { index, top: line.cross_offset, bottom: line.cross_offset + line.cross_size };
            for item in &items[line.start..line.start + line.count] {
                rows[item.path.as_slice()[0]] = Some(row);
            }
        }
        node.layout.set_page_flex_rows(rows);
    }
    #[cfg(test)]
    if is_row && inline_horizontal && engine.paged.is_some()
        && std::env::var_os("WC_TRACE_PAGE_FLEX_LINES").is_some()
    {
        for (index, line) in lines.iter().enumerate() {
            let members = items[line.start..line.start + line.count].iter().map(|item| {
                let child = child_ref(node, &item.path);
                (item.path.as_slice(), child.layout.border_rect, child.layout.resolved_margin_top,
                    child.layout.resolved_margin_bottom)
            }).collect::<Vec<_>>();
            eprintln!("PAGE-FLEX container={:?} line={index} start={} size={} members={members:?}",
                node.layout.border_rect, content_y + line.cross_offset, line.cross_size);
        }
    }
    // css-flexbox-1 §8.5 for a horizontal-tb container, in y: its first
    // (last) baseline comes from the visually first (last) flex line, the
    // last (first) one under `wrap-reverse` (Chrome 154; WPT
    // `flexbox-baseline-multi-line-horiz-002`, `flex-order-wrap-reverse-
    // baseline`). On that line, a row's baseline-sharing group gives it,
    // the group of the same kind first (WPT `grid-align-baseline-flex-003`:
    // a lone `last baseline` item on the first line); otherwise the
    // startmost (endmost) item in the container's writing mode: the
    // leftmost (rightmost) item of an ltr row, whichever its `order` or
    // `row-reverse` put there, the top (bottom) item of a column (WPT
    // `grid-align-baseline-flex-001`). An item without a baseline there
    // (none at all, or orthogonal) synthesizes it from its border-box
    // bottom, which the container does export (WPT
    // `flexbox-baseline-single-item-001b`). Both are kept in
    // `rare_geometry.grid_baselines` for `flex_container_baseline`.
    if inline_horizontal && !lines.is_empty() {
        let rtl = node.style.text.direction == Direction::RTL;
        let (first_line, last_line) = if wrap_reverse { (lines.last(), lines.first()) }
            else { (lines.first(), lines.last()) };
        let baseline_of = |line: &FlexLine, last: bool| -> Option<f32> {
            let line = &items[line.start..line.start + line.count];
            let measure = |item: &FlexItem, last: bool| {
                let child = child_ref(node, &item.path);
                let own = if !inline_axis_is_horizontal(child.style.text.writing_mode) { None }
                    else if last { crate::layout::block::find_last_in_flow_baseline(child) }
                    else { first_baseline_offset(child).map(|offset| offset + child.layout.margin_rect.y) };
                own.unwrap_or(child.layout.border_rect.bottom())
            };
            if is_row {
                let participant = |far: bool| line.iter()
                    .find(|item| item.baseline_off.is_some() && item.baseline_far == far);
                if let Some(item) = participant(last) { return Some(measure(item, last)); }
                if let Some(item) = participant(!last) { return Some(measure(item, !last)); }
            }
            let margin = |item: &FlexItem| child_ref(node, &item.path).layout.margin_rect;
            let pick = if last {
                let end = |item: &FlexItem| { let r = margin(item); if !is_row { r.bottom() } else if rtl { -r.x } else { r.right() } };
                line.iter().max_by(|a, b| end(a).total_cmp(&end(b)))
            } else {
                let start = |item: &FlexItem| { let r = margin(item); if !is_row { r.y } else if rtl { -r.right() } else { r.x } };
                line.iter().min_by(|a, b| start(a).total_cmp(&start(b)))
            }?;
            Some(measure(pick, last))
        };
        let first = first_line.and_then(|line| baseline_of(line, false));
        let last = last_line.and_then(|line| baseline_of(line, true));
        if let Some(y) = first { node.layout.baseline = y; }
        let top = node.layout.border_rect.y;
        node.layout.rare_geometry.get_or_insert_with(Default::default).grid_baselines =
            Some([first.map(|y| y - top), last.map(|y| y - top)]);
    } else if !inline_horizontal && !lines.is_empty() {
        // The same for a vertical container, in x: the visually first (last)
        // line's baseline-sharing group of the same kind, then of the other,
        // else its startmost (endmost) item in the container's writing
        // mode: the top (bottom) item of a row, or the bottom (top) one when
        // its inline axis runs upward; the block-start (block-end) item of a
        // column, the right (left) one in vertical-rl (WPT
        // `grid-align-baseline-flex-002`, `-004`). Offsets from the
        // border-box left, for `flex_container_baseline_x`.
        let parent_align = node.style.layout.align_items;
        let upward = flex_inline_start(&node.style) == PhysicalSide::Bottom;
        let block_start_right = block_start_side(node.style.text.writing_mode) == PhysicalSide::Right;
        let (first_line, last_line) = if wrap_reverse { (lines.last(), lines.first()) }
            else { (lines.first(), lines.last()) };
        let baseline_of = |line: &FlexLine, last: bool| -> Option<f32> {
            let line = &items[line.start..line.start + line.count];
            let measure = |item: &FlexItem, last: bool| {
                let child = child_ref(node, &item.path);
                crate::layout::grid::vertical_baseline_x(child, last).unwrap_or(child.layout.border_rect.x)
            };
            if flex_direction_is_row {
                let participant = |last: bool| line.iter().find(|item| item.baseline_off.is_some()
                    && effective_align_self_inner(child_ref(node, &item.path), parent_align)
                        == if last { AlignItems::LastBaseline } else { AlignItems::Baseline });
                if let Some(item) = participant(last) { return Some(measure(item, last)); }
                if let Some(item) = participant(!last) { return Some(measure(item, !last)); }
            }
            let margin = |item: &FlexItem| child_ref(node, &item.path).layout.margin_rect;
            let pick = if last {
                let end = |item: &FlexItem| { let r = margin(item);
                    if flex_direction_is_row { if upward { -r.y } else { r.bottom() } }
                    else if block_start_right { -r.x } else { r.right() } };
                line.iter().max_by(|a, b| end(a).total_cmp(&end(b)))
            } else {
                let start = |item: &FlexItem| { let r = margin(item);
                    if flex_direction_is_row { if upward { -r.bottom() } else { r.y } }
                    else if block_start_right { -r.right() } else { r.x } };
                line.iter().min_by(|a, b| start(a).total_cmp(&start(b)))
            }?;
            Some(measure(pick, last))
        };
        let first = first_line.and_then(|line| baseline_of(line, false));
        let last = last_line.and_then(|line| baseline_of(line, true));
        let left = node.layout.border_rect.x;
        node.layout.rare_geometry.get_or_insert_with(Default::default).grid_baselines =
            Some([first.map(|x| x - left), last.map(|x| x - left)]);
    } else if let Some(rare) = node.layout.rare_geometry.as_mut() {
        rare.grid_baselines = None;
    }

    node.layout.set_collapsed_margins(rbox.margin_top, rbox.margin_bottom);
    node.layout.layout_dirty = false;

    layout_abs_children(engine, node, font_px, root_font_px, positioned_paths, auto_gutter);
    node.layout.margin_rect.h
    })
}

// ─── justify-content spacing ─────────────────────────────────────────────────

/// Offset of the first item from the main-START edge, and the gap between
/// items.
///
/// ⛔ `reversed` matters. In `row-reverse` and `column-reverse` the main-START
/// is the far edge (Flexbox §5.1), so `flex-start` packs against the RIGHT (or
/// bottom) and `flex-end` against the left (or top) — the two swap. The item
/// ORDER was already being reversed, but the packing was not, so a
/// `row-reverse` row put its items at the left edge in reverse order: measured
/// 50/0 where Chrome gives 250/200.
///
/// The symmetric values — space-between, -around, -evenly and center — are
/// unaffected by which end is the start.
fn justify_spacing(
    jc: JustifyContent,
    free: f32,
    n: usize,
    base_gap: f32,
    reversed: bool,
    safe: bool,
    start_far: bool,
) -> (f32, f32) {
    if n == 0 {
        return (0.0, base_gap);
    }
    // css-align-3 §4.4: an overflowing `safe` subject aligns as `start`, the
    // writing-mode edge, not `flex-start`: a `row-reverse` or
    // `column-reverse` line overflows its end, not its start (WPT
    // `flexbox-safe-overflow-position-003/004`). `start_far` says that edge
    // is the right or bottom one.
    if safe && free < 0.0 {
        return (if start_far { free } else { 0.0 }, base_gap);
    }
    let jc = if jc == JustifyContent::Normal {
        JustifyContent::FlexStart
    } else {
        jc
    };
    // The distribution values have a fallback for the overflow case
    // (CSS Box Alignment §4.4): `space-between` behaves as `flex-start`,
    // `space-around` and `space-evenly` as `center`. Without it a negative
    // free space became negative spacing and the items overlapped.
    // The distribution values have a fallback for the overflow case (CSS Box
    // Alignment §4.4): `space-between` behaves as `flex-start`, and
    // `space-around` / `space-evenly` as SAFE `center`, which is itself
    // `flex-start` once the free space is negative. An explicit `center` or
    // `flex-end` is unsafe and does overflow, so it is left alone.
    let jc = if free < 0.0 {
        // An explicit `safe` asks for the fallback on ANY position value, not
        // just the distributions (Box Alignment §4.4).
        if safe {
            JustifyContent::FlexStart
        } else {
            match jc {
                JustifyContent::SpaceBetween
                | JustifyContent::SpaceAround
                | JustifyContent::SpaceEvenly => JustifyContent::FlexStart,
                other => other,
            }
        }
    } else {
        jc
    };
    let jc = if reversed {
        match jc {
            JustifyContent::FlexStart => JustifyContent::FlexEnd,
            JustifyContent::FlexEnd => JustifyContent::FlexStart,
            other => other,
        }
    } else {
        jc
    };
    match jc {
        JustifyContent::Normal => (0.0, base_gap),
        JustifyContent::FlexStart => (0.0, base_gap),
        JustifyContent::FlexEnd => (free, base_gap),
        // Physical, so they do NOT follow the walk direction: `main_start` is
        // the leftmost item's offset either way, which makes 0 the left edge
        // and `free` the right edge whether or not the axis is reversed.
        JustifyContent::Left => (0.0, base_gap),
        JustifyContent::Right => (free, base_gap),
        JustifyContent::Center => (free / 2.0, base_gap),
        JustifyContent::SpaceBetween => {
            if n > 1 {
                (0.0, base_gap + free / (n - 1) as f32)
            } else {
                // Box Alignment: with one item, space-between falls back to
                // flex-start. In a reversed main axis, flex-start is the far edge.
                (if reversed { free } else { 0.0 }, base_gap)
            }
        }
        JustifyContent::SpaceAround => {
            let s = free / n as f32;
            (s / 2.0, base_gap + s)
        }
        JustifyContent::SpaceEvenly => {
            let s = free / (n + 1) as f32;
            (s, base_gap + s)
        }
    }
}

// ─── effective align-self ─────────────────────────────────────────────────────

/// The cross-axis alignment an item actually uses.
///
/// ⛔ `wrap_reverse` matters. It flips the CROSS-START edge (Flexbox §5.2), so
/// `flex-start` aligns to the BOTTOM of the line and `flex-end` to the top —
/// they swap, exactly as `flex-start`/`flex-end` swap on the main axis under
/// `row-reverse`. The LINE order was already being reversed and the item
/// alignment inside each line was not, so a `wrap-reverse` container stacked
/// its lines correctly and then put every item against the wrong edge of its
/// line: measured 30/0 where Chrome gives 40/10.
/// Distance from a flex item's margin-box top to its first line box's
/// baseline (Flexbox §8.5). A box with no line box of its own has no baseline
/// to share, so `None` sends the item back to `flex-start`.
/// Constraints for laying out one flex item. A percentage on the item resolves
/// against the flex container's inner size (Flexbox §9.8), so a definite
/// container height has to travel with the item — `Constraints::with_forced`
/// leaves the available height `None`, which made `height: 50%` resolve to 0.
fn restore_flex_item_style(
    child: &mut WebCore, width: &CssLength, height: &CssLength,
    display: Display, margins: Option<&[CssLength; 4]>,
) {
    let style = &child.style;
    let changed = &style.box_.width != width || &style.box_.height != height || style.box_.display != display
        || margins.is_some_and(|m| style.spacing.margin_top != m[0] || style.spacing.margin_right != m[1]
            || style.spacing.margin_bottom != m[2] || style.spacing.margin_left != m[3]);
    #[cfg(test)]
    let changed = changed || STYLE_RESTORE_ELISION_DISABLED.with(|disabled| disabled.get());
    if !changed { return; }
    #[cfg(test)]
    if Arc::strong_count(&child.style) > 1 {
        FLEX_STYLE_RESTORE_COW_COPIES.with(|count| count.set(count.get() + 1));
    }
    let style = Arc::make_mut(&mut child.style);
    if &style.box_.width != width { style.box_.width = width.clone(); }
    if &style.box_.height != height { style.box_.height = height.clone(); }
    if style.box_.display != display { style.box_.display = display; }
    if let Some(m) = margins {
        if style.spacing.margin_top != m[0] { style.spacing.margin_top = m[0].clone(); }
        if style.spacing.margin_right != m[1] { style.spacing.margin_right = m[1].clone(); }
        if style.spacing.margin_bottom != m[2] { style.spacing.margin_bottom = m[2].clone(); }
        if style.spacing.margin_left != m[3] { style.spacing.margin_left = m[3].clone(); }
    }
}

fn restore_flex_item_style_from_source(
    child: &mut WebCore, width: &CssLength, height: &CssLength,
    display: Display, margins: Option<&[CssLength; 4]>, source: Option<&FlexStyleSource>,
) {
    let reuse = true;
    #[cfg(test)]
    let reuse = reuse && !FLEX_STYLE_SOURCE_REUSE_DISABLED.with(|disabled| disabled.get())
        && !STYLE_RESTORE_ELISION_DISABLED.with(|disabled| disabled.get());
    if reuse {
        if let Some(source) = source {
            if source.temporary.as_ptr() == Arc::as_ptr(&child.style) {
                child.style = source.original.clone();
                return;
            }
        }
    }
    restore_flex_item_style(child, width, height, display, margins);
}

#[inline]
fn layout_flex_item(
    child: &mut WebCore, constraints: &Constraints, engine: &LayoutEngine, kind: &'static str,
) {
    let constraints = canonical_flex_item_constraints(child, constraints, engine);
    layout_flex_item_canonical(child, &constraints, engine, kind);
}

#[inline]
fn canonical_flex_item_constraints(
    child: &WebCore, constraints: &Constraints, engine: &LayoutEngine,
) -> Constraints {
    let mut constraints = *constraints;
    // A boxed block/flex/grid formatter replaces the incoming height basis with its
    // own resolved height before laying out descendants. Canonicalize only an
    // unused input, so preliminary and final footer children share the existing
    // constraint-aware cache without treating equal heights as equal geometry.
    if constraints.available_height.is_some() {
        if unused_item_height_basis(child, engine) {
            constraints.available_height = None;
        } else if forced_height_basis_is_inert(child, &constraints, engine) {
            constraints.available_height = None;
            #[cfg(test)]
            FLEX_FORCED_HEIGHT_BASIS_REUSES.with(|count| count.set(count.get() + 1));
        }
    }
    constraints
}

#[inline]
fn layout_flex_item_canonical(
    child: &mut WebCore, constraints: &Constraints, engine: &LayoutEngine, kind: &'static str,
) {
    let _hot = crate::layout::perf::node_span(kind, child.node_id);
    engine.layout_box(child, constraints);
}

fn forced_height_basis_is_inert(
    child: &WebCore, constraints: &Constraints, engine: &LayoutEngine,
) -> bool {
    #[cfg(test)]
    if FLEX_FORCED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.get()) {
        return false;
    }
    let (Some(forced), Some(available)) = (constraints.forced_height, constraints.available_height) else {
        return false;
    };
    let style = &child.style;
    if !forced.is_finite() || !available.is_finite() || forced < 0.0 || available < 0.0
        || child.used_display() != Display::Flex
        || !matches!(child.tag.as_str(), "div" | "section" | "article" | "main")
        || style.text.writing_mode != WritingMode::HorizontalTB
        || !matches!(style.layout.flex_direction, FlexDirection::Column | FlexDirection::ColumnReverse)
        || style.layout.flex_wrap != FlexWrap::Nowrap || !style.box_.height.is_auto()
        || style.box_.aspect_ratio.is_some()
        || !(style.box_.min_height.has_percentage() || style.box_.max_height.has_percentage())
        || style.container_type != ContainerType::Normal
        || child.has_height_containment() || child.has_width_containment() || child.skips_contents()
        || style.box_.position != Position::Static
        || super::establishes_positioned_containing_block(child)
        || super::establishes_fixed_positioned_containing_block(child)
        || engine.used_borders_for(child).is_some()
        || !engine.flex_content_height_memo.0.borrow().as_ref()
            .is_some_and(|memo| memo.eligible.contains(&child.node_id))
    {
        return false;
    }
    // The forced size must be unaltered by BOTH sets of limits. The formatter
    // then hands exactly that same definite height to descendants. This proof
    // resolves only this box's scalar edges/limits, never descendant inputs.
    let font = style.font_size_px(constraints.parent_font_px, constraints.root_font_px);
    let rbox = engine.res_box(style, font, constraints.available_width, constraints.root_font_px);
    let with_basis = engine.resolved_content_height_limits(style, &rbox,
        Some(available), font, constraints.root_font_px);
    let without_basis = engine.resolved_content_height_limits(style, &rbox,
        None, font, constraints.root_font_px);
    forced >= with_basis.0 && forced <= with_basis.1
        && forced >= without_basis.0 && forced <= without_basis.1
}

fn unused_item_height_basis(child: &WebCore, engine: &LayoutEngine) -> bool {
    #[cfg(test)]
    if FLEX_UNUSED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.get()) {
        return false;
    }
    matches!(child.used_display(), Display::Block | Display::InlineBlock | Display::Flex
        | Display::InlineFlex | Display::Grid | Display::InlineGrid)
        && matches!(child.tag.as_str(), "div" | "span" | "p" | "a" | "ul" | "ol" | "li"
            | "section" | "article" | "footer" | "header" | "nav" | "main" | "aside")
        && child.style.text.writing_mode == WritingMode::HorizontalTB
        && !child.style.box_.height.has_percentage()
        && !child.style.box_.min_height.has_percentage()
        && !child.style.box_.max_height.has_percentage()
        // In a vertical container the height basis is the inline size the
        // item's percentage margins and padding resolve against
        // (`prepare_box_for_layout`; test `a_vertical_flex_containers_auto_
        // width_grows_with_its_items_percentage_padding`).
        && (child.style.box_parent_writing_mode == WritingMode::HorizontalTB || {
            let spacing = &child.style.spacing;
            ![&spacing.margin_top, &spacing.margin_right, &spacing.margin_bottom, &spacing.margin_left,
                &spacing.padding_top, &spacing.padding_right, &spacing.padding_bottom, &spacing.padding_left]
                .iter().any(|length| length.has_percentage())
        })
        // Quirks percentage heights see through an auto-height block to this basis.
        && !engine.skips_for_quirks_percentage_height(child)
        && engine.flex_content_height_memo.0.borrow().as_ref()
            .is_some_and(|memo| memo.eligible.contains(&child.node_id))
}

// Called only after a fresh measurement in the same pure parent invocation.
// The natural height must already be final, and every direct item must discard
// the changed incoming height basis. Multiple column items additionally prove
// invariant frozen allocations and exact retained canonical sizing inputs.
// This is a demand-driven item check, not a subtree proof or memo admission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColdFlexRejection {
    ParentRow, ParentExcluded, NoFreshGeometry, MainAllocation,
    #[cfg(test)]
    Disabled,
    Formatter, RootSizing, RootDependency, Dirty, Constraints, Excluded,
    ItemDependency, MultipleItems, ItemAllocation, ItemConstraints,
}

impl ColdFlexRejection {
    fn profile_kind(self) -> &'static str {
        match self {
            Self::ParentRow => "flex-cold-reject-parent-row",
            Self::ParentExcluded => "flex-cold-reject-parent-excluded",
            Self::NoFreshGeometry => "flex-cold-reject-no-fresh-geometry",
            Self::MainAllocation => "flex-cold-reject-main-allocation",
            #[cfg(test)]
            Self::Disabled => "flex-cold-reject-disabled",
            Self::Formatter => "flex-cold-reject-formatter",
            Self::RootSizing => "flex-cold-reject-root-sizing",
            Self::RootDependency => "flex-cold-reject-root-dependency",
            Self::Dirty => "flex-cold-reject-dirty",
            Self::Constraints => "flex-cold-reject-constraints",
            Self::Excluded => "flex-cold-reject-excluded",
            Self::ItemDependency => "flex-cold-reject-item-dependency",
            Self::MultipleItems => "flex-cold-reject-multiple-items",
            Self::ItemAllocation => "flex-cold-reject-item-allocation",
            Self::ItemConstraints => "flex-cold-reject-item-constraints",
        }
    }
}

#[cfg(test)]
fn can_reuse_cold_flex_height_geometry(
    engine: &LayoutEngine, child: &WebCore, constraints: &Constraints,
) -> bool {
    cold_flex_height_geometry_rejection(engine, child, constraints).is_none()
}

fn cold_flex_height_geometry_rejection(
    engine: &LayoutEngine, child: &WebCore, constraints: &Constraints,
) -> Option<ColdFlexRejection> {
    let style = &child.style;
    let is_row = matches!(style.layout.flex_direction, FlexDirection::Row | FlexDirection::RowReverse);
    #[cfg(test)]
    {
        let disabled = if is_row { FLEX_COLD_ROW_GEOMETRY_REUSE_DISABLED.with(|flag| flag.get()) }
            else { FLEX_COLD_COLUMN_GEOMETRY_REUSE_DISABLED.with(|flag| flag.get()) };
        if disabled { return Some(ColdFlexRejection::Disabled); }
    }
    if child.used_display() != Display::Flex
        || style.text.writing_mode != WritingMode::HorizontalTB
        || !(is_row || (style.layout.flex_direction == FlexDirection::Column
            && style.layout.flex_wrap == FlexWrap::Nowrap
            && matches!(style.layout.justify_content, JustifyContent::Normal | JustifyContent::FlexStart)))
    { return Some(ColdFlexRejection::Formatter); }
    if !style.box_.height.is_auto() || style.box_.aspect_ratio.is_some()
        || !(style.box_.min_height.is_auto() || style.box_.min_height == CssLength::Zero
            || style.box_.min_height == CssLength::Px(0.0))
        || !(style.box_.max_height.is_none() || style.box_.max_height.is_auto())
        || style.layout.row_gap.has_percentage()
    { return Some(ColdFlexRejection::RootSizing); }
    if style.box_.position != Position::Static
        || super::establishes_positioned_containing_block(child)
        || super::establishes_fixed_positioned_containing_block(child)
        || child.has_height_containment() || child.has_width_containment()
        || style.container_type != ContainerType::Normal || child.skips_contents()
        || style.rare().contain_intrinsic_height_auto || style.rare().contain_intrinsic_width_auto
    { return Some(ColdFlexRejection::RootDependency); }
    if child.layout.layout_dirty || child.layout.intrinsic_dirty
        || child.has_dirty_layout_descendant || child.has_dirty_descendant
    { return Some(ColdFlexRejection::Dirty); }
    if constraints.available_height.is_some() || constraints.forced_width.is_some()
        || constraints.forced_height != Some(child.layout.content_rect.h)
        || child.layout.last_containing_height.is_some()
        || child.layout.last_forced_height.is_some() || child.layout.last_forced_width.is_some()
        || child.layout.last_containing_width != constraints.available_width
        || child.layout.margin_rect.x != constraints.x || child.layout.margin_rect.y != constraints.y
        || !child.layout.last_independent_formatting_context
        || !constraints.force_independent_formatting_context
    { return Some(ColdFlexRejection::Constraints); }
    if !engine.flex_content_height_memo.0.borrow().as_ref().is_some_and(|memo|
            memo.eligible.contains(&child.node_id)
                && memo.positioning_independent.contains(&child.node_id))
    {
        return Some(ColdFlexRejection::Excluded);
    }
    let wrap_reverse = style.layout.flex_wrap.is_reverse();
    let mut participating = 0;
    let inert_items = child.effective_children().iter().all(|item| {
        if item.used_display() == Display::None
            || (item.tag == "#text" && item.text.chars().all(|c| c.is_ascii_whitespace())) {
            return true;
        }
        if !is_row {
            participating += 1;
        }
        unused_item_height_basis(item, engine)
            && if is_row {
                !item.style.box_.height.is_auto()
                    || effective_align_self(item, flex_align_items(style), wrap_reverse) != AlignItems::Stretch
            } else {
                !item.style.layout.flex_basis.has_percentage() && item.style.layout.flex_grow == 0.0
                    && !item.style.spacing.margin_top.is_auto() && !item.style.spacing.margin_bottom.is_auto()
                    // Measured under an indefinite flexed height (css-flexbox §9.8),
                    // percentage heights below resolved as `auto`; the final
                    // definite pass must resolve them again.
                    && !(item.layout.last_forced_height_indefinite
                        && has_percentage_height_descendant(item, 64))
            }
    });
    if !inert_items { return Some(ColdFlexRejection::ItemDependency); }
    if is_row || participating == 1 { return None; }
    if participating == 0 { return Some(ColdFlexRejection::MultipleItems); }
    #[cfg(test)]
    if FLEX_MULTI_COLUMN_REUSE_DISABLED.with(|flag| flag.get()) {
        return Some(ColdFlexRejection::MultipleItems);
    }
    multi_column_cold_constraints_rejection(engine, child, constraints)
}

fn multi_column_cold_constraints_rejection(
    engine: &LayoutEngine, child: &WebCore, constraints: &Constraints,
) -> Option<ColdFlexRejection> {
    let font = child.style.font_size_px(constraints.parent_font_px, constraints.root_font_px);
    let root_font = constraints.root_font_px;
    let width = child.layout.content_rect.w;
    let height = child.layout.content_rect.h;
    if ![width, height, child.layout.content_rect.x, child.layout.content_rect.y, font, root_font]
        .iter().all(|value| value.is_finite()) || width < 0.0 || height < 0.0
    { return Some(ColdFlexRejection::ItemConstraints); }
    for item in child.effective_children() {
        if item.used_display() == Display::None
            || (item.tag == "#text" && item.text.chars().all(|c| c.is_ascii_whitespace())) {
            continue;
        }
        let style = &item.style;
        // Both signs of residual free space freeze these items at the same
        // hypothetical size. Absolute preferred dimensions prevent the new
        // definite parent height from changing either basis or cross sizing.
        if style.layout.flex_grow != 0.0 || style.layout.flex_shrink != 0.0
            || !style.layout.flex_basis.is_auto() || style.box_.aspect_ratio.is_some()
            || !matches!(style.box_.height, CssLength::Px(value) if value.is_finite() && value >= 0.0)
            || !matches!(style.box_.width, CssLength::Px(value) if value.is_finite() && value >= 0.0)
            || !(style.box_.min_height == CssLength::Zero || style.box_.min_height == CssLength::Px(0.0))
            || !(style.box_.max_height.is_none() || style.box_.max_height.is_auto())
            || style.box_.position != Position::Static || item.layout.layout_dirty
            || item.layout.intrinsic_dirty || item.has_dirty_descendant || item.has_dirty_layout_descendant
        { return Some(ColdFlexRejection::ItemAllocation); }
        let item_font = style.font_size_px(font, root_font);
        let rb = engine.res_box(style, item_font, width, root_font);
        let Some(resolved_height) = rb.content_height else {
            return Some(ColdFlexRejection::ItemConstraints);
        };
        let main = resolved_height.max(0.0);
        if ![main, rb.margin_top, rb.margin_bottom].iter().all(|value| value.is_finite()) {
            return Some(ColdFlexRejection::ItemConstraints);
        }
        let expected = canonical_flex_item_constraints(item, &item_constraints(
            Some(height), width, child.layout.content_rect.x, child.layout.content_rect.y,
            font, root_font, None, Some(main)), engine);
        if expected.available_height.is_some() || expected.forced_width.is_some()
            || item.layout.last_containing_width.to_bits() != expected.available_width.to_bits()
            || item.layout.last_containing_height != expected.available_height
            || item.layout.last_forced_width != expected.forced_width
            || item.layout.last_forced_height.map(f32::to_bits) != expected.forced_height.map(f32::to_bits)
            || item.layout.last_forced_height_indefinite
            || item.layout.last_independent_formatting_context != expected.force_independent_formatting_context
            || !item.layout.last_independent_formatting_context
            || item.layout.content_rect.h.to_bits() != main.to_bits()
        { return Some(ColdFlexRejection::ItemConstraints); }
    }
    #[cfg(test)]
    FLEX_MULTI_COLUMN_REUSES.with(|count| count.set(count.get() + 1));
    None
}

/// Whether a column item's flex basis is definite while its column's height
/// is not: a length `flex-basis`, or an `auto` basis over a length `height`
/// or a ratio-derived one. Percentages have nothing to resolve against, and
/// `content` or an automatic height measures content.
fn column_flex_basis_is_definite(child: &WebCore) -> bool {
    let basis = &child.style.layout.flex_basis;
    let size = if matches!(basis, CssLength::Auto) { &child.style.box_.height } else { basis };
    if matches!(size, CssLength::Content | CssLength::Stretch) || size.has_percentage() {
        return false;
    }
    if size.is_auto() {
        return size.intrinsic().is_none() && child.style.box_.aspect_ratio.is_some();
    }
    !size.is_none()
}

fn item_constraints(
    available_h: Option<f32>,
    available_width: f32,
    x: f32,
    y: f32,
    parent_font_px: f32,
    root_font_px: f32,
    forced_width: Option<f32>,
    forced_height: Option<f32>,
) -> Constraints {
    let mut c = Constraints::with_forced(
        available_width,
        x,
        y,
        parent_font_px,
        root_font_px,
        forced_width,
        forced_height,
    );
    c.available_height = available_h;
    c.force_independent_formatting_context = true;
    c
}

pub(crate) fn first_baseline_offset(node: &WebCore) -> Option<f32> {
    #[cfg(test)]
    crate::frame::inset_animation_work_tests::record("first-baseline-visit", node.node_id);
    // css-contain-2 §3.2: a layout-contained box exports no baseline; flex
    // and grid alignment synthesize one (WPT `contain-layout-baseline-00x`).
    if node.has_layout_containment() {
        return None;
    }
    // css-layout-api-1 §6.2.2: a `layout()` box's callback gives its baseline.
    if crate::layout::custom::layout_name(node) != 0
        && let Some(baseline) = crate::layout::custom::callback_baseline(node)
    {
        return baseline;
    }
    // A horizontal form control's own baseline, which its layout stored
    // (`inline_layout::control_baseline_y`); a vertical one synthesizes it.
    if node.style.text.writing_mode == WritingMode::HorizontalTB
        && crate::layout::inline_layout::has_control_baseline(node)
    {
        return Some(node.layout.baseline - node.layout.margin_rect.y);
    }
    // A grid container's first baseline follows grid order, not document
    // order (css-grid-1 §10.10).
    if let Some(y) = crate::layout::grid::grid_container_baseline(node, false) {
        return y.map(|y| y - node.layout.margin_rect.y);
    }
    // A flex container's follows its first line (css-flexbox-1 §8.5).
    if let Some(y) = flex_container_baseline(node, false) {
        return Some(y - node.layout.margin_rect.y);
    }
    // A table's is its first row's, not its caption's (css-align-3 §9.1).
    if let Some(y) = crate::layout::table::table_container_baseline(node, false) {
        return Some(y - node.layout.margin_rect.y);
    }
    // A multicol container's comes from its highest first line over all
    // columns (`block::multicol_baseline`; WPT css-multicol `baseline-002`).
    if let Some(y) = crate::layout::block::multicol_baseline(node, false) {
        return y.map(|y| y - node.layout.margin_rect.y);
    }
    if let Some(line) = node.layout.line_cache.first() {
        if line.height > 0.0 {
            return Some(line.y + line.ascent - node.layout.margin_rect.y);
        }
    }
    // A fieldset's rendered legend sits in its border, outside the content
    // whose first line gives the baseline (HTML §15.3.13; Chrome 154, WPT
    // `fieldset-baseline-alignment`).
    let rendered_legend = (node.tag == "fieldset").then(|| node.children.iter()
        .position(|ch| ch.tag == "legend" && ch.style.box_.float == Float::None
            && !matches!(ch.style.box_.position, Position::Absolute | Position::Fixed))).flatten();
    for (index, ch) in node.children.iter().enumerate() {
        if ch.style.box_.position == Position::Absolute || ch.style.box_.position == Position::Fixed
            || Some(index) == rendered_legend
        {
            continue;
        }
        if let Some(off) = first_baseline_offset(ch) {
            // A horizontal flex container exports its own baseline (§8.5:
            // the first line's baseline-sharing group, not its first child
            // in document order), which its layout left in `baseline`
            // (WPT `flexbox-baseline-multi-line-horiz-003/004` references:
            // a column of rows whose second item is baseline-aligned).
            if matches!(node.used_display(), Display::Flex | Display::InlineFlex)
                && inline_axis_is_horizontal(node.style.text.writing_mode)
                && !node.has_layout_containment()
            {
                return Some(node.layout.baseline - node.layout.margin_rect.y);
            }
            return Some(off + ch.layout.margin_rect.y - node.layout.margin_rect.y);
        }
    }
    None
}

/// A horizontal-tb flex container's exported first or last baseline in
/// document y (css-flexbox-1 §8.5, set by its layout); `None` for other
/// boxes, for a container without items, and under layout containment.
pub(crate) fn flex_container_baseline(node: &WebCore, last: bool) -> Option<f32> {
    if !matches!(node.used_display(), Display::Flex | Display::InlineFlex)
        || !inline_axis_is_horizontal(node.style.text.writing_mode)
        || node.has_layout_containment() { return None; }
    let baselines = node.layout.rare_geometry.as_ref()?.grid_baselines?;
    baselines[last as usize].map(|y| node.layout.border_rect.y + y)
}

/// A vertical flex container's exported first or last baseline in document
/// x (css-flexbox-1 §8.5, set by its layout); `None` for other boxes.
pub(crate) fn flex_container_baseline_x(node: &WebCore, last: bool) -> Option<f32> {
    if !matches!(node.used_display(), Display::Flex | Display::InlineFlex)
        || inline_axis_is_horizontal(node.style.text.writing_mode)
        || node.has_layout_containment() { return None; }
    let baselines = node.layout.rare_geometry.as_ref()?.grid_baselines?;
    baselines[last as usize].map(|x| node.layout.border_rect.x + x)
}

/// The physical x of a vertical box's first baseline, from its first line in
/// block order. CSS Inline 3 §4.1: vertical typographic mode (`mixed` or
/// `upright` text) aligns central baselines, at the middle of the line box;
/// sideways text aligns alphabetic ones, `ascent` from the line-over edge
/// (Chrome: 20px and 40px items in a vertical-rl `align-items: baseline`
/// row share their centres; in sideways-rl the 20px item sits off-centre).
pub(crate) fn vertical_first_baseline_x(node: &WebCore) -> Option<f32> {
    vertical_line_baseline_x(node, true)
}

/// The x of a vertical box's last line's baseline (its last in-flow
/// descendant's, through the tree in reverse order).
pub(crate) fn vertical_last_baseline_x(node: &WebCore) -> Option<f32> {
    vertical_line_baseline_x(node, false)
}

fn vertical_line_baseline_x(node: &WebCore, first: bool) -> Option<f32> {
    // A vertical multicol container's baseline is taken over all its
    // columns (`vertical::multicol_baseline_x`).
    if let Some(x) = super::inline_layout::vertical::multicol_baseline_x(node, first) { return x; }
    // A vertical grid exported its baseline-sharing group's (css-grid-2
    // §10.10), not its first item's line (WPT css-flexbox
    // `flex-align-baseline-grid-002`/`-003`; grid's `vertical_baseline_x`
    // reads it the same way).
    if let Some(x) = crate::layout::grid::grid_container_baseline_x(node, !first) { return Some(x); }
    // The last line is the clamped one when a `line-clamp` hides later lines
    // (`block::last_visible_line`).
    let line = if first { node.layout.line_cache.first() } else { super::block::last_visible_line(node) };
    if let (Some(geometry), Some(line)) = (node.layout.inline_flow_geometry(), line)
        && line.height > 0.0
    {
        let physical = geometry.physical_rect(node.layout.content_rect,
            Rect::new(line.x, line.y, line.width, line.height));
        return Some(match geometry.writing_mode {
            WritingMode::SidewaysLR => physical.x + line.ascent,
            WritingMode::SidewaysRL => physical.right() - line.ascent,
            _ if node.style.text.text_orientation == TextOrientation::Sideways => physical.right() - line.ascent,
            _ => physical.x + physical.w / 2.0,
        });
    }
    let in_flow = |child: &&WebCore| !matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
        && !child.layout.clamp_hidden;
    if first { node.children.iter().filter(in_flow).find_map(|child| vertical_line_baseline_x(child, true)) }
    else { node.children.iter().rev().filter(in_flow).find_map(|child| vertical_line_baseline_x(child, false)) }
}

/// A flex item's baseline offset from its cross-start margin edge in a
/// vertical container. Box Alignment 3 §9.1: an item without a baseline
/// parallel to the cross axis synthesizes a central one from its border box
/// (Chrome: an empty or horizontal 50x30 item centres on a vertical text
/// item's central baseline; in a vertical-rl column, vertical items centre
/// on the line and a horizontal one puts its alphabetic baseline there).
///
/// The synthesized baseline is the container's dominant one (css-align-3
/// §9.1, css-inline-3 §4.1): central under `mixed`/`upright`, alphabetic
/// under sideways text, at the line-under edge of the border box. That edge
/// is the left one except in sideways-lr (WPT css-flexbox
/// `baseline-synthesis-002`, `-vert-lr-line-under`).
fn vertical_flex_baseline_offset(child: &WebCore, container: (WritingMode, TextOrientation), row: bool,
    cross_from_far_edge: bool, last: bool) -> Option<f32>
{
    let (margin, border) = (child.layout.margin_rect, child.layout.border_rect);
    if row {
        let (mode, orientation) = container;
        let alphabetic = matches!(mode, WritingMode::SidewaysRL | WritingMode::SidewaysLR)
            || orientation == TextOrientation::Sideways;
        let synthesized = if !alphabetic { border.x + border.w / 2.0 }
            else if mode == WritingMode::SidewaysLR { border.right() }
            else { border.x };
        let x = (if last { vertical_last_baseline_x(child) } else { vertical_first_baseline_x(child) })
            .unwrap_or(synthesized);
        // A `last baseline` offset runs from the cross-end margin edge.
        return Some(if cross_from_far_edge != last { margin.right() - x } else { x - margin.x });
    }
    // Column: first-baseline offsets run from the top margin edge, which is
    // the cross-end edge in an rtl column (the caller marks those items
    // `baseline_far`); `last baseline` ones from the bottom margin edge, to
    // a horizontal item's last line or the synthesized central baseline.
    let central = border.y + border.h / 2.0;
    let horizontal = inline_axis_is_horizontal(child.style.text.writing_mode);
    if last {
        let y = horizontal.then(|| crate::layout::block::find_last_in_flow_baseline(child)).flatten()
            .unwrap_or(central);
        return Some(margin.bottom() - y);
    }
    Some(horizontal.then(|| first_baseline_offset(child)).flatten().unwrap_or(central - margin.y))
}

fn outer_cross_size(child: &WebCore, is_row: bool) -> f32 {
    // Flexbox 9.4 uses the signed outer size. Shared margin_rect geometry
    // clamps negative margins for other consumers, so it is not a sizing input.
    if is_row {
        child.layout.border_rect.h
            + child.layout.resolved_margin_top
            + child.layout.resolved_margin_bottom
    } else {
        child.layout.border_rect.w
            + child.layout.resolved_margin_left
            + child.layout.resolved_margin_right
    }
}

/// `justify-content` with a writing-mode `start`/`end` (stored as
/// `flex-start`/`flex-end`) resolved against a reversed main axis, where it
/// packs at the opposite flex edge (css-align-3 §5.1; Chrome 154:
/// `row-reverse; justify-content: start` packs at the left).
fn flex_justify_content(style: &ComputedStyle, reversed: bool) -> JustifyContent {
    let value = style.layout.justify_content;
    if !reversed || !crate::css::box_alignment::writing_mode_edge(style,
        crate::css::box_alignment::AlignmentProperty::JustifyContent) { return value; }
    match value {
        JustifyContent::FlexStart => JustifyContent::FlexEnd,
        JustifyContent::FlexEnd => JustifyContent::FlexStart,
        other => other,
    }
}

/// A container's `align-items` and whether it is a writing-mode edge.
fn flex_align_items(style: &ComputedStyle) -> (AlignItems, bool) {
    (style.layout.align_items, crate::css::box_alignment::writing_mode_edge(style,
        crate::css::box_alignment::AlignmentProperty::AlignItems))
}

/// CSS Writing Modes §5.1 makes the used direction LTR for upright text
/// in vertical typographic modes, which sets the flex inline-start edge.
fn flex_inline_start(style: &ComputedStyle) -> PhysicalSide {
    let direction = if super::inline_layout::is_all_upright(style) {
        Direction::LTR
    } else {
        style.text.direction
    };
    inline_start_side(style.text.writing_mode, direction)
}

/// css-align-3 §5.1: whether an item's `self-start`/`self-end` (its own
/// `align-self`, or the container's `align-items` when that is `auto`)
/// lies on the opposite side of the cross axis from the container's start:
/// the item's own start side on that axis is the container's end. In a
/// horizontal-tb column an `rtl` item's self-start is its right edge (WPT
/// `flexbox-align-self-vert-002`; `layout_abs_children` does the same for
/// static positions). `cross_horizontal` is the container's cross axis.
fn self_edge_flips(container: &WebCore, child: &WebCore, cross_start: PhysicalSide, cross_horizontal: bool) -> bool {
    use crate::css::box_alignment::{is_self_edge, AlignmentProperty};
    let self_relative = if child.style.layout.align_self == AlignSelf::Auto {
        is_self_edge(&container.style, AlignmentProperty::AlignItems)
    } else {
        is_self_edge(&child.style, AlignmentProperty::AlignSelf)
    };
    self_relative && {
        let wm = child.style.text.writing_mode;
        let side = if cross_horizontal == inline_axis_is_horizontal(wm) {
            flex_inline_start(&child.style)
        } else {
            block_start_side(wm)
        };
        side != cross_start
    }
}

/// `parent_align` is the container's `align-items`; `parent_edge` whether
/// it is a writing-mode `start`/`end`, which `wrap-reverse` does not flip
/// (css-align-3 §5.1; Chrome 154: `align-items: start` stays at the top).
fn effective_align_self(
    child: &WebCore,
    (parent_align, parent_edge): (AlignItems, bool),
    wrap_reverse: bool,
) -> AlignItems {
    let a = effective_align_self_inner(child, parent_align);
    let edge = if child.style.layout.align_self == AlignSelf::Auto { parent_edge } else {
        crate::css::box_alignment::writing_mode_edge(&child.style,
            crate::css::box_alignment::AlignmentProperty::AlignSelf)
    };
    if wrap_reverse && !edge {
        match a {
            AlignItems::FlexStart => AlignItems::FlexEnd,
            AlignItems::FlexEnd => AlignItems::FlexStart,
            other => other,
        }
    } else {
        a
    }
}

fn effective_align_self_inner(child: &WebCore, parent_align: AlignItems) -> AlignItems {
    match child.style.layout.align_self {
        AlignSelf::Auto => parent_align,
        AlignSelf::Stretch => AlignItems::Stretch,
        AlignSelf::FlexStart => AlignItems::FlexStart,
        AlignSelf::FlexEnd => AlignItems::FlexEnd,
        AlignSelf::Center => AlignItems::Center,
        AlignSelf::Baseline => AlignItems::Baseline,
        AlignSelf::LastBaseline => AlignItems::LastBaseline,
    }
}

// ─── finish: set box rects ───────────────────────────────────────────────────

fn finish_flex(
    node: &mut WebCore,
    rbox: &ResolvedBox,
    content_x: f32,
    content_y: f32,
    content_w: f32,
    content_h: f32,
) {
    node.layout.content_rect = Rect::new(content_x, content_y, content_w, content_h);
    node.layout.padding_rect = Rect::new(
        content_x - rbox.padding_left,
        content_y - rbox.padding_top,
        content_w + rbox.padding_left + rbox.padding_right,
        content_h + rbox.padding_top + rbox.padding_bottom,
    );
    node.layout.border_rect = Rect::new(
        node.layout.padding_rect.x - rbox.border_left,
        node.layout.padding_rect.y - rbox.border_top,
        node.layout.padding_rect.w + rbox.border_left + rbox.border_right,
        node.layout.padding_rect.h + rbox.border_top + rbox.border_bottom,
    );
    node.layout.margin_rect = Rect::new(
        node.layout.border_rect.x - rbox.margin_left,
        node.layout.border_rect.y - rbox.margin_top,
        node.layout.border_rect.w + rbox.margin_left + rbox.margin_right,
        node.layout.border_rect.h + rbox.margin_top + rbox.margin_bottom,
    );
    node.layout.baseline = content_y + content_h;

    node.layout.resolved_margin_top = rbox.margin_top;
    node.layout.resolved_margin_right = rbox.margin_right;
    node.layout.resolved_margin_bottom = rbox.margin_bottom;
    node.layout.resolved_margin_left = rbox.margin_left;
    node.layout.resolved_border_top = rbox.border_top;
    node.layout.resolved_border_right = rbox.border_right;
    node.layout.resolved_border_bottom = rbox.border_bottom;
    node.layout.resolved_border_left = rbox.border_left;
    node.layout.resolved_pad_top = rbox.padding_top;
    node.layout.resolved_pad_right = rbox.padding_right;
    node.layout.resolved_pad_bottom = rbox.padding_bottom;
    node.layout.resolved_pad_left = rbox.padding_left;
    node.layout.resolved_content_width = content_w;
}

/// css-align-3 §abspos-sizing (csswg-drafts#4659): an abspos child of a flex
/// container centred in its static-position rectangle along its inline axis
/// has, as available space there, twice the distance from that rectangle's
/// centre to the nearer containing-block edge (WPT css-position
/// `position-absolute-center-001/002`).
pub(crate) struct FlexStaticCentring {
    static_rect: Rect,
    main_horizontal: bool,
    justify_content: JustifyContent,
    align_items: AlignItems,
    /// The cross-start edge is the right or bottom one.
    cross_far: bool,
}

impl FlexStaticCentring {
    /// For a flex container whose abspos children take their static
    /// position from it (the final containing-block pass, `relayout_positioned_descendants_against_final_cb`).
    pub(crate) fn of(node: &WebCore) -> Option<Self> {
        if !matches!(node.used_display(), Display::Flex | Display::InlineFlex) { return None; }
        let logical_row = matches!(node.style.layout.flex_direction, FlexDirection::Row | FlexDirection::RowReverse);
        Some(Self {
            static_rect: node.layout.content_rect,
            main_horizontal: logical_row == inline_axis_is_horizontal(node.style.text.writing_mode),
            justify_content: flex_justify_content(&node.style, matches!(
                node.style.layout.flex_direction, FlexDirection::RowReverse | FlexDirection::ColumnReverse)),
            align_items: flex_align_items(&node.style).0,
            cross_far: matches!(if logical_row { block_start_side(node.style.text.writing_mode) }
                else { flex_inline_start(&node.style) },
                PhysicalSide::Right | PhysicalSide::Bottom),
        })
    }

    /// The cross-axis margin-edge static position of an abspos child with
    /// `align-self: safe center`, as `(axis is horizontal, position)`.
    /// css-position-3 §3.5.1 resolves the auto insets of a centred box to an
    /// inset-modified containing block placed symmetrically around the
    /// static-position rectangle's centre (here the flex content box,
    /// css-flexbox-1 §4.1), as wide as the containing block allows; the box
    /// is centred in it, and css-align-3 §4.4 aligns it as `start` instead
    /// when it overflows that rectangle. `start` is the flex container's
    /// cross-start edge, the box being aligned as its sole flex item.
    /// Chrome 157 agrees in horizontal-tb (WPT css-flexbox
    /// `flex-abspos-align-self-safe-outer-cb-001/002`: `top: 0` in a row,
    /// `left: 106px` in a column); its vertical-rl results do not follow this
    /// (tracker row 59).
    pub(crate) fn safe_cross_position(&self, child: &WebCore, containing_rect: Rect) -> Option<(bool, f32)> {
        if !matches!(child.style.box_.position, Position::Absolute)
            || child.style.layout.align_self == AlignSelf::Auto
            || child.style.layout.align_safety & crate::css::property_defs::SAFETY_ALIGN_SELF == 0
            || effective_align_self_inner(child, self.align_items) != AlignItems::Center
        {
            return None;
        }
        let horizontal = !self.main_horizontal;
        let insets = &child.style.box_;
        let (static_axis, rect_start, rect_len, cb_start, cb_len, size) = if horizontal {
            (insets.left.is_auto() && insets.right.is_auto(), self.static_rect.x, self.static_rect.w,
                containing_rect.x, containing_rect.w, child.layout.margin_rect.w)
        } else {
            (insets.top.is_auto() && insets.bottom.is_auto(), self.static_rect.y, self.static_rect.h,
                containing_rect.y, containing_rect.h, child.layout.margin_rect.h)
        };
        if !static_axis { return None; }
        let centre = rect_start + rect_len / 2.0;
        let half = (centre - cb_start).min(cb_start + cb_len - centre).max(0.0);
        let position = if size > 2.0 * half + 0.01 {
            if self.cross_far { centre + half - size } else { centre - half }
        } else {
            centre - size / 2.0
        };
        Some((horizontal, position))
    }

    pub(crate) fn narrowed_containing_block(&self, child: &WebCore, containing_rect: Rect) -> Option<Rect> {
        if !matches!(child.style.box_.position, Position::Absolute) { return None; }
        let horizontal = inline_axis_is_horizontal(child.style.text.writing_mode);
        let (static_axis, size_auto) = if horizontal {
            (child.style.box_.left.is_auto() && child.style.box_.right.is_auto(), child.style.box_.width.is_auto())
        } else {
            (child.style.box_.top.is_auto() && child.style.box_.bottom.is_auto(), child.style.box_.height.is_auto())
        };
        let centred = if horizontal == self.main_horizontal {
            matches!(self.justify_content, JustifyContent::Center | JustifyContent::SpaceAround | JustifyContent::SpaceEvenly)
        } else {
            effective_align_self_inner(child, self.align_items) == AlignItems::Center
        };
        if !(static_axis && size_auto && centred) { return None; }
        let (rect_start, rect_len, cb_start, cb_len) = if horizontal {
            (self.static_rect.x, self.static_rect.w, containing_rect.x, containing_rect.w)
        } else {
            (self.static_rect.y, self.static_rect.h, containing_rect.y, containing_rect.h)
        };
        let centre = rect_start + rect_len / 2.0;
        let available = (2.0 * (centre - cb_start).min(cb_start + cb_len - centre)).max(0.0);
        (available < cb_len - 0.01).then(|| if horizontal {
            Rect { x: centre - available / 2.0, w: available, ..containing_rect }
        } else {
            Rect { y: centre - available / 2.0, h: available, ..containing_rect }
        })
    }
}

fn layout_abs_children(engine: &LayoutEngine, node: &mut WebCore, font_px: f32, root_font_px: f32,
    positioned_paths: Option<Vec<FlexChildPath>>, auto_gutter: FlexAutoBars,
) {
    // CSS spec: containing block for absolutely positioned children is the padding box
    // of the nearest positioned ancestor.
    // The scrollbar gutters are outside the containing block and the
    // static-position rectangle (WPT `scrollbar-gutter-abspos-001`).
    let (gutter_left, gutter_right, flex_hbar) = flex_scrollbar_space(engine, node, auto_gutter);
    let containing_rect = if crate::layout::establishes_positioned_containing_block(node) {
        let rect = crate::layout::scrollport_padding_rect(node.layout.padding_rect, gutter_left, gutter_right);
        Rect { h: (rect.h - flex_hbar).max(0.0), ..rect }
    } else {
        engine.pos_cb.get()
    };
    let full_content = node.layout.content_rect;
    let scroll_rect = Rect::new(full_content.x + gutter_left, full_content.y,
        (full_content.w - gutter_left - gutter_right).max(0.0), full_content.h);
    let static_rect = Rect { h: (full_content.h - flex_hbar).max(0.0), ..scroll_rect };
    let logical_row = matches!(
        node.style.layout.flex_direction,
        FlexDirection::Row | FlexDirection::RowReverse
    );
    let main_horizontal = logical_row == inline_axis_is_horizontal(node.style.text.writing_mode);
    let main_start = if logical_row {
        flex_inline_start(&node.style)
    } else {
        block_start_side(node.style.text.writing_mode)
    };
    let cross_start = if logical_row {
        block_start_side(node.style.text.writing_mode)
    } else {
        flex_inline_start(&node.style)
    };
    let main_far = matches!(
        node.style.layout.flex_direction,
        FlexDirection::RowReverse | FlexDirection::ColumnReverse
    ) ^ matches!(main_start, PhysicalSide::Right | PhysicalSide::Bottom);
    let cross_far = matches!(cross_start, PhysicalSide::Right | PhysicalSide::Bottom);
    let justify_content = flex_justify_content(&node.style, matches!(
        node.style.layout.flex_direction, FlexDirection::RowReverse | FlexDirection::ColumnReverse));
    let safe_justify =
        node.style.layout.align_safety & crate::css::property_defs::SAFETY_JUSTIFY_CONTENT != 0;
    let (align_items, align_items_edge) = flex_align_items(&node.style);
    let wrap_reverse = node.style.layout.flex_wrap.is_reverse();
    let sideways_lr = node.style.text.writing_mode == WritingMode::SidewaysLR;
    // Whether the container's `align-items` is `self-start`/`self-end`.
    let items_self_relative = node.style.rare().box_alignment.as_ref()
        .and_then(|values| values[crate::css::box_alignment::AlignmentProperty::AlignItems.index()])
        .is_some_and(|value| matches!(value.keyword,
            crate::css::box_alignment::AlignmentKeyword::SelfStart
            | crate::css::box_alignment::AlignmentKeyword::SelfEnd));
    let abs_paths = positioned_paths
        .unwrap_or_else(|| collect_flex_children_filtered(node, true));
    for path in abs_paths {
        let child = child_mut(node, &path);
        layout_positioned(engine, child, containing_rect, font_px, root_font_px);
        let centring = FlexStaticCentring { static_rect, main_horizontal, justify_content, align_items, cross_far };
        if let Some(narrowed) = centring.narrowed_containing_block(child, containing_rect) {
            layout_positioned(engine, child, narrowed, font_px, root_font_px);
        }

        // Flexbox 4.1: static alignment uses the flex content box, independently
        // of the containing block used to resolve explicit insets.
        let static_x = child.style.box_.left.is_auto() && child.style.box_.right.is_auto();
        let static_y = child.style.box_.top.is_auto() && child.style.box_.bottom.is_auto();
        if (static_x || static_y) && matches!(child.style.box_.position, Position::Absolute) {
            // Auto margins are zero when computing a flex child's static position.
            if static_y && child.style.spacing.margin_top.is_auto() {
                child.layout.resolved_margin_top = 0.0;
            }
            if static_x && child.style.spacing.margin_right.is_auto() {
                child.layout.resolved_margin_right = 0.0;
            }
            if static_y && child.style.spacing.margin_bottom.is_auto() {
                child.layout.resolved_margin_bottom = 0.0;
            }
            if static_x && child.style.spacing.margin_left.is_auto() {
                child.layout.resolved_margin_left = 0.0;
            }
            let border = child.layout.border_rect;
            child.layout.margin_rect = Rect::new(
                border.x - child.layout.resolved_margin_left,
                border.y - child.layout.resolved_margin_top,
                border.w + child.layout.resolved_margin_left + child.layout.resolved_margin_right,
                border.h + child.layout.resolved_margin_top + child.layout.resolved_margin_bottom,
            );
            let (main_free, cross_free) = if main_horizontal {
                (
                    static_rect.w - child.layout.margin_rect.w,
                    static_rect.h - child.layout.margin_rect.h,
                )
            } else {
                (
                    static_rect.h - child.layout.margin_rect.h,
                    static_rect.w - child.layout.margin_rect.w,
                )
            };
            let main_alignment = match justify_content {
                // css-align-3 §4.2: in a vertical main axis `left`/`right` are
                // the line-left/-right edges when it is the inline axis, and
                // otherwise behave as `start` (the top), never `flex-start`
                // (WPT `flex-abspos-staticpos-justify-content-007`, `-vertWM-001`).
                JustifyContent::Left | JustifyContent::Right if !main_horizontal => {
                    // Line-left is the top except in `sideways-lr`.
                    let to_bottom = logical_row && ((justify_content == JustifyContent::Right)
                        != sideways_lr);
                    if to_bottom != main_far { JustifyContent::FlexEnd } else { JustifyContent::FlexStart }
                }
                // The box is aligned as the sole item of the container, so
                // distributed space centres it even when it overflows (WPT
                // `flex-abspos-staticpos-justify-content-*`: an 8px box in a
                // 4px container sits at -2px for `space-around`/`-evenly`).
                JustifyContent::SpaceAround | JustifyContent::SpaceEvenly => JustifyContent::Center,
                other => other,
            };
            let (main_offset, _) = justify_spacing(
                main_alignment,
                main_free,
                1,
                0.0,
                main_far,
                safe_justify,
                main_far,
            );
            // Overflow safety does not change the static-position rectangle.
            // Explicit safe self-alignment is applied to the positioned box below.
            let cross_alignment = effective_align_self_inner(child, align_items);
            // css-flexbox-1 §4.1 (WPT `flex-abspos-staticpos-align-self-*`):
            // `wrap-reverse` swaps the cross-start and cross-end of the
            // static-position rectangle for the flex-relative values (`normal`
            // and `stretch` act as `flex-start`), not for the writing-mode
            // `start`/`end`; `baseline` falls back to start and `last baseline`
            // to end without the swap.
            let edge = if child.style.layout.align_self == AlignSelf::Auto { align_items_edge } else {
                crate::css::box_alignment::writing_mode_edge(&child.style,
                    crate::css::box_alignment::AlignmentProperty::AlignSelf)
            };
            // `self-start`/`self-end` take the box's own start side of the
            // cross axis (WPT `flex-abspos-staticpos-align-self-rtl-004`: an
            // `ltr` box in an `rtl` column container).
            use crate::css::box_alignment::{AlignmentKeyword, AlignmentProperty};
            let self_relative = if child.style.layout.align_self == AlignSelf::Auto {
                items_self_relative
            } else {
                child.style.rare().box_alignment.as_ref()
                    .and_then(|values| values[AlignmentProperty::AlignSelf.index()])
                    .is_some_and(|value| matches!(value.keyword,
                        AlignmentKeyword::SelfStart | AlignmentKeyword::SelfEnd))
            };
            let self_flip = self_relative && {
                let wm = child.style.text.writing_mode;
                let side = if !main_horizontal == inline_axis_is_horizontal(wm) {
                    flex_inline_start(&child.style)
                } else {
                    block_start_side(wm)
                };
                side != cross_start
            };
            let flip = (wrap_reverse && !edge) != self_flip;
            let at_cross_end = match cross_alignment {
                AlignItems::Center => None,
                AlignItems::Baseline => Some(false),
                AlignItems::LastBaseline => Some(true),
                AlignItems::FlexEnd => Some(!flip),
                _ => Some(flip),
            };
            let cross_offset = match at_cross_end {
                None => cross_free / 2.0,
                Some(end) => if end != cross_far { cross_free } else { 0.0 },
            };
            let (mut target_x, mut target_y) = if main_horizontal {
                (static_rect.x + main_offset, static_rect.y + cross_offset)
            } else {
                (static_rect.x + cross_offset, static_rect.y + main_offset)
            };
            // `safe center` against the inset-modified containing block
            // (`FlexStaticCentring::safe_cross_position`); the final
            // containing-block pass applies it again once that block is known.
            if let Some((horizontal, position)) = centring.safe_cross_position(child, containing_rect) {
                if horizontal { target_x = position; } else { target_y = position; }
            }
            let dx = if static_x { target_x - child.layout.margin_rect.x } else { 0.0 };
            let dy = if static_y { target_y - child.layout.margin_rect.y } else { 0.0 };
            if dx != 0.0 || dy != 0.0 {
                crate::layout::shift_rects(child, dx, dy);
            }
            // A positioned ancestor may resolve its final containing box later.
            // Preserve the flex static margin-edge position for that pass.
            child.layout.abs_static_x = static_x.then_some(target_x);
            child.layout.abs_static_x_is_right_edge = false;
            child.layout.abs_static_y = static_y.then_some(target_y);
        }
    }
    crate::layout::update_scroll_extents_from_children(
        engine,
        node,
        scroll_rect.x,
        scroll_rect.y,
        scroll_rect.w,
        scroll_rect.h,
    );
}

/// The left and right vertical-scrollbar gutters and the horizontal bar
/// height of a flex scroller, in any writing mode (they are physical): an
/// `overflow-y: scroll` bar or `scrollbar-gutter: stable`, and an
/// `overflow-x: scroll` bar where the box reserves one
/// (`WebCore::reserves_horizontal_scrollbar`); and the `auto` bars a
/// previous pass found shown (`settle_flex_auto_bars`). Items are laid out
/// beside them (CSS 2.1 §11.1.1).
fn flex_scrollbar_space(engine: &LayoutEngine, node: &WebCore, auto: FlexAutoBars) -> (f32, f32, f32) {
    let (left, right) = crate::layout::vertical_scrollbar_gutters(engine, node, auto.vertical);
    let shown = match node.used_overflow().0 {
        Overflow::Scroll => true,
        Overflow::Auto => auto.horizontal,
        _ => false,
    };
    let hbar = if shown && node.reserves_horizontal_scrollbar() && !engine.uses_viewport_scrollbar(node) {
        node.style.scrollbar_width_px()
    } else {
        0.0
    };
    (left, right, hbar)
}

#[cfg(test)]
mod percentage_height_and_svg_tests {
    use super::*;

    fn document_capture_reference<R>(legacy: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { CONTENT_HEIGHT_DOCUMENT_PASS_REFERENCE.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(CONTENT_HEIGHT_DOCUMENT_PASS_REFERENCE.with(|flag| flag.replace(legacy)));
        run()
    }

    #[test]
    fn flex_document_pass_no_flex_keeps_discovery_but_allocates_no_metadata() {
        let source = format!("<main>{}</main>", "<section><div><span>Text</span></div></section>".repeat(256));
        let doc = crate::parse_html(&source);
        let engine = LayoutEngine::new();
        let run = |legacy| document_capture_reference(legacy, || {
            CONTENT_HEIGHT_MEMO_PREPARATION.with(|counts| counts.set([0; 4]));
            let _scope = engine.flex_content_height_memo.begin_document_pass(&engine, &doc.root);
            let state = engine.flex_content_height_memo.0.borrow();
            let state = state.as_ref().unwrap();
            (CONTENT_HEIGHT_MEMO_PREPARATION.with(|counts| counts.get()),
                [state.captures.len(), state.eligible.len(), state.positioning_independent.len()])
        });
        let actual = run(false);
        let expected = run(true);
        assert_eq!(actual.0[0], expected.0[0]);
        assert!(actual.0[0] > 1024);
        assert_eq!(actual.0[1..], [0; 3]);
        assert_eq!(actual.1, [0; 3]);
        assert!(expected.0[1..].iter().all(|count| *count > 1024));
        assert!(engine.flex_content_height_memo.0.borrow().is_none());
    }

    #[test]
    fn flex_document_pass_island_preserves_ancestors_and_full_rejection_proofs() {
        for rejection in ["ordinary", "component", "subgrid", "positioned", "anonymous"] {
            let source = format!("<main id=outer>{}<section id=island><div id=item><span id=leaf>Text</span></div></section></main>",
                "<aside><div>Unrelated</div></aside>".repeat(256));
            let mut doc = crate::parse_html(&source);
            let island = doc.get_element_by_id("island").unwrap();
            let item = doc.get_element_by_id("item").unwrap();
            let leaf = doc.get_element_by_id("leaf").unwrap();
            Arc::make_mut(&mut doc.get_box_by_id_mut(island).unwrap().style).box_.display = Display::Flex;
            let mut engine = LayoutEngine::new();
            let mut reference_engine = LayoutEngine::new();
            match rejection {
                "component" => {
                    doc.get_box_by_id_mut(leaf).unwrap().tag = "widget".into();
                    for engine in [&mut engine, &mut reference_engine] {
                        engine.component_registry.register("widget", Arc::new(|_, _| (30.0, 20.0)), Arc::new(|_, _, _, _, _, _, _| {}));
                    }
                }
                "subgrid" => Arc::make_mut(&mut doc.get_box_by_id_mut(leaf).unwrap().style).layout.subgrid_rows = true,
                "positioned" => Arc::make_mut(&mut doc.get_box_by_id_mut(leaf).unwrap().style).box_.position = Position::Fixed,
                "anonymous" => doc.get_box_by_id_mut(leaf).unwrap().node_id = 0,
                _ => {}
            }
            let _reference_scope = reference_engine.flex_content_height_memo.begin(&reference_engine, &doc.root);
            CONTENT_HEIGHT_MEMO_PREPARATION.with(|counts| counts.set([0; 4]));
            let _scope = engine.flex_content_height_memo.begin_document_pass(&engine, &doc.root);
            let work = CONTENT_HEIGHT_MEMO_PREPARATION.with(|counts| counts.get());
            let actual = engine.flex_content_height_memo.0.borrow();
            let actual = actual.as_ref().unwrap();
            let reference = reference_engine.flex_content_height_memo.0.borrow();
            let reference = reference.as_ref().unwrap();
            let mut needed: HashSet<_> = doc.input_propagation_path(island).into_iter()
                .map(|(id, _)| id).filter(|id| reference.captures.contains_key(id)).collect();
            Document::walk_all(doc.get_node(island).unwrap(), &mut |node| {
                if node.node_id != 0 { needed.insert(node.node_id); }
            });
            assert_eq!(actual.captures.keys().copied().collect::<HashSet<_>>(), needed, "{rejection}");
            for id in &needed {
                assert!(actual.captures[id] == reference.captures[id], "capture/{rejection}/{id}");
            }
            for id in [island, item] {
                assert_eq!(actual.eligible.contains(&id), reference.eligible.contains(&id), "eligible/{rejection}");
                assert_eq!(actual.positioning_independent.contains(&id), reference.positioning_independent.contains(&id), "positioned/{rejection}");
            }
            assert!(!actual.eligible.contains(&doc.get_element_by_id("outer").unwrap()));
            assert_eq!(work[1], needed.len());
            assert!(work[1] * 16 < reference.captures.len());
        }
    }

    #[test]
    fn flex_document_pass_cold_resize_and_mutation_preserve_baseline_geometry() {
        for direction in ["ltr", "rtl"] {
            let source = format!("<!doctype html><style>body{{margin:0;font:12px 'Rune Cache Fixture'}}\
                #outer{{padding:3px}}#island{{display:flex;flex-wrap:wrap;align-items:baseline;gap:4px}}\
                #column{{display:flex;flex-direction:column;width:140px}}\
                .item{{flex:1 1 90px;min-width:0;padding:2px;border:1px solid;direction:{direction}}}\
                </style><main id=outer><aside>Unrelated static content</aside><section id=island>\
                <div class=item id=item>Some <b>wrapping words</b></div><div class=item>Second row</div>\
                <div class=item id=column><div>Nested header</div><div style='display:flex'><span>Footer</span><b>Badge</b></div></div>\
                <div class=item style='display:grid;grid-template-columns:auto 1fr'><span>Grid</span><b>Text</b></div>\
                </section></main>");
            let run = |legacy| document_capture_reference(legacy, || {
                let mut fonts = super::super::inline_layout::cache_test_font_system(false);
                let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 500.0, 400.0);
                frame.engine.font_system = Some(&mut fonts);
                let mut snapshots = Vec::new();
                for (pass, width) in [500.0, 180.0, 640.0, 240.0].into_iter().enumerate() {
                    if pass > 0 {
                        let id = frame.doc.get_element_by_id("item").unwrap();
                        frame.doc.set_attribute(id, "style", match pass {
                            1 => "font-size:19px;min-height:20px",
                            2 => "height:50%;align-self:stretch",
                            _ => "max-height:40px;align-self:baseline",
                        });
                        frame.resize(width, 400.0);
                        frame.mark_layout_dirty();
                    }
                    frame.update_frame();
                    snapshots.push(frame.doc.clone());
                }
                snapshots
            });
            let actual = run(false);
            let expected = run(true);
            for (actual, expected) in actual.iter().zip(&expected) {
                assert_height_context_geometry_parity(&actual.root, &expected.root);
                let baselines = |doc: &Document| {
                    let mut result = Vec::new();
                    Document::walk_all(&doc.root, &mut |node| {
                        result.push((node.layout.baseline, node.layout.box_fragments.clone(),
                            node.layout.line_cache.iter().map(|line| line.visual_segments.iter()
                                .map(|segment| (segment.logical_start, segment.length, segment.level,
                                    segment.x, segment.width)).collect::<Vec<_>>()).collect::<Vec<_>>()));
                    });
                    result
                };
                assert_eq!(baselines(actual), baselines(expected));
                assert_eq!(Document::scroll_width(&actual.root), Document::scroll_width(&expected.root));
                assert_eq!(Document::scroll_height(&actual.root), Document::scroll_height(&expected.root));
            }
        }
    }

    #[test]
    fn row_percentage_height_replaced_auto_minimum_uses_definite_cross_basis() {
        for (height, overflow, minimum, expected_width) in [
            ("100%", "clip", "auto", 3400.0 / 774.0 * 440.0),
            ("50%", "clip", "auto", 3400.0 / 774.0 * 220.0),
            ("100%", "visible", "auto", 3400.0 / 774.0 * 440.0),
            ("100%", "hidden", "auto", 1430.0),
            ("100%", "clip", "0", 1430.0),
        ] {
            let doc = layout(&format!(r#"<style>
                #wrap {{display:flex;width:1430px;height:440px;justify-content:center;overflow:hidden}}
                img {{width:auto;height:{height};max-width:none;overflow:{overflow};min-width:{minimum}}}
                </style><div id=wrap><img id=image width=3400 height=774></div>"#));
            let image = rect(&doc, "#image");
            assert!((image.w - expected_width).abs() < 0.1,
                "height:{height};overflow:{overflow};min-width:{minimum}: {:?}", image);
            let expected_height = if height == "50%" { 220.0 } else { 440.0 };
            assert!((image.h - expected_height).abs() < 0.1, "{height}: {:?}", image);
        }
    }

    #[test]
    fn column_auto_cross_fit_content_subtracts_edges_and_wraps_nested_flex_text() {
        for align in ["start", "center", "end"] {
            for box_sizing in ["content-box", "border-box"] {
                let doc = layout(&format!("<style>body{{margin:0}}#wrap{{display:flex;flex-direction:column;align-items:{align};width:220px;overflow:auto}}#tag{{display:flex;flex:none;padding:8px 24px;border:1px solid;box-sizing:{box_sizing};font:16px/20px monospace}}</style><div id=wrap><a id=tag><span>Les 500 Champions africains 2026</span></a></div>"));
                let tag = crate::dom::query_selector(&doc.root, "#tag").unwrap().layout.border_rect;
                assert!((tag.w - 220.0).abs() < 0.1, "{align} {box_sizing}: {tag:?}");
                assert!(tag.h > 36.0, "tag must wrap: {align} {box_sizing}: {tag:?}");
                let wrap = crate::dom::query_selector(&doc.root, "#wrap").unwrap();
                assert!(wrap.layout.scroll_width <= wrap.layout.content_rect.w + 0.1);
            }
        }
    }

    #[test]
    fn column_auto_cross_fit_content_keeps_min_content_overflow() {
        let doc = layout("<style>body{margin:0}#wrap{display:flex;flex-direction:column;align-items:start;width:100px}#tag{padding:8px 24px;border:1px solid;font:16px/20px monospace;white-space:nowrap}</style><div id=wrap><div id=tag>Unbreakable long phrase</div></div>");
        assert!(rect(&doc, "#tag").w > 100.0, "fit-content must retain the min-content floor");
    }

    #[test]
    fn column_replaced_auto_minimum_keeps_width_constrained_content_height() {
        for (overflow, minimum, expected_height) in [
            ("clip", "auto", 200.0), ("visible", "auto", 200.0),
            ("hidden", "auto", 40.0), ("clip", "0", 40.0),
        ] {
            let doc = layout(&format!(r#"<style>
                #wrap {{display:flex;flex-direction:column;width:100px;height:40px;overflow:hidden}}
                img {{width:100px;height:auto;max-height:none;overflow:{overflow};min-height:{minimum}}}
                </style><div id=wrap><img id=image width=400 height=800></div>"#));
            let image = rect(&doc, "#image");
            assert!((image.h - expected_height).abs() < 0.1,
                "overflow:{overflow};min-height:{minimum}: {:?}", image);
        }
    }

    #[test]
    fn column_ratio_height_is_definite_for_nested_percentage_image_wrappers() {
        for (sizing, extra, expected_content_height) in [
            ("content-box", "", 333.0),
            ("border-box", "padding:10px;border:2px solid", 309.0),
            ("content-box", "max-height:300px", 300.0),
            ("content-box", "min-height:400px", 400.0),
        ] {
            let doc = layout(&format!(r#"
                <style>body{{margin:0}}#card{{display:flex;flex-direction:column;
                width:222px;aspect-ratio:2/3;box-sizing:{sizing};{extra}}}
                #link,#wrapper{{display:block;position:relative;width:100%;height:100%}}
                #wrapper::before{{content:'';display:block;height:0;padding-top:66.6666667%}}
                #image{{position:absolute;inset:0;width:100%;height:100%;object-fit:cover}}
                </style><article id=card><a id=link><div id=wrapper>
                <img id=image width=600 height=400></div></a></article>"#));
            for selector in ["#card", "#link", "#wrapper", "#image"] {
                let node = crate::dom::query_selector(&doc.root, selector).unwrap();
                assert!((node.layout.content_rect.h-expected_content_height).abs()<0.5,
                    "{sizing}/{extra}/{selector}: {:?}",node.layout.content_rect);
            }
        }
    }

    #[test]
    fn flex_content_measurement_contains_descendant_heading_margins() {
        let doc = layout(r#"<style>body{margin:0}#column{display:flex;flex-direction:column;width:770px}
            h1{height:48px;margin:0 0 10px}#next{height:100px}</style>
            <div id=column><div id=header><h1></h1></div><div id=next></div></div>"#);
        assert_eq!(rect(&doc,"#header").h,58.0);
        assert_eq!(rect(&doc,"#next").y,58.0);
        assert_eq!(rect(&doc,"#column").h,158.0);
    }

    #[test]
    fn nested_column_ratio_with_zero_minimum_preserves_preferred_height() {
        for height in ["auto", "433.125px"] {
            let doc = layout(&format!(r#"<style>body{{margin:0}}#row{{display:flex;width:900px;align-items:start}}
                #main{{width:770px}}#player{{display:flex;flex-direction:column;width:770px;
                aspect-ratio:16/9;min-height:0;height:{height}}}
                h1{{height:48px;margin:0 0 10px}}#flow{{height:674px}}
                </style><div id=row><main id=main><div id=player><div id=header><h1></h1></div>
                <nav id=nav><div id=flow></div></nav></div></main></div>"#));
            let expected = 433.125;
            assert!((rect(&doc,"#player").h-expected).abs()<0.01,"{height}: {:?}",rect(&doc,"#player"));
            assert!((rect(&doc,"#row").h-expected).abs()<0.01,"{height}: {:?}",rect(&doc,"#row"));
            assert_eq!(rect(&doc,"#header").h,58.0);
        }
    }

    #[test]
    fn nested_column_ratio_default_auto_minimum_contains_flow_content() {
        for (extra, expected) in [("",732.0),("max-height:600px",600.0),("overflow:auto",433.125)] {
            let doc = layout(&format!(r#"<style>body{{margin:0}}#row{{display:flex;width:900px;align-items:start}}
                #main{{width:770px}}#player{{display:flex;flex-direction:column;width:770px;
                aspect-ratio:16/9;min-height:auto;{extra}}}
                h1{{height:48px;margin:0 0 10px}}#flow{{height:674px}}
                </style><div id=row><main id=main><div id=player><div id=header><h1></h1></div>
                <nav id=nav><div id=flow></div></nav></div></main></div>"#));
            assert!((rect(&doc,"#player").h-expected).abs()<0.01,"{extra}: {:?}",rect(&doc,"#player"));
            assert!((rect(&doc,"#row").h-expected).abs()<0.01,"{extra}: {:?}",rect(&doc,"#row"));
            assert_eq!(rect(&doc,"#header").h,58.0);
        }
    }

    #[test]
    fn nested_flex_auto_cross_size_ignores_trailing_out_of_flow_content() {
        for suffix in ["", "\n<div class=popup></div>\n"] {
            let doc = layout(&format!("<style>body{{margin:0}}#header{{display:flex;align-items:center;height:50px}}\
                #start{{display:flex;align-items:center}}#menu{{position:relative}}\
                #toggle{{display:inline-flex;align-items:center;justify-content:center;width:32px;height:32px}}\
                #icon{{width:20px;height:20px}}.popup{{position:absolute;top:100%;height:0}}</style>\
                <div id=header><div id=start><div id=menu>\n<label id=toggle><span id=icon></span></label>{suffix}</div>\
                <div style='width:50px;height:50px'></div></div></div>"));
            assert_eq!(rect(&doc, "#menu").h, 32.0, "suffix={suffix:?}");
            assert_eq!(rect(&doc, "#menu").y, 9.0, "suffix={suffix:?}");
            assert_eq!(rect(&doc, "#icon").y, 15.0, "suffix={suffix:?}");
        }
    }

    #[test]
    fn phantom_lines_keep_static_positions_but_preserved_breaks_keep_height() {
        for (space, text, expected_height) in [
            ("normal", " \n ", 0.0),
            ("pre-line", "A\n", 20.0),
            ("normal", "<br>", 20.0),
        ] {
            let doc = layout(&format!("<style>body{{margin:0}}#box{{position:relative;line-height:20px;\
                white-space:{space}}}#abs{{position:absolute;width:5px;height:5px}}</style>\
                <div id=box>{text}<span id=abs></span></div>"));
            let box_rect = rect(&doc, "#box");
            assert_eq!(box_rect.h, expected_height, "{space}: {text:?}");
            let abs = crate::dom::query_selector(&doc.root, "#abs").unwrap();
            assert_eq!(abs.layout.border_rect.w, 5.0);
            assert_eq!(abs.layout.border_rect.h, 5.0);
            assert_eq!(abs.layout.border_rect.y, box_rect.y + expected_height);
        }
    }

    #[test]
    fn negative_cross_margins_reduce_auto_row_height_before_stretch() {
        let doc = layout("<style>body{margin:0}#host{display:flex;width:400px;border:1px solid}\
            #wrapper{flex:1;margin:-1px}#input{height:32px;box-sizing:border-box;border:1px solid}\
            #button{width:60px;min-height:32px;margin:-1px -1px -1px 0;border:1px solid;box-sizing:border-box}</style>\
            <div id=host><div id=wrapper><div id=input></div></div><div id=button></div></div>");
        let host = crate::dom::query_selector(&doc.root, "#host").unwrap();
        assert_eq!(host.layout.content_rect.h, 30.0);
        assert_eq!(host.layout.border_rect.h, 32.0);
        for selector in ["#wrapper", "#input", "#button"] {
            let item = crate::dom::query_selector(&doc.root, selector).unwrap();
            assert_eq!(item.layout.border_rect.h, 32.0, "{selector}");
            assert_eq!(item.layout.border_rect.y, host.layout.border_rect.y, "{selector}");
        }
    }

    #[test]
    fn negative_cross_margins_affect_alignment_in_both_flex_axes() {
        for (direction, dimensions, margins) in [
            ("row", "width:20px;height:40px", "margin-top:-5px;margin-bottom:-5px"),
            ("column", "width:40px;height:20px", "margin-left:-5px;margin-right:-5px"),
        ] {
            let doc = layout(&format!("<style>body{{margin:0}}#host{{display:flex;flex-direction:{direction};\
                width:100px;height:100px;align-items:center}}#item{{{dimensions};{margins}}}</style>\
                <div id=host><div id=item></div></div>"));
            let host = rect(&doc, "#host");
            let item = crate::dom::query_selector(&doc.root, "#item").unwrap().layout.border_rect;
            let offset = if direction == "row" { item.y - host.y } else { item.x - host.x };
            assert_eq!(offset, 30.0, "{direction}: center the signed outer margin box");
        }
    }

    fn layout(html: &str) -> Document {
        crate::Renderer::new().load_html(html, 800.0)
    }

    fn rect(doc: &Document, selector: &str) -> Rect {
        crate::dom::query_selector(&doc.root, selector).unwrap().layout.content_rect
    }

    fn measurement_item(height: &str) -> WebCore {
        let doc = crate::parse_html(&format!(
            "<style>#item{{display:flex;flex-direction:column;height:{height}}}\
             #nested{{display:flex;flex-direction:column}}\
             #leaf{{height:42px;flex:none}}</style>\
             <div id=item><div id=nested><div id=leaf></div></div></div>"
        ));
        crate::dom::query_selector(&doc.root, "#item").unwrap().clone()
    }

    fn measure(engine: &LayoutEngine, item: &mut WebCore, width: f32) -> f32 {
        measure_content_height(engine, item, width, 0.0, 0.0, 16.0, 16.0)
    }

    #[test]
    fn column_equal_measured_and_final_height_still_requires_percentage_basis_layout() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.set((0, 0)));
            }
        }
        let _reset = Reset;
        let doc = crate::parse_html(
            "<style>#item{height:90px}#fixed{height:42px}#percentage{height:50%}</style>\
             <div id=item><div id=fixed></div><div id=percentage></div></div>");
        let mut item = crate::dom::query_selector(&doc.root, "#item").unwrap().clone();
        let mut reference = item.clone();
        let engine = LayoutEngine::new();
        let reference_engine = LayoutEngine::new();
        let _scope = engine.flex_content_height_memo.begin(&engine, &item);
        FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.set((0, 0)));
        let measured = measure(&engine, &mut item, 320.0);
        assert_eq!(measured, 42.0);
        assert_eq!(item.children[1].layout.content_rect.h, 0.0);
        let preliminary = geometry(&item);
        engine.reset_layout_call_count();
        assert_eq!(measure(&engine, &mut item, 320.0), measured);
        assert_eq!(engine.layout_call_count(), 0, "identical numeric queries reuse the shared memo");
        assert_eq!(geometry(&item), preliminary);
        assert_eq!(FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.get()), (1, 1));

        let constraints = item_constraints(None, 320.0, 0.0, 0.0, 16.0, 16.0, None, Some(measured));
        layout_flex_item(&mut item, &constraints, &engine, "flex-item-final");
        reference_engine.layout_box(&mut reference, &constraints);
        assert_height_context_geometry_parity(&item, &reference);
        assert!(engine.layout_call_count() > 1, "a changed definiteness must traverse descendants");
        assert_eq!(item.layout.content_rect.h, measured);
        assert_eq!(item.children[1].layout.content_rect.h, 21.0,
            "equal numeric height does not make preliminary and forced layouts interchangeable");

        let final_geometry = geometry(&item);
        engine.reset_layout_call_count();
        assert_eq!(measure(&engine, &mut item, 320.0), measured);
        assert_eq!(engine.layout_call_count(), 0);
        assert_eq!(geometry(&item), final_geometry, "numeric hits must not restore preliminary geometry");
        assert_eq!(FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.get()), (2, 1));
    }

    #[test]
    fn content_height_request_counts_distinguish_exact_context_reuse_from_width_changes() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.set((0, 0)));
            }
        }
        let _reset = Reset;
        let doc = crate::parse_html(
            "<style>#item{height:90px}#leaf{height:42px}</style>\
             <div id=item><div id=leaf></div></div>");
        let mut item = crate::dom::query_selector(&doc.root, "#item").unwrap().clone();
        let engine = LayoutEngine::new();
        let _scope = engine.flex_content_height_memo.begin(&engine, &item);
        FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.set((0, 0)));
        for width in [320.0, 160.0, 320.0] {
            assert_eq!(measure(&engine, &mut item, width), 42.0);
        }
        assert_eq!(FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.get()), (1, 2));
    }

    fn geometry(item: &WebCore) -> Vec<(u32, Rect, Rect)> {
        let mut boxes = Vec::new();
        Document::walk_all(item, &mut |node| boxes.push((node.node_id,
            node.layout.content_rect, node.layout.margin_rect)));
        boxes
    }

    #[test]
    fn flex_direct_paths_remove_per_item_heap_copies_and_keep_contents_paths() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_INLINE_PATHS_DISABLED.with(|disabled| disabled.set(false));
                FLEX_PATH_HEAP_COPIES.with(|count| count.set(0));
            }
        }
        let _reset = Reset;
        let mut host = WebCore::new("div");
        for _ in 0..128 { host.children.push(WebCore::new("div")); }
        FLEX_PATH_HEAP_COPIES.with(|count| count.set(0));
        let actual = collect_flex_children(&host);
        assert_eq!(FLEX_PATH_HEAP_COPIES.with(|count| count.get()), 0);
        FLEX_INLINE_PATHS_DISABLED.with(|disabled| disabled.set(true));
        let reference = collect_flex_children(&host);
        assert_eq!(FLEX_PATH_HEAP_COPIES.with(|count| count.get()), 128);
        for (actual, reference) in actual.iter().zip(&reference) {
            assert_eq!(actual.as_slice(), reference.as_slice());
        }
        FLEX_INLINE_PATHS_DISABLED.with(|disabled| disabled.set(false));
        let doc = crate::parse_html("<div id=host><div></div>\
            <div style='display:contents'><div></div><div style='display:contents'>\
            <span></span></div></div><div></div></div>");
        let host = crate::dom::query_selector(&doc.root, "#host").unwrap();
        FLEX_PATH_HEAP_COPIES.with(|count| count.set(0));
        let paths = collect_flex_children(host);
        assert_eq!(paths.iter().map(FlexChildPath::as_slice).collect::<Vec<_>>(),
            vec![&[0][..], &[1, 0][..], &[1, 1, 0][..], &[2][..]]);
        assert_eq!(FLEX_PATH_HEAP_COPIES.with(|count| count.get()), 2);
        assert_eq!(child_ref(host, &paths[2]).tag, "span");
    }

    #[test]
    fn flex_positioned_collection_allocates_no_paths_for_in_flow_items() {
        let doc = crate::parse_html("<div id=host><div></div><div style='display:contents'>\
            <div></div><div style='display:contents'><span></span></div></div></div>");
        let mut host = crate::dom::query_selector(&doc.root, "#host").unwrap().clone();
        FLEX_PATH_HEAP_COPIES.with(|count| count.set(0));
        let empty = collect_flex_children_filtered(&host, true);
        assert!(empty.is_empty());
        assert_eq!(empty.capacity(), 0, "no positioned items need no result allocation");
        assert_eq!(FLEX_PATH_HEAP_COPIES.with(|count| count.get()), 0);
        Arc::make_mut(&mut host.children[0].style).box_.position = Position::Absolute;
        Arc::make_mut(&mut host.children[1].children[1].children[0].style).box_.position = Position::Fixed;
        FLEX_PATH_HEAP_COPIES.with(|count| count.set(0));
        let actual = collect_flex_children_filtered(&host, true);
        assert_eq!(FLEX_PATH_HEAP_COPIES.with(|count| count.get()), 1,
            "only the nested positioned item copies a path");
        let reference: Vec<_> = collect_flex_children(&host).into_iter().filter(|path|
            matches!(child_ref(&host, path).style.box_.position, Position::Absolute | Position::Fixed))
            .collect();
        assert_eq!(actual.iter().map(FlexChildPath::as_slice).collect::<Vec<_>>(),
            reference.iter().map(FlexChildPath::as_slice).collect::<Vec<_>>());
        FLEX_PATH_HEAP_COPIES.with(|count| count.set(0));
    }

    #[test]
    fn flex_fused_restoration_saves_one_path_walk_per_item_with_geometry_parity() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_INLINE_PATHS_DISABLED.with(|disabled| disabled.set(false));
                FLEX_FUSED_RESTORE_DISABLED.with(|disabled| disabled.set(false));
                FLEX_PATH_STEPS.with(|count| count.set(0));
            }
        }
        let _reset = Reset;
        for direction in ["row", "column", "row-reverse", "column-reverse"] {
            let doc = crate::parse_html(&format!("<style>#host{{display:flex;\
                flex-direction:{direction};width:240px;height:160px;flex-wrap:wrap;gap:3px}}\
                .contents{{display:contents}}span{{margin-left:auto;position:relative;left:2px;\
                flex:0 1 60px}}.nested{{display:flex;flex-direction:column;width:90px}}\
                .leaf{{height:50%;min-height:12px}}</style><div id=host>\
                <span>one two</span><div class=contents><div class=contents>\
                <span>three four</span></div><div class=nested><div class=leaf>five six</div>\
                <input value=text></div></div><span>seven eight</span></div>"));
            let mut actual = crate::dom::query_selector(&doc.root, "#host").unwrap().clone();
            let mut reference = actual.clone();
            let engine = LayoutEngine::new();
            let reference_engine = LayoutEngine::new();
            let constraints = Constraints::new(320.0, 7.0, 11.0, 16.0, 16.0);
            FLEX_PATH_STEPS.with(|count| count.set(0));
            engine.layout_box(&mut actual, &constraints);
            let actual_steps = FLEX_PATH_STEPS.with(|count| count.get());
            FLEX_INLINE_PATHS_DISABLED.with(|disabled| disabled.set(true));
            FLEX_FUSED_RESTORE_DISABLED.with(|disabled| disabled.set(true));
            FLEX_PATH_STEPS.with(|count| count.set(0));
            reference_engine.layout_box(&mut reference, &constraints);
            let reference_steps = FLEX_PATH_STEPS.with(|count| count.get());
            FLEX_INLINE_PATHS_DISABLED.with(|disabled| disabled.set(false));
            FLEX_FUSED_RESTORE_DISABLED.with(|disabled| disabled.set(false));
            assert_height_context_geometry_parity(&actual, &reference);
            // Four outer items at depths 1, 3, 2, 1, plus two nested items.
            assert!(reference_steps - actual_steps >= 9, "{direction}: nested passes save walks too");
            for width in [180.0, 320.0] {
                let constraints = Constraints::new(width, 17.0, 23.0, 18.0, 16.0);
                engine.layout_box(&mut actual, &constraints);
                FLEX_FUSED_RESTORE_DISABLED.with(|disabled| disabled.set(true));
                reference_engine.layout_box(&mut reference, &constraints);
                FLEX_FUSED_RESTORE_DISABLED.with(|disabled| disabled.set(false));
                assert_height_context_geometry_parity(&actual, &reference);
            }
        }
    }

    #[test]
    fn translated_height_rejection_validates_each_shared_source_once() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                CONTENT_HEIGHT_SOURCE_DEDUP_DISABLED.with(|disabled| disabled.set(false));
                CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.set(0));
            }
        }
        let _reset = Reset;
        let engine = LayoutEngine::new();
        let mut item = measurement_item("auto");
        engine.layout_box(&mut item, &Constraints::new(320.0, 0.0, 0.0, 16.0, 16.0)
            .with_independent_formatting_context());
        let _scope = engine.flex_content_height_memo.begin(&engine, &item);
        for x in 0..MAX_CONTENT_HEIGHT_CONTEXTS {
            let context = ContentHeightMemo::context(&engine, 320.0, x as f32, 0.0, 16.0, 16.0);
            engine.flex_content_height_memo.insert(&engine, &item, context, 42.0);
        }
        let original = item.style.clone();
        Arc::make_mut(&mut item.style).box_.width = CssLength::Px(200.0);
        let query = ContentHeightMemo::context(&engine, 320.0, 99.0, 0.0, 16.0, 16.0);
        for (disabled, expected) in [(false, 1), (true, MAX_CONTENT_HEIGHT_CONTEXTS)] {
            CONTENT_HEIGHT_SOURCE_DEDUP_DISABLED.with(|flag| flag.set(disabled));
            CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.set(0));
            assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &query), None);
            assert_eq!(CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.get()), expected);
        }
        CONTENT_HEIGHT_SOURCE_DEDUP_DISABLED.with(|disabled| disabled.set(false));
        let changed_context = ContentHeightMemo::context(&engine, 320.0, 4.0, 0.0, 16.0, 16.0);
        engine.flex_content_height_memo.insert(&engine, &item, changed_context, 43.0);
        CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.set(0));
        assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &query), Some(43.0));
        assert_eq!(CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.get()), 2,
            "a distinct source must still be checked after rejection of the shared version");
        item.style = original;
        assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &query), Some(42.0));
        item.has_dirty_layout_descendant = true;
        CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.set(0));
        assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &query), None);
        assert_eq!(CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.get()), 0);
    }

    #[test]
    fn cold_column_zero_minimum_caps_skip_nested_height_layout_with_geometry_parity() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_ZERO_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.set(false));
                FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.set((0, 0)));
            }
        }
        let _reset = Reset;
        for cap in ["height:0", "max-height:0;flex-basis:80px",
            "height:0;aspect-ratio:2;width:180px", "height:0;box-sizing:border-box;padding:4px"] {
            let doc = crate::parse_html(&format!("<style>#host{{display:flex;flex-direction:column;\
                height:160px;width:240px}}#item{{{cap}}}.nested{{display:flex;flex-direction:column;\
                min-height:0}}.leaf{{height:50%;min-height:18px}}</style><div id=host><div id=item>\
                <div class=nested><div class=nested><div class=nested><div class=leaf>\
                one two three four</div><input value=text></div></div></div></div></div>"));
            let mut actual = crate::dom::query_selector(&doc.root, "#host").unwrap().clone();
            let mut reference = actual.clone();
            let engine = LayoutEngine::new();
            let reference_engine = LayoutEngine::new();
            let constraints = Constraints::new(320.0, 7.0, 11.0, 16.0, 16.0);
            FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.set((0, 0)));
            engine.layout_box(&mut actual, &constraints);
            let actual_misses = FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.get().1);
            let actual_calls = engine.layout_call_count();
            FLEX_ZERO_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.set(true));
            FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.set((0, 0)));
            reference_engine.layout_box(&mut reference, &constraints);
            let reference_misses = FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.get().1);
            FLEX_ZERO_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.set(false));
            assert_height_context_geometry_parity(&actual, &reference);
            assert!(reference_misses > actual_misses, "{cap}: skip the cold minimum measurement");
            assert!(reference_engine.layout_call_count() > actual_calls,
                "{cap}: remove recursive layout work, not just a memo lookup");
        }
    }

    #[test]
    fn flex_resolve_scratch_retains_capacity_but_resets_line_and_round_state() {
        let mut scratch = FlexResolveScratch::default();
        scratch.begin_line(8);
        scratch.frozen.extend([true; 8]);
        scratch.min_violators.extend(0..8);
        scratch.max_violators.extend(0..8);
        let capacities = (scratch.frozen.capacity(), scratch.min_violators.capacity(),
            scratch.max_violators.capacity());
        let pointers = (scratch.frozen.as_ptr(), scratch.min_violators.as_ptr(),
            scratch.max_violators.as_ptr());
        scratch.begin_round();
        assert_eq!(scratch.frozen, vec![true; 8]);
        assert!(scratch.min_violators.is_empty() && scratch.max_violators.is_empty());
        for count in [3, 8, 0, 5] {
            scratch.begin_line(count);
            assert!(scratch.frozen.is_empty());
            assert!(scratch.min_violators.is_empty() && scratch.max_violators.is_empty());
            scratch.frozen.extend(std::iter::repeat(false).take(count));
            scratch.min_violators.extend(0..count);
            scratch.max_violators.extend(0..count);
            assert_eq!(capacities, (scratch.frozen.capacity(), scratch.min_violators.capacity(),
                scratch.max_violators.capacity()));
            assert_eq!(pointers, (scratch.frozen.as_ptr(), scratch.min_violators.as_ptr(),
                scratch.max_violators.as_ptr()));
        }
    }

    fn flex_reuse_pair(html: &str) -> (Document, Document, usize, usize) {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_RESOLVE_SCRATCH_REUSE_DISABLED.with(|disabled| disabled.set(false));
                FLEX_EARLY_STRETCH_DISABLED.with(|disabled| disabled.set(false));
            }
        }
        let _reset = Reset;
        let mut actual = crate::parse_html(html);
        let mut reference = actual.clone();
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        FLEX_RESOLVE_SCRATCH_REUSE_DISABLED.with(|disabled| disabled.set(false));
        FLEX_EARLY_STRETCH_DISABLED.with(|disabled| disabled.set(false));
        // Attribute this pair's cost difference to scratch/early-stretch reuse,
        // not the independent recovery of freshly measured column geometry.
        column_geometry_reference(true, || engine.layout(&mut actual, 400.0));
        let actual_count = engine.layout_call_count();
        FLEX_RESOLVE_SCRATCH_REUSE_DISABLED.with(|disabled| disabled.set(true));
        FLEX_EARLY_STRETCH_DISABLED.with(|disabled| disabled.set(true));
        column_geometry_reference(true, || reference_engine.layout(&mut reference, 400.0));
        let reference_count = reference_engine.layout_call_count();
        assert_height_context_geometry_parity(&actual.root, &reference.root);
        (actual, reference, actual_count, reference_count)
    }

    #[test]
    fn flex_scratch_reuse_preserves_multiple_grow_and_shrink_clamp_rounds() {
        for (width, rules, expected) in [
            (300, "#host>div{flex:1 1 50px;min-width:0}#a{max-width:60px}#b{max-width:100px}",
                [60.0, 100.0, 140.0]),
            (150, "#host>div{flex:0 1 100px;min-width:0}#host>#a{min-width:90px}#host>#b{min-width:40px}",
                [90.0, 40.0, 20.0]),
        ] {
            let (actual, _, _, _) = flex_reuse_pair(&format!(
                "<style>#host{{display:flex;width:{width}px}}{rules}</style>\
                 <div id=host><div id=a></div><div id=b></div><div id=c></div></div>"));
            for (selector, width) in ["#a", "#b", "#c"].into_iter().zip(expected) {
                assert!((rect(&actual, selector).w - width).abs() < 0.01);
            }
        }
    }

    #[test]
    fn early_row_stretch_eliminates_nested_preliminary_layout_with_exact_geometry() {
        let html = "<style>#host{display:flex;width:300px;height:120px}\
            #item{display:flex;flex:1;flex-direction:column;padding:5%;border:2px solid}\
            #nested{display:flex;flex-direction:column;flex:1;min-height:0}\
            #leaf{height:50%;min-height:12px;overflow:auto}</style>\
            <div id=host><div id=item><div id=nested><div id=leaf>wrapped words here</div>\
            <input value=hello></div></div></div>";
        let (_, _, actual, reference) = flex_reuse_pair(html);
        assert!(actual < reference,
            "known stretch constraints must avoid preliminary subtree visits: {actual} vs {reference}");
    }

    #[test]
    fn early_stretch_rechecks_changed_width_and_definite_percentage_height_basis() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_EARLY_STRETCH_DISABLED.with(|disabled| disabled.set(false));
            }
        }
        let _reset = Reset;
        let mut actual = crate::parse_html(
            "<style>#host{display:flex;width:100%;height:50vh}\
             #item{display:flex;flex:1;flex-direction:column}\
             #leaf{height:50%;flex:none;overflow:auto}</style>\
             <div id=host><div id=item><div id=leaf>one two three four five</div></div></div>");
        let mut reference = actual.clone();
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        for (width, viewport_height) in [(400.0, 240.0), (160.0, 120.0), (400.0, 240.0)] {
            engine.viewport_h = viewport_height;
            reference_engine.viewport_h = viewport_height;
            FLEX_EARLY_STRETCH_DISABLED.with(|disabled| disabled.set(false));
            engine.layout(&mut actual, width);
            FLEX_EARLY_STRETCH_DISABLED.with(|disabled| disabled.set(true));
            reference_engine.layout(&mut reference, width);
            assert_height_context_geometry_parity(&actual.root, &reference.root);
            assert!((rect(&actual, "#leaf").h - viewport_height * 0.25).abs() < 0.01);
        }
    }

    #[test]
    fn early_stretch_clamped_items_remove_preliminary_and_duplicate_subtree_layouts() {
        for display in ["block", "flex", "grid"] {
            for limits in ["min-height:30px;max-height:60px", "min-height:160px",
                "max-height:0", "min-height:25%;max-height:50%",
                "min-height:calc(20% + 3px);max-height:calc(60% - 2px)"] {
                let (actual, reference, actual_calls, reference_calls) = flex_reuse_pair(&format!(
                    "<style>body{{margin:0}}#host{{display:flex;width:320px;height:120px}}\
                     #item{{display:{display};flex:1;min-width:0;flex-direction:column;\
                     grid-template-columns:1fr;{limits}}}.nested{{display:flex;flex-direction:column;\
                     min-height:0}}#leaf{{height:50%;flex:none}}</style><div id=host><div id=item>\
                     <div class=nested><div class=nested><div id=leaf>one two three</div>\
                     <input value=text></div></div></div></div>"));
                assert_height_context_geometry_parity(&actual.root, &reference.root);
                assert!(actual_calls < reference_calls,
                    "{display}; {limits}: remove subtree layouts: {actual_calls} vs {reference_calls}");
                let item = crate::dom::query_selector(&actual.root, "#item").unwrap();
                assert_eq!(item.layout.last_forced_height, Some(120.0),
                    "retain the final stretch constraint even when the used height is clamped");
            }
        }
    }

    #[test]
    fn early_stretch_clamped_items_preserve_resize_font_and_dirty_content_geometry() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_EARLY_STRETCH_DISABLED.with(|disabled| disabled.set(false));
            }
        }
        let _reset = Reset;
        let mut actual = crate::parse_html(
            "<style>body{margin:0}#host{display:flex;width:100%;height:50vh;gap:3%}\
             #item{display:flex;flex:1;flex-direction:column;min-width:0;min-height:20%;\
             max-height:60%;padding:2%;border:1px solid;box-sizing:border-box}\
             #leaf{height:50%;flex:none}</style><div id=host><div id=item>\
             <div id=leaf>one two three</div><input value=text></div></div>");
        let mut reference = actual.clone();
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        for (width, viewport_height, font) in [(400.0, 240.0, 16.0),
            (180.0, 160.0, 20.0), (400.0, 240.0, 16.0)] {
            for doc in [&mut actual, &mut reference] {
                let id = crate::dom::query_selector(&doc.root, "#leaf").unwrap().node_id;
                let leaf = doc.find_webcore_mut(id).unwrap();
                leaf.children[0].text.push_str(" updated");
                Arc::make_mut(&mut leaf.style).font.font_size = CssLength::Px(font);
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
            }
            engine.viewport_h = viewport_height;
            reference_engine.viewport_h = viewport_height;
            FLEX_EARLY_STRETCH_DISABLED.with(|disabled| disabled.set(false));
            engine.layout(&mut actual, width);
            FLEX_EARLY_STRETCH_DISABLED.with(|disabled| disabled.set(true));
            reference_engine.layout(&mut reference, width);
            assert_height_context_geometry_parity(&actual.root, &reference.root);
        }
    }

    #[test]
    fn column_height_measurement_preserves_inline_badge_pseudo_intrinsic_edges() {
        let html = "<style>body{margin:0;font:16px/20px monospace}\
            #page{display:flex;flex-direction:column;width:600px}\
            #hero{display:flex;align-items:flex-start;min-height:0}\
            #content{width:100%;min-width:0}.component{display:inline-block}\
            .metric{display:inline-block;margin-right:24px}\
            .metric::before{content:'';display:inline-block;margin-right:8px}\
            .metric::after{content:'.';display:inline-block;width:7px}\
            .metric img{width:17px;height:17px}\
            .stats{display:inline-block;width:89px;height:20px;margin-left:5px}\
            </style><div id=page><div id=hero><div id=content><div id=badges>\
            <div class=component><div class=metric id=first><img width=17 height=17>\
            <span class=stats>Posts</span></div></div><div class=component>\
            <div class=metric id=second><img width=17 height=17><span class=stats>Members</span>\
            </div></div></div></div></div></div>";
        let (actual, reference, _, _) = flex_reuse_pair(html);
        assert_height_context_geometry_parity(&actual.root, &reference.root);
        for selector in ["#first", "#second"] {
            let metric = crate::dom::query_selector(&actual.root, selector).unwrap();
            // Image + stats + left margin + empty-before margin + after width.
            assert!(metric.layout.content_rect.w >= 126.0,
                "{selector}: shrink-to-fit must retain generated inline contributions");
            assert!(metric.layout.content_rect.h < 35.0,
                "{selector}: the trailing pseudo must remain on the stats line");
        }
    }

    fn unused_height_basis_pair(html: &str) -> (Document, Document, usize, usize) {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_UNUSED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.set(false));
            }
        }
        let _reset = Reset;
        let mut actual = crate::parse_html(html);
        let mut reference = actual.clone();
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        FLEX_UNUSED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.set(false));
        engine.layout(&mut actual, 400.0);
        FLEX_UNUSED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.set(true));
        reference_engine.layout(&mut reference, 400.0);
        assert_height_context_geometry_parity(&actual.root, &reference.root);
        (actual, reference, engine.layout_call_count(), reference_engine.layout_call_count())
    }

    #[test]
    fn forced_height_basis_reuse_skips_percent_minimum_wrapper_replay() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_FORCED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.set(false));
                FLEX_FORCED_HEIGHT_BASIS_REUSES.with(|count| count.set(0));
                FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.set((0, 0)));
                CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.set(0));
            }
        }
        let _reset = Reset;
        let tiles = "<article><div><span>one two three</span></div><p>more text</p></article>".repeat(50);
        let doc = crate::parse_html(&format!(
            "<style>#item{{display:flex;flex-direction:column;min-height:100%}}\
             article{{flex:0 1 auto;min-height:0}}article>div,article>p{{height:5px}}\
             p{{margin:0}}</style><div id=item>{tiles}</div>"));
        let mut actual = crate::dom::query_selector(&doc.root, "#item").unwrap().clone();
        let mut reference = actual.clone();
        let engine = LayoutEngine::new();
        let reference_engine = LayoutEngine::new();
        let _scope = engine.flex_content_height_memo.begin(&engine, &actual);
        let _reference_scope = reference_engine.flex_content_height_memo.begin(&reference_engine, &reference);
        let initial = item_constraints(None, 1280.0, 0.0, 60.0, 16.0, 16.0, None, Some(760.0));
        layout_flex_item(&mut actual, &initial, &engine, "flex-item-final");
        layout_flex_item(&mut reference, &initial, &reference_engine, "flex-item-final");
        let mut final_constraints = initial;
        final_constraints.available_height = Some(760.0);
        engine.reset_layout_call_count();
        FLEX_FORCED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.set(false));
        FLEX_FORCED_HEIGHT_BASIS_REUSES.with(|count| count.set(0));
        FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.set((0, 0)));
        CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.set(0));
        layout_flex_item(&mut actual, &final_constraints, &engine, "flex-item-final");
        assert_eq!(engine.layout_call_count(), 1, "the existing root cache must prune the replay");
        assert_eq!(FLEX_FORCED_HEIGHT_BASIS_REUSES.with(|count| count.get()), 1);
        assert_eq!(FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.get()), (0, 0));
        assert_eq!(CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.get()), 0);
        FLEX_FORCED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.set(true));
        reference_engine.reset_layout_call_count();
        layout_flex_item(&mut reference, &final_constraints, &reference_engine, "flex-item-final");
        assert!(reference_engine.layout_call_count() >= 51);
        assert!(FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.get()).0 >= 50);
        assert!(CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.get()) >= 50);
        assert_height_context_geometry_parity(&actual, &reference);
    }

    #[test]
    fn forced_height_basis_reuse_preserves_active_clamps_percent_heights_and_callbacks() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_FORCED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.set(false));
            }
        }
        let _reset = Reset;
        for (extra, expected) in [
            ("min-height:100%", true), ("min-height:calc(50% + 3px)", true),
            ("min-height:100%;box-sizing:border-box;padding:8px;border:2px solid", true),
            ("max-height:120%", true), ("min-height:120%", false), ("max-height:50%", false),
            ("min-height:100%;height:50%", false), ("min-height:100%;aspect-ratio:2", false),
            ("min-height:100%;flex-wrap:wrap", false), ("min-height:100%;position:relative", false),
            ("min-height:100%;container-type:size", false),
            ("min-height:100%;writing-mode:vertical-rl", false),
        ] {
            let doc = crate::parse_html(&format!(
                "<style>#item{{display:flex;flex-direction:column;{extra}}}\
                 #leaf{{height:50%;min-height:25%;max-height:75%;flex:none}}</style>\
                 <div id=item><div id=leaf><span>nested text</span><input value=text></div></div>"));
            let mut actual = crate::dom::query_selector(&doc.root, "#item").unwrap().clone();
            let mut reference = actual.clone();
            let engine = LayoutEngine::new();
            let reference_engine = LayoutEngine::new();
            let _scope = engine.flex_content_height_memo.begin(&engine, &actual);
            let _reference_scope = reference_engine.flex_content_height_memo.begin(&reference_engine, &reference);
            let constraints = item_constraints(Some(760.0), 320.0, 11.0, 19.0, 16.0, 16.0, None, Some(760.0));
            FLEX_FORCED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.set(false));
            assert_eq!(forced_height_basis_is_inert(&actual, &constraints, &engine), expected, "{extra}");
            layout_flex_item(&mut actual, &constraints, &engine, "flex-item-final");
            FLEX_FORCED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.set(true));
            layout_flex_item(&mut reference, &constraints, &reference_engine, "flex-item-final");
            assert_height_context_geometry_parity(&actual, &reference);
        }
        let doc = crate::parse_html(
            "<div id=item style='display:flex;flex-direction:column;min-height:100%'>\
             <custom-probe></custom-probe></div>");
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        let mut engine = LayoutEngine::new();
        engine.component_registry.register("custom-probe", Arc::new(|_, _| (80.0, 24.0)),
            Arc::new(|_, _, _, _, _, _, _| {}));
        let _scope = engine.flex_content_height_memo.begin(&engine, item);
        FLEX_FORCED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.set(false));
        let constraints = item_constraints(Some(760.0), 320.0, 0.0, 0.0, 16.0, 16.0, None, Some(760.0));
        assert!(!forced_height_basis_is_inert(item, &constraints, &engine));
    }

    #[test]
    fn forced_height_basis_reuse_preserves_dirty_font_viewport_and_resize_geometry() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_FORCED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.set(false));
                FLEX_FORCED_HEIGHT_BASIS_REUSES.with(|count| count.set(0));
            }
        }
        let _reset = Reset;
        let mut actual = crate::parse_html(
            "<style>body{margin:0}#host{display:flex;flex-direction:column;height:50vh;width:100%}\
             .wrapper{display:flex;flex-direction:column;flex:1;min-height:100%;width:100%;\
             box-sizing:border-box;padding:2%;border:1px solid}\
             #leaf{height:50%;min-height:25%;font-size:125%;flex:none}</style><div id=host>\
             <div class=wrapper><div class=wrapper><div class=wrapper>\
             <div id=leaf>one two three</div><input value=text></div></div></div></div>");
        let mut reference = actual.clone();
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        for (width, height, font) in [(400.0, 600.0, 16.0), (180.0, 320.0, 20.0),
            (400.0, 600.0, 16.0)] {
            for doc in [&mut actual, &mut reference] {
                let id = crate::dom::query_selector(&doc.root, "#leaf").unwrap().node_id;
                let leaf = doc.find_webcore_mut(id).unwrap();
                leaf.children[0].text.push_str(" updated");
                Arc::make_mut(&mut leaf.style).font.font_size = CssLength::Px(font);
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
            }
            engine.viewport_h = height;
            reference_engine.viewport_h = height;
            FLEX_FORCED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.set(false));
            engine.layout(&mut actual, width);
            FLEX_FORCED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.set(true));
            reference_engine.layout(&mut reference, width);
            assert_height_context_geometry_parity(&actual.root, &reference.root);
        }
    }

    fn inert_column_minimum_pair(html: &str, width: f32, registry: ComponentRegistry)
        -> (Document, (usize, usize), (usize, usize), usize, usize) {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_INERT_COLUMN_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.set(false));
                FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.set((0, 0)));
            }
        }
        let _reset = Reset;
        let mut actual = crate::parse_html(html);
        let mut reference = actual.clone();
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        engine.component_registry = registry.clone();
        reference_engine.component_registry = registry;
        FLEX_INERT_COLUMN_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.set(false));
        FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.set((0, 0)));
        engine.layout(&mut actual, width);
        let actual_queries = FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.get());
        FLEX_INERT_COLUMN_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.set(true));
        FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.set((0, 0)));
        reference_engine.layout(&mut reference, width);
        let reference_queries = FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.get());
        assert_height_context_geometry_parity(&actual.root, &reference.root);
        (actual, actual_queries, reference_queries, engine.layout_call_count(), reference_engine.layout_call_count())
    }

    #[test]
    fn inert_column_minimum_removes_fifty_cold_subtree_height_measurements() {
        let items = (0..50).map(|i| format!(
            "<article><div class=percent><span>Message {i}</span></div>\
             <div class=nested><p>one two three four</p><input value=text></div>\
             <footer><div><span>Member {i}</span></div><div><span>7 replies</span></div>\
             </footer></article>"
        )).collect::<String>();
        let (actual, actual_queries, reference_queries, actual_calls, reference_calls) =
            inert_column_minimum_pair(&format!(
                "<style>body{{margin:0}}#host{{display:flex;flex-direction:column}}\
                 article{{flex:none;height:120px;padding:8px;border:1px solid}}\
                 .percent{{height:50%}}p{{margin:0}}footer{{display:flex;align-items:center}}\
                 footer>div{{flex:1;min-width:0}}</style><main id=host>{items}</main>"),
                400.0, ComponentRegistry::default());
        assert_eq!(actual_queries, (0, 0));
        assert_eq!(reference_queries, (0, 50));
        assert!(reference_calls >= actual_calls + 50,
            "remove real subtree calls: {actual_calls} vs {reference_calls}");
        assert!(rect(&actual, "#host").h > 6000.0);
    }

    #[test]
    fn inert_column_minimum_preserves_wrapping_growth_caps_and_percentage_geometry() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_INERT_COLUMN_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.set(false));
                FLEX_CONTENT_HEIGHT_REQUESTS.with(|count| count.set((0, 0)));
            }
        }
        let _reset = Reset;
        for width in [160.0, 400.0] {
            for host in ["height:auto", "height:90px", "height:160px;flex-wrap:wrap",
                "height:160px;flex-wrap:wrap-reverse"] {
                for item in ["flex:0 0 auto;height:80px", "flex:.5 0 auto;height:50%",
                    "flex:1 0 auto;height:calc(50% - 8px);padding:3%;box-sizing:border-box",
                    "flex:1 0 120px;max-height:80px", "flex:1 0 0;height:80px",
                    "flex:1 1 auto;height:80px", "flex:1 0 content;height:80px",
                    "flex:1 0 auto;height:80px;min-height:120px"] {
                    inert_column_minimum_pair(&format!(
                        "<style>body{{margin:0}}#host{{display:flex;flex-direction:column;\
                         width:100%;align-items:center;{host}}}#item{{{item}}}\
                         #leaf{{height:50%;width:75%;font-size:125%}}</style>\
                         <div id=host><div id=item><div id=leaf>one two three four five</div>\
                         <input value=text></div><div style='height:40px;flex:none'>other</div></div>"),
                        width, ComponentRegistry::default());
                }
            }
        }
        let mut actual = crate::parse_html(
            "<style>body{margin:0}#host{display:flex;flex-direction:column;width:100%;\
             height:50vh;align-items:center}#item{height:60px;flex:none;padding:2%;border:1px solid}\
             #leaf{height:50%;width:75%;font-size:125%}</style><div id=host><div id=item>\
             <div id=leaf>one two three</div><input value=text></div></div>");
        let mut reference = actual.clone();
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        for (width, height, font) in [(400.0, 600.0, 16.0), (180.0, 320.0, 20.0),
            (400.0, 600.0, 16.0)] {
            for doc in [&mut actual, &mut reference] {
                let id = crate::dom::query_selector(&doc.root, "#leaf").unwrap().node_id;
                let leaf = doc.find_webcore_mut(id).unwrap();
                leaf.children[0].text.push_str(" updated");
                Arc::make_mut(&mut leaf.style).font.font_size = CssLength::Px(font);
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
            }
            engine.viewport_h = height;
            reference_engine.viewport_h = height;
            FLEX_INERT_COLUMN_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.set(false));
            engine.layout(&mut actual, width);
            FLEX_INERT_COLUMN_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.set(true));
            reference_engine.layout(&mut reference, width);
            assert_height_context_geometry_parity(&actual.root, &reference.root);
        }
    }

    #[test]
    fn inert_column_minimum_retains_measurements_for_callbacks_and_observable_minima() {
        for item in ["flex:0 1 auto;height:80px", "flex:0 0 20px;height:80px",
            "flex:0 0 20px;max-height:80px", "flex:0 0 auto;height:50%"] {
            let (_, actual_queries, reference_queries, _, _) = inert_column_minimum_pair(&format!(
                "<style>#host{{display:flex;flex-direction:column}}#item{{{item}}}</style>\
                 <div id=host><div id=item><div style='height:60px'>content</div></div></div>"),
                400.0, ComponentRegistry::default());
            assert_eq!(actual_queries, reference_queries, "{item}");
            assert!(actual_queries.1 > 0);
        }
        let mut registry = ComponentRegistry::default();
        registry.register("custom-probe", Arc::new(|_, _| (80.0, 24.0)),
            Arc::new(|_, _, _, _, _, _, _| {}));
        let (_, actual_queries, reference_queries, _, _) = inert_column_minimum_pair(
            "<style>#host{display:flex;flex-direction:column}#item{height:80px;flex:none}</style>\
             <div id=host><div id=item><custom-probe></custom-probe></div></div>", 400.0, registry);
        assert_eq!(actual_queries, reference_queries);
        assert!(actual_queries.1 > 0);
    }

    fn inert_row_minimum_pair(html: &str, width: f32) -> (Document, usize, usize) {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_INERT_ROW_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.set(false));
                CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.set(0));
            }
        }
        let _reset = Reset;
        let mut actual = crate::parse_html(html);
        let mut reference = actual.clone();
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        FLEX_INERT_ROW_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.set(false));
        CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.set(0));
        engine.layout(&mut actual, width);
        let actual_queries = CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.get());
        FLEX_INERT_ROW_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.set(true));
        CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.set(0));
        reference_engine.layout(&mut reference, width);
        let reference_queries = CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.get());
        assert_height_context_geometry_parity(&actual.root, &reference.root);
        (actual, actual_queries, reference_queries)
    }

    #[test]
    fn inert_row_minimum_elides_cold_nonshrinking_percentage_subtree_query() {
        let (actual, queries, reference_queries) = inert_row_minimum_pair(
            "<style>body{margin:0}#row{display:flex;flex-wrap:wrap}#item{flex-shrink:0;\
             width:100%;max-width:100%;box-sizing:border-box;padding:0 4%}\
             .card{float:left;width:300px;margin-right:24px}.stack{height:100%;padding:12px}\
             p{font-size:125%}</style><div id=row><div id=item><div class=cards>\
             <div class=card><div class=stack><p><a>The future is our starting point</a></p>\
             <h6><a>Visit Aerospace</a></h6></div></div><div class=card><div class=stack>\
             <p><a>The energy to change the world</a></p><h6><a>Visit Energy</a></h6></div>\
             </div></div></div></div>", 400.0);
        assert_eq!((queries, reference_queries), (0, 1),
            "remove the entire content-only minimum request, not just its cache proofs");
        assert_eq!(rect(&actual, "#item").w, 368.0);
    }

    #[test]
    fn inert_row_minimum_preserves_wrapping_growth_caps_and_intrinsic_bases() {
        for width in [160.0, 400.0, 800.0] {
            for wrap in ["nowrap", "wrap", "wrap-reverse"] {
                for item in ["flex:0 0 auto;width:50%", "flex:.5 0 auto;width:50%",
                    "flex:1 0 auto;width:calc(50% - 8px);padding:3%;box-sizing:border-box",
                    "flex:1 0 120px;max-width:80px", "flex:1 0 0;width:50%",
                    "flex:1 1 auto;width:50%", "flex:1 0 min-content;width:50%",
                    "flex:1 0 max-content;width:50%", "flex:1 0 auto;width:50%;min-width:180px",
                    "flex:1 0 auto;width:50%;max-width:30%;aspect-ratio:2;height:40px"] {
                    inert_row_minimum_pair(&format!(
                        "<style>body{{margin:0}}#row{{display:flex;flex-wrap:{wrap};gap:3%;\
                         font:18px/24px monospace}}#item{{{item}}}#other{{flex:1;min-width:0}}\
                         #percent{{width:75%;height:50%;font-size:125%}}</style><div id=row>\
                         <div id=item><div id=percent>Longer words changing the content minimum</div>\
                         <input value=text></div><div id=other>remaining words</div></div>"), width);
                }
            }
        }
    }

    #[test]
    fn inert_row_minimum_retains_queries_when_shrinking_or_basis_is_below_cap() {
        for item in ["flex:0 1 auto;width:80px", "flex:0 0 20px;width:80px",
            "flex:0 0 auto;width:auto", "flex:0 0 20px;max-width:80px"] {
            let (_, queries, reference_queries) = inert_row_minimum_pair(&format!(
                "<style>#row{{display:flex}}#item{{{item}}}</style><div id=row>\
                 <div id=item><span>unbreakablecontent</span></div></div>"), 400.0);
            assert_eq!(queries, reference_queries, "{item}: the automatic minimum is still observable");
            assert!(queries > 0);
        }
    }

    #[test]
    fn row_zero_minimum_caps_skip_queries_and_single_query_prewalks() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_ZERO_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.set(false));
                CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.set(0));
                FLEX_ROW_SIZING_PREWALKS.with(|count| count.set(0));
            }
        }
        let _reset = Reset;
        for cap in ["width:0", "max-width:0", "width:0%", "max-width:calc(0% + 0px)",
            "width:8px;box-sizing:border-box;padding:8px", "max-width:8px;box-sizing:border-box;padding:8px"] {
            let doc = crate::parse_html(&format!(
                "<style>#item{{flex-shrink:1;{cap}}}.nested{{display:grid;\
                 grid-template-columns:auto auto}}</style><div id=item><div class=nested>\
                 <span>one longer word</span><div class=nested><span>two</span>\
                 <span>three words</span></div></div></div>"));
            let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
            let engine = LayoutEngine::new();
            let _scope = engine.flex_content_height_memo.begin(&engine, item);
            let irb = engine.res_box(&item.style, 16.0, 320.0, 16.0);
            let mut results = Vec::new();
            for disabled in [false, true] {
                FLEX_ZERO_MINIMUM_ELISION_DISABLED.with(|flag| flag.set(disabled));
                CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.set(0));
                FLEX_ROW_SIZING_PREWALKS.with(|count| count.set(0));
                let sizes = measure_row_item_main_sizes(&engine, item, &irb, RowItemSizing {
                    content_w: 320.0, font_px: 16.0, root_font_px: 16.0, child_font: 16.0,
                    intrinsic_basis: None, basis_is_content: true, transferred_main: Some(80.0),
                    height_constrained_image_width: None, image_min_suggestion: None, stretched_height: None,
                    no_auto_minimum: false,
                });
                results.push((sizes, CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.get()),
                    FLEX_ROW_SIZING_PREWALKS.with(|count| count.get())));
            }
            assert_eq!(results[0].0, results[1].0, "{cap}: retain the basis and exact zero minimum");
            assert_eq!((results[0].1, results[1].1), (0, 1), "{cap}: remove the content query");
            assert_eq!((results[0].2, results[1].2), (0, 1), "{cap}: no proof prewalk for one remaining query");
        }
    }

    #[test]
    fn row_zero_minimum_caps_preserve_resize_font_and_percentage_geometry() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_ZERO_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.set(false));
            }
        }
        let _reset = Reset;
        for cap in ["width:0", "max-width:0", "width:50%;box-sizing:border-box;padding:48px",
            "max-width:50%;box-sizing:border-box;padding:48px"] {
            let mut actual = crate::parse_html(&format!(
                "<style>body{{margin:0}}#host{{display:flex;width:100%;flex-wrap:wrap;gap:3%}}\
                 #item{{flex:1 1 content;{cap}}}#leaf{{width:75%;height:50%;font-size:125%}}\
                 #other{{flex:1;min-width:0}}</style><div id=host><div id=item>\
                 <div id=leaf>one two three</div><input value=text></div>\
                 <div id=other>remaining words</div></div>"));
            let mut reference = actual.clone();
            let mut engine = LayoutEngine::new();
            let mut reference_engine = LayoutEngine::new();
            for (width, font) in [(160.0, 16.0), (400.0, 20.0), (160.0, 16.0)] {
                for doc in [&mut actual, &mut reference] {
                    let id = crate::dom::query_selector(&doc.root, "#leaf").unwrap().node_id;
                    let leaf = doc.find_webcore_mut(id).unwrap();
                    leaf.children[0].text.push_str(" updated");
                    Arc::make_mut(&mut leaf.style).font.font_size = CssLength::Px(font);
                    crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                }
                FLEX_ZERO_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.set(false));
                engine.layout(&mut actual, width);
                FLEX_ZERO_MINIMUM_ELISION_DISABLED.with(|disabled| disabled.set(true));
                reference_engine.layout(&mut reference, width);
                assert_height_context_geometry_parity(&actual.root, &reference.root);
            }
        }
    }

    #[test]
    fn column_grid_pair_reuse_removes_second_overflow_grid_contribution_pass() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_COLUMN_GRID_PAIR_REUSE_DISABLED.with(|disabled| disabled.set(false));
                FLEX_COLUMN_GRID_PAIR_REUSES.with(|count| count.set(0));
                super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.set(0));
            }
        }
        let _reset = Reset;
        let doc = crate::parse_html(
            "<style>#item{display:grid;grid-template-columns:600px auto;font-size:125%}\
             .nested{display:grid;grid-template-columns:auto auto}</style><div id=item>\
             <div>fixed</div><div class=nested><span>one longer word</span><div class=nested>\
             <span>two words</span><span>three words</span></div></div></div>");
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        let engine = LayoutEngine::new();
        let _scope = engine.flex_content_height_memo.begin(&engine, item);
        let before = geometry(item);
        let mut results = Vec::new();
        for disabled in [false, true] {
            FLEX_COLUMN_GRID_PAIR_REUSE_DISABLED.with(|flag| flag.set(disabled));
            FLEX_COLUMN_GRID_PAIR_REUSES.with(|count| count.set(0));
            super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.set(0));
            let width = column_fit_content_width(&engine, item, 160.0, 16.0, 16.0);
            results.push((width, FLEX_COLUMN_GRID_PAIR_REUSES.with(|count| count.get()),
                super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.get())));
            assert!(!engine.intrinsic_measurement_memo.is_active(), "no outer memo scope survives the query");
        }
        assert_eq!(results[0].0, results[1].0);
        assert_eq!((results[0].1, results[1].1), (1, 0));
        assert!(results[0].2 < results[1].2,
            "reuse grid contributions, not just proof results: {} vs {}", results[0].2, results[1].2);
        assert_eq!(geometry(item), before, "paired intrinsic queries must not mutate geometry");
    }

    #[test]
    fn column_grid_pair_reuse_preserves_fit_fallback_overrides_and_callbacks() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_COLUMN_GRID_PAIR_REUSE_DISABLED.with(|disabled| disabled.set(false));
                FLEX_COLUMN_GRID_PAIR_REUSES.with(|count| count.set(0));
            }
        }
        let _reset = Reset;
        for (root_style, child_style, available) in [
            ("", "", 1000.0), ("width:80px", "", 100.0), ("width:50%", "", 100.0),
            ("aspect-ratio:2;height:40px", "", 100.0), ("contain:size", "", 100.0),
            ("container-type:inline-size", "", 100.0), ("column-gap:10%", "", 100.0),
            ("grid-auto-flow:dense", "", 100.0), ("", "grid-column:2", 100.0),
            ("", "min-width:50%", 100.0), ("", "display:contents", 100.0),
        ] {
            let doc = crate::parse_html(&format!(
                "<style>#item{{display:grid;grid-template-columns:600px auto;{root_style}}}\
                 #child{{{child_style}}}</style><div id=item><div>fixed</div>\
                 <div id=child><span>longer words</span></div></div>"));
            let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
            let engine = LayoutEngine::new();
            let _scope = engine.flex_content_height_memo.begin(&engine, item);
            FLEX_COLUMN_GRID_PAIR_REUSE_DISABLED.with(|disabled| disabled.set(false));
            FLEX_COLUMN_GRID_PAIR_REUSES.with(|count| count.set(0));
            let actual = column_fit_content_width(&engine, item, available, 16.0, 16.0);
            assert_eq!(FLEX_COLUMN_GRID_PAIR_REUSES.with(|count| count.get()), 0,
                "{root_style}; {child_style}: preserve scalar fallback");
            FLEX_COLUMN_GRID_PAIR_REUSE_DISABLED.with(|disabled| disabled.set(true));
            assert_eq!(actual, column_fit_content_width(&engine, item, available, 16.0, 16.0));
        }
        let doc = crate::parse_html(
            "<div id=item style='display:grid;grid-template-columns:600px auto'>\
             <div>fixed</div><custom-probe></custom-probe></div>");
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        let mut engine = LayoutEngine::new();
        engine.component_registry.register("custom-probe", Arc::new(|_, _| (80.0, 24.0)),
            Arc::new(|_, _, _, _, _, _, _| {}));
        let _scope = engine.flex_content_height_memo.begin(&engine, item);
        FLEX_COLUMN_GRID_PAIR_REUSE_DISABLED.with(|disabled| disabled.set(false));
        FLEX_COLUMN_GRID_PAIR_REUSES.with(|count| count.set(0));
        let actual = column_fit_content_width(&engine, item, 100.0, 16.0, 16.0);
        assert_eq!(FLEX_COLUMN_GRID_PAIR_REUSES.with(|count| count.get()), 0);
        FLEX_COLUMN_GRID_PAIR_REUSE_DISABLED.with(|disabled| disabled.set(true));
        assert_eq!(actual, column_fit_content_width(&engine, item, 100.0, 16.0, 16.0));
    }

    #[test]
    fn column_grid_pair_reuse_preserves_resize_font_and_percentage_geometry() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_COLUMN_GRID_PAIR_REUSE_DISABLED.with(|disabled| disabled.set(false));
                FLEX_COLUMN_GRID_PAIR_REUSES.with(|count| count.set(0));
            }
        }
        let _reset = Reset;
        for alignment in ["center", "flex-start", "flex-end"] {
            let mut actual = crate::parse_html(&format!(
                "<style>body{{margin:0}}#host{{display:flex;flex-direction:column;width:100%;\
                 align-items:{alignment}}}#item{{display:grid;grid-template-columns:600px auto;\
                 font-size:125%;padding:2%;border:1px solid}}#leaf{{height:50%;width:75%;\
                 min-height:25%;font-size:125%}}</style><div id=host><div id=item>\
                 <div>fixed</div><div id=leaf><span>one two three</span><input value=text></div>\
                 </div></div>"));
            let mut reference = actual.clone();
            let mut engine = LayoutEngine::new();
            let mut reference_engine = LayoutEngine::new();
            for (width, font) in [(400.0, 16.0), (180.0, 20.0), (800.0, 16.0)] {
                for doc in [&mut actual, &mut reference] {
                    let id = crate::dom::query_selector(&doc.root, "#leaf").unwrap().node_id;
                    let leaf = doc.find_webcore_mut(id).unwrap();
                    leaf.children[0].children[0].text.push_str(" updated");
                    Arc::make_mut(&mut leaf.style).font.font_size = CssLength::Px(font);
                    crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                }
                FLEX_COLUMN_GRID_PAIR_REUSE_DISABLED.with(|disabled| disabled.set(false));
                engine.layout(&mut actual, width);
                FLEX_COLUMN_GRID_PAIR_REUSE_DISABLED.with(|disabled| disabled.set(true));
                reference_engine.layout(&mut reference, width);
                assert_height_context_geometry_parity(&actual.root, &reference.root);
            }
        }
    }

    fn line_baseline_pair(html: &str, width: f32, registry: ComponentRegistry)
        -> (Document, usize, usize) {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_LINE_BASELINE_REUSE_DISABLED.with(|disabled| disabled.set(false));
                FLEX_LINE_BASELINE_VISITS.with(|count| count.set(0));
            }
        }
        let _reset = Reset;
        let mut actual = crate::parse_html(html);
        let mut reference = actual.clone();
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        engine.component_registry = registry.clone();
        reference_engine.component_registry = registry;
        FLEX_LINE_BASELINE_REUSE_DISABLED.with(|disabled| disabled.set(false));
        FLEX_LINE_BASELINE_VISITS.with(|count| count.set(0));
        engine.layout(&mut actual, width);
        let actual_visits = FLEX_LINE_BASELINE_VISITS.with(|count| count.get());
        FLEX_LINE_BASELINE_REUSE_DISABLED.with(|disabled| disabled.set(true));
        FLEX_LINE_BASELINE_VISITS.with(|count| count.set(0));
        reference_engine.layout(&mut reference, width);
        let reference_visits = FLEX_LINE_BASELINE_VISITS.with(|count| count.get());
        assert_height_context_geometry_parity(&actual.root, &reference.root);
        (actual, actual_visits, reference_visits)
    }

    #[test]
    fn line_baseline_hoist_reduces_hundred_item_scans_with_exact_geometry() {
        let items = "<div><span>text</span></div>".repeat(100);
        for alignment in ["baseline", "last baseline", "center", "stretch"] {
            let (_, actual_visits, reference_visits) = line_baseline_pair(&format!(
                "<style>body{{margin:0}}#host{{display:flex;align-items:{alignment};width:100%}}\
                 #host>div{{flex:0 0 2px;min-width:0}}span{{font-size:18px}}</style>\
                 <div id=host>{items}</div>"), 400.0, ComponentRegistry::default());
            assert_eq!((actual_visits, reference_visits), (100, 10_000), "{alignment}");
        }
    }

    #[test]
    fn line_baseline_hoist_preserves_wrapping_mixed_alignment_and_resize_geometry() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_LINE_BASELINE_REUSE_DISABLED.with(|disabled| disabled.set(false));
                FLEX_LINE_BASELINE_VISITS.with(|count| count.set(0));
            }
        }
        let _reset = Reset;
        let items = (0..12).map(|i| format!(
            "<div class='item item{}'><span id=name{i}>word {i}</span></div>", i % 3
        )).collect::<String>();
        for direction in ["row", "row-reverse", "column"] {
            for wrap in ["nowrap", "wrap", "wrap-reverse"] {
                for alignment in ["baseline", "last baseline", "center", "stretch"] {
                    let mut actual = crate::parse_html(&format!(
                        "<style>body{{margin:0}}#host{{display:flex;width:100%;height:50vh;\
                         flex-direction:{direction};flex-wrap:{wrap};align-items:{alignment};\
                         align-content:space-between;gap:3%}}.item{{flex:0 1 60px;min-width:0;\
                         padding:2px;border:1px solid}}.item0{{align-self:baseline;font-size:24px}}\
                         .item1{{align-self:stretch;max-height:40px}}\
                         .item2{{align-self:last baseline;margin-top:auto;font-size:12px}}</style>\
                         <div id=host>{items}</div>"));
                    let mut reference = actual.clone();
                    let mut engine = LayoutEngine::new();
                    let mut reference_engine = LayoutEngine::new();
                    for (width, height, font) in [(400.0, 600.0, 16.0),
                        (180.0, 320.0, 20.0), (400.0, 600.0, 16.0)] {
                        for doc in [&mut actual, &mut reference] {
                            let id = crate::dom::query_selector(&doc.root, "#name0").unwrap().node_id;
                            let name = doc.find_webcore_mut(id).unwrap();
                            name.children[0].text.push_str(" updated");
                            Arc::make_mut(&mut name.style).font.font_size = CssLength::Px(font);
                            crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                        }
                        engine.viewport_h = height;
                        reference_engine.viewport_h = height;
                        FLEX_LINE_BASELINE_REUSE_DISABLED.with(|disabled| disabled.set(false));
                        engine.layout(&mut actual, width);
                        FLEX_LINE_BASELINE_REUSE_DISABLED.with(|disabled| disabled.set(true));
                        reference_engine.layout(&mut reference, width);
                        assert_height_context_geometry_parity(&actual.root, &reference.root);
                    }
                }
            }
        }
    }

    #[test]
    fn line_baseline_hoist_retains_per_item_scans_for_callback_subtrees() {
        let mut registry = ComponentRegistry::default();
        registry.register("custom-probe", Arc::new(|_, _| (30.0, 20.0)),
            Arc::new(|_, _, _, _, _, _, _| {}));
        let (_, actual_visits, reference_visits) = line_baseline_pair(
            "<style>#host{display:flex;align-items:baseline}#host>*{display:block;\
             width:30px;height:20px;flex:none}</style><div id=host><div>one</div>\
             <custom-probe></custom-probe><div>two</div></div>", 400.0, registry);
        assert_eq!((actual_visits, reference_visits), (9, 9));
    }

    fn cold_fifty_tile_html() -> String {
        let tiles = (0..50).map(|i| format!(
            "<article><div class=body><p>Message {i} one two three four five six</p></div>\
             <footer><div class=author><a><span>Member {i}</span></a><em>Contributor</em></div>\
             <ul><li><a><span>123 views</span></a></li><li><span>7 replies</span></li></ul>\
             </footer></article>"
        )).collect::<String>();
        format!(
            "<style>body{{margin:0}}#page,article{{display:flex;flex-direction:column}}\
             article{{padding:12px;border:1px solid;margin-bottom:8px}}\
             footer{{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between}}\
             .author{{display:grid;grid-template-columns:auto auto;align-items:center;\
             height:48px;gap:8px}}ul{{display:flex;height:23.5px;gap:8px;\
             list-style:none;padding:0;margin:0}}li{{display:block}}p{{margin:0}}</style>\
             <main id=page>{tiles}</main>")
    }

    #[test]
    fn cold_fifty_column_tiles_reuse_nested_footer_children_after_height_measurement() {
        let (actual, _, actual_calls, reference_calls) = unused_height_basis_pair(&cold_fifty_tile_html());
        assert!(rect(&actual, "#page").h > 1000.0, "include the below-fold tiles");
        assert!(reference_calls >= actual_calls + 100,
            "remove at least two descendant calls per cold tile: {actual_calls} vs {reference_calls}");
    }

    #[test]
    fn cold_fifty_tiles_reuse_footer_rows_without_repeating_intrinsic_queries() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_COLD_ROW_GEOMETRY_REUSE_DISABLED.with(|disabled| disabled.set(false));
                FLEX_COLD_ROW_GEOMETRY_REUSES.with(|count| count.set(0));
                CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.set(0));
            }
        }
        let _reset = Reset;
        let mut actual = crate::parse_html(&cold_fifty_tile_html());
        let mut reference = actual.clone();
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        FLEX_COLD_ROW_GEOMETRY_REUSE_DISABLED.with(|disabled| disabled.set(false));
        FLEX_COLD_ROW_GEOMETRY_REUSES.with(|count| count.set(0));
        CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.set(0));
        engine.layout(&mut actual, 400.0);
        let reuses = FLEX_COLD_ROW_GEOMETRY_REUSES.with(|count| count.get());
        let actual_queries = CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.get());
        FLEX_COLD_ROW_GEOMETRY_REUSE_DISABLED.with(|disabled| disabled.set(true));
        CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.set(0));
        reference_engine.layout(&mut reference, 400.0);
        let reference_queries = CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.get());
        assert_height_context_geometry_parity(&actual.root, &reference.root);
        assert!(reuses >= 50, "reuse at least one freshly measured footer per tile: {reuses}");
        assert!(reference_queries >= actual_queries + 100,
            "remove two footer min-content queries per tile: {actual_queries} vs {reference_queries}");
        assert!(reference_engine.layout_call_count() >= engine.layout_call_count() + 50);
    }

    #[test]
    fn cold_row_geometry_ticket_rejects_height_dependencies_and_nonfresh_queries() {
        let engine = LayoutEngine::new();
        for (row, item, expected) in [
            ("", "height:30px", true),
            ("flex-wrap:wrap-reverse", "height:30px", true),
            ("row-gap:10%", "height:30px", false),
            ("min-height:60px", "height:30px", false),
            ("max-height:20px", "height:30px", false),
            ("aspect-ratio:2", "height:30px", false),
            ("container-type:size", "height:30px", false),
            ("position:relative", "height:30px", false),
            ("", "height:50%", false),
            ("", "min-height:50%", false),
            ("", "position:absolute;height:30px", false),
            ("align-items:stretch", "", false),
        ] {
            let doc = crate::parse_html(&format!(
                "<style>#row{{display:flex;align-items:center;{row}}}\
                 #item{{display:block;{item}}}</style>\
                 <footer id=row><div id=item><span>label</span></div></footer>"));
            let mut row_node = crate::dom::query_selector(&doc.root, "#row").unwrap().clone();
            let _scope = engine.flex_content_height_memo.begin(&engine, &row_node);
            let (height, fresh) = measure_content_height_with_geometry(
                &engine, &mut row_node, 320.0, 11.0, 19.0, 16.0, 16.0);
            assert!(fresh);
            let constraints = item_constraints(None, 320.0, 11.0, 19.0, 16.0, 16.0, None, Some(height));
            assert_eq!(can_reuse_cold_flex_height_geometry(&engine, &row_node, &constraints),
                expected, "{row}; {item}");
            if expected {
                assert!(!measure_content_height_with_geometry(
                    &engine, &mut row_node, 320.0, 11.0, 19.0, 16.0, 16.0).1,
                    "numeric memo hits must not issue geometry tickets");
                let mut changed = constraints;
                changed.available_width = 300.0;
                assert!(!can_reuse_cold_flex_height_geometry(&engine, &row_node, &changed));
                changed = constraints;
                changed.available_height = Some(height);
                assert!(!can_reuse_cold_flex_height_geometry(&engine, &row_node, &changed));
                row_node.layout.layout_dirty = true;
                assert!(!can_reuse_cold_flex_height_geometry(&engine, &row_node, &constraints));
            }
        }
    }

    fn column_geometry_reference<R>(disabled: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                FLEX_COLD_COLUMN_GEOMETRY_REUSE_DISABLED.with(|flag| flag.set(self.0));
            }
        }
        let _restore = Restore(FLEX_COLD_COLUMN_GEOMETRY_REUSE_DISABLED.with(|flag| flag.replace(disabled)));
        run()
    }

    fn multi_column_reference<R>(disabled: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { FLEX_MULTI_COLUMN_REUSE_DISABLED.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(FLEX_MULTI_COLUMN_REUSE_DISABLED.with(|flag| flag.replace(disabled)));
        run()
    }

    fn multi_column_source(direction: &str, root_style: &str, item_style: &str) -> String {
        format!("<style>body{{margin:0;font:16px/20px 'Rune Cache Fixture';background:white}}.chain{{display:flex;flex-direction:column;min-height:0}}#many{{gap:6.125px;direction:{direction};{root_style}}}.fixed{{width:168px;height:56px;min-height:0;flex:0 0 auto;box-sizing:border-box;padding:2px;border:1px solid;margin:1.5px 0;{item_style}}}</style><main class=chain><div class=chain><section class=chain id=many><div class=fixed id=item><span id=text>office ffi אבג words</span></div><div class=fixed><span>second wrapping words</span></div><div class=fixed><span>third longer content</span></div></section></div></main>")
    }

    #[test]
    fn flex_cold_multi_column_elides_calls_with_exact_real_font_pixels_and_geometry() {
        for direction in ["ltr", "rtl"] {
            for scale in [1.0, 2.0] {
                for tiled in [false, true] {
                    let source = multi_column_source(direction, "", "");
                    let run = |disabled| multi_column_reference(disabled, || {
                        let mut fonts = super::super::inline_layout::cache_test_font_system(false);
                        fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
                        fonts.db_mut().set_serif_family("Rune Cache Fixture");
                        let mut renderer = crate::Renderer::from_font_system(fonts);
                        renderer.use_tiles = tiled;
                        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 360.0, 400.0);
                        frame.engine.font_system = Some(&mut renderer.font_system);
                        frame.engine.scale = scale;
                        FLEX_MULTI_COLUMN_REUSES.with(|count| count.set(0));
                        frame.engine.reset_layout_call_count();
                        frame.update_frame();
                        let calls = frame.engine.layout_call_count();
                        let reuses = FLEX_MULTI_COLUMN_REUSES.with(|count| count.get());
                        let mut shaped = 0;
                        Document::walk_all(&frame.doc.root, &mut |node| {
                            for line in &node.layout.line_cache {
                                assert_eq!(line.char_x.len(), line.text_length + 1);
                                shaped += usize::from(line.text_length > 0 && !line.visual_segments.is_empty());
                            }
                        });
                        assert!(shaped > 0);
                        let mut pixmap = tiny_skia::Pixmap::new((360.0 * scale) as u32, (400.0 * scale) as u32).unwrap();
                        renderer.render(&mut frame.doc, &mut pixmap, scale);
                        (frame.doc, pixmap.data().to_vec(), calls, reuses)
                    });
                    let actual = run(false);
                    let expected = run(true);
                    cold_ticket_geometry_parity(&actual.0, &expected.0);
                    assert_eq!(actual.1, expected.1, "{direction}/DPR={scale}/tiled={tiled}");
                    assert!(actual.3 > 0, "a multi-child cold ticket must be exercised");
                    assert_eq!(expected.3, 0);
                    assert!(actual.2 < expected.2, "{direction}/DPR={scale}: {} vs {}", actual.2, expected.2);
                }
            }
        }
    }

    #[test]
    fn flex_cold_multi_column_resize_text_font_and_dependency_mutations_match_canonical() {
        for direction in ["ltr", "rtl"] {
            for scale in [1.0, 2.0] {
                let source = multi_column_source(direction, "", "");
                let run = |disabled| multi_column_reference(disabled, || {
                    let mut fonts = super::super::inline_layout::cache_test_font_system(false);
                    fonts.db_mut().set_sans_serif_family("Rune Cache Fixture");
                    fonts.db_mut().set_serif_family("Rune Cache Fixture");
                    let mut renderer = crate::Renderer::from_font_system(fonts);
                    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 360.0, 400.0);
                    frame.engine.font_system = Some(&mut renderer.font_system);
                    frame.engine.scale = scale;
                    let mut snapshots = Vec::new();
                    for (pass, width) in [360.0, 180.0, 480.0, 240.0, 360.0].into_iter().enumerate() {
                        if pass > 0 {
                            let item = frame.doc.get_element_by_id("item").unwrap();
                            frame.doc.set_attribute(item, "style", match pass {
                                1 => "height:72px;width:120px;font-size:19px;padding:3px",
                                2 => "height:50%;width:140px;flex-grow:1",
                                3 => "height:66px;width:150px;min-height:80px;flex-shrink:1",
                                _ => "height:64px;width:152px;font-size:21px",
                            });
                            let text = frame.doc.get_element_by_id("text").unwrap();
                            frame.set_text_content(text, "changed office אבג text");
                            if pass == 4 {
                                let changed = super::super::inline_layout::cache_test_font_system(true);
                                let mut face = changed.db().faces().next().unwrap().clone();
                                face.id = fontdb::ID::dummy();
                                face.families = vec![("Rune Changed Fixture".into(), fontdb::Language::English_UnitedStates)];
                                renderer.font_system.db_mut().push_face_info(face);
                                let root = frame.doc.get_element_by_id("many").unwrap();
                                frame.doc.set_style_property(root, "font-family", "'Rune Changed Fixture'");
                                frame.doc.mark_font_usage_changed();
                            }
                            frame.resize(width, 400.0);
                            frame.mark_layout_dirty();
                        }
                        frame.update_frame();
                        let mut pixmap = tiny_skia::Pixmap::new((width * scale) as u32, (400.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list();
                        renderer.render(&mut frame.doc, &mut pixmap, scale);
                        snapshots.push((frame.doc.clone(), pixmap.data().to_vec()));
                    }
                    snapshots
                });
                let actual = run(false);
                let expected = run(true);
                for (pass, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                    cold_ticket_geometry_parity(&actual.0, &expected.0);
                    assert_eq!(actual.1, expected.1, "{direction}/DPR={scale}/pass={pass}");
                }
            }
        }
    }

    #[test]
    fn flex_cold_multi_column_rejections_preserve_exact_constraint_fences() {
        for (root_style, item_style, reason) in [
            ("", "flex-shrink:1", ColdFlexRejection::ItemAllocation),
            ("", "flex-grow:1", ColdFlexRejection::ItemDependency),
            ("", "width:auto", ColdFlexRejection::ItemAllocation),
            ("", "height:50%", ColdFlexRejection::ItemDependency),
            ("", "min-height:50%", ColdFlexRejection::ItemDependency),
            ("", "flex-basis:50%", ColdFlexRejection::ItemDependency),
            ("", "min-height:8px", ColdFlexRejection::ItemAllocation),
            ("", "margin-top:auto", ColdFlexRejection::ItemDependency),
            ("", "aspect-ratio:2", ColdFlexRejection::ItemAllocation),
            ("flex-wrap:wrap", "", ColdFlexRejection::Formatter),
            ("flex-direction:column-reverse", "", ColdFlexRejection::Formatter),
            ("justify-content:center", "", ColdFlexRejection::Formatter),
            ("min-height:300px", "", ColdFlexRejection::RootSizing),
            ("max-height:100px", "", ColdFlexRejection::RootSizing),
        ] {
            let doc = crate::parse_html(&multi_column_source("ltr", root_style, item_style));
            let mut node = crate::dom::query_selector(&doc.root, "#many").unwrap().clone();
            let mut fonts = super::super::inline_layout::cache_test_font_system(false);
            let mut engine = LayoutEngine::new();
            engine.font_system = Some(&mut fonts);
            let _scope = engine.flex_content_height_memo.begin(&engine, &node);
            let (height, fresh) = measure_content_height_with_geometry(&engine, &mut node,
                360.0, 11.0, 19.0, 16.0, 16.0);
            assert!(fresh);
            let constraints = item_constraints(None, 360.0, 11.0, 19.0, 16.0, 16.0, None, Some(height));
            assert_eq!(cold_flex_height_geometry_rejection(&engine, &node, &constraints),
                Some(reason), "root={root_style}/item={item_style}");
        }
        let doc = crate::parse_html(&multi_column_source("ltr", "", ""));
        let mut node = crate::dom::query_selector(&doc.root, "#many").unwrap().clone();
        let mut fonts = super::super::inline_layout::cache_test_font_system(false);
        let mut engine = LayoutEngine::new();
        engine.font_system = Some(&mut fonts);
        let _scope = engine.flex_content_height_memo.begin(&engine, &node);
        let (height, fresh) = measure_content_height_with_geometry(&engine, &mut node, 360.0, 11.0, 19.0, 16.0, 16.0);
        assert!(fresh);
        let constraints = item_constraints(None, 360.0, 11.0, 19.0, 16.0, 16.0, None, Some(height));
        assert_eq!(cold_flex_height_geometry_rejection(&engine, &node, &constraints), None);
        for mutation in 0..7 {
            let mut changed = constraints;
            let mut candidate = node.clone();
            match mutation {
                0 => changed.available_width += 1.0,
                1 => changed.x += 1.0,
                2 => changed.forced_height = Some(height + 1.0),
                3 => candidate.layout.layout_dirty = true,
                4 => candidate.children[0].layout.last_containing_width += 1.0,
                5 => candidate.children[0].layout.last_forced_height = Some(1.0),
                _ => candidate.children[0].layout.last_independent_formatting_context = false,
            }
            let reason = if mutation <= 2 { ColdFlexRejection::Constraints }
                else if mutation == 3 { ColdFlexRejection::Dirty }
                else { ColdFlexRejection::ItemConstraints };
            assert_eq!(cold_flex_height_geometry_rejection(&engine, &candidate, &changed), Some(reason), "mutation={mutation}");
        }
        assert!(!measure_content_height_with_geometry(&engine, &mut node,
            360.0, 11.0, 19.0, 16.0, 16.0).1, "numeric hits must not manufacture cold tickets");
    }

    #[test]
    fn flex_cold_multi_column_callback_and_subgrid_keep_canonical_sequence() {
        for callback in [false, true] {
            let source = multi_column_source("ltr", "", "");
            let source = if callback {
                source.replace("<span id=text>office ffi אבג words</span>",
                    "<widget id=text style='display:block'></widget>")
            } else { source };
            let run = |disabled| multi_column_reference(disabled, || {
                let mut doc = crate::parse_html(&source);
                let item = doc.get_element_by_id("item").unwrap();
                let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
                let mut engine = LayoutEngine::new();
                if callback {
                    let capture = calls.clone();
                    engine.component_registry.register("widget", Arc::new(move |_, width| {
                        capture.lock().unwrap().push(width.to_bits()); (30.0, 20.0)
                    }), Arc::new(|_, _, _, _, _, _, _| {}));
                } else {
                    doc.set_attribute(item, "style", "grid-template-columns:subgrid");
                }
                let mut fonts = super::super::inline_layout::cache_test_font_system(false);
                engine.font_system = Some(&mut fonts);
                clear_layout_subtree(&mut doc.root);
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                FLEX_MULTI_COLUMN_REUSES.with(|count| count.set(0));
                FLEX_COLD_REJECTION_COUNTS.with(|counts| counts.set([0; 16]));
                engine.layout(&mut doc, 360.0);
                assert_eq!(FLEX_MULTI_COLUMN_REUSES.with(|count| count.get()), 0);
                assert!(FLEX_COLD_REJECTION_COUNTS.with(|counts|
                    counts.get()[ColdFlexRejection::ParentExcluded as usize]) > 0);
                let sequence = calls.lock().unwrap().clone();
                (doc, sequence, engine.layout_call_count())
            });
            let actual = run(false);
            let expected = run(true);
            cold_ticket_geometry_parity(&actual.0, &expected.0);
            assert_eq!(actual.1, expected.1, "callback={callback}");
            assert_eq!(actual.2, expected.2);
            if callback { assert!(!actual.1.is_empty()); }
        }
    }

    fn cold_column_chain_html(depth: usize) -> String {
        format!("<style>body{{margin:0}}.chain{{display:flex;flex-direction:column;min-height:0}}\
            #leaf{{height:42px}}#leaf span{{font:16px/20px monospace}}</style>\
            <main id=host class=chain>{}<article id=leaf><span>Chain leaf</span></article>{}</main>",
            "<div class=chain>".repeat(depth), "</div>".repeat(depth))
    }

    fn cold_ticket_order_reference<R>(legacy: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { FLEX_COLD_TICKET_BEFORE_HEIGHT_NORMALIZATION.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(FLEX_COLD_TICKET_BEFORE_HEIGHT_NORMALIZATION.with(|flag| flag.replace(legacy)));
        run()
    }

    fn cold_ticket_geometry_parity(actual: &Document, expected: &Document) {
        assert_height_context_geometry_parity(&actual.root, &expected.root);
        let details = |doc: &Document| {
            let mut result = Vec::new();
            Document::walk_all(&doc.root, &mut |node| {
                result.push((node.layout.baseline, node.layout.box_fragments.clone(),
                    node.layout.line_cache.iter().map(|line| line.visual_segments.iter()
                        .map(|segment| (segment.logical_start, segment.length, segment.level,
                            segment.x, segment.width)).collect::<Vec<_>>()).collect::<Vec<_>>()));
            });
            result
        };
        assert_eq!(details(actual), details(expected));
    }

    fn minimum_ticket_reference<R>(disabled: bool, run: impl FnOnce() -> R) -> R {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { FLEX_MINIMUM_MEASUREMENT_TICKET_DISABLED.with(|flag| flag.set(self.0)); }
        }
        let _restore = Restore(FLEX_MINIMUM_MEASUREMENT_TICKET_DISABLED.with(|flag| flag.replace(disabled)));
        run()
    }

    fn minimum_ticket_source(depth: usize, direction: &str) -> String {
        format!("<style>body{{margin:0;padding:3.125px;background:white;\
            font:16px/20px 'Rune Cache Fixture';direction:{direction}}}\
            .minimum-chain{{display:flex;flex-direction:column;flex:0 1 0px;\
            padding:1.125px;border:.5px solid;color:#234}}\
            #leaf{{height:56px;min-height:0;flex:none;background:#def}}\
            p{{margin:0}}</style><main id=host class=minimum-chain>{}\
            <article id=leaf><p id=text>office ffi neutral words</p></article>{}</main>",
            "<div class=minimum-chain>".repeat(depth), "</div>".repeat(depth))
    }

    #[test]
    fn flex_minimum_measurement_ticket_cold_chain_reduces_calls_with_exact_pixels_and_geometry() {
        const DEPTH: usize = 6;
        for direction in ["ltr", "rtl"] {
            for scale in [1.0, 2.0] {
                for tiled in [false, true] {
                    let source = minimum_ticket_source(DEPTH, direction);
                    let run = |disabled| minimum_ticket_reference(disabled, || {
                        let fonts = super::super::inline_layout::cache_test_font_system(false);
                        let mut renderer = crate::Renderer::from_font_system(fonts);
                        renderer.use_tiles = tiled;
                        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 360.0, 400.0);
                        frame.engine.font_system = Some(&mut renderer.font_system);
                        frame.engine.scale = scale;
                        frame.engine.reset_layout_call_count();
                        FLEX_COLD_COLUMN_GEOMETRY_REUSES.with(|count| count.set(0));
                        frame.update_frame();
                        let calls = frame.engine.layout_call_count();
                        let reuses = FLEX_COLD_COLUMN_GEOMETRY_REUSES.with(|count| count.get());
                        let mut pixmap = tiny_skia::Pixmap::new((360.0 * scale) as u32, (400.0 * scale) as u32).unwrap();
                        renderer.render(&mut frame.doc, &mut pixmap, scale);
                        (frame.doc, pixmap.data().to_vec(), calls, reuses)
                    });
                    let actual = run(false);
                    let expected = run(true);
                    cold_ticket_geometry_parity(&actual.0, &expected.0);
                    assert_eq!(actual.1, expected.1, "{direction}/DPR={scale}/tiled={tiled}");
                    assert!(actual.3 >= DEPTH, "minimum-only tickets must be accepted: {}", actual.3);
                    assert_eq!(expected.3, 0, "zero-base chain must not acquire basis-measurement tickets");
                    assert!(expected.2 >= actual.2 + DEPTH,
                        "remove at least one canonical visit per level: {} vs {}", actual.2, expected.2);
                    let text = crate::dom::query_selector(&actual.0.root, "#text").unwrap();
                    assert!(text.layout.line_cache.iter().any(|line| line.text_length > 0));
                }
            }
        }
    }

    #[test]
    fn flex_minimum_measurement_ticket_resize_text_font_and_allocation_match_canonical() {
        for scale in [1.0, 2.0] {
            let source = minimum_ticket_source(4, "rtl");
            let run = |disabled| minimum_ticket_reference(disabled, || {
                let mut renderer = crate::Renderer::from_font_system(
                    super::super::inline_layout::cache_test_font_system(false));
                let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 360.0, 400.0);
                let mut snapshots = Vec::new();
                for (turn, width) in [360.0, 160.0, 280.0, 360.0].into_iter().enumerate() {
                    if turn > 0 {
                        frame.resize(width, 400.0);
                        let id = frame.doc.get_element_by_id("text").unwrap();
                        frame.set_text_content(id, &format!("office ffi additional neutral words {turn}"));
                        frame.doc.set_attribute(id, "style", "font-size:19px");
                        if turn == 2 {
                            let host = frame.doc.get_element_by_id("host").unwrap();
                            frame.doc.set_style_property(host, "font-size", "21px");
                            renderer.font_system = super::super::inline_layout::cache_test_font_system(true);
                        }
                        if turn == 3 {
                            let host = frame.doc.get_element_by_id("host").unwrap();
                            let item = frame.doc.find_webcore(host).unwrap().children[0].node_id;
                            frame.doc.set_style_property(host, "height", "180px");
                            frame.doc.set_style_property(item, "flex-grow", "1");
                        }
                        crate::css::cascade::mark_layout_subtree_dirty(&mut frame.doc.root);
                        frame.mark_layout_dirty();
                    }
                    frame.engine.font_system = Some(&mut renderer.font_system);
                    frame.engine.scale = scale;
                    frame.update_frame();
                    if turn > 0 {
                        let text = crate::dom::query_selector(&frame.doc.root, "#text").unwrap();
                        assert_eq!(text.style.font_size_px(16.0, 16.0), 19.0);
                    }
                    let mut pixmap = tiny_skia::Pixmap::new((width * scale) as u32, (400.0 * scale) as u32).unwrap();
                    renderer.render(&mut frame.doc, &mut pixmap, scale);
                    snapshots.push((frame.doc.clone(), pixmap.data().to_vec()));
                }
                snapshots
            });
            let actual = run(false);
            let expected = run(true);
            for (actual, expected) in actual.iter().zip(&expected) {
                cold_ticket_geometry_parity(&actual.0, &expected.0);
                assert_eq!(actual.1, expected.1, "DPR={scale}");
            }
        }
    }

    #[test]
    fn flex_minimum_measurement_ticket_numeric_override_and_dependency_fallbacks() {
        for height in ["auto", "150px"] {
            let mut item = measurement_item(height);
            let engine = LayoutEngine::new();
            let _scope = engine.flex_content_height_memo.begin(&engine, &item);
            let (measured, fresh) = measure_content_height_with_geometry(&engine, &mut item,
                320.0, 11.0, 19.0, 16.0, 16.0);
            assert_eq!(fresh, height == "auto", "temporary height override must not issue a ticket");
            if fresh {
                let constraints = item_constraints(None, 320.0, 11.0, 19.0, 16.0, 16.0, None, Some(measured));
                assert!(can_reuse_cold_flex_height_geometry(&engine, &item, &constraints));
                for change in 0..4 {
                    let mut changed = constraints;
                    match change {
                        0 => changed.forced_height = Some(measured + 1.0),
                        1 => changed.available_width += 1.0,
                        2 => changed.available_height = Some(measured),
                        _ => changed.x += 1.0,
                    }
                    assert!(!can_reuse_cold_flex_height_geometry(&engine, &item, &changed));
                }
            }
            assert!(!measure_content_height_with_geometry(&engine, &mut item,
                320.0, 11.0, 19.0, 16.0, 16.0).1, "numeric memo hit must never manufacture a ticket");
        }
        for dependency in ["row-gap:10%", "position:relative", "min-height:60px", "flex-direction:column-reverse"] {
            let mut item = measurement_item("auto");
            let (property, value) = dependency.split_once(':').unwrap();
            crate::css::apply_property(Arc::make_mut(&mut item.style), property, value);
            let engine = LayoutEngine::new();
            let _scope = engine.flex_content_height_memo.begin(&engine, &item);
            let (height, fresh) = measure_content_height_with_geometry(&engine, &mut item,
                320.0, 11.0, 19.0, 16.0, 16.0);
            assert!(fresh);
            let constraints = item_constraints(None, 320.0, 11.0, 19.0, 16.0, 16.0, None, Some(height));
            assert!(!can_reuse_cold_flex_height_geometry(&engine, &item, &constraints), "{dependency}");
        }
        for dependency in ["height:50%", "flex-grow:1", "margin-top:auto"] {
            let mut item = measurement_item("auto");
            let (property, value) = dependency.split_once(':').unwrap();
            crate::css::apply_property(Arc::make_mut(&mut item.children[0].style), property, value);
            let engine = LayoutEngine::new();
            let _scope = engine.flex_content_height_memo.begin(&engine, &item);
            let (height, fresh) = measure_content_height_with_geometry(&engine, &mut item,
                320.0, 11.0, 19.0, 16.0, 16.0);
            assert!(fresh);
            let constraints = item_constraints(None, 320.0, 11.0, 19.0, 16.0, 16.0, None, Some(height));
            assert!(!can_reuse_cold_flex_height_geometry(&engine, &item, &constraints), "item {dependency}");
        }
    }

    #[test]
    fn flex_minimum_measurement_ticket_callback_and_subgrid_preserve_canonical_sequence() {
        for callback in [false, true] {
            let source = minimum_ticket_source(3, "ltr");
            let source = if callback {
                source.replace("<p id=text>office ffi neutral words</p>",
                    "<widget id=text style='display:block'></widget>")
            } else { source };
            let run = |disabled| minimum_ticket_reference(disabled, || {
                let mut doc = crate::parse_html(&source);
                let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
                let mut engine = LayoutEngine::new();
                if callback {
                    let capture = calls.clone();
                    engine.component_registry.register("widget", Arc::new(move |_, width| {
                        capture.lock().unwrap().push(width.to_bits()); (30.0, 20.0)
                    }), Arc::new(|_, _, _, _, _, _, _| {}));
                } else {
                    let id = doc.get_element_by_id("leaf").unwrap();
                    doc.set_attribute(id, "style", "grid-template-columns:subgrid");
                }
                let mut fonts = super::super::inline_layout::cache_test_font_system(false);
                engine.font_system = Some(&mut fonts);
                clear_layout_subtree(&mut doc.root);
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
                FLEX_COLD_COLUMN_GEOMETRY_REUSES.with(|count| count.set(0));
                engine.layout(&mut doc, 360.0);
                assert_eq!(FLEX_COLD_COLUMN_GEOMETRY_REUSES.with(|count| count.get()), 0);
                let sequence = calls.lock().unwrap().clone();
                (doc, sequence, engine.layout_call_count())
            });
            let actual = run(false);
            let expected = run(true);
            cold_ticket_geometry_parity(&actual.0, &expected.0);
            assert_eq!(actual.1, expected.1, "callback={callback}");
            assert_eq!(actual.2, expected.2, "excluded subtrees must retain every canonical layout visit");
            if callback { assert!(!actual.1.is_empty()); }
        }
    }

    #[test]
    fn flex_cold_ticket_normalization_removes_definite_parent_chain_replay() {
        let source = format!("{}<style>#host{{height:480px}}#leaf span{{font-family:'Rune Cache Fixture'}}</style>",
            cold_column_chain_html(8));
        for scale in [1.0, 2.0] {
            let run = |legacy| cold_ticket_order_reference(legacy, || {
                let mut doc = crate::parse_html(&source);
                let mut fonts = super::super::inline_layout::cache_test_font_system(false);
                let mut engine = LayoutEngine::new();
                engine.font_system = Some(&mut fonts);
                engine.scale = scale;
                engine.viewport_h = 600.0;
                FLEX_COLD_COLUMN_GEOMETRY_REUSES.with(|count| count.set(0));
                engine.layout(&mut doc, 320.0);
                (doc, engine.layout_call_count(), FLEX_COLD_COLUMN_GEOMETRY_REUSES.with(|count| count.get()))
            });
            let actual = run(false);
            let expected = run(true);
            cold_ticket_geometry_parity(&actual.0, &expected.0);
            assert_eq!(rect(&actual.0, "#host").h, 480.0);
            assert!(actual.2 > 0);
            assert!(actual.1 < expected.1, "scale={scale}: actual={} legacy={}", actual.1, expected.1);
            eprintln!("flex cold-ticket normalization scale={scale} layout_calls={} legacy={} reuses={} legacy_reuses={}",
                actual.1, expected.1, actual.2, expected.2);
        }
    }

    #[test]
    fn flex_cold_ticket_normalization_preserves_resize_text_font_and_baselines() {
        for direction in ["ltr", "rtl"] {
            let source = format!("{}<style>#host{{height:480px;direction:{direction}}}#leaf span{{font-family:'Rune Cache Fixture'}}</style>",
                cold_column_chain_html(4));
            let run = |legacy| cold_ticket_order_reference(legacy, || {
                let mut fonts = super::super::inline_layout::cache_test_font_system(false);
                let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&source), 320.0, 600.0);
                frame.engine.font_system = Some(&mut fonts);
                let mut snapshots = Vec::new();
                for (pass, width) in [320.0, 180.0, 480.0, 240.0].into_iter().enumerate() {
                    if pass > 0 {
                        let leaf = frame.doc.get_element_by_id("leaf").unwrap();
                        frame.doc.set_text_content(leaf, "Changed wrapping words and more text");
                        frame.doc.set_attribute(leaf, "style", match pass {
                            1 => "height:57px;font:19px 'Rune Cache Fixture'",
                            2 => "height:50%;font:13px 'Rune Cache Fixture'",
                            _ => "height:auto;min-height:17px;font:22px 'Rune Cache Fixture'",
                        });
                        frame.resize(width, 600.0);
                        frame.mark_layout_dirty();
                    }
                    frame.update_frame();
                    snapshots.push(frame.doc.clone());
                }
                snapshots
            });
            let actual = run(false);
            let expected = run(true);
            for (actual, expected) in actual.iter().zip(&expected) {
                cold_ticket_geometry_parity(actual, expected);
            }
        }
    }

    #[test]
    fn flex_cold_ticket_normalization_retains_dependency_clamp_and_component_rejections() {
        for (column, item, component) in [
            ("", "height:50%", false),
            ("", "min-height:50%", false),
            ("", "flex-basis:50%", false),
            ("min-height:60px", "", false),
            ("max-height:80px", "", false),
            ("", "", true),
        ] {
            let doc = crate::parse_html(&format!("<style>#column{{display:flex;flex-direction:column;{column}}}\
                .item{{display:block;height:37px;{item}}}</style><div id=column><div class=item><div style='height:17px'></div></div></div>"));
            let mut node = crate::dom::query_selector(&doc.root, "#column").unwrap().clone();
            let mut engine = LayoutEngine::new();
            if component {
                node.children[0].tag = "widget".into();
                engine.component_registry.register("widget", Arc::new(|_, _| (30.0, 20.0)), Arc::new(|_, _, _, _, _, _, _| {}));
            }
            let _scope = engine.flex_content_height_memo.begin(&engine, &node);
            let (height, _) = measure_content_height_with_geometry(&engine, &mut node, 320.0, 11.0, 19.0, 16.0, 16.0);
            let incoming = item_constraints(Some(200.0), 320.0, 11.0, 19.0, 16.0, 16.0, None, Some(height));
            let canonical = canonical_flex_item_constraints(&node, &incoming, &engine);
            assert!(!can_reuse_cold_flex_height_geometry(&engine, &node, &canonical), "column={column} item={item} component={component}");
            let mut changed = canonical;
            changed.forced_height = Some(height + 1.0);
            assert!(!can_reuse_cold_flex_height_geometry(&engine, &node, &changed));
        }
        let doc = crate::parse_html("<style>#column{display:flex;flex-direction:column}.item{display:block;height:37px}</style><div id=column><div class=item><div style='height:17px'></div></div></div>");
        let mut node = crate::dom::query_selector(&doc.root, "#column").unwrap().clone();
        let engine = LayoutEngine::new();
        let _scope = engine.flex_content_height_memo.begin(&engine, &node);
        let (height, _) = measure_content_height_with_geometry(&engine, &mut node, 320.0, 11.0, 19.0, 16.0, 16.0);
        let incoming = item_constraints(Some(200.0), 320.0, 11.0, 19.0, 16.0, 16.0, None, Some(height));
        let mut canonical = canonical_flex_item_constraints(&node, &incoming, &engine);
        assert!(canonical.available_height.is_none());
        assert!(can_reuse_cold_flex_height_geometry(&engine, &node, &canonical));
        canonical.forced_height = Some(height + 1.0);
        assert!(!can_reuse_cold_flex_height_geometry(&engine, &node, &canonical));
    }

    #[test]
    fn cold_single_column_chain_elides_final_subtree_visits_with_exact_geometry() {
        const DEPTH: usize = 8;
        let mut actual = crate::parse_html(&cold_column_chain_html(DEPTH));
        let mut reference = actual.clone();
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        FLEX_COLD_COLUMN_GEOMETRY_REUSES.with(|count| count.set(0));
        column_geometry_reference(false, || engine.layout(&mut actual, 320.0));
        let reuses = FLEX_COLD_COLUMN_GEOMETRY_REUSES.with(|count| count.replace(0));
        column_geometry_reference(true, || reference_engine.layout(&mut reference, 320.0));
        assert_height_context_geometry_parity(&actual.root, &reference.root);
        assert_eq!(rect(&actual, "#host").h, 42.0);
        assert!(reuses >= DEPTH, "fresh nested column tickets: {reuses}");
        assert!(reference_engine.layout_call_count() >= engine.layout_call_count() + reuses,
            "each ticket must omit at least one final layout visit: actual={} reference={} reuses={reuses}",
            engine.layout_call_count(), reference_engine.layout_call_count());
    }

    #[test]
    fn cold_single_column_ticket_rejects_changed_main_allocation_and_height_dependencies() {
        for (column, item, count, expected) in [
            ("", "", 1, true),
            ("", "", 2, false),
            ("flex-wrap:wrap", "", 1, false),
            ("flex-direction:column-reverse", "", 1, false),
            ("justify-content:center", "", 1, false),
            ("row-gap:10%", "", 1, false),
            ("min-height:60px", "", 1, false),
            ("max-height:80px", "", 1, false),
            ("aspect-ratio:2", "", 1, false),
            ("position:relative", "", 1, false),
            ("", "height:50%", 1, false),
            ("", "min-height:50%", 1, false),
            ("", "flex-basis:50%", 1, false),
            ("", "flex-grow:1", 1, false),
            ("", "margin-top:auto", 1, false),
            ("", "position:absolute", 1, false),
        ] {
            let doc = crate::parse_html(&format!("<style>#column{{display:flex;flex-direction:column;{column}}}\
                .item{{display:block;height:37px;{item}}}</style><div id=column>{}</div>",
                "<div class=item><div style='height:17px'></div></div>".repeat(count)));
            let mut node = crate::dom::query_selector(&doc.root, "#column").unwrap().clone();
            let engine = LayoutEngine::new();
            let _scope = engine.flex_content_height_memo.begin(&engine, &node);
            let (height, fresh) = measure_content_height_with_geometry(
                &engine, &mut node, 320.0, 11.0, 19.0, 16.0, 16.0);
            assert!(fresh);
            let constraints = item_constraints(None, 320.0, 11.0, 19.0, 16.0, 16.0, None, Some(height));
            assert_eq!(column_geometry_reference(false, ||
                can_reuse_cold_flex_height_geometry(&engine, &node, &constraints)), expected,
                "column={column}; item={item}; count={count}");
            if expected {
                let mut changed = constraints;
                changed.forced_height = Some(height + 1.0);
                assert!(!can_reuse_cold_flex_height_geometry(&engine, &node, &changed));
                changed = constraints;
                changed.available_height = Some(height);
                assert!(!can_reuse_cold_flex_height_geometry(&engine, &node, &changed));
                node.layout.layout_dirty = true;
                assert!(!can_reuse_cold_flex_height_geometry(&engine, &node, &constraints));
            }
        }
    }

    #[test]
    fn cold_single_column_chain_preserves_resize_mutation_and_baselines() {
        fn baselines(node: &WebCore, out: &mut Vec<f32>) {
            out.push(node.layout.baseline);
            for child in &node.children { baselines(child, out); }
        }
        let source = cold_column_chain_html(5);
        let mut actual = crate::parse_html(&source);
        // Both documents use arena-backed mutation APIs; a geometry clone has
        // render IDs but starts with an empty arena.
        let mut reference = crate::parse_html(&source);
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        for (width, height) in [(320.0, 42), (240.0, 57), (480.0, 17), (320.0, 42)] {
            for doc in [&mut actual, &mut reference] {
                let id = doc.get_element_by_id("leaf").unwrap();
                doc.set_attribute(id, "style", &format!("height:{height}px;padding:2px;border:1px solid"));
            }
            column_geometry_reference(false, || engine.layout(&mut actual, width));
            column_geometry_reference(true, || reference_engine.layout(&mut reference, width));
            assert_height_context_geometry_parity(&actual.root, &reference.root);
            let mut a = Vec::new();
            let mut b = Vec::new();
            baselines(&actual.root, &mut a);
            baselines(&reference.root, &mut b);
            assert_eq!(a, b, "width={width} height={height}");
        }
    }

    #[test]
    fn unused_flex_height_basis_preserves_percentage_and_box_height_boundaries() {
        for item in ["", "height:42px", "height:50%", "min-height:50%",
            "max-height:50%", "height:calc(50% + 3px)", "aspect-ratio:2",
            "min-height:32px;max-height:80px", "display:inline-flex",
            "display:grid;grid-template-columns:1fr", "writing-mode:vertical-rl",
            "position:relative", "container-type:size", "contain:size"] {
            for direction in ["row", "column"] {
                unused_height_basis_pair(&format!(
                    "<style>body{{margin:0}}#host{{display:flex;flex-direction:{direction};\
                     width:320px;height:140px;align-items:center}}#item{{min-width:0;{item}}}\
                     #fixed{{height:30px}}#percent{{height:50%;min-height:25%;max-height:75%}}</style>\
                     <div id=host><div id=item><div id=fixed></div><div id=percent>\
                     <span>nested text</span><input value=text></div>\
                     <div style='position:absolute;height:50%;width:12px;bottom:0'></div>\
                     </div></div>"));
            }
        }
    }

    #[test]
    fn unused_flex_height_basis_keeps_dirty_font_and_resize_invalidation() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_UNUSED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.set(false));
            }
        }
        let _reset = Reset;
        let mut actual = crate::parse_html(
            "<style>body{margin:0}article{display:flex;flex-direction:column}\
             footer{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between}\
             #author{display:flex;gap:8px}#percent{height:50%}</style><article>\
             <p>Message body text</p><footer><div id=author><a><span id=name>Member</span></a>\
             <div id=percent>badge</div></div><ul><li>123 views</li><li>7 replies</li></ul>\
             </footer></article>");
        let mut reference = actual.clone();
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        for (width, viewport, font) in [(400.0, 600.0, 16.0), (180.0, 320.0, 20.0),
            (400.0, 600.0, 16.0)] {
            for doc in [&mut actual, &mut reference] {
                let id = crate::dom::query_selector(&doc.root, "#name").unwrap().node_id;
                let name = doc.find_webcore_mut(id).unwrap();
                name.children[0].text.push_str(" updated");
                Arc::make_mut(&mut name.style).font.font_size = CssLength::Px(font);
                crate::css::cascade::mark_layout_subtree_dirty(&mut doc.root);
            }
            engine.viewport_h = viewport;
            reference_engine.viewport_h = viewport;
            FLEX_UNUSED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.set(false));
            engine.layout(&mut actual, width);
            FLEX_UNUSED_HEIGHT_BASIS_REUSE_DISABLED.with(|disabled| disabled.set(true));
            reference_engine.layout(&mut reference, width);
            assert_height_context_geometry_parity(&actual.root, &reference.root);
        }
    }

    #[test]
    fn flex_reuse_preserves_cross_constraints_writing_modes_and_overflow() {
        for host in [
            "height:120px", "height:auto", "height:120px;flex-wrap:wrap",
            "height:120px;flex-wrap:wrap-reverse", "height:120px;flex-direction:row-reverse",
            "height:120px;writing-mode:vertical-rl", "height:120px;writing-mode:vertical-lr",
            "height:120px;flex-direction:column", "height:120px;align-items:baseline",
        ] {
            for item in [
                "", "min-height:30px;max-height:60px", "height:50%", "margin-top:auto",
                "align-self:center", "overflow:auto", "overflow:hidden", "overflow:clip",
            ] {
                flex_reuse_pair(&format!(
                    "<style>#host{{display:flex;width:240px;gap:3%;{host}}}\
                     .item{{display:flex;flex-direction:column;flex:1 1 100px;\
                     padding:2%;border:1px solid;{item}}}\
                     .leaf{{height:50%;min-height:18px}}.contents{{display:contents}}</style>\
                     <div id=host><div class=contents><div class=item><div class=leaf>one two three</div>\
                     <input value=text></div><div class=item><div class=leaf>four five six</div></div>\
                     <div class=item><div class=leaf>seven eight nine</div></div></div></div>"));
            }
        }
    }

    fn min_width_reuse_pair(html: &str) -> (Document, Document, usize, usize) {
        min_width_reuse_pair_with_registry(html, ComponentRegistry::default())
    }

    fn min_width_reuse_pair_with_registry(
        html: &str, registry: ComponentRegistry,
    ) -> (Document, Document, usize, usize) {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                CONTENT_MIN_WIDTH_REUSE_DISABLED.with(|disabled| disabled.set(false));
                CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.set(0));
            }
        }
        let _reset = Reset;
        let mut actual = crate::parse_html(html);
        let mut reference = actual.clone();
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        engine.component_registry = registry.clone();
        reference_engine.component_registry = registry;
        engine.viewport_h = 300.0;
        reference_engine.viewport_h = 300.0;
        CONTENT_MIN_WIDTH_REUSE_DISABLED.with(|disabled| disabled.set(false));
        CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.set(0));
        engine.layout(&mut actual, 400.0);
        let actual_count = CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.get());
        CONTENT_MIN_WIDTH_REUSE_DISABLED.with(|disabled| disabled.set(true));
        CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.set(0));
        reference_engine.layout(&mut reference, 400.0);
        let reference_count = CONTENT_MIN_WIDTH_EVALUATIONS.with(|count| count.get());
        fn parity(actual: &WebCore, reference: &WebCore) {
            assert_eq!(actual.tag, reference.tag);
            assert_eq!(actual.style.as_ref(), reference.style.as_ref(), "{}", actual.tag);
            assert_eq!(actual.layout.content_rect, reference.layout.content_rect, "{}", actual.tag);
            assert_eq!(actual.layout.margin_rect, reference.layout.margin_rect, "{}", actual.tag);
            assert_eq!(actual.layout.scroll_width, reference.layout.scroll_width);
            assert_eq!(actual.layout.scroll_height, reference.layout.scroll_height);
            assert_eq!(actual.component_width, reference.component_width);
            assert_eq!(actual.component_height, reference.component_height);
            assert_eq!(actual.children.len(), reference.children.len());
            for (actual, reference) in actual.children.iter().zip(&reference.children) {
                parity(actual, reference);
            }
        }
        parity(&actual.root, &reference.root);
        (actual, reference, actual_count, reference_count)
    }

    #[test]
    fn unchanged_flex_restoration_preserves_style_arc_with_geometry_parity() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                STYLE_RESTORE_ELISION_DISABLED.with(|disabled| disabled.set(false));
            }
        }
        let _reset = Reset;
        for direction in ["row", "column"] {
            let doc = crate::parse_html(&format!(
                "<style>#host{{display:flex;flex-direction:{direction};width:300px;height:100px;\
                 align-items:flex-start;font:16px/20px monospace}}\
                 #item{{flex:none;width:80px;height:20px;min-width:0;min-height:0;margin:0}}</style>\
                 <div id=host><div id=item>Ready</div></div>"));
            let mut actual = crate::dom::query_selector(&doc.root, "#host").unwrap().clone();
            let mut reference = actual.clone();
            let original = actual.children[0].style.clone();
            let engine = LayoutEngine::new();
            let reference_engine = LayoutEngine::new();
            let constraints = Constraints::new(300.0, 10.0, 20.0, 16.0, 16.0);
            STYLE_RESTORE_ELISION_DISABLED.with(|disabled| disabled.set(false));
            engine.layout_box(&mut actual, &constraints);
            assert!(Arc::ptr_eq(&original, &actual.children[0].style),
                "{direction}: unchanged restoration must not detach the shared computed style");
            STYLE_RESTORE_ELISION_DISABLED.with(|disabled| disabled.set(true));
            reference_engine.layout_box(&mut reference, &constraints);
            assert!(!Arc::ptr_eq(&original, &reference.children[0].style),
                "reference must exercise the old unconditional copy-on-write path");
            assert_height_context_geometry_parity(&actual, &reference);
        }
    }

    #[test]
    fn flex_restoration_keeps_inline_blockification_and_auto_margin_geometry() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                STYLE_RESTORE_ELISION_DISABLED.with(|disabled| disabled.set(false));
            }
        }
        let _reset = Reset;
        let doc = crate::parse_html(
            "<style>#host{display:flex;width:300px;height:100px;font:16px/20px monospace}\
             #item{flex:none;width:80px;height:20px;min-width:0;min-height:0;\
             margin-left:auto;margin-top:auto;margin-bottom:auto}</style>\
             <div id=host><span id=item>Ready</span></div>");
        let mut actual = crate::dom::query_selector(&doc.root, "#host").unwrap().clone();
        // Exercise layout's temporary blockification, rather than the parser's
        // already-blockified computed flex-item display.
        Arc::make_mut(&mut actual.children[0].style).box_.display = Display::Inline;
        let mut reference = actual.clone();
        let original = actual.children[0].style.clone();
        let engine = LayoutEngine::new();
        let reference_engine = LayoutEngine::new();
        let constraints = Constraints::new(300.0, 10.0, 20.0, 16.0, 16.0);
        STYLE_RESTORE_ELISION_DISABLED.with(|disabled| disabled.set(false));
        engine.layout_box(&mut actual, &constraints);
        STYLE_RESTORE_ELISION_DISABLED.with(|disabled| disabled.set(true));
        reference_engine.layout_box(&mut reference, &constraints);
        assert_height_context_geometry_parity(&actual, &reference);
        let item = &actual.children[0];
        assert_eq!(item.style.as_ref(), original.as_ref());
        assert_eq!(item.style.box_.display, Display::Inline);
        assert!(item.style.spacing.margin_left.is_auto() && item.style.spacing.margin_top.is_auto()
            && item.style.spacing.margin_bottom.is_auto());
        assert_eq!(item.layout.content_rect, Rect::new(230.0, 60.0, 80.0, 20.0));
    }

    #[test]
    fn flex_restoration_restores_changed_fields_without_touching_other_style_or_geometry() {
        let mut item = WebCore::new("div");
        let style = Arc::make_mut(&mut item.style);
        style.box_.width = CssLength::Percent(60.0);
        style.box_.height = CssLength::Px(42.0);
        style.box_.display = Display::Inline;
        style.spacing.margin_top = CssLength::Auto;
        style.spacing.margin_right = CssLength::Px(3.0);
        style.spacing.margin_bottom = CssLength::Percent(5.0);
        style.spacing.margin_left = CssLength::Auto;
        let original = item.style.clone();
        let margins = [original.spacing.margin_top.clone(), original.spacing.margin_right.clone(),
            original.spacing.margin_bottom.clone(), original.spacing.margin_left.clone()];
        let style = Arc::make_mut(&mut item.style);
        style.box_.width = CssLength::Px(120.0);
        style.box_.height = CssLength::Px(90.0);
        style.box_.display = Display::Block;
        style.spacing.margin_top = CssLength::Px(0.0);
        style.spacing.margin_right = CssLength::Px(0.0);
        style.spacing.margin_bottom = CssLength::Px(0.0);
        style.spacing.margin_left = CssLength::Px(0.0);
        style.text.color = Color::rgb(0, 128, 0);
        item.layout.content_rect = Rect::new(10.0, 20.0, 120.0, 90.0);
        let rect = item.layout.content_rect;
        let mut expected = original.as_ref().clone();
        expected.text.color = Color::rgb(0, 128, 0);
        restore_flex_item_style(&mut item, &original.box_.width, &original.box_.height,
            original.box_.display, Some(&margins));
        assert_eq!(item.style.as_ref(), &expected);
        assert_eq!(item.layout.content_rect, rect);
        let restored = item.style.clone();
        restore_flex_item_style(&mut item, &original.box_.width, &original.box_.height,
            original.box_.display, Some(&margins));
        assert!(Arc::ptr_eq(&restored, &item.style), "a repeated exact restoration is a no-op");
    }

    #[test]
    fn cold_column_measurement_restores_shared_style_without_a_second_cow_copy() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_STYLE_SOURCE_REUSE_DISABLED.with(|disabled| disabled.set(false));
                FLEX_STYLE_RESTORE_COW_COPIES.with(|count| count.set(0));
            }
        }
        let _reset = Reset;
        let doc = crate::parse_html("<style>#host{display:flex;flex-direction:column;width:300px}\
            #item{margin-left:auto;min-height:0}.nested{display:flex;flex-direction:column;\
            min-height:0}#leaf{height:42px;flex:none}</style><div id=host><span id=item>\
            <div class=nested><div class=nested><div id=leaf>cold content</div></div></div>\
            </span></div>");
        let mut actual = crate::dom::query_selector(&doc.root, "#host").unwrap().clone();
        Arc::make_mut(&mut actual.children[0].style).box_.display = Display::Inline;
        let mut reference = actual.clone();
        let original = actual.children[0].style.clone();
        let engine = LayoutEngine::new();
        let reference_engine = LayoutEngine::new();
        let _actual_scope = engine.flex_content_height_memo.begin(&engine, &actual);
        let _reference_scope = reference_engine.flex_content_height_memo.begin(&reference_engine, &reference);
        let constraints = Constraints::new(300.0, 10.0, 20.0, 16.0, 16.0);
        FLEX_STYLE_RESTORE_COW_COPIES.with(|count| count.set(0));
        engine.layout_box(&mut actual, &constraints);
        let actual_copies = FLEX_STYLE_RESTORE_COW_COPIES.with(|count| count.get());
        FLEX_STYLE_SOURCE_REUSE_DISABLED.with(|disabled| disabled.set(true));
        FLEX_STYLE_RESTORE_COW_COPIES.with(|count| count.set(0));
        reference_engine.layout_box(&mut reference, &constraints);
        let reference_copies = FLEX_STYLE_RESTORE_COW_COPIES.with(|count| count.get());
        assert_height_context_geometry_parity(&actual, &reference);
        assert!(Arc::ptr_eq(&original, &actual.children[0].style));
        assert!(!Arc::ptr_eq(&original, &reference.children[0].style));
        assert_eq!(actual_copies, 0);
        assert!(reference_copies > actual_copies,
            "a measurement-retained temporary style otherwise copies the full ComputedStyle on restore");
    }

    #[test]
    fn flex_style_source_guard_rejects_intervening_writes_and_style_replacement() {
        for replacement in [false, true] {
            let mut item = WebCore::new("div");
            Arc::make_mut(&mut item.style).box_.display = Display::Inline;
            let original = item.style.clone();
            Arc::make_mut(&mut item.style).box_.display = Display::Block;
            let source = FlexStyleSource {
                original: original.clone(), temporary: Arc::downgrade(&item.style),
            };
            if replacement {
                item.style = Arc::new(item.style.as_ref().clone());
            }
            Arc::make_mut(&mut item.style).text.color = Color::rgb(0, 128, 0);
            assert_ne!(source.temporary.as_ptr(), Arc::as_ptr(&item.style),
                "the weak guard must also catch a write to an otherwise unique style");
            let before = item.layout.content_rect;
            restore_flex_item_style_from_source(&mut item, &original.box_.width, &original.box_.height,
                original.box_.display, None, Some(&source));
            assert_eq!(item.style.box_.display, Display::Inline);
            assert_eq!(item.style.text.color, Color::rgb(0, 128, 0));
            assert_eq!(item.layout.content_rect, before);
            assert!(!Arc::ptr_eq(&original, &item.style));
        }
    }

    #[test]
    fn row_intrinsic_basis_reuses_content_minimum_once_per_item() {
        for basis in ["min-content", "fit-content"] {
            let html = format!(
                "<style>body{{margin:0}}#row{{display:flex;width:180px;align-items:flex-start;\
                 font:16px/20px monospace}}#item{{flex:0 1 {basis}}}</style>\
                 <div id=row><div id=item>Unbreakable</div></div>");
            let (_, _, actual, reference) = min_width_reuse_pair(&html);
            assert_eq!(actual, 1, "{basis}: basis and auto minimum share one query");
            assert_eq!(reference, 2, "{basis}: the reference retains the duplicate query");
        }
    }

    struct RowSizingMemoReset;

    impl Drop for RowSizingMemoReset {
        fn drop(&mut self) {
            FLEX_ROW_SIZING_MEMO_DISABLED.with(|disabled| disabled.set(false));
            FLEX_ROW_SIZING_PREWALKS.with(|count| count.set(0));
        }
    }

    fn row_sizing_queries(
        engine: &LayoutEngine, item: &WebCore, basis: CssLength, disabled: bool,
    ) -> ((f32, f32, f32), usize, usize, usize) {
        FLEX_ROW_SIZING_MEMO_DISABLED.with(|flag| flag.set(disabled));
        FLEX_ROW_SIZING_PREWALKS.with(|count| count.set(0));
        super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.set(0));
        super::super::INLINE_INTRINSIC_COLLECTIONS.with(|count| count.set(0));
        let irb = engine.res_box(&item.style, 16.0, 180.0, 16.0);
        let result = measure_row_item_main_sizes(engine, item, &irb, RowItemSizing {
            content_w: 180.0, font_px: 16.0, root_font_px: 16.0, child_font: 16.0,
            intrinsic_basis: Some(basis), basis_is_content: false,
            transferred_main: None, height_constrained_image_width: None, image_min_suggestion: None, stretched_height: None,
            no_auto_minimum: false,
        });
        assert!(!engine.intrinsic_measurement_memo.is_active(), "the item sizing scope must end before layout");
        (result, FLEX_ROW_SIZING_PREWALKS.with(|count| count.get()),
            super::super::MIN_CONTENT_EVALUATIONS.with(|count| count.get()),
            super::super::INLINE_INTRINSIC_COLLECTIONS.with(|count| count.get()))
    }

    #[test]
    fn row_sizing_memo_shares_inline_collection_between_scalar_queries() {
        let _reset = RowSizingMemoReset;
        let doc = crate::parse_html(
            "<div id=item>one <b>longer words</b> three</div>");
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        let engine = LayoutEngine::new();
        let _scope = engine.flex_content_height_memo.begin(&engine, item);
        let before = geometry(item);
        let actual = row_sizing_queries(&engine, item, CssLength::FitContent, false);
        let reference = row_sizing_queries(&engine, item, CssLength::FitContent, true);
        assert_eq!(actual.0, reference.0);
        assert_eq!((actual.1, reference.1), (1, 0));
        assert!(actual.3 > 0);
        assert_eq!(actual.3 * 2, reference.3, "one batch must collect inline content once, not twice");
        assert_eq!(geometry(item), before, "intrinsic sizing must not mutate geometry");
    }

    #[test]
    fn row_sizing_memo_reuses_nested_grid_contributions_between_scalar_queries() {
        let _reset = RowSizingMemoReset;
        let doc = crate::parse_html(&format!(
            "<style>.nested{{display:grid;grid-template-columns:auto auto;min-width:0}}\
             #item{{min-width:min-content}}</style>\
             <div id=item class=nested>{}<img width=40 height=20>{}</div>",
            "<div class=nested>".repeat(3), "<img width=40 height=20></div>".repeat(3)));
        let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
        let engine = LayoutEngine::new();
        let _scope = engine.flex_content_height_memo.begin(&engine, item);
        let actual = row_sizing_queries(&engine, item, CssLength::MaxContent, false);
        let reference = row_sizing_queries(&engine, item, CssLength::MaxContent, true);
        assert_eq!(actual.0, reference.0);
        assert_eq!((actual.1, reference.1), (1, 0));
        assert!(actual.2 < reference.2,
            "the scalar minimum must reuse grid contributions from the maximum: {} vs {}", actual.2, reference.2);
    }

    #[test]
    fn row_sizing_memo_skips_leaf_single_query_and_excluded_subtrees() {
        let _reset = RowSizingMemoReset;
        let mut registry = ComponentRegistry::default();
        registry.register("custom-probe", Arc::new(|_, _| (80.0, 24.0)),
            Arc::new(|_, _, _, _, _, _, _| {}));
        for (html, basis) in [
            ("<img id=item width=40 height=20>", CssLength::FitContent),
            ("<div id=item>one <b>two</b></div>", CssLength::MinContent),
            ("<div id=item style='min-width:0'>one <b>two</b></div>", CssLength::MaxContent),
            ("<div id=item><custom-probe></custom-probe></div>", CssLength::FitContent),
            ("<div id=item><div style='display:grid;grid-template-columns:subgrid'>words</div></div>", CssLength::FitContent),
        ] {
            let doc = crate::parse_html(html);
            let item = crate::dom::query_selector(&doc.root, "#item").unwrap();
            let mut engine = LayoutEngine::new();
            engine.component_registry = registry.clone();
            let _scope = engine.flex_content_height_memo.begin(&engine, item);
            let actual = row_sizing_queries(&engine, item, basis.clone(), false);
            let reference = row_sizing_queries(&engine, item, basis, true);
            assert_eq!(actual.0, reference.0);
            assert_eq!(actual.1, 0, "{html}: no outer eligibility prewalk should be added");
            assert_eq!((actual.2, actual.3), (reference.2, reference.3));
        }
    }

    #[test]
    fn row_sizing_memo_preserves_geometry_across_constraints_and_mutations() {
        let _reset = RowSizingMemoReset;
        for direction in ["row", "column", "row-reverse"] {
            for basis in ["auto", "content", "min-content", "max-content", "fit-content", "40px", "50%"] {
                let html = format!(
                    "<style>#host{{display:flex;flex-direction:{direction};width:100%;height:120px;\
                     font:16px/20px monospace}}#item{{display:flex;flex-direction:column;flex:1 1 {basis};\
                     font-size:125%;padding:3%;border:2px solid;box-sizing:border-box;margin-left:auto}}\
                     #leaf{{height:50%;min-height:12px}}#other{{flex:1;min-width:0}}</style>\
                     <div id=host><div id=item><div id=leaf>one two three four</div><input value=hello></div>\
                     <div id=other>remaining words</div></div>");
                // Document::clone keeps the render IDs but creates an empty
                // arena. Both DOM mutation fixtures need their own parsed arena.
                let mut actual = crate::parse_html(&html);
                let mut reference = crate::parse_html(&html);
                let mut engine = LayoutEngine::new();
                let mut reference_engine = LayoutEngine::new();
                for (width, height, text) in [(400.0, 240.0, "short"),
                    (160.0, 120.0, "more words changing the measured subtree"), (400.0, 240.0, "short")]
                {
                    for doc in [&mut actual, &mut reference] {
                        let id = doc.get_element_by_id("leaf").unwrap();
                        doc.set_text_content(id, text);
                    }
                    engine.viewport_h = height;
                    reference_engine.viewport_h = height;
                    FLEX_ROW_SIZING_MEMO_DISABLED.with(|disabled| disabled.set(false));
                    engine.layout(&mut actual, width);
                    FLEX_ROW_SIZING_MEMO_DISABLED.with(|disabled| disabled.set(true));
                    reference_engine.layout(&mut reference, width);
                    assert_height_context_geometry_parity(&actual.root, &reference.root);
                    assert!(!engine.intrinsic_measurement_memo.is_active());
                    assert!(!reference_engine.intrinsic_measurement_memo.is_active());
                }
            }
        }
    }

    fn width_limit_reuse_pair(html: &str, registry: ComponentRegistry)
        -> (Document, usize, usize) {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                FLEX_WIDTH_LIMIT_REUSE_DISABLED.with(|disabled| disabled.set(false));
                FLEX_WIDTH_LIMIT_EVALUATIONS.with(|count| count.set(0));
            }
        }
        let _reset = Reset;
        let mut actual = crate::parse_html(html);
        let mut reference = actual.clone();
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        engine.component_registry = registry.clone();
        reference_engine.component_registry = registry;
        let mut counts = (0, 0);
        // Reuse is invocation-local, including when width and query geometry
        // change between passes and return to a previous set of inputs.
        for width in [400.0, 160.0, 400.0] {
            FLEX_WIDTH_LIMIT_REUSE_DISABLED.with(|disabled| disabled.set(false));
            FLEX_WIDTH_LIMIT_EVALUATIONS.with(|count| count.set(0));
            engine.layout(&mut actual, width);
            counts.0 += FLEX_WIDTH_LIMIT_EVALUATIONS.with(|count| count.get());
            FLEX_WIDTH_LIMIT_REUSE_DISABLED.with(|disabled| disabled.set(true));
            FLEX_WIDTH_LIMIT_EVALUATIONS.with(|count| count.set(0));
            reference_engine.layout(&mut reference, width);
            counts.1 += FLEX_WIDTH_LIMIT_EVALUATIONS.with(|count| count.get());
            assert_height_context_geometry_parity(&actual.root, &reference.root);
        }
        (actual, counts.0, counts.1)
    }

    #[test]
    fn identical_intrinsic_flex_limits_halve_recursive_queries_with_geometry_parity() {
        for limit in ["min-content", "max-content", "fit-content", "fit-content(40%)"] {
            for basis in ["auto", "min-content", "fit-content"] {
                let html = format!(
                    "<style>body{{margin:0}}#host{{display:flex;width:100%;font:16px/20px monospace;\
                     align-items:flex-start}}#item{{display:flex;flex-direction:column;\
                     flex:0 1 {basis};font-size:125%;box-sizing:border-box;padding:3%;\
                     border:2px solid;min-width:{limit};max-width:{limit}}}\
                     #nested{{display:flex;flex-direction:column;min-width:0}}\
                     #leaf{{height:24px;flex:none}}</style>\
                     <div id=host><div id=item><div id=nested><div id=leaf>\
                     Unbreakable wrapping words</div><input value=hello></div></div></div>");
                let (_, actual, reference) = width_limit_reuse_pair(&html, ComponentRegistry::default());
                assert!(actual > 0, "{limit}/{basis}: must exercise intrinsic limit queries");
                assert_eq!(actual * 2, reference,
                    "{limit}/{basis}: identical limits must share one recursive sizing query");
            }
        }
    }

    #[test]
    fn distinct_intrinsic_flex_limits_keep_independent_queries() {
        for (minimum, maximum) in [
            ("min-content", "max-content"),
            ("fit-content(30%)", "fit-content(60%)"),
            ("fit-content", "fit-content(100px)"),
        ] {
            let html = format!(
                "<style>#host{{display:flex;width:100%}}#item{{flex:0 1 min-content;\
                 min-width:{minimum};max-width:{maximum};font-size:125%}}</style>\
                 <div id=host><div id=item>Unbreakable wrapping words</div></div>");
            let (_, actual, reference) = width_limit_reuse_pair(&html, ComponentRegistry::default());
            assert!(actual > 0);
            assert_eq!(actual, reference, "different length inputs must never share a result");
        }
    }

    #[test]
    fn identical_intrinsic_flex_limits_exclude_component_subtrees_and_subgrids() {
        let mut registry = ComponentRegistry::default();
        registry.register("custom-probe", Arc::new(|_, _| (80.0, 24.0)),
            Arc::new(|_, _, _, _, _, _, _| {}));
        for content in [
            "<custom-probe id=item></custom-probe>",
            "<div id=item><custom-probe style='display:block'></custom-probe></div>",
            "<div id=item><div style='display:grid;grid-template-columns:subgrid'>words</div></div>",
        ] {
            let html = format!(
                "<style>#host{{display:flex;width:100%}}#item{{display:block;flex:0 1 100px;\
                 min-width:min-content;max-width:min-content}}</style><div id=host>{content}</div>");
            let (_, actual, reference) = width_limit_reuse_pair(&html, registry.clone());
            assert!(actual > 0);
            assert_eq!(actual, reference, "excluded subtrees must retain both recursive queries");
        }
    }

    #[test]
    fn row_content_minimum_reuse_keeps_registered_component_measurements_uncached() {
        let observed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let calls = observed.clone();
        let mut registry = ComponentRegistry::default();
        registry.register("custom-probe", Arc::new(move |_, _| {
            calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            (80.0, 24.0)
        }), Arc::new(|_, _, _, _, _, _, _| {}));
        for item in [
            "<custom-probe id=item></custom-probe>",
            "<div id=item><custom-probe style='display:block'></custom-probe></div>",
        ] {
            let html = format!(
                "<style>body{{margin:0}}#row{{display:flex;width:180px;align-items:flex-start}}\
                 #item{{flex:0 1 min-content;display:block}}</style><div id=row>{item}</div>");
            let (_, _, actual, reference) = min_width_reuse_pair_with_registry(&html, registry.clone());
            assert_eq!(actual, 2, "registered callbacks must retain both measurement requests");
            assert_eq!(reference, 2);
        }
        assert!(observed.load(std::sync::atomic::Ordering::Relaxed) > 0);
    }

    #[test]
    fn row_content_minimum_reuse_preserves_constraints_and_physical_axes() {
        for basis in ["min-content", "fit-content", "max-content", "content", "auto", "0px", "50%"] {
            for (container, item, content) in [
                ("", "width:60%;max-width:95px;padding:3px;border:2px solid;box-sizing:border-box", "Long words that wrap across several lines"),
                ("direction:rtl", "min-width:70px;max-width:110px", "<span style='font-size:150%;font-weight:bold'>Wide text</span>"),
                ("writing-mode:vertical-rl;flex-direction:column", "min-width:auto;max-width:95px", "Words in the vertical container"),
                ("", "height:60px;max-width:95px", "<img width=80 height=40 style='height:50%'>"),
                ("flex-direction:column", "height:50%;min-height:20px;max-height:90px", "Column content that must retain its height basis"),
            ] {
                let html = format!(
                    "<style>body{{margin:0}}#row{{display:flex;width:180px;height:120px;\
                     align-items:flex-start;font:16px/20px monospace;{container}}}\
                     #item{{flex:0 1 {basis};{item}}}</style>\
                     <div id=row><div id=item>{content}</div></div>");
                let (_, _, actual, reference) = min_width_reuse_pair(&html);
                assert!(actual <= reference, "{basis}/{container}/{item}");
            }
        }
    }

    fn full_geometry_pair(html: &str, base: &str) -> (Document, Document) {
        let mut actual = crate::parse_html_with_base(html, base);
        let mut reference = actual.clone();
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        engine.viewport_h = 820.0;
        reference_engine.viewport_h = 820.0;
        reference_engine.flex_content_height_memo.1.set(true);
        engine.layout(&mut actual, 1280.0);
        reference_engine.layout(&mut reference, 1280.0);
        (actual, reference)
    }

    #[test]
    fn full_geometry_memo_parity_for_unregistered_inline_hosts_in_wrapped_flex() {
        let html = format!(
            "<style>body{{margin:0;font:16px/20px monospace}}\
             #shell{{display:flex;flex-direction:column;height:100%}}\
             main{{display:flex;flex-wrap:wrap;width:1200px}}\
             .cell{{width:calc(66.6667% - 30px);margin:0 15px}}\
             .header{{display:flex;flex-wrap:wrap}}\
             h1{{width:fit-content;flex:0 0 auto;margin:0 15px;font-size:32px;line-height:40px}}\
             p{{margin:0 0 20px}}.callout{{border:1px solid;padding:16px}}</style>\
             <div id=shell><main><div class='cell header'><h1>{}</h1></div>\
             <div class=cell><section><iti-announcement><article id=article>{}</article>\
             </iti-announcement><iti-related-content id=related><iti-rowed-callout-container>\
             <iti-callout-container><div class=callout><h2>Related Content</h2>\
             <div class=callout-section>Additional languages and announcements</div></div>\
             </iti-callout-container></iti-rowed-callout-container></iti-related-content>\
             </section></div></main></div>",
            "Announcement title with several words ".repeat(4),
            format!("<p>{}</p>", "Article content with several words ".repeat(12)).repeat(16)
        );
        let (actual, reference) = full_geometry_pair(&html, "");
        for selector in ["#article", "#related", ".callout-section"] {
            assert_eq!(rect(&actual, selector), rect(&reference, selector),
                "full geometry memo parity for {selector}");
        }
        assert_eq!(geometry(&actual.root), geometry(&reference.root));
    }

    #[test]
    #[ignore = "local saved ICANN page diagnostic; requires /Users/youness/www/html/websites/icann.html"]
    fn saved_icann_full_geometry_memo_parity() {
        let path = "/Users/youness/www/html/websites/icann.html";
        let html = std::fs::read_to_string(path).expect("saved ICANN page");
        let (actual, reference) = full_geometry_pair(&html, path);
        for selector in ["iti-announcement article", "iti-related-content", "iti-related-content .callout-section"] {
            assert_eq!(rect(&actual, selector), rect(&reference, selector),
                "saved-page full geometry memo parity for {selector}");
        }
        assert_eq!(geometry(&actual.root), geometry(&reference.root));
    }

    #[test]
    fn pass_content_height_memo_skips_remeasurement_but_preserves_final_geometry() {
        let engine = LayoutEngine::new();
        let reference_engine = LayoutEngine::new();
        let mut item = measurement_item("150px");
        let mut reference = item.clone();
        let scope = engine.flex_content_height_memo.begin(&engine, &item);
        assert_eq!(measure(&engine, &mut item, 320.0), measure(&reference_engine, &mut reference, 320.0));
        let mut forced = Constraints::new(320.0, 0.0, 0.0, 16.0, 16.0);
        forced.forced_height = Some(120.0);
        engine.layout_box(&mut item, &forced);
        let before = geometry(&item);
        engine.reset_layout_call_count();
        assert!((measure(&engine, &mut item, 320.0) - 42.0).abs() < 0.5);
        assert_eq!(engine.layout_call_count(), 0, "numeric memo hit must not lay out anything");
        assert_eq!(geometry(&item), before, "numeric hits must not copy measurement geometry");
        forced.forced_height = Some(90.0);
        engine.layout_box(&mut item, &forced);
        reference_engine.layout_box(&mut reference, &forced);
        assert_eq!(geometry(&item), geometry(&reference), "final forced layout must remain authoritative");
        assert!((item.layout.content_rect.h - 90.0).abs() < 0.5);
        drop(scope);
        assert!(engine.flex_content_height_memo.0.borrow().is_none());
        let _next_pass = engine.flex_content_height_memo.begin(&engine, &item);
        engine.reset_layout_call_count();
        assert!((measure(&engine, &mut item, 320.0) - 42.0).abs() < 0.5);
        assert!(engine.layout_call_count() > 0, "a new geometry/query pass must start without measurements");
    }

    #[test]
    fn content_height_memo_reuses_unused_containing_blocks_without_copying_geometry() {
        let engine = LayoutEngine::new();
        let reference_engine = LayoutEngine::new();
        reference_engine.flex_content_height_memo.2.set(true);
        let mut item = measurement_item("150px");
        let mut reference = item.clone();
        let _scope = engine.flex_content_height_memo.begin(&engine, &item);
        let _reference_scope = reference_engine.flex_content_height_memo.begin(&reference_engine, &reference);
        assert_eq!(measure(&engine, &mut item, 320.0), measure(&reference_engine, &mut reference, 320.0));
        let mut forced = Constraints::new(320.0, 0.0, 0.0, 16.0, 16.0);
        forced.forced_height = Some(120.0);
        engine.layout_box(&mut item, &forced);
        reference_engine.layout_box(&mut reference, &forced);
        let committed = geometry(&item);
        let mut reference_work = 0;
        for pass in 1..=24 {
            let positioned = Rect::new(pass as f32, 20.0, 400.0, 120.0 + pass as f32);
            let fixed = Rect::new(10.0, pass as f32, 500.0, 300.0 + pass as f32);
            engine.pos_cb.set(positioned);
            engine.fixed_cb.set(fixed);
            reference_engine.pos_cb.set(positioned);
            reference_engine.fixed_cb.set(fixed);
            engine.reset_layout_call_count();
            reference_engine.reset_layout_call_count();
            assert_eq!(measure(&engine, &mut item, 320.0), measure(&reference_engine, &mut reference, 320.0));
            assert_eq!(engine.layout_call_count(), 0, "unused CB changes must retain the numeric measurement");
            assert_eq!(geometry(&item), committed, "memo hits must not replace authoritative geometry");
            assert!(reference_engine.layout_call_count() > 0);
            reference_work += reference_engine.layout_call_count();
        }
        assert!(reference_work >= 24);
        forced.forced_height = Some(90.0);
        engine.layout_box(&mut item, &forced);
        reference_engine.layout_box(&mut reference, &forced);
        assert_height_context_geometry_parity(&item, &reference);
    }

    fn assert_height_context_geometry_parity(actual: &WebCore, reference: &WebCore) {
        assert_eq!(actual.tag, reference.tag);
        assert_eq!(actual.style.as_ref(), reference.style.as_ref(), "{}", actual.tag);
        assert_eq!(actual.layout.content_rect, reference.layout.content_rect, "{}", actual.tag);
        assert_eq!(actual.layout.padding_rect, reference.layout.padding_rect);
        assert_eq!(actual.layout.border_rect, reference.layout.border_rect);
        assert_eq!(actual.layout.margin_rect, reference.layout.margin_rect);
        assert_eq!(actual.layout.scroll_width, reference.layout.scroll_width);
        assert_eq!(actual.layout.scroll_height, reference.layout.scroll_height);
        assert_eq!(actual.layout.line_cache.len(), reference.layout.line_cache.len());
        for (actual, reference) in actual.layout.line_cache.iter().zip(&reference.layout.line_cache) {
            assert_eq!((actual.text_start, actual.text_length), (reference.text_start, reference.text_length));
            assert_eq!([actual.x, actual.y, actual.width, actual.height, actual.ascent,
                actual.descent, actual.extra_space_per_word, actual.text_x_offset],
                [reference.x, reference.y, reference.width, reference.height, reference.ascent,
                reference.descent, reference.extra_space_per_word, reference.text_x_offset]);
            assert_eq!(actual.char_x, reference.char_x);
        }
        assert_eq!(actual.value_state, reference.value_state);
        assert_eq!(actual.checkedness, reference.checkedness);
        assert_eq!(actual.selectedness, reference.selectedness);
        assert_eq!(actual.children.len(), reference.children.len());
        for (actual, reference) in actual.children.iter().zip(&reference.children) {
            assert_height_context_geometry_parity(actual, reference);
        }
    }

    #[test]
    fn content_height_cold_dirty_insert_skips_proof_without_weakening_source_validity() {
        let engine = LayoutEngine::new();
        let mut item = measurement_item("auto");
        engine.layout_box(&mut item, &Constraints::new(320.0, 0.0, 0.0, 16.0, 16.0));
        let _scope = engine.flex_content_height_memo.begin(&engine, &item);
        item.layout.layout_dirty = true;
        let context = ContentHeightMemo::context(&engine, 320.0, 0.0, 0.0, 16.0, 16.0);
        CONTENT_HEIGHT_CAPTURE_VISITS.with(|count| count.set(0));
        CONTENT_HEIGHT_SOURCE_SNAPSHOTS.with(|count| count.set(0));
        engine.flex_content_height_memo.insert(&engine, &item, context.clone(), 42.0);
        assert_eq!(CONTENT_HEIGHT_CAPTURE_VISITS.with(|count| count.get()), 0);
        assert_eq!(CONTENT_HEIGHT_SOURCE_SNAPSHOTS.with(|count| count.get()), 1);
        assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &context), Some(42.0));
        item.text = "changed source".into();
        assert!(engine.flex_content_height_memo.get(&engine, &item, &context).is_none(),
            "root dirtiness must not bypass exact-hit source validation");
        engine.flex_content_height_memo.insert(&engine, &item, context.clone(), 43.0);
        assert_eq!(CONTENT_HEIGHT_SOURCE_SNAPSHOTS.with(|count| count.get()), 2);
        assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &context), Some(43.0));
        assert_eq!(CONTENT_HEIGHT_CAPTURE_VISITS.with(|count| count.get()), 0);
    }

    #[test]
    fn content_height_insert_preflight_skips_proof_and_preserves_exact_contexts() {
        for reason in ["progressive", "border", "absolute", "fixed", "sticky", "hidden", "subgrid", "missing"] {
            let engine = LayoutEngine::new();
            let mut item = measurement_item("auto");
            engine.layout_box(&mut item, &Constraints::new(320.0, 0.0, 0.0, 16.0, 16.0));
            let _scope = engine.flex_content_height_memo.begin(&engine, &item);
            let mut context = ContentHeightMemo::context(&engine, 320.0, 0.0, 0.0, 16.0, 16.0);
            match reason {
                "progressive" => context.lengths[8] = 200.0_f32.to_bits(),
                "border" => engine.used_border_widths.set(Some((0, [1.0; 4]))),
                "absolute" => Arc::make_mut(&mut item.style).box_.position = Position::Absolute,
                "fixed" => Arc::make_mut(&mut item.style).box_.position = Position::Fixed,
                "sticky" => Arc::make_mut(&mut item.style).box_.position = Position::Sticky,
                "hidden" => Arc::make_mut(&mut item.style).box_.content_visibility = ContentVisibility::Hidden,
                "subgrid" => Arc::make_mut(&mut item.style).layout.subgrid_columns = true,
                "missing" => engine.flex_content_height_memo.0.borrow_mut().as_mut().unwrap().captures.clear(),
                _ => unreachable!(),
            }
            CONTENT_HEIGHT_CAPTURE_VISITS.with(|count| count.set(0));
            engine.flex_content_height_memo.insert(&engine, &item, context.clone(), 42.0);
            assert_eq!(CONTENT_HEIGHT_CAPTURE_VISITS.with(|count| count.get()), 0, "{reason}");
            assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &context), Some(42.0), "{reason}");
            let state = engine.flex_content_height_memo.0.borrow();
            assert!(!state.as_ref().unwrap().entries[&item.node_id][0].translation_admitted, "{reason}");
        }
    }

    #[test]
    fn content_height_cold_get_skips_capture_walks() {
        let engine = LayoutEngine::new();
        let mut item = measurement_item("auto");
        engine.layout_box(&mut item, &Constraints::new(320.0, 0.0, 0.0, 16.0, 16.0));
        let _scope = engine.flex_content_height_memo.begin(&engine, &item);
        let context = ContentHeightMemo::context(&engine, 320.0, 0.0, 0.0, 16.0, 16.0);
        CONTENT_HEIGHT_CAPTURE_VISITS.with(|count| count.set(0));
        assert!(engine.flex_content_height_memo.get(&engine, &item, &context).is_none());
        assert_eq!(CONTENT_HEIGHT_CAPTURE_VISITS.with(|count| count.get()), 0);
        // Revocation may leave an empty vector rather than remove the node key.
        engine.flex_content_height_memo.0.borrow_mut().as_mut().unwrap()
            .entries.insert(item.node_id, Vec::new());
        assert!(engine.flex_content_height_memo.get(&engine, &item, &context).is_none());
        assert_eq!(CONTENT_HEIGHT_CAPTURE_VISITS.with(|count| count.get()), 0);

        engine.flex_content_height_memo.insert(&engine, &item, context.clone(), 42.0);
        CONTENT_HEIGHT_CAPTURE_VISITS.with(|count| count.set(0));
        assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &context), Some(42.0));
        assert_eq!(CONTENT_HEIGHT_CAPTURE_VISITS.with(|count| count.get()), 0,
            "established exact-context hits need no capture walk");
        let translated = ContentHeightMemo::context(&engine, 320.0, 11.0, 47.0, 16.0, 16.0);
        assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &translated), Some(42.0));
        assert!(CONTENT_HEIGHT_CAPTURE_VISITS.with(|count| count.get()) > 0,
            "potential hits still validate capture facts");
        CONTENT_HEIGHT_CAPTURE_VISITS.with(|count| count.set(0));
        item.has_dirty_layout_descendant = true;
        assert!(engine.flex_content_height_memo.get(&engine, &item, &context).is_none());
        assert!(!engine.flex_content_height_memo.0.borrow().as_ref().unwrap()
            .entries.contains_key(&item.node_id));
        assert_eq!(CONTENT_HEIGHT_CAPTURE_VISITS.with(|count| count.get()), 0);
    }

    #[test]
    fn content_height_capture_translation_reuses_numeric_height_without_geometry() {
        for extra in [
            "position:relative", "transform:translateX(0px)", "",
        ] {
            let fixed = if extra.starts_with("transform") {
                "<div style='position:fixed;width:50%;height:50%'>local fixed</div>"
            } else { "" };
            let doc = crate::parse_html(&format!(
                "<div id=item style='display:flex;flex-direction:column;{extra}'>\
                 <div style='height:42px'>opening</div>\
                 <div style='position:relative;height:20px'><div style='position:absolute;\
                 width:50%;height:50%'>local</div></div>\
                 <div style='display:none;position:fixed'>hidden</div>{fixed}</div>"));
            let mut item = crate::dom::query_selector(&doc.root, "#item").unwrap().clone();
            let mut reference = item.clone();
            let engine = LayoutEngine::new();
            let reference_engine = LayoutEngine::new();
            reference_engine.flex_content_height_memo.2.set(true);
            let initial = Constraints::new(320.0, 0.0, 0.0, 16.0, 16.0)
                .with_independent_formatting_context();
            engine.layout_box(&mut item, &initial);
            reference_engine.layout_box(&mut reference, &initial);
            let _scope = engine.flex_content_height_memo.begin(&engine, &item);
            let _reference_scope = reference_engine.flex_content_height_memo.begin(&reference_engine, &reference);
            assert_eq!(measure(&engine, &mut item, 320.0), measure(&reference_engine, &mut reference, 320.0));
            for (x, y) in [(11.0, 47.0), (-20.0, 90.0), (150.0, 260.0)] {
                let committed = geometry(&item);
                engine.pos_cb.set(Rect::new(x, y, 500.0, 700.0));
                engine.fixed_cb.set(Rect::new(y, x, 800.0, 900.0));
                reference_engine.pos_cb.set(engine.pos_cb.get());
                reference_engine.fixed_cb.set(engine.fixed_cb.get());
                engine.reset_layout_call_count();
                reference_engine.reset_layout_call_count();
                assert_eq!(measure_content_height(&engine, &mut item, 320.0, x, y, 16.0, 16.0),
                    measure_content_height(&reference_engine, &mut reference, 320.0, x, y, 16.0, 16.0));
                assert_eq!(engine.layout_call_count(), 0);
                assert!(reference_engine.layout_call_count() > 0);
                assert_eq!(geometry(&item), committed);
                let final_constraints = Constraints::new(320.0, x, y, 16.0, 16.0)
                    .with_independent_formatting_context();
                item.layout.layout_dirty = true;
                reference.layout.layout_dirty = true;
                engine.layout_box(&mut item, &final_constraints);
                reference_engine.layout_box(&mut reference, &final_constraints);
                assert_height_context_geometry_parity(&item, &reference);
                for point in [(x + 2.0, y + 2.0), (x + 10.0, y + 50.0)] {
                    assert_eq!(crate::layout::hit_test::hit_test_box_at_scrolled(&item, point, (0.0, 0.0), 0),
                        crate::layout::hit_test::hit_test_box_at_scrolled(&reference, point, (0.0, 0.0), 0));
                }
                measure_content_height(&engine, &mut item, 320.0, x, y, 16.0, 16.0);
            }
        }
    }

    #[test]
    fn content_height_capture_translation_requires_local_absolute_and_fixed_capture() {
        for (root_style, child_style, admitted) in [
            ("position:relative", "position:absolute", true),
            ("transform:translateX(0px)", "position:fixed", true),
            ("", "position:absolute", false),
            ("position:relative", "position:fixed", false),
            ("", "position:sticky", false),
            ("content-visibility:auto", "", false),
            ("content-visibility:hidden", "", false),
        ] {
            let doc = crate::parse_html(&format!(
                "<div id=item style='display:flex;flex-direction:column;{root_style}'>\
                 <div style='height:42px'></div><div style='{child_style};width:50%;height:50%'></div></div>"));
            let mut item = crate::dom::query_selector(&doc.root, "#item").unwrap().clone();
            let engine = LayoutEngine::new();
            engine.layout_box(&mut item, &Constraints::new(320.0, 0.0, 0.0, 16.0, 16.0));
            let _scope = engine.flex_content_height_memo.begin(&engine, &item);
            measure(&engine, &mut item, 320.0);
            let context = ContentHeightMemo::context(&engine, 320.0, 11.0, 47.0, 16.0, 16.0);
            assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &context).is_some(),
                admitted, "{root_style}; {child_style}");
        }
    }

    #[test]
    fn content_height_capture_translation_revokes_dirty_changed_and_progressive_admission() {
        for reason in ["root", "descendant", "capture", "hidden", "progressive", "border"] {
            let engine = LayoutEngine::new();
            let mut item = measurement_item("auto");
            engine.layout_box(&mut item, &Constraints::new(320.0, 0.0, 0.0, 16.0, 16.0));
            let _scope = engine.flex_content_height_memo.begin(&engine, &item);
            measure(&engine, &mut item, 320.0);
            match reason {
                "root" => item.layout.layout_dirty = true,
                "descendant" => item.children[0].layout.layout_dirty = true,
                "capture" => Arc::make_mut(&mut item.children[0].style).box_.position = Position::Absolute,
                "hidden" => Arc::make_mut(&mut item.children[0].style).box_.display = Display::None,
                "progressive" => {},
                "border" => engine.used_border_widths.set(Some((0, [1.0; 4]))),
                _ => unreachable!(),
            }
            let mut context = ContentHeightMemo::context(&engine, 320.0, 11.0, 47.0, 16.0, 16.0);
            if reason == "progressive" { context.lengths[8] = 200.0_f32.to_bits(); }
            assert!(engine.flex_content_height_memo.get(&engine, &item, &context).is_none(), "{reason}");
            if reason == "progressive" {
                let original = ContentHeightMemo::context(&engine, 320.0, 0.0, 0.0, 16.0, 16.0);
                assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &original), Some(42.0),
                    "a different cutoff must not evict the full-geometry context");
                continue;
            }
            assert!(!engine.flex_content_height_memo.0.borrow().as_ref().unwrap()
                .entries[&item.node_id].iter().any(|entry| entry.translation_admitted), "{reason}");
            item.layout.layout_dirty = false;
            item.children[0].layout.layout_dirty = false;
            engine.used_border_widths.set(None);
            assert!(engine.flex_content_height_memo.get(&engine, &item,
                &ContentHeightMemo::context(&engine, 320.0, 11.0, 47.0, 16.0, 16.0)).is_none(),
                "revoked admission must not reappear after clearing {reason}");
        }
    }

    #[test]
    fn content_height_capture_admission_preserves_exact_context_after_root_dirty() {
        for height in ["auto", "150px"] {
            let engine = LayoutEngine::new();
            let mut item = measurement_item(height);
            let _scope = engine.flex_content_height_memo.begin(&engine, &item);
            let expected = measure(&engine, &mut item, 320.0);
            item.layout.layout_dirty = true;
            engine.reset_layout_call_count();
            assert_eq!(measure(&engine, &mut item, 320.0), expected);
            assert_eq!(engine.layout_call_count(), 0,
                "temporary root dirtiness must preserve existing exact-context reuse");
            let context = ContentHeightMemo::context(&engine, 320.0, 0.0, 0.0, 16.0, 16.0);
            let state = engine.flex_content_height_memo.0.borrow();
            let entries = &state.as_ref().unwrap().entries[&item.node_id];
            assert_eq!(entries.len(), 1);
            assert!(entries[0].context == context);
            assert!(!entries[0].translation_admitted);
        }
    }

    #[test]
    fn content_height_memo_keeps_positioned_and_dirty_subtree_contexts_distinct() {
        for position in ["absolute", "fixed", "sticky"] {
            let engine = LayoutEngine::new();
            let doc = crate::parse_html(&format!(
                "<div id=item style='display:flex;flex-direction:column;height:150px'>\
                 <div style='height:42px'></div><div style='position:{position};width:50%;height:50%'></div></div>"));
            let mut item = crate::dom::query_selector(&doc.root, "#item").unwrap().clone();
            let _scope = engine.flex_content_height_memo.begin(&engine, &item);
            measure(&engine, &mut item, 320.0);
            engine.pos_cb.set(Rect::new(10.0, 20.0, 500.0, 400.0));
            engine.fixed_cb.set(Rect::new(30.0, 40.0, 600.0, 500.0));
            engine.reset_layout_call_count();
            measure(&engine, &mut item, 320.0);
            assert!(engine.layout_call_count() > 0, "{position} descendants must retain CB constraints");
        }
        let engine = LayoutEngine::new();
        let mut item = measurement_item("150px");
        let _scope = engine.flex_content_height_memo.begin(&engine, &item);
        measure(&engine, &mut item, 320.0);
        let context = ContentHeightMemo::context(&engine, 320.0, 0.0, 0.0, 16.0, 16.0);
        for changed_index in [0, 1, 2, 3, 4, 5, 6, 7, 8] {
            let mut changed = context.clone();
            changed.lengths[changed_index] = 123.0_f32.to_bits();
            assert!(engine.flex_content_height_memo.get(&engine, &item, &changed).is_none(),
                "sizing/origin/font/viewport/scale/cutoff input {changed_index} must remain in the key");
        }
        item.has_dirty_layout_descendant = true;
        Arc::make_mut(&mut item.children[0].style).box_.position = Position::Absolute;
        assert!(engine.flex_content_height_memo.get(&engine, &item, &context).is_none());
        assert!(!engine.flex_content_height_memo.0.borrow().as_ref().unwrap()
            .positioning_independent.contains(&item.node_id), "dirty descendants revoke the pass classification");
    }

    fn nested_containing_block_pair(html: &str) -> (Document, Document, usize, usize) {
        let mut actual = crate::parse_html(html);
        let mut reference = actual.clone();
        let mut engine = LayoutEngine::new();
        let mut reference_engine = LayoutEngine::new();
        engine.viewport_h = 600.0;
        reference_engine.viewport_h = 600.0;
        reference_engine.flex_content_height_memo.2.set(true);
        engine.layout(&mut actual, 800.0);
        reference_engine.layout(&mut reference, 800.0);
        assert_height_context_geometry_parity(&actual.root, &reference.root);
        (actual, reference, engine.layout_call_count(), reference_engine.layout_call_count())
    }

    #[test]
    fn nested_flex_containing_block_reuse_preserves_text_controls_and_percentage_geometry() {
        for (minimum, extra) in [
            ("auto", ""), ("auto", "direction:rtl"),
            ("auto", "writing-mode:vertical-rl;flex-direction:row"),
            ("20px", ""), ("20px", "direction:rtl"),
            ("20px", "writing-mode:vertical-rl;flex-direction:row"),
        ] {
            let mut content = "<p>Article content with several words that wrap at the available width.</p>\
                <textarea style='field-sizing:content;width:100px'>Several lines of editable content</textarea>\
                <input value='Live value'><img width=40 height=20 style='height:50%'>".to_string();
            for _ in 0..5 { content = format!("<div class=nest>{content}</div>"); }
            let html = format!(
                "<style>body{{margin:0;font:16px/20px monospace}}#shell{{display:flex;flex-direction:column;\
                 position:relative;width:320px;height:400px}}.nest{{display:flex;flex-direction:column;\
                 position:relative;height:150px;min-height:{minimum};max-height:180px;{extra}}}\
                 p{{margin:0}}textarea,input{{font:inherit}}</style><div id=shell>{content}</div>");
            let (_, _, actual, reference) = nested_containing_block_pair(&html);
            assert!(actual <= reference,
                "retained geometry work must not grow: {actual} vs {reference}, min-height:{minimum}, {extra}");
            // Definite height plus an explicit minimum bypasses the content-height
            // queries entirely; that variant checks parity, not a promised gain.
            if minimum == "auto" && extra.is_empty() {
                assert!(actual < reference, "nested positioned flex ancestors must avoid repeated measurement: {actual} vs {reference}");
            }
        }
    }

    #[test]
    fn pass_content_height_memo_invalidates_dirty_descendants_and_style_inputs() {
        let engine = LayoutEngine::new();
        let mut item = measurement_item("150px");
        let _scope = engine.flex_content_height_memo.begin(&engine, &item);
        measure(&engine, &mut item, 320.0);
        Document::walk_all_mut(&mut item, &mut |node| {
            if node.attributes.get("id").is_some_and(|id| id == "leaf") {
                Arc::make_mut(&mut node.style).box_.height = CssLength::Px(74.0);
                node.layout.layout_dirty = true;
            } else { node.has_dirty_layout_descendant = true; }
        });
        engine.reset_layout_call_count();
        assert!((measure(&engine, &mut item, 320.0) - 74.0).abs() < 0.5);
        assert!(engine.layout_call_count() > 0);
        Arc::make_mut(&mut item.style).box_.min_height = CssLength::Px(100.0);
        item.layout.layout_dirty = true;
        engine.reset_layout_call_count();
        assert!((measure(&engine, &mut item, 320.0) - 100.0).abs() < 0.5);
        assert!(engine.layout_call_count() > 0, "same node/context with changed style must miss");
    }

    #[test]
    fn pass_content_height_memo_observes_mutated_descendant_text() {
        let engine = LayoutEngine::new();
        let reference_engine = LayoutEngine::new();
        let doc = crate::parse_html(
            "<style>#item{display:flex;flex-direction:column;height:150px}\
             p{margin:0;font:16px/20px monospace}</style><div id=item><p>short</p></div>"
        );
        let mut item = crate::dom::query_selector(&doc.root, "#item").unwrap().clone();
        let _scope = engine.flex_content_height_memo.begin(&engine, &item);
        let before = measure(&engine, &mut item, 80.0);
        Document::walk_all_mut(&mut item, &mut |node| {
            if node.is_text_node() {
                node.text = "long words ".repeat(40);
                node.layout.layout_dirty = true;
            } else { node.has_dirty_layout_descendant = true; }
        });
        let mut reference = item.clone();
        engine.reset_layout_call_count();
        let actual = measure(&engine, &mut item, 80.0);
        assert!(engine.layout_call_count() > 0, "dirty text must evict the ancestor measurement");
        assert!(actual > before, "updated wrapping must contribute to measured height");
        assert_eq!(actual, measure(&reference_engine, &mut reference, 80.0));
        assert_eq!(geometry(&item), geometry(&reference));
    }

    #[test]
    fn pass_content_height_memo_reduces_nested_percentage_flex_work_with_geometry_parity() {
        let engine = LayoutEngine::new();
        let reference_engine = LayoutEngine::new();
        let mut html = "<div style='height:30px;flex:none'></div>".to_owned();
        for _ in 0..8 {
            html = format!("<div style='display:flex;flex-direction:column;height:100%'>{html}</div>");
        }
        let doc = crate::parse_html(&format!("<section id=item style='display:flex;flex-direction:column;height:150px'>{html}</section>"));
        let mut item = crate::dom::query_selector(&doc.root, "#item").unwrap().clone();
        let mut reference = item.clone();
        let _scope = engine.flex_content_height_memo.begin(&engine, &item);
        assert_eq!(measure(&engine, &mut item, 320.0), measure(&reference_engine, &mut reference, 320.0));
        let constraints = Constraints::new(320.0, 0.0, 0.0, 16.0, 16.0);
        engine.layout_box(&mut item, &constraints);
        reference_engine.layout_box(&mut reference, &constraints);
        assert_eq!(geometry(&item), geometry(&reference));
        assert!(engine.layout_call_count() < reference_engine.layout_call_count(),
            "memo must reduce recursive calls: cached={} reference={}",
            engine.layout_call_count(), reference_engine.layout_call_count());
    }

    #[test]
    fn pass_content_height_memo_separates_sizing_font_query_and_dimension_inputs() {
        let engine = LayoutEngine::new();
        let mut item = measurement_item("150px");
        let _scope = engine.flex_content_height_memo.begin(&engine, &item);
        measure(&engine, &mut item, 320.0);
        for (width, font, root_font) in [(160.0, 16.0, 16.0), (320.0, 20.0, 16.0), (320.0, 16.0, 20.0)] {
            engine.reset_layout_call_count();
            measure_content_height(&engine, &mut item, width, 0.0, 0.0, font, root_font);
            assert!(engine.layout_call_count() > 0, "different sizing/font context must miss");
        }
        engine.query_container_sizes.set(QueryContainerSizes { width: Some(200.0), ..Default::default() });
        engine.reset_layout_call_count();
        measure(&engine, &mut item, 320.0);
        assert!(engine.layout_call_count() > 0, "container units require their current query context");
        let context = ContentHeightMemo::context(&engine, 320.0, 0.0, 0.0, 16.0, 16.0);
        assert!(engine.flex_content_height_memo.get(&engine, &item, &context).is_some());
        item.value_state = Some("changed native value".into());
        assert!(engine.flex_content_height_memo.get(&engine, &item, &context).is_none());
        // Restore native state and then change intrinsic media dimensions.
        item.value_state = None;
        item.tag = "img".into();
        item.image_width = 200;
        item.image_height = 100;
        let dimensions = ContentHeightMemo::dimensions(&engine, &item);
        engine.flex_content_height_memo.insert(&engine, &item, context.clone(), 42.0);
        item.image_height = 80;
        assert_ne!(ContentHeightMemo::dimensions(&engine, &item), dimensions);
        assert!(engine.flex_content_height_memo.get(&engine, &item, &context).is_none());
        let mut changed = context.clone();
        changed.lengths[6] = 900.0_f32.to_bits();
        assert!(engine.flex_content_height_memo.get(&engine, &item, &changed).is_none());
    }

    #[test]
    fn content_height_sources_share_snapshots_scans_and_copies_across_contexts() {
        let engine = LayoutEngine::new();
        let mut item = WebCore::new("div");
        item.node_id = 50_000;
        item.text = "measurement source".repeat(20);
        item.value_state = Some("live value".into());
        item.attributes.insert("data-one", "one");
        item.attributes.insert("data-two", "two");
        item.children.push(WebCore::new("span"));
        let scope = engine.flex_content_height_memo.begin(&engine, &item);
        CONTENT_HEIGHT_ATTRIBUTE_SCANS.with(|count| count.set(0));
        CONTENT_HEIGHT_SOURCE_SNAPSHOTS.with(|count| count.set(0));
        CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.set(0));
        CONTENT_HEIGHT_SOURCE_COPIED_BYTES.with(|count| count.set(0));
        for width in 1..=8 {
            let context = ContentHeightMemo::context(&engine, width as f32, 0.0, 0.0, 16.0, 16.0);
            engine.flex_content_height_memo.insert(&engine, &item, context, width as f32);
        }
        assert_eq!(CONTENT_HEIGHT_SOURCE_SNAPSHOTS.with(|count| count.get()), 1);
        assert_eq!(CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.get()), 7);
        assert_eq!(CONTENT_HEIGHT_ATTRIBUTE_SCANS.with(|count| count.get()), 2);
        assert_eq!(CONTENT_HEIGHT_SOURCE_COPIED_BYTES.with(|count| count.get()),
            item.tag.len() + item.text.len() + item.value_state.as_ref().unwrap().len()
                + item.children.len() * std::mem::size_of::<u32>());
        let weak = {
            let state = engine.flex_content_height_memo.0.borrow();
            let state = state.as_ref().unwrap();
            let entries = &state.entries[&item.node_id];
            assert_eq!(state.count, MAX_CONTENT_HEIGHT_CONTEXTS);
            assert_eq!(entries.iter().map(|entry| entry.height).collect::<Vec<_>>(), vec![5.0, 6.0, 7.0, 8.0]);
            assert!(entries.iter().all(|entry| Arc::ptr_eq(&entry.source, &entries[0].source)));
            Arc::downgrade(&entries[0].source)
        };
        let retained = ContentHeightMemo::context(&engine, 8.0, 0.0, 0.0, 16.0, 16.0);
        CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.set(0));
        assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &retained), Some(8.0));
        assert_eq!(CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.get()), 1);
        let evicted = ContentHeightMemo::context(&engine, 1.0, 0.0, 0.0, 16.0, 16.0);
        assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &evicted), None);
        drop(scope);
        assert!(weak.upgrade().is_none(), "pass exit releases shared source inputs");
    }

    #[test]
    fn content_height_sources_preserve_versions_rejections_and_dirty_eviction() {
        let engine = LayoutEngine::new();
        let mut item = WebCore::new("div");
        item.node_id = 50_000;
        item.text = "original".into();
        item.attributes.insert("data-source", "original");
        let _scope = engine.flex_content_height_memo.begin(&engine, &item);
        let contexts: Vec<_> = (1..=4).map(|width|
            ContentHeightMemo::context(&engine, width as f32, 0.0, 0.0, 16.0, 16.0)).collect();
        CONTENT_HEIGHT_SOURCE_SNAPSHOTS.with(|count| count.set(0));
        engine.flex_content_height_memo.insert(&engine, &item, contexts[0].clone(), 11.0);
        engine.flex_content_height_memo.insert(&engine, &item, contexts[1].clone(), 12.0);
        let mut changed = item.clone();
        changed.text = "changed".into();
        CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.set(0));
        engine.flex_content_height_memo.insert(&engine, &changed, contexts[2].clone(), 23.0);
        assert_eq!(CONTENT_HEIGHT_SOURCE_VALIDATIONS.with(|count| count.get()), 1,
            "a mismatching shared source is checked once, not once per context");
        assert_eq!(engine.flex_content_height_memo.get(&engine, &changed, &contexts[0]), None);
        assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &contexts[0]), Some(11.0));
        engine.flex_content_height_memo.insert(&engine, &item, contexts[3].clone(), 14.0);
        assert_eq!(CONTENT_HEIGHT_SOURCE_SNAPSHOTS.with(|count| count.get()), 2);
        {
            let state = engine.flex_content_height_memo.0.borrow();
            let entries = &state.as_ref().unwrap().entries[&item.node_id];
            assert!(Arc::ptr_eq(&entries[0].source, &entries[1].source));
            assert!(Arc::ptr_eq(&entries[0].source, &entries[3].source));
            assert!(!Arc::ptr_eq(&entries[0].source, &entries[2].source));
        }
        let mut oversized = item.clone();
        oversized.text = "x".repeat(MAX_CONTENT_HEIGHT_INPUT_BYTES + 1);
        engine.flex_content_height_memo.insert(&engine, &oversized, contexts[0].clone(), 99.0);
        assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &contexts[0]), Some(11.0));
        assert_eq!(engine.flex_content_height_memo.get(&engine, &changed, &contexts[2]), Some(23.0));
        assert_eq!(CONTENT_HEIGHT_SOURCE_SNAPSHOTS.with(|count| count.get()), 2);
        item.has_dirty_layout_descendant = true;
        assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &contexts[0]), None);
        let state = engine.flex_content_height_memo.0.borrow();
        let state = state.as_ref().unwrap();
        assert_eq!(state.count, 0);
        assert!(!state.entries.contains_key(&item.node_id));
        assert!(!state.positioning_independent.contains(&item.node_id));
    }

    #[test]
    fn content_height_shared_sources_validate_every_existing_input() {
        let engine = LayoutEngine::new();
        let mut item = WebCore::new("img");
        item.node_id = 50_000;
        item.text = "source".into();
        item.attributes.insert("data-source", "original");
        item.children.push(WebCore::new("span"));
        let _scope = engine.flex_content_height_memo.begin(&engine, &item);
        let context = ContentHeightMemo::context(&engine, 320.0, 0.0, 0.0, 16.0, 16.0);
        engine.flex_content_height_memo.insert(&engine, &item, context.clone(), 42.0);
        for input in ["tag", "style", "attributes", "text", "value", "checked", "selected",
            "dirty-checked", "dirty-selected", "dirty-value", "dimensions", "children"] {
            let mut changed = item.clone();
            match input {
                "tag" => changed.tag = "video".into(),
                "style" => Arc::make_mut(&mut changed.style).box_.min_height = CssLength::Px(10.0),
                "attributes" => { changed.attributes.insert("data-source", "changed"); },
                "text" => changed.text.push('!'),
                "value" => changed.value_state = Some("changed".into()),
                "checked" => changed.checkedness = !changed.checkedness,
                "selected" => changed.selectedness = !changed.selectedness,
                "dirty-checked" => changed.dirty_checked = !changed.dirty_checked,
                "dirty-selected" => changed.dirty_selectedness = !changed.dirty_selectedness,
                "dirty-value" => changed.dirty_value = !changed.dirty_value,
                "dimensions" => { changed.image_width = 80; changed.image_height = 40; },
                "children" => changed.children[0].node_id = 999_999,
                _ => unreachable!(),
            }
            assert_eq!(engine.flex_content_height_memo.get(&engine, &changed, &context), None, "{input}");
            assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &context), Some(42.0));
        }
        let mut same_style = item.clone();
        same_style.style = Arc::new((*item.style).clone());
        assert_eq!(engine.flex_content_height_memo.get(&engine, &same_style, &context), Some(42.0),
            "equal styles remain reusable even without Arc identity");
    }

    #[test]
    fn content_height_shared_sources_preserve_cold_and_final_geometry() {
        let html = "<style>body{margin:0;font:16px/20px monospace}#host,.nest{display:flex;flex-direction:column}\
            #host{width:320px;height:400px}.nest{height:150px;min-height:auto;max-height:180px}\
            p{margin:0}input,textarea{font:inherit}</style><div id=host><div class=nest><div class=nest>\
            <p>Wrapping content across several nested flex containers</p><input value='live value'>\
            <textarea style='field-sizing:content;width:100px'>Several lines of editable content</textarea>\
            <img width=80 height=40 style='height:50%'></div></div></div>";
        let (actual, reference) = full_geometry_pair(html, "");
        assert_eq!(geometry(&actual.root), geometry(&reference.root));
        assert_height_context_geometry_parity(&actual.root, &reference.root);
        let engine = LayoutEngine::new();
        let reference_engine = LayoutEngine::new();
        reference_engine.flex_content_height_memo.1.set(true);
        let mut item = measurement_item("150px");
        let mut reference = item.clone();
        let _scope = engine.flex_content_height_memo.begin(&engine, &item);
        for width in [320.0, 200.0, 150.0, 200.0, 320.0] {
            assert_eq!(measure(&engine, &mut item, width), measure(&reference_engine, &mut reference, width));
            let mut final_constraints = Constraints::new(width, 7.0, 11.0, 16.0, 16.0);
            final_constraints.forced_height = Some(120.0);
            engine.layout_box(&mut item, &final_constraints);
            reference_engine.layout_box(&mut reference, &final_constraints);
            assert_height_context_geometry_parity(&item, &reference);
        }
    }

    #[test]
    fn pass_content_height_memo_is_bounded_and_excludes_components_and_subgrids() {
        let mut engine = LayoutEngine::new();
        engine.component_registry.register("widget", Arc::new(|_, _| (30.0, 20.0)), Arc::new(|_, _, _, _, _, _, _| {}));
        let doc = crate::parse_html("<div id=ordinary></div><div id=host><widget></widget></div><div id=subgrid></div>");
        let ordinary = crate::dom::query_selector(&doc.root, "#ordinary").unwrap().clone();
        let host = crate::dom::query_selector(&doc.root, "#host").unwrap();
        let mut subgrid = crate::dom::query_selector(&doc.root, "#subgrid").unwrap().clone();
        Arc::make_mut(&mut subgrid.style).layout.subgrid_rows = true;
        let mut root = doc.root.clone();
        Document::walk_all_mut(&mut root, &mut |node| {
            if node.node_id == subgrid.node_id { node.style = subgrid.style.clone(); }
        });
        let scope = engine.flex_content_height_memo.begin(&engine, &root);
        {
            let state = engine.flex_content_height_memo.0.borrow();
            let eligible = &state.as_ref().unwrap().eligible;
            assert!(eligible.contains(&ordinary.node_id));
            assert!(!eligible.contains(&host.node_id) && !eligible.contains(&subgrid.node_id));
        }
        for width in 1..20 {
            let context = ContentHeightMemo::context(&engine, width as f32, 0.0, 0.0, 16.0, 16.0);
            engine.flex_content_height_memo.insert(&engine, &ordinary, context, 1.0);
        }
        {
            let state = engine.flex_content_height_memo.0.borrow();
            let state = state.as_ref().unwrap();
            assert!(state.count <= MAX_CONTENT_HEIGHT_MEMO_ENTRIES);
            assert_eq!(state.entries[&ordinary.node_id].len(), MAX_CONTENT_HEIGHT_CONTEXTS);
        }
        drop(scope);
        assert!(engine.flex_content_height_memo.0.borrow().is_none(), "pass exit must release stored inputs");
    }

    #[test]
    fn pass_content_height_memo_rejections_skip_attribute_scans_and_preserve_entries() {
        let engine = LayoutEngine::new();
        let mut item = WebCore::new("div");
        item.node_id = 50_000;
        item.attributes.insert("data-payload", "unchanged");
        let _scope = engine.flex_content_height_memo.begin(&engine, &item);
        let context = ContentHeightMemo::context(&engine, 320.0, 0.0, 0.0, 16.0, 16.0);
        engine.flex_content_height_memo.insert(&engine, &item, context.clone(), 42.0);

        for reason in ["ineligible", "nonfinite", "children", "layout-dirty", "style-dirty", "input-bytes"] {
            let mut rejected = item.clone();
            let mut height = 74.0;
            match reason {
                "ineligible" => rejected.node_id = 0,
                "nonfinite" => height = f32::NAN,
                "children" => rejected.children = vec![WebCore::new("div"); 1025],
                "layout-dirty" => rejected.has_dirty_layout_descendant = true,
                "style-dirty" => rejected.has_dirty_descendant = true,
                "input-bytes" => rejected.text = "x".repeat(MAX_CONTENT_HEIGHT_INPUT_BYTES + 1),
                _ => unreachable!(),
            }
            CONTENT_HEIGHT_ATTRIBUTE_SCANS.with(|count| count.set(0));
            engine.flex_content_height_memo.insert(&engine, &rejected, context.clone(), height);
            assert_eq!(CONTENT_HEIGHT_ATTRIBUTE_SCANS.with(|count| count.get()),
                usize::from(reason == "input-bytes"), "{reason}");
            let state = engine.flex_content_height_memo.0.borrow();
            let state = state.as_ref().unwrap();
            assert_eq!(state.count, 1, "{reason}: rejection must not evict an existing entry");
            assert_eq!(state.entries[&item.node_id][0].height, 42.0, "{reason}");
        }
        assert_eq!(engine.flex_content_height_memo.get(&engine, &item, &context), Some(42.0));
    }

    #[test]
    fn rejected_content_height_memo_admission_preserves_nested_flex_geometry() {
        let html = format!(
            "<style>#host{{display:flex;flex-direction:column;width:320px}}\
             #item{{display:flex;flex-direction:column;height:150px}}\
             #nested{{display:flex;flex-direction:column}}\
             #leaf{{height:42px;flex:none}}</style>\
             <div id=host><div id=item data-payload='{}'>\
             <div id=nested><div id=leaf></div></div></div></div>",
            "x".repeat(MAX_CONTENT_HEIGHT_INPUT_BYTES + 1));
        let (actual, reference) = full_geometry_pair(&html, "");
        assert_eq!(geometry(&actual.root), geometry(&reference.root));
        for selector in ["#host", "#item", "#nested", "#leaf"] {
            let actual = crate::dom::query_selector(&actual.root, selector).unwrap();
            let reference = crate::dom::query_selector(&reference.root, selector).unwrap();
            assert_eq!(actual.layout.scroll_width, reference.layout.scroll_width, "{selector}");
            assert_eq!(actual.layout.scroll_height, reference.layout.scroll_height, "{selector}");
            assert_eq!(actual.style.as_ref(), reference.style.as_ref(), "{selector}");
        }
    }

    #[test]
    fn pass_content_height_memo_bounds_keys_after_capacity_is_reached() {
        let engine = LayoutEngine::new();
        let mut root = WebCore::new("div");
        root.node_id = 50_000;
        for index in 0..MAX_CONTENT_HEIGHT_MEMO_ENTRIES + 32 {
            let mut child = WebCore::new("div");
            child.node_id = index as u32 + 1;
            child.attributes.insert("data-payload", "unchanged");
            root.children.push(child);
        }
        let _scope = engine.flex_content_height_memo.begin(&engine, &root);
        let context = ContentHeightMemo::context(&engine, 320.0, 0.0, 0.0, 16.0, 16.0);
        CONTENT_HEIGHT_ATTRIBUTE_SCANS.with(|count| count.set(0));
        for child in &root.children {
            engine.flex_content_height_memo.insert(&engine, child, context.clone(), 42.0);
        }
        assert_eq!(CONTENT_HEIGHT_ATTRIBUTE_SCANS.with(|count| count.get()),
            MAX_CONTENT_HEIGHT_MEMO_ENTRIES, "new keys at capacity must skip attribute scans");
        // Capacity must still allow replacing an admitted key.
        engine.flex_content_height_memo.insert(&engine, &root.children[0], context, 74.0);
        assert_eq!(CONTENT_HEIGHT_ATTRIBUTE_SCANS.with(|count| count.get()),
            MAX_CONTENT_HEIGHT_MEMO_ENTRIES, "replacement reuses its admitted source byte bound");
        let state = engine.flex_content_height_memo.0.borrow();
        let state = state.as_ref().unwrap();
        assert_eq!(state.count, MAX_CONTENT_HEIGHT_MEMO_ENTRIES);
        assert_eq!(state.entries.len(), MAX_CONTENT_HEIGHT_MEMO_ENTRIES);
        assert!(state.entries.values().all(|entries| !entries.is_empty()));
        assert_eq!(state.entries[&root.children[0].node_id][0].height, 74.0);
        assert!(state.eligible.contains(&root.node_id));
    }

    #[test]
    fn row_flex_fit_content_subtracts_item_edges_from_available_width() {
        for padding in [0, 5] {
            let doc = layout(&format!(
                "<style>body{{margin:0}}#row{{display:flex;width:800px}}\
                 #title{{flex:0 0 auto;width:fit-content;margin:0 15px;padding:0 {padding}px}}</style>\
                 <div id=row><div id=title>{}</div></div>", "cloud services ".repeat(100)
            ));
            let title = crate::dom::query_selector(&doc.root, "#title").unwrap();
            assert!((title.layout.content_rect.w - (770.0 - 2.0 * padding as f32)).abs() < 0.5,
                "fit-content must use the space remaining after margins/padding: {:?}", title.layout.content_rect);
            assert!((title.layout.margin_rect.w - 800.0).abs() < 0.5);
        }
    }

    #[test]
    fn repeated_auto_height_measurement_reuses_constraint_cache_with_geometry_parity() {
        let engine = LayoutEngine::new();
        let reference_engine = LayoutEngine::new();
        let mut item = measurement_item("auto");
        let mut reference = item.clone();
        assert!((measure(&engine, &mut item, 320.0) - 42.0).abs() < 0.5);
        let initial_calls = engine.layout_call_count();
        assert!(initial_calls > 1, "fixture must include recursive layout");
        for _ in 0..4 {
            // Reference retains the old forced-invalidation behavior.
            reference.layout.layout_dirty = true;
            reference.has_dirty_layout_descendant = true;
            let expected = measure(&reference_engine, &mut reference, 320.0);
            engine.reset_layout_call_count();
            assert_eq!(measure(&engine, &mut item, 320.0), expected);
            assert_eq!(geometry(&item), geometry(&reference));
            assert_eq!(engine.layout_call_count(), 1,
                "identical auto-height measurement must not traverse descendants");
            assert!(!item.layout.layout_dirty && !item.has_dirty_layout_descendant);
        }
    }

    #[test]
    fn auto_height_measurement_observes_dirty_descendants_and_width_changes() {
        let engine = LayoutEngine::new();
        let mut item = measurement_item("auto");
        measure(&engine, &mut item, 320.0);
        Document::walk_all_mut(&mut item, &mut |node| {
            if node.attributes.get("id").is_some_and(|id| id == "leaf") {
                std::sync::Arc::make_mut(&mut node.style).box_.height = CssLength::Px(74.0);
                node.layout.layout_dirty = true;
            } else {
                node.has_dirty_layout_descendant = true;
            }
        });
        engine.reset_layout_call_count();
        assert!((measure(&engine, &mut item, 320.0) - 74.0).abs() < 0.5);
        assert!(engine.layout_call_count() > 1, "real descendant invalidation must propagate");
        engine.reset_layout_call_count();
        assert!((measure(&engine, &mut item, 160.0) - 74.0).abs() < 0.5);
        assert!((item.layout.content_rect.w - 160.0).abs() < 0.5);
        assert!(engine.layout_call_count() > 1, "changed constraints must not hit the old cache");
    }

    #[test]
    fn content_measurement_restores_explicit_height_and_relayouts_forced_percentage_children() {
        let engine = LayoutEngine::new();
        let mut explicit = measurement_item("150px");
        assert!((measure(&engine, &mut explicit, 320.0) - 42.0).abs() < 0.5);
        assert_eq!(explicit.style.box_.height, CssLength::Px(150.0));
        assert!(explicit.layout.layout_dirty, "restored height must invalidate measurement");
        engine.layout_box(&mut explicit, &Constraints::new(320.0, 0.0, 0.0, 16.0, 16.0));
        assert!((explicit.layout.content_rect.h - 150.0).abs() < 0.5);

        let doc = crate::parse_html(
            "<style>#item{display:flex;flex-direction:column}#percent{height:100%;flex:none}\
             #leaf{height:42px}</style><div id=item><div id=percent><div id=leaf></div></div></div>"
        );
        let mut item = crate::dom::query_selector(&doc.root, "#item").unwrap().clone();
        assert!((measure(&engine, &mut item, 320.0) - 42.0).abs() < 0.5);
        let mut forced = Constraints::new(320.0, 0.0, 0.0, 16.0, 16.0);
        forced.forced_height = Some(120.0);
        engine.layout_box(&mut item, &forced);
        assert!((item.layout.content_rect.h - 120.0).abs() < 0.5);
        assert!((crate::dom::query_selector(&item, "#percent").unwrap()
            .layout.content_rect.h - 120.0).abs() < 0.5,
            "forced height must establish the descendant percentage basis");
        assert!((measure(&engine, &mut item, 320.0) - 42.0).abs() < 0.5,
            "returning to indefinite measurement must discard the forced percentage basis");
    }

    #[test]
    fn column_indefinite_percentage_height_uses_content_not_zero_or_min_height() {
        for min_height in [0, 300] {
            for height in ["100%", "calc(50% + 10px)"] {
                let doc = layout(&format!(
                    "<style>body{{margin:0}}#card{{display:flex;flex-direction:column;\
                     width:320px;min-height:{min_height}px}}\
                     #link{{display:flex;flex-direction:column;height:{height};overflow:hidden}}\
                     #content{{height:42px;flex:none}}</style>\
                     <div id=card><a id=link><div id=content></div></a></div>"
                ));
                assert!((rect(&doc, "#link").h - 42.0).abs() < 0.5,
                    "indefinite {height} must use content, not min-height {min_height}");
                assert!((rect(&doc, "#card").h - 42.0_f32.max(min_height as f32)).abs() < 0.5);
            }
        }
    }

    #[test]
    fn column_percentage_height_resolves_against_grid_provided_height() {
        for (height, expected) in [("100%", 240.0), ("50%", 120.0)] {
            let doc = layout(&format!(
                "<style>body{{margin:0}}#grid{{display:grid;width:320px;\
                 grid-template-columns:320px;grid-template-rows:240px}}\
                 #card{{display:flex;flex-direction:column}}\
                 #link{{display:flex;flex-direction:column;height:{height};overflow:hidden}}\
                 #content{{height:42px;flex:none}}</style>\
                 <div id=grid><div id=card><a id=link><div id=content></div></a></div></div>"
            ));
            assert!((rect(&doc, "#card").h - 240.0).abs() < 0.5);
            assert!((rect(&doc, "#link").h - expected).abs() < 0.5,
                "{height} must use the definite grid-stretched card height");
        }
    }

    #[test]
    fn column_indefinite_percentage_card_preserves_media_and_content() {
        let doc = layout(
            "<style>body{margin:0}#card{display:flex;flex-direction:column;\
             width:320px;min-height:300px}#link{display:flex;flex-direction:column;\
             height:100%;overflow:hidden}#media{position:relative;aspect-ratio:16/9;overflow:hidden}\
             #image{position:absolute;inset:0;width:100%;height:100%}\
             #content{display:flex;flex-direction:column;flex:1;padding:24px}\
             #copy{height:48px;flex:none}</style>\
             <div id=card><a id=link><div id=media><svg id=image viewBox='0 0 16 9'>\
             <rect width=16 height=9 /></svg></div><div id=content><div id=copy></div></div></a></div>"
        );
        let link = rect(&doc, "#link");
        let media = rect(&doc, "#media");
        let image = rect(&doc, "#image");
        let copy = rect(&doc, "#copy");
        assert!((media.h - 180.0).abs() < 0.5, "media ratio must survive flex sizing: {media:?}");
        assert!((image.h - media.h).abs() < 0.5 && (image.w - media.w).abs() < 0.5);
        assert!(link.h >= 276.0 - 0.5, "link must include media plus padded content: {link:?}");
        assert!(copy.y + copy.h <= link.y + link.h + 0.5, "copy must not be clipped by its link");
    }

    #[test]
    fn centered_column_ratio_only_svgs_keep_resolved_main_size() {
        for (width, height, viewbox, expected_w, expected_h) in [
            (55, "auto", "0 0 109 64", 55.0, 55.0 * 64.0 / 109.0),
            (16, "16px", "0 0 16 16", 16.0, 16.0),
            (16, "16px", "0 0 32 32", 16.0, 16.0),
            (40, "10px", "0 0 2 1", 20.0, 10.0),
        ] {
            let doc = layout(&format!(
                "<style>body{{margin:0}}#icon{{display:flex;flex-direction:column;\
                 align-items:center;justify-content:center;width:{width}px;height:{height}}}\
                 svg{{overflow:hidden}}</style><div id=icon><svg id=svg viewBox='{viewbox}'>\
                 <rect width=2 height=1 /></svg></div>"
            ));
            let icon = rect(&doc, "#icon");
            let svg = rect(&doc, "#svg");
            assert!((svg.w - expected_w).abs() < 0.5 && (svg.h - expected_h).abs() < 0.5,
                "ratio-only SVG ({viewbox}) must use its resolved flex height: {svg:?}");
            assert!((svg.x - icon.x - (icon.w - svg.w) / 2.0).abs() < 0.5);
        }
    }

    #[test]
    fn centered_column_svg_with_natural_dimensions_still_shrink_wraps() {
        let doc = layout(
            "<style>body{margin:0}#icon{display:flex;flex-direction:column;\
             align-items:center;width:55px}</style>\
             <div id=icon><svg id=svg width=10 height=5 viewBox='0 0 2 1'>\
             <rect width=2 height=1 /></svg></div>"
        );
        let icon = rect(&doc, "#icon");
        let svg = rect(&doc, "#svg");
        assert!((svg.w - 10.0).abs() < 0.5 && (svg.h - 5.0).abs() < 0.5);
        assert!((svg.x - icon.x - 22.5).abs() < 0.5);
    }

    #[test]
    fn flex_wrapping_counts_fractional_outer_margins_on_both_axes() {
        for axis in ["row", "row-reverse", "column", "column-reverse"] {
            let row = axis.starts_with("row");
            for direction in ["ltr", "rtl"] {
                for wrap in ["wrap", "wrap-reverse"] {
                    for margin in [-0.25, 0.0, 0.25, 15.0] {
                        let margins = if row { format!("0 {margin}px") }
                            else { format!("{margin}px 0") };
                        let size = if row { "width:100px" } else { "height:100px" };
                        let doc = layout(&format!(
                            "<style>body{{margin:0}}#host{{display:flex;flex-direction:{axis};\
                             flex-wrap:{wrap};direction:{direction};align-items:start;{size}}}\
                             .item{{flex:0 0 50px;min-width:0;min-height:0;width:20px;height:20px}}\
                             #second{{margin:{margins}}}</style>\
                             <div id=host><div id=first class=item></div><div id=second class=item></div></div>"
                        ));
                        let first = rect(&doc, "#first");
                        let second = rect(&doc, "#second");
                        let same_line = if row { first.y == second.y } else { first.x == second.x };
                        assert_eq!(same_line, margin <= 0.0,
                            "{axis}/{direction}/{wrap}/{margin}: outer sizes determine line membership");
                    }
                }
            }
        }
    }

    #[test]
    fn flex_wrapping_uses_hypothetical_margin_boxes_before_shrinking() {
        let doc = layout(
            "<style>body{margin:0}#host{display:flex;flex-wrap:wrap;width:922px}\
             #hero{flex:1 1 calc(66.66% - 15px);min-width:calc(66.66% - 15px);\
             max-width:calc(66.66% - 15px);margin-right:30px;height:60px}\
             .card{flex:1 1 calc(33.33% - 15px);min-width:calc(33.33% - 15px);\
             margin-right:15px;height:20px}</style>\
             <div id=host><div id=hero></div><div id=second class=card></div>\
             <div id=third class=card></div><div id=fourth class=card></div></div>"
        );
        let hero = rect(&doc, "#hero");
        let second = rect(&doc, "#second");
        let third = rect(&doc, "#third");
        let fourth = rect(&doc, "#fourth");
        assert_eq!(second.x, hero.x);
        assert_eq!(second.y, hero.bottom());
        assert_eq!(third.y, second.y);
        assert_eq!(fourth.y, second.y);
    }
}
