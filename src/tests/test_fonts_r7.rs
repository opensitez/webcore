//! fonts r7 (2026-11-20): a face's descent is a depth below the baseline
//! whatever its descender's sign (`fonts::em_line_metrics`), and
//! `line-height: normal` unites the listed `@font-face` faces that draw a
//! text (CSS2 `visudet/line-height-205`) without growing content areas
//! (`visudet/content-height-004`). Skipped when the WPT checkout is missing.

use crate::Renderer;

fn wpt_font_bytes(file: &str) -> Option<Vec<u8>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts").join(file);
    let font = std::fs::read(&path).ok();
    if font.is_none() { eprintln!("{} is missing; skipping", path.display()); }
    font
}

fn data_url(bytes: &[u8]) -> String {
    use base64::Engine;
    format!("data:font/woff;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// Ahem with its hhea descender stored as +200 (typo -300, win 500).
fn ahem_with_positive_descender() -> Option<Vec<u8>> {
    let mut font = wpt_font_bytes("Ahem.ttf")?;
    let be16 = |data: &[u8], at: usize| u16::from_be_bytes([data[at], data[at + 1]]) as usize;
    let be32 = |data: &[u8], at: usize| u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) as usize;
    for table in 0..be16(&font, 4) {
        let record = 12 + 16 * table;
        let offset = be32(&font, record + 8);
        match &font[record..record + 4] {
            b"hhea" => font[offset + 6..offset + 8].copy_from_slice(&200i16.to_be_bytes()),
            b"OS/2" => {
                font[offset + 70..offset + 72].copy_from_slice(&(-300i16).to_be_bytes());
                font[offset + 76..offset + 78].copy_from_slice(&500u16.to_be_bytes());
            }
            _ => {}
        }
    }
    Some(font)
}

fn load(html: &str) -> (Renderer, crate::types::Document) {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(html, 1200.0);
    super::harness::finish_pending_document_fonts(&mut renderer, &mut doc, 1200.0);
    (renderer, doc)
}

fn height(doc: &crate::types::Document, selector: &str) -> f32 {
    doc.get_bounding_client_rect(doc.query_selector(selector).unwrap()).unwrap().h
}

/// Revalia's hhea/typo/win descender is +382 (2048 upem). Chrome 157 on
/// macOS: a 124px `line-height: normal` line at 100px (105 + 19). The sign
/// made our descent negative, and the 0.8/0.2/0.2 fallback ratios gave 120.
/// The patched Ahem shows the source: hhea's 800 + |200| = 100px in Chrome,
/// not typo's 110 or win's 130.
#[test]
fn a_positive_descender_is_a_depth_below_the_baseline() {
    let (Some(revalia), Some(ahem)) = (wpt_font_bytes("Revalia.woff"), ahem_with_positive_descender()) else { return };
    let html = format!("<!doctype html><style>body{{margin:0}}\
        @font-face{{font-family:rev;src:url({})}} @font-face{{font-family:pos;src:url({})}}\
        div{{font-size:100px;line-height:normal;width:max-content}}</style>\
        <div id=r style=font-family:rev>a</div><div id=p style=font-family:pos>X</div>",
        data_url(&revalia), data_url(&ahem));
    let (_renderer, doc) = load(&html);
    assert_eq!(height(&doc, "#r"), 124.0, "Revalia line");
    assert_eq!(height(&doc, "#p"), 100.0, "patched Ahem line");
}

/// CSS2 `line-height-205` (Chrome 157, `agent-tools/textr5/chrome/lh.html`):
/// `font-family: high-a-only, deep-b-only` with `ab` at 100px is one 145px
/// line, the union of Revalia's (105/19) and AD's (99/40) boxes on one
/// baseline, while the inline box's content area keeps the first available
/// font's 124px (CSS2 §10.6.1; `content-height-004`).
#[test]
fn line_height_normal_unites_the_listed_faces_that_draw_the_text() {
    let (Some(revalia), Some(ad)) = (wpt_font_bytes("Revalia.woff"), wpt_font_bytes("AD.woff")) else { return };
    let html = format!("<!doctype html><style>body{{margin:0}}\
        @font-face{{font-family:high-a-only;src:url({});unicode-range:U+0061,U+0020}}\
        @font-face{{font-family:deep-b-only;src:url({});unicode-range:U+0062,U+0020}}\
        div{{font-size:100px;line-height:normal;width:max-content}}\
        .h{{font-family:high-a-only}}.d{{font-family:deep-b-only}}.hd{{font-family:high-a-only,deep-b-only}}\
        .ib{{display:inline-block;font-size:50px;line-height:normal}}</style>\
        <div id=hd class=hd>ab</div><div id=u><span class=h>a</span><span class=d>b</span></div>\
        <div id=d class=d>b</div><div id=hb class=hd><span id=hbs>bb</span></div><div id=ha class=hd>aa</div>\
        <section style=white-space:pre class=hd><div class=ib><span id=c1>aa</span></div><div class=ib><span id=c2>bb</span></div><div class=ib><span id=c3>ab</span></div></section>",
        data_url(&revalia), data_url(&ad));
    let (_renderer, doc) = load(&html);
    assert_eq!(height(&doc, "#ha"), 124.0, "Revalia only");
    assert_eq!(height(&doc, "#d"), 139.0, "AD only");
    assert_eq!(height(&doc, "#u"), 145.0, "two spans");
    assert_eq!(height(&doc, "#hd"), 145.0, "listed fallback");
    assert_eq!(height(&doc, "#hb"), 145.0, "listed fallback in a span");
    assert_eq!(height(&doc, "#hbs"), 124.0, "the span's content area is the first available font's");
    let top = |selector: &str| doc.get_bounding_client_rect(doc.query_selector(selector).unwrap()).unwrap().y;
    let (c1, c2, c3) = (top("#c1"), top("#c2"), top("#c3"));
    assert!(c1 == c2 && c2 == c3, "content-height-004 spans share a top: {c1} {c2} {c3}");
    assert_eq!((height(&doc, "#c1"), height(&doc, "#c2"), height(&doc, "#c3")), (61.0, 61.0, 61.0));
}

/// css-text-3 §7.3: an atomic inline is a U+FFFC object, which is
/// non-joining, so cursive text on either side of it shapes apart (WPT
/// `boundary-shaping-009` reference rows 1–4). A plain span still joins: its
/// text draws in one shaping group with its neighbour (text r15).
#[test]
fn cursive_text_does_not_join_across_an_atomic_inline() {
    let doc = crate::parse_html("<style>body{font:36px sans-serif}.a{display:inline-block;width:10px}</style>\
        <div id=x>\u{628}\u{628}<span class=a>&nbsp;</span>\u{628}\u{628}</div>\
        <div id=y>\u{628}\u{628}<span>\u{628}\u{628}</span></div>");
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();
    let list = crate::renderer::display_list_builder::build_display_list(&frame.doc.root, 800.0, 600.0);
    let texts: Vec<String> = list.commands.iter().filter_map(|command| match command {
        crate::renderer::display_list::PaintCmd::Text { text, .. } => Some(text.clone()),
        _ => None,
    }).collect();
    let pair = "\u{628}\u{628}";
    let plain = texts.iter().filter(|text| text.as_str() == pair).count();
    assert_eq!(plain, 2, "the inline-block keeps both sides unjoined: {texts:?}");
    assert!(texts.iter().any(|text| text.as_str() == format!("{pair}{pair}")), "a plain span joins: {texts:?}");
}

/// WPT css-fonts `size-adjust.tentative`: in `custom-font, sans-serif`
/// with a digits-only `unicode-range` face, the `x`s come from the generic
/// family's face, whose own normal line (Blink's legacy ascent pad
/// included) joins the line box like a 20px `sans-serif` line of its own.
#[test]
fn line_height_normal_takes_the_generic_familys_face_that_draws_the_text() {
    let Some(ahem) = wpt_font_bytes("Ahem.ttf") else { return };
    let html = format!("<!doctype html><style>body{{margin:0}}\
        @font-face{{font-family:custom-font;src:url({});size-adjust:50%;unicode-range:U+20,U+30-39}}\
        div{{font-size:20px;width:max-content}}.t{{font-family:custom-font,sans-serif}}</style>\
        <div class=t id=digits>123</div><div class=t id=mixed>123xxx</div><div id=plain style=font-family:sans-serif>xxx</div>",
        data_url(&ahem));
    let (_renderer, doc) = load(&html);
    assert_eq!(height(&doc, "#digits"), 10.0, "Ahem at 50%: 8 + 2");
    assert_eq!(height(&doc, "#mixed"), height(&doc, "#plain"), "the x face's line");
}

/// The union applies each face's `@font-face` metric overrides as the first
/// available font does: a ranged Ahem with 50% ascent and descent overrides
/// keeps a 100px line at 100px (its raw 80/20 extents would make it 130).
#[test]
fn line_height_normal_union_applies_metric_overrides() {
    let Some(ahem) = wpt_font_bytes("Ahem.ttf") else { return };
    let html = format!("<!doctype html><style>body{{margin:0}}\
        @font-face{{font-family:over;src:url({});unicode-range:U+0-7F;ascent-override:50%;descent-override:50%}}\
        div{{font:100px over;line-height:normal;width:max-content}}</style><div id=o>XX</div>",
        data_url(&ahem));
    let (_renderer, doc) = load(&html);
    assert_eq!(height(&doc, "#o"), 100.0);
}
