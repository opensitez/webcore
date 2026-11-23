//! Measured-line fragmentation for one horizontal, inline-only block.
//!
//! Local references: css-break-3, #widows-orphans and #unforced-breaks;
//! css-multicol-1, #cf and #pagination-and-overflow-outside-multicol.
//! Lines (including empty BR lines) are indivisible here. Shaping, forced column
//! breaks, nested blocks, and physical direction mapping belong to the caller.

use crate::types::LayoutLine;
use std::collections::VecDeque;
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LineColumnPlacement {
    pub column: usize,
    pub block_offset: f32,
}

#[derive(Debug)]
pub(super) struct InlineColumnPlan {
    pub placements: Vec<LineColumnPlacement>,
    /// Nonempty, contiguous ranges in logical order; unused columns are omitted.
    pub ranges: Vec<Range<usize>>,
    /// Fragmentainer height, not the extent of an overflowing indivisible line.
    pub height: f32,
}

/// Find the smallest representable balanced height for at most `nominal_columns`
/// columns, then cap it by `height_limit`. At a capped height, additional columns
/// are allowed. Auto fill without a limit uses one content-height column.
///
/// Orphans apply to the first fragment, widows to the last, and both to interior
/// fragments. If no complete partition can honor them at the chosen height,
/// CSS Break rule 3 is relaxed. No line is dropped or moved to an empty column.
/// Invalid negative/NaN metrics become zero; positive infinity saturates.
pub(super) fn fragment_lines(
    lines: &[LayoutLine],
    nominal_columns: usize,
    balance: bool,
    height_limit: Option<f32>,
    orphans: usize,
    widows: usize,
) -> InlineColumnPlan {
    fragment_lines_with_edges(lines, nominal_columns, balance, height_limit, orphans, widows,
        FragmentEdges::default())
}

/// Block-axis box edges around the fragmented lines (css-break-3
/// `box-decoration-break: slice`): `leading` (collapsed top margin, border
/// and padding) occupies the first column before line 0, `trailing` (bottom
/// padding and border) must fit after the last line, and `trailing_margin`
/// only extends an unbalanced, unlimited column; a balanced or capped column
/// may truncate it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct FragmentEdges {
    pub leading: f32,
    pub trailing: f32,
    pub trailing_margin: f32,
}

pub(super) fn fragment_lines_with_edges(
    lines: &[LayoutLine],
    nominal_columns: usize,
    balance: bool,
    height_limit: Option<f32>,
    orphans: usize,
    widows: usize,
    edges: FragmentEdges,
) -> InlineColumnPlan {
    if lines.is_empty() {
        return InlineColumnPlan {
            placements: Vec::new(),
            ranges: Vec::new(),
            height: 0.0,
        };
    }

    let mut search = LineSearch::new(lines, orphans.max(1), widows.max(1), edges);
    let mut height = {
        let mut total = search.total;
        total.add(MeasuredAdvance::from_height(metric(edges.trailing_margin)));
        total.ceil_height()
    };
    if balance {
        // Nonnegative finite f32 bit patterns are ordered by their value. Search
        // that discrete domain, avoiding tolerances that fail at tiny metrics.
        let columns = nominal_columns.max(1);
        // Like the atomic balancer (and Chrome 154), start from an equal share
        // of the whole flow, including a trailing margin that the balanced
        // column may then truncate, and grow only as far as the lines need.
        let mut low = (height / columns as f32).to_bits();
        let mut high = height.to_bits();
        while low < high {
            let middle = low + (high - low) / 2;
            let required = search.evaluate(f32::from_bits(middle));
            if required != usize::MAX && required <= columns {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        height = f32::from_bits(high);
    }
    if let Some(limit) = height_limit {
        height = height.min(metric(limit));
    }

    let strict = search.evaluate(height) != usize::MAX;
    let mut placements = Vec::with_capacity(lines.len());
    let mut ranges = Vec::with_capacity(nominal_columns.min(lines.len()));
    let mut start = 0;
    while start < lines.len() {
        let end = if strict {
            search.next[start]
        } else {
            // Rule 3 may be dropped when it cannot prevent overflow. An
            // indivisible oversized line still consumes this column, not next.
            search.ends[start].max(start + 1)
        };
        let column = ranges.len();
        let mut offset = if start == 0 { metric(edges.leading) as f64 } else { 0.0 };
        for line in &lines[start..end] {
            placements.push(LineColumnPlacement {
                column,
                block_offset: offset.min(f32::MAX as f64) as f32,
            });
            offset += metric(line.height) as f64;
        }
        ranges.push(start..end);
        start = end;
    }
    InlineColumnPlan {
        placements,
        ranges,
        height,
    }
}

/// Lines of a multicol container that an outer fragmentation context cuts
/// into rows of `columns` columns (css-multicol-1 §8, nested multicol): the
/// first row is `first_h` tall (what is left of the outer fragmentainer),
/// later ones `row_h`. Each row fills its columns; the row that takes the
/// last line is balanced when `balance`. Columns are numbered across rows
/// (`row * columns + index`). Returns the plan and each row's used height:
/// the full height for rows the flow continues past, and for the last row
/// its balanced height, or its tallest column with `column-fill: auto`.
pub(super) fn fragment_lines_in_rows(
    lines: &[LayoutLine],
    columns: usize,
    balance: bool,
    (first_h, row_h): (f32, f32),
    orphans: usize,
    widows: usize,
) -> (InlineColumnPlan, Vec<f32>) {
    let columns = columns.max(1);
    let mut placements = Vec::with_capacity(lines.len());
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut heights = Vec::new();
    let mut start = 0;
    while start < lines.len() {
        let height = metric(if heights.is_empty() { first_h } else { row_h });
        let rest = &lines[start..];
        let filled = fragment_lines(rest, columns, false, Some(height), orphans, widows);
        let last = filled.ranges.len() <= columns;
        let plan = if last && balance {
            fragment_lines(rest, columns, true, Some(height), orphans, widows)
        } else { filled };
        let taken = plan.ranges.len().min(columns);
        let end = plan.ranges[taken - 1].end;
        let mut tallest = 0.0f32;
        for (line, placement) in rest[..end].iter().zip(&plan.placements) {
            tallest = tallest.max(placement.block_offset + metric(line.height));
            placements.push(LineColumnPlacement {
                column: heights.len() * columns + placement.column,
                block_offset: placement.block_offset,
            });
        }
        let base = ranges.len();
        debug_assert_eq!(base, heights.len() * columns);
        ranges.extend(plan.ranges[..taken].iter().map(|range| range.start + start..range.end + start));
        // Filled columns run to the row end once the lines take more than
        // one of them, as a block flow's do (Chrome 157: two 50px lines in
        // the 90px left of an outer column make a 90px container; WPT
        // css-multicol `multicol-nested-020`).
        heights.push(if !last || !balance && taken > 1 { height }
            else if balance { plan.height } else { tallest.min(height) });
        start += end;
        if !last {
            // Rows the flow continues past keep all their columns, even
            // if a tall line left one of them empty.
            while ranges.len() < heights.len() * columns { ranges.push(start..start); }
        }
    }
    (InlineColumnPlan { placements, ranges, height: row_h }, heights)
}

fn metric(value: f32) -> f32 {
    value.max(0.0).min(f32::MAX)
}

fn exact_prefixes(heights: &[f32]) -> Option<Vec<f64>> {
    let mut min_unit = u32::MAX;
    let mut max_bit = 0u32;
    for &height in heights {
        if height == 0.0 {
            continue;
        }
        if !height.is_finite() || height < 0.0 {
            return None;
        }
        let exponent = (height.to_bits() >> 23) & 0xff;
        let shift = exponent.saturating_sub(1);
        min_unit = min_unit.min(shift);
        max_bit = max_bit.max(shift.saturating_add(24));
    }
    let count_bits = usize::BITS.saturating_sub(heights.len().saturating_sub(1).leading_zeros());
    // In units of 2^(min_unit - 149), every prefix is an integer requiring
    // at most this many bits. With <= 53 bits all additions AND differences
    // are exactly representable in f64; the exponent range is also sufficient.
    if min_unit != u32::MAX
        && max_bit.saturating_sub(min_unit).saturating_add(count_bits) > f64::MANTISSA_DIGITS
    {
        return None;
    }
    let mut prefix = Vec::with_capacity(heights.len().saturating_add(1));
    prefix.push(0.0);
    for &height in heights {
        prefix.push(prefix.last().unwrap() + height as f64);
    }
    Some(prefix)
}

// Every finite nonnegative f32 is an integer multiple of 2^-149, requiring
// at most 277 bits. Extra usize::BITS cover the sum of any addressable slice.
// Fixed-width exact arithmetic avoids both prefix cancellation and residual
// loss when a large advance is removed from a sliding window.
const ADVANCE_WORDS: usize = (277 + usize::BITS as usize + 63) / 64;

#[derive(Clone, Copy, Default)]
struct MeasuredAdvance {
    words: [u64; ADVANCE_WORDS],
}

impl MeasuredAdvance {
    fn from_height(height: f32) -> Self {
        let bits = height.to_bits();
        let exponent = (bits >> 23) & 0xff;
        let fraction = bits & 0x7fffff;
        let significand = if exponent == 0 {
            fraction
        } else {
            fraction | (1 << 23)
        };
        let shift = exponent.saturating_sub(1) as usize;
        let word = shift / 64;
        let offset = shift % 64;
        let mut result = Self::default();
        result.words[word] = (significand as u64) << offset;
        if offset > 40 {
            result.words[word + 1] = (significand as u64) >> (64 - offset);
        }
        result
    }

    fn add(&mut self, value: Self) {
        let mut carry = false;
        for (word, value) in self.words.iter_mut().zip(value.words) {
            let (sum, first) = word.overflowing_add(value);
            let (sum, second) = sum.overflowing_add(carry as u64);
            *word = sum;
            carry = first || second;
        }
        debug_assert!(!carry);
    }

    fn subtract(&mut self, value: Self) {
        let mut borrow = false;
        for (word, value) in self.words.iter_mut().zip(value.words) {
            let (difference, first) = word.overflowing_sub(value);
            let (difference, second) = difference.overflowing_sub(borrow as u64);
            *word = difference;
            borrow = first || second;
        }
        debug_assert!(!borrow);
    }

    fn fits(self, limit: Self) -> bool {
        self.words.iter().rev().cmp(limit.words.iter().rev()) != std::cmp::Ordering::Greater
    }

    fn ceil_height(self) -> f32 {
        let mut low = 0u32;
        let mut high = f32::MAX.to_bits();
        while low < high {
            let middle = low + (high - low) / 2;
            if self.fits(Self::from_height(f32::from_bits(middle))) {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        f32::from_bits(high)
    }
}

/// Reused O(lines) scratch, with O(lines) work per feasibility probe and no
/// per-column scratch allocation. Suffix minima avoid greedy widow dead ends
/// with variable metrics; a monotone deque supplies each candidate minimum.
struct LineSearch {
    heights: Vec<f32>,
    exact_prefix: Option<Vec<f64>>,
    total: MeasuredAdvance,
    ends: Vec<usize>,
    counts: Vec<usize>,
    next: Vec<usize>,
    candidates: VecDeque<usize>,
    orphans: usize,
    widows: usize,
}

impl LineSearch {
    fn new(lines: &[LayoutLine], orphans: usize, widows: usize, edges: FragmentEdges) -> Self {
        let mut heights: Vec<_> = lines.iter().map(|line| metric(line.height)).collect();
        // The first fragment carries the leading edges and the last one the
        // trailing edges, so they travel with lines 0 and n-1 when fitting.
        if let Some(first) = heights.first_mut() { *first = metric(*first + metric(edges.leading)); }
        if let Some(last) = heights.last_mut() { *last = metric(*last + metric(edges.trailing)); }
        let mut total = MeasuredAdvance::default();
        for &height in &heights {
            total.add(MeasuredAdvance::from_height(height));
        }
        let exact_prefix = exact_prefixes(&heights);
        Self {
            heights,
            exact_prefix,
            total,
            ends: vec![0; lines.len()],
            counts: vec![usize::MAX; lines.len()],
            next: vec![0; lines.len()],
            candidates: VecDeque::with_capacity(lines.len()),
            orphans,
            widows,
        }
    }

    fn evaluate(&mut self, height: f32) -> usize {
        let n = self.ends.len();
        let mut end = 0;
        if let Some(prefix) = &self.exact_prefix {
            for start in 0..n {
                end = end.max(start);
                while end < n && prefix[end + 1] - prefix[start] <= height as f64 {
                    end += 1;
                }
                self.ends[start] = end;
            }
        } else {
            let mut advance = MeasuredAdvance::default();
            let limit = MeasuredAdvance::from_height(height);
            for start in 0..n {
                end = end.max(start);
                while end < n {
                    let mut candidate = advance;
                    candidate.add(MeasuredAdvance::from_height(self.heights[end]));
                    if !candidate.fits(limit) {
                        break;
                    }
                    advance = candidate;
                    end += 1;
                }
                self.ends[start] = end;
                if start < end {
                    advance.subtract(MeasuredAdvance::from_height(self.heights[start]));
                }
            }
        }

        self.counts.fill(usize::MAX);
        self.candidates.clear();
        let interior = self.orphans.max(self.widows);
        for start in (1..n).rev() {
            if let Some(candidate) = start.checked_add(interior).filter(|&i| i < n) {
                if self.counts[candidate] != usize::MAX {
                    while self
                        .candidates
                        .back()
                        .is_some_and(|&i| self.counts[i] > self.counts[candidate])
                    {
                        self.candidates.pop_back();
                    }
                    self.candidates.push_back(candidate);
                }
            }
            while self
                .candidates
                .front()
                .is_some_and(|&i| i > self.ends[start])
            {
                self.candidates.pop_front();
            }
            if self.ends[start] == n && n - start >= self.widows {
                self.counts[start] = 1;
                self.next[start] = n;
            } else if let Some(&candidate) = self.candidates.front() {
                self.counts[start] = self.counts[candidate] + 1;
                self.next[start] = candidate;
            }
        }

        // A whole, unbroken block is exempt from widow/orphan minima.
        if self.ends[0] == n {
            self.counts[0] = 1;
            self.next[0] = n;
        } else if self.orphans <= self.ends[0] {
            for candidate in self.orphans..=self.ends[0] {
                if self.counts[candidate] != usize::MAX
                    && self.counts[candidate] + 1 <= self.counts[0]
                {
                    self.counts[0] = self.counts[candidate] + 1;
                    self.next[0] = candidate;
                }
            }
        }
        self.counts[0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(heights: &[f32]) -> Vec<LayoutLine> {
        heights
            .iter()
            .map(|&height| LayoutLine {
                height,
                ..Default::default()
            })
            .collect()
    }

    fn offsets(plan: &InlineColumnPlan) -> Vec<f32> {
        plan.placements.iter().map(|p| p.block_offset).collect()
    }

    #[test]
    fn ordinary_metrics_select_exact_prefix_path_and_match_exact_windows() {
        let input = lines(&[0.0, 12.5, 16.0, 19.75, 0.0, 28.25]);
        let mut fast = LineSearch::new(&input, 2, 2, FragmentEdges::default());
        let mut exact = LineSearch::new(&input, 2, 2, FragmentEdges::default());
        assert!(fast.exact_prefix.is_some());
        exact.exact_prefix = None;
        for height in [0.0, 12.5, 16.0, 28.5, 48.0, 76.5] {
            assert_eq!(fast.evaluate(height), exact.evaluate(height));
            assert_eq!(fast.ends, exact.ends);
            assert_eq!(fast.counts, exact.counts);
        }
    }

    #[test]
    fn prefix_proof_includes_count_bits_and_accepts_only_safe_bit_span() {
        let large = 2.0f32.powi(28);
        // 24 significand bits + 28 exponent bits + ceil(log2(2)) = 53.
        assert!(exact_prefixes(&[1.0, large]).is_some());
        assert!(exact_prefixes(&[1.0, large * 2.0]).is_none());
        assert!(exact_prefixes(&[1.0, large, 0.0]).is_none());
        assert!(exact_prefixes(&[0.0; 8]).is_some());
        assert!(exact_prefixes(&[f32::from_bits(1); 8]).is_some());
        for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0] {
            assert!(exact_prefixes(&[invalid]).is_none());
        }
    }

    #[test]
    fn cancellation_and_saturation_metrics_select_exact_sliding_path() {
        let large = 2.0f32.powi(60);
        for heights in [
            vec![large, 1.0, 1.0],
            vec![large / 2.0, 1.0, 1.0, large],
            vec![1.0, f32::from_bits(1)],
            vec![f32::MAX, 1.0, f32::MAX, 1.0],
        ] {
            let mut search = LineSearch::new(&lines(&heights), 1, 1, FragmentEdges::default());
            assert!(search.exact_prefix.is_none());
            search.evaluate(0.0);
            // No positive advance, however tiny, fits in a zero-height window.
            assert_eq!(search.ends, (0..heights.len()).collect::<Vec<_>>());
        }
    }

    #[test]
    fn balances_measured_variable_metrics_not_line_counts() {
        let plan = fragment_lines(&lines(&[8.0, 3.0, 5.0, 12.0]), 2, true, None, 1, 1);
        assert_eq!(plan.height, 16.0);
        assert_eq!(plan.ranges, vec![0..3, 3..4]);
        assert_eq!(offsets(&plan), vec![0.0, 8.0, 11.0, 0.0]);
    }

    #[test]
    fn leading_and_consecutive_br_lines_keep_their_measured_advance() {
        let mut input = lines(&[4.0, 9.0, 6.0, 7.0]);
        input[3].text_length = 3;
        let plan = fragment_lines(&input, 2, false, Some(15.0), 1, 1);
        assert_eq!(plan.ranges, vec![0..2, 2..4]);
        assert_eq!(offsets(&plan), vec![0.0, 4.0, 0.0, 6.0]);
    }

    #[test]
    fn auto_overflows_nominal_columns_and_keeps_oversized_first_line() {
        let plan = fragment_lines(&lines(&[30.0, 8.0, 8.0, 8.0]), 2, false, Some(10.0), 1, 1);
        assert_eq!(plan.height, 10.0);
        assert_eq!(plan.ranges, vec![0..1, 1..2, 2..3, 3..4]);
        assert_eq!(plan.placements[0].column, 0);
        assert_eq!(offsets(&plan), vec![0.0; 4]);
    }

    #[test]
    fn constrained_balance_caps_height_and_produces_overflow_columns() {
        let input = lines(&[7.0; 6]);
        let capped = fragment_lines(&input, 2, true, Some(14.0), 1, 1);
        assert_eq!(capped.height, 14.0);
        assert_eq!(capped.ranges, vec![0..2, 2..4, 4..6]);
        let roomy = fragment_lines(&input, 2, true, Some(100.0), 1, 1);
        assert_eq!(roomy.height, 21.0);
        assert_eq!(roomy.ranges, vec![0..3, 3..6]);
    }

    #[test]
    fn widow_reservation_backtracks_and_interior_fragments_obey_both_minima() {
        let plan = fragment_lines(&lines(&[5.0; 7]), 3, false, Some(15.0), 2, 2);
        assert_eq!(plan.ranges, vec![0..3, 3..5, 5..7]);
        let plan = fragment_lines(&lines(&[1.0; 10]), 4, true, None, 2, 3);
        assert_eq!(plan.height, 4.0);
        assert_eq!(plan.ranges, vec![0..4, 4..7, 7..10]);
    }

    #[test]
    fn variable_metrics_can_require_breaking_before_the_greedy_endpoint() {
        let plan = fragment_lines(
            &lines(&[1.0, 8.0, 1.0, 8.0, 1.0]),
            3,
            false,
            Some(9.0),
            1,
            2,
        );
        assert_eq!(plan.ranges, vec![0..1, 1..3, 3..5]);
        assert_eq!(offsets(&plan), vec![0.0, 0.0, 8.0, 0.0, 8.0]);
    }

    #[test]
    fn balancing_honors_asymmetric_minima_even_when_fewer_columns_are_used() {
        let plan = fragment_lines(&lines(&[1.0; 7]), 4, true, None, 4, 2);
        assert_eq!(plan.height, 4.0);
        assert_eq!(plan.ranges, vec![0..4, 4..7]);
        let short = fragment_lines(&lines(&[1.0; 3]), 4, true, None, 4, 2);
        assert_eq!(short.height, 3.0);
        assert_eq!(short.ranges, vec![0..3]);
    }

    #[test]
    fn impossible_minima_relax_instead_of_overflowing_avoidable_content() {
        let plan = fragment_lines(&lines(&[4.0; 5]), 2, false, Some(8.0), 3, 3);
        assert_eq!(plan.ranges, vec![0..2, 2..4, 4..5]);
        let plan = fragment_lines(
            &lines(&[4.0; 5]),
            2,
            false,
            Some(12.0),
            usize::MAX,
            usize::MAX,
        );
        assert_eq!(plan.ranges, vec![0..3, 3..5]);
    }

    #[test]
    fn zero_height_lines_progress_without_phantom_empty_columns() {
        let zeros = fragment_lines(&lines(&[0.0; 5]), 9, true, Some(0.0), 2, 2);
        assert_eq!(zeros.height, 0.0);
        assert_eq!(zeros.ranges, vec![0..5]);
        let mixed = fragment_lines(
            &lines(&[0.0, 0.0, 5.0, 0.0, 5.0, 0.0]),
            1,
            false,
            Some(0.0),
            1,
            1,
        );
        assert_eq!(mixed.ranges, vec![0..2, 2..3, 3..4, 4..5, 5..6]);
        assert!(offsets(&mixed).iter().all(|&offset| offset == 0.0));
    }

    #[test]
    fn logical_plan_is_independent_of_line_coordinates_and_text_order() {
        let mut input = lines(&[2.0; 5]);
        let expected = fragment_lines(&input, 2, true, None, 1, 1);
        for (i, line) in input.iter_mut().enumerate() {
            line.x = 500.0 - i as f32 * 80.0;
            line.y = -100.0;
            line.text_start = 100 - i;
        }
        let actual = fragment_lines(&input, 2, true, None, 1, 1);
        assert_eq!(actual.ranges, expected.ranges);
        assert_eq!(actual.placements, expected.placements);
        assert_eq!(actual.height, expected.height);
    }

    #[test]
    fn empty_and_unconstrained_auto_flow() {
        let empty = fragment_lines(&[], 0, true, Some(20.0), 2, 2);
        assert!(empty.ranges.is_empty());
        assert!(empty.placements.is_empty());
        assert_eq!(empty.height, 0.0);
        let auto = fragment_lines(&lines(&[3.0, 7.0, 2.0]), 8, false, None, 2, 2);
        assert_eq!(auto.height, 12.0);
        assert_eq!(auto.ranges, vec![0..3]);
        let zero_columns = fragment_lines(&lines(&[3.0, 7.0]), 0, true, None, 0, 0);
        assert_eq!(zero_columns.ranges, vec![0..2]);
    }

    #[test]
    fn balancing_does_not_use_a_fixed_absolute_epsilon() {
        let plan = fragment_lines(&lines(&[0.00001; 4]), 2, true, None, 1, 1);
        assert_eq!(plan.height, 0.00002);
        assert_eq!(plan.ranges, vec![0..2, 2..4]);
    }

    #[test]
    fn maximum_column_count_does_not_accept_infeasible_sentinel() {
        let plan = fragment_lines(&lines(&[1.0]), usize::MAX, true, None, 1, 1);
        assert_eq!(plan.height, 1.0);
        assert_eq!(plan.ranges, vec![0..1]);
        let plan = fragment_lines(&lines(&[1.0; 4]), usize::MAX, true, None, 2, 2);
        assert_eq!(plan.height, 2.0);
        assert_eq!(plan.ranges, vec![0..2, 2..4]);
    }

    #[test]
    fn tiny_advances_after_large_lines_are_not_zero_height() {
        let large = 2.0f32.powi(60);
        for limit in [0.0, 1.0] {
            let plan = fragment_lines(&lines(&[large, 1.0, 1.0]), 1, false, Some(limit), 1, 1);
            assert_eq!(plan.height, limit);
            assert_eq!(plan.ranges, vec![0..1, 1..2, 2..3]);
            assert_eq!(offsets(&plan), vec![0.0; 3]);
        }
    }

    #[test]
    fn removing_large_window_advance_preserves_small_residual() {
        let large = 2.0f32.powi(60);
        let input = lines(&[large / 2.0, 1.0, 1.0, large]);
        let mut search = LineSearch::new(&input, 1, 1, FragmentEdges::default());
        assert_eq!(search.evaluate(large), 2);
        assert_eq!(search.ends, vec![3, 3, 3, 4]);
        let plan = fragment_lines(&input, 2, false, Some(large), 1, 1);
        assert_eq!(plan.ranges, vec![0..3, 3..4]);
    }

    #[test]
    fn total_rounds_up_even_when_smallest_subnormal_follows_large_line() {
        let input = lines(&[1.0, f32::from_bits(1)]);
        for balance in [false, true] {
            let plan = fragment_lines(&input, 1, balance, None, 1, 1);
            assert_eq!(plan.height, f32::from_bits(1.0f32.to_bits() + 1));
            assert_eq!(plan.ranges, vec![0..2]);
        }
    }

    #[test]
    fn saturated_height_does_not_erase_small_lines_between_maximum_advances() {
        let input = lines(&[f32::MAX, 1.0, f32::MAX, 1.0]);
        for balance in [false, true] {
            let plan = fragment_lines(&input, 1, balance, None, 1, 1);
            assert_eq!(plan.height, f32::MAX);
            assert_eq!(plan.ranges, vec![0..1, 1..2, 2..3, 3..4]);
            assert_eq!(offsets(&plan), vec![0.0; 4]);
        }
    }

    #[test]
    fn balanced_height_matches_exhaustive_small_partitions() {
        for n in 1usize..=5 {
            for mut code in 0..3usize.pow(n as u32) {
                let mut heights = Vec::with_capacity(n);
                for _ in 0..n {
                    heights.push((code % 3) as f32);
                    code /= 3;
                }
                let input = lines(&heights);
                for orphans in 1..=3 {
                    for widows in 1..=3 {
                        for columns in 1..=3 {
                            let mut best = f32::INFINITY;
                            for breaks in 0..(1usize << (n - 1)) {
                                let mut ranges = Vec::new();
                                let mut start = 0;
                                for end in 1..=n {
                                    if end == n || breaks & (1 << (end - 1)) != 0 {
                                        ranges.push(start..end);
                                        start = end;
                                    }
                                }
                                if ranges.len() > columns {
                                    continue;
                                }
                                let mut maximum = 0.0f32;
                                let mut legal = true;
                                for (i, range) in ranges.iter().enumerate() {
                                    legal &= (i == 0 || range.len() >= widows)
                                        && (i + 1 == ranges.len() || range.len() >= orphans);
                                    maximum = maximum.max(heights[range.clone()].iter().sum());
                                }
                                if legal {
                                    best = best.min(maximum);
                                }
                            }
                            let plan = fragment_lines(&input, columns, true, None, orphans, widows);
                            assert_eq!(plan.height, best, "metrics={heights:?}, columns={columns}, orphans={orphans}, widows={widows}");
                            assert!(plan.ranges.len() <= columns);
                            let mut end = 0;
                            for (i, range) in plan.ranges.iter().enumerate() {
                                assert_eq!(range.start, end);
                                assert!(!range.is_empty());
                                assert!(i == 0 || range.len() >= widows);
                                assert!(i + 1 == plan.ranges.len() || range.len() >= orphans);
                                assert!(heights[range.clone()].iter().sum::<f32>() <= plan.height);
                                end = range.end;
                            }
                            assert_eq!(end, n);
                            assert_eq!(plan.placements.len(), n);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn box_edges_shorten_the_first_and_last_fragments() {
        let edges = |leading, trailing, trailing_margin| FragmentEdges { leading, trailing, trailing_margin };
        // Chrome 154: a default-margin <p> of eight 20px lines in two columns.
        let plan = fragment_lines_with_edges(&lines(&[20.0; 8]), 2, true, None, 1, 1, edges(20.0, 0.0, 20.0));
        assert_eq!((plan.height, plan.ranges.clone()), (100.0, vec![0..4, 4..8]));
        assert_eq!(offsets(&plan), vec![20.0, 40.0, 60.0, 80.0, 0.0, 20.0, 40.0, 60.0]);
        // Bottom padding/border must fit in the last fragment.
        let plan = fragment_lines_with_edges(&lines(&[20.0; 6]), 2, true, None, 1, 1, edges(10.0, 10.0, 0.0));
        assert_eq!((plan.height, plan.ranges.clone()), (70.0, vec![0..3, 3..6]));
        // A trailing margin need not fit a balanced column, but it counts in
        // the equal share balancing starts from (Chrome: 130px, six and two)
        // and extends an unlimited auto-filled column.
        let plan = fragment_lines_with_edges(&lines(&[20.0; 8]), 2, true, None, 1, 1, edges(0.0, 0.0, 100.0));
        assert_eq!((plan.height, plan.ranges.clone()), (130.0, vec![0..6, 6..8]));
        let plan = fragment_lines_with_edges(&lines(&[20.0; 8]), 2, false, None, 1, 1, edges(20.0, 0.0, 100.0));
        assert_eq!((plan.height, plan.ranges.len()), (280.0, 1));
        // Widows/orphans still apply: 2 + 2 + 2 under a 70px auto-fill limit.
        let plan = fragment_lines_with_edges(&lines(&[20.0; 6]), 2, false, Some(70.0), 2, 2, edges(20.0, 0.0, 20.0));
        assert_eq!(plan.ranges, vec![0..2, 2..4, 4..6]);
    }
}
