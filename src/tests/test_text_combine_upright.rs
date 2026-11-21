//! `text-combine-upright: all` (css-writing-modes-4 §9.1): combined text in
//! a vertical line is one upright composition in a 1em cell.

use crate::renderer::display_list::PaintCmd;

fn rect(doc: &crate::types::Document, id: &str) -> crate::types::Rect {
    doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap()
}

const STYLE: &str = "<!doctype html><style>*{margin:0}
    div{position:absolute;top:0;writing-mode:vertical-rl;font:20px/1 sans-serif;height:300px}
    .c{text-combine-upright:all}</style>";

#[test]
fn combined_text_takes_a_one_em_cell_of_the_vertical_line() {
    // §9.1.2: the composition advances 1em along the line, whatever its
    // text's width, and letter-spacing does not widen it (WPT
    // `text-combine-upright-letter-spacing-001`).
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(&format!("{STYLE}
        <div style='left:0'>a<span id=c class=c>12345</span><span id=after>b</span></div>
        <div style='left:100px'>a<span id=s class=c style='letter-spacing:5px'>12</span><span id=after2>b</span></div>
        <div style='left:200px'>a<span id=n>12345</span></div>"), 400.0);
    let (combined, after, plain) = (rect(&doc, "c"), rect(&doc, "after"), rect(&doc, "n"));
    assert!((combined.h - 20.0).abs() < 0.5, "1em cell: {combined:?}");
    assert!((after.y - combined.bottom()).abs() < 0.5, "next text follows the cell: {combined:?} {after:?}");
    assert!(plain.h > 40.0, "uncombined digits advance by their widths: {plain:?}");
    let spaced = rect(&doc, "s");
    assert!((spaced.h - 20.0).abs() < 0.5, "letter-spacing ignored: {spaced:?}");
}

#[test]
fn combined_text_does_not_break_and_has_no_effect_in_sideways_or_horizontal_modes() {
    // WPT `text-combine-upright-break-inside-001`: no break inside "X X"
    // even where the column is full. Sideways modes and horizontal text
    // ignore the property (`text-combine-upright-sideways-001`).
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(&format!("{STYLE}
        <div style='left:0;height:30px'>X<span id=c class=c>X X</span></div>
        <div style='left:100px;writing-mode:sideways-rl'><span id=s class=c>12345</span></div>
        <div style='left:200px;writing-mode:horizontal-tb'><span id=h class=c>12345</span></div>"), 400.0);
    let combined = rect(&doc, "c");
    // It moves to the next column whole: one 1em piece, one content area wide.
    assert!((combined.h - 20.0).abs() < 0.5 && combined.w <= 24.0, "one cell on one line: {combined:?}");
    assert!(rect(&doc, "s").h > 40.0, "sideways: {:?}", rect(&doc, "s"));
    assert!(rect(&doc, "h").w > 40.0, "horizontal: {:?}", rect(&doc, "h"));
}

#[test]
fn combined_composition_is_painted_upright_and_compressed_into_its_cell() {
    // §9.1.3: the composition stands upright (a quarter turn back inside
    // the turned line) and, wider than 1em, is scaled to fit; leading and
    // trailing white space is not part of it (WPT
    // `tcy-white-space-processing-001`).
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(&format!("{STYLE}
        <div style='left:0'>a<span class=c> 12345 </span>b</div>"), 400.0);
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 300.0);
    let at = list.commands.iter().position(|command|
        matches!(command, PaintCmd::Text { text, .. } if text == "12345")).expect("composition drawn as one run");
    let PaintCmd::Text { letter_spacing, .. } = &list.commands[at] else { unreachable!() };
    assert_eq!(*letter_spacing, 0.0);
    // Pushed just before it: the turn back, then the horizontal compression.
    let transforms: Vec<[f32; 6]> = list.commands[..at].iter().rev().take(2).filter_map(|command| match command {
        PaintCmd::PushTransform { transform, .. } => Some(*transform), _ => None }).collect();
    assert_eq!(transforms.len(), 2, "{:?}", &list.commands[at.saturating_sub(3)..=at]);
    let (scale, turn) = (transforms[0], transforms[1]);
    assert!(scale[0] > 0.0 && scale[0] < 0.75 && scale[3] == 1.0, "compressed: {scale:?}");
    assert_eq!((turn[0], turn[1], turn[2], turn[3]), (0.0, -1.0, 1.0, 0.0), "turned upright: {turn:?}");
}

#[test]
fn a_combined_composition_sets_full_width_characters_half_width() {
    // §9.1.3: a composition of more than one character takes the
    // non-full-width forms of its full-width characters (the reverse of
    // `text-transform: full-width`) before width variants and compression
    // (WPT `text-combine-upright-compression-006`/`-006a`); a single
    // full-width character keeps its form.
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(&format!("{STYLE}
        <div style='left:0'>a<span class=c>０１</span>b</div>
        <div style='left:100px'>a<span class=c style='text-transform:full-width'>23</span>b</div>
        <div style='left:200px'>a<span class=c>４</span>b</div>"), 400.0);
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 300.0);
    let texts: Vec<&str> = list.commands.iter().filter_map(|command| match command {
        PaintCmd::Text { text, .. } => Some(text.as_str()), _ => None }).collect();
    assert!(texts.contains(&"01") && !texts.contains(&"０１"), "full-width digits combine half-width: {texts:?}");
    assert!(texts.contains(&"23"), "text-transform: full-width is reversed in the composition: {texts:?}");
    assert!(texts.contains(&"４"), "a lone full-width character keeps its form: {texts:?}");
    assert_eq!(crate::css::case_mapping::half_width_char('\u{3000}'), ' ');
    assert_eq!(crate::css::case_mapping::half_width_char('\u{FFE5}'), '\u{A5}');
    assert_eq!(crate::css::case_mapping::half_width_char('あ'), 'あ');
}

#[test]
fn a_preserved_newline_inside_combined_text_does_not_break_the_line() {
    // §9.1.2: combined text is one unbreakable 1em unit, including a
    // `white-space: pre` newline inside it (WPT
    // `text-combine-upright-break-inside-001a`: "X\nX" stays one cell on
    // the line, between the text before and after it).
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(&format!("{STYLE}
        <div style='left:100px'><span id=before>XXXXX</span><span id=c class=c style='white-space:pre'>X\nX</span><span id=after>XXXXX</span></div>"), 400.0);
    let (before, combined, after) = (rect(&doc, "before"), rect(&doc, "c"), rect(&doc, "after"));
    assert!((combined.h - 20.0).abs() < 0.5, "one 1em cell: {combined:?}");
    assert!((combined.y - before.bottom()).abs() < 0.5 && (after.y - combined.bottom()).abs() < 0.5
        && (before.x - after.x).abs() < 0.5, "one column: {before:?} {combined:?} {after:?}");
    let list = crate::renderer::display_list_builder::build_display_list(&doc.root, 400.0, 300.0);
    assert!(list.commands.iter().any(|command| matches!(command, PaintCmd::Text { text, .. } if text == "X X")),
        "the composition sets the newline as a space");
}
