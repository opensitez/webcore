//! css-text-3 §4.1: control characters (Cc) other than tab, line feed,
//! carriage return and form feed render as a visible glyph (WPT
//! `css-text/white-space/control-chars-*`). The system faces map the C0
//! controls to empty glyphs and the shaper breaks the line at U+0085, so
//! layout and paint both substitute U+FFFD.

use crate::Renderer;

#[test]
fn control_characters_take_width_ink_and_one_line() {
    // U+0001 is left out: generated content uses it as its counter placeholder.
    for code in ["2", "8", "B", "1F", "7F", "85"] {
        let mut renderer = Renderer::new();
        let html = format!("<!doctype html><meta charset=utf-8><style>body{{margin:0}}\
            div{{font:40px sans-serif;width:max-content}}#c::after{{content:'[\\{code:0>4}]'}}</style>\
            <div id=e>[]</div><div id=c></div>");
        let mut doc = renderer.load_html(&html, 400.0);
        let node = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.content_rect;
        let (empty, control) = (node("e"), node("c"));
        assert!(control.w > empty.w + 10.0, "U+{code}: {} vs {}", control.w, empty.w);
        assert!((control.h - empty.h).abs() < 0.5, "U+{code} stays on one line: {} vs {}", control.h, empty.h);
        let mut pixels = tiny_skia::Pixmap::new(400, 120).unwrap();
        pixels.fill(tiny_skia::Color::WHITE);
        renderer.render(&mut doc, &mut pixels, 1.0);
        // Ink between the brackets of the second line.
        let (top, bottom) = (control.y as u32 + 4, (control.y + control.h) as u32 - 4);
        let (left, right) = (empty.w as u32 / 2 + 6, (control.w - empty.w / 2.0) as u32 - 4);
        let inked = (top..bottom).any(|y| (left..right).any(|x| pixels.pixel(x, y).is_some_and(|p| p.red() < 128)));
        assert!(inked, "U+{code} paints a glyph");
    }
}

/// The line and paragraph separators U+2028 and U+2029 render as a space
/// and force no break (WPT css-fonts `separators`; Chrome 156). CSS does
/// not count them as white space, so a `<p>` holding `V&#x2028;O` is as
/// wide as `V O` and one line tall.
#[test]
fn line_and_paragraph_separators_render_as_a_space() {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html("<!doctype html><meta charset=utf-8><style>body{margin:0}\
        div{font:30px sans-serif;width:max-content}</style>\
        <div id=s>V O</div><div id=l>V&#x2028;O</div><div id=p>V&#x2029;O</div><div id=n>VO</div>", 400.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.content_rect;
    let (space, line, para, none) = (rect("s"), rect("l"), rect("p"), rect("n"));
    assert!(space.w > none.w + 3.0, "a space has width: {} vs {}", space.w, none.w);
    assert!((line.w - space.w).abs() < 0.01, "U+2028 is a space wide: {} vs {}", line.w, space.w);
    assert!((para.w - space.w).abs() < 0.01, "U+2029 is a space wide: {} vs {}", para.w, space.w);
    assert!((line.h - space.h).abs() < 0.01 && (para.h - space.h).abs() < 0.01,
        "no forced break: {} / {} vs {}", line.h, para.h, space.h);
}
