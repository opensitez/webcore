//! text r6 (2026-11-20): letter-spacing at line ends (css-text-3 §8.2).

use crate::renderer::display_list::PaintCmd;

fn near(actual: f32, expected: f32, slack: f32) -> bool {
    (actual - expected).abs() <= slack
}

/// Lays out and paints `body`; returns the document root and the text
/// commands as (text, x).
fn paint(body: &str) -> (crate::frame::EngineFrame, Vec<(String, f32)>) {
    let mut renderer = Box::new(crate::Renderer::new());
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(&format!(
        "<!doctype html><html><body style='margin:0'>{body}</body></html>")), 800.0, 600.0);
    frame.engine.font_system = Some(&mut renderer.font_system as *mut _);
    frame.update_frame();
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &frame.doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "",
        frame.engine.font_system);
    let texts = list.commands.iter().filter_map(|cmd| match cmd {
        PaintCmd::Text { text, x, .. } => Some((text.clone(), *x)),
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

/// css-text-3 §8.2 (ED 2026-08-14): letter-spacing "is not applied at the
/// beginning or end of a line" (WPT `letter-spacing-end-of-line-001`,
/// `-200`, `-201`). Layout adds the spacing after each character, so the
/// last character of a line gives its spacing back: in max-content and
/// min-content, in line widths (alignment) and in the breaker's fit test.
/// Inside a line, spacing stays (`a<span>aa</span>a`: two gaps).
/// Chrome 157 keeps the trailing spacing; this is spec over Chrome.
#[test]
fn letter_spacing_is_not_applied_at_the_end_of_a_line() {
    let ls = "letter-spacing:10px";
    let (frame, texts) = paint(&format!("<div style='font:20px/1 monospace'>\
        <div id=ref style='float:left'>aaaa</div>\
        <div id=max style='float:left;clear:left;{ls}'>aa</div>\
        <div id=mid style='float:left;clear:left'>a<span style='{ls}'>aa</span>a</div>\
        <div id=min style='width:min-content;clear:left;{ls}'>aa bbb</div>\
        <div id=right style='width:300px;text-align:right;{ls}'>aa</div></div>"));
    let w = by_id(&frame.doc.root, "ref").layout.content_rect.w / 4.0;
    assert!(w > 5.0, "glyph width {w}");
    let width = |id: &str| by_id(&frame.doc.root, id).layout.content_rect.w;
    assert!(near(width("max"), 2.0 * w + 10.0, 0.5), "max-content {} for w {w}", width("max"));
    assert!(near(width("mid"), 4.0 * w + 20.0, 0.5), "mid-line spacing {} for w {w}", width("mid"));
    assert!(near(width("min"), 3.0 * w + 20.0, 0.5), "min-content {} for w {w}", width("min"));
    let right = by_id(&frame.doc.root, "right");
    let line = &right.layout.line_cache[0];
    assert!(near(line.width, 2.0 * w + 10.0, 0.5), "line width {} for w {w}", line.width);
    // The last painted `aa` is the right-aligned one.
    let (_, x) = texts.iter().rfind(|(text, _)| text == "aa").expect("painted aa");
    assert!(near(*x, right.layout.content_rect.x + 300.0 - (2.0 * w + 10.0), 0.5),
        "right-aligned aa paints at {x}, w {w}");

    // `aa aa` is 5 characters and 4 gaps wide: it fits on one line there,
    // and not a pixel narrower.
    for (extra, lines) in [(0.0, 1), (-1.0, 2)] {
        let body = format!("<div style='font:20px/1 monospace'><div id=fit style='width:{}px;{ls}'>aa aa</div></div>",
            5.0 * w + 40.0 + extra);
        let (frame, _) = paint(&body);
        assert_eq!(by_id(&frame.doc.root, "fit").layout.line_cache.len(), lines, "{body}");
    }

    // A preserved newline ends its line as a `<br>` does: its zero-advance
    // byte item is not the line's last character (WPT
    // `letter-spacing-end-of-line-002`, `white-space-letter-spacing-001`).
    let (frame, _) = paint(&format!("<div style='font:20px/1 monospace;{ls}'>\
        <div id=br style='float:left'>a b<br>c</div>\
        <div id=pre style='float:left;clear:left;white-space:pre-wrap'>a b\nc</div>\
        <div id=line style='float:left;clear:left;white-space:pre-line'>a b\nc</div>\
        <div id=span style='float:left;clear:left;white-space:pre-wrap'><span>a b</span><span>\n</span></div>\
        <div id=plain style='float:left;clear:left;white-space:pre-wrap;letter-spacing:0'>ab<span style='{ls}'>\n</span></div></div>"));
    for id in ["br", "pre", "line", "span"] {
        let node = by_id(&frame.doc.root, id);
        assert!(near(node.layout.content_rect.w, 3.0 * w + 20.0, 0.5), "{id}: {} for w {w}", node.layout.content_rect.w);
        assert!(near(node.layout.line_cache[0].width, 3.0 * w + 20.0, 0.5), "{id}: line {}", node.layout.line_cache[0].width);
        let lines = if id == "span" { 1 } else { 2 };
        assert_eq!(node.layout.line_cache.len(), lines, "{id}: `a b` stays on its line");
    }
    let plain = by_id(&frame.doc.root, "plain");
    assert!(near(plain.layout.content_rect.w, 2.0 * w, 0.5), "plain: {} for w {w}", plain.layout.content_rect.w);
    assert_eq!(plain.layout.line_cache.len(), 1, "plain wraps");
}

/// css-text-3 §5.1: a `nowrap` block's own boundaries offer no soft wrap
/// opportunity, but a descendant whose `white-space` wraps breaks at its
/// own (WPT `white-space-pre-031`..`-035`, `white-space-wrap-after-nowrap-001`;
/// Chrome 157 alike). The line stepper used to treat a `nowrap` block as
/// one unbreakable line, and its children's boundaries as wrapping.
#[test]
fn a_nowrap_block_wraps_inside_descendants_that_wrap() {
    let block = "font:20px/1 monospace;width:10ch;white-space:nowrap";
    let ib = "<span style='display:inline-block;width:8ch;height:1px'></span>";
    let (frame, _) = paint(&format!("<div id=normal style='{block}'>12345<span style='white-space:normal'> 67890</span></div>\
        <div id=pre style='{block};white-space:pre'>Lorem ips<span style='white-space:normal'>um. Dolo</span>r</div>\
        <div id=space style='{block}'><span style='white-space:normal'><span style='white-space:nowrap'>12345</span> </span>67890</div>\
        <div id=plain style='{block}'>12345 67890</div>\
        <div id=atomics style='{block}'><span style='white-space:normal'>x</span>{ib}{ib}</div>"));
    for (id, lines) in [("normal", 2), ("pre", 2), ("space", 2), ("plain", 1), ("atomics", 1)] {
        let node = by_id(&frame.doc.root, id);
        assert_eq!(node.layout.line_cache.len(), lines, "{id}: {:?}",
            node.layout.line_cache.iter().map(|line| (line.text_start, line.text_length)).collect::<Vec<_>>());
    }
}

/// css-text-3 §8.2 puts letter-spacing on both sides of a character, so a
/// ruby annotation centres on its base's characters, not on them plus the
/// spacing after the last (WPT `letter-spacing-212`). Layout adds the
/// spacing after each character (`EdgeTrim::Tracking`), so the centring
/// leaves that last amount out.
#[test]
fn a_ruby_annotation_centres_on_its_letter_spaced_base() {
    // A base ending the line has its last tracking trimmed already.
    for tail in ["x", ""] {
    let (frame, _) = paint(&format!("<div style='font:20px/1 monospace;letter-spacing:20px;margin-top:40px'>\
        <ruby><span id=a>A</span><rt id=ra>a</rt><span id=b>BB</span><rt id=rb>b</rt></ruby>{tail}</div>"));
    let a = by_id(&frame.doc.root, "a").layout.content_rect;
    // One monospace glyph: A's box less its tracking (never at a line end).
    let glyph = a.w - 20.0;
    assert!(glyph > 5.0 && glyph < 20.0, "glyph {glyph}");
    for (base, annotation, letters) in [("a", "ra", 1.0), ("b", "rb", 2.0)] {
        let base = by_id(&frame.doc.root, base).layout.content_rect;
        let rt = by_id(&frame.doc.root, annotation).layout.content_rect;
        let glyphs = letters * glyph + (letters - 1.0) * 20.0;
        let centre = base.x + glyphs / 2.0;
        assert!(near(rt.x + rt.w / 2.0, centre, 1.0), "{annotation}: centre {} for base glyphs {}..{}",
            rt.x + rt.w / 2.0, base.x, base.x + glyphs);
    }
    }
}
