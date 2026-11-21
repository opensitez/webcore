//! text r12: platform caret keys, text-fit leftovers, textarea alignment.

use crate::dom::HtmlEventType;
use crate::types::{platform_caret_key, CaretKeyPlatform};

#[test]
fn mac_caret_keys_follow_the_macos_text_system() {
    let mac = CaretKeyPlatform::Mac;
    // Cmd+Left/Right: line start/end, not a word move.
    assert_eq!(platform_caret_key(mac, 37, false, false, true), (36, false));
    assert_eq!(platform_caret_key(mac, 39, false, false, true), (35, false));
    // Cmd+Up/Down: document start/end.
    assert_eq!(platform_caret_key(mac, 38, false, false, true), (36, true));
    assert_eq!(platform_caret_key(mac, 40, false, false, true), (35, true));
    // Option+Left/Right: word.
    assert_eq!(platform_caret_key(mac, 37, false, true, false), (37, true));
    assert_eq!(platform_caret_key(mac, 39, false, true, false), (39, true));
    // Ctrl+Left/Right is a system shortcut on macOS, never a word move.
    assert_eq!(platform_caret_key(mac, 39, true, false, false), (39, false));
    // Cmd is the shortcut modifier: Cmd+A selects all.
    assert_eq!(platform_caret_key(mac, 65, false, false, true), (65, true));
}

#[test]
fn other_platform_caret_keys_use_ctrl_for_words() {
    let other = CaretKeyPlatform::Other;
    assert_eq!(platform_caret_key(other, 37, true, false, false), (37, true));
    assert_eq!(platform_caret_key(other, 39, true, false, false), (39, true));
    // Meta (Super/Windows key) and Alt do not make arrows word moves.
    assert_eq!(platform_caret_key(other, 39, false, false, true), (39, false));
    assert_eq!(platform_caret_key(other, 39, false, true, false), (39, false));
    // Home/End: line; Ctrl+Home/End: document.
    assert_eq!(platform_caret_key(other, 36, false, false, false), (36, false));
    assert_eq!(platform_caret_key(other, 35, true, false, false), (35, true));
    assert_eq!(platform_caret_key(other, 65, true, false, false), (65, true));
}

/// The current platform's line, document and word keys in a textarea.
#[test]
fn textarea_platform_line_document_and_word_keys() {
    let doc = crate::parse_html(
        "<body style='margin:0'><textarea id=t style='width:300px;height:80px;font:16px monospace'>alpha beta\ngamma delta\nend</textarea></body>");
    let id = doc.get_element_by_id("t").unwrap();
    let mut view = crate::browser_view::BrowserView::new(400.0, 200.0, crate::loading::PageLoadOptions::default());
    view.attach_document(crate::browser::BrowserDocument::new(doc));
    let mut target = tiny_skia::Pixmap::new(400, 200).unwrap();
    view.paint_into(&mut target, 0, 0, 1.0);
    for kind in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
        view.handle_mouse_button(kind, 4.0, 6.0, 0);
    }
    let cursor = |view: &crate::browser_view::BrowserView| view.document().unwrap().get_node(id).unwrap().input_cursor;
    assert_eq!(cursor(&view), 0);
    let key = |view: &mut crate::browser_view::BrowserView, code, ctrl, alt, meta| {
        view.handle_key(HtmlEventType::KeyDown, code, None, ctrl, false, alt, meta);
    };
    // Down one line (plain), to "gamma delta" (offset 11).
    key(&mut view, 40, false, false, false);
    assert_eq!(cursor(&view), 11);
    if CaretKeyPlatform::current() == CaretKeyPlatform::Mac {
        key(&mut view, 39, false, false, true);
        assert_eq!(cursor(&view), 22, "Cmd+Right: end of the line");
        key(&mut view, 37, false, false, true);
        assert_eq!(cursor(&view), 11, "Cmd+Left: start of the line");
        key(&mut view, 39, false, true, false);
        assert_eq!(cursor(&view), 16, "Option+Right: end of gamma");
        key(&mut view, 39, true, false, false);
        assert_eq!(cursor(&view), 17, "Ctrl+Right on macOS: one character");
        key(&mut view, 40, false, false, true);
        assert_eq!(cursor(&view), 26, "Cmd+Down: end of the document");
        key(&mut view, 38, false, false, true);
        assert_eq!(cursor(&view), 0, "Cmd+Up: start of the document");
    } else {
        key(&mut view, 35, false, false, false);
        assert_eq!(cursor(&view), 22, "End: end of the line");
        key(&mut view, 36, false, false, false);
        assert_eq!(cursor(&view), 11, "Home: start of the line");
        key(&mut view, 39, true, false, false);
        assert_eq!(cursor(&view), 16, "Ctrl+Right: end of gamma");
        key(&mut view, 39, false, false, true);
        assert_eq!(cursor(&view), 17, "Meta+Right: one character");
        key(&mut view, 35, true, false, false);
        assert_eq!(cursor(&view), 26, "Ctrl+End: end of the document");
        key(&mut view, 36, true, false, false);
        assert_eq!(cursor(&view), 0, "Ctrl+Home: start of the document");
    }
}

/// Loads `html` with Ahem; returns the display list.
fn ahem_list(html: &str) -> crate::renderer::display_list::DisplayList {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf")).expect("WPT Ahem");
    let mut renderer = Box::new(crate::Renderer::from_font_system(fonts));
    let doc = renderer.load_html_with_base(&format!("<!doctype html><meta charset=utf-8><style>\
        body {{ margin: 0 }}</style>{html}"), "https://example.test/", 800.0, 600.0);
    if let Some(id) = doc.get_element_by_id("d") {
        for line in &doc.get_node(id).unwrap().layout.line_cache {
            eprintln!("LINE y {} h {} asc {} desc {} text {}..+{}", line.y, line.height, line.ascent,
                line.descent, line.text_start, line.text_length);
        }
        for run in &doc.get_node(id).unwrap().layout.inline_runs {
            eprintln!("RUN {}..+{} metrics {:?} used {}", run.text_offset, run.length, run.metrics,
                run.used_font_size(crate::types::ComputedStyle::INITIAL_FONT_SIZE_PX, 16.0));
        }
    }
    crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "",
        Some(&mut renderer.font_system as *mut _))
}

/// Diagnostic: the text commands of a `text-fit: grow per-line-all` block
/// with a decoration (prints; run with --nocapture).
#[test]
#[ignore = "diagnostic"]
fn text_fit_decoration_commands() {
    for html in [
        "<div style='font:20px/2 Ahem;width:160px;text-fit:grow per-line-all;white-space:pre;text-decoration:overline lime;text-decoration-skip-ink:none'>ÉpÉp\npÉpÉpÉpÉ</div>",
        "<div style='font:20px/2 Ahem;width:160px;text-fit:grow consistent;white-space:pre;text-decoration:overline lime;text-decoration-thickness:4px'>ÉpÉ\npÉpÉ</div>",
        "<div style='font:10px/1 Ahem;width:92px;text-fit:grow consistent;white-space:pre'>AAA<span style='font-size:0.6em;vertical-align:2px'>B</span>C</div>",
        "<div id=d style='width:120px;font:20px/2 Ahem;white-space:pre;text-box:trim-both cap text;text-fit:grow consistent'>a b\nbc\ndef\n</div>",
        "<div id=d style='font:20px/1 Ahem;width:160px;white-space:pre;text-emphasis:\"e\" blue;text-fit:grow per-line-all'>ÉpÉp\npÉpÉpÉpÉ</div>",
        "<div id=d style='font:20px/1 Ahem;width:160px;white-space:pre;text-emphasis:\"e\" blue'><span style='font-size:40px'>ÉpÉp</span>\npÉpÉpÉpÉ</div>",
    ] {
        eprintln!("== {html}");
        for cmd in &ahem_list(html).commands {
            if let crate::renderer::display_list::PaintCmd::Text { text, x, y, font_size, line_height, decoration, .. } = cmd {
                eprintln!("TEXT {text:?} x {x} y {y} size {font_size} lh {line_height} thick {} src {:?} layers {:?}",
                    decoration.thickness, decoration.thickness_source,
                    decoration.layers.as_ref().map(|layers| layers.iter().map(|l| (l.thickness, l.overline)).collect::<Vec<_>>()));
            } else {
                eprintln!("CMD {}", format!("{cmd:?}").chars().take(160).collect::<String>());
            }
        }
    }
}

/// Diagnostic: the div reference of WPT `trailing-space-and-text-alignment-*`:
/// its clips, text origins and edge pixels, to compare with
/// `test_text_r11::textarea_trailing_space_alignment_pieces`.
#[test]
#[ignore = "diagnostic"]
fn div_trailing_space_alignment_reference_pieces() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf")).expect("WPT Ahem");
    let mut renderer = Box::new(crate::Renderer::from_font_system(fonts));
    let mut doc = renderer.load_html_with_base("<!doctype html><style>div { display: inline-block; width: 3ch; \
        height: 100px; font: 40px/1 Ahem; border: 1px solid black; box-sizing: content-box; overflow-y: hidden; \
        overflow-x: auto }</style><div style='text-align:left'>XXX&#10;X</div> <div style='text-align:center'>XXX&#10;X</div> \
        <div style='text-align:left'>XXX&#10;X</div> <div style='text-align:left'>XXX&#10;X</div>",
        "https://example.test/", 800.0, 600.0);
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "",
        Some(&mut renderer.font_system as *mut _));
    for cmd in &list.commands {
        match cmd {
            crate::renderer::display_list::PaintCmd::Text { text, x, .. } => eprintln!("TEXT_CMD {text:?} x {x}"),
            crate::renderer::display_list::PaintCmd::PushClip { rect, .. } => eprintln!("CLIP {rect:?}"),
            _ => {}
        }
    }
    let mut pixmap = tiny_skia::Pixmap::new(800, 600).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    for left in [9usize, 135, 262, 388] {
        let row: Vec<u8> = (left - 2..left + 3).map(|x| pixmap.pixel(x as u32, 20).unwrap().red()).collect();
        eprintln!("PIXELS at {left}: {row:?}");
    }
}

/// (text, x, y, font size, decoration thickness) of each painted text.
fn ahem_texts(html: &str) -> Vec<(String, f32, f32, f32, f32)> {
    ahem_list(html).commands.iter().filter_map(|cmd| match cmd {
        crate::renderer::display_list::PaintCmd::Text { text, x, y, font_size, decoration, .. } =>
            Some((text.clone(), *x, *y, *font_size, decoration.thickness)),
        _ => None,
    }).collect()
}

/// css-text-5 §3 scales the used font size only: a length
/// `vertical-align` keeps its value on a fitted line, a percentage of the
/// scaled line height scales (WPT css-text `text-fit/vertical-align`).
#[test]
fn text_fit_keeps_length_vertical_align_unscaled() {
    for (fit, reference) in [("2px", "2px"), ("0.2em", "0.1em"), ("20%", "20%")] {
        let fitted = ahem_texts(&format!("<div style='font:10px/1 Ahem;width:92px;text-fit:grow consistent;\
            white-space:pre'>AAA<span style='font-size:0.6em;vertical-align:{fit}'>B</span>C</div>"));
        let expected = ahem_texts(&format!("<div style='font:20px/1 Ahem;width:92px;white-space:pre'>\
            AAA<span style='font-size:0.6em;vertical-align:{reference}'>B</span>C</div>"));
        let b = |texts: &[(String, f32, f32, f32, f32)]| texts.iter().find(|t| t.0 == "B")
            .map(|t| (t.1, t.2, t.3)).unwrap();
        let (got, want) = (b(&fitted), b(&expected));
        assert!((got.1 - want.1).abs() < 0.01 && (got.2 - want.2).abs() < 0.01,
            "vertical-align {fit}: fitted {got:?}, reference {want:?}");
    }
}

/// A preserved segment break is a forced line break, not a character: the
/// line's decoration stops before it (css-text-3 §4.1.2, §5.1).
#[test]
fn preserved_newline_is_not_decorated() {
    let texts = ahem_texts("<div style='font:20px/1 Ahem;white-space:pre;text-decoration:underline'>ab\ncd</div>");
    assert_eq!(texts.first().map(|t| t.0.as_str()), Some("ab"), "{texts:?}");
    // Undecorated text keeps drawing the break as before.
    let plain = ahem_texts("<div style='font:20px/1 Ahem;white-space:pre'>ab\ncd</div>");
    assert_eq!(plain.first().map(|t| t.0.as_str()), Some("ab "), "{plain:?}");
}

/// On a fitted line an `auto` decoration thickness follows the used font
/// size; an authored length keeps its value (WPT css-text
/// `text-fit/text-decoration-thickness`).
#[test]
fn text_fit_scales_auto_decoration_thickness_only() {
    let auto = ahem_texts("<div style='font:20px/2 Ahem;width:160px;text-fit:grow per-line-all;white-space:pre;\
        text-decoration:overline'>ÉpÉp\npÉpÉpÉpÉ</div>");
    assert_eq!(auto[0].3, 40.0, "{auto:?}");
    assert!((auto[0].4 - 40.0 / 12.0).abs() < 0.01, "fitted auto thickness: {auto:?}");
    assert!((auto[1].4 - 20.0 / 12.0).abs() < 0.01, "unfitted line: {auto:?}");
    let fixed = ahem_texts("<div style='font:20px/2 Ahem;width:160px;text-fit:grow consistent;white-space:pre;\
        text-decoration:overline;text-decoration-thickness:4px'>ÉpÉ\npÉpÉ</div>");
    assert!(fixed.iter().all(|t| t.4 == 4.0), "{fixed:?}");
}
