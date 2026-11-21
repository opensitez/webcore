//! css-text-3 §5.4: a line broken at a soft hyphen (`hyphens: manual`, the
//! initial value) ends with a visible hyphen, which must fit (WPT
//! `hyphens/hyphens-manual-011`: `Deoxy&shy;ribo&shy;nucleic acid` in
//! 10ch gives `Deoxyribo-`).

use crate::Renderer;

fn load(body: &str) -> crate::types::Document {
    let mut renderer = Renderer::new();
    renderer.load_html(&format!("<!doctype html><meta charset=utf-8><style>body{{margin:0;\
        font:32px monospace}}div{{width:10ch}}.m{{width:max-content}}</style>{body}"), 800.0)
}

fn node<'a>(doc: &'a crate::types::Document, id: &str) -> &'a crate::types::WebCore {
    crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap()
}

#[test]
fn a_line_broken_at_a_soft_hyphen_reserves_its_hyphen() {
    let doc = load("<div id=r class=m>Deoxyribo-</div><div id=a>Deoxy&shy;ribo&shy;nucleic acid</div>\
        <div id=n style='hyphens:none'>Deoxy&shy;ribo&shy;nucleic acid</div>\
        <div id=t style='width:9.5ch'>Deoxy&shy;ribo&shy;nucleic</div>");
    let lines = &node(&doc, "a").layout.line_cache;
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0].text_length, "Deoxy\u{AD}ribo\u{AD}".len());
    let hyphenated = node(&doc, "r").layout.content_rect.w;
    assert!((lines[0].width - hyphenated).abs() < 0.5, "{} vs {hyphenated}", lines[0].width);
    // Inside a line the soft hyphen takes no room.
    assert!((lines[1].width - 7.0 / 10.0 * hyphenated).abs() < 0.5, "{}", lines[1].width);
    // `hyphens: none` offers no break at a soft hyphen.
    assert_eq!(node(&doc, "n").layout.line_cache[0].text_length, "Deoxy\u{AD}ribo\u{AD}nucleic".len());
    // `Deoxyribo-` does not fit in 9.5ch, so the line breaks after `Deoxy-`.
    assert_eq!(node(&doc, "t").layout.line_cache[0].text_length, "Deoxy\u{AD}".len());
}

/// css-text-4 §6.1 `hyphenate-character` replaces the hyphen, and its width
/// is the room reserved (WPT `hyphens/hyphenate-character-001`/`-004`).
#[test]
fn hyphenate_character_sets_the_reserved_hyphen() {
    use crate::css::property_defs::parse_hyphenate_character;
    assert_eq!(parse_hyphenate_character("AUTO"), Some(None));
    assert_eq!(parse_hyphenate_character("\"\""), Some(Some(String::new())));
    assert_eq!(parse_hyphenate_character("'\\2022'"), Some(Some("\u{2022}".into())));
    assert_eq!(parse_hyphenate_character("-"), None);
    let doc = load("<div id=e style='width:9.5ch;hyphenate-character:\"\"'>Deoxy&shy;ribo&shy;nucleic</div>\
        <div id=s style='hyphenate-character:\"/-/\"'>Deoxy&shy;ribo&shy;nucleic</div>");
    // `Deoxyribo` with an empty hyphen fits 9.5ch.
    assert_eq!(node(&doc, "e").layout.line_cache[0].text_length, "Deoxy\u{AD}ribo\u{AD}".len());
    // `Deoxyribo/-/` is 12ch, too wide for 10ch.
    let s = node(&doc, "s");
    assert_eq!(s.style.text.hyphenate_character.as_deref(), Some("/-/"));
    assert_eq!(s.layout.line_cache[0].text_length, "Deoxy\u{AD}".len());
}

/// When even the first soft hyphen's line overflows, the line still ends
/// there rather than running on to the end of the word (WPT
/// `hyphens/hyphenate-character-004`: `tial/-/` in 6.5ch).
#[test]
fn an_overflowing_first_hyphenation_opportunity_still_breaks() {
    let doc = load("<div id=a style='width:6.5ch;hyphenate-character:\"/-/\"'>tial&shy;iza&shy;tion</div>");
    let lines = &node(&doc, "a").layout.line_cache;
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(lines[0].text_length, "tial\u{AD}".len());
}

/// A soft hyphen that ends its text still offers its break when the word
/// goes on in another element (WPT `hyphens/hyphens-span-001`).
#[test]
fn a_soft_hyphen_ending_its_element_breaks_before_the_next_element() {
    for (id, body) in [("a", "high&shy;<span>way</span>"), ("b", "<span>high&shy;</span>way"),
        ("c", "high<span>&shy;</span>way"), ("d", "<span>high</span>&shy;<span>way</span>")] {
        let doc = load(&format!("<div id={id} style='width:6ch'>{body}</div>"));
        let lines = &node(&doc, id).layout.line_cache;
        assert_eq!(lines.len(), 2, "{body}: {lines:?}");
    }
}
