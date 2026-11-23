//! A laid-out line of inline content.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

// ─── Layout Line ──────────────────────────────────────────────────────────────

/// Used typography of the block's zero-width inline strut.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineStrutMetrics {
    pub ascent: f32,
    pub height: f32,
}

/// Result of line-breaking for a line in inline content.
#[derive(Clone, Debug, Default)]
pub struct LayoutLine {
    pub text_start: usize,
    pub text_length: usize,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub ascent: f32,
    pub descent: f32,
    /// The block's used font/half-leading metrics, before taller inline items.
    /// Missing only for unmeasured editing/Markdown seeds and legacy callers.
    pub strut: Option<LineStrutMetrics>,
    pub extra_space_per_word: f32, // for text-align: justify
    /// css-text-3 §7.1: the extra advance after each non-space justification
    /// opportunity (`justifies_after`): CJK gaps, or every character under
    /// `text-justify: inter-character`.
    pub extra_space_per_char: f32,
    /// css-text-4 §6.1: the flat offset just past the line's last preserved
    /// tab when the line is justified. Preserved spaces before it take no
    /// `extra_space_per_word` (the tab stops stay lined up); layout decides
    /// this (`justified_preserved_spaces`) and paint reads it. 0: none.
    pub word_justify_from: u32,
    /// X offset from `self.x` where text content actually starts.
    /// Non-zero when atomic inline items (e.g. checkbox, image) precede text on this line.
    pub text_x_offset: f32,
    /// BiDi visual segments in visual order. Empty = pure LTR, use logical order.
    pub visual_segments: Vec<VisualSegment>,
    /// Per-character-boundary x positions relative to `self.x + text_x_offset`, in logical pixels.
    pub char_x: Vec<f32>,
    /// True when this is the final visible line of a clamped block and later
    /// line content was omitted.
    pub has_clamped_continuation: bool,
    /// css-text-3 §5.4: layout broke this line at a `hyphens: auto`
    /// opportunity (no soft hyphen in the text), so paint ends it with the
    /// `hyphenate-character`. Sits in former padding: 128 bytes stay.
    pub auto_hyphen_end: bool,
    /// Fingerprint of everything `char_x` was shaped from — the line's text,
    /// the styles of the runs covering it, the justification spacing and the
    /// device scale.
    ///
    /// ⛔ Filling `char_x` re-shapes the line through cosmic-text and was the
    /// single largest cost in a layout (72,805 profile samples on Wikipedia),
    /// repeated on every layout even when nothing about the line had changed.
    /// The existing early-stop could not help: it needs `old_line_idx > 0` and
    /// copies the whole TAIL, so the first line is always re-shaped and a block
    /// of one or two lines never benefits. `0` means "not computed".
    pub char_x_key: u64,
}

#[cfg(test)]
mod strut_storage_tests {
    use super::*;

    #[test]
    fn retained_line_strut_is_compact_and_distinguishes_zero_from_unmeasured() {
        assert!(std::mem::size_of::<Option<LineStrutMetrics>>() <= std::mem::size_of::<[f32; 3]>());
        let mut line = LayoutLine::default();
        assert_eq!(line.strut, None);
        line.strut = Some(LineStrutMetrics { ascent: 0.0, height: 0.0 });
        assert!(line.strut.is_some(), "zero line-height is measured, not missing");
        // `word_justify_from` sits in former padding (WPT
        // `text-align-justify-tabs-002`): one line stays 128 bytes.
        assert_eq!(std::mem::size_of::<LayoutLine>(), 128);
        eprintln!("retained strut: LayoutLine={} bytes, optional metrics={} bytes",
            std::mem::size_of::<LayoutLine>(), std::mem::size_of::<Option<LineStrutMetrics>>());
    }
}
