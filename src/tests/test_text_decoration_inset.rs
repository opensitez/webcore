//! css-text-decor-4 §2.9.1 `text-decoration-inset`.

use tiny_skia::Pixmap;

/// The red underline's (first, last) column in each of the frame's rows of
/// lines, top to bottom.
fn red_spans(html: &str) -> Vec<(u32, u32)> {
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html_vp(&format!("<style>body{{margin:0;background:white}}\
        div{{font:20px/40px monospace;color:white}}\
        u{{text-decoration:underline red;text-decoration-skip-ink:none}}</style>{html}"), 400.0, 200.0);
    let mut pixels = Pixmap::new(400, 200).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let red = |x: u32, y: u32| {
        let p = pixels.pixel(x, y).unwrap().demultiply();
        p.alpha() > 200 && p.red() > 200 && p.green() < 80
    };
    (0..5).filter_map(|row| {
        let xs: Vec<u32> = (0..400).filter(|&x| (row * 40..row * 40 + 40).any(|y| red(x, y))).collect();
        Some((*xs.first()?, *xs.last()?))
    }).collect()
}

fn close(actual: (u32, u32), expected: (i64, i64)) -> bool {
    (actual.0 as i64 - expected.0).abs() <= 1 && (actual.1 as i64 - expected.1).abs() <= 1
}

#[test]
fn text_decoration_inset_parses_and_computes() {
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html("<style>div{font-size:20px}</style>\
        <div id=a style='text-decoration-inset:0.5em'></div>\
        <div id=b style='text-decoration-inset:1px 10%'></div>\
        <div id=c style='text-decoration-inset:auto'></div>\
        <div id=d style='text-decoration-inset:1px auto'></div>\
        <div id=e></div>", 300.0);
    for (name, expected) in [("a", "10px"), ("b", "1px 10%"), ("c", "auto"), ("d", "0px"), ("e", "0px")] {
        let id = doc.get_element_by_id(name).unwrap();
        assert_eq!(doc.computed_style_property(id, "text-decoration-inset"), expected, "{name}");
    }
}

#[test]
fn an_inset_shortens_and_extends_the_underline_at_each_end() {
    // 12px monospace advance at 20px: "abcde" is 60px wide from x=12.
    let plain = red_spans("<div>x<u>abcde</u>y</div>");
    let shortened = red_spans("<div>x<u style='text-decoration-inset:10px 20px'>abcde</u>y</div>");
    let extended = red_spans("<div>x<u style='text-decoration-inset:-5px'>abcde</u>y</div>");
    let (l, r) = (plain[0].0 as i64, plain[0].1 as i64);
    assert!(close(shortened[0], (l + 10, r - 20)), "{shortened:?} from {plain:?}");
    assert!(close(extended[0], (l - 5, r + 5)), "{extended:?} from {plain:?}");
    let gone = red_spans("<div>x<u style='text-decoration-inset:3em'>abcde</u>y</div>");
    assert!(gone.is_empty(), "an inset longer than the line trims it away: {gone:?}");
}

#[test]
fn a_slice_inset_accumulates_across_runs_and_lines() {
    // One box, four text runs: 25% of the whole run comes off each end.
    let whole = red_spans("<div><u>ABCD</u></div>");
    let split = red_spans("<div><u style='text-decoration-inset:25%'>A<span>B</span><span>C</span>D</u></div>");
    let quarter = (whole[0].1 - whole[0].0 + 1) as i64 / 4;
    assert!(close(split[0], (whole[0].0 as i64 + quarter, whole[0].1 as i64 - quarter)), "{split:?} {whole:?}");
    // Three 60px lines: 40% of 180px eats the first and last lines and
    // 12px of each end of the middle one.
    let lines = red_spans("<div style='width:60px'><u style='text-decoration-inset:40%'>abcde fghij klmno</u></div>");
    let full = red_spans("<div style='width:60px'><u>abcde fghij klmno</u></div>");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(close(lines[0], (full[1].0 as i64 + 12, full[1].1 as i64 - 12)), "{lines:?} {full:?}");
}

#[test]
fn a_clone_inset_applies_to_every_line() {
    let full = red_spans("<div style='width:60px'><u>abcde fghij</u></div>");
    let cloned = red_spans("<div style='width:60px'><u style='text-decoration-inset:12px 24px;\
        box-decoration-break:clone'>abcde fghij</u></div>");
    assert_eq!(cloned.len(), 2, "{cloned:?}");
    for (line, span) in cloned.iter().enumerate() {
        assert!(close(*span, (full[line].0 as i64 + 12, full[line].1 as i64 - 24)), "{cloned:?} {full:?}");
    }
}

#[test]
fn auto_inset_separates_adjacent_underlines() {
    let spans = red_spans("<div><u style='text-decoration-inset:auto'>ab</u><u style='text-decoration-inset:auto'>cd</u></div>");
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0;background:white}\
        div{font:20px/40px monospace;color:white}\
        u{text-decoration:underline red;text-decoration-skip-ink:none;text-decoration-inset:auto}</style>\
        <div><u>ab</u><u>cd</u></div>", 400.0, 60.0);
    let mut pixels = Pixmap::new(400, 60).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let red_columns: Vec<u32> = (0..400).filter(|&x| (0..40).any(|y| {
        let p = pixels.pixel(x, y).unwrap().demultiply();
        p.alpha() > 200 && p.red() > 200 && p.green() < 80
    })).collect();
    let gaps = red_columns.windows(2).filter(|pair| pair[1] > pair[0] + 1).count();
    assert_eq!(gaps, 1, "two separate underlines: {red_columns:?} ({spans:?})");
}

/// css-text-decor-4 §2.10.3 `text-decoration-skip-spaces: all` skips every
/// spacer, not only those at the line's edges; `none` skips none.
#[test]
fn skip_spaces_all_leaves_gaps_under_interior_spaces() {
    let columns = |skip: &str| {
        let mut renderer = crate::renderer::Renderer::new();
        let mut doc = renderer.load_html_vp(&format!("<style>body{{margin:0;background:white}}\
            div{{font:20px/40px monospace;color:white;white-space:pre;text-decoration:underline red;\
            text-decoration-skip-ink:none;text-decoration-skip-spaces:{skip}}}</style><div>  ab cd  </div>"), 400.0, 60.0);
        let mut pixels = Pixmap::new(400, 60).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let xs: Vec<u32> = (0..400).filter(|&x| (0..40).any(|y| {
            let p = pixels.pixel(x, y).unwrap().demultiply();
            p.alpha() > 200 && p.red() > 200 && p.green() < 80
        })).collect();
        let pieces = 1 + xs.windows(2).filter(|pair| pair[1] > pair[0] + 1).count();
        (xs.first().copied(), xs.last().copied(), pieces)
    };
    let edges = columns("start end");
    let all = columns("all");
    let none = columns("none");
    assert_eq!(edges.2, 1, "{edges:?}");
    assert_eq!(all.2, 2, "{all:?}");
    assert_eq!((all.0, all.1), (edges.0, edges.1), "{all:?} {edges:?}");
    assert!(none.0 < edges.0 && none.1 > edges.1, "{none:?} {edges:?}");
}

/// A decorating box keeps its own `text-underline-offset` under a nested
/// decorating box that sets another (WPT `text-decoration-inset-009`).
#[test]
fn each_decorating_box_keeps_its_underline_offset() {
    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html_vp("<style>body{margin:0;background:white}\
        div{font:20px/60px monospace;color:white}\
        u{text-decoration:underline red;text-decoration-skip-ink:none}\
        u u{text-decoration-color:blue;text-underline-offset:10px}</style>\
        <div><u>ab<u>cd</u>ef</u></div>", 400.0, 60.0);
    let mut pixels = Pixmap::new(400, 60).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    let red_rows = |x: u32| (0..60).filter(|&y| {
        let p = pixels.pixel(x, y).unwrap().demultiply();
        p.alpha() > 200 && p.red() > 200 && p.green() < 80 && p.blue() < 80
    }).collect::<Vec<u32>>();
    // "ab" spans 0..24, "cd" 24..48 at 12px a character.
    assert_eq!(red_rows(6), red_rows(30), "the outer underline stays put under the inner box");
}

/// A box whose text mixes directions is inset at its visual ends, and its
/// line stays whole across the direction boundary (WPT `-inset-007/008`).
#[test]
fn a_bidi_run_is_inset_at_its_visual_ends() {
    let plain = red_spans("<div>x<u>ab \u{628}\u{631}\u{627}</u>y</div>");
    let inset = red_spans("<div>x<u style='text-decoration-inset:10px'>ab \u{628}\u{631}\u{627}</u>y</div>");
    if inset.is_empty() || !close(inset[0], (plain[0].0 as i64 + 10, plain[0].1 as i64 - 10)) {
        let mut renderer = crate::renderer::Renderer::new();
        let doc = renderer.load_html("<style>div{font:20px/40px monospace}u{text-decoration:underline red}</style>\
            <div>x<u style='text-decoration-inset:10px'>ab \u{628}\u{631}\u{627}</u>y</div>", 400.0);
        let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 200.0);
        let texts: Vec<String> = list.commands.iter().filter_map(|command| match command {
            crate::renderer::display_list::PaintCmd::Text { text, x, decoration, .. } => Some(format!("{text:?}@{x} {:?}",
                decoration.layers.as_ref().map(|layers| layers.iter().map(|layer| layer.inset_trim).collect::<Vec<_>>()))),
            _ => None }).collect();
        panic!("{inset:?} from {plain:?}: {texts:?}");
    }
}

/// WPT `text-decoration-inset-007`: in a left-to-right line a decorating
/// box starting with a right-to-left run (`<u>جلدي brown</u>`, inset
/// `10px -10px`) draws one underline from 10px past its left edge to 10px
/// past its right edge, uninterrupted at the direction boundary.
#[test]
fn a_box_starting_with_a_right_to_left_run_keeps_one_underline() {
    let html = |inset: &str| format!("<div>the <u style='text-decoration-inset:{inset}'>\u{62c}\u{644}\u{62f}\u{64a} brown</u> fox</div>");
    let columns = |inset: &str| {
        let mut renderer = crate::renderer::Renderer::new();
        let mut doc = renderer.load_html_vp(&format!("<style>body{{margin:0;background:white}}\
            div{{font:20px/40px serif;color:transparent}}\
            u{{text-decoration:underline red;text-decoration-skip-ink:none}}</style>{}", html(inset)), 400.0, 200.0);
        let mut pixels = Pixmap::new(400, 200).unwrap();
        renderer.render(&mut doc, &mut pixels, 1.0);
        let red = |x: u32, y: u32| {
            let p = pixels.pixel(x, y).unwrap().demultiply();
            p.alpha() > 200 && p.red() > 200 && p.green() < 80
        };
        (0..400).filter(|&x| (0..40).any(|y| red(x, y))).collect::<Vec<u32>>()
    };
    // Transparent glyphs: the descenders of `جلدي` would hide the line.
    let (plain, inset) = (columns("0px"), columns("10px -10px"));
    let gaps: Vec<(u32, u32)> = inset.windows(2).filter(|pair| pair[1] > pair[0] + 1).map(|pair| (pair[0], pair[1])).collect();
    let ends = (inset.first().copied(), inset.last().copied());
    let expected = (plain.first().map(|x| x + 10), plain.last().map(|x| x + 10));
    let ok = gaps.is_empty() && ends.0.zip(expected.0).is_some_and(|(a, b)| a.abs_diff(b) <= 1)
        && ends.1.zip(expected.1).is_some_and(|(a, b)| a.abs_diff(b) <= 1);
    if !ok {
        let mut renderer = crate::renderer::Renderer::new();
        let doc = renderer.load_html(&format!("<style>div{{font:20px/40px serif}}u{{text-decoration:underline red}}</style>{}",
            html("10px -10px")), 400.0);
        let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 200.0);
        let texts: Vec<String> = list.commands.iter().filter_map(|command| match command {
            crate::renderer::display_list::PaintCmd::Text { text, x, decoration, .. } => Some(format!("{text:?}@{x} {:?}",
                decoration.layers.as_ref().map(|layers| layers.iter().map(|layer| layer.inset_trim).collect::<Vec<_>>()))),
            _ => None }).collect();
        panic!("gaps {gaps:?}, ends {ends:?} (expected {expected:?}): {texts:?}");
    }
}
