//! text r14: cursive joining across inline boxes in layout carets.

use crate::renderer::display_list::PaintCmd;

/// css-text-3 §7.3: `ع<span>ع</span>ع` shapes as `ععع`, so its carets and
/// bidi visual segment take the joined forms' advances, and paint places
/// the three pieces where the whole word would be (WPT `shaping-000`).
#[test]
fn cursive_pieces_across_a_span_take_the_joined_carets() {
    let mut renderer = Box::new(crate::Renderer::new());
    let doc = renderer.load_html_with_base("<!doctype html><meta charset=utf-8><style>\
        body { margin: 0 } div { font-size: 40px; width: 300px }</style>\
        <div id=a dir=rtl>\u{639}<span>\u{639}</span>\u{639}</div>\
        <div id=b dir=rtl>\u{639}\u{639}\u{639}</div>", "https://example.test/", 800.0, 600.0);
    let line = |id: &str| {
        let node = doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap();
        node.layout.line_cache[0].clone()
    };
    let (a, b) = (line("a"), line("b"));
    let visual = |line: &crate::types::LayoutLine| line.visual_segments.iter().map(|segment| segment.width).sum::<f32>();
    assert!((visual(&a) - visual(&b)).abs() < 0.5, "joined visual width {} vs whole word {}: carets {:?} vs {:?}", visual(&a), visual(&b), a.char_x, b.char_x);
    assert!((visual(&a) - a.width).abs() < 0.5, "carets {} agree with the line's items {}", visual(&a), a.width);
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &doc.root, 800.0, 600.0, 0.0, 0.0, 0, 0, &std::collections::HashSet::new(), "",
        Some(&mut renderer.font_system as *mut _));
    let mut pieces: Vec<(f32, f32)> = Vec::new();
    for cmd in &list.commands {
        if let PaintCmd::Text { text, x, y, .. } = cmd && text.contains('\u{639}') { pieces.push((*x, *y)); }
    }
    let top = pieces.iter().map(|piece| piece.1).fold(f32::INFINITY, f32::min);
    let split: Vec<f32> = pieces.iter().filter(|piece| piece.1 == top).map(|piece| piece.0).collect();
    let whole: Vec<f32> = pieces.iter().filter(|piece| piece.1 != top).map(|piece| piece.0).collect();
    // One shaping group since text r15 (css-text-3 §7.3).
    assert_eq!((split.len(), whole.len()), (1, 1), "{pieces:?}");
    let left = split.iter().copied().fold(f32::INFINITY, f32::min);
    assert!((left - whole[0]).abs() < 0.5, "the split word starts where the whole one does: {pieces:?}");
}

/// Mongolian and Adlam letters join (ArabicShaping.txt), so their pieces
/// across inline boxes take joined forms (WPT `shaping-023`..`-025`).
#[test]
fn mongolian_and_adlam_letters_are_dual_joining() {
    use crate::layout::text::{joining_type, Joining};
    assert_eq!(joining_type('\u{1828}'), Joining::Dual);
    assert_eq!(joining_type('\u{1e900}'), Joining::Dual);
    assert_eq!(joining_type('\u{180b}'), Joining::Transparent);
    assert_eq!(joining_type('\u{180a}'), Joining::Causing);
    assert_eq!(joining_type('\u{1880}'), Joining::None);
}
