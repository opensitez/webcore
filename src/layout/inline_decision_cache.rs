//! Bounded memoization of pure line decisions, never retained DOM geometry.
//!
//! Keys describe prepared source and physical constraints. Entries contain no
//! owners, callbacks or resources, and replay always uses normal publication.
//! Atomic geometry, changed-source tails, floats, balancing and fragmentation
//! remain on the full path; this cache does not infer partial source matches.

use super::line_step::{LineStep, StaticPosition, StepOutcome, StepScratch, StepState};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

const MAX_PARAGRAPHS: usize = 8;
const MAX_STEPS: usize = 2048;
const MAX_ITEMS: usize = 32768;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Key {
    source: u64,
    items: usize,
    width: u32,
    indent: u32,
    strut: [u32; 2],
    clamp: Option<usize>,
}

impl Key {
    pub(super) fn new(source: u64, items: usize, width: f32, indent: f32,
        strut: (f32, f32), clamp: Option<usize>) -> Option<Self> {
        (source != 0 && items <= MAX_ITEMS
            && [width, indent, strut.0, strut.1].iter().all(|value| value.is_finite()))
            .then_some(Self { source, items, width: width.to_bits(), indent: indent.to_bits(),
                strut: [strut.0.to_bits(), strut.1.to_bits()], clamp })
    }
}

struct Entry {
    start: usize,
    first: bool,
    next: usize,
    next_first: bool,
    outcome: StepOutcome,
    advances: Vec<f32>,
    // Positions relative to the input content X and the entry cursor Y.
    static_positions: Vec<StaticPosition>,
}

thread_local! {
    static CACHE: RefCell<VecDeque<(Key, Rc<Vec<Entry>>)>> = const { RefCell::new(VecDeque::new()) };
    #[cfg(test)]
    static DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    #[cfg(test)]
    static WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
}

fn copy_line(line: &LineStep, y: f32) -> LineStep {
    let &LineStep { start, end, next_start, was_break, forced_break_index,
        y: _, left, right, align_width, continuation_leading, continuation_trailing,
        content_width, metrics, text_fit, fit_raw } = line;
    LineStep { start, end, next_start, was_break, forced_break_index,
        y, left, right, align_width, continuation_leading, continuation_trailing,
        content_width, metrics, text_fit, fit_raw }
}

fn copy_outcome(outcome: &StepOutcome, y: f32) -> StepOutcome {
    match outcome {
        StepOutcome::Line(line) => StepOutcome::Line(copy_line(line, y)),
        StepOutcome::Phantom(line) => StepOutcome::Phantom(copy_line(line, y)),
        StepOutcome::End => StepOutcome::End,
        StepOutcome::Block { index } => StepOutcome::Block { index: *index },
    }
}

pub(super) struct Pass {
    key: Option<Key>,
    retained: Option<Rc<Vec<Entry>>>,
    recorded: Vec<Entry>,
    index: usize,
}

impl Pass {
    pub(super) fn new(key: Option<Key>) -> Self {
        #[cfg(test)]
        let key = if DISABLED.with(|disabled| disabled.get()) { None } else { key };
        // Release the borrow before any layout or publication callback runs.
        let retained = key.and_then(|key| CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            let index = cache.iter().position(|entry| entry.0 == key)?;
            let entry = cache.remove(index)?;
            let retained = Rc::clone(&entry.1);
            cache.push_front(entry);
            Some(retained)
        }));
        Self { key, retained, recorded: Vec::new(), index: 0 }
    }

    pub(super) fn replay(&mut self, state: &mut StepState, content_x: f32,
        scratch: &mut StepScratch) -> Option<StepOutcome> {
        let entry = self.retained.as_ref()?.get(self.index)?;
        if entry.start != state.item_index || entry.first != state.is_first_line {
            // Never guess a source boundary after a diverging caller state.
            self.key = None;
            self.retained = None;
            return None;
        }
        scratch.clear();
        scratch.advances.extend_from_slice(&entry.advances);
        scratch.static_positions.extend(entry.static_positions.iter().map(|position|
            StaticPosition { index: position.index, x: content_x + position.x,
                y: state.cursor_y + position.y }));
        let outcome = copy_outcome(&entry.outcome, state.cursor_y);
        if let StepOutcome::Line(line) = &outcome { state.cursor_y += line.metrics.height; }
        state.item_index = entry.next;
        state.is_first_line = entry.next_first;
        // Recorded only without `text-indent` keywords, where the indent
        // follows the first line.
        state.indented = entry.next_first;
        self.index += 1;
        #[cfg(test)]
        WORK.with(|work| { let mut value = work.get(); value[0] += 1; work.set(value); });
        Some(outcome)
    }

    pub(super) fn record(&mut self, before: StepState, after: StepState, content_x: f32,
        outcome: &StepOutcome, scratch: &StepScratch) {
        if self.key.is_none() || self.retained.is_some() { return; }
        if self.recorded.len() == MAX_STEPS || !scratch.metric_overrides.is_empty()
            || !scratch.atomic_uses.is_empty() || !scratch.float_placements.is_empty()
            || matches!(outcome, StepOutcome::Block { .. })
        {
            self.key = None;
            self.recorded.clear();
            return;
        }
        self.recorded.push(Entry { start: before.item_index, first: before.is_first_line,
            next: after.item_index, next_first: after.is_first_line,
            outcome: copy_outcome(outcome, 0.0), advances: scratch.advances.clone(),
            static_positions: scratch.static_positions.iter().map(|position|
                StaticPosition { index: position.index, x: position.x - content_x,
                    y: position.y - before.cursor_y }).collect() });
    }

    pub(super) fn finish(self) {
        if self.retained.is_some() || self.recorded.is_empty() { return; }
        let Some(key) = self.key else { return; };
        CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            cache.retain(|entry| entry.0 != key);
            cache.push_front((key, Rc::new(self.recorded)));
            cache.truncate(MAX_PARAGRAPHS);
        });
    }
}

#[cfg(test)]
pub(super) fn record_step() {
    WORK.with(|work| { let mut value = work.get(); value[1] += 1; work.set(value); });
}

#[cfg(test)]
#[path = "inline_decision_cache_tests.rs"]
mod tests;
