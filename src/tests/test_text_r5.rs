//! text r5 (2026-11-20): justified tab stops in paint, segment breaks
//! removed across element boundaries, and `break-spaces` with
//! `word-break: break-word`.

use crate::renderer::display_list::PaintCmd;

fn near(actual: f32, expected: f32, slack: f32) -> bool {
    (actual - expected).abs() <= slack
}

/// Lays out and paints `body`; returns the document root and the text
/// commands as (text, x, word_spacing).
fn paint(body: &str) -> (crate::frame::EngineFrame, Vec<(String, f32, f32)>) {
    let mut renderer = Box::new(crate::Renderer::new());
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&format!(
        "<!doctype html><html><body style='margin:0'>{body}</body></html>")), 800.0, 600.0);
    frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
    frame.update_frame();
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &frame.doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "",
        frame.engine.font_system);
    let texts = list.commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::Text { text, x, word_spacing, .. } => Some((text.clone(), *x, *word_spacing)),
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

/// css-text-4 §6.1 (WPT `text-align-justify-tabs-002`..`-004`): a justified
/// `pre-wrap` line keeps its tab stops, so the preserved spaces before its
/// last tab take no justification. Layout records where that ends
/// (`LayoutLine::word_justify_from`) and paint reads it: every painted run
/// starts at layout's caret, the runs before the last tab carry no extra
/// word spacing, and each such run ends where layout puts its next tab.
#[test]
fn justified_runs_before_the_last_tab_paint_at_layouts_positions() {
    for body in ["a b c\ttab 1\ttab 2 jklmno pqrs", "a b c<b>\t</b>tab 1<b>\t</b>tab 2 jklmno pqrs",
        "a b c\t<span><span>tab 1<b>\t</b>tab 2</span> jklmno</span> pqrs"]
    {
        let (frame, texts) = paint(&format!("<div id=d style='font:20px/1 monospace;width:30ch;white-space:pre-wrap;\
            tab-size:8;text-align:justify'>{body}</div>"));
        let node = by_id(&frame.doc.root, "d");
        let line = &node.layout.line_cache[0];
        let flat = crate::layout::inline_layout::collect_flat_text(node);
        let text = &flat[line.text_start..line.text_start + line.text_length];
        let last_tab = text.rfind('\t').unwrap() + 1 + line.text_start;
        assert_eq!(line.word_justify_from as usize, last_tab, "{body}: {text:?}");
        assert!(line.extra_space_per_word > 1.0, "{body}: the line justifies");
        let caret = |offset: usize| line.x + line.text_x_offset + line.char_x[offset - line.text_start];
        let ch = caret(line.text_start + 1) - caret(line.text_start);
        for (start, run) in [(0, "a b c"), (text.find("tab 1").unwrap(), "tab 1")] {
            let start = line.text_start + start;
            let (_, x, spacing) = texts.iter().find(|(t, ..)| t == run).unwrap_or_else(|| panic!("{body}: {texts:?}"));
            assert!(near(*x, caret(start), 0.5), "{body}: {run} at {x}, layout {}", caret(start));
            assert!(near(*spacing, 0.0, 0.01), "{body}: {run} justified by {spacing}: {texts:?}");
            // Its end (glyphs plus one space each) meets layout's caret.
            let spaces = run.matches(' ').count() as f32;
            let end = x + run.len() as f32 * ch + spaces * spacing;
            assert!(near(end, caret(start + run.len()), 0.5), "{body}: {run} ends {end}, layout {}",
                caret(start + run.len()));
        }
        let (_, x, spacing) = texts.iter().find(|(t, ..)| t.starts_with("tab 2")).unwrap();
        assert!(near(*x, caret(last_tab), 0.5) && near(*spacing, line.extra_space_per_word, 0.01),
            "{body}: after the last tab: {texts:?}");
        // The tab stop at 16ch stays where an unjustified line puts it.
        assert!(near(caret(last_tab) - caret(line.text_start), 16.0 * ch, 0.5), "{body}");
    }
}

/// css-text-4 §4.3.3 ignores element boundaries and out-of-flow boxes: a
/// segment break beside a zero width space in another element is removed,
/// before it (`PENDING`-free: the text's leading run sees the previous
/// text's last character) and after it (`PENDING_SEGMENT_BREAK` waits for
/// the next text), in layout (no space advance) and in paint and carets
/// (no space drawn; `bbb` starts at layout's caret). An atomic inline in
/// between is an object replacement character and keeps the space, also
/// when the next text is inside it (another formatting context). WPT
/// `seg-break-transformation-018`/`-019`; Chrome 157 removes the
/// after-direction break too (`aa\n<span>&#x200b;bb</span>`: 48px, as
/// `aa&#x200b;\nbb`).
#[test]
fn a_segment_break_beside_a_zwsp_in_another_element_is_removed() {
    let ib = "<span style=display:inline-block>X</span>";
    let ib_zwsp = "<span style=display:inline-block>&#x200b;X</span>";
    // (markup, character cells before the first `b`, inline edge px)
    let cases: Vec<(String, f32, f32)> = vec![
        ("aa&#x200b;\nbbb".into(), 2.0, 0.0),
        ("aa<span>&#x200b;</span>\nbbb".into(), 2.0, 0.0),
        ("aa<span style='border-right:20px solid'>&#x200b;</span>\nbbb".into(), 2.0, 20.0),
        ("aa<span style='padding-right:20px'>&#x200b;</span>\nbbb".into(), 2.0, 20.0),
        ("aa&#x200b;<i style=position:absolute>foo</i>\nbbb".into(), 2.0, 0.0),
        ("aa&#x200b;<i style=float:right>foo</i>\nbbb".into(), 2.0, 0.0),
        // After the break, in the next element.
        ("aa\n<span>&#x200b;bbb</span>".into(), 2.0, 0.0),
        ("aa\n<i style=position:absolute>foo</i>&#x200b;bbb".into(), 2.0, 0.0),
        // An atomic inline between keeps the space (`aa`, space, `X`).
        (format!("aa&#x200b;{ib}\nbbb"), 4.0, 0.0),
        (format!("aa\n{ib}&#x200b;bbb"), 4.0, 0.0),
        // A zero width space inside an inline-block is another context.
        (format!("aa\n{ib_zwsp}bbb"), 4.0, 0.0),
        // No neighbour: an ordinary space.
        ("aa\n<span>bbb</span>".into(), 3.0, 0.0),
    ];
    for (body, cells, edge) in &cases {
        let (frame, texts) = paint(&format!("<div id=d style='font:20px/1 monospace;width:400px'>{body}</div>"));
        let node = by_id(&frame.doc.root, "d");
        let line = &node.layout.line_cache[0];
        let flat = crate::layout::inline_layout::collect_flat_text(node);
        let b = flat.find('b').unwrap();
        let caret = |offset: usize| line.x + line.text_x_offset + line.char_x[offset - line.text_start];
        let ch = caret(line.text_start + 1) - caret(line.text_start);
        assert!(near(caret(b) - caret(line.text_start), cells * ch + edge, 0.5),
            "{body}: bbb at {} ({ch}px per character)", caret(b) - caret(line.text_start));
        let (run, x, _) = texts.iter().find(|(t, ..)| t.contains("bbb")).unwrap_or_else(|| panic!("{body}: {texts:?}"));
        let before = &run[..run.find('b').unwrap()];
        let cells_in_run = before.chars().filter(|&ch| ch != '\u{200b}' && ch != '\n').count();
        let drawn_at = x + cells_in_run as f32 * ch;
        assert!(near(drawn_at, caret(b), 0.5), "{body}: painted bbb at {drawn_at}, layout {}: {texts:?}", caret(b));
    }
    // A run ending the formatting context stays undecided and keeps its
    // space: the next block's zero width space does not reach it.
    let (frame, _) = paint("<div id=d style='font:20px/1 monospace'>aa\n<span>x</span>\n</div>\
        <div id=e style='font:20px/1 monospace'>&#x200b;bb</div>");
    let node = by_id(&frame.doc.root, "d");
    let flat = crate::layout::inline_layout::collect_flat_text(node);
    let line = &node.layout.line_cache[0];
    let x = flat.find('x').unwrap();
    let caret = |offset: usize| line.char_x[offset - line.text_start];
    assert!(near(caret(x) - caret(line.text_start), 3.0 * (caret(line.text_start + 1) - caret(line.text_start)), 0.5));
}

/// css-text-3 §5.2: `word-break: break-word` acts as `overflow-wrap:
/// anywhere`, which may break before a `break-spaces` space when nothing
/// else fits, rather than inside the word before it (WPT `break-spaces-009`
/// and its ideographic-space twin): `XXXX` / ` ` / `XXXX` / ` `.
#[test]
fn break_word_breaks_before_a_break_spaces_space() {
    for space in [" ", "\u{3000}"] {
        let (frame, _) = paint(&format!("<div id=d style='font:20px/1 monospace;width:4ch;white-space:break-spaces;\
            word-break:break-word'>XXXX{space}XXXX{space}</div>"));
        let node = by_id(&frame.doc.root, "d");
        let flat = crate::layout::inline_layout::collect_flat_text(node);
        let lines: Vec<&str> = node.layout.line_cache.iter()
            .map(|line| &flat[line.text_start..line.text_start + line.text_length]).collect();
        assert_eq!(lines, ["XXXX", space, "XXXX", space], "{space:?}");
    }
}

/// css-values-4 §6.1.1: `lh` in `tab-size` is the element's own computed
/// line height, through the same basis every `lh` consumer uses
/// (`parent_line_height_metrics` with the element as owner), not a
/// `normal` 1.2em (WPT css-viewport `zoom/line-height-computed`). Under
/// `zoom: 2` the computed value reads back unzoomed and the tab is laid
/// out zoomed; a tab size without `lh` builds no line-height metrics.
#[test]
fn tab_size_lh_uses_the_elements_own_line_height() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>body{margin:0}\
        div{font:10px/20px monospace;tab-size:1lh;white-space:pre}</style>\
        <div id=a>\tX</div><div id=b style=zoom:2>\tX</div><div id=c style='tab-size:3'>\tX</div>", 800.0);
    for (id, expected) in [("#a", "20px"), ("#b", "20px"), ("#c", "3")] {
        let node = doc.query_selector(id).unwrap();
        assert_eq!(doc.computed_style_property(node, "tab-size"), expected, "{id}");
    }
    // The tab advances to its stop: 20px, and 40px zoomed.
    for (id, stop) in [("a", 20.0f32), ("b", 40.0)] {
        let node = doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap();
        let line = &node.layout.line_cache[0];
        assert!(near(line.char_x[1] - line.char_x[0], stop, 0.5), "#{id}: tab {:?}", line.char_x);
    }
}

/// css-writing-modes-3 §2.4 / css-break-4 `box-decoration-break: slice`: a
/// box split across lines has its start edge on its first fragment and its
/// end edge on its last, at the line's inline-start / inline-end side in
/// the box's direction. In `rtl` the last fragment's end edge is on its
/// left, so `B` starts after it (WPT `css-writing-modes/border-slice-001`).
#[test]
fn an_rtl_last_fragment_puts_its_end_edge_on_the_left() {
    for (dir, a_at, b_at) in [("ltr", 5.0, 0.0), ("rtl", 0.0, 5.0)] {
        let (frame, texts) = paint(&format!("<div id=w style='display:inline-block;direction:{dir};font:20px/2 monospace'>\
            <span style='border:5px solid'>A<br>B</span></div>"));
        let x = |glyph: &str| texts.iter().find(|(text, ..)| text.trim() == glyph)
            .unwrap_or_else(|| panic!("{dir}: {glyph} in {texts:?}")).1;
        let lines: Vec<_> = by_id(&frame.doc.root, "w").layout.line_cache.iter()
            .map(|line| (line.x, line.width, line.text_x_offset, line.char_x.clone())).collect();
        assert!(near(x("A"), a_at, 0.5), "{dir}: A at {} ({texts:?}; lines {lines:?})", x("A"));
        assert!(near(x("B"), b_at, 0.5), "{dir}: B at {} ({texts:?}; lines {lines:?})", x("B"));
        // Layout's caret agrees with paint.
        let last = by_id(&frame.doc.root, "w").layout.line_cache.last().unwrap();
        let b = last.x + last.text_x_offset + last.char_x.iter().copied().fold(f32::INFINITY, f32::min);
        assert!(near(b, b_at, 0.5), "{dir}: B's caret at {b} ({lines:?})");
    }
    // Non-vacuity: a segment of several items keeps its painted start. An
    // rtl `text-autospace` line paints where its margin reference does
    // (WPT css-text `text-autospace-001`), not at its leftmost caret.
    let painted = |body: &str| paint(&format!("<div dir=rtl style='font:20px monospace'>{body}</div>")).1
        .iter().map(|(text, x, _)| (text.clone(), (x * 2.0).round() / 2.0)).collect::<Vec<_>>();
    let spaced = painted("国国XX国");
    let reference = painted("<span style='text-autospace:no-autospace'>国国<span style='margin:0 2.5px'>XX</span>国</span>");
    let first = |texts: &[(String, f32)]| texts.iter().map(|(_, x)| *x).fold(f32::INFINITY, f32::min);
    assert!(near(first(&spaced), first(&reference), 0.5), "autospace {spaced:?} vs margins {reference:?}");
}

/// css-overflow-4 §5.1: `text-overflow` marks the end of the line box, and
/// a float beside the line shortens it (WPT `css-overflow/text-overflow-006`:
/// a right float of four spaces in a 9.5ch box leaves `PASS…`). Layout
/// records the shortened end (`LayoutBox::line_end_edge`) and paint reads
/// it; in `rtl` the end is the left. Toggling the float or the marker off
/// leaves no stale edge.
#[test]
fn an_ellipsis_goes_at_the_float_shortened_line_end() {
    let style = "white-space:pre;font:20px monospace;text-overflow:ellipsis;overflow:hidden;width:9.5ch";
    let cases = [("ltr", "right"), ("rtl", "left")];
    for (dir, side) in cases {
        let mut renderer = Box::new(crate::Renderer::new());
        let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&format!(
            "<!doctype html><html><body style='margin:0'><div id=d style='{style};direction:{dir}'>\
            <span id=f style=float:{side}>    </span>PASS FAIL</div></body></html>")), 800.0, 600.0);
        frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
        let state = |frame: &mut crate::frame::EngineFrame| {
            frame.update_frame();
            let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
                &frame.doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "",
                frame.engine.font_system);
            let ellipsis = list.commands.iter().any(|cmd| matches!(cmd, PaintCmd::Text { text, .. } if text.contains('\u{2026}')));
            let node = by_id(&frame.doc.root, "d");
            let edge = node.layout.line_end_edge(0);
            (ellipsis, edge, node.layout.content_rect.w)
        };
        let (ellipsis, edge, width) = state(&mut frame);
        assert!(ellipsis, "{dir}: the float shortens the line");
        let edge = edge.unwrap_or_else(|| panic!("{dir}: layout recorded no end edge"));
        let expected = if dir == "rtl" { width * 4.0 / 9.5 } else { width * 5.5 / 9.5 };
        assert!(near(edge, expected, 0.5), "{dir}: end edge {edge}, expected {expected}");
        // Non-vacuity and staleness: without the float the 9ch line fits.
        let float = frame.query_selector("#f").unwrap();
        frame.set_style(float, "float", "none");
        frame.set_style(float, "display", "none");
        let (ellipsis, edge, _) = state(&mut frame);
        assert!(!ellipsis && edge.is_none(), "{dir}: no float, nothing marked: {ellipsis} {edge:?}");
        frame.set_style(float, "display", "inline");
        frame.set_style(float, "float", side);
        assert!(state(&mut frame).0, "{dir}: the float is back");
        let div = frame.query_selector("#d").unwrap();
        frame.set_style(div, "text-overflow", "clip");
        let (ellipsis, edge, _) = state(&mut frame);
        assert!(!ellipsis && edge.is_none(), "{dir}: clip keeps no table: {ellipsis} {edge:?}");
        frame.engine.font_system = None;
    }
}


/// css-text-4 §8 trimming inside a ruby base, after the face arrives
/// (WPT css-ruby `ruby-overhang-spaces-text-spacing-trim-002`'s reference):
/// one relayout on font load sizes a `width: max-content` block to its
/// trimmed line. Intrinsic sizing measures the annotation itself; its
/// laid-out box is as wide as its pair, which before the load was the
/// untrimmed base (`〛`/`〚` come from a fallback face without `halt`).
#[test]
fn a_ruby_base_trims_in_max_content_after_its_face_loads() {
    use base64::Engine;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("data/wpt/wpt/fonts/noto/cjk/NotoSansCJKjp-Regular-subset-halt.otf");
    let Ok(font) = std::fs::read(&path) else { eprintln!("WPT fonts missing; skipping"); return };
    let url = format!("data:font/otf;base64,{}", base64::engine::general_purpose::STANDARD.encode(&font));
    let html = format!("<!doctype html><meta charset=utf-8><style>body{{margin:0}}\
        @font-face {{ font-family: halt-font; src: url({url}); }}\
        div{{font:20px halt-font;width:max-content;white-space:nowrap}}</style><body lang=ja>\
        <div id=r>あ<ruby>〛\u{3000}あ\u{3000}〚<rt>ああああああ</ruby>あ</div>\
        <div id=w>あ<ruby>〛<rt>ああああああああ</ruby>あ</div>");
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(&html, 800.0);
    super::harness::finish_pending_document_fonts(&mut renderer, &mut doc, 800.0);
    let node = |id: &str| doc.get_node(doc.query_selector(id).unwrap()).unwrap();
    let (r, w) = (node("#r"), node("#w"));
    assert!(near(r.layout.content_rect.w, 120.0, 0.5), "trimmed base: {}", r.layout.content_rect.w);
    assert!(near(r.layout.content_rect.w, r.layout.line_cache[0].width, 0.5), "block {} vs line {}",
        r.layout.content_rect.w, r.layout.line_cache[0].width);
    // Non-vacuity: an annotation wider than its base (8 x 10px over a 20px
    // base) still sizes the pair from its own measurement.
    assert!(w.layout.content_rect.w > 100.0 && near(w.layout.content_rect.w, w.layout.line_cache[0].width, 0.5),
        "wide annotation: block {} vs line {}", w.layout.content_rect.w, w.layout.line_cache[0].width);
}

