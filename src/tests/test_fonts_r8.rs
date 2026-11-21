//! fonts r8 (2026-11-20): synthesized small capitals take Unicode's full
//! uppercase mapping (`SpecialCasing.txt`), so `ß` becomes `SS` and `ﬁ`
//! becomes `FI` and letter-spacing falls between the new letters (WPT
//! `small-caps-letter-spacing-001/002`). The shaped text may then differ in
//! length from the source; glyph clusters map back through
//! `fonts::SourceOffsets`, in layout and in paint's partial-visibility
//! projection. The WPT fonts must be present: a missing one fails the test.

use crate::Renderer;
use crate::dom::highlight_registry::{Highlight, HighlightRange};
use crate::dom::range::RangeState;

fn wpt_font_url(file: &str) -> Option<String> {
    use base64::Engine;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts").join(file);
    let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    Some(format!("data:font/ttf;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

fn load(html: &str) -> (Renderer, crate::types::Document) {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 800.0);
    super::harness::finish_pending_document_fonts(&mut renderer, &mut doc, 800.0);
    (renderer, doc)
}

fn width(doc: &crate::types::Document, selector: &str) -> f32 {
    doc.get_bounding_client_rect(doc.query_selector(selector).unwrap()).unwrap().w
}

/// WPT `small-caps-letter-spacing-001` and `-002`: `Straße` lays out as
/// `Strasse` and `Oﬃce ﬁles` as `Office files` under synthesized small caps
/// with letter-spacing. Before, `ß`, `ﬃ` and `ﬁ` (no one-character uppercase
/// form) stayed full-size lowercase glyphs.
#[test]
fn synthesized_small_caps_expand_sharp_s_and_ligatures_with_letter_spacing() {
    let (Some(ahem), Some(lato)) = (wpt_font_url("Ahem.ttf"), wpt_font_url("Lato-Medium.ttf")) else { return };
    let html = format!("<!doctype html><style>body{{margin:0}}\
        @font-face{{font-family:A;src:url({ahem})}} @font-face{{font-family:L;src:url({lato})}}\
        span{{font-variant:small-caps}} .a{{font:25px A;letter-spacing:.5em}}\
        .l{{font:24px L, sans-serif;letter-spacing:1em}}</style>\
        <p class=a><span id=t1>Straße</span></p><p class=a><span id=r1>Strasse</span></p>\
        <p class=l><span id=t2>O&#xfb03;ce &#xfb01;les</span></p><p class=l><span id=r2>Office files</span></p>\
        <p class=l><span id=t3>&#xfb03;</span></p><p class=l><span id=r3>ffi</span></p>\
        <p class=l><span id=t4>&#xfb03;x</span></p><p class=l><span id=r4>ffix</span></p>\
        <div class=l style=display:inline-block id=t5><span>&#xfb03;</span></div><br>\
        <div class=l style=display:inline-block id=r5><span>ffi</span></div>");
    let (_renderer, doc) = load(&html);
    let (t1, r1) = (width(&doc, "#t1"), width(&doc, "#r1"));
    assert!((t1 - r1).abs() < 0.01, "Straße {t1} vs Strasse {r1}");
    // S 25 + TRASSE 6 × 17.5, plus 12.5 after each letter but the last
    // (the line-end spacing is trimmed).
    assert!((r1 - 205.0).abs() < 0.01, "Strasse {r1}");
    // The span's fragment (caret positions) and the line items (here the
    // inline-block's shrink-to-fit width) both give `FFI` three spacings.
    for (t, r) in [("#t3", "#r3"), ("#t4", "#r4"), ("#t5", "#r5")] {
        let (t_w, r_w) = (width(&doc, t), width(&doc, r));
        assert!((t_w - r_w).abs() < 0.01, "{t} {t_w} vs {r} {r_w}");
    }
    let (t2, r2) = (width(&doc, "#t2"), width(&doc, "#r2"));
    assert!((t2 - r2).abs() < 0.01, "Oﬃce ﬁles {t2} vs Office files {r2}");
}

/// A highlight over the source `ß` paints both synthesized `S` glyphs, and
/// only them: paint maps the expanded text's glyph clusters back to the
/// source character (`ShapedTextVisibility` with the caps offsets), and the
/// `e` after it keeps its own colour.
#[test]
fn a_highlight_over_sharp_s_covers_both_synthesized_capitals() {
    let Some(ahem) = wpt_font_url("Ahem.ttf") else { return };
    let html = format!("<!doctype html><style>body{{margin:0;background:white}}\
        @font-face{{font-family:A;src:url({ahem})}}\
        #t{{font:20px/20px A;color:black;font-variant:small-caps;letter-spacing:10px}}\
        ::highlight(hl){{color:rgb(0,0,255)}}</style><div id=t>Xße</div>");
    let (mut renderer, mut doc) = load(&html);
    let text = doc.child_nodes(doc.get_element_by_id("t").unwrap())[0];
    // UTF-16 offsets: `ß` is the second code unit.
    doc.highlights.set("hl", Highlight::new(vec![HighlightRange::Static(RangeState {
        start_container: text, start_offset: 1, end_container: text, end_offset: 2 })]));
    let mut pixmap = tiny_skia::Pixmap::new(200, 20).unwrap();
    doc.editor.caret_visible = false;
    renderer.render(&mut doc, &mut pixmap, 1.0);
    let blue = |x: u32, y: u32| pixmap.pixel(x, y).is_some_and(|p| {
        let p = p.demultiply();
        p.blue() > 150 && p.red() < 100 && p.green() < 100
    });
    // Columns holding blue ink, as runs: X 0..30, S 30..54, S 54..78, E 78..
    let columns: Vec<u32> = (0..200).filter(|&x| (0..20).any(|y| blue(x, y))).collect();
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for x in columns {
        match runs.last_mut() {
            Some(run) if run.1 + 1 == x => run.1 = x,
            _ => runs.push((x, x)),
        }
    }
    assert_eq!(runs.len(), 2, "two blue capitals, apart by the letter-spacing: {runs:?}");
    assert!(runs.iter().all(|&(a, b)| (13..=15).contains(&(b - a + 1))), "14px glyphs: {runs:?}");
    assert!(runs[0].0 >= 29 && runs[0].0 <= 31, "the first S follows X and its spacing: {runs:?}");
    assert!(runs[1].0 >= 53 && runs[1].0 <= 55, "the second S: {runs:?}");
}

fn render(html: &str) -> tiny_skia::Pixmap {
    let (mut renderer, mut doc) = load(html);
    let mut pixmap = tiny_skia::Pixmap::new(400, 60).unwrap();
    pixmap.fill(tiny_skia::Color::WHITE);
    doc.editor.caret_visible = false;
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

/// css-fonts-4 §7.1: `font-variation-settings: 'wght' 600.7` sets the axis
/// of a variable face and leaves `font-weight` at 400, so a static face
/// that draws the characters the web font lacks is not synthetically bold.
/// WPT `font-variation-settings-descriptor-04`: the subset Roboto Extremo
/// has only `e`, `t` and `x`, the rest fall back; the descriptor and the
/// property must draw alike. Paint asked for synthesis with the used weight
/// (600), so the property's fallback letters were emboldened.
#[test]
fn the_property_wght_does_not_embolden_fallback_faces() {
    use base64::Engine;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("data/wpt/wpt/css/css-fonts/support/fonts/RobotoExtremo-VF.subset.ttf");
    let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let url = format!("data:font/ttf;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
    let settings = "'wdth' 125, 'opsz' 144, 'wght' 600.7";
    let page = |face: &str, property: &str| format!("<!doctype html><style>body{{margin:0}}\
        @font-face{{font-family:R;src:url({url});{face}}} p{{margin:0;font:20px R;{property}}}</style><p>Filler Text</p>");
    let descriptor = render(&page(&format!("font-variation-settings:{settings}"), ""));
    let property = render(&page("", &format!("font-variation-settings:{settings}")));
    let plain = render(&page("", ""));
    let differing = |a: &tiny_skia::Pixmap, b: &tiny_skia::Pixmap|
        a.pixels().iter().zip(b.pixels()).filter(|(x, y)| x != y).count();
    assert!(differing(&descriptor, &plain) > 0, "the descriptor's settings apply");
    assert_eq!(differing(&descriptor, &property), 0, "descriptor and property draw alike");
}

/// WPT `variable-gpos-m2b`: `font-variation-settings: "VM2B" 500/1000`
/// moves the mark anchor of `variabletest_box`'s combining box (a GPOS
/// variation delta), so `M̻` at those settings draws as the reference's
/// fixed-anchor `N̻` and `O̻`. The shaper took its instance from `wght`
/// alone, so the mark stayed at the default anchor (`face_variants`
/// `requested_axes_as_weight`).
#[test]
fn gpos_anchor_deltas_follow_a_non_weight_axis() {
    let Some(page) = variation_page("variations/resources/variabletest_box.ttf", "font:100px/120px V") else { return };
    let test = render_wide(&page("<div><span style='font-variation-settings:\"VM2B\" 0'>M&#x33B;</span> \
        <span style='font-variation-settings:\"VM2B\" 500'>M&#x33B;</span> \
        <span style='font-variation-settings:\"VM2B\" 1000'>M&#x33B;</span></div>"));
    let reference = render_wide(&page("<div>M&#x33B; N&#x33B; O&#x33B;</div>"));
    let differing = test.pixels().iter().zip(reference.pixels()).filter(|(a, b)| a != b).count();
    assert_eq!(differing, 0, "marks at the varied anchors");
}

/// A page with `resources/<file>` (css-fonts `variations`) as family `V`.
fn variation_page(file: &str, style: &str) -> Option<impl Fn(&str) -> String> {
    use base64::Engine;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("data/wpt/wpt/css/css-fonts").join(file);
    let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let url = format!("data:font/ttf;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
    let style = style.to_owned();
    Some(move |body: &str| format!("<!doctype html><style>body{{margin:0}}\
        @font-face{{font-family:V;src:url({url})}} div{{margin:0;{style}}}</style>{body}"))
}

fn render_wide(html: &str) -> tiny_skia::Pixmap {
    let (mut renderer, mut doc) = load(html);
    let mut pixmap = tiny_skia::Pixmap::new(500, 600).unwrap();
    pixmap.fill(tiny_skia::Color::WHITE);
    doc.editor.caret_visible = false;
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

/// WPT `variable-gpos-avar2`: an `avar` 2 store drives `XKRN`/`YKRN` from
/// `CKRN`, and GPOS kerns the second cross by them. A variant baked for
/// `CKRN` pins the coupled axes too, so `CKRN` alone draws as the
/// reference's explicit `XKRN`/`YKRN` (and not as the unkerned pair).
#[test]
fn avar2_coupled_axes_reach_gpos_kerning() {
    let Some(page) = variation_page("resources/avar2_kern_test.ttf", "font:50px/115px V") else { return };
    let pair = |settings: &str| format!("<div style=\"font-variation-settings:{settings}\">&#x2316;&#x2316;</div>");
    // As in the WPT file, an unvaried pair comes first.
    let test = render_wide(&page(&(pair("normal") + &pair("'CKRN' 0.666667") + &pair("'CKRN' 1.0"))));
    let reference = render_wide(&page(&(pair("'XKRN' 0, 'YKRN' 0") + &pair("'XKRN' 0.5, 'YKRN' 0.866025")
        + &pair("'XKRN' 1.0, 'YKRN' 1.0"))));
    let plain = render_wide(&page(&(pair("normal") + &pair("normal") + &pair("normal"))));
    let differing = |a: &tiny_skia::Pixmap, b: &tiny_skia::Pixmap|
        a.pixels().iter().zip(b.pixels()).filter(|(x, y)| x != y).count();
    assert!(differing(&reference, &plain) > 0, "the reference kerns");
    assert_eq!(differing(&test, &reference), 0, "CKRN kerns as XKRN/YKRN");
}
