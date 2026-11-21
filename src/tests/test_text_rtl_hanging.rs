//! css-text-3 §4.1.3: preserved white space at the end of a `pre-wrap`
//! line hangs outside the line's measure. In a right-to-left line it is
//! placed first in visual order, so it hangs beyond the line's start edge
//! (the left) and the line's content keeps its aligned position (WPT
//! css-text `white-space/pre-wrap-align-*-002/003`, `eol-spaces-bidi-003/004`).

fn rect(doc: &crate::types::Document, id: &str) -> crate::types::Rect {
    doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect
}

fn near(actual: f32, expected: f32, slack: f32) -> bool {
    (actual - expected).abs() <= slack
}

/// The visual x range of a line's bidi segments (the hanging space
/// included), relative to the block's content edge.
fn glyph_span(doc: &crate::types::Document, id: &str, line: usize) -> (f32, f32) {
    let node = doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap();
    let line = &node.layout.line_cache[line];
    let origin = line.x + line.text_x_offset - node.layout.content_rect.x;
    let (lo, hi) = line.visual_segments.iter().filter(|segment| segment.width > 0.0)
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), segment| (lo.min(segment.x), hi.max(segment.x + segment.width)));
    (origin + lo, origin + hi)
}

#[test]
fn rtl_pre_wrap_lines_hang_their_trailing_space_before_the_start_edge() {
    let mut renderer = crate::Renderer::new();
    let page = |align: &str| format!("<!doctype html><style>*{{margin:0}}body{{font:20px/1 monospace}}\
        div{{width:160px;white-space:pre-wrap;direction:rtl;text-align:{align}}}</style>\
        <div id=d>one two three four five</div>");
    let doc = renderer.load_html(&page("center"), 400.0);
    let node = doc.get_box_by_id(doc.get_element_by_id("d").unwrap()).unwrap();
    assert!(node.layout.line_cache.len() >= 2, "{}", node.layout.line_cache.len());
    let ch = node.layout.line_cache[0].width / 13.0; // "one two three" + the hanging space
    assert!(ch > 8.0 && ch < 16.0, "{ch}");
    // Line 1 "one two three " is 13ch of content and a hanging space: centred
    // on its 13ch, the space hanging to its left beyond the line's start.
    let (lo, hi) = glyph_span(&doc, "d", 0);
    let content_left = (160.0 - 13.0 * ch) / 2.0;
    assert!(near(lo, content_left - ch, 1.0) && near(hi, content_left + 13.0 * ch, 1.0),
        "centre: glyphs {lo}..{hi}, content left {content_left}, ch {ch}");

    // `left` (the end side in rtl): the content is flush left, the space
    // hangs past the block's left edge.
    let doc = renderer.load_html(&page("left"), 400.0);
    let (lo, hi) = glyph_span(&doc, "d", 0);
    assert!(near(lo, -ch, 1.0) && near(hi, 13.0 * ch, 1.0), "left: glyphs {lo}..{hi}, ch {ch}");

    // `right` (the start side): the content ends at the right edge.
    let doc = renderer.load_html(&page("right"), 400.0);
    let (lo, hi) = glyph_span(&doc, "d", 0);
    assert!(near(hi, 160.0, 1.0) && near(lo, 160.0 - 14.0 * ch, 1.0), "right: glyphs {lo}..{hi}, ch {ch}");
    let d = rect(&doc, "d");
    assert!(near(d.w, 160.0, 0.5));
}

/// WPT `eol-spaces-bidi-004`: in a 4ch rtl `pre-wrap` block aligned left,
/// `<span>XXX </span>X` keeps "XXX" at the left and hangs the space beyond
/// the left edge; the span's background follows it there.
#[test]
fn a_hanging_space_in_an_rtl_span_lies_beyond_the_left_edge() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px/1 monospace}\
        div{width:4ch;white-space:pre-wrap;direction:rtl;text-align:left;margin-left:40px}</style>\
        <div id=d><span id=s>XXX </span>X</div>", 400.0);
    let node = doc.get_box_by_id(doc.get_element_by_id("d").unwrap()).unwrap();
    assert_eq!(node.layout.line_cache.len(), 2);
    let ch = node.layout.line_cache[1].width;
    let (lo, hi) = glyph_span(&doc, "d", 0);
    assert!(near(lo, -ch, 1.0) && near(hi, 3.0 * ch, 1.0), "glyphs {lo}..{hi}, ch {ch}");
    let (d, s) = (rect(&doc, "d"), rect(&doc, "s"));
    assert!(near(s.x, d.x - ch, 1.0) && near(s.x + s.w, d.x + 3.0 * ch, 1.0), "span {s:?} in {d:?}, ch {ch}");
}

/// WPT `pre-wrap-align-left-002`: a segment break ending a right-to-left
/// `pre-wrap` line has no advance and paints nothing, so the line's text
/// stays where layout put it (the period of `nine ten.` first, at the left
/// edge) instead of one space to the right.
#[test]
fn an_rtl_line_ending_in_a_segment_break_paints_flush_with_its_line() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html_with_base("<!doctype html><style>*{margin:0}body{font:20px/1 monospace}\
        div{width:15ch;white-space:pre-wrap;text-align:left;margin-left:40px}</style>\
        <div dir=rtl>nine ten.\nsix</div>", "file:///", 400.0, 300.0);
    let mut pm = tiny_skia::Pixmap::new(400, 300).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let texts: Vec<(String, f32, f32)> = renderer.dynamic_bitmap_commands_for_test().commands.iter().filter_map(|command| match command {
        crate::renderer::display_list::PaintCmd::Text { text, x, y, .. } if *y < 20.0 => Some((text.to_string(), *x, *y)),
        _ => None,
    }).collect();
    assert!(texts.iter().all(|(text, _, _)| !text.contains(['\n', '\r'])), "{texts:?}");
    let period = texts.iter().find(|(text, _, _)| text.contains('.')).expect("the period is painted");
    assert!(period.0.trim() == "." && near(period.1, 40.0, 0.5), "{texts:?}");
    let words = texts.iter().find(|(text, _, _)| text.contains("nine")).unwrap();
    assert!(words.1 > period.1 + 10.0, "{texts:?}");
}

/// css-text-3 §7.4: preserved spaces are justification opportunities, the
/// hanging ones at the line end excepted (WPT css-text
/// `text-justify-and-trailing-spaces-001`/`-003`): `XX XX ` justified in 7ch
/// puts the second `XX` flush with the end edge, the space between taking
/// three cells, in both directions.
#[test]
fn preserved_spaces_justify_but_the_hanging_one_does_not() {
    let mut renderer = crate::Renderer::new();
    for dir in ["ltr", "rtl"] {
        let doc = renderer.load_html(&format!("<!doctype html><style>*{{margin:0}}body{{font:20px/1 monospace}}\
            div{{width:7ch;white-space:pre-wrap;text-align:justify}}</style>\
            <div id=d dir={dir}><span>XX XX </span><span>XXX</span></div>"), 400.0);
        let node = doc.get_box_by_id(doc.get_element_by_id("d").unwrap()).unwrap();
        assert_eq!(node.layout.line_cache.len(), 2, "{dir}");
        let ch = node.layout.line_cache[1].width / 3.0;
        let line = &node.layout.line_cache[0];
        let at = |byte: usize| line.x + line.text_x_offset + line.char_x[byte] - node.layout.content_rect.x;
        // `XX XX` is one left-to-right run in either paragraph direction
        // (the space between two L characters resolves to L), so the second
        // word starts 5ch from the left; in rtl the hanging space lies
        // before the left edge (`hang_leading_visual_space`).
        let expected = 5.0 * ch;
        assert!(near(at(3), expected, 1.0), "{dir}: second word at {} (ch {ch}), carets {:?}", at(3), line.char_x);
        let first = line.visual_segments.iter().map(|segment| segment.x).fold(f32::INFINITY, f32::min);
        if dir == "rtl" { assert!(near(first, -ch, 1.0), "the hanging space: {:?}", line.visual_segments); }
    }
}

/// HTML renders `<br>` as a line feed, a UAX #9 paragraph separator: a
/// no-break space ending a right-to-left line at a `<br>` resolves against
/// the paragraph's end (level 1, visually leftmost), not against the Latin
/// text after the break (WPT css-text `text-justify-and-trailing-spaces-003`
/// reference). A soft-wrapped line still takes that context.
#[test]
fn a_no_break_space_before_a_br_takes_the_paragraph_direction() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px/1 monospace}\
        div{width:140px;direction:rtl}</style>\
        <div id=d>XX&nbsp;&nbsp;&nbsp;XX&nbsp;<br>XXX</div>", 400.0);
    let node = doc.get_box_by_id(doc.get_element_by_id("d").unwrap()).unwrap();
    let line = &node.layout.line_cache[0];
    let text_end = line.text_start + line.text_length;
    let last = line.visual_segments.iter()
        .find(|segment| segment.logical_start + segment.length == text_end)
        .unwrap_or_else(|| panic!("{:?}", line.visual_segments));
    assert_eq!(last.level % 2, 1, "{:?}", line.visual_segments);
    // Visually leftmost: no segment starts left of it.
    assert!(line.visual_segments.iter().all(|segment| segment.x >= last.x - 0.01), "{:?}", line.visual_segments);
}

/// css-text-4 §6.1: justified preserved white space keeps tab stops lined
/// up, so spaces before the line's last tab take no extra (WPT
/// `text-align-justify-tabs-001`: the justified box matches the unjustified
/// one); a space after the last tab still widens.
#[test]
fn justified_spaces_before_a_tab_keep_the_tab_stops() {
    let mut renderer = crate::Renderer::new();
    let mut caret = |html: &str, byte: usize| {
        let doc = renderer.load_html(&format!("<!doctype html><style>*{{margin:0}}body{{font:20px/1 monospace}}\
            div{{width:30ch;white-space:pre-wrap;tab-size:8}}</style>{html}"), 800.0);
        let node = doc.get_box_by_id(doc.get_element_by_id("d").unwrap()).unwrap();
        let line = &node.layout.line_cache[0];
        line.x + line.text_x_offset + line.char_x[byte] - node.layout.content_rect.x
    };
    let text = "a b c\ttab 1\ttab 2\tjklmnop";
    // The line ends `tab 2` and a hanging tab: no space before it widens,
    // the one inside `tab 2` included.
    for byte in [text.find("tab 2").unwrap(), text.find('2').unwrap()] {
        let plain = caret(&format!("<div id=d>{text}</div>"), byte);
        let justified = caret(&format!("<div id=d style='text-align:justify'>{text}</div>"), byte);
        assert!(near(plain, justified, 0.5), "byte {byte} moved: {plain} vs {justified}");
    }
    let after = "a\tb c d e f g h i j k l m n o p q r s t";
    let last = after.find('e').unwrap();
    let plain = caret(&format!("<div id=d>{after}</div>"), last);
    let justified = caret(&format!("<div id=d style='text-align:justify'>{after}</div>"), last);
    assert!(justified > plain + 1.0, "spaces after the tab justify: {plain} vs {justified}");
}


/// WPT `text-justify-and-trailing-spaces-005`/`-006`: a justified rtl
/// `pre-wrap` line whose hanging trailing space is inside an inline box
/// (`<span>הם דה </span>`) spreads its free space over the space between the
/// words only; the hanging space stays outside the line, beyond its left
/// (end) edge, as with bare text.
#[test]
fn a_justified_rtl_line_hangs_its_trailing_space_inside_an_inline_box() {
    for body in ["<span>הם דה </span><span>XXX</span>", "<span>הם דה XXX</span>", "הם דה XXX"] {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&format!("<!doctype html><style>*{{margin:0}}body{{font:15px/1 monospace}}\
            div{{width:70px;white-space:pre-wrap;direction:rtl;text-align:justify}}</style>\
            <div id=d>{body}</div>"), 400.0);
        let node = doc.get_box_by_id(doc.get_element_by_id("d").unwrap()).unwrap();
        let line = &node.layout.line_cache[0];
        let ch = 9.0f32;
        let (lo, hi) = glyph_span(&doc, "d", 0);
        let segments: Vec<_> = line.visual_segments.iter().map(|s| (s.logical_start, s.length, s.x, s.width, s.level)).collect();
        assert!(near(hi, 70.0, 1.0) && near(lo, -ch, 1.5),
            "{body}: glyphs {lo}..{hi}; line x {} w {} off {} extra {} segs {segments:?}",
            line.x, line.width, line.text_x_offset, line.extra_space_per_word);
    }
}

/// Paint agrees (WPT `text-justify-and-trailing-spaces-005`): the hanging
/// space is drawn on its own, with no justification, so the justified run
/// starts at the line's left edge instead of a widened space to the right.
#[test]
fn a_justified_rtl_lines_hanging_space_paints_without_justification() {
    use crate::renderer::display_list::PaintCmd;
    let mut renderer = Box::new(crate::Renderer::new());
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html("<!doctype html><html><body style='margin:0'>\
        <style>div{width:70px;font:15px/1 monospace;white-space:pre-wrap;direction:rtl;text-align:justify}</style>\
        <div><span>הם דה </span><span>XXX</span></div></body></html>"), 800.0, 600.0);
    frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
    frame.update_frame();
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &frame.doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "",
        frame.engine.font_system);
    let texts: Vec<(String, f32, f32)> = list.commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::Text { text, x, word_spacing, .. } => Some((text.clone(), *x, *word_spacing)),
        _ => None,
    }).collect();
    let content = texts.iter().find(|(text, ..)| text.contains('ה')).expect("hebrew run");
    assert!(near(content.1, 0.0, 1.5) && content.2 > 20.0, "{texts:?}");
    assert!(texts.iter().any(|(text, x, spacing)| text.trim().is_empty() && !text.is_empty()
        && near(*x, -9.0, 1.5) && *spacing < 1.0) || !texts.iter().any(|(text, ..)| text == " "), "{texts:?}");
}
