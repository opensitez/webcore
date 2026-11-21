//! text r8 (2026-11-20): CSS 2.1 §10.8.1 aligned subtrees of non-atomic
//! inline boxes with `vertical-align: top`/`bottom`; css-text sweep
//! (hanging other spaces before `<wbr>`, per-unit letter-spacing, cursive
//! joining across boxes, hanging punctuation carets); ruby in columns.

use crate::renderer::display_list::PaintCmd;
use crate::types::Rect;

/// Loads `body` and returns the document, its painted texts (text, y,
/// line height) and a lookup of one element's client rects.
fn load(body: &str) -> (crate::Document, Vec<(String, f32, f32)>) {
    let mut renderer = Box::new(crate::Renderer::new());
    let doc = renderer.load_html_vp(&format!(
        "<!doctype html><html><body style='margin:0'>{body}</body></html>"), 800.0, 600.0);
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "",
        Some(&mut renderer.font_system as *mut _));
    let texts = list.commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::Text { text, y, line_height, .. } => Some((text.clone(), *y, *line_height)),
        _ => None,
    }).collect();
    (doc, texts)
}

fn rects(doc: &crate::Document, id: &str) -> Vec<Rect> {
    doc.get_client_rects(doc.get_element_by_id(id).unwrap_or_else(|| panic!("#{id}")))
}

fn text_y(texts: &[(String, f32, f32)], text: &str) -> (f32, f32) {
    texts.iter().find(|(painted, ..)| painted.trim() == text).map(|&(_, y, lh)| (y, lh))
        .unwrap_or_else(|| panic!("{text:?} not painted: {texts:?}"))
}

fn near(a: f32, b: f32) -> bool { (a - b).abs() < 0.6 }

/// The WPT CSS2 `floats-124` reference: a `top` inline box whose line height
/// is smaller than its content area has its line-height box on the line
/// box's top, so its content area starts half the (negative) leading above
/// it. Its client rect and its painted text agree.
#[test]
fn top_inline_box_puts_its_line_height_box_on_the_line_top() {
    let (doc, texts) = load("<div id=d style='font:20px/50px monospace'>\
        <span id=t style='vertical-align:top;line-height:10px'>X</span></div>");
    let rect = rects(&doc, "t")[0];
    let div = doc.get_bounding_client_rect(doc.get_element_by_id("d").unwrap()).unwrap();
    assert!(near(div.h, 50.0), "the strut sets the line height: {div:?}");
    // Content area centred on the 10px line-height box at the line top.
    assert!(near(rect.y - div.y, (10.0 - rect.h) / 2.0), "span {rect:?} in {div:?}");
    let (y, line_height) = text_y(&texts, "X");
    assert!(near(line_height, 10.0));
    assert!(near(y + (line_height - rect.h) / 2.0, rect.y), "painted at {y}, rect {rect:?}");
}

#[test]
fn first_line_edge_alignment_matches_a_real_inline_with_an_opposite_edge_child() {
    for (outer, inner) in [("top", "bottom"), ("bottom", "top")] {
        let style = format!("<style>#owner{{font:20px/20px monospace}}
            #inner{{font-size:40px;line-height:40px;vertical-align:{inner}}}
            #edge,.pseudo::first-line{{background:red;vertical-align:{outer}}}</style>");
        let first = "X<span id=inner>Q</span>Y";
        let ordinary = format!("{style}<div id=owner><span id=edge>{first}</span><br>Z</div>");
        let pseudo = format!("{style}<div id=owner class=pseudo>{first}<br>Z</div>");
        let neutral = pseudo.replace(&format!("background:red;vertical-align:{outer}"),
            "background:red;vertical-align:baseline");
        let (control, control_paint) = load(&ordinary);
        let (actual, actual_paint) = load(&pseudo);
        let (_, neutral_paint) = load(&neutral);
        assert!(!near(text_y(&control_paint, "X").0, text_y(&neutral_paint, "X").0), "{outer}");
        for text in ["X", "Q", "Y", "Z"] {
            let expected = text_y(&control_paint, text);
            let painted = text_y(&actual_paint, text);
            assert!(near(painted.0, expected.0) && near(painted.1, expected.1),
                "{outer} {text}: {painted:?} versus {expected:?}");
        }
        let control_bg = rects(&control, "edge")[0];
        let actual_box = actual.get_box_by_id(actual.get_element_by_id("owner").unwrap()).unwrap();
        let (_, ascent, descent) = actual_box.layout.first_line_background().unwrap();
        let first_line = &actual_box.layout.line_cache[0];
        assert!(near(first_line.y + first_line.ascent - ascent, control_bg.y), "{outer}");
        assert!(near(ascent + descent, control_bg.h), "{outer}");
    }
}

/// A baseline-aligned atomic inside a `top` inline box moves with it (it is
/// part of the box's aligned subtree).
#[test]
fn baseline_child_moves_with_its_top_aligned_owner() {
    let html = |align: &str| format!("<div style='font:20px/50px monospace'>\
        <span id=t style='vertical-align:{align};line-height:10px'>X<span id=ib \
        style='display:inline-block;width:5px;height:5px'></span></span></div>");
    let (top, _) = load(&html("top"));
    let (baseline, _) = load(&html("baseline"));
    let (t, ib) = (rects(&top, "t")[0], rects(&top, "ib")[0]);
    let (bt, bib) = (rects(&baseline, "t")[0], rects(&baseline, "ib")[0]);
    assert!(t.y + 1.0 < bt.y, "top raises the box: {t:?} vs {bt:?}");
    assert!(near(ib.y - t.y, bib.y - bt.y), "child keeps its place in the owner: {ib:?}/{t:?} vs {bib:?}/{bt:?}");
}

/// A `bottom` inline box taller than the root's content grows the line box;
/// its bottom sits on the line's bottom, so the root's baseline moves down
/// (the root's content keeps its own descent below it).
#[test]
fn bottom_inline_box_grows_the_line_from_the_bottom() {
    let (doc, _) = load("<div id=d style='font:20px/20px monospace'><span id=x>x</span>\
        <span id=b style='vertical-align:bottom;line-height:60px'>X</span></div>");
    let div = doc.get_bounding_client_rect(doc.get_element_by_id("d").unwrap()).unwrap();
    assert!(near(div.h, 60.0), "{div:?}");
    let (x, b) = (rects(&doc, "x")[0], rects(&doc, "b")[0]);
    // Line-height boxes: x's 20px one and b's 60px one both end at the
    // line's bottom, so x's content area is 20px lower than b's.
    assert!(near(x.y - b.y, 20.0), "x {x:?} b {b:?}");
}

/// A text run under a `top` inline box that wraps takes each line's own
/// shift: the second line is taller (a 40px inline-block), but the box's
/// line-height box still starts at each line's top.
#[test]
fn wrapped_top_inline_box_shifts_per_line() {
    let (doc, texts) = load("<div id=d style='font:20px/20px monospace;width:5ch'>\
        <span id=t style='vertical-align:top;line-height:10px'>aaaa bbbb</span><span \
        style='display:inline-block;width:1px;height:40px'></span></div>");
    let t = rects(&doc, "t");
    assert_eq!(t.len(), 2, "{t:?}");
    let div = doc.get_bounding_client_rect(doc.get_element_by_id("d").unwrap()).unwrap();
    let (a, _) = text_y(&texts, "aaaa");
    let (b, _) = text_y(&texts, "bbbb");
    // Each line's top: the first line is the 20px strut.
    assert!(near(a, div.y), "aaaa at {a}, block {div:?}");
    assert!(near(b, div.y + 20.0), "bbbb at {b}, block {div:?}");
    for (rect, y) in t.iter().zip([a, b]) {
        assert!(near(rect.y, y + (10.0 - rect.h) / 2.0), "rect {rect:?} painted {y}");
    }
}

/// css-text-3 §4.1.3 phase II: under `pre-wrap` a sequence of other space
/// separators at the end of a line hangs, whatever its breaking class: a
/// no-break figure or narrow space (UAX #14 GL) with a `<wbr>` after it
/// hangs like a breaking one (WPT `trailing-other-space-separators-002`).
/// Each block is two `x x` lines, 3ch wide, whether or not Ahem has the
/// separator's glyph.
#[test]
fn trailing_other_space_separators_hang_before_a_wbr_under_pre_wrap() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = crate::Renderer::from_font_system(fonts);
    let cases = ["&#x2006;", "&#x2007;<wbr>", "&#x2008;", "&#x2009;", "&#x202F;<wbr>", "&#x205F;", "&#x2000;"];
    let body: String = cases.iter().enumerate()
        .map(|(index, sep)| format!("<div id=d{index}>x x{sep}x x</div>")).collect();
    let doc = renderer.load_html_with_base(&format!("<!doctype html><meta charset=utf-8><style>\
        body {{ margin: 0 }} div {{ white-space: pre-wrap; font: 10px/1 Ahem; width: 3ch }}</style>{body}"),
        "https://example.test/", 800.0, 600.0);
    for (index, sep) in cases.iter().enumerate() {
        let node = crate::dom::query_selector(&doc.root, &format!("#d{index}")).unwrap();
        let flat = crate::layout::inline_layout::collect_flat_text(node);
        let lines: Vec<(String, f32, f32)> = node.layout.line_cache.iter().map(|line| {
            let end = (line.text_start + line.text_length).min(flat.len());
            (flat[line.text_start.min(end)..end].to_string(), line.y, line.height)
        }).collect();
        assert_eq!(lines.len(), 2, "{sep}: {lines:?}");
        assert!((node.layout.content_rect.h - 20.0).abs() < 0.01, "{sep}: height {} {lines:?}",
            node.layout.content_rect.h);
    }
}

/// css-text-3 §8.2: letter-spacing goes after typographic character units;
/// a zero width joiner is a format control (Grapheme_Extend) inside the
/// letter's unit, so it adds no spacing and no advance (WPT
/// `letter-spacing-control-chars-001`: `ze&zwj;ro` is as wide as `zero`).
#[test]
fn zero_width_joiner_takes_no_letter_spacing_or_advance() {
    let (doc, texts) = load("<div style='font:12px/2 monospace;letter-spacing:4px'>\
        <span id=j>&#x200d;ze&#x200d;ro&#x200d;-&#x200d;width&#x200d;</span><br>\
        <span id=p>zero-width</span></div>");
    let (j, p) = (rects(&doc, "j")[0], rects(&doc, "p")[0]);
    assert!(near(j.w, p.w), "layout: joined {j:?} plain {p:?}; painted {texts:?}");
}

/// css-text-3 §7.3: Arabic joining continues across a `::first-letter` and
/// an inline element boundary, so the split word is as wide as the whole
/// one: each piece measures its joined form, as paint draws it (WPT
/// `text-transform-shaping-001`..`-003`).
#[test]
fn cursive_joining_across_first_letter_and_span_keeps_the_word_width() {
    let (doc, _) = load("<style>.p{display:inline-block;font-size:40px} #l::first-letter{text-transform:capitalize}</style>\
        <div dir=rtl><div class=p id=w>عائلة</div></div>\
        <div dir=rtl><div class=p id=l>عائلة</div></div>\
        <div dir=rtl><div class=p id=s>عا<span>ئلة</span></div></div>");
    let width = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap().w;
    let whole = width("w");
    assert!(whole > 20.0, "{whole}");
    for id in ["l", "s"] {
        assert!(near(width(id), whole), "#{id}: {} vs whole {whole}", width(id));
    }
}

/// css-text-3 §8.2 `hanging-punctuation: allow-end` only acts at a line
/// end: punctuation inside a line keeps its advance, and adjacent
/// fullwidth punctuation is trimmed as without it (css-text-4 §8). The
/// wrapped line `c、、` paints exactly as with `hanging-punctuation: none`
/// (WPT `hanging-punctuation-allow-end-basic`, third case).
#[test]
fn allow_end_keeps_adjacent_punctuation_inside_a_line() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let painted = |hang: &str| {
        let mut fonts = webcanvas::fonts::new_font_system();
        let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
        let mut renderer = Box::new(crate::Renderer::from_font_system(fonts));
        let doc = renderer.load_html_with_base(&format!("<!doctype html><meta charset=utf-8><style>\
            body {{ margin: 0 }} div {{ font: 16px Ahem; width: 65px; hanging-punctuation: {hang} }}</style>\
            <div>ab c&#x3001;&#x3001;</div>"), "https://example.test/", 800.0, 600.0);
        let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
            &doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "",
            Some(&mut renderer.font_system as *mut _));
        let mut glyphs: Vec<(char, f32, f32)> = Vec::new();
        for cmd in &list.commands {
            if let PaintCmd::Text { text, x, y, .. } = cmd {
                for ch in text.chars().filter(|ch| !ch.is_whitespace()) { glyphs.push((ch, *x, *y)); }
            }
        }
        glyphs
    };
    let (hang, none) = (painted("allow-end"), painted("none"));
    assert_eq!(hang.iter().filter(|g| g.0 == '\u{3001}').count(), 2, "{hang:?}");
    assert_eq!(hang.len(), none.len(), "allow-end {hang:?} none {none:?}");
    for (a, b) in hang.iter().zip(&none) {
        assert!(a.0 == b.0 && near(a.1, b.1) && near(a.2, b.2), "allow-end {hang:?} none {none:?}");
    }
}

/// css-text-3 §8.2 `hanging-punctuation: last` hangs the block's last
/// closing mark outside the line; the adjacent trim between `。` and `」`
/// (css-text-4 §8) stays, so with a start-aligned line both glyphs paint
/// where they do without the hang (WPT `hanging-punctuation-last-001`).
#[test]
fn last_hang_keeps_the_adjacent_trim_before_it() {
    let x_of = |hang: &str| {
        let mut renderer = Box::new(crate::Renderer::new());
        let doc = renderer.load_html_vp(&format!("<!doctype html><meta charset=utf-8><body style='margin:0'>\
            <div lang=ja style='font-size:20px;width:300px;hanging-punctuation:{hang}'>です。」</div>"), 800.0, 600.0);
        let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
            &doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "",
            Some(&mut renderer.font_system as *mut _));
        list.commands.iter().filter_map(|cmd| match cmd {
            PaintCmd::Text { text, x, .. } => Some((text.clone(), *x)),
            _ => None,
        }).collect::<Vec<_>>()
    };
    let (hang, none) = (x_of("last"), x_of("none"));
    assert_eq!(hang.len(), none.len(), "last {hang:?} none {none:?}");
    for (a, b) in hang.iter().zip(&none) {
        assert!(a.0 == b.0 && near(a.1, b.1), "last {hang:?} none {none:?}");
    }
}

/// Each div's layout width and the left edge of the ink of its trailing
/// `x` (`<b>` paints it black), rendered at 24px serif.
fn spaced_marks(bodies: &[&str]) -> Vec<(f32, Option<u32>)> {
    let mut renderer = crate::Renderer::new();
    let html = format!("<!doctype html><meta charset=utf-8><style>body{{margin:0}}\
        div{{font:24px serif;width:max-content;white-space:nowrap;height:40px;color:white}} b{{color:black;font-weight:normal}}</style>{}",
        bodies.iter().enumerate().map(|(i, body)| format!("<div id=d{i}>{body}<b>x</b></div>")).collect::<String>());
    let mut doc = renderer.load_html(&html, 400.0);
    let mut pixels = tiny_skia::Pixmap::new(400, 40 * bodies.len() as u32).unwrap();
    pixels.fill(tiny_skia::Color::WHITE);
    renderer.render(&mut doc, &mut pixels, 1.0);
    (0..bodies.len()).map(|i| {
        let width = crate::dom::query_selector(&doc.root, &format!("#d{i}")).unwrap().layout.content_rect.w;
        let y0 = 40 * i as u32;
        let ink = (0..400u32).find(|&x| (y0..y0 + 40).any(|y| pixels.pixel(x, y).is_some_and(|p| p.red() < 100)));
        (width, ink)
    }).collect()
}

/// css-text-3 §8.2: letter-spacing goes after typographic character units
/// (grapheme clusters), in layout and in paint alike: a ZWJ, a combining
/// acute or a Devanagari conjunct adds no gap inside its unit, so the `x`
/// after `s` units starts `s × units` further right than unspaced, exactly
/// where layout puts it. Plain ASCII (the fast path) takes it per
/// character. Cursive Arabic takes none (§7.2).
#[test]
fn letter_spacing_goes_per_grapheme_cluster_in_layout_and_paint() {
    for word in ["zero", "a b-c", "ze&#x200d;ro", "&#x200c;af&#x200c;fec&#x200c;ted", "e&#x301;a", "&#x915;&#x94d;&#x937;&#x93f;a", "&#x938;&#x94d;&#x924;&#x94d;&#x930;a", "مرحبا"] {
        let marks = spaced_marks(&[word, &format!("<span style=letter-spacing:10px>{word}</span>")]);
        let decoded = crate::dom::query_selector(&{
            let mut renderer = crate::Renderer::new();
            renderer.load_html(&format!("<!doctype html><p id=w>{word}</p>"), 400.0)
        }.root, "#w").map(|node| crate::layout::inline_layout::collect_flat_text(node)).unwrap();
        let units = crate::layout::text::letter_spacing_units(&decoded).filter(|unit| unit.2).count() as f32;
        let ((plain_w, plain_ink), (spaced_w, spaced_ink)) = (marks[0], marks[1]);
        assert!((spaced_w - plain_w - 10.0 * units).abs() < 0.05, "{word}: layout {plain_w} → {spaced_w}, {units} units");
        let (plain_ink, spaced_ink) = (plain_ink.unwrap() as f32, spaced_ink.unwrap() as f32);
        assert!((spaced_ink - plain_ink - 10.0 * units).abs() <= 1.0,
            "{word}: paint moves the x by {} for {units} units", spaced_ink - plain_ink);
    }
}

/// Ruby is inline-level content, so a paragraph holding ruby splits its
/// lines between balanced columns like any other paragraph, each line
/// keeping its annotation's height (WPT css-multicol
/// `multicol-fill-balance-031`).
#[test]
fn paragraph_with_ruby_splits_its_lines_between_columns() {
    let lines = "<ruby>a<rt>x</rt></ruby> b<br>".repeat(4);
    let (doc, _) = load(&format!("<div id=one style='width:100px;font:20px/20px monospace'><p id=p1 style='margin:0;orphans:1;widows:1'>{lines}</p></div>\
        <div id=two style='columns:2;column-gap:0;width:200px;font:20px/20px monospace'><p style='margin:0;orphans:1;widows:1'>{lines}</p></div>"));
    let height = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap().h;
    let (one, two) = (height("one"), height("two"));
    assert!(one > 60.0, "four ruby lines: {one}");
    assert!((two - one / 2.0).abs() < 1.0, "balanced in two columns: {two} vs {one}");
}

/// css-text-3 §7.3: shaping may break at an isolate or at inline-axis
/// padding between the letters (right-to-left text enters a span by its
/// right edge), and paint breaks it there, so layout measures the letters
/// unjoined as well (WPT `shaping-012`/`-013`, `boundary-shaping-009`).
#[test]
fn cursive_joining_stops_at_isolates_and_padding() {
    let (doc, _) = load("<style>.p{display:inline-block;font-size:40px}</style>\
        <div dir=rtl><div class=p id=z>ع&zwnj;ع&zwnj;ع</div></div>\
        <div dir=rtl><div class=p id=b>ع<bdi>ع</bdi>ع</div></div>\
        <div dir=rtl><div class=p id=a>ع<span dir=auto>ع</span>ع</div></div>\
        <div dir=rtl><div class=p id=j>ععع</div></div>\
        <div dir=rtl><div class=p id=pz>ع&zwnj;<span style=padding-right:10px>&zwnj;ع</span></div></div>\
        <div dir=rtl><div class=p id=pp>ع<span style=padding-right:10px>ع</span></div></div>");
    let width = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap().w;
    assert!((width("z") - width("j")).abs() > 1.0, "joined and unjoined differ: {} {}", width("z"), width("j"));
    for id in ["b", "a"] { assert!(near(width(id), width("z")), "#{id}: {} vs unjoined {}", width(id), width("z")); }
    assert!(near(width("pp"), width("pz")), "padding: {} vs {}", width("pp"), width("pz"));
}

/// css-text-3 §4.1.1 with css-ruby-1 §2.2.1: a collapsible run that starts
/// in a ruby's trailing white space collapses to that (removed) space, so
/// the spaces after the ruby leave no break opportunity there: Chrome 157
/// keeps the ruby and the next word on one line. With no white space
/// inside the ruby the space after it is a break opportunity (WPT
/// css-multicol `multicol-fill-balance-031`).
#[test]
fn ruby_trailing_white_space_takes_the_break_after_it_into_the_ruby() {
    let (doc, _) = load("<div id=a style='width:20px;font:16px/20px monospace'>\n  <ruby>\n    <rt>x</rt>\n  </ruby>\n  FAIL\n</div>\
        <div id=b style='width:20px;font:16px/20px monospace'><ruby><rt>x</rt></ruby> FAIL</div>");
    let lines = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.line_cache.len();
    assert_eq!(lines("a"), 1, "whitespace inside the ruby: one line");
    assert_eq!(lines("b"), 2, "a space after the ruby breaks");
}

/// An ltr span's padding-left lies beyond the right-to-left text it holds,
/// not between it and the text before (css-text-3 §7.3 joins there, as
/// paint does): the word measures joined, as with a wrapper span around
/// both (WPT `boundary-shaping-009`, its `.c` rows).
#[test]
fn cursive_joining_crosses_padding_on_the_far_side() {
    let (doc, _) = load("<style>.p{display:inline-block;font-size:36px} .c{padding-left:10px}</style>        <div dir=ltr><div class=p id=t>\nالسلام<span class=c>عليكم</span>\n</div></div>        <div dir=ltr><div class=p id=r>\n<span>السلام<span class=c>عليكم</span></span>\n</div></div>        <div dir=ltr><div class=p id=u>\nالسلام&zwnj;<span class=c>&zwnj;عليكم</span>\n</div></div>");
    let width = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap().w;
    assert!(near(width("t"), width("r")), "{} vs wrapped {}", width("t"), width("r"));
    assert!((width("t") - width("u")).abs() > 0.5, "joined {} vs unjoined {}", width("t"), width("u"));
}
