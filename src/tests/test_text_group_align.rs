//! css-text-4 §7.3 `text-group-align`: the lines of a block container are
//! aligned as a group whose inline size is its longest line's; `text-align`
//! places each line within the group (WPT `css-text/text-group-align/*`).

fn rect(doc: &crate::types::Document, id: &str) -> crate::types::Rect {
    doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap().layout.border_rect
}

fn near(actual: f32, expected: f32, slack: f32) -> bool {
    (actual - expected).abs() <= slack
}

/// Three `white-space: pre` lines of 10, 5 and 2 Ahem-sized ems in a 300px
/// block: the group is 200px wide.
fn lines(doc: &crate::types::Document, id: &str) -> Vec<(f32, f32)> {
    let node = doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap();
    node.layout.line_cache.iter().map(|line| (line.x, line.width)).collect()
}

fn page(style: &str) -> String {
    format!("<!doctype html><style>*{{margin:0}}body{{font:20px/1 monospace}}\
        div{{width:300px;white-space:pre;{style}}}</style>\
        <div id=d>AAAAAAAAAA\nAAAAA\nAA</div>")
}

#[test]
fn text_group_align_parses_and_serializes() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>@supports (text-group-align: right) { #s { display: none } }\
        @supports (text-group-align: justify) { #u { display: none } }</style>\
        <div id=a style='text-group-align:center'><p id=b></p></div>\
        <div id=c style='text-group-align:left'></div><div id=d style='text-group-align:none'></div>\
        <div id=e style='text-group-align:middle'></div><div id=s></div><div id=u></div>", 400.0);
    let value = |id: &str| doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap()
        .style.rare().text_group_align;
    use crate::types::TextGroupAlign;
    assert_eq!(value("a"), TextGroupAlign::Center);
    assert_eq!(value("b"), TextGroupAlign::None, "not inherited");
    assert_eq!(value("c"), TextGroupAlign::Left);
    assert_eq!(value("d"), TextGroupAlign::None);
    assert_eq!(value("e"), TextGroupAlign::None, "an invalid value is dropped");
    assert_eq!(TextGroupAlign::parse("END"), Some(TextGroupAlign::End));
    assert_eq!(TextGroupAlign::Start.as_str(), "start");
    let display = |id: &str| doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap().style.box_.display;
    assert_eq!(display("s"), crate::types::Display::None, "@supports knows the property");
    assert_ne!(display("u"), crate::types::Display::None, "and its grammar");
}

#[test]
fn the_group_is_the_longest_line_and_text_align_works_within_it() {
    let mut renderer = crate::Renderer::new();
    // `none`: lines align in the block as before.
    let doc = renderer.load_html(&page("text-align:center"), 400.0);
    let d = rect(&doc, "d");
    let plain = lines(&doc, "d");
    assert_eq!(plain.len(), 3, "{plain:?}");
    let em = plain[0].1 / 10.0;
    assert!(em > 8.0 && em < 16.0, "{plain:?}");
    assert!(near(plain[1].0, d.x + (300.0 - 5.0 * em) / 2.0, 0.5), "centred in the block: {plain:?}");

    // `end` with `text-align: center`: the 200px group sits at the right
    // (x 100..300) and each line is centred within it.
    let doc = renderer.load_html(&page("text-align:center;text-group-align:end"), 400.0);
    let d = rect(&doc, "d");
    let l = lines(&doc, "d");
    let group_x = d.x + 300.0 - 10.0 * em;
    assert!(near(l[0].0, group_x, 0.5), "the longest line starts the group: {l:?}");
    assert!(near(l[1].0, group_x + 2.5 * em, 0.5) && near(l[2].0, group_x + 4.0 * em, 0.5), "centred in the group: {l:?}");

    // `center` with the default `start` alignment: the group is centred,
    // its lines flush with its start edge.
    let doc = renderer.load_html(&page("text-group-align:center"), 400.0);
    let d = rect(&doc, "d");
    let l = lines(&doc, "d");
    let group_x = d.x + ((300.0 - 10.0 * em) / 2.0).floor(); // floored as block auto margins are
    assert!(l.iter().all(|(x, _)| near(*x, group_x, 0.5)), "flush in a centred group: {l:?}");

    // `start`: the group sits at the start edge, so `text-align: right`
    // lines end at the group's end, not the block's.
    let doc = renderer.load_html(&page("text-align:right;text-group-align:start"), 400.0);
    let d = rect(&doc, "d");
    let l = lines(&doc, "d");
    assert!(near(l[2].0 + l[2].1, d.x + 10.0 * em, 0.5), "right-aligned within the group: {l:?}");

    // RTL: `start` is the right edge; `end`/`left` the left.
    let doc = renderer.load_html(&page("direction:rtl;text-group-align:end"), 400.0);
    let d = rect(&doc, "d");
    let l = lines(&doc, "d");
    assert!(l.iter().all(|(x, w)| near(x + w, d.x + 10.0 * em, 0.5)), "rtl end: lines end at the group's left-side end: {l:?}");
    let doc = renderer.load_html(&page("direction:rtl;text-group-align:start"), 400.0);
    let d = rect(&doc, "d");
    let l = lines(&doc, "d");
    assert!(l.iter().all(|(x, w)| near(x + w, d.x + 300.0, 0.5)), "rtl start: unchanged: {l:?}");
    let doc = renderer.load_html(&page("direction:rtl;text-group-align:left;text-align:left"), 400.0);
    let d = rect(&doc, "d");
    let l = lines(&doc, "d");
    assert!(l.iter().all(|(x, _)| near(*x, d.x, 0.5)), "rtl left: lines flush left: {l:?}");
}

#[test]
fn text_group_align_does_not_reach_nested_blocks() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px/1 monospace}\
        div{width:300px;white-space:pre}</style>\
        <div id=o style='text-group-align:end'>AAAAAAAAAA\nAA<span id=i style='display:inline-block;width:100px'>A\nAAA</span></div>", 400.0);
    let i = rect(&doc, "i");
    let inner = lines(&doc, "i");
    assert!(inner.iter().all(|(x, _)| near(*x, i.x, 0.5)), "the inline-block's own lines start at its start: {inner:?} in {i:?}");
    // The outer group is its longest line: `AA` plus the 100px inline-block.
    let o = rect(&doc, "o");
    let outer = lines(&doc, "o");
    let group_w = outer.iter().map(|(_, w)| *w).fold(0.0f32, f32::max);
    assert!(group_w > 120.0 && outer.iter().all(|(x, _)| near(*x, o.x + 300.0 - group_w, 0.5)), "{outer:?}");
}

/// css-text-4 §6.2 with a `::first-line` style: a balanced paragraph
/// measures each candidate's first line in the first-line style and the rest
/// in the block's (WPT `text-wrap-balance-word-spacing-001`, Chrome 396/444).
/// With 30px first-line word spacing in 12px monospace (7.2px cells), the
/// break after `div` gives 285.6/266.4; measuring with the split fixed by the
/// unbalanced pass chose the break after `this` (226.8/295.2).
#[test]
fn a_balanced_paragraph_measures_its_first_line_in_the_first_line_style() {
    let mut renderer = crate::Renderer::new();
    let text = "This passes if this div has the exact correct breaking points";
    let doc = renderer.load_html(&format!("<!doctype html><style>*{{margin:0}}body{{font:12px monospace}}\
        div{{width:500px;text-wrap-style:balance}}div::first-line{{word-spacing:30px}}</style><div id=d>{text}</div>"), 600.0);
    let node = doc.get_box_by_id(doc.get_element_by_id("d").unwrap()).unwrap();
    let lines = &node.layout.line_cache;
    assert_eq!(lines.len(), 2);
    let starts: Vec<usize> = lines.iter().map(|line| line.text_start).collect();
    assert_eq!(starts[1], text.find("has").unwrap(), "line starts {starts:?}, widths {:?}",
        lines.iter().map(|line| line.width).collect::<Vec<_>>());
}

/// The WPT case itself, in Ahem (12px cells, the 500px body): with 30px
/// first-line word spacing the balanced lines are `This passes if this div`
/// (396px) and `has the exact correct breaking points` (444px), as in
/// Chrome. All in the first-line style the greedy lines are three (474, 402,
/// 72), so the first line found by that pass is not the balanced one.
#[test]
fn a_balanced_ahem_paragraph_breaks_its_first_line_like_chrome() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let mut renderer = Box::new(crate::Renderer::from_font_system(fonts));
    let text = "This passes if this div has the exact correct breaking points";
    let html = format!("<!doctype html><style>*{{margin:0}}body{{font:12px Ahem;width:500px}}\
        div{{text-wrap-style:balance}}div::first-line{{word-spacing:30px}}</style><div id=d>{text}</div>");
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&html), 800.0, 600.0);
    frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
    frame.update_frame();
    let node = frame.doc.get_box_by_id(frame.doc.get_element_by_id("d").unwrap()).unwrap();
    let lines: Vec<(usize, f32)> = node.layout.line_cache.iter().map(|line| (line.text_start, line.width)).collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[1].0, text.find("has").unwrap(), "{lines:?}");
    assert!((lines[0].1 - 396.0).abs() < 0.5 && (lines[1].1 - 444.0).abs() < 0.5, "{lines:?}");
}
