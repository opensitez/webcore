//! text r13: justified carets inside a text item, `text-justify: none` on
//! inline boxes, rtl hanging white space and scrollable overflow.

use crate::renderer::display_list::PaintCmd;

/// One page in Ahem 10px/1; its first `#t` and the painted text commands
/// (text, x, word spacing).
fn ahem(body: &str) -> (Box<crate::Renderer>, crate::Document, Vec<(String, f32, f32)>) {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf")).expect("WPT Ahem");
    let mut renderer = Box::new(crate::Renderer::from_font_system(fonts));
    let doc = renderer.load_html_with_base(&format!("<!doctype html><meta charset=utf-8><style>\
        body {{ margin: 0 }} div {{ font: 10px/1 Ahem }}</style>{body}"), "https://example.test/", 800.0, 600.0);
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "",
        Some(&mut renderer.font_system as *mut _));
    let texts = list.commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::Text { text, x, word_spacing, .. } => Some((text.clone(), *x, *word_spacing)),
        _ => None,
    }).collect();
    (renderer, doc, texts)
}

fn target(doc: &crate::Document) -> &crate::types::WebCore {
    crate::dom::query_selector(&doc.root, "#t").unwrap()
}

/// The painted left edge of every `X`, in order.
fn x_positions(texts: &[(String, f32, f32)]) -> Vec<f32> {
    let mut out = Vec::new();
    for (text, x, _) in texts {
        // Each justified character paints from its own caret; a command
        // holding several letters is unjustified inside.
        for (index, ch) in text.chars().enumerate() {
            if ch == 'X' { out.push(x + 10.0 * index as f32); }
        }
    }
    out.sort_by(f32::total_cmp);
    out
}

fn near(actual: &[f32], expected: &[f32]) -> bool {
    actual.len() == expected.len() && actual.iter().zip(expected).all(|(a, b)| (a - b).abs() < 0.5)
}

/// css-text-3 §7.4: inter-character justification widens the gap after
/// each character but the last, inside one text item too: a justified `XX`
/// ends at the line's end edge, carets and glyphs alike (WPT
/// `text-justify-distribute-001`, `-inter-character-001`; the line width was
/// right while the second `X` painted mid-box).
#[test]
fn inter_character_justification_places_each_letter_at_its_own_caret() {
    let style = "width:200px;text-align:justify;text-align-last:justify";
    for (justify, text, expected) in [
        ("inter-character", "XX", vec![0.0, 190.0]),
        ("distribute", "XX", vec![0.0, 190.0]),
        ("inter-character", "XXX", vec![0.0, 95.0, 190.0]),
        ("distribute", "XXX", vec![0.0, 95.0, 190.0]),
    ] {
        let (_r, doc, texts) = ahem(&format!("<div id=t style='{style};text-justify:{justify}'>{text}</div>"));
        assert!(near(&x_positions(&texts), &expected), "{justify} {text}: {texts:?}");
        let line = &target(&doc).layout.line_cache[0];
        let carets: Vec<f32> = (0..text.len()).map(|at| line.x + line.text_x_offset + line.char_x[at]).collect();
        assert!(near(&carets, &expected), "{justify} {text} carets {carets:?}");
    }
}

/// CSS Text 4 treats consecutive atomic inlines as one typographic unit.
/// Justification distributes space at the group's text-facing edges.
#[test]
fn inter_character_justification_keeps_atomic_inline_groups_together() {
    let atom = |id| format!("<span id={id} style='display:inline-block;width:10px;height:10px'></span>");
    let atoms = format!("{}<span>{}</span>", atom("first"), atom("second"));
    for (direction, content, letters, boxes) in [
        ("ltr", format!("X{atoms}X"), &[0.0, 40.0][..], [15.0, 25.0]),
        ("ltr", format!("{atoms}X"), &[40.0][..], [0.0, 10.0]),
        ("ltr", format!("X{atoms}"), &[0.0][..], [30.0, 40.0]),
        ("rtl", format!("X{atoms}X"), &[0.0, 40.0][..], [25.0, 15.0]),
    ] {
        let (_r, doc, texts) = ahem(&format!("<div id=t dir={direction} style='width:50px;\
            unicode-bidi:bidi-override;text-align-last:justify;text-justify:inter-character'>{content}</div>"));
        let positions = ["#first", "#second"].map(|selector| {
            let rect = crate::dom::query_selector(&doc.root, selector).unwrap().layout.border_rect;
            assert!((rect.w - 10.0).abs() < 0.5, "atomic inline width: {rect:?}");
            rect.x
        });
        assert!(near(&positions, &boxes), "{direction} {content}: {positions:?}");
        assert!(near(&x_positions(&texts), letters), "{direction} {content}: {texts:?}");
    }
}

#[test]
fn bidi_controls_do_not_consume_character_justification_gaps() {
    let text = "X\u{2066}X\u{2069}X";
    for content in [text.to_owned(), "X<span>\u{2066}X\u{2069}</span>X".to_owned()] {
        let (_r, doc, _) = ahem(&format!("<div id=t style='width:50px;\
            text-align-last:justify;text-justify:inter-character'>{content}</div>"));
        let line = &target(&doc).layout.line_cache[0];
        let carets: Vec<_> = text.char_indices().filter(|&(_, ch)| ch == 'X')
            .map(|(index, _)| line.x + line.text_x_offset + line.char_x[index]).collect();
        assert!(near(&carets, &[0.0, 20.0, 40.0]), "{content:?}: {carets:?}");
    }
}

/// The same in a right-to-left block: the Latin run keeps its letters at
/// their justified carets (`direction: rtl`, `dir=rtl`): paint splits a
/// left-to-right bidi segment at its justification opportunities.
#[test]
fn inter_character_justification_in_an_rtl_block() {
    for justify in ["inter-character", "distribute"] {
        let (_r, _doc, texts) = ahem(&format!("<div id=t dir=rtl style='width:200px;text-align:justify;\
            text-align-last:justify;text-justify:{justify}'>XXX</div>"));
        assert!(near(&x_positions(&texts), &[0.0, 95.0, 190.0]), "{justify}: {texts:?}");
    }
}

/// Mixed scripts under `distribute`: an ideograph between two Latin
/// letters, all in one text item; every gap takes the same share and the
/// last letter ends the line.
#[test]
fn distribute_justification_with_mixed_scripts() {
    let (_r, doc, _texts) = ahem("<div id=t style='width:200px;text-align:justify;text-align-last:justify;\
        text-justify:distribute'>X\u{6587}X</div>");
    let line = &target(&doc).layout.line_cache[0];
    // Bytes: X (0), 文 (1..4), X (4); carets at 0, 1 and 4, and the end at 5.
    let caret = |at: usize| line.x + line.text_x_offset + line.char_x[at];
    assert!((caret(4) + 10.0 - 200.0).abs() < 0.5, "last X ends the line: {:?}", line.char_x);
    assert!((caret(5) - caret(4) - 10.0).abs() < 0.5, "no gap after the last letter: {:?}", line.char_x);
    // Two gaps share the free space, so the one after the first X is wide.
    assert!(caret(1) - caret(0) > 50.0, "the X takes its gap: {:?}", line.char_x);
    assert!(caret(4) - caret(1) > 50.0, "the ideograph takes its gap: {:?}", line.char_x);
}

/// css-text-3 §7.4: `text-justify` applies to inline boxes; the space
/// inside a `text-justify: none` span keeps its width while the ones
/// outside take all the free space (WPT `text-justify-006`).
#[test]
fn text_justify_none_on_an_inline_box() {
    let (_r, doc, texts) = ahem("<div id=t style='width:110px;text-align:justify'>X <span style='text-justify:none'>X X</span> X \
        <a>###########</a></div>");
    let line = &target(&doc).layout.line_cache[0];
    let caret = |at: usize| line.x + line.text_x_offset + line.char_x[at];
    // Flat text `X X X X …`: the letters at bytes 0, 2, 4, 6.
    let carets = [caret(0), caret(2), caret(4), caret(6)];
    assert!(near(&carets, &[0.0, 40.0, 60.0, 100.0]), "carets {carets:?} ({:?})", line.char_x);
    let span = texts.iter().find(|(text, ..)| text == "X X").unwrap_or_else(|| panic!("span run in {texts:?}"));
    assert!(span.2.abs() < 0.01, "the span's space takes no justification: {span:?}");
    assert!((span.1 - 40.0).abs() < 0.5, "{span:?}");
}

/// css-text-3 §4.1.3: an rtl `pre-wrap` line's trailing spaces hang off
/// its left end and are ink overflow: the scroller gets no scroll range
/// (WPT `white-space-pre-wrap-trailing-spaces-023`). Content that overflows
/// still does.
#[test]
fn rtl_hanging_spaces_add_no_scrollable_overflow() {
    let style = "width:20px;height:40px;overflow-y:hidden;overflow-x:auto;white-space:pre-wrap";
    let (_r, doc, _) = ahem(&format!("<div id=t dir=rtl style='{style}'>XX XX</div>"));
    let node = target(&doc);
    let lines: Vec<(f32, f32)> = node.layout.line_cache.iter().map(|line| (line.x, line.width)).collect();
    assert!(node.layout.scroll_width <= 20.01, "scroll width {} lines {lines:?}", node.layout.scroll_width);

    let (_r, doc, _) = ahem(&format!("<div id=t dir=rtl style='{style}'>XXXX XX</div>"));
    let node = target(&doc);
    assert!(node.layout.scroll_width >= 39.99, "an overflowing word still scrolls: {}", node.layout.scroll_width);
}

/// css-text-3 §6.4.4: cursive letters take no inter-character gaps, between
/// themselves or at their edge with other text (WPT
/// `text-justify-inter-character-cursive`).
#[test]
fn inter_character_justification_skips_cursive_letters() {
    use crate::layout::inline_layout::justifies_after;
    assert!(!justifies_after('\u{0645}', Some('\u{0631}'), true), "between Arabic letters");
    assert!(!justifies_after('\u{0645}', Some('f'), true), "Arabic before Latin");
    assert!(!justifies_after('o', Some('\u{0628}'), true), "Latin before Arabic");
    assert!(justifies_after('f', Some('o'), true), "Latin letters still justify");
    let (_r, doc, _) = ahem("<div id=t style='width:300px;text-align:justify;text-align-last:justify;\
        text-justify:inter-character'>\u{0645}\u{0631}\u{062d}\u{0628}\u{0627}</div>");
    let line = &target(&doc).layout.line_cache[0];
    assert_eq!(line.extra_space_per_char, 0.0, "a lone Arabic word has no opportunity");
}

/// The pure caret-coloured columns (r > 240, g and b < 20) of a render.
fn red_columns(pixels: &tiny_skia::Pixmap) -> Vec<u32> {
    let mut columns = Vec::new();
    for x in 0..pixels.width() {
        let pure = (0..pixels.height()).any(|y| {
            let p = pixels.pixel(x, y).unwrap();
            p.red() > 240 && p.green() < 20 && p.blue() < 20
        });
        if pure { columns.push(x); }
    }
    columns
}

/// A bar caret starts on a whole device pixel, as Chrome draws it: at the
/// fractional x after `a` in 40px monospace (a 24.08px advance) the
/// anti-aliased stroke covered no pixel fully, so the caret colour never
/// showed (textarea carets since text r11 took the text-caret path). Checked
/// at DPR 1 and 2, in a textarea and in a contenteditable.
#[test]
fn bar_carets_snap_to_device_pixels() {
    let style = "font:40px/46px monospace;color:black;caret-color:red;caret-shape:bar";
    for scale in [1.0f32, 2.0] {
        for textarea in [true, false] {
            let mut renderer = crate::Renderer::new();
            let mut doc = if textarea {
                renderer.load_html_vp(&format!("<style>body{{margin:0;background:white}}textarea{{display:block;\
                    width:200px;height:60px;padding:0;border:0;{style};background:white;resize:none}}</style>\
                    <textarea id=t>abc</textarea>"), 240.0, 100.0)
            } else {
                renderer.load_html(&format!("<style>body{{margin:0;background:white}}#t{{{style}}}</style>\
                    <div id=t contenteditable>abc</div>"), 240.0)
            };
            let id = doc.get_element_by_id("t").unwrap();
            if textarea {
                doc.focused_box = id;
                assert!(doc.set_selection_range(id, 1, 1, None));
            } else {
                doc.editor.has_focus = true;
                doc.editor.caret_box = Some(id);
                doc.editor.caret_local = 1;
                doc.editor.caret_visible = true;
            }
            let mut pixels = tiny_skia::Pixmap::new((240.0 * scale) as u32, (100.0 * scale) as u32).unwrap();
            renderer.render(&mut doc, &mut pixels, scale);
            let columns = red_columns(&pixels);
            let what = if textarea { "textarea" } else { "contenteditable" };
            assert!(!columns.is_empty(), "{what} DPR {scale}: the bar paints in its colour");
            let (left, right) = (columns[0], *columns.last().unwrap());
            assert!(right - left < (2.0 * scale) as u32, "{what} DPR {scale}: one bar {columns:?}");
            // After `a` (about 24px), at most a pixel off.
            let at = left as f32 / scale;
            assert!((22.5..=25.5).contains(&at), "{what} DPR {scale}: caret at {at}");
        }
    }
}

/// css-ruby-1 §4.4 `ruby-overhang: spaces`: a removed segment break between
/// an ideographic space and the ruby (`　\n<ruby>`) takes no room, so the
/// annotation still overhangs the space (WPT `ruby-overhang-spaces-007`,
/// `-009`: the line is as wide as `あ　　あ　　あ`).
#[test]
fn ruby_overhangs_spaces_past_a_removed_segment_break() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><meta charset=utf-8><body lang=ja><style>body{margin:0}\
        div{font-size:20px;width:max-content}ruby{ruby-overhang:spaces;ruby-align:center}</style>\
        <div id=a>あ　\n<ruby>あ<rt>ああああああああああ</rt></ruby>\n　あ</div>\
        <div id=b>あ\n　<ruby>あ<rt>ああああああああああ</rt></ruby>　\nあ</div>\
        <div id=m>あ　　あ　　あ</div>", 600.0);
    let width = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.content_rect.w;
    assert!((width("b") - width("m")).abs() < 0.5, "control row: {} vs {}", width("b"), width("m"));
    assert!((width("a") - width("m")).abs() < 0.5, "break before the ruby: {} vs {}", width("a"), width("m"));
}

/// A page in Ahem 10px/1 rendered at DPR 1 (white background, black text).
fn ahem_render(body: &str) -> (Box<crate::Renderer>, crate::Document, tiny_skia::Pixmap) {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf")).expect("WPT Ahem");
    let mut renderer = Box::new(crate::Renderer::from_font_system(fonts));
    let mut doc = renderer.load_html_with_base(&format!("<!doctype html><meta charset=utf-8><style>\
        body {{ margin: 0; background: white }} div {{ font: 10px/1 Ahem; color: black }}</style>{body}"),
        "https://example.test/", 300.0, 100.0);
    let mut pixels = tiny_skia::Pixmap::new(300, 100).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    (renderer, doc, pixels)
}

/// The dark columns of pixel row `y`, as `[start, end)` runs.
fn ink_runs(pixels: &tiny_skia::Pixmap, y: u32) -> Vec<(u32, u32)> {
    let mut runs = Vec::new();
    let mut start = None;
    for x in 0..=pixels.width() {
        let dark = x < pixels.width() && pixels.pixel(x, y).unwrap().red() < 128;
        match (dark, start) {
            (true, None) => start = Some(x),
            (false, Some(from)) => { runs.push((from, x)); start = None; }
            _ => {}
        }
    }
    runs
}

/// The ink layout expects on a line: each glyph (not a word separator) of
/// `#t`'s line `index` from its caret, merged into `[start, end)` runs.
fn expected_runs(doc: &crate::Document, index: usize) -> Vec<(u32, u32)> {
    let node = target(doc);
    let flat = crate::layout::inline_layout::collect_flat_text(node);
    let line = &node.layout.line_cache[index];
    let mut runs: Vec<(u32, u32)> = Vec::new();
    let text = &flat[line.text_start..line.text_start + line.text_length];
    for (offset, ch) in text.char_indices() {
        if ch.is_whitespace() { continue }
        let x = (line.x + line.text_x_offset + line.char_x[offset]).round() as u32;
        match runs.last_mut() {
            Some(last) if last.1 == x => last.1 = x + 10,
            _ => runs.push((x, x + 10)),
        }
    }
    runs
}

fn runs_match(actual: &[(u32, u32)], expected: &[(u32, u32)]) -> bool {
    actual.len() == expected.len() && actual.iter().zip(expected)
        .all(|(a, b)| a.0.abs_diff(b.0) <= 1 && a.1.abs_diff(b.1) <= 1)
}

/// css-text-3 §7.1: `word-spacing` applies to every word separator, the
/// no-break space included, in layout and paint alike (WPT
/// `word-spacing-001`, `-002`): French `Ça&nbsp;va&nbsp;? Oui`.
#[test]
fn word_spacing_widens_no_break_spaces() {
    let (_r, doc, pixels) = ahem_render("<div id=t style='word-spacing:5px'>Ça&nbsp;va&nbsp;? Oui</div>");
    // Ç a | sep | v a | sep | ? | space | O u i: separators 15px wide.
    assert!(runs_match(&ink_runs(&pixels, 5), &[(0, 20), (35, 55), (70, 80), (95, 125)]),
        "ink {:?}", ink_runs(&pixels, 5));
    assert!(runs_match(&ink_runs(&pixels, 5), &expected_runs(&doc, 0)), "paint follows the carets");
}

/// css-text-3 §6.4: inter-word justification widens no-break spaces as it
/// widens spaces, and paint keeps every glyph at its caret, so justified
/// French text with `&nbsp;` before `?` and `!` does not break apart.
#[test]
fn justified_text_with_no_break_spaces_stays_together() {
    for spacing in ["0px", "3px"] {
        let (_r, doc, pixels) = ahem_render(&format!("<div id=t style='width:200px;text-align:justify;word-spacing:{spacing}'>\
            Bonjour&nbsp;! Ça va&nbsp;? Oui, merci&nbsp;: très bien, et vous&nbsp;?</div>"));
        let node = target(&doc);
        assert!(node.layout.line_cache.len() > 1, "{spacing}: wraps");
        let line = &node.layout.line_cache[0];
        assert!(line.extra_space_per_word > 0.0, "{spacing}: the first line justifies");
        let ink = ink_runs(&pixels, 5);
        assert!(runs_match(&ink, &expected_runs(&doc, 0)), "{spacing}: ink {ink:?} vs carets {:?}", expected_runs(&doc, 0));
        assert!(ink.last().is_some_and(|run| run.1.abs_diff(200) <= 1), "{spacing}: the line ends at the edge: {ink:?}");
    }
}
