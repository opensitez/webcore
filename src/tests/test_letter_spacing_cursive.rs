//! css-text-3 §7.2: letter-spacing leaves cursive scripts joined (WPT
//! `letter-spacing-cursive-001`/`-002`; Chrome 155 matches: `مرحباً` keeps
//! its width under `letter-spacing: 10px`).

use crate::Renderer;

fn widths(bodies: &[&str]) -> Vec<f32> {
    let mut renderer = Renderer::new();
    let html = format!("<!doctype html><meta charset=utf-8><style>body{{margin:0}}\
        div{{font:24px serif;width:max-content;white-space:nowrap}}</style>{}",
        bodies.iter().enumerate().map(|(i, body)| format!("<div id=d{i}>{body}</div>")).collect::<String>());
    let doc = renderer.load_html(&html, 800.0);
    (0..bodies.len()).map(|i| crate::dom::query_selector(&doc.root, &format!("#d{i}")).unwrap()
        .layout.content_rect.w).collect()
}

#[test]
fn cursive_scripts_take_no_letter_spacing() {
    let w = widths(&["مرحباً", "<span style=letter-spacing:10px>مرحباً</span>", "abc",
        "<span style=letter-spacing:10px>abc</span>", "<span style=letter-spacing:10px>abc</span>",
        "<span style=letter-spacing:10px>abcمرحباً</span>"]);
    assert!((w[0] - w[1]).abs() < 0.01, "Arabic unspaced: {} vs {}", w[0], w[1]);
    // css-text-3 §8.2: no letter-spacing after a line's last character (Chrome 157 keeps it): two gaps.
    assert!((w[3] - w[2] - 20.0).abs() < 0.01, "Latin spaced: {} vs {}", w[3], w[2]);
    assert!((w[5] - (w[2] + w[0] + 30.0)).abs() < 1.0, "only the Latin part is spaced: {}", w[5]);
}

/// css-text-3 §8.2: letter-spacing goes between typographic character
/// units. U+200C is Grapheme_Extend, so `f&zwnj;i` has one gap, as `fi`
/// (ligatures off under spacing) does; WPT css-fonts
/// `font-feature-resolution-001/002`, Chrome 156.
#[test]
fn zero_width_non_joiner_takes_no_letter_spacing() {
    let w = widths(&["<span style=letter-spacing:10px>fi</span>", "<span style=letter-spacing:10px>f&zwnj;i</span>",
        "<span style=letter-spacing:10px>fi</span>"]);
    assert!((w[0] - w[1]).abs() < 0.01, "the ZWNJ adds no gap: {} vs {}", w[0], w[1]);
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><meta charset=utf-8><style>body{margin:0}\
        div{font:24px serif;letter-spacing:10px;white-space:nowrap;height:30px}</style>\
        <div>fi</div><div>f&zwnj;i</div>", 200.0);
    let mut pixels = tiny_skia::Pixmap::new(200, 60).unwrap();
    pixels.fill(tiny_skia::Color::WHITE);
    renderer.render(&mut doc, &mut pixels, 1.0);
    let ink = |y0: u32| (y0..y0 + 30).flat_map(|y| (0..200).map(move |x| (x, y)))
        .filter(|&(x, y)| pixels.pixel(x, y).is_some_and(|p| p.red() < 128))
        .map(|(x, y)| (x, y - y0)).collect::<Vec<_>>();
    assert_eq!(ink(0), ink(30), "`fi` and `f&zwnj;i` paint the same glyph columns");
}

/// css-text-3 §8.2: zero-width format controls (U+200B, U+00AD, U+2060,
/// U+FEFF, ZWJ between letters) take no letter-spacing; Chrome 157 lays
/// `a&#x200B;b&shy;c` out as wide as `abc` (WPT
/// `letter-spacing-control-chars-001`).
#[test]
fn format_controls_take_no_letter_spacing() {
    let w = widths(&["<span style=letter-spacing:10px>abcde</span>",
        "<span style=letter-spacing:10px>a&#x200B;b&shy;c&#x2060;d&#xFEFF;e</span>",
        "<span style=letter-spacing:10px>a&zwj;b&zwj;c&zwj;d&zwj;e</span>"]);
    assert!((w[0] - w[1]).abs() < 0.01, "format controls add no gap: {} vs {}", w[0], w[1]);
    assert!((w[0] - w[2]).abs() < 0.01, "a ZWJ between letters adds no gap: {} vs {}", w[0], w[2]);
}

/// A ZWJ inside an emoji ZWJ sequence keeps its letter-spacing context, so
/// paint does not split the sequence into separately spaced spans, while
/// one between letters or at the start of a run is skipped.
#[test]
fn zwj_is_skipped_between_letters_but_kept_in_emoji_sequences() {
    use crate::layout::inline_layout::letter_spacing_skips_after as skips;
    assert!(skips(Some('a'), '\u{200D}'));
    assert!(skips(None, '\u{200D}'));
    assert!(!skips(Some('\u{1F468}'), '\u{200D}'), "man ZWJ ...");
    assert!(!skips(Some('\u{FE0F}'), '\u{200D}'), "VS16 ZWJ ...");
    assert!(!skips(Some('\u{1F3FD}'), '\u{200D}'), "skin tone ZWJ ...");
    for ch in ['\u{200B}', '\u{00AD}', '\u{2060}', '\u{FEFF}', '\u{200C}'] {
        assert!(skips(Some('a'), ch), "{:04X}", ch as u32);
    }
    assert!(!skips(Some('a'), 'b'));
}
