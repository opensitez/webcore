//! css-text-4 §8.1 `text-spacing-trim` at line edges. Chrome 155 with a
//! `halt` face (WPT's Noto subset; Hiragino Sans here), 20px, 72px lines:
//! `trim-start` sets every line's leading `（` half width, so
//! `（国国国（国国国<br>（国国国` fits four characters per line (WPT
//! `text-spacing-trim-start-002`); `space-first` does so on soft-wrapped
//! lines only and `normal` never. Every value but `space-all` halves a
//! closing `）` that would not fit otherwise (`allow-end`, WPT
//! `text-spacing-trim-end-001`), and `trim-both` always does.

use crate::Renderer;

fn load(body: &str) -> Option<(Renderer, crate::types::Document)> {
    let mut renderer = Renderer::new();
    let doc = renderer.load_html(&format!("<!doctype html><meta charset=utf-8><style>body{{margin:0;\
        font:20px 'Hiragino Sans'}}div{{width:72px}}.m{{width:max-content}}</style>\
        <div id=probe class=m style='text-spacing-trim:space-all'>国（</div>{body}"), 800.0);
    let probe = crate::dom::query_selector(&doc.root, "#probe").unwrap().layout.content_rect.w;
    if (probe - 40.0).abs() > 0.5 {
        eprintln!("Hiragino Sans is not installed; skipping");
        return None;
    }
    Some((renderer, doc))
}

fn lines(doc: &crate::types::Document, id: &str) -> Vec<(usize, f32)> {
    crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.line_cache.iter()
        .map(|line| (line.text_length / 3, (line.width * 10.0).round() / 10.0)).collect()
}

#[test]
fn line_start_trim_follows_text_spacing_trim_value() {
    let Some((_renderer, doc)) = load("<div id=ts style='text-spacing-trim:trim-start'>（国国国（国国国<br>（国国国</div>\
        <div id=n>（国国国（国国国<br>（国国国</div>\
        <div id=sf style='text-spacing-trim:space-first'>（国国（国国（国国<br>（国国</div>\
        <div id=n2>（国国（国国（国国</div>") else { return };
    assert_eq!(lines(&doc, "ts"), vec![(4, 70.0), (4, 70.0), (4, 70.0)]);
    assert_eq!(lines(&doc, "n")[0], (3, 60.0));
    // The first line and the line after the forced break keep full width.
    assert_eq!(lines(&doc, "sf"), vec![(3, 60.0), (3, 50.0), (3, 50.0), (3, 60.0)]);
    assert_eq!(lines(&doc, "n2"), vec![(3, 60.0), (3, 60.0), (3, 60.0)]);
}

#[test]
fn closing_punctuation_sets_half_width_only_to_fit_at_line_end() {
    let Some((_renderer, doc)) = load("<div id=n>国国国）国国国）</div>\
        <div id=s style='text-spacing-trim:space-all'>国国国）国国国）</div>\
        <div id=sp>国国<span>国</span>）</div>\
        <div id=w class=m>国国）</div><div id=wb class=m style='text-spacing-trim:trim-both'>（国国）</div>\
        <div id=ws class=m style='text-spacing-trim:trim-start'>（国国）</div>") else { return };
    assert_eq!(lines(&doc, "n"), vec![(4, 70.0), (4, 70.0)]);
    assert_eq!(lines(&doc, "s").len(), 3);
    // The closing bracket ends the paragraph and fits at half width.
    assert_eq!(lines(&doc, "sp"), vec![(4, 70.0)]);
    assert_eq!(lines(&doc, "w"), vec![(3, 60.0)]);
    let width = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.content_rect.w;
    assert!((width("wb") - 60.0).abs() < 0.5, "trim-both: {}", width("wb"));
    assert!((width("ws") - 70.0).abs() < 0.5, "trim-start: {}", width("ws"));
    assert_eq!(lines(&doc, "wb"), vec![(4, 60.0)]);
}
