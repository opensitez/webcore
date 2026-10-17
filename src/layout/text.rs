// Port of LayoutText.cpp
//
// Provides BiDi resolution, text measurement, and line-breaking logic.
// Uses the `unicode-bidi` crate for UAX#9 algorithm.

use crate::layout::inline_layout::{InlineItem, measure_text_width};
use crate::types::*;
use unicode_bidi::{BidiClass, BidiInfo, Level};

#[cfg(test)]
mod ascii_bidi_work {
    use std::cell::Cell;
    thread_local! {
        pub(super) static BASELINE: Cell<bool> = const { Cell::new(false) };
        // ASCII checks/input bytes, analyzers/input bytes, skips, normalized allocations/bytes.
        static WORK: Cell<[usize; 7]> = const { Cell::new([0; 7]) };
    }
    pub(super) fn record(index: usize, amount: usize) {
        WORK.with(|work| { let mut counts = work.get(); counts[index] += amount; work.set(counts); });
    }
    pub(super) fn measure<T>(baseline: bool, run: impl FnOnce() -> T) -> (T, [usize; 7]) {
        struct Restore(bool, [usize; 7]);
        impl Drop for Restore {
            fn drop(&mut self) {
                BASELINE.with(|value| value.set(self.0));
                WORK.with(|value| value.set(self.1));
            }
        }
        let _restore = Restore(BASELINE.with(|value| value.replace(baseline)),
            WORK.with(|value| value.replace([0; 7])));
        let result = run();
        (result, WORK.with(|value| value.get()))
    }
}

// ─── BiDi: paragraph direction detection ─────────────────────────────────────

/// Detect the paragraph base direction from the first strong character.
/// Mirrors LayoutEngine::DetectParagraphDirection in C++.
pub fn detect_paragraph_direction(text: &str) -> Direction {
    // Use unicode-bidi's auto-detection (scans for first strong char)
    #[cfg(test)]
    { ascii_bidi_work::record(2, 1); ascii_bidi_work::record(3, text.len()); }
    let bidi = BidiInfo::new(text, None);
    if let Some(para) = bidi.paragraphs.first() {
        if para.level.is_rtl() {
            return Direction::RTL;
        }
    }
    Direction::LTR
}

pub fn first_strong_direction(text: &str) -> Option<Direction> {
    for ch in text.chars() {
        match unicode_bidi::bidi_class(ch) {
            BidiClass::L => return Some(Direction::LTR),
            BidiClass::R | BidiClass::AL => return Some(Direction::RTL),
            _ => {}
        }
    }
    None
}

/// HTML `dir=auto` uses the first strong character outside independently
/// directed descendants. Stop as soon as that character is found.
pub fn first_strong_direction_in_subtree(root: &WebCore) -> Option<Direction> {
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if matches!(node.tag.as_str(), "script" | "style" | "#comment")
            || (!std::ptr::eq(node, root) && matches!(node.tag.as_str(), "bdi" | "textarea"))
        {
            continue;
        }
        if !std::ptr::eq(node, root)
            && node.attributes.get("dir").is_some_and(|dir| {
                dir.eq_ignore_ascii_case("ltr")
                    || dir.eq_ignore_ascii_case("rtl")
                    || dir.eq_ignore_ascii_case("auto")
            })
        {
            continue;
        }
        if let Some(direction) = first_strong_direction(&node.text) {
            return Some(direction);
        }
        pending.extend(node.children.iter().rev());
    }
    None
}

pub fn html_auto_direction(node: &WebCore) -> Direction {
    if node.tag == "input" {
        let input_type = node.attributes.get("type").map(String::as_str).unwrap_or("text");
        if ![
            "hidden", "text", "search", "tel", "url", "email", "password", "submit", "reset",
            "button",
        ]
        .iter()
        .any(|kind| input_type.eq_ignore_ascii_case(kind))
        {
            return Direction::LTR;
        }
        let value = node.value_state.as_deref().or_else(|| node.attributes.get("value").map(String::as_str));
        return value.and_then(first_strong_direction).unwrap_or(Direction::LTR);
    }
    if node.tag == "textarea" {
        if let Some(value) = node.value_state.as_deref() {
            return first_strong_direction(value).unwrap_or(Direction::LTR);
        }
    }
    first_strong_direction_in_subtree(node).unwrap_or(Direction::LTR)
}

/// Detect direction for a slice of text by byte range.
pub fn detect_direction_in_range(text: &str, start: usize, length: usize) -> Direction {
    let end = (start + length).min(text.len());
    detect_paragraph_direction(&text[start..end])
}

// ─── BiDi: resolve visual segments for a line ─────────────────────────────────

/// Populate `line.visual_segments` with BiDi-reordered runs.
/// If the line is pure LTR, `visual_segments` is cleared (renderer uses logical order).
/// Mirrors LayoutEngine::ResolveBidiLine in C++.
/// Uses bidi.levels directly (NOT reorder_line which returns Cow<str>).
pub fn resolve_bidi_line(
    text: &str,
    line: &mut LayoutLine,
    para_dir: Direction,
    unicode_bidi: UnicodeBidi,
) {
    let byte_start = line.text_start;
    let byte_end = byte_start + line.text_length;
    if byte_end > text.len() || line.text_length == 0 {
        line.visual_segments.clear();
        return;
    }
    if !text.is_char_boundary(byte_start) || !text.is_char_boundary(byte_end) {
        line.visual_segments.clear();
        return;
    }
    let line_text_raw = &text[byte_start..byte_end];
    #[cfg(test)]
    let baseline = ascii_bidi_work::BASELINE.with(|value| value.get());
    #[cfg(not(test))]
    let baseline = false;
    // ASCII has no R/AL/AN or embedding/isolate controls. With an LTR
    // (including plaintext's ASCII auto) base, the oracle emits no segments.
    if !baseline && para_dir == Direction::LTR
        && !matches!(unicode_bidi, UnicodeBidi::Override | UnicodeBidi::IsolateOverride)
        && {
            #[cfg(test)]
            { ascii_bidi_work::record(0, 1); ascii_bidi_work::record(1, line_text_raw.len()); }
            line_text_raw.is_ascii()
        }
    {
        #[cfg(test)]
        ascii_bidi_work::record(4, 1);
        line.visual_segments.clear();
        return;
    }
    // Normalize raw newlines (from HTML source formatting) to spaces so that
    // unicode-bidi doesn't treat them as paragraph separators (bidi type B),
    // which would produce incorrect embedding levels for subsequent RTL characters.
    let line_text_owned: String;
    let line_text: &str = if line_text_raw.contains('\n') || line_text_raw.contains('\r') {
        #[cfg(test)]
        { ascii_bidi_work::record(5, 1); ascii_bidi_work::record(6, line_text_raw.len()); }
        line_text_owned = line_text_raw
            .chars()
            .map(|c| if matches!(c, '\n' | '\r') { ' ' } else { c })
            .collect();
        &line_text_owned
    } else {
        line_text_raw
    };
    if matches!(
        unicode_bidi,
        UnicodeBidi::Override | UnicodeBidi::IsolateOverride
    ) {
        resolve_bidi_override_line(line_text, line, byte_start, para_dir);
        return;
    }
    let para_dir = if unicode_bidi == UnicodeBidi::Plaintext {
        detect_paragraph_direction(line_text)
    } else {
        para_dir
    };
    let para_level = Some(match para_dir {
        Direction::LTR => Level::ltr(),
        Direction::RTL => Level::rtl(),
    });
    #[cfg(test)]
    { ascii_bidi_work::record(2, 1); ascii_bidi_work::record(3, line_text.len()); }
    let bidi = BidiInfo::new(line_text, para_level);
    if bidi.paragraphs.is_empty() {
        line.visual_segments.clear();
        return;
    }
    // Fast path: no RTL and paragraph is LTR
    let has_rtl = bidi.levels.iter().any(|l| l.is_rtl());
    if !has_rtl && para_dir == Direction::LTR {
        line.visual_segments.clear();
        return;
    }

    // char→byte table
    let char_bytes: Vec<usize> = line_text.char_indices().map(|(b, _)| b).collect();
    let char_count = char_bytes.len();

    // Build level runs: group consecutive chars by embedding level
    #[derive(Clone)]
    struct LevelRun {
        start: usize,
        end: usize,
        level: u8,
    }
    let mut runs: Vec<LevelRun> = Vec::new();
    if char_count > 0 && !bidi.levels.is_empty() {
        let mut run_start = 0usize;
        let mut cur_lv = bidi.levels[0].number();
        for ci in 1..=char_count {
            // unicode-bidi levels are indexed by UTF-8 byte, not character.
            let next_lv = if ci < char_count {
                bidi.levels[char_bytes[ci]].number()
            } else {
                cur_lv
            };
            if ci == char_count || next_lv != cur_lv {
                runs.push(LevelRun {
                    start: run_start,
                    end: ci,
                    level: cur_lv,
                });
                run_start = ci;
                cur_lv = next_lv;
            }
        }
    }

    // UAX#9 L2: reverse runs from max level down to min odd level
    if !runs.is_empty() {
        let max_lv = runs.iter().map(|r| r.level).max().unwrap_or(0);
        let min_odd = runs
            .iter()
            .map(|r| r.level)
            .filter(|&n| n & 1 == 1)
            .min()
            .unwrap_or(max_lv | 1);
        for threshold in (min_odd..=max_lv).rev() {
            let mut i = 0;
            while i < runs.len() {
                if runs[i].level >= threshold {
                    let mut j = i + 1;
                    while j < runs.len() && runs[j].level >= threshold {
                        j += 1;
                    }
                    runs[i..j].reverse();
                    i = j;
                } else {
                    i += 1;
                }
            }
        }
    }

    line.visual_segments.clear();
    for run in &runs {
        let seg_byte_start = if run.start < char_count {
            char_bytes[run.start]
        } else {
            line_text.len()
        };
        let seg_byte_end = if run.end < char_count {
            char_bytes[run.end]
        } else {
            line_text.len()
        };
        if seg_byte_end <= seg_byte_start {
            continue;
        }
        line.visual_segments.push(VisualSegment {
            logical_start: byte_start + seg_byte_start,
            length: seg_byte_end - seg_byte_start,
            level: run.level,
            x: 0.0,
            width: 0.0,
        });
    }
}

fn resolve_bidi_override_line(
    line_text: &str,
    line: &mut LayoutLine,
    byte_start: usize,
    para_dir: Direction,
) {
    line.visual_segments.clear();

    if para_dir == Direction::LTR {
        return;
    }

    let mut chars: Vec<(usize, usize)> = line_text
        .char_indices()
        .map(|(idx, ch)| (idx, idx + ch.len_utf8()))
        .collect();
    chars.reverse();
    for (start, end) in chars {
        if end <= start {
            continue;
        }
        line.visual_segments.push(VisualSegment {
            logical_start: byte_start + start,
            length: end - start,
            level: 1,
            x: 0.0,
            width: 0.0,
        });
    }
}

// ─── Break opportunities ──────────────────────────────────────────────────────

/// Return true if it is valid to break a line after `ch`.
/// Mirrors LayoutEngine::IsBreakableAfter in C++.
pub fn is_breakable_after(ch: char) -> bool {
    match ch {
        ' ' | '\t' | '-' => true,
        '\u{00AD}' => true,                              // soft hyphen
        '\u{2013}' | '\u{2014}' => true,                 // en-dash, em-dash
        c if c >= '\u{3000}' && c <= '\u{9FFF}' => true, // CJK / ideographic
        c if c >= '\u{F900}' && c <= '\u{FAFF}' => true, // CJK compatibility
        _ => false,
    }
}

// ─── Check for <br> at an inline item position ───────────────────────────────

/// Return true if `items[idx]` is a forced line break.
/// DOM breaks and preserved text newlines both terminate the current line.
pub fn is_break_item(items: &[InlineItem], idx: usize) -> bool {
    idx < items.len() && items[idx].is_forced_break()
}

// ─── Text measurement ─────────────────────────────────────────────────────────

/// Measure the advance width of a text segment at a given font size.
///
/// For now uses the same character-width approximation as `measure_text_width`
/// in inline_layout.rs, plus letter-spacing.  cosmic-text integration would
/// give pixel-perfect results but requires a running FontSystem.
pub fn measure_text(
    text: &str,
    start: usize,
    length: usize,
    font_px: f32,
    letter_spacing_px: f32,
    font_system: Option<&mut cosmic_text::FontSystem>,
) -> f32 {
    if length == 0 {
        return 0.0;
    }
    let end = (start + length).min(text.len());
    // Ensure valid UTF-8 boundary
    let end = floor_char_boundary(text, end);
    if end <= start {
        return 0.0;
    }
    let snippet = &text[start..end];
    let char_count = snippet.chars().count();
    measure_text_width(snippet, font_px, font_system) + letter_spacing_px * char_count as f32
}

/// Measure a rendered text run with CSS Text spacing applied.
pub fn measure_text_with_spacing(
    text: &str,
    font_px: f32,
    letter_spacing_px: f32,
    word_spacing_px: f32,
    font_system: Option<&mut cosmic_text::FontSystem>,
) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let char_count = text.chars().count() as f32;
    let word_separators = text.chars().filter(|c| c.is_whitespace()).count() as f32;
    measure_text_width(text, font_px, font_system)
        + letter_spacing_px * char_count
        + word_spacing_px * word_separators
}

/// Advance width of a single character including letter-spacing.
/// `tab_size` is the CSS tab-size property (number of space widths per tab, default 8).
pub fn measure_char_width(ch: char, font_px: f32, letter_spacing_px: f32) -> f32 {
    measure_char_width_ts(ch, font_px, letter_spacing_px, 8)
}

pub fn measure_char_width_ts(ch: char, font_px: f32, letter_spacing_px: f32, tab_size: i32) -> f32 {
    let base = font_px * 0.55;
    let space_w = base * 0.35;
    let advance = if ch == '\t' {
        space_w * (tab_size.max(1)) as f32
    } else if "iIlj1!|:;,.'`".contains(ch) {
        base * 0.45
    } else if "mwMW".contains(ch) {
        base * 1.20
    } else if ch == ' ' {
        space_w
    } else {
        base
    };
    advance + letter_spacing_px
}

// ─── Line breaking ────────────────────────────────────────────────────────────

/// Find the byte offset within `text` where the line should break so that
/// the content from `line_start` fits within `available_width`.
///
/// Returns a byte offset in `[line_start, line_end]`.
/// Mirrors LayoutEngine::FindLineBreak in C++.
pub fn find_line_break(
    text: &str,
    line_start: usize,
    line_end: usize,
    available_width: f32,
    font_px: f32,
    letter_spacing: f32,
    word_break: WordBreak,
    overflow_wrap: OverflowWrap,
) -> usize {
    if line_start >= line_end {
        return line_end;
    }

    let end = line_end.min(text.len());
    let end = floor_char_boundary(text, end);
    if end <= line_start {
        return line_end;
    }

    // Fast path: everything fits
    let total_w = measure_text(
        text,
        line_start,
        end - line_start,
        font_px,
        letter_spacing,
        None,
    );
    if total_w <= available_width {
        return line_end;
    }

    // Find first character position that exceeds the available width
    let snippet = &text[line_start..end];
    let mut running_w = 0.0f32;
    let mut overflow_byte = end; // default: overflow at the very end

    for (byte_off, ch) in snippet.char_indices() {
        let cw = measure_char_width(ch, font_px, letter_spacing);
        if running_w + cw > available_width {
            overflow_byte = line_start + byte_off;
            break;
        }
        running_w += cw;
    }

    // word-break: break-all — any character is a valid break point
    if word_break == WordBreak::BreakAll {
        return overflow_byte.max(advance_one_char(text, line_start));
    }

    // Normal: scan backwards from overflow point for the last break opportunity
    let pre_overflow = &text[line_start..overflow_byte];
    let mut break_after_byte: Option<usize> = None;

    for (byte_off, ch) in pre_overflow.char_indices().rev() {
        if is_breakable_after(ch) {
            // break *after* this char
            break_after_byte = Some(line_start + byte_off + ch.len_utf8());
            break;
        }
    }

    if let Some(bp) = break_after_byte {
        return bp;
    }

    // No normal break found — check overflow-wrap / word-break policies
    if overflow_wrap == OverflowWrap::BreakWord
        || overflow_wrap == OverflowWrap::Anywhere
        || word_break == WordBreak::BreakWord
    {
        return overflow_byte.max(advance_one_char(text, line_start));
    }

    // word-break: keep-all — let the line overflow rather than break mid-word
    if word_break == WordBreak::KeepAll {
        return line_end;
    }

    // Default fallback: force break at the overflow character
    overflow_byte.max(advance_one_char(text, line_start))
}

// ─── Helpers ──────────────────────────────────────────────────────────────────

/// Return the byte offset one UTF-8 character past `start` in `text`.
fn advance_one_char(text: &str, start: usize) -> usize {
    if start >= text.len() {
        return text.len();
    }
    let ch_len = text[start..]
        .chars()
        .next()
        .map(|c| c.len_utf8())
        .unwrap_or(1);
    start + ch_len
}

/// Move `idx` back to the nearest UTF-8 character boundary.
pub fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

#[cfg(test)]
mod ascii_ltr_bidi_tests {
    use super::*;

    const MODES: [UnicodeBidi; 6] = [UnicodeBidi::Normal, UnicodeBidi::Embed,
        UnicodeBidi::Isolate, UnicodeBidi::Plaintext, UnicodeBidi::Override, UnicodeBidi::IsolateOverride];

    fn seed(start: usize, length: usize) -> LayoutLine {
        LayoutLine { text_start: start, text_length: length, x: 12.0, y: 24.0,
            width: 90.0, height: 20.0, char_x: vec![-0.0, 3.5, 19.0],
            char_x_key: 0x12345678, visual_segments: vec![VisualSegment {
                logical_start: start, length, level: 1, x: 7.0, width: 9.0,
            }], ..Default::default() }
    }

    fn parity(text: &str, direction: Direction, mode: UnicodeBidi) {
        // Non-ASCII material outside the selected range must not prevent an
        // ASCII line's admission. The seeded old segments must be cleared.
        let wrapped = format!("\u{e9}{text}\u{e9}");
        let line = seed(2, text.len());
        let mut old = line.clone();
        let mut new = line;
        let (_, before) = ascii_bidi_work::measure(true,
            || resolve_bidi_line(&wrapped, &mut old, direction, mode));
        let (_, after) = ascii_bidi_work::measure(false,
            || resolve_bidi_line(&wrapped, &mut new, direction, mode));
        assert_eq!(format!("{new:?}"), format!("{old:?}"),
            "text={text:?}, direction={direction:?}, mode={mode:?}");
        assert_eq!(new.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
            vec![(-0.0f32).to_bits(), 3.5f32.to_bits(), 19.0f32.to_bits()]);
        assert_eq!(new.char_x_key, 0x12345678);
        let eligible = !text.is_empty() && text.is_ascii() && direction == Direction::LTR
            && !matches!(mode, UnicodeBidi::Override | UnicodeBidi::IsolateOverride);
        let checked = !text.is_empty() && direction == Direction::LTR
            && !matches!(mode, UnicodeBidi::Override | UnicodeBidi::IsolateOverride);
        assert_eq!(after[0], usize::from(checked));
        assert_eq!(after[1], if checked { text.len() } else { 0 });
        assert_eq!(after[4], usize::from(eligible));
        if eligible {
            let analyzers = if mode == UnicodeBidi::Plaintext { 2 } else { 1 };
            assert_eq!((before[2], before[3]), (analyzers, analyzers * text.len()));
            assert_eq!((after[2], after[3], after[5], after[6]), (0, 0, 0, 0));
            let normalizes = text.contains('\n') || text.contains('\r');
            assert_eq!(before[5], usize::from(normalizes));
            assert_eq!(before[6], if normalizes { text.len() } else { 0 });
            assert!(new.visual_segments.is_empty());
        } else {
            assert_eq!(&after[2..4], &before[2..4], "analyzer fallback must be unchanged");
            assert_eq!(&after[5..7], &before[5..7], "normalization fallback must be unchanged");
        }
    }

    #[test]
    fn ascii_ltr_bidi_all_ascii_bytes_controls_modes_and_base_directions() {
        for byte in 0..=127u8 {
            let single = String::from_utf8(vec![byte]).unwrap();
            let surrounded = format!("Az9 {single} +12,345.67 $%-/ End");
            for direction in [Direction::LTR, Direction::RTL] {
                for mode in MODES {
                    parity(&single, direction, mode);
                    parity(&surrounded, direction, mode);
                }
            }
        }
        let all = String::from_utf8((0..=127u8).collect()).unwrap();
        for text in ["", all.as_str(), "\0\t\u{b}\u{c}\u{1c}\u{1d}\u{1e}\u{1f}\x7f",
            "abc\r\ndef\n\r123", "123 +456 $% ,.-_", "()[]{}<> + -"] {
            for direction in [Direction::LTR, Direction::RTL] {
                for mode in MODES { parity(text, direction, mode); }
            }
        }
    }

    #[test]
    fn ascii_ltr_bidi_every_ascii_pair_matches_unicode_bidi_oracle() {
        for a in 0..=127u8 {
            for b in 0..=127u8 {
                let text = String::from_utf8(vec![a, b]).unwrap();
                parity(&text, Direction::LTR, UnicodeBidi::Normal);
                parity(&text, Direction::LTR, UnicodeBidi::Plaintext);
            }
        }
    }

    #[test]
    fn ascii_ltr_bidi_unicode_and_invalid_ranges_keep_existing_fallback() {
        for text in ["a\u{301}", "a\u{5d0}1", "a\u{627}1", "a\u{202e}123\u{202c}",
            "a\u{2067}123\u{2069}", "a\u{2068}123\u{2069}", "a\u{200e}b", "\u{a0}"] {
            for direction in [Direction::LTR, Direction::RTL] {
                for mode in MODES { parity(text, direction, mode); }
            }
        }
        for (text, start, length) in [("abc", 0, 0), ("abc", 0, 4), ("\u{e9}abc", 1, 1)] {
            let mut old = seed(start, length);
            let mut new = old.clone();
            let (_, before) = ascii_bidi_work::measure(true,
                || resolve_bidi_line(text, &mut old, Direction::LTR, UnicodeBidi::Normal));
            let (_, after) = ascii_bidi_work::measure(false,
                || resolve_bidi_line(text, &mut new, Direction::LTR, UnicodeBidi::Normal));
            assert_eq!(format!("{old:?}"), format!("{new:?}"));
            assert_eq!(before, [0; 7]);
            assert_eq!(after, [0; 7]);
        }
    }

    fn assert_tree(a: &WebCore, b: &WebCore) -> usize {
        assert_eq!((&a.tag, &a.text, a.children.len()), (&b.tag, &b.text, b.children.len()));
        assert_eq!(a.layout.content_rect, b.layout.content_rect);
        assert_eq!(a.layout.border_rect, b.layout.border_rect);
        assert_eq!(a.layout.box_fragments, b.layout.box_fragments);
        assert_eq!(a.layout.line_cache.len(), b.layout.line_cache.len());
        let mut carets = 0;
        for (a, b) in a.layout.line_cache.iter().zip(&b.layout.line_cache) {
            assert_eq!((a.text_start, a.text_length, a.has_clamped_continuation),
                (b.text_start, b.text_length, b.has_clamped_continuation));
            assert_eq!([a.x, a.y, a.width, a.height, a.ascent, a.descent,
                a.extra_space_per_word, a.text_x_offset].map(f32::to_bits),
                [b.x, b.y, b.width, b.height, b.ascent, b.descent,
                b.extra_space_per_word, b.text_x_offset].map(f32::to_bits));
            assert_eq!(a.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                b.char_x.iter().map(|x| x.to_bits()).collect::<Vec<_>>());
            assert_eq!(format!("{:?}", a.visual_segments), format!("{:?}", b.visual_segments));
            carets += a.char_x.len();
        }
        carets + a.children.iter().zip(&b.children).map(|(a, b)| assert_tree(a, b)).sum::<usize>()
    }

    #[test]
    fn ascii_ltr_bidi_real_layout_retains_exact_carets_segments_and_pixels() {
        for scale in [1.0, 2.0] {
            let mut renderer = crate::Renderer::from_font_system(
                crate::layout::inline_layout::cache_test_font_system(false));
            for width in [96.0, 320.0] {
                for (direction, mode) in [("ltr", "normal"), ("ltr", "plaintext"),
                    ("rtl", "normal"), ("ltr", "bidi-override"), ("rtl", "bidi-override")] {
                    let html = format!("<style>body{{margin:0;background:white;color:black;font:16px/20px 'Rune Cache Fixture'}}p{{margin:0;direction:{direction};unicode-bidi:{mode}}}</style><p>Alpha 123 +45,67.8 USD / labels and wrapping words <span>styled text</span> tail.</p>");
                    let mut run = |baseline| {
                        let mut doc = crate::parse_html(&html);
                        doc.device_pixel_ratio = scale;
                        doc.reevaluate_stylesheet_media(width, 400.0);
                        let mut engine = crate::layout::LayoutEngine::new();
                        engine.viewport_h = 400.0;
                        engine.scale = scale;
                        engine.font_system = Some(&mut renderer.font_system);
                        let (_, work) = ascii_bidi_work::measure(baseline, || engine.layout(&mut doc, width));
                        let mut pixels = tiny_skia::Pixmap::new((width * scale) as u32, (400.0 * scale) as u32).unwrap();
                        renderer.invalidate_display_list();
                        renderer.render_in_viewport(&mut doc, &mut pixels, scale, Some((width, 400.0)));
                        (doc, pixels, work)
                    };
                    let (old, old_pixels, before) = run(true);
                    let (new, new_pixels, after) = run(false);
                    assert!(assert_tree(&old.root, &new.root) > 20, "real caret payload required");
                    assert!(old_pixels.pixels().iter().any(|pixel| pixel.red() < 80));
                    assert_eq!(old_pixels.data(), new_pixels.data());
                    if direction == "ltr" && matches!(mode, "normal" | "plaintext") {
                        let per_line = if mode == "plaintext" { 2 } else { 1 };
                        assert!(after[4] > 0);
                        assert_eq!(before[2] - after[2], per_line * after[4]);
                        assert_eq!(before[3] - after[3], per_line * after[1]);
                    }
                }
            }
        }
    }
}
