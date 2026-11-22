//! Visual overflow decisions from retained source geometry, without reshaping.

use super::*;
use super::super::display_list::{TextVisibility, TextVisibleRange};
use std::ops::Range;

#[derive(Clone, Debug)]
pub(super) struct VisualCluster {
    pub source: Range<usize>,
    pub left: f32,
    pub right: f32,
}

pub(super) fn project_clusters(flat: &str, line: &crate::types::LayoutLine)
    -> Option<Vec<VisualCluster>> {
    let end = line.text_start.checked_add(line.text_length)?;
    let source = flat.get(line.text_start..end)?;
    if line.char_x.len() <= line.text_length { return None; }
    let mut segments: Vec<_> = line.visual_segments.iter().collect();
    segments.sort_unstable_by_key(|segment| segment.logical_start);
    let mut cursor = 0;
    let mut output = Vec::new();
    for (offset, cluster) in source.grapheme_indices(true) {
        let start = line.text_start + offset;
        let end = start + cluster.len();
        while segments.get(cursor).is_some_and(|segment|
            segment.logical_start.saturating_add(segment.length) <= start) { cursor += 1; }
        let mut at = start;
        let mut index = cursor;
        let mut left = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        while at < end {
            let segment = segments.get(index)?;
            if segment.logical_start > at { return None; }
            let stop = end.min(segment.logical_start.checked_add(segment.length)?);
            if stop <= at { return None; }
            let (x, width) = bidi_paint_range(line, segment, at, stop)?;
            left = left.min(x);
            right = right.max(x + width);
            at = stop;
            index += 1;
        }
        if !left.is_finite() || !right.is_finite() { return None; }
        output.push(VisualCluster { source: start..end, left, right });
    }
    Some(output)
}

/// Clusters are in logical source order; choose the advancing inline-start item
/// after the same source normalization as `inline_text_modes`. Whitespace with
/// retained advance is a character too, including preserved tabs and NBSP.
pub(super) fn first_visual(clusters: &[VisualCluster], flat: &str,
    runs: &[crate::types::InlineRun], direction: Direction)
    -> Option<usize> {
    let mut run_index = 0;
    let mut previous_space = false;
    clusters.iter().enumerate().filter(|(_, cluster)| {
        let mut present = false;
        for (offset, ch) in flat[cluster.source.clone()].char_indices() {
            let absolute = cluster.source.start + offset;
            while runs.get(run_index).is_some_and(|run|
                run.text_offset + run.length <= absolute) { run_index += 1; }
            let collapses = runs.get(run_index)
                .is_none_or(|run| !run.style.text.white_space.preserves_spaces());
            if collapses && ch.is_ascii_whitespace() {
                present |= !previous_space;
                previous_space = true;
            } else {
                present = true;
                previous_space = false;
            }
        }
        // Omitted bytes can inherit a nonzero caret interval at run boundaries.
        present && cluster.right > cluster.left
    })
        .min_by(|(_, a), (_, b)| if direction == Direction::RTL {
            b.right.total_cmp(&a.right)
        } else { a.left.total_cmp(&b.left) }).map(|(index, _)| index)
}

/// Project source-owned survivor ranges into the existing transformed string.
/// Only overflow recording allocates this mapping; ordinary text stays unchanged.
pub(super) fn transformed_visibility(flat: &str, source: Range<usize>, line_start: usize,
    modes: &[crate::layout::inline_layout::InlineTextMode], normalized: &str,
    transformed: &str, transform: impl Into<crate::css::case_mapping::TextTransformSpec>,
    visible: &[TextVisibleRange]) -> Option<TextVisibility> {
    use crate::layout::inline_layout::InlineTextMode;
    let transform = transform.into();
    if transform.is_none() && normalized == flat.get(source.clone())?
        && transformed == normalized {
        let first = visible.partition_point(|item| item.range.end <= source.start);
        let ranges = visible[first..].iter().take_while(|item| item.range.start < source.end)
            .map(|item| TextVisibleRange {
                range: item.range.start.max(source.start) - source.start
                    ..item.range.end.min(source.end) - source.start,
                allow_partial_cluster: item.allow_partial_cluster,
            }).collect();
        return TextVisibility::new(transformed, ranges);
    }
    let mut output = Vec::new();
    let mut normalized_at = 0;
    let mut transformed_at = 0;
    let mut visible_index = visible.partition_point(|item| item.range.end <= source.start);
    // `math-auto` maps only a lone character (`to_math_auto`).
    let single_char = normalized.chars().nth(1).is_none();
    // The transformed length of each normalized character, as paint
    // produced it (`case_mapping::transform_pieces`).
    let mut piece_lengths = Vec::new();
    if transform.case != TextTransform::MathAuto {
        crate::css::case_mapping::transform_pieces(normalized, transform, None, |_, piece| piece_lengths.push(piece.len()));
    }
    let mut piece_lengths = piece_lengths.into_iter();
    for (offset, raw) in flat.get(source.clone())?.char_indices() {
        let at = source.start + offset;
        let ch = match *modes.get(at.checked_sub(line_start)?)? {
            InlineTextMode::Omit => continue,
            InlineTextMode::Space => ' ',
            InlineTextMode::Retain => if matches!(raw, '\n' | '\r') { ' ' } else { raw },
        };
        if normalized.get(normalized_at..)?.chars().next()? != ch { return None; }
        let normalized_end = normalized_at + ch.len_utf8();
        let bytes = match transform.case {
            TextTransform::MathAuto if single_char => to_math_auto(normalized).len(),
            TextTransform::MathAuto => ch.len_utf8(),
            _ => piece_lengths.next()?,
        };
        while visible.get(visible_index).is_some_and(|item| item.range.end <= at) { visible_index += 1; }
        if let Some(item) = visible.get(visible_index)
            && item.range.start <= at && at + raw.len_utf8() <= item.range.end {
            output.push(TextVisibleRange { range: transformed_at..transformed_at + bytes,
                allow_partial_cluster: item.allow_partial_cluster });
        }
        transformed_at += bytes;
        normalized_at = normalized_end;
    }
    if normalized_at != normalized.len() || transformed_at != transformed.len() { return None; }
    TextVisibility::new(transformed, output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_visual_uses_normalized_source_and_positive_visual_advance() {
        for direction in [Direction::LTR, Direction::RTL] {
            let cluster = |source: Range<usize>, left: f32, right: f32| VisualCluster { source,
                left: if direction == Direction::RTL { -right } else { left },
                right: if direction == Direction::RTL { -left } else { right } };
            // The initial collapsed space has no advance; the omitted tab has
            // an inherited positive interval and must not steal the exception.
            let clusters = [cluster(0..1, 0.0, 0.0), cluster(1..2, 0.0, 4.0),
                cluster(2..3, 4.0, 12.0)];
            assert_eq!(first_visual(&clusters, " \tA", &[], direction), Some(2));
            let run = crate::types::InlineRun {
                text_offset: 0, length: 3,
                style: { let mut style = ComputedStyle::default(); style.text.white_space = WhiteSpace::Pre; style },
                path: Vec::new(), metrics: None,
            };
            assert_eq!(first_visual(&clusters, " \tA", &[run], direction), Some(1));
            for source in [" A", "\tA", "\u{00a0}A"] {
                let split = source.len() - 1;
                let clusters = [cluster(0..split, 0.0, 4.0), cluster(split..source.len(), 4.0, 12.0)];
                // A normalized single space/tab, like NBSP, is still a
                // character when its retained geometry actually advances.
                assert_eq!(first_visual(&clusters, source, &[], direction), Some(0));
            }
            assert_eq!(first_visual(&[], "", &[], direction), None);
            assert_eq!(first_visual(&[cluster(0..1, 0.0, 0.0)], " ", &[], direction), None);
        }
    }

    #[test]
    fn visibility_source_mapping_retains_expansion_and_contextual_case_boundaries() {
        use crate::layout::inline_layout::InlineTextMode;
        let input = "a\u{00df}\u{0130} \u{039f}\u{03a3} x \u{3041}";
        let modes = vec![InlineTextMode::Retain; input.len()];
        let start = input.find('\u{00df}').unwrap();
        for transform in [TextTransform::None, TextTransform::Uppercase, TextTransform::Lowercase,
            TextTransform::Capitalize, TextTransform::FullWidth, TextTransform::FullSizeKana,
            TextTransform::MathAuto] {
            let transformed = apply_text_transform(input, transform);
            let policy = transformed_visibility(input, 0..input.len(), 0, &modes, input,
                &transformed, transform, &[TextVisibleRange {
                    range: start..start + '\u{00df}'.len_utf8(), allow_partial_cluster: false,
                }]).unwrap();
            let visible: String = policy.ranges.iter().map(|item| &transformed[item.range.clone()]).collect();
            assert_eq!(visible, if transform == TextTransform::Uppercase { "SS" } else { "\u{00df}" });
        }
        let input = "\u{039f}\u{03a3}";
        let transformed = apply_text_transform(input, TextTransform::Lowercase);
        let policy = transformed_visibility(input, 0..input.len(), 0, &vec![InlineTextMode::Retain; input.len()],
            input, &transformed, TextTransform::Lowercase, &[TextVisibleRange {
                range: '\u{039f}'.len_utf8()..input.len(), allow_partial_cluster: false,
            }]).unwrap();
        assert_eq!(&transformed[policy.ranges[0].range.clone()], "\u{03c2}");
    }

    #[test]
    fn visibility_source_mapping_accounts_for_omitted_and_collapsed_whitespace() {
        use crate::layout::inline_layout::InlineTextMode::{Omit, Retain, Space};
        let policy = transformed_visibility(" A\tB", 0..4, 0, &[Omit, Retain, Space, Retain],
            "A B", "A B", TextTransform::Uppercase,
            &[TextVisibleRange { range: 2..4, allow_partial_cluster: false }]).unwrap();
        assert_eq!(policy.ranges[0].range, 1..3);
        assert!(!policy.includes(0, 1));
        assert!(policy.includes(1, 3));
    }
}
