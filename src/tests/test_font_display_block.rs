//! css-fonts-4 §4.9: text whose first family is a face in its `font-display`
//! block period paints with an invisible fallback; layout keeps the fallback
//! metrics. Block-period bookkeeping is tested in `layout/mod.rs`
//! (`font_display_block_periods_hide_first_family_text_until_they_end`).

use crate::renderer::display_list::PaintCmd;

fn painted_texts(renderer: &mut crate::Renderer, doc: &crate::Document) -> Vec<String> {
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &doc.root, 300.0, 120.0, 0.0, 0.0, doc.hovered_box, 0, &Default::default(), "",
        Some(&mut renderer.font_system as *mut _));
    list.commands.into_iter().filter_map(|command| match command {
        PaintCmd::Text { text, .. } => Some(text),
        _ => None,
    }).collect()
}

#[test]
fn blocked_family_text_paints_invisibly_with_fallback_geometry() {
    let mut renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
    let html = r#"<!doctype html><style>body{margin:0;font:16px sans-serif}</style>
        <div id=a style="font-family:'Late Webfont', sans-serif">hidden<span style="background:#0f0">span</span></div>
        <div id=b>shown</div>"#;
    let mut doc = renderer.load_html(html, 300.0);
    renderer.layout_engine().layout(&mut doc, 300.0);
    let width = |doc: &crate::Document| doc.get_element_by_id("a").and_then(|id| doc.get_node(id)).unwrap().layout.line_cache[0].width;
    let before = width(&doc);
    let key = &mut renderer.font_system as *mut cosmic_text::FontSystem as usize;
    let later = std::time::Instant::now() + std::time::Duration::from_secs(60);
    crate::fonts::font_display::publish(key, vec![("late webfont".into(), vec![
        crate::fonts::font_display::PublishedFace { weight: None, style: fontdb::Style::Normal,
            stretch: fontdb::Stretch::Normal, ranges: None, until: Some(later) }])]);
    let texts = painted_texts(&mut renderer, &doc);
    assert!(texts.iter().any(|text| text.contains("shown")), "{texts:?}");
    assert!(!texts.iter().any(|text| text.contains("hidden") || text.contains("span")), "{texts:?}");
    // Inline backgrounds still paint, and line geometry is the fallback's.
    renderer.layout_engine().layout(&mut doc, 300.0);
    assert_eq!(width(&doc), before);
    crate::fonts::font_display::publish(key, Vec::new());
    let texts = painted_texts(&mut renderer, &doc);
    assert!(texts.iter().any(|text| text.contains("hidden")), "the period's end shows the fallback: {texts:?}");
}
