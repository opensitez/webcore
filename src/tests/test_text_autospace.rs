//! css-text-4 §9 `text-autospace` layout and paint. Chrome 155 (20px
//! sans-serif, `width: max-content`): `漢字abc123漢字` is 5px wider under
//! `normal` than under `no-autospace` (two 2.5px boundaries), as is
//! `漢字<b>abc</b>123漢字`; `国。XX国` and `a&#x301;永` gain 2.5px (one
//! boundary; punctuation takes none, a mark joins its base). The space
//! follows the earlier character: a range over `漢字` is 2.5px wider, and a
//! line that breaks at a boundary drops it (`国国国X国` in 78px keeps
//! `国国国X` on the first line, 76.98px wide).

use crate::Renderer;

fn layout(body: &str, width: f32) -> (Renderer, crate::types::Document) {
    let mut renderer = Renderer::new();
    let html = format!("<!doctype html><meta charset=utf-8><style>body{{margin:0;font:20px sans-serif}}\
        div{{width:max-content}}.off{{text-autospace:no-autospace}}</style>{body}");
    let doc = renderer.load_html(&html, width);
    (renderer, doc)
}

fn width(doc: &crate::types::Document, id: &str) -> f32 {
    crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.content_rect.w
}

#[test]
fn autospace_adds_an_eighth_em_at_ideograph_letter_and_numeral_boundaries() {
    let (_renderer, doc) = layout("<div id=a class=off>漢字abc123漢字</div><div id=b>漢字abc123漢字</div>\
        <div id=c>漢字<b>abc</b>123漢字</div><div id=c0 class=off>漢字<b>abc</b>123漢字</div>\
        <div id=e>国。XX国</div><div id=e0 class=off>国。XX国</div>\
        <div id=g>a&#x301;永</div><div id=g0 class=off>a&#x301;永</div>\
        <div id=n style='text-autospace:ideograph-numeric'>漢a1漢</div><div id=n0 class=off>漢a1漢</div>\
        <div id=s>漢 a</div><div id=s0 class=off>漢 a</div>\
        <pre id=p>漢a</pre><pre id=p0 class=off>漢a</pre><div id=k><code>漢a</code></div><div id=k0 class=off><code>漢a</code></div>",
        800.0);
    for (spaced, plain, extra) in [("b", "a", 5.0), ("c", "c0", 5.0), ("e", "e0", 2.5), ("g", "g0", 2.5),
        ("n", "n0", 2.5), ("s", "s0", 0.0), ("p", "p0", 0.0), ("k", "k0", 0.0)] {
        let gained = width(&doc, spaced) - width(&doc, plain);
        assert!((gained - extra).abs() < 0.05, "#{spaced}: {gained} wider, expected {extra}");
    }
    // The space belongs to the character before the boundary: carets after
    // `字` and after `3` move by it, the caret after `漢` does not.
    let line = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap()
        .layout.line_cache[0].char_x.clone();
    let (spaced, plain) = (line("b"), line("a"));
    for (offset, shift) in [(3, 0.0), (6, 2.5), (9, 2.5), (12, 5.0), (15, 5.0), (18, 5.0)] {
        assert!((spaced[offset] - plain[offset] - shift).abs() < 0.05,
            "caret {offset}: {} vs {}", spaced[offset], plain[offset]);
    }
}

#[test]
fn autospace_hangs_at_a_line_break() {
    let (_renderer, doc) = layout("<div id=w class=off>国国国X</div>", 800.0);
    let natural = width(&doc, "w");
    // Room for the inner boundary's space, not for the one after `X`.
    let (_renderer, doc) = layout(&format!("<p id=p style='width:{}px;margin:0'>国国国X国</p>",
        natural + 2.5 + 1.0), 800.0);
    let lines = &crate::dom::query_selector(&doc.root, "#p").unwrap().layout.line_cache;
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].text_length, "国国国X".len());
    assert!((lines[0].width - natural - 2.5).abs() < 0.05, "{} vs {}", lines[0].width, natural + 2.5);
}

/// Each side of a boundary paints from its own caret: `漢字abc` under
/// `normal` paints as `漢字<span style="margin-left:.125em">abc</span>`
/// does without autospace.
#[test]
fn autospace_moves_painted_glyphs() {
    let render = |body: &str| {
        let (mut renderer, mut doc) = layout(body, 200.0);
        let mut pixels = tiny_skia::Pixmap::new(200, 40).unwrap();
        pixels.fill(tiny_skia::Color::WHITE);
        renderer.render(&mut doc, &mut pixels, 1.0);
        pixels
    };
    let spaced = render("<div>漢字abc</div>");
    let reference = render("<div class=off>漢字<span style='margin-left:.125em'>abc</span></div>");
    let unspaced = render("<div class=off>漢字abc</div>");
    assert!(spaced.data() == reference.data(), "autospace paints like a 2.5px margin");
    assert!(spaced.data() != unspaced.data());
}

/// WPT `text-autospace-dynamic-001`: switching the property re-lays out.
#[test]
fn autospace_follows_dynamic_style_changes() {
    let (mut renderer, mut doc) = layout("<div id=d class=off>漢字abc123漢字</div>", 800.0);
    let before = width(&doc, "d");
    let id = doc.get_element_by_id("d").unwrap();
    doc.set_style_property(id, "text-autospace", "normal");
    renderer.invalidate_display_list();
    renderer.layout_engine().layout(&mut doc, 800.0);
    let after = width(&doc, "d");
    assert!((after - before - 5.0).abs() < 0.05, "{before} -> {after}");
}

/// WPT `text-autospace-001` RTL rows: a right-to-left paragraph of LTR
/// text spaces and paints the same boundaries.
#[test]
fn autospace_applies_in_right_to_left_paragraphs() {
    let (_renderer, doc) = layout("<div id=a class=off dir=rtl>国国XX国</div><div id=b dir=rtl>国国XX国</div>", 800.0);
    assert!((width(&doc, "b") - width(&doc, "a") - 5.0).abs() < 0.05);
    let render = |body: &str| {
        let (mut renderer, mut doc) = layout(body, 200.0);
        let mut pixels = tiny_skia::Pixmap::new(200, 40).unwrap();
        pixels.fill(tiny_skia::Color::WHITE);
        renderer.render(&mut doc, &mut pixels, 1.0);
        pixels
    };
    let spaced = render("<div dir=rtl>国国XX国</div>");
    let reference = render("<div dir=rtl class=off>国国<span style='margin:0 .125em'>XX</span>国</div>");
    assert!(spaced.data() == reference.data(), "RTL autospace paints like 2.5px margins");
}

/// Justification still fills the line exactly when autospace items sit
/// between its words.
#[test]
fn justified_lines_with_autospace_end_at_the_edge() {
    let (_renderer, doc) = layout("<p id=p style='width:300px;margin:0;text-align:justify'>\
        漢字abc 漢字abc 漢字abc 漢字abc 漢字abc 漢字abc 漢字abc 漢字abc 漢字abc 漢字abc</p>", 800.0);
    let p = crate::dom::query_selector(&doc.root, "#p").unwrap();
    let line = &p.layout.line_cache[0];
    assert!(p.layout.line_cache.len() > 1);
    let end = line.char_x[line.text_length.min(line.char_x.len() - 1)];
    let trimmed_end = {
        let text = crate::layout::inline_layout::collect_flat_text(p);
        let source = &text[line.text_start..line.text_start + line.text_length];
        line.char_x[source.trim_end().len()]
    };
    assert!((trimmed_end + line.text_x_offset - 300.0).abs() < 0.6, "line ends at {trimmed_end} (end {end})");
}

/// css-text-4 §8 trim-adjacent under `text-spacing-trim: normal` (the
/// initial value). Chrome 155, 20px Hiragino Sans (which has `halt`):
/// `国（（国`, `国）（国`, `国））国`, `国）・国` and `国・（国` are 70px wide, one
/// glyph set half-width; `国（）国`, `国・）国` and `国・・国` keep 80px, and
/// `space-all` keeps every case at 80px. `「漢字」（括弧）、。` is 170px, and
/// 200px under `space-all`.
#[test]
fn spacing_trim_halves_adjacent_fullwidth_punctuation() {
    let cases = ["国（（国", "国）（国", "国））国", "国）・国", "国・（国", "国（）国", "国・）国", "国・・国", "「漢字」（括弧）、。"];
    let mut body = String::new();
    for (index, text) in cases.iter().enumerate() {
        body += &format!("<div id=n{index}>{text}</div><div id=s{index} style='text-spacing-trim:space-all'>{text}</div>");
    }
    let mut renderer = Renderer::new();
    let doc = renderer.load_html(&format!("<!doctype html><meta charset=utf-8><style>body{{margin:0;\
        font:20px 'Hiragino Sans'}}div{{width:max-content}}</style>{body}"), 800.0);
    if (width(&doc, "s0") - 80.0).abs() > 0.5 {
        eprintln!("Hiragino Sans is not installed; skipping");
        return;
    }
    for (index, expected) in [70.0, 70.0, 70.0, 70.0, 70.0, 80.0, 80.0, 80.0, 170.0].into_iter().enumerate() {
        let (trimmed, spaced) = (width(&doc, &format!("n{index}")), width(&doc, &format!("s{index}")));
        assert!((trimmed - expected).abs() < 0.5, "{}: {trimmed}, expected {expected}", cases[index]);
        let full = if index == 8 { 200.0 } else { 80.0 };
        assert!((spaced - full).abs() < 0.5, "{} under space-all: {spaced}", cases[index]);
    }
}

/// Each trimmed character follows its own `text-spacing-trim`, also when
/// its neighbour is in another element. Chrome 155, 20px Hiragino Sans:
/// `国）<s>）</s>国` 70px (the outer `）` trims), `国<s>）</s>）国` 80px, a
/// `space-all` outer with a `normal` inner `）` 80px, `国（<s>（</s>国` 80px
/// and `国<s>（</s>（国` 70px, where `s` is `space-all` (WPT
/// `ruby-overhang-spaces-021`).
#[test]
fn spacing_trim_follows_the_trimmed_characters_style_across_elements() {
    let cases = ["国）<span class=s>）</span>国", "国<span class=s>）</span>）国",
        "<span class=s>国）<span class=n>）</span>国</span>", "国（<span class=s>（</span>国", "国<span class=s>（</span>（国"];
    let mut body = String::new();
    for (index, text) in cases.iter().enumerate() { body += &format!("<div id=c{index}>{text}</div>"); }
    let mut renderer = Renderer::new();
    let doc = renderer.load_html(&format!("<!doctype html><meta charset=utf-8><style>body{{margin:0;\
        font:20px 'Hiragino Sans'}}div{{width:max-content}}.s{{text-spacing-trim:space-all}}\
        .n{{text-spacing-trim:normal}}</style><div id=probe>国（（国</div>{body}"), 800.0);
    if (width(&doc, "probe") - 70.0).abs() > 0.5 {
        eprintln!("Hiragino Sans is not installed; skipping");
        return;
    }
    for (index, expected) in [70.0, 80.0, 80.0, 80.0, 70.0].into_iter().enumerate() {
        let got = width(&doc, &format!("c{index}"));
        assert!((got - expected).abs() < 0.5, "{}: {got}, expected {expected}", cases[index]);
    }
}

/// WPT `text-autospace-vertical-upright-001`: upright text in a vertical
/// line takes no autospace on either side, whether the whole line or only
/// the Latin character is upright.
#[test]
fn upright_vertical_text_takes_no_autospace() {
    let (_renderer, doc) = layout("<style>p{writing-mode:vertical-rl;margin:0;height:max-content}\
        .u{text-orientation:upright}</style>\
        <p id=a class=u>国X国</p><p id=a0 class='u off'>国X国</p>\
        <p id=b>国<span class=u>X</span>国</p><p id=b0 class=off>国<span class=u>X</span>国</p>", 800.0);
    let height = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.line_cache[0].width;
    assert!((height("a") - height("a0")).abs() < 0.05, "{} vs {}", height("a"), height("a0"));
    assert!((height("b") - height("b0")).abs() < 0.05, "{} vs {}", height("b"), height("b0"));
}

/// WPT `text-autospace-mixed-001`: the space at each boundary between an
/// ideograph and a right-to-left run sits between the two characters, so a
/// Hebrew run between ideographs is spaced on both sides (not twice at the
/// line start).
#[test]
fn autospace_around_a_right_to_left_run_sits_on_both_sides() {
    let (_renderer, doc) = layout("<div id=x>国国\u{5d0}\u{5d1}\u{5d2}国国</div>\
        <div id=y class=off>国国\u{5d0}\u{5d1}\u{5d2}国国</div>", 800.0);
    let segments = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap()
        .layout.line_cache[0].visual_segments.iter().map(|segment| (segment.x, segment.width)).collect::<Vec<_>>();
    let (spaced, plain) = (segments("x"), segments("y"));
    assert_eq!(spaced.len(), 3, "{spaced:?}");
    assert_eq!(plain.len(), 3, "{plain:?}");
    // The first run starts at the line start; each later run moves by one
    // more 1/8em (2.5px at 20px).
    for (index, ((x, _), (x0, _))) in spaced.iter().zip(&plain).enumerate() {
        assert!((x - x0 - 2.5 * index as f32).abs() < 0.05, "run {index}: {spaced:?} vs {plain:?}");
    }
}

/// UAX #14: `（` is OP and `）` is CL, so `国国国）（国` may break between
/// them, and a fullwidth bracket after an ideograph in another element may
/// start a line, as inside one text node (WPT `text-spacing-trim-start-001`).
#[test]
fn fullwidth_brackets_break_like_ideographs() {
    let (_renderer, doc) = layout("<p id=a style='width:80px;margin:0'>国国国）（国国）（国</p>\
        <p id=b style='width:80px;margin:0'>（国国国<span>（</span>国国国<span>（</span>国</p>", 800.0);
    let lines = |id: &str| {
        let node = crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap();
        node.layout.line_cache.iter().map(|line| line.text_length / 3).collect::<Vec<_>>()
    };
    assert_eq!(lines("a"), [4, 4, 2]);
    assert_eq!(lines("b"), [4, 4, 2]);
}

#[test]
fn wide_non_han_letters_take_no_autospace() {
    // css-text-4 §8.4.1: Hangul, Bopomofo and fullwidth letters are East
    // Asian Wide or Fullwidth, so they are neither ideographs nor
    // non-ideographic letters (Chrome 155 spaces `A안녕`; WPT
    // `css-overflow/text-overflow-string-009` and `-010` expect no space).
    let (_renderer, doc) = layout("<div id=h>A안녕</div><div id=h0 class=off>A안녕</div>\
        <div id=s><span>Test</span>안녕</div><div id=s0 class=off><span>Test</span>안녕</div>\
        <div id=b>ㄅA</div><div id=b0 class=off>ㄅA</div>\
        <div id=k>Aかな</div><div id=k0 class=off>Aかな</div>", 800.0);
    for (spaced, plain, extra) in [("h", "h0", 0.0), ("s", "s0", 0.0), ("b", "b0", 0.0), ("k", "k0", 2.5)] {
        let gained = width(&doc, spaced) - width(&doc, plain);
        assert!((gained - extra).abs() < 0.05, "#{spaced}: {gained} wider, expected {extra}");
    }
}

#[test]
fn marks_in_their_own_element_join_their_base_for_autospace() {
    // WPT `text-autospace-elements-007`: combining marks split across
    // elements still belong to `a`, so `永` after them is spaced, in layout
    // and in paint.
    let (_renderer, doc) = layout("<div id=a>a<span>&#x301;&#x302;</span>永</div>\
        <div id=a0 class=off>a<span>&#x301;&#x302;</span>永</div>\
        <div id=b>a<span>&#x301;</span>&#x302;永</div><div id=b0 class=off>a<span>&#x301;</span>&#x302;永</div>",
        800.0);
    for (spaced, plain) in [("a", "a0"), ("b", "b0")] {
        let gained = width(&doc, spaced) - width(&doc, plain);
        assert!((gained - 2.5).abs() < 0.05, "#{spaced}: {gained} wider, expected 2.5");
    }
    let render = |body: &str| {
        let (mut renderer, mut doc) = layout(body, 200.0);
        let mut pixels = tiny_skia::Pixmap::new(200, 40).unwrap();
        pixels.fill(tiny_skia::Color::WHITE);
        renderer.render(&mut doc, &mut pixels, 1.0);
        pixels
    };
    let spaced = render("<div>a<span>&#x301;</span>&#x302;永</div>");
    let reference = render("<div class=off>a<span>&#x301;</span>&#x302;<span style='margin-left:.125em'>永</span></div>");
    assert!(spaced.data() == reference.data(), "永 paints after the 2.5px space");
}
