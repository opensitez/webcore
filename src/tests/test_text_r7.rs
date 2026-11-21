//! text r7 (2026-11-20): `hyphens: auto` (css-text-3 §5.4).

use crate::renderer::display_list::PaintCmd;

/// Lays out and paints `body`; returns the frame and the painted texts.
fn paint(body: &str) -> (crate::frame::EngineFrame, Vec<String>) {
    let mut renderer = Box::new(crate::Renderer::new());
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&format!(
        "<!doctype html><html><body style='margin:0'>{body}</body></html>")), 800.0, 600.0);
    frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
    frame.update_frame();
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &frame.doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "",
        frame.engine.font_system);
    let texts = list.commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::Text { text, .. } => Some(text.clone()),
        _ => None,
    }).collect();
    frame.engine.font_system = None;
    (frame, texts)
}

fn by_id<'a>(root: &'a crate::types::WebCore, id: &str) -> &'a crate::types::WebCore {
    fn find<'a>(node: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if node.attributes.get("id").is_some_and(|value| value == id) { return Some(node); }
        node.children.iter().find_map(|child| find(child, id))
    }
    find(root, id).unwrap_or_else(|| panic!("#{id}"))
}

fn line_texts(node: &crate::types::WebCore) -> Vec<(String, bool)> {
    let flat = crate::layout::inline_layout::collect_flat_text(node);
    node.layout.line_cache.iter().map(|line| {
        let end = (line.text_start + line.text_length).min(flat.len());
        (flat[line.text_start.min(end)..end].trim().to_string(), line.auto_hyphen_end)
    }).collect()
}

/// css-text-3 §5.4: under `hyphens: auto` with a known content language a
/// word breaks at the hyphenation resource's opportunities, and the line
/// shows a hyphen (WPT `hyphens-auto-010`: `regu-`/`lation` in 6ch). The
/// resource is macOS's CoreFoundation hyphenator; without a language, under
/// `manual`, or elsewhere, nothing breaks inside the word.
#[cfg(target_os = "macos")]
#[test]
fn hyphens_auto_breaks_words_at_dictionary_opportunities() {
    let css = "font:32px/1 monospace;width:6ch;hyphens:auto";
    let (frame, texts) = paint(&format!("<div lang=en id=en style='{css}'>regulation implementation now</div>\
        <div id=nolang style='{css}'>regulation</div>\
        <div lang=en id=manual style='{css};hyphens:manual'>regulation</div>\
        <div lang=En-gB id=wrap style='{css};overflow-wrap:break-word'>regulation</div>"));
    let lines = line_texts(by_id(&frame.doc.root, "en"));
    assert!(lines.len() >= 5, "{lines:?}");
    assert_eq!(lines[0], ("regu".to_string(), true), "{lines:?}");
    assert_eq!(lines[1].0, "lation", "{lines:?}");
    assert!(!lines[1].1 && !lines.last().unwrap().1, "{lines:?}");
    assert!(lines.iter().all(|(text, _)| text.chars().count() <= 6), "{lines:?}");
    assert!(texts.iter().any(|text| text == "regu-"), "hyphen painted: {texts:?}");
    for id in ["nolang", "manual"] {
        let lines = line_texts(by_id(&frame.doc.root, id));
        assert_eq!(lines, vec![("regulation".to_string(), false)], "{id}");
    }
    // `overflow-wrap: break-word` splits words into graphemes; the
    // hyphenation opportunities survive and come first (and the same text
    // under another `lang` did not reuse the items above).
    let lines = line_texts(by_id(&frame.doc.root, "wrap"));
    assert_eq!(lines.first(), Some(&("regu".to_string(), true)), "{lines:?}");
}

/// Leading and trailing punctuation does not hide a word from the
/// hyphenator (WPT `hyphens-punctuation-001`, `hyphens-vs-float-clearance-001`).
#[cfg(target_os = "macos")]
#[test]
fn hyphens_auto_hyphenates_letters_inside_punctuation() {
    let (frame, _) = paint("<div lang=en id=p style='font:20px/1 monospace;width:5ch;hyphens:auto'>(example.</div>");
    let lines = line_texts(by_id(&frame.doc.root, "p"));
    assert!(lines.len() >= 2 && lines[0].1, "{lines:?}");
    assert!(lines[0].0.starts_with("(ex"), "{lines:?}");
}

/// css-text-3 §5.2: under `word-break: normal` Korean breaks between
/// precomposed Hangul syllables (UAX #14 H2/H3, as ideographs); `keep-all`
/// keeps them (WPT `word-break-normal-ko-000`, `word-break-keep-all-002`).
#[test]
fn hangul_syllables_break_under_normal_not_keep_all() {
    let (frame, _) = paint("<div lang=ko style='font-size:20px'>\
        <div id=normal style='width:0'>한글이</div>\
        <div id=keep style='width:0;word-break:keep-all'>한글이</div></div>");
    let normal = line_texts(by_id(&frame.doc.root, "normal"));
    assert_eq!(normal.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), ["한", "글", "이"]);
    assert_eq!(line_texts(by_id(&frame.doc.root, "keep")).len(), 1);
}

/// UAX #14 BA: a line may break after U+1361 ETHIOPIC WORDSPACE, never
/// before it, also under `break-all` (WPT `word-break-normal-ethiopic`,
/// `word-break-break-all-ethiopic`).
#[test]
fn ethiopic_wordspace_is_a_break_after() {
    let (frame, _) = paint("<div lang=am style='font-size:20px'>\
        <div id=normal style='width:0'>ተወልዱ፡ኵሉ፡ሰብእ</div>\
        <div id=all style='width:0;word-break:break-all'>በ፡በ፡በ</div></div>");
    let texts = |id: &str| line_texts(by_id(&frame.doc.root, id)).into_iter().map(|(t, _)| t).collect::<Vec<_>>();
    assert_eq!(texts("normal"), ["ተወልዱ፡", "ኵሉ፡", "ሰብእ"]);
    assert_eq!(texts("all"), ["በ፡", "በ፡", "በ"]);
}

/// A preserved newline in `font-size: 0` text is still a forced break
/// (css-text-3 §4.1.3; WPT `white-space-zero-fontsize-001`).
#[test]
fn zero_font_preserved_newline_still_breaks() {
    let (frame, _) = paint("<pre id=pre style='font-size:0;float:left'>\n<span style='font-size:12px'>foo</span>\n<span style='font-size:12px'>bar</span>\n</pre>");
    let lines = line_texts(by_id(&frame.doc.root, "pre"));
    assert_eq!(lines.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), ["foo", "bar"], "{lines:?}");
}

/// A word split across elements or around an out-of-flow box hyphenates as
/// one word (WPT `hyphens-span-002`, `hyphens-out-of-flow-002`).
#[cfg(target_os = "macos")]
#[test]
fn hyphens_auto_hyphenates_words_across_elements() {
    let cases = ["highway", "<span>high</span>way", "high<span></span>way", "high<span>way</span>",
        "<span>highwa</span>y", "<span>hi</span>ghway", "h<span style='position:absolute'>abspos</span>ighway",
        "high<span style='position:absolute'>abspos</span>way"];
    let body: String = cases.iter().enumerate().map(|(index, html)|
        format!("<div lang=en id=c{index} style='font:20px monospace;width:6ch;hyphens:auto'>{html}</div>")).collect();
    let (frame, texts) = paint(&body);
    let expected = line_texts(by_id(&frame.doc.root, "c0"));
    assert!(expected.len() == 2 && expected[0].1, "highway hyphenates: {expected:?}");
    for index in 1..cases.len() {
        assert_eq!(line_texts(by_id(&frame.doc.root, &format!("c{index}"))), expected, "{}", cases[index]);
    }
    assert!(texts.iter().filter(|text| text.ends_with('-')).count() >= cases.len(), "{texts:?}");
}

/// css-text-3 §5.2 `keep-all`: CJK and Latin letters form one unbreakable
/// word, but a line may end after CJK closing punctuation even when a Latin
/// letter follows (WPT `word-break-keep-all-011`).
#[test]
fn keep_all_breaks_after_cjk_comma_before_latin() {
    let (frame, _) = paint("<p id=k style='width:min-content;word-break:keep-all'>中文english中文，english中文</p>");
    let lines = line_texts(by_id(&frame.doc.root, "k"));
    assert_eq!(lines.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), ["中文english中文，", "english中文"]);
}

/// HTML §13.2.6.4.7: only a line feed that is the very next token after a
/// `pre`/`listing`/`textarea` start tag is ignored.
#[test]
fn pre_ignores_only_the_line_feed_right_after_its_start_tag() {
    fn pre_text(html: &str) -> String {
        let doc = crate::parse_html(&format!("<!doctype html><body>{html}</body>"));
        fn find(node: &crate::types::WebCore) -> Option<&crate::types::WebCore> {
            if node.tag == "pre" { return Some(node); }
            node.children.iter().find_map(find)
        }
        fn text(node: &crate::types::WebCore, out: &mut String) {
            if node.is_text_node() { out.push_str(&node.text); }
            node.children.iter().for_each(|child| text(child, out));
        }
        let mut out = String::new();
        text(find(&doc.root).expect("pre"), &mut out);
        out
    }
    assert_eq!(pre_text("<pre>\nab</pre>"), "ab");
    assert_eq!(pre_text("<pre>\n<span>a</span>\nb</pre>"), "a\nb");
    assert_eq!(pre_text("<pre><!--c-->\nb</pre>"), "\nb");
}

/// Under `break-all` a Myanmar word breaks between clusters, each advancing
/// by what it adds to the shaped word: a box 5px narrower than the word
/// pushes only the last cluster down (WPT `word-break-break-all-007`).
#[test]
fn break_all_myanmar_clusters_advance_by_their_shaped_share() {
    let word = "မြန်မာစာမြန်မာစာမြန်";
    let (frame, _) = paint(&format!("<div style='font:36px sans-serif'><span id=w style='float:left'>{word}</span></div>"));
    let width = by_id(&frame.doc.root, "w").layout.content_rect.w;
    let (frame, _) = paint(&format!("<div lang=my id=b style='font:36px sans-serif;word-break:break-all;width:{}px'>{word}</div>",
        width - 5.0));
    let lines = line_texts(by_id(&frame.doc.root, "b"));
    assert_eq!(lines.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), ["မြန်မာစာမြန်မာစာမြ", "န်"], "width {width}");
}
