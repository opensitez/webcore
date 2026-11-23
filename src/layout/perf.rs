//! Performance instrumentation for the layout engine.
//!
//! Measures time spent in each phase of the rendering pipeline.
//! Enable with `LayoutEngine::enable_perf_tracking()`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Performance counters for one layout pass.
#[derive(Clone, Debug, Default)]
pub struct PerfCounters {
    /// Total cascade time.
    pub cascade_ms: f32,
    /// Total layout time (includes all sub-phases).
    pub layout_ms: f32,
    /// Display list build time.
    pub display_list_ms: f32,
    /// Display list replay (paint) time.
    pub paint_ms: f32,
    /// Number of layout_box calls.
    pub layout_calls: u32,
    /// Number of layout_box calls skipped (cache hit).
    pub layout_skipped: u32,
    /// Number of intrinsic_sizes calls.
    pub intrinsic_calls: u32,
    /// Number of text measurements.
    pub text_measure_calls: u32,
    /// Number of text measurement cache hits.
    pub text_cache_hits: u32,
    /// Number of DOM nodes.
    pub node_count: u32,
    /// Number of CSS rules.
    pub rule_count: u32,
    /// Peak layout recursion depth.
    pub max_depth: u32,
}

impl PerfCounters {
    /// Format as a human-readable summary.
    pub fn summary(&self) -> String {
        let total = self.cascade_ms + self.layout_ms + self.display_list_ms + self.paint_ms;
        let cache_rate = if self.layout_calls + self.layout_skipped > 0 {
            self.layout_skipped as f32 / (self.layout_calls + self.layout_skipped) as f32 * 100.0
        } else {
            0.0
        };
        let text_cache_rate = if self.text_measure_calls > 0 {
            self.text_cache_hits as f32 / self.text_measure_calls as f32 * 100.0
        } else {
            0.0
        };
        format!(
            "Total: {:.1}ms | Cascade: {:.1}ms | Layout: {:.1}ms | DL: {:.1}ms | Paint: {:.1}ms\n\
             Nodes: {} | Rules: {} | Depth: {}\n\
             Layout calls: {} (skipped: {} = {:.0}%)\n\
             Text measurements: {} (cache: {:.0}%)",
            total,
            self.cascade_ms,
            self.layout_ms,
            self.display_list_ms,
            self.paint_ms,
            self.node_count,
            self.rule_count,
            self.max_depth,
            self.layout_calls,
            self.layout_skipped,
            cache_rate,
            self.text_measure_calls,
            text_cache_rate,
        )
    }

    /// Is this frame within the 16ms budget (60fps)?
    pub fn within_budget(&self) -> bool {
        self.cascade_ms + self.layout_ms + self.display_list_ms + self.paint_ms < 16.0
    }

    /// Total frame time in ms.
    pub fn total_ms(&self) -> f32 {
        self.cascade_ms + self.layout_ms + self.display_list_ms + self.paint_ms
    }
}

// Thread-local perf tracking state. A `//` comment, not `///`: a doc comment
// on a macro invocation is silently dropped, which is what the warning says.
thread_local! {
    static PERF_ENABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PERF: RefCell<PerfState> = RefCell::new(PerfState::default());
    static HOT_NODES: RefCell<HashMap<(&'static str, u32), HotNode>> = RefCell::new(HashMap::new());
    static SELF_SPANS: RefCell<SelfSpanStack> = RefCell::new(SelfSpanStack::default());
    static SELF_HOT_NODES: RefCell<HashMap<(u64, &'static str, u32), HotNode>> = RefCell::new(HashMap::new());
}

const MAX_SELF_SPANS: usize = 2048;
static LAYOUT_SELF_ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

fn layout_self_enabled() -> bool {
    *LAYOUT_SELF_ENABLED.get_or_init(|| std::env::var_os("WEBCORE_PROFILE_LAYOUT_SELF")
        .as_deref() == Some(std::ffi::OsStr::new("1")))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct SelfSpanToken { epoch: u64, id: u64 }

struct SelfSpanFrame {
    token: SelfSpanToken,
    children: Duration,
    valid: bool,
}

#[derive(Default)]
struct SelfSpanStack {
    frames: Vec<SelfSpanFrame>,
    next_id: u64,
}

impl SelfSpanStack {
    fn enter(&mut self, epoch: u64) -> Option<SelfSpanToken> {
        if self.frames.last().is_some_and(|frame| frame.token.epoch != epoch) {
            self.frames.clear();
        }
        if self.frames.len() >= MAX_SELF_SPANS {
            for frame in &mut self.frames { frame.valid = false; }
            return None;
        }
        let Some(id) = self.next_id.checked_add(1) else {
            self.frames.clear();
            return None;
        };
        self.next_id = id;
        let token = SelfSpanToken { epoch, id };
        self.frames.push(SelfSpanFrame { token, children: Duration::ZERO, valid: true });
        Some(token)
    }

    fn finish(&mut self, token: SelfSpanToken, elapsed: Duration) -> Option<Duration> {
        let last = self.frames.last()?;
        // A retired old-epoch guard must not damage a new request's stack.
        if last.token.epoch != token.epoch { return None; }
        if last.token != token {
            self.frames.clear();
            return None;
        }
        let frame = self.frames.pop()?;
        let exclusive = frame.valid.then(|| elapsed.checked_sub(frame.children)).flatten();
        if frame.valid && exclusive.is_none() {
            for frame in &mut self.frames { frame.valid = false; }
        }
        if let Some(parent) = self.frames.last_mut() {
            parent.children = parent.children.saturating_add(elapsed);
        }
        exclusive
    }
}

fn start_self_span_with(enabled: bool, epoch: impl FnOnce() -> u64,
    enter: impl FnOnce(u64) -> Option<SelfSpanToken>) -> Option<SelfSpanToken> {
    if !enabled { return None; }
    enter(epoch())
}

struct HotNode {
    calls: u32,
    total: Duration,
    max: Duration,
}

impl HotNode {
    fn add(&mut self, elapsed: Duration) {
        self.calls += 1;
        self.total += elapsed;
        self.max = self.max.max(elapsed);
    }
}

fn ranked_self_nodes(nodes: HashMap<(u64, &'static str, u32), HotNode>, epoch: u64)
    -> Vec<((u64, &'static str, u32), HotNode)> {
    let mut entries: Vec<_> = nodes.into_iter()
        .filter(|((source_epoch, _, _), _)| *source_epoch == epoch).collect();
    entries.sort_unstable_by_key(|(_, node)| std::cmp::Reverse(node.total));
    entries.truncate(20);
    entries
}

pub struct LayoutNodeSpan {
    kind: &'static str,
    node_id: u32,
    started: Option<Instant>,
    self_token: Option<SelfSpanToken>,
}

impl LayoutNodeSpan {
    pub fn child_span(&self, kind: &'static str, node_id: u32) -> Self {
        self.child_span_with(kind, node_id, node_span)
    }

    fn child_span_with(&self, kind: &'static str, node_id: u32,
        start: impl FnOnce(&'static str, u32) -> Self) -> Self {
        if self.started.is_none() {
            return Self { kind, node_id, started: None, self_token: None };
        }
        start(kind, node_id)
    }

    /// Record inclusive elapsed context only for an existing self-profiled span.
    pub fn record_slow_context(&self, threshold: Duration, kind: &'static str,
        context: impl FnOnce() -> String) {
        self.record_slow_context_with(threshold, kind, context, |started| started.elapsed(),
            |epoch, kind, context, elapsed| {
                crate::profile::record_resource_for(epoch, kind, context, "slow-context", 0, elapsed);
            });
    }

    fn record_slow_context_with(&self, threshold: Duration, kind: &'static str,
        context: impl FnOnce() -> String, elapsed: impl FnOnce(Instant) -> Duration,
        record: impl FnOnce(u64, &'static str, &str, Duration)) {
        let (Some(started), Some(token)) = (self.started, self.self_token) else { return; };
        let elapsed = elapsed(started);
        if elapsed < threshold { return; }
        record(token.epoch, kind, &context(), elapsed);
    }
}

pub fn node_span(kind: &'static str, node_id: u32) -> LayoutNodeSpan {
    let started = crate::profile::is_enabled().then(Instant::now);
    let self_token = start_self_span_with(started.is_some() && layout_self_enabled(),
        crate::profile::epoch, |epoch| SELF_SPANS.with(|stack| stack.borrow_mut().enter(epoch)));
    LayoutNodeSpan {
        kind,
        node_id,
        started,
        self_token,
    }
}

impl Drop for LayoutNodeSpan {
    fn drop(&mut self) {
        let Some(started) = self.started else { return };
        let elapsed = started.elapsed();
        HOT_NODES.with(|nodes| {
            let mut nodes = nodes.borrow_mut();
            let entry = nodes
                .entry((self.kind, self.node_id))
                .or_insert_with(|| HotNode {
                    calls: 0,
                    total: Duration::ZERO,
                    max: Duration::ZERO,
                });
            entry.add(elapsed);
        });
        if let Some(token) = self.self_token
            && let Some(exclusive) = SELF_SPANS.with(|stack| stack.borrow_mut().finish(token, elapsed))
        {
            SELF_HOT_NODES.with(|nodes| {
                nodes.borrow_mut().entry((token.epoch, self.kind, self.node_id))
                    .or_insert_with(|| HotNode { calls: 0, total: Duration::ZERO, max: Duration::ZERO })
                    .add(exclusive);
            });
        }
    }
}

pub fn flush_hot_nodes() {
    if !crate::profile::is_enabled() {
        return;
    }
    let epoch = crate::profile::epoch();
    HOT_NODES.with(|nodes| {
        let mut entries: Vec<_> = std::mem::take(&mut *nodes.borrow_mut())
            .into_iter()
            .collect();
        entries.sort_unstable_by_key(|(_, node)| std::cmp::Reverse(node.total));
        for ((kind, id), node) in entries.into_iter().take(20) {
            let label = format!(
                "node:{id} calls:{} max:{:.1}ms",
                node.calls,
                node.max.as_secs_f64() * 1000.0
            );
            crate::profile::record_resource_for(epoch, kind, &label, "inclusive", 0, node.total);
        }
    });
    if layout_self_enabled() {
        SELF_HOT_NODES.with(|nodes| {
            let entries = ranked_self_nodes(std::mem::take(&mut *nodes.borrow_mut()), epoch);
            for ((source_epoch, kind, id), node) in entries {
                let label = format!("node:{id} calls:{} max:{:.1}ms", node.calls, node.max.as_secs_f64() * 1000.0);
                crate::profile::record_resource_for(source_epoch, kind, &label, "self", 0, node.total);
            }
        });
    }
}

#[derive(Default)]
struct PerfState {
    counters: PerfCounters,
    phase_start: Option<Instant>,
}

/// Enable performance tracking for the current thread.
pub fn enable() {
    PERF_ENABLED.with(|enabled| enabled.set(true));
}

/// Disable performance tracking.
pub fn disable() {
    PERF_ENABLED.with(|enabled| enabled.set(false));
    PERF.with(|p| {
        let mut state = p.borrow_mut();
        state.phase_start = None;
    });
}

/// Is tracking enabled?
pub fn is_enabled() -> bool {
    PERF_ENABLED.with(std::cell::Cell::get)
}

/// Reset counters for a new frame.
pub fn reset() {
    if crate::profile::is_enabled() {
        HOT_NODES.with(|nodes| nodes.borrow_mut().clear());
        if layout_self_enabled() {
            SELF_HOT_NODES.with(|nodes| nodes.borrow_mut().clear());
            SELF_SPANS.with(|stack| stack.borrow_mut().frames.clear());
        }
    }
    if !is_enabled() { return; }
    PERF.with(|p| {
        let mut s = p.borrow_mut();
        s.counters = PerfCounters::default();
    });
}

/// Get the current counters.
pub fn counters() -> PerfCounters {
    PERF.with(|p| p.borrow().counters.clone())
}

/// Start timing a phase.
pub fn start_phase() {
    if !is_enabled() { return; }
    PERF.with(|p| {
        let mut s = p.borrow_mut();
        s.phase_start = Some(Instant::now());
    });
}

/// End timing and add to cascade_ms.
pub fn end_cascade() {
    if !is_enabled() { return; }
    PERF.with(|p| {
        let mut s = p.borrow_mut();
        if let Some(start) = s.phase_start.take() {
            s.counters.cascade_ms += start.elapsed().as_secs_f32() * 1000.0;
        }
    });
}

/// End timing and add to layout_ms.
pub fn end_layout() {
    if !is_enabled() { return; }
    PERF.with(|p| {
        let mut s = p.borrow_mut();
        if let Some(start) = s.phase_start.take() {
            s.counters.layout_ms += start.elapsed().as_secs_f32() * 1000.0;
        }
    });
}

/// End timing and add to display_list_ms.
pub fn end_display_list() {
    if !is_enabled() { return; }
    PERF.with(|p| {
        let mut s = p.borrow_mut();
        if let Some(start) = s.phase_start.take() {
            s.counters.display_list_ms += start.elapsed().as_secs_f32() * 1000.0;
        }
    });
}

/// End timing and add to paint_ms.
pub fn end_paint() {
    if !is_enabled() { return; }
    PERF.with(|p| {
        let mut s = p.borrow_mut();
        if let Some(start) = s.phase_start.take() {
            s.counters.paint_ms += start.elapsed().as_secs_f32() * 1000.0;
        }
    });
}

/// Record a layout_box call.
pub fn record_layout_call() {
    if !is_enabled() { return; }
    PERF.with(|p| {
        let mut s = p.borrow_mut();
        s.counters.layout_calls += 1;
    });
}

/// Record an uncached min-/max-content computation.
pub fn record_intrinsic_call() {
    if !is_enabled() { return; }
    PERF.with(|p| p.borrow_mut().counters.intrinsic_calls += 1);
}

/// Record a layout_box skip (cache hit).
pub fn record_layout_skip() {
    if !is_enabled() { return; }
    PERF.with(|p| {
        let mut s = p.borrow_mut();
        s.counters.layout_skipped += 1;
    });
}

/// Record a text measurement.
pub fn record_text_measure(cache_hit: bool) {
    if !is_enabled() { return; }
    PERF.with(|p| {
        let mut s = p.borrow_mut();
        s.counters.text_measure_calls += 1;
        if cache_hit { s.counters.text_cache_hits += 1; }
    });
}

/// Set node/rule counts.
pub fn set_counts(nodes: u32, rules: u32) {
    if !is_enabled() { return; }
    PERF.with(|p| {
        let mut s = p.borrow_mut();
        s.counters.node_count = nodes;
        s.counters.rule_count = rules;
    });
}

/// Record max depth.
pub fn record_depth(depth: u32) {
    if !is_enabled() { return; }
    PERF.with(|p| {
        let mut s = p.borrow_mut();
        if depth > s.counters.max_depth {
            s.counters.max_depth = depth;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn milliseconds(value: u64) -> Duration { Duration::from_millis(value) }

    #[test]
    fn layout_span_inactive_child_skips_profiler_and_clock() {
        let parent = LayoutNodeSpan {
            kind: "parent", node_id: 1, started: None, self_token: None,
        };
        HOT_NODES.with(|hot| SELF_HOT_NODES.with(|self_hot| SELF_SPANS.with(|stack| {
            let _hot = hot.borrow_mut();
            let _self_hot = self_hot.borrow_mut();
            let _stack = stack.borrow_mut();
            let child = parent.child_span_with("child", 2, |_, _| {
                panic!("inactive child must not enter node_span or read profiler/environment/clock")
            });
            assert!(child.started.is_none() && child.self_token.is_none());
            assert_eq!((child.kind, child.node_id), ("child", 2));
            let child = parent.child_span("public-child", 3);
            let grandchild = child.child_span("grandchild", 4);
            assert!(grandchild.started.is_none() && grandchild.self_token.is_none());
            drop(grandchild);
            drop(child);
        })));
    }

    #[test]
    fn layout_span_active_child_delegates_creation() {
        let parent = std::mem::ManuallyDrop::new(LayoutNodeSpan {
            kind: "parent", node_id: 1, started: Some(Instant::now()), self_token: None,
        });
        let calls = std::cell::Cell::new(0);
        let child = parent.child_span_with("child", 2, |kind, node_id| {
            calls.set(calls.get() + 1);
            assert_eq!((kind, node_id), ("child", 2));
            LayoutNodeSpan { kind, node_id, started: None, self_token: None }
        });
        assert_eq!(calls.get(), 1);
        assert_eq!((child.kind, child.node_id), ("child", 2));
    }

    #[test]
    fn layout_span_slow_context_requires_started_and_self_token_before_clock() {
        let token = SelfSpanToken { epoch: 7, id: 1 };
        for (started, self_token) in [(None, None), (None, Some(token)), (Some(Instant::now()), None)] {
            // Synthetic guards must not execute Drop against the real span stack.
            let span = std::mem::ManuallyDrop::new(LayoutNodeSpan {
                kind: "probe", node_id: 1, started, self_token,
            });
            span.record_slow_context_with(Duration::ZERO, "context",
                || panic!("inactive context must remain lazy"),
                |_| panic!("missing start/token must not read the clock"),
                |_, _, _, _| panic!("inactive context must not record"));
            span.record_slow_context(Duration::ZERO, "context",
                || panic!("public inactive context must remain lazy"));
        }
    }

    #[test]
    fn layout_span_slow_context_is_lazy_below_threshold_and_preserves_stack() {
        let mut stack = SelfSpanStack::default();
        let parent = stack.enter(7).unwrap();
        let token = stack.enter(7).unwrap();
        let span = std::mem::ManuallyDrop::new(LayoutNodeSpan {
            kind: "probe", node_id: 1, started: Some(Instant::now()), self_token: Some(token),
        });
        span.record_slow_context_with(milliseconds(10), "context",
            || panic!("below-threshold context must remain lazy"), |_| milliseconds(9),
            |_, _, _, _| panic!("below-threshold context must not record"));
        for elapsed in [milliseconds(10), milliseconds(11)] {
            let calls = std::cell::Cell::new(0);
            let records = std::cell::Cell::new(0);
            span.record_slow_context_with(milliseconds(10), "context", || {
                calls.set(calls.get() + 1);
                "bounded-input".to_string()
            }, |_| elapsed, |epoch, kind, context, duration| {
                records.set(records.get() + 1);
                assert_eq!((epoch, kind, context, duration), (7, "context", "bounded-input", elapsed));
            });
            assert_eq!((calls.get(), records.get()), (1, 1));
        }
        assert_eq!(stack.frames.len(), 2);
        assert!(stack.frames.iter().all(|frame| frame.children == Duration::ZERO && frame.valid));
        assert_eq!(stack.finish(token, milliseconds(20)), Some(milliseconds(20)));
        assert_eq!(stack.finish(parent, milliseconds(30)), Some(milliseconds(10)));
    }

    #[test]
    fn layout_self_probe_nested_siblings_subtract_immediate_children_once() {
        let mut stack = SelfSpanStack::default();
        let root = stack.enter(7).unwrap();
        let first = stack.enter(7).unwrap();
        let grandchild = stack.enter(7).unwrap();
        assert_eq!(stack.finish(grandchild, milliseconds(10)), Some(milliseconds(10)));
        assert_eq!(stack.finish(first, milliseconds(70)), Some(milliseconds(60)));
        let sibling = stack.enter(7).unwrap();
        assert_eq!(stack.finish(sibling, milliseconds(20)), Some(milliseconds(20)));
        assert_eq!(stack.finish(root, milliseconds(100)), Some(milliseconds(10)));
        assert!(stack.frames.is_empty());
    }

    #[test]
    fn layout_self_probe_same_owner_kind_and_repeated_totals_max() {
        let mut stack = SelfSpanStack::default();
        let mut nodes = HashMap::new();
        for (outer_ms, inner_ms) in [(100, 70), (50, 40)] {
            let outer = stack.enter(7).unwrap();
            let inner = stack.enter(7).unwrap();
            for (token, elapsed, kind) in [(inner, inner_ms, "intrinsic"), (outer, outer_ms, "layout-box")] {
                let exclusive = stack.finish(token, milliseconds(elapsed)).unwrap();
                nodes.entry((7, kind, 42)).or_insert_with(|| HotNode {
                    calls: 0, total: Duration::ZERO, max: Duration::ZERO,
                }).add(exclusive);
            }
        }
        let intrinsic = &nodes[&(7, "intrinsic", 42)];
        assert_eq!((intrinsic.calls, intrinsic.total, intrinsic.max), (2, milliseconds(110), milliseconds(70)));
        let outer = &nodes[&(7, "layout-box", 42)];
        assert_eq!((outer.calls, outer.total, outer.max), (2, milliseconds(40), milliseconds(30)));
        // Identical owner/kind nested spans are still separate stack frames.
        let outer = stack.enter(7).unwrap();
        let inner = stack.enter(7).unwrap();
        assert_eq!(stack.finish(inner, milliseconds(20)), Some(milliseconds(20)));
        assert_eq!(stack.finish(outer, milliseconds(30)), Some(milliseconds(10)));
    }

    #[test]
    fn layout_self_probe_epoch_and_reset_discard_stale_self() {
        let mut stack = SelfSpanStack::default();
        let old = stack.enter(7).unwrap();
        let current = stack.enter(8).unwrap();
        assert_eq!(stack.finish(old, milliseconds(100)), None);
        assert_eq!(stack.finish(current, milliseconds(10)), Some(milliseconds(10)));
        let old = stack.enter(8).unwrap();
        stack.frames.clear();
        assert_eq!(stack.finish(old, milliseconds(10)), None);
        let mut nodes = HashMap::new();
        nodes.insert((7, "intrinsic", 1), HotNode { calls: 1, total: milliseconds(100), max: milliseconds(100) });
        nodes.insert((8, "intrinsic", 2), HotNode { calls: 1, total: milliseconds(3), max: milliseconds(3) });
        let ranked = ranked_self_nodes(nodes, 8);
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].0, (8, "intrinsic", 2));
    }

    #[test]
    fn layout_self_probe_invalid_non_lifo_overflow_and_negative_cost_discard() {
        let mut stack = SelfSpanStack::default();
        let root = stack.enter(7).unwrap();
        let child = stack.enter(7).unwrap();
        assert_eq!(stack.finish(root, milliseconds(100)), None);
        assert_eq!(stack.finish(child, milliseconds(20)), None);
        let mut tokens = Vec::new();
        for _ in 0..MAX_SELF_SPANS { tokens.push(stack.enter(7).unwrap()); }
        assert!(stack.enter(7).is_none());
        assert_eq!(stack.frames.len(), MAX_SELF_SPANS);
        for token in tokens.into_iter().rev() { assert_eq!(stack.finish(token, milliseconds(1)), None); }
        let root = stack.enter(7).unwrap();
        let child = stack.enter(7).unwrap();
        assert_eq!(stack.finish(child, milliseconds(20)), Some(milliseconds(20)));
        assert_eq!(stack.finish(root, milliseconds(10)), None);
        assert!(stack.frames.is_empty());
    }

    #[test]
    fn layout_self_probe_disabled_skips_epoch_stack_and_storage() {
        let mut stack = SelfSpanStack::default();
        let accesses = std::cell::Cell::new(0);
        assert!(start_self_span_with(false, || {
            accesses.set(accesses.get() + 1);
            panic!("disabled probe must not read an epoch or clock")
        }, |epoch| {
            accesses.set(accesses.get() + 1);
            stack.enter(epoch)
        }).is_none());
        assert_eq!(accesses.get(), 0);
        assert_eq!(stack.frames.capacity(), 0);
        assert_eq!(stack.next_id, 0);
    }

    #[test]
    fn layout_self_probe_six_wrappers_reveal_leaf_in_bounded_self_ranking() {
        let mut stack = SelfSpanStack::default();
        let mut wrappers = Vec::new();
        let mut inclusive = HashMap::new();
        let mut exclusive = HashMap::new();
        for node in 1..=6 {
            for kind in ["layout-box", "layout-flex", "flex-item-final", "flex-cold-reject"] {
                wrappers.push((stack.enter(7).unwrap(), kind, node));
            }
        }
        let leaf = stack.enter(7).unwrap();
        let leaf_time = milliseconds(400);
        assert_eq!(stack.finish(leaf, leaf_time), Some(leaf_time));
        inclusive.insert(("intrinsic", 99), leaf_time);
        exclusive.insert((7, "intrinsic", 99), HotNode { calls: 1, total: leaf_time, max: leaf_time });
        for (index, (token, kind, node)) in wrappers.into_iter().rev().enumerate() {
            let elapsed = milliseconds(401 + index as u64);
            let own = stack.finish(token, elapsed).unwrap();
            assert_eq!(own, milliseconds(1));
            inclusive.insert((kind, node), elapsed);
            exclusive.insert((7, kind, node), HotNode { calls: 1, total: own, max: own });
        }
        let mut inclusive: Vec<_> = inclusive.into_iter().collect();
        inclusive.sort_unstable_by_key(|(_, elapsed)| std::cmp::Reverse(*elapsed));
        assert!(!inclusive.iter().take(20).any(|(key, _)| *key == ("intrinsic", 99)));
        let ranked = ranked_self_nodes(exclusive, 7);
        assert_eq!(ranked.len(), 20);
        assert_eq!(ranked[0].0, (7, "intrinsic", 99));
        assert_eq!(ranked[0].1.total, leaf_time);
    }

    #[test]
    fn disabled_layout_diagnostics_do_not_touch_counter_storage() {
        disable();
        // Holding the storage borrow proves every disabled call returns before
        // touching it, not merely before updating a counter.
        PERF.with(|storage| {
            let _held = storage.borrow_mut();
            start_phase();
            end_cascade();
            end_layout();
            end_display_list();
            end_paint();
            record_layout_call();
            record_layout_skip();
            record_text_measure(true);
            set_counts(10, 20);
            record_depth(30);
        });
        enable();
        reset();
        record_layout_call();
        record_layout_skip();
        record_text_measure(true);
        set_counts(10, 20);
        record_depth(30);
        let result = counters();
        assert_eq!(result.layout_calls, 1);
        assert_eq!(result.layout_skipped, 1);
        assert_eq!(result.text_cache_hits, 1);
        assert_eq!((result.node_count, result.rule_count, result.max_depth), (10, 20, 30));
        start_phase();
        disable();
        end_layout();
        assert_eq!(counters().layout_ms, 0.0);
    }
}
