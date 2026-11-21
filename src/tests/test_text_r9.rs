//! text r9 (2026-11-20): UAX #14 class SA line breaking (css-text-3 §5.1)
//! with `icu_segmenter`'s dictionaries for Thai, Lao, Khmer and Myanmar,
//! the grapheme fallback for other SA scripts, and `keep-all` (§5.2).
//! Expected splits come from the WPT references
//! (`word-break-normal-{th,lo,km,my}-000`, `word-break-keep-all-003`).

use crate::layout::inline_layout::complex_context_breaks;

/// Lays out `body`; returns the frame.
fn layout(body: &str) -> crate::frame::EngineFrame {
    let mut renderer = Box::new(crate::Renderer::new());
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&format!(
        "<!doctype html><html><body style='margin:0'>{body}</body></html>")), 800.0, 600.0);
    frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
    frame.update_frame();
    frame.engine.font_system = None;
    frame
}

fn by_id<'a>(root: &'a crate::types::WebCore, id: &str) -> &'a crate::types::WebCore {
    fn find<'a>(node: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if node.attributes.get("id").is_some_and(|value| value == id) { return Some(node); }
        node.children.iter().find_map(|child| find(child, id))
    }
    find(root, id).unwrap_or_else(|| panic!("#{id}"))
}

fn line_texts(node: &crate::types::WebCore) -> Vec<String> {
    let flat = crate::layout::inline_layout::collect_flat_text(node);
    node.layout.line_cache.iter().map(|line| {
        let end = (line.text_start + line.text_length).min(flat.len());
        flat[line.text_start.min(end)..end].trim().to_string()
    }).collect()
}

/// The pieces `word` splits into at `breaks`.
fn pieces(word: &str, breaks: &[usize]) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0;
    for &at in breaks.iter().chain(std::iter::once(&word.len())) {
        out.push(word[start..at].to_string());
        start = at;
    }
    out
}

/// Dictionary word boundaries: each repeated word stays whole and the
/// repeats split (the WPT references break between them), not between
/// every grapheme cluster as the old fallback did.
#[test]
fn dictionary_scripts_break_at_word_boundaries() {
    for (word, unit) in [
        ("ภาษาไทยภาษาไทย", "ภาษาไทย"),
        ("ພາສາລາວພາສາລາວພາສາລາວ", "ພາສາລາວ"),
        ("ភាសាខ្មែរភាសាខ្មែរភាសាខ្មែរ", "ភាសាខ្មែរ"),
        ("မြန်မာစာမြန်မာစာမြန်မာစာ", "မြန်မာစာ"),
    ] {
        let breaks = complex_context_breaks(word, false);
        let parts = pieces(word, &breaks);
        // Every repeat boundary is an opportunity.
        for repeat in (1..word.len() / unit.len()).map(|n| n * unit.len()) {
            assert!(breaks.contains(&repeat), "{word}: no break at repeat {repeat}: {parts:?}");
        }
        // Far fewer opportunities than grapheme clusters: whole words.
        use unicode_segmentation::UnicodeSegmentation;
        let clusters = word.graphemes(true).count();
        assert!(parts.len() * 2 <= clusters, "{word}: split like graphemes: {parts:?}");
        assert!(parts.iter().all(|part| unit.contains(part.as_str())), "{word}: {parts:?}");
    }
    // ภาษา|ไทย (WPT `word-break-normal-th-000` breaks ภาษาไทยภาษา|ไทย).
    let thai = "ภาษาไทยภาษาไทย";
    assert_eq!(pieces(thai, &complex_context_breaks(thai, false)), ["ภาษา", "ไทย", "ภาษา", "ไทย"]);
}

/// `keep-all` keeps dictionary opportunities (css-text-3 §5.2) but drops the
/// grapheme fallback of scripts without a dictionary.
#[test]
fn keep_all_keeps_dictionary_breaks_and_drops_the_fallback() {
    assert_eq!(complex_context_breaks("และและ", true), [9], "และ|และ");
    let javanese = "ꦱꦧꦼꦤ꧀ꦲꦸꦩꦠ꧀";
    assert!(!complex_context_breaks(javanese, false).is_empty(), "fallback between clusters");
    assert!(complex_context_breaks(javanese, true).is_empty(), "keep-all keeps it whole");
}

/// Only offsets with SA letters on both sides: the Latin/Thai seam inside a
/// word keeps the usual (no-break) rule.
#[test]
fn mixed_latin_and_thai_word_breaks_only_inside_the_thai() {
    let word = "abcภาษาไทย";
    let breaks = complex_context_breaks(word, false);
    assert!(!breaks.contains(&3), "{breaks:?}");
    assert_eq!(pieces(word, &breaks), ["abcภาษา", "ไทย"]);
}

/// Inside the dictionary scripts the segmenter decides punctuation too: no
/// line starts with Khmer `។` or Myanmar `။` (UAX #14 BA), and a break may
/// follow them.
#[test]
fn dictionary_script_punctuation_ends_lines() {
    let khmer = "ភាសា។ខ្មែរ";
    let khan = khmer.find('។').unwrap();
    let breaks = complex_context_breaks(khmer, false);
    assert!(!breaks.contains(&khan), "{:?}", pieces(khmer, &breaks));
    assert!(breaks.contains(&(khan + '។'.len_utf8())), "{:?}", pieces(khmer, &breaks));
    let burmese = "မြန်မာစာ။မြန်မာစာ";
    let section = burmese.find('။').unwrap();
    let breaks = complex_context_breaks(burmese, false);
    assert!(!breaks.contains(&section), "{:?}", pieces(burmese, &breaks));
    assert!(breaks.contains(&(section + '။'.len_utf8())), "{:?}", pieces(burmese, &breaks));
}

/// Laid out in a zero-width box, each opportunity ends a line.
#[test]
fn lines_break_at_thai_words_and_keep_all_keeps_them() {
    let frame = layout("<div id=th lang=th style='width:0'>abc ภาษาไทยภาษาไทย</div>\
        <div id=ka lang=th style='width:0;word-break:keep-all'>และ และและ</div>\
        <div id=nw lang=th style='width:0;white-space:nowrap'>ภาษาไทย</div>\
        <div id=an lang=th style='width:0;line-break:anywhere'>ภาษา</div>");
    assert_eq!(line_texts(by_id(&frame.doc.root, "th")), ["abc", "ภาษา", "ไทย", "ภาษา", "ไทย"]);
    assert_eq!(line_texts(by_id(&frame.doc.root, "ka")), ["และ", "และ", "และ"]);
    assert_eq!(line_texts(by_id(&frame.doc.root, "nw")), ["ภาษาไทย"]);
    // `line-break: anywhere` breaks between every typographic unit.
    assert_eq!(line_texts(by_id(&frame.doc.root, "an")), ["ภ", "า", "ษ", "า"]);
}
