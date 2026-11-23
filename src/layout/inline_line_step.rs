//! Pure source-ordered line stepping, shared by layout and candidate planning.
//!
//! This module is a child of inline_layout. Preparation and retained geometry
//! publication belong to its caller; a step only updates scalars and float data.

use super::{
    ClonePlanView, InlineItem, InlineItemKind, break_one_line_with_prefix_advances,
    inline_item_has_visible_flow_content,
};
use crate::layout::{FloatContext, PreparedFloat};
use crate::types::Rect;

#[derive(Debug, Clone, Copy)]
pub(super) enum LineConstraint {
    Auto,
    RemainingSpace(f32),
}

#[derive(Debug, Clone, Copy)]
pub(super) struct StepState {
    pub(super) item_index: usize,
    pub(super) cursor_y: f32,
    pub(super) is_first_line: bool,
    /// The line takes `text-indent` (css-text-3 §7.1): the first formatted
    /// line, with `each-line` also one after a forced break, and every other
    /// line instead under `hanging` (`inline_layout::line_takes_indent`).
    pub(super) indented: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ItemMetrics {
    pub(super) advance: f32,
    pub(super) ascent: f32,
    pub(super) descent: f32,
    pub(super) height: f32,
}

impl ItemMetrics {
    pub(super) fn from_item(item: &InlineItem) -> Self {
        Self { advance: item.advance, ascent: item.ascent,
            descent: item.descent, height: item.height }
    }
}

#[derive(Debug, Clone)]
pub(super) struct AtomicVariant {
    pub(super) available: f32,
    pub(super) metrics: ItemMetrics,
}

/// Present only for the width-dependent atomic case formerly handled by
/// relayout_block_in_inline_for_float. Variants retain authored source identity.
#[derive(Debug, Clone, Default)]
pub(super) struct AtomicPreparation {
    pub(super) measured_at: Option<f32>,
    /// Width of an actual owner-tree mutation, not a private cached variant.
    pub(super) live_width: Option<f32>,
    pub(super) variants: Vec<AtomicVariant>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct PreparedItem {
    pub(super) float: Option<PreparedFloat>,
    pub(super) atomic: Option<AtomicPreparation>,
}

/// css-text-5 §3 `text-fit` for one pass over a block's lines.
#[derive(Debug, Clone, Copy)]
pub(super) struct TextFitStep<'a> {
    pub(super) fit: crate::css::text_spacing::TextFit,
    /// `consistent`, once a first pass found the block's factor: every line
    /// takes it. Without it, a `consistent` pass only reports raw factors.
    pub(super) forced: Option<f32>,
    /// One entry per source item.
    pub(super) items: &'a [ItemFit],
    /// The root inline box's `line-height` is a length (does not scale).
    pub(super) strut_fixed_line_height: bool,
}

/// How one item scales under `text-fit`.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ItemFit {
    /// The part of the advance that does not scale: inline-box padding,
    /// border and margin, atomics, length `letter-`/`word-spacing`.
    pub(super) fixed: f32,
    /// Text and inline-box edges take the used font size's metrics.
    pub(super) scales_metrics: bool,
    /// Its `line-height` is a length, which keeps its value.
    pub(super) fixed_line_height: bool,
    /// The raise a length `vertical-align` folded into its metrics, which
    /// keeps its value (css-text-5 §3 scales the font size only).
    pub(super) shift: f32,
}

/// Metrics of an item or strut whose font size scales by `factor`: a
/// `normal` or number `line-height` scales with it; a length keeps its
/// value, the glyphs' half-leading split moving around it.
pub(super) fn text_fit_metrics(ascent: f32, descent: f32, height: f32, factor: f32, fixed: bool) -> (f32, f32, f32) {
    if !fixed { return (ascent * factor, descent * factor, height * factor); }
    let spread = (ascent - descent) * factor;
    ((height + spread) / 2.0, (height - spread) / 2.0, height)
}

pub(super) struct StepInputs<'a> {
    pub(super) items: &'a [InlineItem],
    // Missing entries mean no special preparation; text-only flows use &[].
    pub(super) prepared: &'a [PreparedItem],
    pub(super) continuations: Option<ClonePlanView<'a>>,
    pub(super) source_end: usize,
    pub(super) content_x: f32,
    pub(super) content_width: f32,
    pub(super) estimated_line_height: f32,
    pub(super) text_indent: f32,
    pub(super) is_rtl: bool,
    pub(super) allows_wrap: bool,
    pub(super) has_tabs: bool,
    pub(super) cancellation: Option<&'a dyn Fn()>,
    pub(super) text_fit: Option<TextFitStep<'a>>,
}

impl StepInputs<'_> {
    fn check_cancellation(&self) {
        if let Some(check) = self.cancellation { check(); }
    }
}

/// css-ruby-1 §3.6: ruby annotations do not contribute to a line box's
/// height. How far the line's annotations reach beyond its line box on each
/// side (`over`, `under`), and the leading the line's text leaves inside
/// the box at each edge (`space_over`, `space_under`), which a neighbouring
/// line's annotations may overlap (Chrome 156: a 16px/32px Ahem line after
/// a line with a 32px under annotation starts 16px lower, not 24).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct RubyLineOverflow {
    pub(super) over: f32,
    pub(super) under: f32,
    pub(super) space_over: f32,
    pub(super) space_under: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct LineMetrics {
    pub(super) height: f32,
    pub(super) ascent: f32,
    pub(super) descent: f32,
    pub(super) ruby: RubyLineOverflow,
    /// The line holds a CSS 2.1 §10.8.1 aligned subtree (a non-atomic
    /// `top`/`bottom` inline box), which placement moves once the line box
    /// is final (`inline_layout::line_edge_subtrees`).
    pub(super) edge_subtrees: bool,
}

pub(super) struct LineMetricRequest<'a> {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) items: &'a [InlineItem],
    pub(super) overrides: &'a [(usize, ItemMetrics)],
    /// The line's `text-fit` factor (1: none) and whether the strut's
    /// `line-height` is a length.
    pub(super) text_fit: (f32, bool),
}

impl LineMetricRequest<'_> {
    /// Absolute source-item index, including consumed ElementBreak metrics.
    pub(super) fn metrics(&self, index: usize) -> ItemMetrics {
        effective_metrics(self.items, self.overrides, index)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum StepError {
    NeedsAtomicMeasurement { index: usize, available: f32 },
    InvalidInputs,
}

#[derive(Debug)]
pub(super) enum StepOutcome {
    Line(LineStep),
    Phantom(LineStep),
    Block { index: usize },
    End,
}

#[derive(Debug)]
pub(super) struct LineStep {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) next_start: usize,
    pub(super) was_break: bool,
    pub(super) forced_break_index: Option<usize>,
    pub(super) y: f32,
    // Indented physical band, relative to content_x. Never balance-constrained.
    pub(super) left: f32,
    pub(super) right: f32,
    pub(super) align_width: f32,
    pub(super) continuation_leading: f32,
    pub(super) continuation_trailing: f32,
    pub(super) content_width: f32,
    pub(super) metrics: LineMetrics,
    /// css-text-5 §3: the factor the line's text scaled by (1: none), and
    /// the unclamped factor that would make it fit (no scalable parts:
    /// none), which a `consistent` block takes the least of.
    pub(super) text_fit: f32,
    pub(super) fit_raw: Option<f32>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct FloatPlacement {
    pub(super) index: usize,
    /// Document-space target margin origin; width retains its signed outer size.
    pub(super) margin_rect: Rect,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct StaticPosition {
    pub(super) index: usize,
    pub(super) x: f32,
    pub(super) y: f32,
}

#[derive(Debug, Default)]
pub(super) struct StepScratch {
    pub(super) float_placements: Vec<FloatPlacement>,
    pub(super) static_positions: Vec<StaticPosition>,
    pub(super) metric_overrides: Vec<(usize, ItemMetrics)>,
    /// Empty unless tabs or metric overrides require effective advances;
    /// otherwise one value per source item in LineStep.start..end.
    pub(super) advances: Vec<f32>,
    /// Exact cached geometry variant keys used within the accepted line.
    pub(super) atomic_uses: Vec<(usize, f32)>,
    // Temporary selections can include lookahead outside the accepted line.
    selected_atomics: Vec<(usize, f32)>,
}

impl StepScratch {
    pub(super) fn clear(&mut self) {
        self.float_placements.clear();
        self.static_positions.clear();
        self.metric_overrides.clear();
        self.advances.clear();
        self.atomic_uses.clear();
        self.selected_atomics.clear();
    }
}

fn effective_metrics(items: &[InlineItem], overrides: &[(usize, ItemMetrics)], index: usize) -> ItemMetrics {
    overrides.iter().rev().find(|entry| entry.0 == index)
        .map_or_else(|| ItemMetrics::from_item(&items[index]), |entry| entry.1)
}

/// css-text-5 §3.1 line scaling factor `(A + B) / A`: `A` the scalable
/// parts of the line's content (its text, without trailing white space),
/// `B` the remaining space, trailing white space included.
fn line_fit_raw(input: &StepInputs<'_>, fit: &TextFitStep<'_>, scratch: &StepScratch, start: usize, end: usize,
    align_width: f32, continuations: f32) -> Option<f32> {
    let items = input.items;
    let advance = |index: usize| if scratch.advances.is_empty() { items[index].advance }
        else { scratch.advances[index - start] };
    let first = (start..end).find(|&index| inline_item_has_visible_flow_content(&items[index]))?;
    let last = (start..end).rfind(|&index| inline_item_has_visible_flow_content(&items[index]))?;
    let content_end = super::last_inline_content_index(&items[start..end]).map(|at| start + at);
    // Trailing hanging white space is remaining space too.
    let hang_from = (first..=last).rev()
        .take_while(|&index| items[index].hang_at_line_end || items[index].is_space).last().unwrap_or(last + 1);
    let (mut content, mut scalable) = (continuations, 0.0f32);
    for index in first..hang_from {
        if items[index].is_space && !content_end.is_some_and(|at| index <= at) { continue; }
        let width = advance(index);
        content += width;
        scalable += (width - fit.items.get(index).map_or(width, |item| item.fixed)).max(0.0);
    }
    (scalable > 0.0).then(|| (align_width - (content - scalable)) / scalable).filter(|raw| raw.is_finite() && *raw > 0.0)
}

/// Scales the line's items: the scalable part of each advance, and the
/// metrics of text and inline-box edges, through the step's overrides.
fn apply_text_fit(input: &StepInputs<'_>, fit: &TextFitStep<'_>, scratch: &mut StepScratch, start: usize, end: usize,
    factor: f32) {
    if scratch.advances.is_empty() {
        scratch.advances.extend(input.items[start..end].iter().map(|item| item.advance));
    }
    for index in start..end {
        let Some(item) = fit.items.get(index).copied() else { continue };
        let advance = &mut scratch.advances[index - start];
        if *advance != item.fixed { *advance = (*advance - item.fixed) * factor + item.fixed; }
        if item.scales_metrics {
            let metrics = effective_metrics(input.items, &scratch.metric_overrides, index);
            let (ascent, descent, height) = text_fit_metrics(metrics.ascent - item.shift,
                metrics.descent + item.shift, metrics.height, factor, item.fixed_line_height);
            let (ascent, descent) = (ascent + item.shift, descent - item.shift);
            scratch.metric_overrides.push((index, ItemMetrics { advance: *advance, ascent, descent, height }));
        }
    }
}

fn advance_at(input: &StepInputs<'_>, scratch: &StepScratch, index: usize, position: f32) -> f32 {
    if matches!(input.items[index].kind, InlineItemKind::Atomic { .. }) {
        effective_metrics(input.items, &scratch.metric_overrides, index).advance
    } else {
        input.items[index].advance_at(position)
    }
}

fn same_width(a: f32, b: f32) -> bool { a.to_bits() == b.to_bits() }

fn set_override(scratch: &mut StepScratch, index: usize, available: f32, metrics: ItemMetrics) {
    if let Some(entry) = scratch.metric_overrides.iter_mut().find(|entry| entry.0 == index) {
        entry.1 = metrics;
    } else {
        scratch.metric_overrides.push((index, metrics));
    }
    if let Some(entry) = scratch.selected_atomics.iter_mut().find(|entry| entry.0 == index) {
        entry.1 = available;
    } else {
        scratch.selected_atomics.push((index, available));
    }
}

fn first_flow(input: &StepInputs<'_>, start: usize) -> Option<usize> {
    for index in start..input.source_end {
        let item = &input.items[index];
        if item.is_forced_break() || matches!(item.kind, InlineItemKind::Block { .. }) { break; }
        if inline_item_has_visible_flow_content(item) { return Some(index); }
    }
    None
}

fn prepare_first_atomic(
    input: &StepInputs<'_>, start: usize, available: f32, scratch: &mut StepScratch,
) -> Result<(), StepError> {
    let Some(index) = first_flow(input, start) else { return Ok(()); };
    if !matches!(input.items[index].kind, InlineItemKind::Atomic { .. }) { return Ok(()); }
    scratch.metric_overrides.retain(|entry| entry.0 != index);
    scratch.selected_atomics.retain(|entry| entry.0 != index);
    let Some(atomic) = input.prepared.get(index).and_then(|entry| entry.atomic.as_ref())
    else { return Ok(()); };
    // Even a cached numeric match cannot restore geometry changed on the owner.
    if atomic.live_width.is_some_and(|width| !same_width(width, available)) {
        return Err(StepError::NeedsAtomicMeasurement { index, available });
    }
    let base = ItemMetrics::from_item(&input.items[index]);
    if atomic.live_width.is_none() && (available <= 0.0 || base.advance <= available + 0.01) {
        return Ok(());
    }
    // A known measurement is usable even if its unbreakable contents overflow.
    if let Some(variant) = atomic.variants.iter().find(|variant| same_width(variant.available, available)) {
        set_override(scratch, index, available, variant.metrics);
        return Ok(());
    }
    if atomic.live_width.is_none() && atomic.measured_at.is_some_and(|width| same_width(width, available)) {
        set_override(scratch, index, available, base);
        return Ok(());
    }
    Err(StepError::NeedsAtomicMeasurement { index, available })
}

fn place_float(
    input: &StepInputs<'_>, index: usize, y: f32,
    context: &mut FloatContext, scratch: &mut StepScratch,
) {
    let Some(prepared) = input.prepared.get(index).and_then(|entry| entry.float.as_ref())
    else { return; };
    let placed = context.place_prepared_float_in(input.content_x - context.origin_x,
        y - context.origin_y, input.content_width, prepared.clone());
    scratch.float_placements.push(FloatPlacement {
        index, margin_rect: Rect::new(input.content_x + placed.x, context.origin_y + placed.y, placed.w, placed.h),
    });
}

fn indent_band(input: &StepInputs<'_>, state: &StepState, left: &mut f32, right: &mut f32) {
    if state.indented {
        if input.is_rtl { *right -= input.text_indent; }
        else { *left += input.text_indent; }
    }
}

fn break_width(input: &StepInputs<'_>, constraint: LineConstraint, left: f32, right: f32) -> f32 {
    if !input.allows_wrap { return f32::MAX; }
    let physical = (right - left).max(0.0);
    match constraint {
        LineConstraint::Auto => physical,
        LineConstraint::RemainingSpace(residual) => (physical - residual).max(1.0),
    }
}

fn line_origin(input: &StepInputs<'_>, left: f32, right: f32) -> f32 {
    if input.is_rtl { input.content_width - right } else { left }
}

fn break_line(
    input: &StepInputs<'_>, state: &StepState, scratch: &StepScratch, start: usize,
    width: f32, origin: f32, continuation_start: bool, preceding_content: bool,
) -> (usize, usize, usize, bool) {
    // A `::first-line` pass ends the first line where the pass that styled
    // all text with the first-line values broke it.
    let end = if state.is_first_line { super::first_line_item_cut(&input.items[..input.source_end], start) }
        else { input.source_end };
    break_one_line_with_prefix_advances(&input.items[..end], start, width, origin,
        input.continuations, continuation_start, preceding_content,
        |index, position| advance_at(input, scratch, index, position))
}

/// On error, scalar state and the borrowed float context are restored to entry;
/// scratch journals are empty. Add the requested isolated measurement and retry
/// from the same checkpoint. Success commits only scalar/float data, never DOM.
pub(super) fn next_line_step(
    input: &StepInputs<'_>, state: &mut StepState, mut floats: Option<&mut FloatContext>,
    constraint: LineConstraint, scratch: &mut StepScratch,
    measure: &mut impl FnMut(&LineMetricRequest<'_>) -> LineMetrics,
) -> Result<StepOutcome, StepError> {
    scratch.clear();
    input.check_cancellation();
    if input.source_end > input.items.len() || state.item_index > input.source_end {
        return Err(StepError::InvalidInputs);
    }
    let checkpoint = *state;
    let float_count = floats.as_ref().map_or(0, |context| context.floats.len());
    let mut band = float_band_height(input);
    let mut retries = 0;
    loop {
        let result = step_inner(input, state, floats.as_deref_mut(), constraint, scratch, measure, band);
        if result.is_err() {
            *state = checkpoint;
            if let Some(context) = floats { context.floats.truncate(float_count); }
            scratch.clear();
            return result;
        }
        // css-shapes-1 §3: a shaped float's edge varies along the line box,
        // so a line whose height differs from the band it was fitted in is
        // fitted again in its own height (as LayoutNG does), until the band
        // and the line agree. A line that held more content in the first,
        // thinner band can lose it and get shorter (WPT
        // `shape-outside-margin-box-border-radius-002`). Rectangular floats
        // keep the estimated band.
        // CSS 2.1 §9.5: a rectangular float lower than the line's top still
        // shortens it when the finished line reaches down to it, so a line
        // taller than its band is fitted again too (WPT CSS2 floats
        // `floats-wrap-top-below-inline-001l/r`: a 50px inline-block line
        // beside a 75px float meets the next float at 75px; Chrome 154).
        // css-ruby-1 §3.6: annotations outside the line box move the line
        // down by their overflow afterwards (`ruby_push` in the caller), so
        // the line with its annotations covers its height plus that overflow
        // and must keep clear of floats over all of it (WPT css-ruby
        // `ruby-with-floats-002`/`-003`: a ruby line beside a 20px float
        // reaches the cleared float below it; Chrome 157).
        let extent = |line: &LineStep| line.metrics.height
            + line.metrics.ruby.over.max(0.0) + line.metrics.ruby.under.max(0.0);
        if let (Ok(StepOutcome::Line(line)), Some(context)) = (&result, floats.as_deref())
            && retries < 4 && (extent(line) - band).abs() > 0.01
            && (context.floats.iter().any(|float| float.shape.is_some())
                || (extent(line) > band + 0.01 && !context.floats.is_empty()))
        {
            let (mut left, mut right) = (0.0, input.content_width);
            context.available_width_in(input.content_x - context.origin_x, line.y - context.origin_y,
                extent(line).max(1.0 / 64.0), input.content_width, &mut left, &mut right);
            indent_band(input, &checkpoint, &mut left, &mut right);
            if (left - line.left).abs() > 0.01 || (right - line.right).abs() > 0.01 {
                *state = checkpoint;
                if let Some(context) = floats.as_deref_mut() { context.floats.truncate(float_count); }
                scratch.clear();
                band = extent(line).max(1.0 / 64.0);
                retries += 1;
                continue;
            }
        }
        return result;
    }
}

/// The band a line queries against the floats. A `font-size:0` strut is
/// zero tall, and a zero-height band overlaps no float (`rect.y < y + 0`), so
/// inline-blocks in such a paragraph ignored a float beside them although
/// the line box at that offset lies inside it (CSS 2 §9.5: line boxes beside
/// a float are shortened). An empty band still samples the float edges at y.
fn float_band_height(input: &StepInputs<'_>) -> f32 {
    input.estimated_line_height.max(1.0 / 64.0)
}

/// Moves the line down past float bottoms until the first in-flow item from
/// `from` fits beside the floats, or the line spans the whole width (CSS 2.1
/// §9.5.1, §9.4.2). `left`/`right` hold the band at `state.cursor_y`.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn move_below_floats(
    input: &StepInputs<'_>, state: &mut StepState, context: &FloatContext, band: f32,
    mut next_clear: Option<f32>, from: usize, left: &mut f32, right: &mut f32,
    scratch: &mut StepScratch,
) -> Result<(), StepError> {
    if !input.allows_wrap { return Ok(()); }
    let Some(index) = first_flow(input, from) else { return Ok(()); };
    let local_x = input.content_x - context.origin_x;
    // css-text-3 §5.4: a break at a soft hyphen right after the first
    // word piece shows the hyphen, so the piece needs its room too (WPT
    // `hyphens-vs-float-clearance-001/002`: `phen-` goes below the float).
    let hyphen = input.items.get(index + 1).map_or(0.0, |next| match next.edge_trim {
        super::EdgeTrim::Hyphen { width, .. } => width,
        _ => 0.0,
    });
    loop {
        let metrics = effective_metrics(input.items, &scratch.metric_overrides, index);
        if metrics.advance + hyphen <= (*right - *left).max(0.0) || (*left <= 0.0 && *right >= input.content_width) { break; }
        let check_height = band.max(metrics.height);
        input.check_cancellation();
        let Some(clear) = context.next_clear_after_band(
            state.cursor_y - context.origin_y + 0.001, next_clear) else { break; };
        let next_y = context.origin_y + clear;
        if !next_y.is_finite() || next_y <= state.cursor_y { break; }
        state.cursor_y = next_y;
        next_clear = context.available_width_in_with_next_clear(local_x,
            state.cursor_y - context.origin_y, check_height, input.content_width,
            state.cursor_y - context.origin_y + 0.001, left, right);
        indent_band(input, state, left, right);
        prepare_first_atomic(input, from, (*right - *left).max(0.0), scratch)?;
    }
    Ok(())
}

fn step_inner(
    input: &StepInputs<'_>, state: &mut StepState, mut floats: Option<&mut FloatContext>,
    constraint: LineConstraint, scratch: &mut StepScratch,
    measure: &mut impl FnMut(&LineMetricRequest<'_>) -> LineMetrics, band: f32,
) -> Result<StepOutcome, StepError> {
    // Match the runtime outer loop before deciding whether a float leads a line.
    while state.item_index < input.source_end && input.items[state.item_index].is_space {
        if state.item_index % 64 == 0 { input.check_cancellation(); }
        state.item_index += 1;
    }
    // Floats separated only by collapsible white space all lead the line:
    // they are placed before the line looks for room (CSS 2.1 §9.5.1; WPT
    // CSS2 floats `floats-placement-004`: a right float after a full-width
    // left float and a space is below it, so the line goes below both).
    while state.item_index < input.source_end
        && matches!(input.items[state.item_index].kind, InlineItemKind::Float { .. })
    {
        input.check_cancellation();
        if let Some(context) = floats.as_deref_mut() {
            place_float(input, state.item_index, state.cursor_y, context, scratch);
        }
        state.item_index += 1;
        let mut after = state.item_index;
        while after < input.source_end && input.items[after].is_space { after += 1; }
        if after < input.source_end && matches!(input.items[after].kind, InlineItemKind::Float { .. }) {
            state.item_index = after;
        }
    }
    if state.item_index == input.source_end { return Ok(StepOutcome::End); }
    if matches!(input.items[state.item_index].kind, InlineItemKind::Block { .. }) {
        return Ok(StepOutcome::Block { index: state.item_index });
    }

    let (mut left, mut right) = (0.0, input.content_width);
    if let Some(context) = floats.as_deref() {
        let local_x = input.content_x - context.origin_x;
        let next_clear = context.available_width_in_with_next_clear(local_x,
            state.cursor_y - context.origin_y, band, input.content_width,
            state.cursor_y - context.origin_y + 0.001, &mut left, &mut right);
        indent_band(input, state, &mut left, &mut right);
        prepare_first_atomic(input, state.item_index, (right - left).max(0.0), scratch)?;
        move_below_floats(input, state, context, band, next_clear, state.item_index,
            &mut left, &mut right, scratch)?;
    } else {
        indent_band(input, state, &mut left, &mut right);
        prepare_first_atomic(input, state.item_index, (right - left).max(0.0), scratch)?;
    }
    let mut available = break_width(input, constraint, left, right);
    let (mut start, mut end, mut next, mut was_break) =
        break_line(input, state, scratch, state.item_index, available, line_origin(input, left, right), true, false);

    let mut index = start;
    let mut deferred: Vec<usize> = Vec::new();
    while index < end {
        if (index - start) % 64 == 0 { input.check_cancellation(); }
        if matches!(input.items[index].kind, InlineItemKind::Float { .. }) {
            input.check_cancellation();
            if let Some(context) = floats.as_deref_mut() {
                if let Some(prepared) = input.prepared.get(index).and_then(|entry| entry.float.as_ref()) {
                    let opening = input.continuations.map_or(0.0, |plan| plan.state(start).leading);
                    let origin = opening + line_origin(input, left, right);
                    let mut preceding = 0.0;
                    // White space that would end the line before the float is
                    // removed or hangs there (CSS Text 3 §4.1.3), so it does
                    // not keep the float off this line (CSS 2.1 §9.5.1 rule 8;
                    // WPT `float-vlr-005`: `A` then a float fill a 100px line).
                    let mut trailing_space = 0.0;
                    for before in start..index {
                        if (before - start) % 64 == 0 { input.check_cancellation(); }
                        let advance = advance_at(input, scratch, before, origin + preceding);
                        preceding += advance;
                        let item = &input.items[before];
                        if item.is_space || item.hang_at_line_end { trailing_space += advance; }
                        else if advance != 0.0 { trailing_space = 0.0; }
                    }
                    preceding += opening;
                    // Content after the float up to the next soft wrap
                    // opportunity stays on this line with the content before
                    // it, so it counts too: a float inside `nowrap` text that
                    // overflows its line goes below that line (CSS 2.1 §9.5.1
                    // rule 8 "as high as possible" applies to the line the
                    // float's placeholder ends up on; WPT CSS2 floats
                    // `float-nowrap-2/7/8/9`; Chrome 157, Firefox).
                    // Only in `nowrap` content: a single unbreakable word
                    // after a float in wrapping text keeps the float on the
                    // line (Chrome 154, `test_vertical_atomics`). White
                    // space that offers no break before the next word shows
                    // the run does not wrap.
                    let mut following = 0.0;
                    let mut pending_spaces = 0.0;
                    let mut nowrap_run = !input.allows_wrap;
                    for after in index + 1..end {
                        let item = &input.items[after];
                        if matches!(item.kind, InlineItemKind::Float { .. } | InlineItemKind::OutOfFlow { .. }) {
                            continue;
                        }
                        if item.breakable && !item.is_space { break; }
                        let advance = advance_at(input, scratch, after, origin + preceding + following + pending_spaces);
                        if item.is_space || item.hang_at_line_end { pending_spaces += advance; continue; }
                        if pending_spaces > 0.0 { nowrap_run = true; }
                        following += pending_spaces + advance;
                        pending_spaces = 0.0;
                    }
                    if !nowrap_run { following = 0.0; }
                    let content = if following > 0.0 { preceding + following } else { preceding - trailing_space };
                    // The float fits the physical line, not a balance
                    // candidate's narrowed one: residuals constrain breaks
                    // only (WPT `text-wrap-balance-float-005`, where the
                    // narrowed width pushed a right float a line down).
                    let physical = break_width(input, LineConstraint::Auto, left, right);
                    let physical = if input.allows_wrap { physical } else { (right - left).max(0.0) };
                    // No break opportunity at the float: the line keeps its
                    // content and the float goes below it, as do the line's
                    // later floats (rule 5).
                    if !deferred.is_empty()
                        || (content > 0.0 && following > 0.0 && content + prepared.width() > physical + 0.5)
                    {
                        deferred.push(index);
                        index += 1;
                        continue;
                    }
                    // Ending the line at the float needs a soft wrap
                    // opportunity there: a float adds none (css-text-3 §5.1;
                    // WPT `line-breaking-017`: `un<float/>bro<float/>ken` stays
                    // one word), so without one the float goes below the line.
                    let opportunity = trailing_space > 0.0
                        || (start..index).rev().find(|&before| !matches!(input.items[before].kind,
                            InlineItemKind::Float { .. } | InlineItemKind::OutOfFlow { .. }))
                            .is_none_or(|before| input.items[before].break_after || input.items[before].is_space)
                        || (index + 1..end).find(|&after| !matches!(input.items[after].kind,
                            InlineItemKind::Float { .. } | InlineItemKind::OutOfFlow { .. }))
                            .is_none_or(|after| input.items[after].breakable || input.items[after].is_space);
                    if content > 0.0 && content + prepared.width() > physical + 0.5 && !opportunity {
                        deferred.push(index);
                        index += 1;
                        continue;
                    }
                    if content > 0.0 && content + prepared.width() > physical + 0.5 {
                        end = index;
                        next = index;
                        was_break = false;
                        break;
                    }
                    place_float(input, index, state.cursor_y, context, scratch);
                    let next_clear = context.available_width_in_with_next_clear(input.content_x - context.origin_x,
                        state.cursor_y - context.origin_y, band, input.content_width,
                        state.cursor_y - context.origin_y + 0.001, &mut left, &mut right);
                    indent_band(input, state, &mut left, &mut right);
                    // Nothing in flow precedes the float on the line (only
                    // empty inline-box edges or out-of-flow placeholders),
                    // so the line is still free to move below it like one
                    // led by the float (CSS 2.1 §9.5.1 rule 8; WPT css-text
                    // `text-indent/below-float*`).
                    if content <= 0.0 {
                        prepare_first_atomic(input, index + 1, (right - left).max(0.0), scratch)?;
                        move_below_floats(input, state, context, band, next_clear, index + 1,
                            &mut left, &mut right, scratch)?;
                    }
                    available = break_width(input, constraint, left, right);
                    // Candidate residuals constrain breaks, not child geometry.
                    prepare_first_atomic(input, index + 1, (right - left).max(0.0), scratch)?;
                    let (_, new_end, new_next, forced) = break_line(input, state, scratch, index + 1,
                        (available - preceding).max(0.0), preceding + line_origin(input, left, right),
                        false, preceding > 0.0);
                    end = new_end;
                    next = new_next;
                    was_break = forced;
                }
            }
        }
        index += 1;
    }

    if next <= state.item_index {
        start = state.item_index;
        end = start + 1;
        next = end;
        was_break = input.items[start].is_forced_break();
        if was_break { end = start; }
    }
    let forced_break_index = if was_break {
        (end..next).find(|&index| input.items[index].is_forced_break())
    } else { None };
    let metrics_end = forced_break_index
        .filter(|&index| matches!(input.items[index].kind, InlineItemKind::ElementBreak { .. }))
        .map_or(end, |index| index + 1);
    scratch.metric_overrides.retain(|entry| entry.0 >= start && entry.0 < end);
    scratch.selected_atomics.retain(|entry| entry.0 >= start && entry.0 < end);
    let continuation_leading = input.continuations.map_or(0.0, |plan| plan.state(start).leading);
    let continuation_trailing = input.continuations.map_or(0.0, |plan| plan.state(end).trailing);
    let origin = line_origin(input, left, right);
    // css-text-4 §8.1: `text-spacing-trim` at this line's edges.
    let (leading_trim, trailing_trim) = super::line_edge_trims(&input.items[..input.source_end], start, end);
    // css-text-3 §5.4: a line broken at a soft hyphen shows a hyphen.
    let soft_hyphen = super::line_soft_hyphen(input.items, start, end, !was_break && next < input.source_end);
    // css-text-3 §4.1.2 phase II: collapsible spaces at the beginning of a
    // line are removed, also after inline-box start edges (a border or
    // padding is not content): `<span><span style=border-left:..>  </span>
    // N</span>` puts N right after the border (WPT
    // `line-edge-white-space-collapse-002`). The breaker skips only spaces
    // before the first edge.
    let leading_spaces_end = (start..end).take_while(|&index| super::removable_at_line_start(&input.items[index]))
        .last().map(|index| index + 1)
        .filter(|&stop| (start..stop).any(|index| input.items[index].is_space && input.items[index].advance != 0.0));
    if input.has_tabs || !scratch.metric_overrides.is_empty() || leading_trim.is_some() || trailing_trim.is_some()
        || soft_hyphen.is_some() || leading_spaces_end.is_some()
    {
        let mut position = continuation_leading + origin;
        for index in start..end {
            let advance = match leading_trim {
                Some((at, advance)) if at == index => advance,
                _ => advance_at(input, scratch, index, position),
            };
            scratch.advances.push(advance);
            position += advance;
        }
        if let Some((at, amount, always)) = trailing_trim {
            let first = (start..end).find(|&index| inline_item_has_visible_flow_content(&input.items[index]));
            let content = first.map_or(0.0, |first| scratch.advances[first - start..=at - start].iter().sum::<f32>())
                + continuation_leading + continuation_trailing;
            if always || content > available + 0.01 { scratch.advances[at - start] -= amount; }
        }
        if let Some((at, width)) = soft_hyphen { scratch.advances[at - start] = width; }
        if let Some(stop) = leading_spaces_end {
            for index in start..stop {
                if input.items[index].is_space { scratch.advances[index - start] = 0.0; }
            }
        }
    }
    let block_terminated = next < input.source_end
        && matches!(input.items[next].kind, InlineItemKind::Block { .. });
    let phantom = (!was_break || block_terminated)
        && !(start..end).any(|index| inline_item_has_visible_flow_content(&input.items[index]));

    let mut line = LineStep {
        start, end, next_start: next, was_break, forced_break_index,
        y: state.cursor_y, left, right, align_width: (right - left).max(0.0),
        continuation_leading, continuation_trailing,
        content_width: 0.0, metrics: LineMetrics::default(), text_fit: 1.0, fit_raw: None,
    };
    state.item_index = next;
    if phantom {
        for index in start..end {
            if matches!(input.items[index].kind, InlineItemKind::OutOfFlow { .. }) {
                scratch.static_positions.push(StaticPosition { index,
                    x: input.content_x + if input.is_rtl { right } else { left }, y: state.cursor_y });
            }
        }
        return Ok(StepOutcome::Phantom(line));
    }

    let forced_line_end = was_break || next >= input.source_end;
    if let Some(fit) = input.text_fit {
        line.fit_raw = line_fit_raw(input, &fit, scratch, start, end, line.align_width,
            continuation_leading + continuation_trailing);
        use crate::css::text_spacing::TextFitMethod;
        line.text_fit = match fit.forced {
            Some(factor) => factor,
            None => match fit.fit.method() {
                TextFitMethod::Consistent => 1.0,
                TextFitMethod::PerLine if forced_line_end => 1.0,
                _ => line.fit_raw.map_or(1.0, |raw| fit.fit.clamp(raw)),
            },
        };
        if line.text_fit != 1.0 { apply_text_fit(input, &fit, scratch, start, end, line.text_fit); }
    }
    let strut_fixed = input.text_fit.is_some_and(|fit| fit.strut_fixed_line_height);
    line.metrics = measure(&LineMetricRequest { start, end: metrics_end,
        items: input.items, overrides: &scratch.metric_overrides, text_fit: (line.text_fit, strut_fixed) });
    // css-text-3 §5.4: the shown hyphen's own faces (`EdgeTrim::Hyphen`
    // `rise`/`sink`) count for this line only. A local override list keeps
    // the step recordable by the decision cache, whose replay carries these
    // metrics (WPT `hyphenate-character-005`).
    if let Some((at, _)) = soft_hyphen
        && at < metrics_end
        && let super::EdgeTrim::Hyphen { rise, sink, .. } = input.items[at].edge_trim
        && (rise > 0 || sink > 0)
    {
        let mut overrides = scratch.metric_overrides.clone();
        let own = effective_metrics(input.items, &overrides, at);
        let (rise, sink) = (f32::from(rise), f32::from(sink));
        let (ascent, descent) = (own.ascent + rise, own.descent + sink);
        overrides.push((at, ItemMetrics { ascent, descent, height: own.height.max(ascent + descent), ..own }));
        line.metrics = measure(&LineMetricRequest { start, end: metrics_end,
            items: input.items, overrides: &overrides, text_fit: (line.text_fit, strut_fixed) });
    }
    let first = (start..end).find(|&index| inline_item_has_visible_flow_content(&input.items[index]));
    let last = (start..end).rfind(|&index| inline_item_has_visible_flow_content(&input.items[index]));
    let line_advance = |index: usize| {
        if scratch.advances.is_empty() { input.items[index].advance }
        else { scratch.advances[index - start] }
    };
    if let Some((first, last)) = first.zip(last) {
        // Collapsible spaces after the last content, before closing inline
        // edges, are removed (`last_inline_content_index`).
        let content_end = super::last_inline_content_index(&input.items[start..end]).map(|at| start + at);
        line.content_width = (first..=last)
            .filter(|&index| !input.items[index].is_space || content_end.is_some_and(|at| index <= at))
            .map(line_advance).sum();
    }
    line.content_width += continuation_leading + continuation_trailing;
    {
        // The line's trailing hangable glyphs, last first: preserved spaces
        // right before a forced break hang conditionally (only the part that
        // does not fit), the glyphs before them (other space separators,
        // spaces followed by one) unconditionally, but only when every
        // conditional one after them hangs (css-text-3 §4.1.3 step 4 and
        // §8.2 "conditionally hang"; WPT `hanging-whitespace-002/003`).
        let (mut conditional, mut unconditional, mut counted) = (0.0f32, 0.0f32, 0.0f32);
        if let Some((first, last)) = first.zip(last) {
            let content_end = super::last_inline_content_index(&input.items[start..end]).map(|at| start + at);
            let mut in_conditional = forced_line_end;
            // From the line's end: preserved spaces after the last visible
            // content count too (they are not in `content_width`); breaks
            // and empty edges are passed over.
            // Hanging spaces a break passed over sit between `end` and
            // `next` (before the forced break).
            for index in (first..next.max(end)).rev() {
                let item = &input.items[index];
                if item.is_forced_break() || matches!(item.kind, InlineItemKind::InlineBox { .. }
                    | InlineItemKind::Text { text_len: 0, .. }) && item.advance == 0.0 { continue; }
                if !(item.hang_at_line_end || item.is_space) { break; }
                // Removed collapsible spaces take no room.
                if item.is_space && !item.hang_at_line_end && !content_end.is_some_and(|at| index <= at) { continue; }
                // Preserved spaces are `hang_at_line_end` text, not
                // `is_space`; other separators carry an unconditional hang.
                if in_conditional && !(item.hang_at_line_end && !item.is_space
                    && !matches!(item.edge_trim, super::EdgeTrim::Hang { unconditional: true, .. }))
                {
                    in_conditional = false;
                }
                let advance = if index < end { line_advance(index) } else { item.advance };
                if index <= last { counted += advance; }
                if in_conditional { conditional += advance; } else { unconditional += advance; }
            }
        }
        let without_hanging = (line.content_width - counted).max(0.0);
        line.content_width = if conditional > 0.0 {
            let room = line.align_width - without_hanging - unconditional;
            if room <= 0.0 { without_hanging } else { without_hanging + unconditional + conditional.min(room) }
        } else { without_hanging };
    }

    for index in start..end {
        if matches!(input.items[index].kind, InlineItemKind::Atomic { .. }) {
            if let Some(&entry) = scratch.selected_atomics.iter().find(|entry| entry.0 == index) {
                scratch.atomic_uses.push(entry);
            } else if let Some(width) = input.prepared.get(index)
                .and_then(|entry| entry.atomic.as_ref()).and_then(|atomic| atomic.measured_at)
            {
                scratch.atomic_uses.push((index, width));
            }
        }
    }
    if let Some(context) = floats.as_deref_mut() {
        for &index in &deferred {
            place_float(input, index, line.y + line.metrics.height, context, scratch);
        }
    }
    state.cursor_y += line.metrics.height;
    state.is_first_line = false;
    state.indented = false;
    Ok(StepOutcome::Line(line))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{Display, EmergencyBreak, TabStop};
    use crate::layout::{FloatSide, LayoutEngine};

    fn item(advance: f32) -> InlineItem {
        InlineItem { kind: InlineItemKind::Text { text_start: 0, text_len: 1,
            path: Vec::new(), tab_stop: None }, advance, ascent: 8.0, descent: 2.0,
            height: 10.0, is_space: false, breakable: true, break_after: false,
            hang_at_line_end: false, inline_box_end: false, emergency_break: EmergencyBreak::None, edge_trim: Default::default() }
    }

    fn inputs<'a>(items: &'a [InlineItem], prepared: &'a [PreparedItem]) -> StepInputs<'a> {
        StepInputs { items, prepared, continuations: None, source_end: items.len(),
            content_x: 0.0, content_width: 100.0, estimated_line_height: 10.0,
            text_indent: 0.0, is_rtl: false, allows_wrap: true,
            has_tabs: items.iter().any(|item| matches!(item.kind,
                InlineItemKind::Text { tab_stop: Some(_), .. })), cancellation: None, text_fit: None }
    }

    fn state() -> StepState {
        StepState { item_index: 0, cursor_y: 0.0, is_first_line: true, indented: true }
    }

    fn measure(request: &LineMetricRequest<'_>) -> LineMetrics {
        let mut ascent = 8.0_f32;
        let mut descent = 2.0_f32;
        for index in request.start..request.end {
            let metrics = request.metrics(index);
            ascent = ascent.max(metrics.ascent);
            descent = descent.max(metrics.descent);
        }
        LineMetrics { height: ascent + descent, ascent, descent, ruby: Default::default(), edge_subtrees: false }
    }

    fn prepared_float(side: FloatSide, width: f32, height: f32) -> PreparedItem {
        PreparedItem { float: Some(PreparedFloat::new(&LayoutEngine::new(), 16.0, width, height,
            side, "none", 0.0, None)), atomic: None }
    }

    #[test]
    fn pure_step_leading_float_residual_and_mid_line_defer() {
        let mut float = item(0.0);
        float.kind = InlineItemKind::Float { path: vec![0] };
        float.breakable = false;
        let items = [float.clone(), item(30.0), item(30.0), item(30.0)];
        let prepared = [prepared_float(FloatSide::Left, 40.0, 10.0)];
        let input = inputs(&items, &prepared);
        let mut cursor = state();
        let mut floats = FloatContext::default();
        let mut scratch = StepScratch::default();
        let StepOutcome::Line(line) = next_line_step(&input, &mut cursor, Some(&mut floats),
            LineConstraint::RemainingSpace(10.0), &mut scratch, &mut measure).unwrap()
        else { panic!("expected line"); };
        assert_eq!((line.start, line.end, line.left), (1, 2, 40.0));
        assert!(scratch.advances.is_empty());
        assert_eq!(line.content_width, 30.0);
        assert_eq!(line.align_width, 60.0);
        assert_eq!(scratch.float_placements.len(), 1);
        assert_eq!(floats.floats.len(), 1);

        let items = [item(70.0), float, item(20.0)];
        let prepared = [PreparedItem::default(), prepared_float(FloatSide::Right, 40.0, 10.0)];
        let input = inputs(&items, &prepared);
        let mut cursor = state();
        let mut floats = FloatContext::default();
        let StepOutcome::Line(line) = next_line_step(&input, &mut cursor, Some(&mut floats),
            LineConstraint::Auto, &mut scratch, &mut measure).unwrap()
        else { panic!("expected line"); };
        assert_eq!((line.end, line.next_start), (1, 1));
        assert!(floats.floats.is_empty());
        assert!(scratch.float_placements.is_empty());
    }

    #[test]
    fn pure_step_atomic_request_rolls_back_leading_and_mid_floats_and_retries_overfull_variant() {
        for leading in [true, false] {
            let mut float = item(0.0);
            float.kind = InlineItemKind::Float { path: vec![0] };
            float.breakable = false;
            let mut atomic = item(120.0);
            atomic.kind = InlineItemKind::Atomic { path: vec![1], display: Display::Inline };
            let items = if leading { vec![float, atomic] } else { vec![item(10.0), float, atomic] };
            let float_index = usize::from(!leading);
            let atomic_index = float_index + 1;
            let mut prepared = vec![PreparedItem::default(); items.len()];
            prepared[float_index] = prepared_float(FloatSide::Left, 40.0, 10.0);
            prepared[atomic_index].atomic = Some(AtomicPreparation::default());
            let mut cursor = state();
            let checkpoint = cursor;
            let mut floats = FloatContext::default();
            floats.origin_x = 7.0;
            let mut scratch = StepScratch::default();
            let error = next_line_step(&inputs(&items, &prepared), &mut cursor, Some(&mut floats),
                LineConstraint::Auto, &mut scratch, &mut measure).unwrap_err();
            let StepError::NeedsAtomicMeasurement { index, available } = error else { panic!("expected request"); };
            assert_eq!((index, available), (atomic_index, 60.0));
            assert_eq!((cursor.item_index, cursor.cursor_y, cursor.is_first_line),
                (checkpoint.item_index, checkpoint.cursor_y, checkpoint.is_first_line));
            assert_eq!(floats.origin_x, 7.0);
            assert!(floats.floats.is_empty());
            assert!(scratch.float_placements.is_empty());
            assert!(scratch.metric_overrides.is_empty());
            assert!(scratch.atomic_uses.is_empty());
            prepared[index].atomic.as_mut().unwrap().variants.push(AtomicVariant {
                available, metrics: ItemMetrics { advance: 65.0, ascent: 8.0, descent: 2.0, height: 10.0 },
            });
            let mut result = next_line_step(&inputs(&items, &prepared), &mut cursor, Some(&mut floats),
                LineConstraint::Auto, &mut scratch, &mut measure);
            if leading {
                assert_eq!(result.unwrap_err(), StepError::NeedsAtomicMeasurement { index, available: 100.0 });
                prepared[index].atomic.as_mut().unwrap().variants.push(AtomicVariant {
                    available: 100.0, metrics: ItemMetrics { advance: 110.0, ascent: 8.0, descent: 2.0, height: 10.0 },
                });
                result = next_line_step(&inputs(&items, &prepared), &mut cursor, Some(&mut floats),
                    LineConstraint::Auto, &mut scratch, &mut measure);
            }
            assert!(result.is_ok(), "a known width must not request the same measurement again: {result:?}");
            assert_eq!(floats.floats.len(), 1);
            if !leading {
                let StepOutcome::Line(line) = result.unwrap() else { panic!("expected retained prefix"); };
                assert_eq!((line.end, line.next_start), (atomic_index, atomic_index));
                assert!(scratch.atomic_uses.is_empty(), "deferred suffix geometry must not commit");
            }
        }
    }

    #[test]
    fn pure_step_forced_break_does_not_measure_or_clear_for_later_atomic() {
        let mut float = item(0.0);
        float.kind = InlineItemKind::Float { path: vec![0] };
        float.breakable = false;
        let mut forced = item(0.0);
        forced.kind = InlineItemKind::ElementBreak { path: vec![1] };
        let mut atomic = item(100.0);
        atomic.kind = InlineItemKind::Atomic { path: vec![2], display: Display::Inline };
        let items = [float, forced, atomic];
        let prepared = [prepared_float(FloatSide::Left, 40.0, 10.0), PreparedItem::default(),
            PreparedItem { float: None, atomic: Some(AtomicPreparation::default()) }];
        let input = inputs(&items, &prepared);
        let mut cursor = state();
        let mut floats = FloatContext::default();
        let mut scratch = StepScratch::default();
        let StepOutcome::Line(line) = next_line_step(&input, &mut cursor, Some(&mut floats),
            LineConstraint::Auto, &mut scratch, &mut measure).unwrap()
        else { panic!("expected forced blank line"); };
        assert_eq!((line.start, line.end, line.y, line.was_break), (1, 1, 0.0, true));
        assert_eq!((cursor.item_index, cursor.cursor_y), (2, 10.0));
        assert!(scratch.metric_overrides.is_empty());
        assert!(scratch.atomic_uses.is_empty());
        let StepOutcome::Line(line) = next_line_step(&input, &mut cursor, Some(&mut floats),
            LineConstraint::Auto, &mut scratch, &mut measure).unwrap()
        else { panic!("expected original full-band atomic"); };
        assert_eq!((line.start, line.end, line.y, line.content_width), (2, 3, 10.0, 100.0));
        assert!(scratch.metric_overrides.is_empty());

        let mut blocked = items.to_vec();
        blocked[1].kind = InlineItemKind::Block { path: vec![1] };
        let mut cursor = state();
        let mut floats = FloatContext::default();
        assert!(matches!(next_line_step(&inputs(&blocked, &prepared), &mut cursor, Some(&mut floats),
            LineConstraint::Auto, &mut scratch, &mut measure).unwrap(), StepOutcome::Block { index: 1 }));
        assert_eq!(cursor.cursor_y, 0.0);
        assert!(scratch.metric_overrides.is_empty());
    }

    #[test]
    fn pure_step_band_changes_reselect_immutable_atomic_metrics() {
        let mut float = item(0.0);
        float.kind = InlineItemKind::Float { path: vec![0] };
        float.breakable = false;
        let mut atomic = item(90.0);
        atomic.kind = InlineItemKind::Atomic { path: vec![1], display: Display::Inline };
        let items = [float, atomic];
        let prepared = [prepared_float(FloatSide::Left, 40.0, 10.0),
            PreparedItem { float: None, atomic: Some(AtomicPreparation {
                variants: vec![AtomicVariant { available: 60.0,
                    metrics: ItemMetrics { advance: 65.0, ascent: 8.0, descent: 2.0, height: 10.0 } }],
                ..Default::default()
            }) }];
        let input = inputs(&items, &prepared);
        let mut scratch = StepScratch::default();
        for _ in 0..2 {
            prepare_first_atomic(&input, 1, 60.0, &mut scratch).unwrap();
            assert_eq!(scratch.metric_overrides.len(), 1);
            assert_eq!(scratch.metric_overrides[0].1.advance, 65.0);
        }
        prepare_first_atomic(&input, 1, 100.0, &mut scratch).unwrap();
        assert!(scratch.metric_overrides.is_empty());
        assert!(scratch.selected_atomics.is_empty());
        let mut cursor = state();
        let mut floats = FloatContext::default();
        let StepOutcome::Line(line) = next_line_step(&input, &mut cursor, Some(&mut floats),
            LineConstraint::Auto, &mut scratch, &mut measure).unwrap()
        else { panic!("expected widened-band line"); };
        assert_eq!((line.y, line.align_width, line.content_width), (10.0, 100.0, 90.0));
        assert!(scratch.metric_overrides.is_empty());
        assert!(scratch.atomic_uses.is_empty());
        assert!(scratch.advances.is_empty());
        assert_eq!(items[1].advance, 90.0);
    }

    #[test]
    fn pure_step_live_atomic_restoration_precedes_cache_reuse_and_requires_metrics() {
        let mut atomic = item(90.0);
        atomic.kind = InlineItemKind::Atomic { path: vec![0], display: Display::Inline };
        let items = [atomic];
        let mut prepared = [PreparedItem { float: None, atomic: Some(AtomicPreparation {
            measured_at: Some(100.0), live_width: Some(60.0),
            variants: vec![AtomicVariant { available: 100.0,
                metrics: ItemMetrics { advance: 85.0, ascent: 8.0, descent: 2.0, height: 10.0 } }],
        }) }];
        let mut cursor = state();
        let mut floats = FloatContext::default();
        let mut scratch = StepScratch::default();
        assert_eq!(next_line_step(&inputs(&items, &prepared), &mut cursor, Some(&mut floats),
            LineConstraint::Auto, &mut scratch, &mut measure).unwrap_err(),
            StepError::NeedsAtomicMeasurement { index: 0, available: 100.0 });
        assert_eq!(cursor.item_index, 0);
        assert!(scratch.metric_overrides.is_empty());
        prepared[0].atomic.as_mut().unwrap().live_width = Some(100.0);
        let StepOutcome::Line(line) = next_line_step(&inputs(&items, &prepared), &mut cursor, Some(&mut floats),
            LineConstraint::Auto, &mut scratch, &mut measure).unwrap()
        else { panic!("expected restored live width"); };
        assert_eq!(line.content_width, 85.0);
        assert_eq!(scratch.atomic_uses, [(0, 100.0)]);
        prepared[0].atomic.as_mut().unwrap().variants.clear();
        let mut cursor = state();
        assert_eq!(next_line_step(&inputs(&items, &prepared), &mut cursor, Some(&mut floats),
            LineConstraint::Auto, &mut scratch, &mut measure).unwrap_err(),
            StepError::NeedsAtomicMeasurement { index: 0, available: 100.0 });
    }

    #[test]
    fn pure_step_residual_candidates_reuse_physical_mid_float_atomic_width() {
        let mut float = item(0.0);
        float.kind = InlineItemKind::Float { path: vec![1] };
        float.breakable = false;
        let mut atomic = item(120.0);
        atomic.kind = InlineItemKind::Atomic { path: vec![2], display: Display::Inline };
        let items = [item(10.0), float, atomic];
        let prepared = [PreparedItem::default(), prepared_float(FloatSide::Right, 40.0, 20.0),
            PreparedItem { float: None, atomic: Some(AtomicPreparation {
                variants: vec![AtomicVariant { available: 60.0,
                    metrics: ItemMetrics { advance: 45.0, ascent: 8.0, descent: 2.0, height: 10.0 } }],
                ..Default::default()
            }) }];
        for residual in [0.0, 5.0, 15.0, 30.0] {
            let mut cursor = state();
            let mut floats = FloatContext::default();
            let mut scratch = StepScratch::default();
            let StepOutcome::Line(line) = next_line_step(&inputs(&items, &prepared), &mut cursor,
                Some(&mut floats), LineConstraint::RemainingSpace(residual), &mut scratch, &mut measure).unwrap()
            else { panic!("expected candidate line"); };
            assert_eq!(line.align_width, 60.0);
            assert_eq!(scratch.float_placements.len(), 1);
            if residual <= 5.0 {
                assert_eq!(line.end, 3);
                assert_eq!(scratch.atomic_uses, [(2, 60.0)]);
            } else {
                assert_eq!(line.end, 2);
                assert!(scratch.atomic_uses.is_empty());
            }
        }
    }

    /// A mid-line float fits against the physical line, not a balance
    /// candidate's narrowed one (WPT `text-wrap-balance-float-005`).
    #[test]
    fn pure_step_residual_candidates_fit_mid_line_floats_on_the_physical_line() {
        let mut float = item(0.0);
        float.kind = InlineItemKind::Float { path: vec![1] };
        float.breakable = false;
        let items = [item(50.0), float, item(10.0)];
        let prepared = [PreparedItem::default(), prepared_float(FloatSide::Right, 40.0, 20.0),
            PreparedItem::default()];
        for residual in [0.0, 30.0, 55.0] {
            let mut cursor = state();
            let mut floats = FloatContext::default();
            let mut scratch = StepScratch::default();
            let StepOutcome::Line(line) = next_line_step(&inputs(&items, &prepared), &mut cursor,
                Some(&mut floats), LineConstraint::RemainingSpace(residual), &mut scratch, &mut measure).unwrap()
            else { panic!("expected candidate line"); };
            // 50 + 40 fits the 100px line whatever the residual.
            assert_eq!(scratch.float_placements.len(), 1, "residual {residual}");
            assert_eq!(line.align_width, 60.0);
            assert_eq!(line.end, if residual == 0.0 { 3 } else { 2 }, "residual {residual}");
        }
        // Too wide for the physical line: deferred as before.
        let items = [item(70.0), items[1].clone(), item(10.0)];
        let mut cursor = state();
        let mut floats = FloatContext::default();
        let mut scratch = StepScratch::default();
        let StepOutcome::Line(line) = next_line_step(&inputs(&items, &prepared), &mut cursor,
            Some(&mut floats), LineConstraint::RemainingSpace(0.0), &mut scratch, &mut measure).unwrap()
        else { panic!("expected line"); };
        assert!(scratch.float_placements.is_empty());
        assert_eq!(line.end, 1);
    }

    #[test]
    fn pure_step_atomic_preparation_uses_once_indented_physical_bands() {
        for is_rtl in [false, true] {
            let mut float = item(0.0);
            float.kind = InlineItemKind::Float { path: vec![0] };
            float.breakable = false;
            let mut atomic = item(120.0);
            atomic.kind = InlineItemKind::Atomic { path: vec![1], display: Display::Inline };
            let items = [float, atomic];
            let mut prepared = [prepared_float(FloatSide::Left, 40.0, 20.0),
                PreparedItem { float: None, atomic: Some(AtomicPreparation::default()) }];
            let mut cursor = state();
            let mut floats = FloatContext::default();
            let mut scratch = StepScratch::default();
            let run = |prepared: &[PreparedItem], cursor: &mut StepState,
                floats: &mut FloatContext, scratch: &mut StepScratch| {
                let mut input = inputs(&items, prepared);
                input.text_indent = 10.0;
                input.is_rtl = is_rtl;
                next_line_step(&input, cursor, Some(floats),
                    LineConstraint::RemainingSpace(5.0), scratch, &mut measure)
            };
            assert_eq!(run(&prepared, &mut cursor, &mut floats, &mut scratch).unwrap_err(),
                StepError::NeedsAtomicMeasurement { index: 1, available: 50.0 });
            prepared[1].atomic.as_mut().unwrap().variants.push(AtomicVariant {
                available: 50.0, metrics: ItemMetrics { advance: 55.0, ascent: 8.0, descent: 2.0, height: 10.0 },
            });
            assert_eq!(run(&prepared, &mut cursor, &mut floats, &mut scratch).unwrap_err(),
                StepError::NeedsAtomicMeasurement { index: 1, available: 90.0 });
            prepared[1].atomic.as_mut().unwrap().variants.push(AtomicVariant {
                available: 90.0, metrics: ItemMetrics { advance: 85.0, ascent: 8.0, descent: 2.0, height: 10.0 },
            });
            let StepOutcome::Line(line) = run(&prepared, &mut cursor, &mut floats, &mut scratch).unwrap()
            else { panic!("expected full physical band after clear"); };
            assert_eq!((line.y, line.align_width, line.content_width), (20.0, 90.0, 85.0));
            assert_eq!(scratch.atomic_uses, [(1, 90.0)]);

            let items = [items[1].clone()];
            let prepared = [PreparedItem { float: None, atomic: Some(AtomicPreparation::default()) }];
            let mut input = inputs(&items, &prepared);
            input.text_indent = 10.0;
            input.is_rtl = is_rtl;
            let mut cursor = state();
            assert_eq!(next_line_step(&input, &mut cursor, None, LineConstraint::RemainingSpace(20.0),
                &mut scratch, &mut measure).unwrap_err(),
                StepError::NeedsAtomicMeasurement { index: 0, available: 90.0 });
        }
    }

    #[test]
    fn pure_step_suffix_atomic_defers_only_at_wrapping_opportunity() {
        for (allows_wrap, breakable) in [(true, true), (false, true), (true, false)] {
            let mut float = item(0.0);
            float.kind = InlineItemKind::Float { path: vec![1] };
            float.breakable = false;
            let mut atomic = item(65.0);
            atomic.kind = InlineItemKind::Atomic { path: vec![2], display: Display::InlineBlock };
            atomic.breakable = breakable;
            let items = [item(10.0), float, atomic];
            let prepared = [PreparedItem::default(), prepared_float(FloatSide::Right, 40.0, 20.0)];
            let mut input = inputs(&items, &prepared);
            input.allows_wrap = allows_wrap;
            let mut cursor = state();
            let mut floats = FloatContext::default();
            let mut scratch = StepScratch::default();
            let StepOutcome::Line(line) = next_line_step(&input, &mut cursor, Some(&mut floats),
                LineConstraint::Auto, &mut scratch, &mut measure).unwrap()
            else { panic!("expected prefix line"); };
            let deferred = allows_wrap && breakable;
            assert_eq!((line.end, line.next_start), if deferred { (2, 2) } else { (3, 3) });
            assert_eq!(line.content_width, if deferred { 10.0 } else { 75.0 });
            assert_eq!(scratch.float_placements.len(), 1);
            assert_eq!(floats.floats.len(), 1);
            if deferred {
                let StepOutcome::Line(next) = next_line_step(&input, &mut cursor, Some(&mut floats),
                    LineConstraint::Auto, &mut scratch, &mut measure).unwrap()
                else { panic!("expected atomic after float clears"); };
                assert_eq!((next.start, next.end, next.y, next.content_width), (2, 3, 20.0, 65.0));
                assert!(scratch.float_placements.is_empty());
                assert_eq!(floats.floats.len(), 1);
            }
        }
    }

    #[test]
    fn pure_step_suffix_keeps_clone_and_sliced_opening_edges_with_atomic() {
        use super::super::InlineContinuationPlan;
        for cloned in [false, true] {
            let mut float = item(0.0);
            float.kind = InlineItemKind::Float { path: vec![1] };
            float.breakable = false;
            let mut opening = item(5.0);
            opening.kind = InlineItemKind::Text { text_start: 0, text_len: 0,
                path: vec![2], tab_stop: None };
            opening.breakable = false;
            opening.ascent = 0.0;
            opening.descent = 0.0;
            opening.height = 0.0;
            let mut atomic = item(50.0);
            atomic.kind = InlineItemKind::Atomic { path: vec![2, 0], display: Display::InlineBlock };
            let mut closing = opening.clone();
            closing.inline_box_end = true;
            let items = [item(10.0), float, opening, atomic, closing];
            let prepared = [PreparedItem::default(), prepared_float(FloatSide::Right, 40.0, 20.0)];
            let mut plan = InlineContinuationPlan::default();
            if cloned {
                let owner = plan.begin(&[2], 2, 5.0, 5.0);
                plan.end(owner, 5);
                plan.finish();
            }
            let mut input = inputs(&items, &prepared);
            if cloned { input.continuations = Some(plan.view(0)); }
            let mut cursor = state();
            let mut floats = FloatContext::default();
            let mut scratch = StepScratch::default();
            let StepOutcome::Line(line) = next_line_step(&input, &mut cursor, Some(&mut floats),
                LineConstraint::Auto, &mut scratch, &mut measure).unwrap()
            else { panic!("expected prefix line"); };
            assert_eq!((line.end, line.next_start, line.content_width), (2, 2, 10.0),
                "opening decoration must accompany the deferred Atomic; clone={cloned}");
            assert_eq!(scratch.float_placements.len(), 1);
            let StepOutcome::Line(line) = next_line_step(&input, &mut cursor, Some(&mut floats),
                LineConstraint::Auto, &mut scratch, &mut measure).unwrap()
            else { panic!("expected complete decorated Atomic"); };
            assert_eq!((line.start, line.end, line.y, line.content_width), (2, 5, 10.0, 60.0));
            assert!(scratch.float_placements.is_empty());
            assert_eq!(floats.floats.len(), 1);
        }
    }

    #[test]
    fn pure_step_phantom_forced_break_and_source_limit() {
        let mut marker = item(0.0);
        marker.kind = InlineItemKind::OutOfFlow { path: vec![0] };
        let mut space = item(5.0);
        space.is_space = true;
        let mut forced = item(0.0);
        forced.kind = InlineItemKind::ElementBreak { path: vec![1] };
        let items = [marker.clone(), space.clone(), forced, space.clone(), item(10.0)];
        let mut input = inputs(&items, &[]);
        input.source_end = 3;
        let mut cursor = state();
        let mut scratch = StepScratch::default();
        let mut metric_end = 0;
        let StepOutcome::Line(line) = next_line_step(&input, &mut cursor, None,
            LineConstraint::Auto, &mut scratch, &mut |request| {
                metric_end = request.end;
                measure(request)
            }).unwrap()
        else { panic!("forced blank line must have strut metrics"); };
        assert_eq!((line.forced_break_index, cursor.item_index), (Some(2), 3));
        assert_eq!(metric_end, 3, "the consumed BR contributes its own line metrics");
        assert_eq!(cursor.cursor_y, 10.0);
        assert!(matches!(next_line_step(&input, &mut cursor, None,
            LineConstraint::Auto, &mut scratch, &mut measure).unwrap(), StepOutcome::End));

        let items = [marker, space];
        let mut cursor = state();
        assert!(matches!(next_line_step(&inputs(&items, &[]), &mut cursor, None,
            LineConstraint::Auto, &mut scratch, &mut measure).unwrap(), StepOutcome::Phantom(_)));
        assert_eq!(cursor.cursor_y, 0.0);
        assert!(cursor.is_first_line);
        assert_eq!(scratch.static_positions.len(), 1);
    }

    #[test]
    fn pure_step_rtl_indent_tabs_use_scratch_without_mutating_source() {
        let mut tab = item(8.0);
        tab.kind = InlineItemKind::Text { text_start: 0, text_len: 1, path: Vec::new(),
            tab_stop: Some(TabStop { interval: 40.0, minimum: 5.0 }) };
        let items = [tab, item(10.0)];
        let mut input = inputs(&items, &[]);
        input.is_rtl = true;
        input.text_indent = 10.0;
        let mut cursor = state();
        let mut scratch = StepScratch::default();
        let StepOutcome::Line(line) = next_line_step(&input, &mut cursor, None,
            LineConstraint::Auto, &mut scratch, &mut measure).unwrap()
        else { panic!("expected line"); };
        assert_eq!(line.right, 90.0);
        assert_eq!(scratch.advances, [30.0, 10.0]);
        assert_eq!(line.content_width, 40.0);
        assert_eq!(items[0].advance, 8.0);
    }

    #[test]
    fn pure_step_plain_advances_stay_empty_with_hanging_widths_and_reused_capacity() {
        let mut scratch = StepScratch::default();
        scratch.advances = vec![999.0; 8];
        let capacity = scratch.advances.capacity();
        for soft_wrap in [false, true] {
            let mut hanging = item(20.0);
            hanging.hang_at_line_end = true;
            hanging.breakable = false;
            let mut items = vec![item(30.0), hanging];
            if soft_wrap { items.push(item(30.0)); }
            let mut input = inputs(&items, &[]);
            input.content_width = 40.0;
            assert!(!input.has_tabs);
            let mut cursor = state();
            let StepOutcome::Line(line) = next_line_step(&input, &mut cursor, None,
                LineConstraint::Auto, &mut scratch, &mut measure).unwrap()
            else { panic!("expected line"); };
            assert_eq!((line.start, line.end), (0, 2));
            assert_eq!(line.content_width, if soft_wrap { 30.0 } else { 40.0 });
            assert_eq!(line.was_break, false);
            assert!(scratch.advances.is_empty());
            assert_eq!(scratch.advances.capacity(), capacity);
            assert_eq!(items[1].advance, 20.0);
        }
    }

    #[test]
    fn pure_step_float_clear_retry_and_nowrap_follow_existing_band_rules() {
        for allows_wrap in [true, false] {
            let mut float = item(0.0);
            float.kind = InlineItemKind::Float { path: vec![0] };
            float.breakable = false;
            let items = [float, item(70.0)];
            let prepared = [prepared_float(FloatSide::Right, 40.0, 20.0)];
            let mut input = inputs(&items, &prepared);
            input.allows_wrap = allows_wrap;
            let mut cursor = state();
            let mut floats = FloatContext::default();
            let mut scratch = StepScratch::default();
            let StepOutcome::Line(line) = next_line_step(&input, &mut cursor, Some(&mut floats),
                LineConstraint::Auto, &mut scratch, &mut measure).unwrap()
            else { panic!("expected line"); };
            assert_eq!(line.y, if allows_wrap { 20.0 } else { 0.0 });
            assert_eq!(line.align_width, if allows_wrap { 100.0 } else { 60.0 });
            assert_eq!(scratch.float_placements.len(), 1);
            assert_eq!(floats.floats.len(), 1);
        }
    }

    #[test]
    fn pure_step_skips_collapsed_spaces_before_leading_float_and_honors_source_end() {
        let mut space = item(5.0);
        space.is_space = true;
        let mut float = item(0.0);
        float.kind = InlineItemKind::Float { path: vec![1] };
        float.breakable = false;
        let items = [space, float, item(70.0)];
        let prepared = [PreparedItem::default(), prepared_float(FloatSide::Left, 40.0, 20.0)];
        let mut input = inputs(&items, &prepared);
        let checks = std::cell::Cell::new(0usize);
        let cancel = || checks.set(checks.get() + 1);
        input.cancellation = Some(&cancel);
        let mut cursor = state();
        let mut floats = FloatContext::default();
        let mut scratch = StepScratch::default();
        let StepOutcome::Line(line) = next_line_step(&input, &mut cursor, Some(&mut floats),
            LineConstraint::Auto, &mut scratch, &mut measure).unwrap()
        else { panic!("expected line after leading float"); };
        assert_eq!((line.start, line.end, line.y), (2, 3, 20.0));
        assert_eq!(scratch.float_placements.len(), 1);
        assert_eq!(scratch.float_placements[0].index, 1);
        assert_eq!(scratch.float_placements[0].margin_rect.y, 0.0);
        assert!(checks.get() >= 3, "step, leading placement and clear retry must check cancellation");

        input.source_end = 1;
        let mut cursor = state();
        let mut floats = FloatContext::default();
        let outcome = next_line_step(&input, &mut cursor, Some(&mut floats),
            LineConstraint::Auto, &mut scratch, &mut |_| panic!("collapsed-only input has no line metrics"));
        assert!(matches!(outcome.unwrap(), StepOutcome::End));
        assert_eq!(cursor.item_index, 1);
        assert!(cursor.is_first_line);
        assert!(floats.floats.is_empty());
        assert!(scratch.float_placements.is_empty());
    }

    #[test]
    fn pure_step_cancellation_checks_long_mid_line_scans_without_allocated_callback() {
        let items = vec![item(1.0); 129];
        let mut input = inputs(&items, &[]);
        input.content_width = 1000.0;
        let checks = std::cell::Cell::new(0usize);
        let cancel = || checks.set(checks.get() + 1);
        input.cancellation = Some(&cancel);
        let mut cursor = state();
        let mut scratch = StepScratch::default();
        assert!(matches!(next_line_step(&input, &mut cursor, None,
            LineConstraint::Auto, &mut scratch, &mut measure).unwrap(), StepOutcome::Line(_)));
        assert_eq!(checks.get(), 4, "step entry plus scan checkpoints at 0, 64 and 128");
        assert_eq!(cursor.item_index, items.len());
        let before = checks.get();
        assert!(matches!(next_line_step(&input, &mut cursor, None,
            LineConstraint::Auto, &mut scratch, &mut measure).unwrap(), StepOutcome::End));
        assert_eq!(checks.get(), before + 1, "even an exhausted step checks cancellation");
    }

    #[test]
    fn pure_step_atomic_rollback_restores_spaces_skipped_before_float() {
        let mut space = item(5.0);
        space.is_space = true;
        let mut float = item(0.0);
        float.kind = InlineItemKind::Float { path: vec![1] };
        float.breakable = false;
        let mut atomic = item(120.0);
        atomic.kind = InlineItemKind::Atomic { path: vec![2], display: Display::Inline };
        let items = [space, float, atomic];
        let prepared = [PreparedItem::default(), prepared_float(FloatSide::Left, 40.0, 20.0),
            PreparedItem { float: None, atomic: Some(AtomicPreparation::default()) }];
        let mut cursor = state();
        let mut floats = FloatContext::default();
        let mut scratch = StepScratch::default();
        let result = next_line_step(&inputs(&items, &prepared), &mut cursor, Some(&mut floats),
            LineConstraint::Auto, &mut scratch, &mut |_| panic!("measurement request precedes line metrics"));
        assert_eq!(result.unwrap_err(), StepError::NeedsAtomicMeasurement { index: 2, available: 60.0 });
        assert_eq!((cursor.item_index, cursor.cursor_y, cursor.is_first_line), (0, 0.0, true));
        assert!(floats.floats.is_empty());
        assert!(scratch.float_placements.is_empty());
        assert!(scratch.advances.is_empty());
    }

    #[test]
    fn pure_step_continuation_breaks_match_shared_default_breaker() {
        use super::super::{CloneBoundaryState, InlineContinuationPlan, break_one_line_at_origin};
        let mut space = item(4.0);
        space.is_space = true;
        let items = [item(30.0), space, item(30.0), item(30.0)];
        let plan = InlineContinuationPlan { owners: Vec::new(), collecting: None,
            boundaries: vec![
                CloneBoundaryState { at: 0, leading: 5.0, trailing: 7.0, owner: None },
                CloneBoundaryState { at: items.len(), leading: 0.0, trailing: 0.0, owner: None },
            ] };
        for width in [40.0, 70.0, 120.0] {
            let mut input = inputs(&items, &[]);
            input.content_width = width;
            input.continuations = Some(plan.view(0));
            let mut cursor = state();
            let mut scratch = StepScratch::default();
            while cursor.item_index < items.len() {
                let expected = break_one_line_at_origin(&items, cursor.item_index,
                    width, 0.0, Some(plan.view(0)), true);
                let StepOutcome::Line(line) = next_line_step(&input, &mut cursor, None,
                    LineConstraint::Auto, &mut scratch, &mut measure).unwrap()
                else { panic!("expected line"); };
                assert_eq!((line.start, line.end, line.next_start, line.was_break), expected);
                assert_eq!(line.continuation_leading, plan.leading(line.start));
                assert_eq!(line.continuation_trailing, plan.trailing(line.end));
                assert!(scratch.advances.is_empty());
                let authored_width: f32 = items[line.start..line.end].iter().map(|item| item.advance).sum();
                assert_eq!(line.content_width, authored_width + plan.leading(line.start) + plan.trailing(line.end));
            }
        }
    }

    #[test]
    fn pure_step_mid_float_placement_and_atomic_commit_key_are_source_mapped() {
        let mut float = item(0.0);
        float.kind = InlineItemKind::Float { path: vec![1] };
        float.breakable = false;
        let mut atomic = item(120.0);
        atomic.kind = InlineItemKind::Atomic { path: vec![2], display: Display::Inline };
        let items = [item(10.0), float, atomic];
        let prepared = [PreparedItem::default(), prepared_float(FloatSide::Right, 40.0, 20.0),
            PreparedItem { float: None, atomic: Some(AtomicPreparation {
                measured_at: None, live_width: None, variants: vec![AtomicVariant { available: 60.0,
                    metrics: ItemMetrics { advance: 45.0, ascent: 8.0, descent: 2.0, height: 10.0 } }],
            }) }];
        let mut input = inputs(&items, &prepared);
        input.content_x = 30.0;
        let mut floats = FloatContext::default();
        floats.origin_x = 20.0;
        floats.origin_y = -5.0;
        let mut cursor = state();
        let mut scratch = StepScratch::default();
        let StepOutcome::Line(line) = next_line_step(&input, &mut cursor, Some(&mut floats),
            LineConstraint::Auto, &mut scratch, &mut measure).unwrap()
        else { panic!("expected line"); };
        assert_eq!((line.start, line.end, line.right), (0, 3, 60.0));
        assert_eq!(scratch.atomic_uses, [(2, 60.0)]);
        assert_eq!(scratch.advances, [10.0, 0.0, 45.0]);
        assert_eq!(scratch.float_placements.len(), 1);
        assert_eq!(scratch.float_placements[0].index, 1);
        assert_eq!(scratch.float_placements[0].margin_rect, Rect::new(90.0, 0.0, 40.0, 20.0));
        assert_eq!(items[2].advance, 120.0);
    }
}
