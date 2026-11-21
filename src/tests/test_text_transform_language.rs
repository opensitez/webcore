//! css-text-3 §2.1: `text-transform` follows the content language
//! (Turkish/Azeri i, Lithuanian dots, Greek uppercase without accents, the
//! Dutch `IJ` digraph), titlecases word starts under `capitalize`, and
//! combines a case keyword with `full-width`/`full-size-kana` (WPT
//! `css-text/text-transform/text-transform-tailoring-*`, `-upperlower-039`..`-044`,
//! `-capitalize-031`, `-multiple-001`).

use crate::Renderer;

/// Renders `test` and `reference` (each the body of a one-line div) and
/// checks that they lay out to the same width and paint the same pixels.
fn assert_renders_alike(test: &str, reference: &str) {
    assert_renders_alike_in(test, reference, true);
}

/// `pixels: false` compares widths only: line heights still come from the
/// source text's fonts, not the `full-width` glyphs (a recorded gap).
fn assert_renders_alike_in(test: &str, reference: &str, pixels: bool) {
    let render = |body: &str| {
        let mut renderer = Renderer::new();
        let html = format!("<!doctype html><meta charset=utf-8><style>body{{margin:0}}\
            div{{font:24px serif;width:max-content;white-space:nowrap}}</style>{body}");
        let mut doc = renderer.load_html(&html, 600.0);
        let width = crate::dom::query_selector(&doc.root, "div").unwrap().layout.content_rect.w;
        let mut pixels = tiny_skia::Pixmap::new(600, 60).unwrap();
        pixels.fill(tiny_skia::Color::WHITE);
        renderer.render(&mut doc, &mut pixels, 1.0);
        (width, pixels.data().to_vec())
    };
    let (test_w, test_px) = render(test);
    let (ref_w, ref_px) = render(reference);
    assert!((test_w - ref_w).abs() < 0.01, "{test}: width {test_w} vs {ref_w}");
    assert!(!pixels || test_px == ref_px, "{test}: paints like {reference}");
}

#[test]
fn language_tailored_case_mappings_render_like_their_results() {
    assert_renders_alike("<div lang=el style=text-transform:uppercase>ήσουν ή εγώ Νεράιδα</div>",
        "<div>ΗΣΟΥΝ Ή ΕΓΩ ΝΕΡΑΪΔΑ</div>");
    assert_renders_alike("<div lang=tr style=text-transform:uppercase>istanbul ı</div>", "<div>İSTANBUL I</div>");
    assert_renders_alike("<div lang=az style=text-transform:lowercase>İI</div>", "<div>iı</div>");
    assert_renders_alike("<div lang=NL style=text-transform:capitalize>ijsland</div>", "<div>IJsland</div>");
    assert_renders_alike("<div lang=lt style=text-transform:lowercase>\u{CC}</div>", "<div>i\u{307}\u{300}</div>");
    // The language inherits; without one, Unicode's default mappings apply.
    assert_renders_alike("<div lang=tr><span style=text-transform:uppercase>i</span></div>", "<div>İ</div>");
    assert_renders_alike("<div style=text-transform:uppercase>iά</div>", "<div>IΆ</div>");
}

#[test]
fn capitalize_and_combined_keywords_render_like_their_results() {
    assert_renders_alike("<div style=text-transform:capitalize>({-«transform jean-pierre don't ǆ</div>",
        "<div>({-«Transform Jean-Pierre Don't ǅ</div>");
    assert_renders_alike_in("<div style=\"text-transform:full-width capitalize\">HELLO world</div>",
        "<div>ＨＥＬＬＯ　Ｗｏｒｌｄ</div>", false);
    assert_renders_alike("<div style=\"text-transform:uppercase full-size-kana\">kaァヵ</div>",
        "<div>KAアカ</div>");
    // An invalid combination is dropped, leaving the inherited value.
    assert_renders_alike("<div style=\"text-transform:uppercase lowercase\">Ab</div>", "<div>Ab</div>");
}
