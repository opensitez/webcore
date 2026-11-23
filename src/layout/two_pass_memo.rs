//! Per-pass memo of two-pass layout decisions.
//!
//! Several formatters lay a child out twice: once to measure it (a natural
//! pass) and again at the size the measurement chose (the shrink-to-fit retry
//! of an absolutely positioned box, an inline-block or a float in an inline
//! formatting context; the stretch of a row flex item). The geometry cache in
//! `prepare_layout_entry` keeps one entry per box, so when an ancestor lays the
//! child out again the measuring pass evicts the final pass, both run, and
//! their subtrees run again: nested two-pass boxes cost 2^levels (the mixed
//! nesting page of the stack lane, 70 levels, took 41 s in release).
//!
//! This memo records, per box, the measuring constraints, the final
//! constraints that followed them, and the one scalar the formatter read from
//! the measuring pass. When a clean box meets the same measuring constraints
//! again (position aside) and its geometry is still the final pass's, the
//! formatter skips the measuring pass and lays it out with the final
//! constraints, which hit the geometry cache. The inputs are the same and the
//! subtree is clean, so the decision and the geometry are the ones the two
//! passes produced. The memo lives on the engine for one document layout pass
//! (cleared with `float_shrink_memo`), so `LayoutBox` does not grow.

use super::{same_box_sizing_context, same_containing_height, Constraints};
use crate::types::WebCore;
use std::cell::RefCell;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TwoPassKind {
    /// `layout_positioned_box`: natural layout, then the shrink-to-fit retry.
    Positioned,
    /// `layout_inline_pass`: an inline-block (or other atomic inline) laid out
    /// at the line's width, then at its shrink-to-fit width.
    AtomicInline,
    /// `layout_inline_pass`: a float in an inline formatting context.
    InlineFloat,
    /// `layout_flex_pass`: a row item's final layout, then its stretch.
    FlexStretch,
    /// `prelayout_nested_inline_blocks`: an atomic inline inside an inline
    /// wrapper (`<span><div style=display:inline-block>`), natural then
    /// shrink-to-fit. Its own kind: the step 0 pass keys the same box with
    /// other measuring constraints.
    NestedAtomic,
    /// `prelayout_nested_inline_blocks`: a float inside an inline wrapper.
    NestedFloat,
}

#[derive(Clone, Copy)]
struct Entry {
    first: Constraints,
    second: Constraints,
    aux: f32,
}

#[derive(Default)]
pub(crate) struct TwoPassMemo(RefCell<HashMap<(u32, TwoPassKind), Entry, super::fast_hash::FastBuildHasher>>,
    /// Shrink-to-fit outer widths that hold at any available width above
    /// them (`remember_width`): measuring constraints and the outer width.
    RefCell<HashMap<(u32, TwoPassKind), (Constraints, f32), super::fast_hash::FastBuildHasher>>);

/// Equal constraints apart from the position, which a cache hit shifts.
fn same_apart_from_position(a: &Constraints, b: &Constraints) -> bool {
    a.available_width == b.available_width
        && a.available_height == b.available_height
        && a.parent_font_px == b.parent_font_px
        && a.root_font_px == b.root_font_px
        && a.forced_width == b.forced_width
        && a.forced_height == b.forced_height
        && a.forced_height_indefinite == b.forced_height_indefinite
        && a.force_independent_formatting_context == b.force_independent_formatting_context
        && a.table_cell_measurement == b.table_cell_measurement
        && a.orthogonal_inline_limit == b.orthogonal_inline_limit
        && a.orthogonal_scrollport_limits == b.orthogonal_scrollport_limits
        // A pending margin carries a document position; only memoize without.
        && a.pending_margin.is_none() && b.pending_margin.is_none()
}

/// Inline-axis padding and margins that do not resolve against the
/// available width, so the measuring pass's edges are the same at any width.
fn width_independent_edges(node: &WebCore) -> bool {
    let s = &node.style.spacing;
    ![&s.padding_left, &s.padding_right, &s.margin_left, &s.margin_right].iter()
        .any(|length| length.has_percentage())
}

fn clean(node: &WebCore) -> bool {
    node.node_id != 0 && !node.layout.layout_dirty && !node.layout.intrinsic_dirty
        && !node.has_dirty_descendant && !node.has_dirty_layout_descendant
}

impl TwoPassMemo {
    pub(crate) fn clear(&self) { self.0.borrow_mut().clear(); self.1.borrow_mut().clear(); }

    /// `node` (an atomic inline or float inside an inline wrapper) measured
    /// with `first` shrank to the outer width `outer`, taken from its
    /// max-content width (not from laid-out lines) with no min-content
    /// overflow. Its parent's two passes meet it at two different line
    /// widths, so the exact `recall` never hits there: each `<span><float>`
    /// level laid the next one out twice per visit, 2^depth layouts.
    pub(crate) fn remember_width(&self, kind: TwoPassKind, node: &WebCore, first: &Constraints, outer: f32) {
        if node.node_id == 0 || !width_independent_edges(node) { return; }
        #[cfg(test)]
        if disabled() { return; }
        self.1.borrow_mut().insert((node.node_id, kind), (*first, outer));
    }

    /// The outer shrink-to-fit width the measuring pass would choose again
    /// with `first`, whose available width may differ from the remembered
    /// one: max-content is independent of it, the edges hold no percentage,
    /// and below the available width neither the min-content overflow nor
    /// the "no shrink needed" case applies. `None` sends the caller through
    /// both passes.
    pub(crate) fn recall_width(&self, kind: TwoPassKind, node: &WebCore, first: &Constraints) -> Option<f32> {
        if !clean(node) || !width_independent_edges(node) { return None; }
        #[cfg(test)]
        if disabled() { return None; }
        let memo = self.1.borrow();
        let (remembered, outer) = *memo.get(&(node.node_id, kind))?;
        let mut same_width = remembered;
        same_width.available_width = first.available_width;
        (same_apart_from_position(&same_width, first) && outer < first.available_width).then(|| {
            #[cfg(test)]
            HITS.with(|hits| hits.set(hits.get() + 1));
            outer
        })
    }

    /// `second` followed `first` for `node`, which read `aux` from `first`.
    pub(crate) fn remember(&self, kind: TwoPassKind, node: &WebCore, first: &Constraints,
        second: &Constraints, aux: f32)
    {
        if node.node_id == 0 { return; }
        #[cfg(test)]
        if disabled() { return; }
        self.0.borrow_mut().insert((node.node_id, kind), Entry { first: *first, second: *second, aux });
    }

    /// The final pass of an entry `remember`ed with `second == first` ran
    /// with `second` after all.
    pub(crate) fn complete(&self, kind: TwoPassKind, node: &WebCore, second: &Constraints) {
        if let Some(entry) = self.0.borrow_mut().get_mut(&(node.node_id, kind)) {
            entry.second = *second;
        }
    }

    pub(crate) fn forget(&self, kind: TwoPassKind, node: &WebCore) {
        self.0.borrow_mut().remove(&(node.node_id, kind));
    }

    /// The final constraints (and the measured scalar) that followed `first`
    /// last time, while `node` is clean and still holds that final geometry.
    pub(crate) fn recall(&self, kind: TwoPassKind, node: &WebCore, first: &Constraints)
        -> Option<(Constraints, f32)>
    {
        if !clean(node) { return None; }
        #[cfg(test)]
        if disabled() { return None; }
        let memo = self.0.borrow();
        let entry = memo.get(&(node.node_id, kind))?;
        let l = &node.layout;
        (same_apart_from_position(&entry.first, first)
            && l.last_containing_width == entry.second.available_width
            && same_containing_height(l.last_containing_height, entry.second.available_height)
            && same_box_sizing_context(node, &entry.second))
            .then(|| {
                #[cfg(test)]
                HITS.with(|hits| hits.set(hits.get() + 1));
                let mut second = entry.second;
                second.x = first.x;
                second.y = first.y;
                (second, entry.aux)
            })
    }
}

#[cfg(test)]
thread_local! {
    static DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Off under `DisableTwoPassMemo`, or for a whole test process with
/// `WC_TWO_PASS_MEMO_OFF=1` (before/after WPT probes on one binary).
#[cfg(test)]
fn disabled() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    DISABLED.with(std::cell::Cell::get)
        || *OFF.get_or_init(|| std::env::var_os("WC_TWO_PASS_MEMO_OFF").is_some_and(|v| v == "1"))
}

/// Test switch: lay every two-pass box out with both passes (the reference).
#[cfg(test)]
pub(crate) struct DisableTwoPassMemo(bool);
#[cfg(test)]
impl DisableTwoPassMemo {
    pub(crate) fn new(disabled: bool) -> Self { Self(DISABLED.with(|flag| flag.replace(disabled))) }
}
#[cfg(test)]
impl Drop for DisableTwoPassMemo {
    fn drop(&mut self) { DISABLED.with(|flag| flag.set(self.0)); }
}

/// Memo hits on this thread so far.
#[cfg(test)]
pub(crate) fn hits() -> usize { HITS.with(std::cell::Cell::get) }
