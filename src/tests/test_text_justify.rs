//! css-text-3 §7: `text-align: justify` spreads CJK text between its
//! characters. Expected positions are Chrome 154's on macOS.

const PAGE: &str = "<!doctype html><style>*{margin:0}body{font:20px sans-serif;background:white}p{width:205px;text-align:justify}</style>
    <p id=a>あいうえおかきくけこさしすせそたちつてと</p>
    <p id=c>あい、うえおかきくけこさしすせそたち</p>
    <p id=d style='text-justify:inter-word'>あいうえおかきくけこさしすせそたち</p>
    <p id=n style='text-justify:none'>あいうえおかきくけこさしすせそたち</p>
    <p id=e style='text-justify:inter-character'>abc def ghi jkl mno pqr stu</p>";

/// The first line's caret position before each of its first `count` characters.
fn starts(doc: &crate::types::Document, id: &str, count: usize) -> Vec<f32> {
    let node = doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap();
    let line = &node.layout.line_cache[0];
    let text = crate::layout::inline_layout::collect_flat_text(node);
    text[line.text_start..].char_indices().take(count)
        .map(|(offset, _)| line.x + line.text_x_offset + line.char_x[offset] - node.layout.content_rect.x)
        .collect()
}

#[test]
fn cjk_lines_justify_between_their_characters() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(PAGE, 400.0);
    // Chrome 154: ten 20px kana in 205px, 0.56px after each but the last
    // (こ at 185); fullwidth punctuation is an opportunity too.
    for id in ["a", "c"] {
        let xs = starts(&doc, id, 10);
        assert!((xs[1] - 20.56).abs() < 0.3 && (xs[9] - 185.0).abs() < 0.5, "#{id}: {xs:?}");
    }
    // `inter-word` and `none` leave the CJK gaps alone.
    for id in ["d", "n"] {
        let xs = starts(&doc, id, 10);
        assert!((xs[9] - 180.0).abs() < 0.5, "#{id}: {xs:?}");
    }
}

#[test]
fn inter_character_justification_spreads_latin_letters() {
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(PAGE, 400.0);
    let node = doc.get_box_by_id(doc.get_element_by_id("e").unwrap()).unwrap();
    let line = &node.layout.line_cache[0];
    assert!(line.extra_space_per_char > 0.0 && (line.width - 205.0).abs() < 0.5, "{line:?}");
    // Every letter gets the same extra, not just the spaces.
    let xs = starts(&doc, "e", 3);
    let natural = renderer.load_html("<!doctype html><style>*{margin:0}body{font:20px sans-serif}</style><p id=e>abc</p>", 400.0);
    let plain = starts(&natural, "e", 3);
    assert!((xs[2] - xs[1]) - (plain[2] - plain[1]) > 0.05, "{xs:?} vs {plain:?}");
}

#[test]
fn justified_cjk_paints_to_the_right_edge() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(PAGE, 400.0);
    let mut pm = tiny_skia::Pixmap::new(400, 160).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let rightmost_ink = |id: &str| {
        let p = doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
        (0..400u32).rev().find(|&x| (p.y as u32..p.y as u32 + 20).any(|y| {
            let px = pm.pixel(x, y).unwrap();
            (px.red() as u32 + px.green() as u32 + px.blue() as u32) / 3 < 160
        })).unwrap_or(0)
    };
    // こ's ink moves 5px right of the ragged line's.
    let (justified, ragged) = (rightmost_ink("a"), rightmost_ink("d"));
    assert!(justified >= ragged + 3, "justified {justified} vs ragged {ragged}");
}

#[test]
fn text_justify_parses_and_inherits() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><div id=a style='text-justify:inter-character'><b id=b></b></div>
        <i id=c style='text-justify:distribute'></i><i id=d style='text-justify:bogus'></i>", 400.0);
    for (id, value) in [("a", "inter-character"), ("b", "inter-character"), ("c", "inter-character"), ("d", "auto")] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.computed_style_property(node, "text-justify"), value, "#{id}");
    }
}
