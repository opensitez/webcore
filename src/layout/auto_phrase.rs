//! css-text-4 §5.2 `word-break: auto-phrase`: break Japanese text at phrase
//! (bunsetsu) boundaries, as `keep-all` would inside a phrase; a phrase that
//! does not fit a line falls back to `normal` (WPT
//! `word-break-auto-phrase-overflow-001`, `-wbr-nobr-001`).
//!
//! Phrases are "UA-defined" (spec). Chrome uses an ML model (BudouX). Here:
//! ICU4X's dictionary word segmenter (its compiled CJ dictionary, already a
//! dependency) gives words; each word made of hiragana only (particles,
//! auxiliaries, okurigana), or of closing punctuation, small kana and the
//! prolonged sound mark, joins the phrase before it, and a phrase never ends
//! after an opening bracket (`東京|へ|行き|ましょ|う|。` → `東京へ|行きましょう。`).
//! Applied only to text with kana (Japanese); other text, or text the
//! dictionary does not cover, keeps `normal` (allowed: "no phrase detection
//! for the content language" falls back to `normal`; WPT
//! `word-break-auto-phrase-002`, `-fallback-001`).
//!
//! The tokenizer runs with `normal`; this pass then turns each `normal`
//! opportunity strictly inside a phrase into an emergency one
//! (`EmergencyBreak::WrapOnly`: used only when nothing else fits, and not a
//! min-content break, WPT `word-break-auto-phrase-intrinsic-001`).

use super::inline_layout::{EdgeTrim, EmergencyBreak, InlineItem, InlineItemKind};
use crate::types::OverflowWrap;

fn is_kana(ch: char) -> bool {
    matches!(ch as u32, 0x3041..=0x309f | 0x30a0..=0x30ff | 0x31f0..=0x31ff | 0xff66..=0xff9f)
}

fn is_hiragana(ch: char) -> bool {
    matches!(ch as u32, 0x3041..=0x309f)
}

/// Characters phrase segmentation applies between.
fn is_japanese(ch: char) -> bool {
    is_kana(ch) || matches!(ch as u32, 0x3000..=0x303f | 0x3400..=0x4dbf | 0x4e00..=0x9fff
        | 0xf900..=0xfaff | 0xff01..=0xff60 | 0x20000..=0x3134f)
}

/// Joins the phrase before it: closing punctuation, small kana, the
/// prolonged sound mark, iteration marks.
fn is_trailing_mark(ch: char) -> bool {
    matches!(ch, '、' | '。' | '，' | '．' | '・' | '：' | '；' | '！' | '？' | '」' | '』' | '）' | '】' | '〕'
        | '〉' | '》' | '〙' | '〗' | '｝' | '］' | '〜' | 'ー' | 'ゝ' | 'ゞ' | 'ヽ' | 'ヾ' | '々'
        | 'ぁ' | 'ぃ' | 'ぅ' | 'ぇ' | 'ぉ' | 'っ' | 'ゃ' | 'ゅ' | 'ょ' | 'ゎ'
        | 'ァ' | 'ィ' | 'ゥ' | 'ェ' | 'ォ' | 'ッ' | 'ャ' | 'ュ' | 'ョ' | 'ヮ')
}

fn is_opening_bracket(ch: char) -> bool {
    matches!(ch, '「' | '『' | '（' | '【' | '〔' | '〈' | '《' | '〘' | '〖' | '｛' | '［')
}

/// Byte offsets in `text` where a phrase ends (and the next starts).
pub(crate) fn phrase_boundaries(text: &str) -> Vec<usize> {
    let segmenter = icu_segmenter::WordSegmenter::new_dictionary(Default::default());
    let breaks: Vec<usize> = segmenter.segment_str(text).collect();
    let mut out = Vec::new();
    for pair in breaks.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if start == 0 || end <= start { continue; }
        let word = &text[start..end];
        let before = text[..start].chars().next_back();
        let joins_previous = word.chars().all(is_hiragana) && !before.is_some_and(|ch| matches!(ch, '、' | '。' | '！' | '？'))
            || word.chars().all(is_trailing_mark)
            || before.is_some_and(is_opening_bracket);
        if !joins_previous { out.push(start); }
    }
    out
}

/// Source offsets for CSS Text's virtual word-space separators.
pub(crate) fn word_space_boundaries(text: &str, language: u32) -> Vec<usize> {
    let mut offsets = Vec::new();
    let run = WordSpaceRun { start: 0, end: text.len(), language, path: &[] };
    word_space_run_boundaries(text, &[run], |offset, _, _| offsets.push(offset));
    offsets
}

/// A nonempty slice of the formatting context's text. A gap separates runs
/// across an atomic box, forced break, or other interruption to phrasing.
pub(crate) struct WordSpaceRun<'a> {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) language: u32,
    pub(crate) path: &'a [usize],
}

/// Finds boundaries in source order, ignoring inline box seams when detecting
/// phrases. A separator at a seam belongs to the deepest common ancestor of
/// the runs, outside the inline boxes opening or closing at that seam.
pub(crate) fn word_space_run_boundaries(
    text: &str,
    mut runs: &[WordSpaceRun<'_>],
    mut boundary: impl FnMut(usize, &[usize], usize),
) {
    let mut group_start = 0;
    while let Some(first) = runs.first() {
        let adjacent = runs.windows(2).take_while(|pair| {
            pair[0].language == pair[1].language && pair[0].end == pair[1].start
        });
        let (group, remaining) = runs.split_at(adjacent.count() + 1);
        runs = remaining;
        if let Some(source) = text.get(first.start..group.last().unwrap().end) {
            let mut left = 0;
            for offset in phrase_space_offsets(source, first.language) {
                let offset = first.start + offset;
                while group[left].end < offset { left += 1; }
                let path = group[left].path;
                let owner = if group[left].end == offset && let Some(right) = group.get(left + 1) {
                    let common = path.iter().zip(right.path).take_while(|(a, b)| a == b).count();
                    &path[..common]
                } else {
                    path
                };
                boundary(offset, owner, group_start + left);
            }
        }
        group_start += group.len();
    }
}

fn phrase_space_offsets(text: &str, language: u32) -> Vec<usize> {
    let mut boundaries = match language.to_be_bytes() {
        [0, 0, b'j', b'a'] if text.chars().any(is_japanese) => {
            let mut offsets = phrase_boundaries(text);
            offsets.retain(|&at| {
                text[..at].chars().next_back().is_some_and(is_japanese)
                    && text[at..].chars().next().is_some_and(is_japanese)
            });
            offsets
        }
        [0, 0, b't', b'h'] | [0, 0, b'l', b'o'] | [0, 0, b'k', b'm'] | [0, 0, b'm', b'y'] => {
            super::inline_layout::complex_context_breaks(text, true)
        }
        _ => return Vec::new(),
    };
    let unseparated = |ch: char| !ch.is_whitespace() && ch != '\u{200b}' && !super::text::is_word_separator(ch);
    boundaries.retain(|&at| {
        text[..at].chars().next_back().is_some_and(unseparated)
            && text[at..].chars().next().is_some_and(unseparated)
    });
    boundaries
}

/// UAX #14 class GL (and WJ, ZWJ): no break on either side (LB11, LB12,
/// LB12a; WPT `word-break-auto-phrase-003/004`).
fn glues(ch: char) -> bool {
    matches!(ch, '\u{00a0}' | '\u{202f}' | '\u{2007}' | '\u{2011}' | '\u{2060}' | '\u{feff}' | '\u{200d}' | '\u{034f}')
}

fn demote(item: &mut InlineItem, emergency: EmergencyBreak) {
    item.breakable = false;
    if item.emergency_break == EmergencyBreak::None { item.emergency_break = emergency; }
}

/// Turns the `normal` opportunities of `items` (the items one text
/// produced, `text` starting at flat offset `base_offset`) that fall inside
/// a phrase into emergency ones, and hyphenation opportunities too: a word
/// hyphenates only when it overflows, never for min-content (WPT
/// `word-break-auto-phrase-006` vs `-008`).
pub(crate) fn demote_inner_breaks(text: &str, base_offset: usize, items: &mut [InlineItem], overflow_wrap: OverflowWrap) {
    for index in 1..items.len() {
        if items[index].breakable && matches!(items[index - 1].edge_trim, EdgeTrim::Hyphen { .. }) {
            demote(&mut items[index], EmergencyBreak::WrapOnly);
        }
    }
    if !text.chars().any(is_kana) { return; }
    let boundaries = phrase_boundaries(text);
    for item in items {
        let InlineItemKind::Text { text_start, .. } = item.kind else { continue; };
        if text_start <= base_offset || !item.breakable && overflow_wrap != OverflowWrap::Anywhere { continue; }
        let at = text_start - base_offset;
        let (Some(before), Some(after)) = (text.get(..at).and_then(|s| s.chars().next_back()),
            text.get(at..).and_then(|s| s.chars().next())) else { continue; };
        if glues(before) || glues(after) {
            item.breakable = false;
            continue;
        }
        if !is_japanese(before) || !is_japanese(after) || boundaries.binary_search(&at).is_ok() { continue; }
        // `overflow-wrap:anywhere` may split at any intra-phrase character
        // boundary, including one UAX #14 normally prohibits before closing
        // punctuation. It also makes these emergency opportunities count
        // for min-content (WPT -overflow-001). Without `anywhere`, only an
        // existing normal opportunity is demoted, and stays out of min-content.
        if item.breakable {
            demote(item, if overflow_wrap == OverflowWrap::Anywhere {
                EmergencyBreak::MinContent
            } else {
                EmergencyBreak::WrapOnly
            });
        } else {
            item.emergency_break = EmergencyBreak::MinContent;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{demote_inner_breaks, phrase_boundaries};
    use crate::layout::inline_layout::{EdgeTrim, EmergencyBreak, InlineItem, InlineItemKind};
    use crate::types::OverflowWrap;

    fn boundary_items(text: &str, breakable: bool) -> Vec<InlineItem> {
        let split = text.find('。').unwrap();
        [0..split, split..text.len()].into_iter().map(|range| InlineItem {
            kind: InlineItemKind::Text { text_start: range.start, text_len: range.len(), path: Vec::new(), tab_stop: None },
            advance: 10.0, ascent: 8.0, descent: 2.0, height: 10.0,
            is_space: false, breakable: range.start == split && breakable, break_after: false,
            hang_at_line_end: false, inline_box_end: false, emergency_break: EmergencyBreak::None,
            edge_trim: EdgeTrim::None,
        }).collect()
    }

    fn phrases(text: &str) -> Vec<&str> {
        let mut out = Vec::new();
        let mut start = 0;
        for at in phrase_boundaries(text) { out.push(&text[start..at]); start = at; }
        out.push(&text[start..]);
        out
    }

    #[test]
    fn japanese_phrases() {
        assert_eq!(phrases("東京へ行きましょう。"), ["東京へ", "行きましょう。"]);
        assert_eq!(phrases("楽しいドライブ。"), ["楽しい", "ドライブ。"]);
        assert_eq!(phrases("ドライブ"), ["ドライブ"]);
        assert_eq!(phrases("楽しいドライブ、楽しいドライブ。"), ["楽しい", "ドライブ、", "楽しい", "ドライブ。"]);
    }

    #[test]
    fn word_space_boundaries_follow_content_language_and_authored_separators() {
        use crate::layout::inline_layout::hyphenation::language_key;
        let ja = language_key("ja-JP");
        let th = language_key("th");
        let untagged = language_key("");
        assert_eq!(super::word_space_boundaries("東京へ行きましょう。", ja), ["東京へ".len()]);
        assert!(super::word_space_boundaries("東京へ\u{3000}行きましょう。", ja).is_empty());
        assert!(super::word_space_boundaries("東京へ\u{200b}行きましょう。", ja).is_empty());
        assert!(super::word_space_boundaries("東京へ行きましょう。", untagged).is_empty());
        assert_eq!(super::word_space_boundaries("กรุงเทพคือสวยงาม", th), ["กรุงเทพ".len(), "กรุงเทพคือ".len()]);
    }

    #[test]
    fn word_space_run_boundaries_keep_words_and_select_outer_inline_owner() {
        use super::{WordSpaceRun, word_space_run_boundaries};
        use crate::layout::inline_layout::hyphenation::language_key;

        let placements = |pieces: &[(&str, &[usize])], language| {
            let mut text = String::new();
            let mut runs = Vec::new();
            for &(piece, path) in pieces {
                let start = text.len();
                text.push_str(piece);
                runs.push(WordSpaceRun { start, end: text.len(), language, path });
            }
            let mut offsets = Vec::new();
            word_space_run_boundaries(&text, &runs, |offset, path, _| offsets.push((offset, path.to_vec())));
            offsets
        };
        assert_eq!(placements(&[
            ("กรุงเทพ", &[0]), ("คือ", &[1, 0, 0]), ("สวยง", &[1, 1, 0]), ("าม", &[2]),
        ], language_key("th")), vec![("กรุงเทพ".len(), vec![]), ("กรุงเทพคือ".len(), vec![1])]);
        assert_eq!(placements(&[
            ("東京", &[0]), ("へ", &[1, 0, 0]), ("行きましょ", &[1, 1, 0]), ("う。", &[2]),
        ], language_key("ja")), vec![("東京へ".len(), vec![1])]);

        let text = "東京へ行きましょう。";
        let seam = "東京へ".len();
        let mut offsets = Vec::new();
        word_space_run_boundaries(text, &[
            WordSpaceRun { start: 0, end: seam, language: language_key("ja"), path: &[0] },
            WordSpaceRun { start: seam, end: text.len(), language: language_key("en"), path: &[1] },
        ], |offset, _, _| offsets.push(offset));
        assert!(offsets.is_empty(), "a change of content language ends phrase detection");
    }

    #[test]
    fn auto_phrase_emergency_boundaries_keep_overflow_wrap_min_content_class() {
        let text = "ブ。";
        assert!(!phrase_boundaries(text).contains(&3), "closing punctuation stays in its phrase");

        let mut normal = boundary_items(text, true);
        demote_inner_breaks(text, 0, &mut normal, OverflowWrap::Normal);
        assert!(!normal[1].breakable);
        assert_eq!(normal[1].emergency_break, EmergencyBreak::WrapOnly);

        // The closing punctuation boundary is normally prohibited, so it is
        // not a `breakable` opportunity for overflow-wrap to preserve.
        let mut anywhere = boundary_items(text, false);
        demote_inner_breaks(text, 0, &mut anywhere, OverflowWrap::Anywhere);
        assert!(!anywhere[1].breakable);
        assert_eq!(anywhere[1].emergency_break, EmergencyBreak::MinContent);
    }
}
