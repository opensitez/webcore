//! text r11 (2026-11-21): textarea text through the inline engine.

/// Typing cost in a large textarea (condition 2 of the textarea design):
/// 200 single-character inserts into a 100 KB / 2,000-line textarea, each
/// followed by a frame. Run alone, at load < 6:
/// `$(cat target/BUILDLOOP_BIN) --ignored --exact tests::test_text_r11::textarea_typing_timing_100kb --nocapture`
#[test]
#[ignore = "timing: run alone at low load"]
fn textarea_typing_timing_100kb() {
    use crate::dom::HtmlEventType;
    let line = "The quick brown fox jumps over the lazy dog again"; // 49 chars + \n = 50 bytes
    let value: String = (0..2000).map(|_| format!("{line}\n")).collect();
    assert_eq!(value.len(), 100_000);
    let doc = crate::parse_html(&format!(
        "<body style='margin:0'><textarea id=t style='width:400px;height:300px;font:16px/20px sans-serif'>{value}</textarea></body>"));
    let id = doc.get_element_by_id("t").unwrap();
    let mut view = crate::browser_view::BrowserView::new(800.0, 600.0, crate::loading::PageLoadOptions::default());
    view.attach_document(crate::browser::BrowserDocument::new(doc));
    let mut target = tiny_skia::Pixmap::new(800, 600).unwrap();
    // Focus by clicking into the first line; the caret lands there, so every
    // insert shifts all 2,000 lines below it.
    for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
        view.handle_mouse_button(kind, 30.0, 8.0, 0);
    }
    view.paint_into(&mut target, 0, 0, 1.0);
    let timing = || textarea_lines::CALL_TIMING.with(|timing| timing.get());
    let timing_before = timing();
    let (mut key_time, mut paint_time) = (0.0f64, 0.0f64);
    let start = std::time::Instant::now();
    for index in 0..200u32 {
        let ch = (b'a' + (index % 26) as u8) as char;
        let key_start = std::time::Instant::now();
        view.handle_key(HtmlEventType::KeyDown, ch.to_ascii_uppercase() as u32, Some(ch), false, false, false, false);
        let paint_start = std::time::Instant::now();
        key_time += (paint_start - key_start).as_secs_f64();
        view.paint_into(&mut target, 0, 0, 1.0);
        paint_time += paint_start.elapsed().as_secs_f64();
    }
    let elapsed = start.elapsed();
    let timing_after = timing();
    eprintln!("TEXTAREA_BREAKDOWN per keystroke: key {:.2} ms, frame {:.2} ms; textarea_lines {:.1} calls, {:.2} ms; paint_pieces {:.2} ms",
        key_time * 5.0, paint_time * 5.0, (timing_after.0 - timing_before.0) as f64 / 200.0,
        (timing_after.1 - timing_before.1) * 5.0, (timing_after.2 - timing_before.2) * 5.0);
    let doc = view.document().unwrap();
    let node = doc.get_node(id).unwrap();
    assert_eq!(crate::types::input_value(node).chars().count(), 100_200);
    eprintln!("TEXTAREA_TIMING 200 inserts: total {:.1} ms, {:.2} ms/keystroke, load {}",
        elapsed.as_secs_f64() * 1000.0, elapsed.as_secs_f64() * 1000.0 / 200.0,
        std::process::Command::new("sysctl").args(["-n", "vm.loadavg"]).output()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string()).unwrap_or_default());
}

use crate::renderer::display_list_replay::textarea_lines;

fn textarea_typography(width: f32, extra: impl FnOnce(&mut crate::renderer::display_list::TextareaLayout))
    -> crate::renderer::display_list::PlaceholderTypography {
    let mut typography = crate::renderer::display_list_builder::control_typography(
        &crate::ComputedStyle::default(), 16.0, 16.0);
    typography.font_family = "monospace".into();
    typography.font_size = 20.0;
    typography.normal_line_height = false;
    typography.line_height = 20.0;
    let mut layout = crate::renderer::display_list::TextareaLayout { width, ..Default::default() };
    extra(&mut layout);
    typography.layout = Some(Box::new(layout));
    typography
}

/// Condition 4 of the textarea design: a live 2,000-line textarea stays in
/// the paragraph cache across frames, and an edit re-lays out only the
/// paragraph it touched (condition 2).
#[test]
fn live_textarea_paragraphs_stay_resident_and_edits_relayout_one_paragraph() {
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    let typography = textarea_typography(400.0, |_| {});
    let line = "The quick brown fox jumps over the lazy dog again";
    let mut value: String = (0..2000).map(|index| format!("{line} {index}\n")).collect();
    let count = || textarea_lines::PARAGRAPH_LAYOUTS.with(|count| count.get());
    let before = count();
    let lines = textarea_lines::textarea_lines(&mut fonts, &value, &typography, 20.0);
    assert_eq!(lines.paragraphs.len(), 2001);
    drop(lines);
    assert_eq!(count() - before, 2001, "first frame lays out every paragraph");
    // Ten frames of paint, caret and extent: nothing re-laid out.
    for _ in 0..10 {
        let lines = textarea_lines::textarea_lines(&mut fonts, &value, &typography, 20.0);
        let _ = lines.extent(20.0);
        let _ = lines.caret(50_000);
    }
    assert_eq!(count() - before, 2001, "a live textarea stays resident across frames");
    // Typing into line 1000: one paragraph per keystroke.
    let at = value.match_indices('\n').nth(999).unwrap().0;
    let line_top = textarea_lines::textarea_lines(&mut fonts, &value, &typography, 20.0).caret(at).1;
    assert!(line_top >= 999.0 * 20.0);
    for (index, ch) in "hello".chars().enumerate() {
        value.insert(at + index, ch);
        let lines = textarea_lines::textarea_lines(&mut fonts, &value, &typography, 20.0);
        let (_, y) = lines.caret(at + index + 1);
        assert!(y == line_top || y == line_top + 20.0, "caret stays in the edited paragraph: {y} vs {line_top}");
    }
    assert_eq!(count() - before, 2001 + 5);
    assert!(textarea_lines::TEXTAREA_PARAGRAPH_CACHE_BYTES >= 16 << 20);
}

/// css-text-3 §4.1.3 / §6.1 in a textarea: preserved trailing spaces hang
/// (`normal`), `break-spaces` wraps them, and start/end follow direction
/// (WPT `trailing-space-and-text-alignment-*`, `textarea-break-spaces-001`).
#[test]
fn textarea_lines_follow_white_space_and_alignment() {
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    // Ahem-free check with monospace advances: measure one character.
    let probe = textarea_typography(1000.0, |_| {});
    let ch = textarea_lines::textarea_lines(&mut fonts, "X", &probe, 20.0).extent(20.0).0;
    assert!(ch > 0.0);
    // white-space: normal, end alignment: "XXX   X" in 4ch wraps as "XXX" / "X",
    // the collapsed space hangs, so "XXX" ends at the right edge.
    for (align, rtl, expect_right) in [
        (crate::types::TextAlign::End, false, true),
        (crate::types::TextAlign::Start, true, true),
        (crate::types::TextAlign::Start, false, false),
        (crate::types::TextAlign::Right, false, true),
    ] {
        let typography = textarea_typography(ch * 4.0, |layout| {
            layout.white_space = crate::types::WhiteSpace::Normal;
            layout.text_align = align;
            if rtl { layout.direction = crate::types::Direction::RTL; }
        });
        let lines = textarea_lines::textarea_lines(&mut fonts, "XXX   X", &typography, 20.0);
        let first = &lines.paragraphs[0].layout.lines[0];
        assert_eq!(lines.paragraphs[0].layout.lines.len(), 2, "{align:?} rtl={rtl}");
        let pieces = lines.paint_pieces(true, None);
        let x = pieces[0].1;
        let expected = if expect_right { ch } else { 0.0 };
        assert!((x - expected).abs() < 0.5, "{align:?} rtl={rtl}: first word at {x}, line {first:?}");
    }
    // break-spaces: preserved spaces take room and wrap.
    let typography = textarea_typography(ch * 4.0, |layout| {
        layout.white_space = crate::types::WhiteSpace::BreakSpaces;
    });
    let lines = textarea_lines::textarea_lines(&mut fonts, " XX  XX", &typography, 20.0);
    assert_eq!(lines.paragraphs[0].layout.lines.len(), 2);
}

/// Condition 3: caret round trips. Up/down keep the goal x across a short
/// line, hit testing inverts the caret, a bidi value maps back, and the
/// caret past the last line goes to the end.
#[test]
fn textarea_caret_round_trips() {
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    let typography = textarea_typography(400.0, |_| {});
    let text = "abcdefghij\nab\nabcdefghij";
    let lines = textarea_lines::textarea_lines(&mut fonts, text, &typography, 20.0);
    let (goal, y0) = lines.caret(8);
    assert_eq!(y0, 0.0);
    let down = lines.vertical(8, goal, true).unwrap();
    assert_eq!(down, 13, "clamped to the end of the short line");
    let down2 = lines.vertical(down, goal, true).unwrap();
    assert_eq!(down2, 14 + 8, "goal x survives the short line");
    assert_eq!(lines.vertical(down2, goal, true), Some(text.len()));
    assert_eq!(lines.vertical(3, goal, false), Some(0));
    for byte in [0, 5, 10, 11, 13, 14, 20, text.len()] {
        let (x, y) = lines.caret(byte);
        assert_eq!(lines.hit(x + 0.1, y + 10.0), byte, "hit inverts caret at {byte}");
    }
    // Bidi: every caret offset of a mixed value hits back to itself or to
    // the visually equivalent boundary, and stays on the line.
    let bidi = "abc \u{05d0}\u{05d1}\u{05d2} def";
    let lines = textarea_lines::textarea_lines(&mut fonts, bidi, &typography, 20.0);
    for (byte, _) in bidi.char_indices() {
        let (x, y) = lines.caret(byte);
        assert_eq!(y, 0.0);
        let hit = lines.hit(x, y + 10.0);
        assert_eq!(lines.caret(hit).0.round(), x.round(), "bidi caret {byte} -> {hit}");
    }
    // A soft-wrapped value: the caret at the wrap starts the next line.
    let narrow = textarea_typography(120.0, |_| {});
    let lines = textarea_lines::textarea_lines(&mut fonts, "alpha beta gamma", &narrow, 20.0);
    let second = &lines.paragraphs[0].layout.lines[1];
    let (x, y) = lines.caret(second.text_start);
    assert_eq!(y, 20.0);
    assert!(x < 1.0);
    let selection = lines.selection(0..16);
    assert!(selection.len() >= 2);
}

/// Condition 3 through the real key path: up/down in a textarea move by
/// visual line with a sticky goal x; Home/End stay on the logical line;
/// word moves are unaffected; the scroll extent covers the wrapped lines.
#[test]
fn textarea_key_navigation_and_scroll_use_inline_lines() {
    use crate::dom::HtmlEventType;
    let doc = crate::parse_html(
        "<body style='margin:0'><textarea id=t style='width:120px;height:40px;padding:0;border:0;font:20px/20px monospace'>alpha beta gamma delta\nab\nalpha beta</textarea></body>");
    let id = doc.get_element_by_id("t").unwrap();
    let mut view = crate::browser_view::BrowserView::new(400.0, 200.0, crate::loading::PageLoadOptions::default());
    view.attach_document(crate::browser::BrowserDocument::new(doc));
    let mut target = tiny_skia::Pixmap::new(400, 200).unwrap();
    view.paint_into(&mut target, 0, 0, 1.0);
    for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
        view.handle_mouse_button(kind, 2.0, 5.0, 0);
    }
    let cursor = |view: &crate::browser_view::BrowserView| view.document().unwrap().get_node(id).unwrap().input_cursor;
    assert_eq!(cursor(&view), 0);
    {
        let doc = view.document().unwrap();
        let node = doc.get_node(id).unwrap();
        assert!(node.layout.scroll_height >= 100.0, "wrapped extent {:?}", node.layout.scroll_height);
    }
    // Down: "alpha " | "beta " | ... each a visual line.
    view.handle_key(HtmlEventType::KeyDown, 40, None, false, false, false, false);
    assert_eq!(cursor(&view), 6, "down to the second visual line");
    view.handle_key(HtmlEventType::KeyDown, 35, None, false, false, false, false);
    assert_eq!(cursor(&view), 22, "End: end of the logical line");
    view.handle_key(HtmlEventType::KeyDown, 36, None, false, false, false, false);
    assert_eq!(cursor(&view), 0, "Home: start of the logical line");
    // Word moves (Option+arrow on macOS, Ctrl+arrow elsewhere): to the end
    // of each word, back to its start, across the soft wraps.
    let mac = crate::types::CaretKeyPlatform::current() == crate::types::CaretKeyPlatform::Mac;
    let word = |view: &mut crate::browser_view::BrowserView, key| {
        view.handle_key(HtmlEventType::KeyDown, key, None, !mac, false, mac, false);
    };
    word(&mut view, 39);
    assert_eq!(cursor(&view), 5, "word right: end of alpha");
    word(&mut view, 39);
    assert_eq!(cursor(&view), 10, "word right: end of beta");
    word(&mut view, 37);
    assert_eq!(cursor(&view), 6, "word left: start of beta");
    view.handle_key(HtmlEventType::KeyDown, 36, None, false, false, false, false);
    view.paint_into(&mut target, 0, 0, 1.0);
    // Down to the bottom reveals the caret by scrolling.
    for _ in 0..6 {
        view.handle_key(HtmlEventType::KeyDown, 40, None, false, false, false, false);
        view.paint_into(&mut target, 0, 0, 1.0);
    }
    let doc = view.document().unwrap();
    let node = doc.get_node(id).unwrap();
    assert!(node.layout.scroll_top > 0.0, "caret reveal scrolls");
}

/// Loads `body` with Ahem (10px); returns the painted texts (text, x, y).
fn ahem_texts(body: &str) -> Vec<(String, f32, f32)> {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf")).expect("WPT Ahem");
    let mut renderer = Box::new(crate::Renderer::from_font_system(fonts));
    let doc = renderer.load_html_with_base(&format!("<!doctype html><meta charset=utf-8><style>\
        body {{ margin: 0 }} div {{ font: 10px/1 Ahem }}</style>{body}"), "https://example.test/", 800.0, 600.0);
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "",
        Some(&mut renderer.font_system as *mut _));
    list.commands.iter().filter_map(|cmd| match cmd {
        crate::renderer::display_list::PaintCmd::Text { text, x, y, .. } => Some((text.clone(), *x, *y)),
        _ => None,
    }).collect()
}

fn text_x(texts: &[(String, f32, f32)], needle: &str) -> f32 {
    texts.iter().find(|(text, _, _)| text.trim() == needle)
        .unwrap_or_else(|| panic!("{needle} in {texts:?}")).1
}

/// css-text-3 §4.1.2 phase II: a line start removes the collapsible spaces
/// inside a bordered inline box that opens it, so the letter sits right
/// after the border (WPT `line-edge-white-space-collapse-002` rows N, Q, S).
#[test]
fn line_start_removes_spaces_after_an_opening_border() {
    let texts = ahem_texts("<style>span span { border-left: 30px solid green }</style>\
        <div><span>   <span>  </span>  K</span></div>\
        <div><span><span>  </span>  N</span></div>\
        <div><span><span>  </span> Q</span></div>\
        <div><span><span>  </span>S</span></div>");
    for letter in ["K", "N", "Q", "S"] {
        assert!((text_x(&texts, letter) - 30.0).abs() < 0.5, "{letter}: {texts:?}");
    }
}

/// css-text-3 §4.1.3 / §8.2: pre-wrap spaces before a forced break hang
/// conditionally; other space separators before them hang only when they
/// all hang, and spaces followed by an unconditionally hanging separator
/// hang unconditionally (WPT `hanging-whitespace-002/003.tentative`).
#[test]
fn conditional_and_unconditional_hanging_spaces_before_a_break() {
    let texts = ahem_texts("<style>.r { width: 4ch; text-align: right } .p { white-space: pre-wrap }</style>\
        <div class=r>A<span class=p>  </span>&#x3000;<br>B</div>\
        <div class=r>CC&#x3000;&#x3000;<span class=p>  </span><br>D</div>\
        <div class=r>E&#x3000;&#x3000;<span class=p>  </span><br>F</div>");
    // `A  ␣<br>`: everything hangs, A is flush right.
    assert!((text_x(&texts, "A") - 30.0).abs() < 0.5, "{texts:?}");
    // CC + two U+3000 fill the line; the spaces overflow and hang, so the
    // separators hang too: CC flush right.
    assert!((text_x(&texts, "CC") - 20.0).abs() < 0.5, "{texts:?}");
    // E + two U+3000 leave room for one space: it fits, so nothing before
    // it hangs and E starts the line.
    assert!(text_x(&texts, "E").abs() < 0.5, "{texts:?}");
}

/// Diagnostic for WPT `trailing-space-and-text-alignment-*`: the textarea's
/// box and line pieces (prints; run with --nocapture).
#[test]
#[ignore = "diagnostic"]
fn textarea_trailing_space_alignment_pieces() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf")).expect("WPT Ahem");
    let mut renderer = Box::new(crate::Renderer::from_font_system(fonts));
    let mut doc = renderer.load_html_with_base("<!doctype html><style>textarea { margin: initial; padding: initial; \
        border: initial; resize: initial; overflow-wrap: initial; height: 100px; font: 40px/1 Ahem; \
        border: 1px solid black; overflow-y: hidden; overflow-x: auto; width: 3ch; white-space: normal }</style>\
        <textarea style='text-align:left'>XXX   X</textarea> <textarea style='text-align:center'>XXX   X</textarea> \
        <textarea style='text-align:left'>XXX   X</textarea> <textarea style='text-align:left'>XXX   X</textarea>",
        "https://example.test/", 800.0, 600.0);
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "",
        Some(&mut renderer.font_system as *mut _));
    for cmd in &list.commands {
        if let crate::renderer::display_list::PaintCmd::FormElement { rect, value, value_typography, .. } = cmd {
            let typography = value_typography.as_deref().unwrap();
            let lines = textarea_lines::textarea_lines(&mut renderer.font_system, value, typography,
                typography.line_height);
            eprintln!("RECT {rect:?} layout {:?}", typography.layout.as_ref().map(|layout| (layout.width, layout.text_align)));
            eprintln!("PIECES {:?}", lines.paint_pieces(true, None));
        }
    }
    for cmd in &list.commands {
        if let crate::renderer::display_list::PaintCmd::Text { text, x, .. } = cmd {
            eprintln!("TEXT_CMD {text:?} x {x}");
        }
    }
    let mut pixmap = tiny_skia::Pixmap::new(800, 600).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    for left in [9usize, 135, 262, 388] {
        let row: Vec<u8> = (left - 2..left + 3).map(|x| pixmap.pixel(x as u32, 20).unwrap().red()).collect();
        eprintln!("PIXELS at {left}: {row:?}");
    }
}

/// Paint culls a textarea's lines to its own box: a textarea far below the
/// first viewport, scrolled to, still paints its text, with and without the
/// textarea scrolled inside.
#[test]
fn scrolled_to_textarea_below_the_fold_paints_its_lines() {
    let value: String = (0..40).map(|index| format!("line {index} ███████\n")).collect();
    let doc = crate::parse_html(&format!(
        "<body style='margin:0'><div style='height:1500px'></div>\
         <textarea id=t style='width:300px;height:100px;padding:0;border:0;font:16px/20px monospace;color:black;background:white'>{value}</textarea>\
         <div style='height:1500px'></div></body>"));
    let mut view = crate::browser_view::BrowserView::new(400.0, 200.0, crate::loading::PageLoadOptions::default());
    view.attach_document(crate::browser::BrowserDocument::new(doc));
    let mut target = tiny_skia::Pixmap::new(400, 200).unwrap();
    view.paint_into(&mut target, 0, 0, 1.0);
    view.scroll_to(0.0, 1450.0);
    let dark = |target: &tiny_skia::Pixmap| (0..300u32).flat_map(|x| (50..150u32).map(move |y| (x, y)))
        .filter(|&(x, y)| target.pixel(x, y).is_some_and(|pixel| pixel.red() < 100)).count();
    target.fill(tiny_skia::Color::WHITE);
    view.paint_into(&mut target, 0, 0, 1.0);
    assert!(view.scroll_y() > 1000.0, "scrolled: {}", view.scroll_y());
    assert!(dark(&target) > 500, "textarea text painted below the fold: {}", dark(&target));
    // Scrolled inside too: the lines further down paint.
    view.handle_mouse_button(crate::dom::HtmlEventType::MouseMove, 100.0, 100.0, 0);
    view.handle_wheel(0.0, 300.0);
    target.fill(tiny_skia::Color::WHITE);
    view.paint_into(&mut target, 0, 0, 1.0);
    assert!(dark(&target) > 500, "inner-scrolled textarea text painted: {}", dark(&target));
}
