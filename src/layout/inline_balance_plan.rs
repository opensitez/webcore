//! Retained line decisions: candidate work never publishes fragments or nodes.

use super::line_step::{LineConstraint, StepOutcome, StepScratch, StepState};
use super::{InlineItem, EmergencyBreak, MAX_BALANCED_LINES, BALANCE_WIDTH_SEARCH_STEPS,
    TextWrapStyle, trimmed_line_word_count};
use crate::layout::FloatContext;

pub(super) struct PlanEntry {
    pub(super) outcome: StepOutcome,
    pub(super) scratch: StepScratch,
    pub(super) state: StepState,
}

pub(super) struct LinePlan {
    pub(super) entries: Vec<PlanEntry>,
    pub(super) floats: Option<FloatContext>,
    pub(super) source_end: usize,
    pub(super) complete: bool,
}

impl LinePlan {
    pub(super) fn line_count(&self) -> usize {
        self.entries.iter().filter(|entry| matches!(entry.outcome, StepOutcome::Line(_))).count()
    }

    fn residual_variance(&self) -> f64 {
        let (mut count, mut mean, mut squares) = (0_u32, 0.0, 0.0);
        for entry in &self.entries {
            if let StepOutcome::Line(line) = &entry.outcome {
                let residual = f64::from((line.align_width - line.content_width).max(0.0));
                count += 1;
                let delta = residual - mean;
                mean += delta / f64::from(count);
                squares += delta * (residual - mean);
            }
        }
        if count == 0 { 0.0 } else { squares / f64::from(count) }
    }

    /// Line ends taken at `overflow-wrap` emergency boundaries: an item that
    /// starts a line without being a break opportunity.
    fn emergency_line_ends(&self, items: &[InlineItem]) -> Vec<usize> {
        self.entries.iter().filter_map(|entry| match &entry.outcome {
            StepOutcome::Line(line) => Some(line.end),
            _ => None,
        }).filter(|&end| end > 0 && end < items.len()
            && items[end].emergency_break != EmergencyBreak::None
            && !items[end].breakable && !items[end - 1].break_after).collect()
    }

    fn single_word_tail(&self, items: &[InlineItem]) -> bool {
        self.entries.iter().rev().find_map(|entry| {
            if let StepOutcome::Line(line) = &entry.outcome {
                Some(trimmed_line_word_count(&items[line.start..line.end]) == 1)
            } else { None }
        }).unwrap_or(false)
    }
}

pub(super) fn choose_plan(
    baseline: LinePlan,
    style: TextWrapStyle,
    items: &[InlineItem],
    target: Option<usize>,
    mut candidate: impl FnMut(LineConstraint, usize, usize) -> Option<LinePlan>,
) -> LinePlan {
    // `target`: the line count a line-clamp keeps, which balancing must
    // fill even when the unbalanced lines are fewer (their last kept line
    // holds only the block ellipsis; WPT css-text
    // `text-wrap-balance-line-clamp-003`). Any plan of that count beats
    // a baseline of another count.
    let baseline_count = baseline.line_count();
    let count = target.unwrap_or(baseline_count);
    if count <= 1 || count > MAX_BALANCED_LINES || !baseline.complete || baseline_count == 0 {
        return baseline;
    }
    let pretty = style == TextWrapStyle::Pretty;
    if pretty && (baseline_count != count || !baseline.single_word_tail(items)) { return baseline; }
    let mut best = baseline;
    let mut score = if baseline_count == count { best.residual_variance() } else { f64::INFINITY };
    if !pretty && score == 0.0 { return best; }
    // css-text-4 §5.2: balancing chooses among the available soft wrap
    // opportunities. A narrowed candidate must not break inside a word that
    // fits the real line (`overflow-wrap: break-word` is for words that do
    // not; WPT `text-wrap-balance-overflow-001`).
    let baseline_emergencies = best.emergency_line_ends(items);
    let mut has_pretty_tail = false;
    let mut low = 0.0;
    let mut high = best.entries.iter().filter_map(|entry| {
        if let StepOutcome::Line(line) = &entry.outcome { Some(line.align_width) }
        else { None }
    }).fold(0.0_f32, f32::max);
    let source_end = best.source_end;
    for _ in 0..BALANCE_WIDTH_SEARCH_STEPS {
        let residual = (low + high) * 0.5;
        let Some(trial) = candidate(LineConstraint::RemainingSpace(residual), source_end, count + 1)
        else { high = residual; continue; };
        let trial_count = trial.line_count();
        // Float placement and used heights can make feasibility nonmonotonic.
        // Search guides are only heuristics; the baseline remains a valid plan
        // and every replacement independently proves count and source coverage.
        if trial_count > count || !trial.complete { high = residual; }
        else { low = residual; }
        if trial_count != count || !trial.complete { continue; }
        if trial.emergency_line_ends(items).iter().any(|end| !baseline_emergencies.contains(end)) { continue; }
        let trial_score = trial.residual_variance();
        if pretty {
            if trial.single_word_tail(items) { continue; }
            if !has_pretty_tail || trial_score < score {
                best = trial;
                score = trial_score;
                has_pretty_tail = true;
            }
        } else if trial_score < score {
            best = trial;
            score = trial_score;
        }
    }
    best
}
