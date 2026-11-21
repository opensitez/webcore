//! text r15: shaping groups across inline element boundaries (css-text-3
//! §7.3; the OG-text grouping design, step 1: non-ASCII boundaries).

use crate::renderer::display_list::PaintCmd;
use crate::Renderer;

fn texts(renderer: &Renderer) -> Vec<String> {
    renderer.retained_display_list().unwrap().commands.iter().filter_map(|command| match command {
        PaintCmd::Text { text, .. } => Some(text.replace('\u{200d}', "")),
        _ => None,
    }).collect()
}

fn paint(html: &str, select: Option<(usize, usize)>) -> (Renderer, crate::Document) {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(&format!("<!doctype html><meta charset=utf-8><style>\
        body{{margin:0;background:white}} #t{{font-size:40px}}</style>{html}"), 400.0, 200.0);
    if let Some((from, to)) = select {
        let id = doc.get_element_by_id("t").unwrap();
        doc.editor.set_caret_from_hit(id, from, false);
        doc.editor.set_caret_from_hit(id, to, true);
        doc.editor.caret_visible = false;
    }
    let mut pixels = tiny_skia::Pixmap::new(400, 200).unwrap();
    renderer.render(&mut doc, &mut pixels, 1.0);
    (renderer, doc)
}

/// `ع<span>ل</span>ا` draws as one text, so lam and alef form their
/// ligature across the span (WPT `shaping_lig-000`), and the line is as
/// wide as the whole word's.
#[test]
fn texts_across_a_plain_span_draw_as_one_shaping_group() {
    let (renderer, doc) = paint("<div id=t dir=rtl>\u{639}<span>\u{644}</span>\u{627}</div>\
        <div id=w dir=rtl style='font-size:40px'>\u{639}\u{644}\u{627}</div>", None);
    let texts = texts(&renderer);
    assert_eq!(texts.iter().filter(|text| text.as_str() == "\u{639}\u{644}\u{627}").count(), 2, "{texts:?}");
    let width = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().layout.line_cache[0].width;
    assert!((width("t") - width("w")).abs() < 0.5, "grouped {} vs whole {}", width("t"), width("w"));
}

/// Selection inside a group neither splits nor re-shapes it: the group
/// stays one text command and the selection rides on it.
#[test]
fn a_selection_inside_a_group_keeps_one_shaped_text() {
    let (renderer, _) = paint("<div id=t dir=rtl>\u{639}<span>\u{644}</span>\u{627}</div>", Some((2, 4)));
    let texts = texts(&renderer);
    assert_eq!(texts.iter().filter(|text| text.contains('\u{644}')).collect::<Vec<_>>(),
        vec!["\u{639}\u{644}\u{627}"], "{texts:?}");
}

/// A span that changes colour, or has padding, splits the group (css-text-3
/// §7.3 lets shaping break at padding, on the edge the text crosses; paint
/// draws one colour per text).
#[test]
fn formatting_changes_keep_runs_apart() {
    for style in ["color:red", "padding-left:4px", "padding-right:4px", "vertical-align:super", "background:yellow"] {
        let (renderer, _) = paint(&format!("<div id=t dir=rtl>\u{639}<span style='{style}'>\u{644}</span>\u{627}</div>"), None);
        let texts = texts(&renderer);
        assert!(!texts.iter().any(|text| text.as_str() == "\u{639}\u{644}\u{627}"), "{style}: {texts:?}");
    }
}

/// css-text-4 §8.5: CJK punctuation across a span keeps its own runs, so
/// text-spacing-trim still trims the pair (WPT `text-spacing-trim-span-001`).
#[test]
fn cjk_punctuation_across_a_span_is_not_grouped() {
    let (renderer, _) = paint("<div id=t>\u{56fd}\u{ff09}<span>\u{ff08}\u{56fd}</span></div>", None);
    let texts = texts(&renderer);
    assert!(!texts.iter().any(|text| text.contains("\u{ff09}\u{ff08}")), "{texts:?}");
}

/// Left-to-right non-ASCII text across a padded span keeps its runs and
/// the padding between them (the cursive far-side rule is for right-to-left
/// joining only).
#[test]
fn ltr_text_across_a_padded_span_keeps_its_gap() {
    for style in ["padding-left:10px", "padding-right:10px", "margin-left:10px", "border-left:3px solid"] {
        let (renderer, _) = paint(&format!("<div id=t>\u{e9}\u{e9}<span style='{style}'>\u{e9}\u{e9}</span>\u{e9}</div>"), None);
        let texts = texts(&renderer);
        assert!(texts.iter().any(|text| text.as_str() == "\u{e9}\u{e9}"), "{style}: {texts:?}");
        assert!(!texts.iter().any(|text| text.contains("\u{e9}\u{e9}\u{e9}")), "{style}: {texts:?}");
    }
}
