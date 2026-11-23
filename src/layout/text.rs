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
/// HTML "contained text auto directionality": whether the walk skips
/// `node` (and its subtree). `script`/`style`/comments never count; below
/// the root, `bdi`, `textarea`, an element with a valid `dir`, and a
/// shadow-tree slot showing assigned nodes are skipped. The one rule both
/// walkers use (this one and `SelectorTreeView::auto_direction`).
pub(crate) fn auto_direction_skips(node: &WebCore, is_root: bool) -> bool {
    matches!(node.tag.as_str(), "script" | "style" | "#comment")
        || !is_root && (matches!(node.tag.as_str(), "bdi" | "textarea")
            || crate::types::is_slot_showing_assigned_nodes(node)
            || node.attributes.get("dir").is_some_and(|dir| {
                dir.eq_ignore_ascii_case("ltr")
                    || dir.eq_ignore_ascii_case("rtl")
                    || dir.eq_ignore_ascii_case("auto")
            }))
}

pub fn first_strong_direction_in_subtree(root: &WebCore) -> Option<Direction> {
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if auto_direction_skips(node, std::ptr::eq(node, root)) {
            continue;
        }
        if let Some(direction) = first_strong_direction(&node.text) {
            return Some(direction);
        }
        pending.extend(node.children.iter().rev());
    }
    None
}

/// The direction a `dir=auto` shadow-tree slot takes from its assigned
/// nodes, kept on the slot by `Document::update_slot_auto_directions`
/// ("rtl"/"ltr"; absent while the slot shows its fallback).
pub(crate) const SLOT_AUTO_DIRECTION_KEY: &str = "__webcore_slot_auto_direction";

thread_local! {
    /// The slot directions of one `Document::matches` query
    /// (`SlotDirectionScope`); they win over the stored answers.
    static SLOT_DIRECTIONS: std::cell::RefCell<Option<Vec<(u32, Option<Direction>)>>> =
        const { std::cell::RefCell::new(None) };
}

/// Keeps current slot directions in force for one selector query.
pub(crate) struct SlotDirectionScope(Option<Vec<(u32, Option<Direction>)>>);

impl SlotDirectionScope {
    pub(crate) fn enter(entries: Vec<(u32, Option<Direction>)>) -> Self {
        SlotDirectionScope(SLOT_DIRECTIONS.with(|scope| scope.replace(Some(entries))))
    }
}

impl Drop for SlotDirectionScope {
    fn drop(&mut self) {
        let previous = self.0.take();
        SLOT_DIRECTIONS.with(|scope| *scope.borrow_mut() = previous);
    }
}

/// `node`'s auto direction from its assigned nodes when it is a slot that
/// has some (HTML §3.2.6.4), else `None`.
pub(crate) fn slot_assigned_direction(node: &WebCore) -> Option<Direction> {
    if node.tag != "slot" { return None; }
    // Scope active and naming this slot: its current answer wins.
    if let Some(Some(found)) = SLOT_DIRECTIONS.with(|scope| scope.borrow().as_ref()
        .map(|entries| entries.iter().find(|(id, _)| *id == node.node_id).map(|(_, direction)| *direction)))
    {
        return found;
    }
    match node.data.get(SLOT_AUTO_DIRECTION_KEY)?.as_str() {
        "rtl" => Some(Direction::RTL),
        _ => Some(Direction::LTR),
    }
}

pub fn html_auto_direction(node: &WebCore) -> Direction {
    if let Some(direction) = slot_assigned_direction(node) { return direction; }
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
/// Preserves source byte ranges and applies UAX #9 L1 before visual ordering.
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
    // UAX #9 resolves neutrals over the paragraph (rules W1-N2), not the
    // line: no-break spaces ending a wrapped line between two Latin words
    // stay left-to-right in a right-to-left paragraph (WPT
    // css-writing-modes `block-flow-direction-002-ref`, which wraps
    // `S&nbsp;&nbsp;&nbsp;` lines). Neutrals at either end of the line are
    // resolved with the text beyond it up to the nearest strong character;
    // the line itself is then reordered (L1, L2).
    let (before, after) = if unicode_bidi == UnicodeBidi::Plaintext {
        ("", "")
    } else {
        bidi_line_context(text, byte_start, byte_end)
    };
    let context_owned: String;
    let (analysed, offset) = if before.is_empty() && after.is_empty() {
        (line_text, 0)
    } else {
        context_owned = [before, line_text, after].concat()
            .chars().map(|c| if matches!(c, '\n' | '\r') { ' ' } else { c }).collect();
        (context_owned.as_str(), before.len())
    };
    #[cfg(test)]
    { ascii_bidi_work::record(2, 1); ascii_bidi_work::record(3, line_text.len()); }
    let bidi = BidiInfo::new(analysed, para_level);
    if bidi.paragraphs.is_empty() {
        line.visual_segments.clear();
        return;
    }
    let line_range = offset..offset + line_text.len();
    // Fast path: no RTL and paragraph is LTR
    let has_rtl = bidi.levels[line_range.clone()].iter().any(|l| l.is_rtl());
    if !has_rtl && para_dir == Direction::LTR {
        line.visual_segments.clear();
        return;
    }

    // CSS Text 3 white-space phase II points separators and trailing white
    // space to UAX #9 L1. Raw levels precede that reset; visual_runs applies
    // L1 and L2 while retaining byte ranges and each run's internal direction.
    line.visual_segments.clear();
    for paragraph in &bidi.paragraphs {
        let start = paragraph.range.start.max(line_range.start);
        let end = paragraph.range.end.min(line_range.end);
        if start >= end { continue; }
        let (levels, runs) = bidi.visual_runs(paragraph, start..end);
        for run in runs {
            line.visual_segments.push(VisualSegment {
                logical_start: byte_start + run.start - offset,
                length: run.end - run.start,
                level: levels[run.start].number(),
                x: 0.0,
                width: 0.0,
            });
        }
    }
}

thread_local! {
    /// Whether the line being resolved starts after, and ends at, a forced
    /// break that has no flat text (`<br>`).
    static FORCED_BREAK_EDGES: std::cell::Cell<(bool, bool)> = const { std::cell::Cell::new((false, false)) };
}

/// HTML renders `<br>` as a line feed, a UAX #9 paragraph separator (class
/// B), but it has no flat text here: while this guard lives, a line that
/// starts after one or ends at one takes no neutral-resolution context from
/// beyond it (WPT css-text `text-justify-and-trailing-spaces-003-ref`:
/// `XX&nbsp;&nbsp;&nbsp;XX&nbsp;<br>XXX` in a right-to-left block keeps its
/// last no-break space at the paragraph's level, on the left).
pub(crate) struct ForcedBreakEdges((bool, bool));

impl ForcedBreakEdges {
    pub(crate) fn enter(before: bool, after: bool) -> Self {
        Self(FORCED_BREAK_EDGES.with(|edges| edges.replace((before, after))))
    }
}

impl Drop for ForcedBreakEdges {
    fn drop(&mut self) {
        FORCED_BREAK_EDGES.with(|edges| edges.set(self.0));
    }
}

/// The text just outside `start..end` that UAX #9 needs to resolve neutral
/// characters at the line's ends: from the nearest strong (or number)
/// character before a neutral first character, and up to the nearest one
/// after a neutral last character. Bounded, and empty at paragraph
/// separators or explicit formatting characters.
fn bidi_line_context(text: &str, start: usize, end: usize) -> (&str, &str) {
    const LIMIT: usize = 256;
    let (break_before, break_after) = FORCED_BREAK_EDGES.with(|edges| edges.get());
    fn neutral(ch: char) -> Option<bool> {
        use BidiClass::*;
        match unicode_bidi::bidi_class(ch) {
            L | R | AL | EN | AN => Some(false),
            B | LRE | RLE | LRO | RLO | PDF | LRI | RLI | FSI | PDI => None,
            _ => Some(true),
        }
    }
    let line = &text[start..end];
    let mut from = start;
    if !break_before && line.chars().next().and_then(neutral) == Some(true) {
        for (index, ch) in text[..start].char_indices().rev() {
            if start - index > LIMIT { break; }
            match neutral(ch) {
                None => break,
                Some(true) => {}
                Some(false) => { from = index; break; }
            }
        }
    }
    let mut to = end;
    if !break_after && line.chars().next_back().and_then(neutral) == Some(true) {
        for (index, ch) in text[end..].char_indices() {
            if index > LIMIT { break; }
            match neutral(ch) {
                None => break,
                Some(true) => {}
                Some(false) => { to = end + index + ch.len_utf8(); break; }
            }
        }
    }
    // Context without a strong character changes nothing.
    let before = if from < start { &text[from..start] } else { "" };
    let after = if to > end { &text[end..to] } else { "" };
    (before, after)
}

/// `resolve_bidi_line` with UAX #9 controls inserted at source byte offsets,
/// as CSS Writing Modes 4 §2.4.2 maps nested inline `unicode-bidi` values.
/// Segments map back to source bytes; the controls own no segment.
pub fn resolve_bidi_line_with_controls(
    text: &str,
    line: &mut LayoutLine,
    para_dir: Direction,
    unicode_bidi: UnicodeBidi,
    controls: &[(usize, &'static str)],
) {
    let byte_start = line.text_start;
    let byte_end = byte_start + line.text_length;
    if controls.is_empty() || byte_end > text.len() || line.text_length == 0
        || !text.is_char_boundary(byte_start) || !text.is_char_boundary(byte_end)
        || matches!(unicode_bidi, UnicodeBidi::Override | UnicodeBidi::IsolateOverride)
    {
        resolve_bidi_line(text, line, para_dir, unicode_bidi);
        return;
    }
    let mut augmented = String::with_capacity(line.text_length + controls.len() * 6);
    // Source offset (relative to the line) of each augmented byte; None for controls.
    let mut source = Vec::with_capacity(augmented.capacity());
    let mut cursor = byte_start;
    let mut copy_to = |augmented: &mut String, source: &mut Vec<Option<usize>>, cursor: &mut usize, to: usize| {
        let to = to.clamp(*cursor, byte_end);
        for (offset, ch) in text[*cursor..to].char_indices() {
            let ch = if matches!(ch, '\n' | '\r') { ' ' } else { ch };
            augmented.push(ch);
            source.extend((0..ch.len_utf8()).map(|k| Some(*cursor - byte_start + offset + k)));
        }
        *cursor = to;
    };
    for &(offset, control) in controls {
        if !text.is_char_boundary(offset.clamp(byte_start, byte_end)) { continue; }
        copy_to(&mut augmented, &mut source, &mut cursor, offset);
        augmented.push_str(control);
        source.extend((0..control.len()).map(|_| None));
    }
    copy_to(&mut augmented, &mut source, &mut cursor, byte_end);
    let para_dir = if unicode_bidi == UnicodeBidi::Plaintext {
        detect_paragraph_direction(&text[byte_start..byte_end])
    } else {
        para_dir
    };
    let bidi = BidiInfo::new(&augmented, Some(match para_dir {
        Direction::LTR => Level::ltr(),
        Direction::RTL => Level::rtl(),
    }));
    line.visual_segments.clear();
    if !bidi.levels.iter().zip(&source).any(|(level, source)| source.is_some() && level.is_rtl())
        && para_dir == Direction::LTR
    {
        return;
    }
    for paragraph in &bidi.paragraphs {
        let (levels, runs) = bidi.visual_runs(paragraph, paragraph.range.clone());
        for run in runs {
            // Controls only sit between source characters, so a run's source
            // bytes are contiguous.
            let Some(first) = (run.start..run.end).find(|&i| source[i].is_some()) else { continue; };
            let last = (run.start..run.end).rev().find(|&i| source[i].is_some()).unwrap();
            let (start, end) = (source[first].unwrap(), source[last].unwrap() + 1);
            line.visual_segments.push(VisualSegment {
                logical_start: byte_start + start,
                length: end - start,
                level: levels[first].number(),
                x: 0.0,
                width: 0.0,
            });
        }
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
            assert_eq!(a.word_justify_from, b.word_justify_from);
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

/// Unicode joining types (ArabicShaping.txt) of the Arabic, Syriac and
/// N'Ko letters; anything else is `None` (non-joining). One table for
/// layout's joined advances (`inline_layout::join_cursive_across_texts`)
/// and carets, and paint's join context (`join_context_text`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Joining { Dual, Right, Causing, Transparent, None }

pub(crate) fn joining_type(ch: char) -> Joining {
    let code = ch as u32;
    match code {
        0x200d | 0x0640 | 0x07fa | 0x180a => Joining::Causing,
        // Mongolian and Adlam (ArabicShaping.txt; WPT css-text `shaping-023`..`-025`).
        0x180b..=0x180d | 0x180f | 0x1885 | 0x1886 | 0x18a9 | 0x1e944..=0x1e94b => Joining::Transparent,
        0x1807 | 0x1820..=0x1878 | 0x1887..=0x18a8 | 0x18aa | 0x1e900..=0x1e943 => Joining::Dual,
        0x0610..=0x061a | 0x064b..=0x065f | 0x0670 | 0x06d6..=0x06dc | 0x06df..=0x06e4 | 0x06e7 | 0x06e8
        | 0x06ea..=0x06ed | 0x0711 | 0x0730..=0x074a | 0x07eb..=0x07f3 | 0x08ca..=0x08e1 | 0x08e3..=0x08ff
        | 0x200b | 0x034f | 0xfe00..=0xfe0f | 0x00ad => Joining::Transparent,
        0x0622..=0x0625 | 0x0627 | 0x0629 | 0x062f..=0x0632 | 0x0648 | 0x0671..=0x0673 | 0x0675..=0x0677
        | 0x0688..=0x0699 | 0x06c0 | 0x06c3..=0x06cb | 0x06cd | 0x06cf | 0x06d2 | 0x06d3 | 0x06d5
        | 0x06ee | 0x06ef | 0x0759..=0x075b | 0x076b | 0x076c | 0x0771 | 0x0773 | 0x0774 | 0x0778 | 0x0779
        | 0x08aa..=0x08ac | 0x08ae | 0x08b1 | 0x08b2 | 0x08b9 | 0x0710 | 0x0715..=0x0719 | 0x071e | 0x0728
        | 0x072a | 0x072c | 0x072f | 0x074d => Joining::Right,
        0x0620 | 0x0626 | 0x0628 | 0x062a..=0x062e | 0x0633..=0x063f | 0x0641..=0x0647 | 0x0649 | 0x064a
        | 0x066e | 0x066f | 0x0678..=0x0687 | 0x069a..=0x06bf | 0x06c1 | 0x06c2 | 0x06cc | 0x06ce | 0x06d0
        | 0x06d1 | 0x06fa..=0x06fc | 0x06ff | 0x0750..=0x077f | 0x08a0..=0x08c8 | 0x0712..=0x072f
        | 0x074e | 0x074f | 0x07ca..=0x07ea => Joining::Dual,
        _ => Joining::None,
    }
}

/// css-text-3 §7.1: the word-separator characters, which take `word-spacing`
/// and are inter-word justification opportunities (§6.4): the space, the
/// no-break space, the Ethiopic word space, the Aegean word separators, the
/// Ugaritic word divider and the Phoenician word separator. The one
/// predicate for layout (items, carets, intrinsic sizes) and paint
/// (advances, replay), so their counts cannot drift apart.
pub(crate) fn is_word_separator(ch: char) -> bool {
    matches!(ch, ' ' | '\u{a0}' | '\u{1361}' | '\u{10100}' | '\u{10101}' | '\u{1039f}' | '\u{1091f}')
}

/// css-text-3 §8.2: letter-spacing goes after each typographic character
/// unit, an extended grapheme cluster, not after each character or glyph.
/// The units of `text` as (start, end, spaced): a unit takes spacing unless
/// its first character is one `letter_spacing_skips_after` exempts
/// (cursive letters, zero-width format controls). Layout counts the spaced
/// units (`inline_letter_tracking`); paint gives each unit its own span
/// (`display_list_replay::shape_control_text`), so both agree on `s` per
/// unit, a `e` + U+0301 or a Devanagari conjunct included.
pub(crate) fn letter_spacing_units(text: &str) -> impl Iterator<Item = (usize, usize, bool)> + '_ {
    use unicode_segmentation::UnicodeSegmentation;
    let mut previous = None;
    // ASCII has no extending characters and nothing letter-spacing skips:
    // each byte but a CR before LF is its own spaced unit.
    let ascii = text.is_ascii().then(|| text.bytes().enumerate()
        .filter(move |&(at, byte)| !(byte == b'\r' && text.as_bytes().get(at + 1) == Some(&b'\n')))
        .map(move |(at, byte)| (at - usize::from(byte == b'\n' && at > 0 && text.as_bytes()[at - 1] == b'\r'), at + 1)));
    let ascii_units = ascii.into_iter().flatten().map(|(start, end)| (start, end, true));
    let graphemes = (!text.is_ascii()).then(|| text.grapheme_indices(true)).into_iter().flatten();
    ascii_units.chain(graphemes.map(move |(start, unit)| {
        let first = unit.chars().next().unwrap_or(' ');
        let spaced = !crate::layout::inline_layout::letter_spacing_skips_after(previous, first);
        previous = unit.chars().next_back();
        (start, start + unit.len(), spaced)
    }))
}

/// css-text-3 §7.3: whether shaping breaks at `node`'s `left` (else right)
/// edge: inline-axis margin, border or padding on that side, or bidi
/// isolation (`unicode-bidi: isolate`/`isolate-override`/`plaintext`, or a
/// `dir` attribute, which HTML's UA sheet isolates). The joining scripts
/// run right to left, so text leaves an element by its left edge and
/// enters one by its right edge, whatever its `direction` (WPT
/// `boundary-shaping-009`). One predicate for layout's joined advances
/// (`inline_layout::ShapingBoundary`) and paint's join context
/// (`shaping_broken_between`), and layout's carets (`fill_char_x_for_line_impl`).
pub(crate) fn element_breaks_shaping(node: &WebCore, left: bool) -> bool {
    if node.is_text_node() { return false; }
    let style = &node.style;
    let zero = |length: &CssLength| matches!(length, CssLength::Zero | CssLength::Px(0.0)) || length.is_auto();
    let (margin, padding, border) = if left {
        (&style.spacing.margin_left, &style.spacing.padding_left, style.border.border_left_style)
    } else {
        (&style.spacing.margin_right, &style.spacing.padding_right, style.border.border_right_style)
    };
    !zero(margin) || !zero(padding) || border != BorderStyle::None
        || matches!(style.box_.unicode_bidi, UnicodeBidi::Isolate | UnicodeBidi::IsolateOverride | UnicodeBidi::Plaintext)
        || node.attributes.get("dir").is_some()
        // css-text-3 §7.3: a `vertical-align` other than `baseline` breaks
        // shaping too (WPT `boundary-shaping-006`).
        || !matches!(style.box_.vertical_align, VerticalAlign::Baseline)
}

/// Step 1 of grouping text across element boundaries (OG-text design):
/// only a boundary after a non-ASCII character groups, which keeps Latin
/// text on its per-element path until the cost is measured.
pub(crate) const GROUP_NEEDS_NON_ASCII: bool = true;

/// Whether `node`, entered or left between two texts, changes anything
/// paint draws per text run, so the texts cannot be drawn as one shaped
/// run: a locally set inherited property (font, color, spacing …), its own
/// background, text decoration, opacity, filter, a non-static position, an
/// outline, a box shadow, or anything that breaks shaping on either edge.
pub(crate) fn element_breaks_grouping(node: &WebCore) -> bool {
    if node.is_text_node() { return false; }
    // Inline-axis margin, border or padding on either edge: the far-side
    // rule of `element_breaks_shaping` holds for right-to-left cursive
    // joining only, and paint draws the gap between the runs.
    if element_breaks_shaping(node, true) || element_breaks_shaping(node, false) { return true; }
    let style = &node.style;
    let background = &style.background;
    style.local_inherited_properties != 0
        || background.background_color.a > 0 || !background.background_image_url.is_empty()
        || !matches!(background.gradient_type, GradientType::None)
        || style.box_.text_decoration.has_lines()
        || style.effects.opacity < 1.0 || !style.effects.css_filter.ops.is_empty()
        || style.box_.position != Position::Static
        // Box decorations drawn from the element's own fragments keep the
        // per-element path (WPT `shaping-016`, an outlined span).
        || style.border.outline_style != BorderStyle::None || !style.effects.box_shadow.is_empty()
}

/// [`shaping_broken_between`], or an element entered or left between the
/// texts at paths `a` and `b` breaks grouping ([`element_breaks_grouping`]).
pub(crate) fn grouping_broken_between(root: &WebCore, a: &[usize], b: &[usize]) -> bool {
    if shaping_broken_between(root, a, b) { return true; }
    let common = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let breaks = |path: &[usize]| {
        let mut current = root;
        for (depth, &step) in path.iter().enumerate() {
            let Some(child) = current.effective_children().get(step) else { return true };
            current = child;
            if depth >= common && element_breaks_grouping(current) { return true; }
        }
        false
    };
    // An element between the two texts (an empty padded span, a `<wbr>`):
    // layout's `ShapingBoundary` sees it, so paint must too.
    fn subtree_breaks(node: &WebCore) -> bool {
        element_breaks_grouping(node) || node.effective_children().iter().any(subtree_breaks)
    }
    let mut parent = root;
    for &step in &a[..common] {
        let Some(child) = parent.effective_children().get(step) else { return true };
        parent = child;
    }
    let between = match (a.get(common), b.get(common)) {
        (Some(&x), Some(&y)) if x < y => x + 1..y,
        (Some(&x), Some(&y)) => y + 1..x,
        _ => 0..0,
    };
    breaks(a) || breaks(b) || parent.effective_children().get(between).is_some_and(|nodes| nodes.iter().any(subtree_breaks))
}

/// Whether texts ending in `before` and starting with `after` may share a
/// shaping group. Not across white space, nor (step 1 of the grouping
/// design) after ASCII; nor next to East Asian ideographs, kana, wide
/// letters or CJK punctuation: text-spacing-trim and text-autospace space
/// those per character across element edges, which one shaped run would
/// lose (WPT `text-spacing-trim-span-001`, `国）<span>（国</span>`).
pub(crate) fn group_boundary_chars(before: char, after: char) -> bool {
    use crate::css::text_spacing::{east_asian_wide_or_fullwidth_letter, punctuation_class, spacing_class,
        PunctuationClass, SpacingClass};
    let east_asian = |ch: char| spacing_class(ch) == SpacingClass::Ideograph
        || punctuation_class(ch) != PunctuationClass::Other
        || east_asian_wide_or_fullwidth_letter(ch as u32);
    // A zero-width break opportunity ends a group like white space (WPT
    // `word-space-transform-008`, `h&#x200B;<wbr>i`).
    // A combining mark shapes with its base: it is inside the base's
    // grapheme cluster whatever element holds it, so the boundary groups
    // after ASCII too (css-text-3 §5.1 typographic character units; WPT
    // `text-autospace-elements-007`: `a<span>&#x301;&#x302;</span>永`).
    if !after.is_whitespace() && !matches!(after, '\u{200c}' | '\u{200d}') && !before.is_whitespace()
        && spacing_class(after) == SpacingClass::Transparent
    {
        return true;
    }
    let ends_group = |ch: char| ch.is_whitespace() || matches!(ch, '\u{200b}' | '\u{2060}' | '\u{feff}');
    !ends_group(before) && !ends_group(after) && !(GROUP_NEEDS_NON_ASCII && before.is_ascii())
        && !east_asian(before) && !east_asian(after)
}

/// Whether the boundary at byte `at` of `flat` (between two inline runs)
/// is inside one shaping group, so both sides shape and draw as one run
/// (css-text-3 §7.3: shaping is not broken across inline box boundaries
/// with no formatting change; WPT `boundary-shaping-*`, `shaping_lig-000`).
/// See [`group_boundary_chars`] for the characters that end a group.
pub(crate) fn groups_across(root: &WebCore, runs: &[InlineRun], flat: &str, at: usize) -> bool {
    let (Some(before), Some(after)) = (flat.get(..at).and_then(|text| text.chars().next_back()),
        flat.get(at..).and_then(|text| text.chars().next())) else { return false };
    if !group_boundary_chars(before, after) { return false; }
    let run_at = |offset: usize| runs.iter().find(|run| run.text_offset <= offset
        && offset < run.text_offset + run.length);
    match (run_at(at - before.len_utf8()), run_at(at)) {
        // A `::first-letter` run has no element edge: compare what it may change.
        (Some(a), Some(b)) => !std::ptr::eq(a, b) && a.style.font == b.style.font && a.style.text.color == b.style.text.color
            && a.style.text.text_transform == b.style.text.text_transform
            && !grouping_broken_between(root, &a.path, &b.path),
        _ => false,
    }
}


/// Whether an element entered or left between the texts at `a` and `b`
/// (paths from `root`) has inline-axis margin, border or padding, or
/// isolates its content for bidi: css-text-3 §7.3 lets shaping break there.
pub(crate) fn shaping_broken_between(root: &WebCore, a: &[usize], b: &[usize]) -> bool {
    let common = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    // The joining scripts here run right to left, so text leaves an
    // element by its left edge and enters one by its right edge, whatever
    // the element's `direction` (WPT `boundary-shaping-009`).
    let breaks = |path: &[usize], end: bool| {
        let mut current = root;
        for (depth, &step) in path.iter().enumerate() {
            let Some(child) = current.effective_children().get(step) else { return false };
            current = child;
            if depth < common || current.is_text_node() { continue; }
            if crate::layout::text::element_breaks_shaping(current, end) { return true; }
        }
        false
    };
    breaks(a, true) || breaks(b, false) || atomic_inline_between(root, a, b, common)
}

/// Whether an in-flow atomic inline lies between the runs at paths `a` and
/// `b` (tree order, `common` leading steps shared). Blink's text content
/// holds such a box as U+FFFC, which is non-joining, so cursive text on
/// either side shapes apart (WPT `boundary-shaping-009` reference:
/// `السلام<span style=display:inline-block>&nbsp;</span>عليكم` keeps an
/// unjoined final م).
fn atomic_inline_between(root: &WebCore, a: &[usize], b: &[usize], common: usize) -> bool {
    fn holds_atomic(node: &WebCore) -> bool {
        if node.is_text_node() || node.used_display() == crate::types::Display::None
            || matches!(node.style.box_.position, crate::types::Position::Absolute | crate::types::Position::Fixed)
            || node.style.box_.float != crate::types::Float::None { return false; }
        matches!(node.used_display(), crate::types::Display::InlineBlock | crate::types::Display::InlineFlex | crate::types::Display::InlineGrid
            | crate::types::Display::InlineTable) || node.is_atomic_inline_replaced()
            || (node.used_display() == crate::types::Display::Inline && node.effective_children().iter().any(holds_atomic))
    }
    let node_at = |path: &[usize]| path.iter().try_fold(root, |node, &step| node.effective_children().get(step));
    if common >= a.len() || common >= b.len() { return false; }
    let Some(parent) = node_at(&a[..common]) else { return false };
    let siblings = parent.effective_children();
    if a[common] < b[common] && siblings.get(a[common] + 1..b[common]).is_some_and(|between| between.iter().any(holds_atomic)) {
        return true;
    }
    // Inside the box `a` leaves and the box `b` enters: the siblings after
    // `a`'s step and before `b`'s at each deeper level.
    let after_a = (common + 1..a.len()).any(|depth| node_at(&a[..depth]).is_some_and(|node|
        node.effective_children().get(a[depth] + 1..).is_some_and(|rest| rest.iter().any(holds_atomic))));
    let before_b = (common + 1..b.len()).any(|depth| node_at(&b[..depth]).is_some_and(|node|
        node.effective_children().get(..b[depth]).is_some_and(|rest| rest.iter().any(holds_atomic))));
    after_a || before_b
}

/// `text` with a U+200D before it when the logical text `before` it ends
/// with a character that joins to its left and `text` starts with one
/// joining to its right, and after it in the mirror case. Marks between
/// are transparent.
pub(crate) fn join_context_text(text: String, before: &str, after: &str) -> String {
    match cursive_join_sides(&text, before, after) {
        (false, false) => text,
        (true, false) => format!("\u{200d}{text}"),
        (false, true) => format!("{text}\u{200d}"),
        (true, true) => format!("\u{200d}{text}\u{200d}"),
    }
}

/// css-text-3 §7.3: whether the piece `text` drawn for `flat[s..e]` joins
/// the text before it (lead) and after it (trail): the facing letters join
/// (`cursive_join_sides`) and no element edge between their runs breaks
/// shaping (`shaping_broken_between`). The one predicate for layout's
/// carets (`fill_char_x_for_line_impl`) and paint's pieces.
pub(crate) fn cursive_join_context(root: &WebCore, runs: &[InlineRun], flat: &str, s: usize, e: usize,
    text: &str) -> (bool, bool) {
    if text.is_ascii() || s > e || e > flat.len() { return (false, false); }
    let (lead, trail) = cursive_join_sides(text, &flat[..s], &flat[e..]);
    if !lead && !trail { return (false, false); }
    let path_at = |offset: usize| runs.iter().find(|run| run.text_offset <= offset
        && offset < run.text_offset + run.length).map(|run| run.path.as_slice());
    let joins = |a: usize, b: usize| match (path_at(a), path_at(b)) {
        (Some(a), Some(b)) => !shaping_broken_between(root, a, b),
        _ => true,
    };
    (lead && s > 0 && joins(s - 1, s), trail && e < flat.len() && e > 0 && joins(e - 1, e))
}

/// Whether `text` joins the logical text `before` it (lead) and `after`
/// it (trail): the facing letters join toward each other, with marks
/// between them transparent. ASCII text never joins.
pub(crate) fn cursive_join_sides(text: &str, before: &str, after: &str) -> (bool, bool) {
    let significant = |ch: &char| joining_type(*ch) != Joining::Transparent;
    let joins_after = |ch: Option<char>| ch.is_some_and(|ch| matches!(joining_type(ch), Joining::Dual | Joining::Causing));
    let joins_before = |ch: Option<char>| ch.is_some_and(|ch| matches!(joining_type(ch), Joining::Dual | Joining::Right
        | Joining::Causing));
    if text.is_ascii() { return (false, false); }
    let lead = joins_after(before.chars().rev().find(significant)) && joins_before(text.chars().find(significant));
    let trail = joins_after(text.chars().rev().find(significant)) && joins_before(after.chars().find(significant));
    (lead, trail)
}
