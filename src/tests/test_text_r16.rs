//! text r16: hyphens and overflow-wrap inside cursive words, closing edges
//! after white space.

use crate::renderer::display_list::PaintCmd;

fn paint(html: &str) -> (crate::Renderer, crate::Document) {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_vp(&format!("<!doctype html><meta charset=utf-8>{html}"), 400.0, 300.0);
    let mut pixels = tiny_skia::Pixmap::new(400, 300).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    (renderer, doc)
}

/// css-text-3 §5.4: a right-to-left line broken at a soft hyphen draws its
/// hyphen too, after the joiner that keeps the word's joined form (WPT
/// `hyphens-shaping-001`).
#[test]
fn a_right_to_left_line_broken_at_a_soft_hyphen_draws_a_joined_word_and_a_hyphen() {
    let (renderer, _) = paint("<div dir=rtl style='width:0;hyphens:manual;font-size:40px'>\u{62f}\u{627}\u{645}\u{64a}&shy;\u{62f}\u{649}</div>");
    let texts: Vec<String> = renderer.retained_display_list().unwrap().commands.iter().filter_map(|command| match command {
        PaintCmd::Text { text, .. } => Some(text.clone()),
        _ => None,
    }).collect();
    assert!(texts.iter().any(|text| text.starts_with("\u{62f}\u{627}\u{645}\u{64a}\u{200d}") && text.ends_with(['-', '\u{2010}'])),
        "{texts:?}");
}

/// CSS2 §9.2.1.1 (WPT `block-in-inline-insert-017`): the closing edge of an
/// inline split by blocks stays on the line of its last text, past the
/// white space before it.
#[test]
fn a_closing_edge_after_white_space_stays_on_the_last_line() {
    let (_, doc) = paint("<body style='width:0'><span style='border:2px solid blue'><span style='display:block'></span>\
        a b <span style='display:block'></span>\n      c\n    </span></body>");
    let body = crate::dom::query_selector(&doc.root, "body").unwrap();
    let last = body.layout.line_cache.last().unwrap();
    assert!(last.text_length > 0 && last.width > 8.0, "{:?}",
        body.layout.line_cache.iter().map(|line| (line.text_start, line.text_length, line.width)).collect::<Vec<_>>());
}

/// text r17 Z7: a float adds no soft wrap opportunity (css-text-3 §5.1).
#[test]
fn a_float_inside_a_word_does_not_break_it() {
    let (_, doc) = paint("<div id=t style='width:0'>un<span style='float:left'></span>bro<b style='float:left'>float</b>ken</div>");
    let div = crate::dom::query_selector(&doc.root, "#t").unwrap();
    let starts: Vec<_> = div.layout.line_cache.iter().map(|line| (line.text_start, line.text_length)).collect();
    assert_eq!(starts.first().map(|line| line.1), Some(8), "{starts:?}");
}

/// text r17 Z9: no justification opportunity inside a grapheme cluster.
#[test]
fn justification_skips_a_vowel_sign_joined_to_its_base() {
    assert!(!crate::layout::inline_layout::justifies_after('\u{179f}', Some('\u{17b6}'), true));
    assert!(crate::layout::inline_layout::justifies_after('\u{17b6}', Some('\u{17a0}'), true));
}

/// text r18 H1: `hyphenate-limit-chars` parses, inherits and serializes
/// (css-text-4 §6.5; WPT `parsing/hyphenate-limit-chars-computed`).
#[test]
fn hyphenate_limit_chars_parses_inherits_and_serializes() {
    use crate::css::property_defs::parse_hyphenate_limit_chars as parse;
    assert_eq!(parse("auto"), Some([0, 0, 0]));
    assert_eq!(parse("5"), Some([5, 0, 0]));
    assert_eq!(parse("5 2"), Some([5, 2, 2]));
    assert_eq!(parse("auto 2 auto"), Some([0, 2, 0]));
    assert_eq!(parse("5 2 calc(3.1)"), Some([5, 2, 3]));
    for bad in ["normal", "1 none", "1.2", "1 2 1.2", "1 2 3 4", ""] { assert_eq!(parse(bad), None, "{bad}"); }
    let (_, doc) = paint("<div style='hyphenate-limit-chars:auto 2 2'><p id=a>x</p></div><p id=b style='hyphenate-limit-chars:auto auto 2'>y</p>");
    let a = crate::dom::query_selector(&doc.root, "#a").unwrap();
    let b = crate::dom::query_selector(&doc.root, "#b").unwrap();
    assert_eq!(a.style.rare().hyphenate_limit_chars, [0, 2, 2], "inherited");
    assert_eq!(b.style.rare().hyphenate_limit_chars, [0, 0, 2]);
}
