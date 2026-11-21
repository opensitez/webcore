//! Fonts and text-feature gap regressions (cssgaps rows for `@font-face`
//! block periods, generic monospace resolution, `lh`/`rlh`, WOFF2).

use crate::layout::inline_layout::{cache_test_font_system, resolve_css_family, ResolvedFamily};

fn monospace_system(face_name: &str) -> cosmic_text::FontSystem {
    let mut fonts = cache_test_font_system(false);
    let mut face = fonts.db().faces().next().unwrap().clone();
    face.id = fontdb::ID::dummy();
    face.families = vec![(face_name.into(), fontdb::Language::English_UnitedStates)];
    let mut db = fontdb::Database::new();
    db.push_face_info(face);
    db.push_face_info(fonts.db().faces().next().unwrap().clone());
    db.set_monospace_family(face_name);
    fonts = cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), db);
    fonts
}

/// Generic `monospace` shapes by the configured face's name, and that name
/// belongs to the font system the family was resolved against. It used to be
/// read from a per-thread cell when the family was used, so interleaving two
/// font systems on one thread (layout and SVG text, replay) shaped one with
/// the other's face.
#[test]
fn monospace_family_keeps_the_font_system_it_was_resolved_against() {
    use cosmic_text::Family;
    let first = monospace_system("First Mono Fixture");
    let second = monospace_system("Second Mono Fixture");
    let from_first = resolve_css_family(&first, "monospace");
    let from_second = resolve_css_family(&second, "monospace");
    assert!(matches!(from_first, ResolvedFamily::Monospace(Some("First Mono Fixture"))), "{from_first:?}");
    assert!(matches!(from_second, ResolvedFamily::Monospace(Some("Second Mono Fixture"))), "{from_second:?}");
    // Resolving under the second system must not retarget the first's family.
    assert_eq!(from_first.as_family(), Family::Name("First Mono Fixture"));
    assert!(matches!(resolve_css_family(&first, "monospace").as_family(), Family::Name("First Mono Fixture")));
    // A thread that never resolved a family before gets the configured face too.
    std::thread::spawn(|| {
        let fonts = monospace_system("Thread Mono Fixture");
        assert_eq!(resolve_css_family(&fonts, "monospace").as_family(), Family::Name("Thread Mono Fixture"));
        crate::layout::inline_layout::with_first_css_family(&fonts, "monospace, serif", |family|
            assert_eq!(family, Family::Name("Thread Mono Fixture")));
    }).join().unwrap();
    // A configured face that is not installed keeps cosmic-text's generic.
    let mut db = fontdb::Database::new();
    db.push_face_info(cache_test_font_system(false).db().faces().next().unwrap().clone());
    db.set_monospace_family("Missing Mono Fixture");
    let missing = cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), db);
    assert_eq!(resolve_css_family(&missing, "monospace").as_family(), Family::Monospace);
}

/// Replay replaces private-use characters with missing-glyph boxes only when
/// the first family names a specific (icon) face that is unavailable. Generic
/// `monospace` is shaped by its configured face's name and used to count as
/// such a face.
#[test]
fn generic_families_are_not_specific_icon_faces() {
    use crate::layout::inline_layout::first_css_family_is_specific;
    for generic in ["monospace", "monospace, serif", "sans-serif", "system-ui", "emoji", "ui-monospace",
        "math", "-apple-system, sans-serif"] {
        assert!(!first_css_family_is_specific(generic), "{generic}");
    }
    for specific in ["bootstrap-icons, monospace", "\"monospace\"", "'Font Awesome 6 Free'"] {
        assert!(first_css_family_is_specific(specific), "{specific}");
    }
}

// ─── css-fonts-4 §4.9 block periods, matched per face ─────────────────────────

fn published(weight: &str, ranges: Option<Vec<(u32, u32)>>, loading: bool) -> crate::fonts::font_display::PublishedFace {
    crate::fonts::font_display::PublishedFace {
        weight: Some(weight.into()), style: fontdb::Style::Normal, stretch: fontdb::Stretch::Normal, ranges,
        until: loading.then(|| std::time::Instant::now() + std::time::Duration::from_secs(60)),
    }
}

fn block_late_webfont(renderer: &mut crate::Renderer) -> usize {
    let key = &mut renderer.font_system as *mut cosmic_text::FontSystem as usize;
    // Regular Latin has loaded; the bold Latin face and a CJK subset load.
    crate::fonts::font_display::publish(key, vec![("late webfont".into(), vec![
        published("400", Some(vec![(0x20, 0x7e)]), false),
        published("700", Some(vec![(0x20, 0x7e)]), true),
        published("100 900", Some(vec![(0x4e00, 0x9fff)]), true),
    ])]);
    key
}

fn display_list(renderer: &mut crate::Renderer, doc: &crate::Document) -> crate::renderer::display_list::DisplayList {
    crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &doc.root, 300.0, 200.0, 0.0, 0.0, doc.hovered_box, 0, &Default::default(), "",
        Some(&mut renderer.font_system as *mut _))
}

/// §4.9 blocks text only where its matched face (§5.2: weight/style
/// descriptors, unicode-range) is the loading one, not the whole first family.
#[test]
fn block_periods_hide_only_text_whose_matched_face_is_loading() {
    use crate::renderer::display_list::PaintCmd;
    let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
    let html = r#"<!doctype html><style>body{margin:0;font:16px 'Late Webfont', sans-serif}</style>
        <div>regular</div><div style="font-weight:700">heavy</div><div>漢字</div><div>ä</div>"#;
    let mut doc = renderer.load_html(html, 300.0);
    renderer.layout_engine().layout(&mut doc, 300.0);
    let key = block_late_webfont(&mut renderer);
    let texts: Vec<String> = display_list(&mut renderer, &doc).commands.into_iter().filter_map(|command|
        match command { PaintCmd::Text { text, .. } => Some(text), _ => None }).collect();
    crate::fonts::font_display::publish(key, Vec::new());
    assert!(texts.iter().any(|text| text.contains("regular")), "the loaded regular face paints: {texts:?}");
    assert!(!texts.iter().any(|text| text.contains("heavy")), "the bold face is loading: {texts:?}");
    assert!(!texts.iter().any(|text| text.contains('漢')), "the CJK subset is loading: {texts:?}");
    assert!(texts.iter().any(|text| text.contains('ä')), "outside every range uses a later family: {texts:?}");
}

fn dark_pixels(pixmap: &tiny_skia::Pixmap, rect: (u32, u32, u32, u32)) -> usize {
    let (x0, y0, w, h) = rect;
    (y0..y0 + h).flat_map(|y| (x0..x0 + w).map(move |x| (x, y)))
        .filter(|&(x, y)| pixmap.pixel(x, y).is_some_and(|p| p.alpha() > 200 && p.red() < 90 && p.green() < 90))
        .count()
}

fn render(renderer: &mut crate::Renderer, doc: &mut crate::Document) -> tiny_skia::Pixmap {
    let mut pixmap = tiny_skia::Pixmap::new(300, 200).unwrap();
    renderer.invalidate_display_list();
    renderer.render(doc, &mut pixmap, 1.0);
    pixmap
}

/// Form-control values, placeholders and SVG `<text>` follow the same block
/// periods as inline text: they used to paint the fallback during the period.
#[test]
fn block_periods_hide_form_control_and_svg_text() {
    use crate::renderer::display_list::PaintCmd;
    let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
    let html = r#"<!doctype html><style>body{margin:0;font:16px 'Late Webfont', sans-serif}
        input{display:block;font:700 24px 'Late Webfont';border:0;width:200px;height:40px;padding:0;color:#000}
        svg{display:block}</style>
        <input id=heavy value="WWWW"><input id=empty placeholder="WWWW" style="font-weight:400">
        <svg width=200 height=50><text x=0 y=40 font-size=40 font-weight=700 fill=black>WWWW</text></svg>"#;
    // Each paint is of a fresh document: a period's start or end reaches a
    // live page through the font poll's relayout, not tested here.
    let fresh = |renderer: &mut crate::Renderer| {
        let mut doc = renderer.load_html(html, 300.0);
        renderer.layout_engine().layout(&mut doc, 300.0);
        doc
    };
    let mut doc = fresh(&mut renderer);
    let shown = render(&mut renderer, &mut doc);
    let key = block_late_webfont(&mut renderer);
    let mut doc = fresh(&mut renderer);
    let list = display_list(&mut renderer, &doc);
    let blocked: Vec<bool> = list.commands.iter().filter_map(|command| match command {
        PaintCmd::FormElement { text_blocked, .. } => Some(*text_blocked), _ => None }).collect();
    let hidden = render(&mut renderer, &mut doc);
    crate::fonts::font_display::publish(key, Vec::new());
    // The SVG raster cached while blocked must not be reused.
    let mut doc = fresh(&mut renderer);
    let after = render(&mut renderer, &mut doc);
    assert_eq!(blocked, [true, false], "bold value blocked, regular placeholder not");
    let value = (0, 0, 200, 40);
    let svg = (0, 80, 200, 50);
    assert!(dark_pixels(&shown, value) > 50 && dark_pixels(&shown, svg) > 50);
    assert_eq!(dark_pixels(&hidden, value), 0, "the blocked value paints invisibly");
    assert_eq!(dark_pixels(&hidden, svg), 0, "blocked SVG text paints invisibly");
    assert_eq!(dark_pixels(&after, value), dark_pixels(&shown, value), "the period's end shows the fallback");
    assert_eq!(dark_pixels(&after, svg), dark_pixels(&shown, svg), "the cached SVG raster refreshes");
}

// ─── WOFF2 collections ────────────────────────────────────────────────────────

/// The tables of an sfnt, in directory order.
fn sfnt_tables(font: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    let be16 = |at: usize| u16::from_be_bytes([font[at], font[at + 1]]) as usize;
    let be32 = |at: usize| u32::from_be_bytes(font[at..at + 4].try_into().unwrap()) as usize;
    (0..be16(4)).map(|index| {
        let record = 12 + index * 16;
        let (offset, length) = (be32(record + 8), be32(record + 12));
        (font[record..record + 4].try_into().unwrap(), font[offset..offset + length].to_vec())
    }).collect()
}

/// A format-0 `name` table (Windows, Unicode BMP, en-US) naming one face.
fn name_table(family: &str, postscript: &str) -> Vec<u8> {
    let records = [(1u16, family), (2, "Regular"), (4, family), (6, postscript)];
    let mut strings = Vec::new();
    let mut table = Vec::new();
    table.extend_from_slice(&0u16.to_be_bytes());
    table.extend_from_slice(&(records.len() as u16).to_be_bytes());
    table.extend_from_slice(&(6 + 12 * records.len() as u16).to_be_bytes());
    for (id, value) in records {
        let encoded: Vec<u8> = value.encode_utf16().flat_map(u16::to_be_bytes).collect();
        for field in [3u16, 1, 0x409, id, encoded.len() as u16, strings.len() as u16] {
            table.extend_from_slice(&field.to_be_bytes());
        }
        strings.extend(encoded);
    }
    table.extend(strings);
    table
}

/// A Brotli stream (RFC 7932) of uncompressed meta-blocks: valid input for
/// any decoder, with no encoder dependency.
fn brotli_stored(data: &[u8]) -> Vec<u8> {
    struct Bits { out: Vec<u8>, bit: u32 }
    impl Bits {
        fn put(&mut self, value: u32, count: u32) {
            for index in 0..count {
                if self.bit == 0 { self.out.push(0); }
                *self.out.last_mut().unwrap() |= (((value >> index) & 1) as u8) << self.bit;
                self.bit = (self.bit + 1) % 8;
            }
        }
        fn align(&mut self) { self.bit = 0; }
    }
    let mut bits = Bits { out: Vec::new(), bit: 0 };
    bits.put(0, 1); // WBITS = 16
    for chunk in data.chunks(65536) {
        bits.put(0, 1); // ISLAST
        bits.put(0, 2); // MNIBBLES = 4
        bits.put(chunk.len() as u32 - 1, 16);
        bits.put(1, 1); // ISUNCOMPRESSED
        bits.align();
        bits.out.extend_from_slice(chunk);
    }
    bits.put(1, 1); // ISLAST
    bits.put(1, 1); // ISLASTEMPTY
    bits.out
}

/// A WOFF2 collection (WOFF2 §4.2, null table transforms) of `fonts`, each a
/// list of indices into the shared `tables`.
fn woff2_collection(tables: &[([u8; 4], Vec<u8>)], fonts: &[Vec<usize>]) -> Vec<u8> {
    fn base128(mut value: u32, out: &mut Vec<u8>) {
        let mut bytes = vec![(value & 0x7f) as u8];
        value >>= 7;
        while value > 0 { bytes.push(0x80 | (value & 0x7f) as u8); value >>= 7; }
        out.extend(bytes.into_iter().rev());
    }
    let mut directory = Vec::new();
    for (tag, data) in tables {
        // Arbitrary tag (63); glyf/loca take the null transform version 3.
        directory.push(63 | if tag == b"glyf" || tag == b"loca" { 0xc0 } else { 0 });
        directory.extend_from_slice(tag);
        base128(data.len() as u32, &mut directory);
    }
    directory.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    directory.push(fonts.len() as u8);
    for font in fonts {
        directory.push(font.len() as u8);
        directory.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        directory.extend(font.iter().map(|&index| index as u8));
    }
    let stream = brotli_stored(&tables.iter().flat_map(|(_, data)| data.clone()).collect::<Vec<_>>());
    let length = (48 + directory.len() + stream.len() + 3) & !3;
    let mut out = Vec::new();
    out.extend_from_slice(b"wOF2");
    out.extend_from_slice(b"ttcf");
    for value in [length as u32] { out.extend_from_slice(&value.to_be_bytes()); }
    out.extend_from_slice(&(tables.len() as u16).to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes()); // totalSfntSize (advisory)
    out.extend_from_slice(&(stream.len() as u32).to_be_bytes());
    out.extend_from_slice(&[0, 1, 0, 0]); // version 1.0
    out.extend_from_slice(&[0; 20]); // no metadata or private block
    out.extend(directory);
    out.extend(stream);
    out.resize(length, 0);
    out
}

/// Two faces sharing every table but `name`, from the Vera Sans Mono fixture.
/// Renamed per the Vera license (no "Bitstream"/"Vera" in derived names).
fn two_face_woff2_collection() -> Vec<u8> {
    let vera = include_bytes!("fixtures/fonts/VeraMono.ttf");
    let mut tables: Vec<_> = sfnt_tables(vera).into_iter().filter(|(tag, _)| tag != b"name").collect();
    // Collections keep loca directly after glyf.
    let glyf = tables.iter().position(|(tag, _)| tag == b"glyf").unwrap();
    let loca = tables.remove(tables.iter().position(|(tag, _)| tag == b"loca").unwrap());
    tables.insert(glyf + 1, loca);
    let shared: Vec<usize> = (0..tables.len()).collect();
    tables.push((*b"name", name_table("Webcore Coll A", "WebcoreCollA")));
    tables.push((*b"name", name_table("Webcore Coll B", "WebcoreCollB")));
    let font = |name: usize| shared.iter().copied().chain([name]).collect::<Vec<_>>();
    woff2_collection(&tables, &[font(shared.len()), font(shared.len() + 1)])
}

/// WOFF2 §4.2 collections decode to a TTC whose faces fontdb registers, and
/// an `@font-face` source binds its first face, or the one the URL fragment
/// names (css-fonts-4 §4.3).
#[test]
fn woff2_collections_decode_and_bind_their_first_or_named_face() {
    let woff2 = two_face_woff2_collection();
    let ttc = crate::woff::decode(&woff2).expect("WOFF2 collection decodes");
    assert_eq!(&ttc[..4], b"ttcf");
    let mut db = fontdb::Database::new();
    db.load_font_data(ttc);
    let faces: Vec<_> = db.faces().map(|face| (face.index, face.post_script_name.clone(),
        face.families[0].0.clone())).collect();
    assert_eq!(faces, [(0, "WebcoreCollA".to_string(), "Webcore Coll A".to_string()),
        (1, "WebcoreCollB".to_string(), "Webcore Coll B".to_string())]);

    use base64::Engine;
    let url = format!("data:font/woff2;base64,{}", base64::engine::general_purpose::STANDARD.encode(&woff2));
    let bound = |src: &str| {
        let html = format!("<style>@font-face{{font-family:C;src:url({src})}}body{{font-family:C}}</style><p>Hello</p>");
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        let mut doc = renderer.load_html(&html, 400.0);
        super::harness::finish_pending_document_fonts(&mut renderer, &mut doc, 400.0);
        renderer.font_system.db().faces()
            .filter(|face| face.families.first().is_some_and(|(name, _)| name == "C"))
            .map(|face| face.post_script_name.clone()).collect::<Vec<_>>()
    };
    assert_eq!(bound(&url), ["WebcoreCollA"]);
    assert_eq!(bound(&format!("{url}#WebcoreCollB")), ["WebcoreCollB"]);
}

// ─── `rlh` in font-size / line-height (css-values-4 §6.1.1) ───────────────────

/// `rlh` in a non-root element's `font-size`/`line-height` refers to the
/// root's computed line height; it used to take the fontless `1.2 × root
/// font-size` fallback. Chrome 155 (probe `rlh.html`): root `20px/1.5` gives
/// `font-size:1rlh` 30px, `line-height:2rlh` 60px, `calc(1rlh + 2px)` 32px,
/// and `line-height:1rlh` 30px that a 40px child inherits as 30px; a root
/// `line-height:25px` gives 25/50/27/25/25.
#[test]
fn rlh_in_font_size_and_line_height_uses_the_root_line_height() {
    use crate::types::CssLength;
    for (root, expected) in [("1.5", [30.0, 60.0, 32.0, 30.0, 30.0]), ("25px", [25.0, 50.0, 27.0, 25.0, 25.0])] {
        let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
        let doc = renderer.load_html(&format!("<!doctype html><html style='font-size:20px;line-height:{root}'>\
            <body style='margin:0'><div id=a style='font-size:1rlh'>x</div>\
            <div id=b style='line-height:2rlh'>x</div>\
            <div style='font-size:10px'><span id=d style='font-size:calc(1rlh + 2px)'>x</span></div>\
            <div id=e style='font-size:10px;line-height:1rlh'><p id=f style='margin:0;font-size:40px'>x</p></div>"), 400.0);
        let style = |id: &str| doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap().style.clone();
        let font = |id: &str| match &style(id).font.font_size { CssLength::Px(px) => *px, other => panic!("{id}: {other:?}") };
        let line = |id: &str| {
            let style = style(id);
            let basis = crate::types::LineHeightBasis::of_computed(&style.font.line_height)
                .unwrap_or_else(|| panic!("{id}: {:?}", style.font.line_height));
            basis.per_em * font(id) + basis.px
        };
        let actual = [font("a"), line("b"), font("d"), line("e"), line("f")];
        for (value, expected) in actual.iter().zip(expected) {
            assert!((value - expected).abs() < 0.01, "root line-height {root}: {actual:?} != {expected:?}");
        }
    }
}

/// Owner-context lengths (`border-spacing` here; fill/stroke and decoration
/// thickness share `FontRelativeSelection`) resolve `lh` against the
/// declaring element's line height, `normal` measured from its face. They
/// used to take the fontless `1.2em`.
#[test]
fn owner_context_lh_uses_the_declaring_line_height() {
    use crate::types::CssLength;
    let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
    let mut doc = renderer.load_html("<!doctype html><style>table{font:20px 'Rune Cache Fixture'}\
        td{padding:0}</style>\
        <table id=a style='line-height:30px;border-spacing:1lh calc(2lh + 1px)'><tr><td>x</td></tr></table>\
        <table id=b style='font-size:33px;border-spacing:1lh'><tr><td>x</td></tr></table>", 400.0);
    renderer.layout_engine().layout(&mut doc, 400.0);
    let style = |id: &str| doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap().style.clone();
    assert_eq!((style("a").border_spacing_h.clone(), style("a").border_spacing_v.clone()),
        (CssLength::Px(30.0), CssLength::Px(61.0)));
    let normal = crate::layout::line_height_basis(Some(&mut renderer.font_system), &style("b")).unwrap();
    let CssLength::Px(spacing) = style("b").border_spacing_h else { panic!("{:?}", style("b").border_spacing_h) };
    // Whole-pixel line spacing at the computed 33px, not the fontless 39.6px.
    assert!((spacing - normal.per_em * 33.0).abs() < 0.01, "{spacing} vs normal {}", normal.per_em * 33.0);
    assert!((spacing - 39.6).abs() > 0.3, "not the fontless 1.2em: {spacing}");
}

/// `rlh` in owner contexts (border-spacing here) takes the root line height
/// the cascade published when the owner was bound, `normal` measured from
/// the root's font: root `20px/1.5` → `1rlh 2rlh` = 30px 60px; root Arial
/// 20px `normal` → 23px 46px (Chrome 156).
#[test]
fn owner_context_rlh_uses_the_root_line_height() {
    use crate::types::CssLength;
    for (root, expected) in [("font:20px/1.5 Arial", (30.0, 60.0)), ("font:20px Arial", (23.0, 46.0))] {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html(&format!("<!doctype html><style>html{{{root}}}td{{padding:0}}</style>\
            <table id=t style='font-size:10px;border-spacing:1rlh 2rlh'><tr><td>x</td></tr></table>"), 400.0);
        let style = doc.find_webcore(doc.get_element_by_id("t").unwrap()).unwrap().style.clone();
        let (CssLength::Px(h), CssLength::Px(v)) = (&style.border_spacing_h, &style.border_spacing_v)
            else { panic!("{root}: {:?} {:?}", style.border_spacing_h, style.border_spacing_v) };
        assert!((h - expected.0).abs() < 0.01 && (v - expected.1).abs() < 0.01, "{root}: {h} {v}");
    }
}

// ─── font-variant-position synthesis (css-fonts-4 §6.5, §2.8) ─────────────────

/// A renderer whose only face is Vera Sans Mono, which has no `subs`/`sups`.
fn vera_renderer() -> crate::Renderer {
    let mut db = fontdb::Database::new();
    db.load_font_data(include_bytes!("fixtures/fonts/VeraMono.ttf").to_vec());
    crate::Renderer::from_font_system(cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), db))
}

/// A face without `subs`/`sups` synthesizes `font-variant-position` (WPT
/// `font-variant-position-04/05`; Chrome 155 does not): the run shapes at the
/// OS/2 sub/superscript size (Vera: 0.6em) and paints on a baseline moved by
/// the OS/2 offset (super 0.29em up, sub 0.22em down).
/// `font-synthesis-position: none` keeps plain glyphs (WPT
/// `font-synthesis-position-001`).
#[test]
fn font_variant_position_synthesizes_when_the_face_lacks_variants() {
    use crate::renderer::display_list::PaintCmd;
    let mut renderer = vera_renderer();
    let html = "<!doctype html><style>body{margin:0;font:20px 'Bitstream Vera Sans Mono'}</style><p>\
        <span>abc</span><span style='font-variant-position:super'>abc</span>\
        <span style='font-variant-position:sub'>abc</span>\
        <span style='font-variant-position:super;font-synthesis-position:none'>abc</span><span>abc</span></p>";
    let mut doc = renderer.load_html(html, 400.0);
    renderer.layout_engine().layout(&mut doc, 400.0);
    let runs: Vec<(f32, f32)> = display_list(&mut renderer, &doc).commands.into_iter().filter_map(|command|
        match command { PaintCmd::Text { text, x, y, .. } if text == "abc" => Some((x, y)), _ => None }).collect();
    assert_eq!(runs.len(), 5, "{runs:?}");
    let width = runs[1].0 - runs[0].0;
    let scale = 0.599_609_4;
    assert!(((runs[2].0 - runs[1].0) - width * scale).abs() < 0.5, "super shapes at 0.6em: {runs:?}");
    assert!(((runs[3].0 - runs[2].0) - width * scale).abs() < 0.5, "sub shapes at 0.6em: {runs:?}");
    assert!(((runs[4].0 - runs[3].0) - width).abs() < 0.5, "no synthesis keeps full-size glyphs: {runs:?}");
    assert!(((runs[0].1 - runs[1].1) - 20.0 * 0.290_527_3).abs() < 0.5, "super moves up: {runs:?}");
    assert!(((runs[2].1 - runs[0].1) - 20.0 * 0.217_773_4).abs() < 0.5, "sub moves down: {runs:?}");
    assert_eq!(runs[3].1, runs[0].1, "no synthesis keeps the baseline");
}

/// A change to the root's line height reaches `rlh` descendants whose own
/// inherited line height does not change (the `div` overrides it).
#[test]
fn rlh_follows_a_root_line_height_change() {
    use crate::types::CssLength;
    let mut renderer = crate::Renderer::from_font_system(cache_test_font_system(false));
    let mut doc = renderer.load_html("<!doctype html><html style='line-height:20px'><body>\
        <div style='line-height:30px'><span id=s style='font-size:1rlh'>x</span></div>", 400.0);
    let font = |doc: &crate::Document| doc.find_webcore(doc.get_element_by_id("s").unwrap()).unwrap()
        .style.font.font_size.clone();
    assert_eq!(font(&doc), CssLength::Px(20.0));
    let html = crate::dom::query_selector(&doc.root, "html").unwrap().node_id;
    doc.set_style_property(html, "line-height", "40px");
    renderer.layout_engine().layout(&mut doc, 400.0);
    assert_eq!(font(&doc), CssLength::Px(40.0), "rlh follows the root's new line height");
}

/// Chrome 156 under `lang=ja`: CJK punctuation and Han take the face kana
/// use, so a lone `）` in its own span gives the same line as `あ））あ`
/// (WPT css-ruby `ruby-overhang-spaces-021/-022`; all 30px lines at 20px).
#[test]
fn japanese_content_language_takes_cjk_punctuation_metrics_from_the_kana_face() {
    assert_eq!(crate::types::CjkLocale::from_language("ja-JP"), crate::types::CjkLocale::Japanese);
    assert_eq!(crate::types::CjkLocale::from_language("zh-Hant-TW"), crate::types::CjkLocale::TraditionalChinese);
    assert_eq!(crate::types::CjkLocale::from_language("zh"), crate::types::CjkLocale::SimplifiedChinese);
    assert_eq!(crate::types::CjkLocale::from_language(""), crate::types::CjkLocale::None);
    assert_eq!(crate::types::CjkLocale::from_language("zh-yue-Latn"), crate::types::CjkLocale::None);
    assert_eq!(crate::types::CjkLocale::from_language("ja-Latn"), crate::types::CjkLocale::None);
    assert_eq!(crate::types::CjkLocale::from_language("ja-Jpan-JP"), crate::types::CjkLocale::Japanese);
    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(r#"<body lang=ja style="margin:0">
        <div style="font-size:20px">あ</div>
        <div style="font-size:20px">あ））あ</div>
        <div style="font-size:20px">あ）<span>）</span>あ</div>
        <div style="font-size:20px"><span>）</span></div>
        <div style="font-size:20px"><span>日</span></div>
        <div lang=en style="font-size:20px"><span>）</span></div>
        </body>"#, 400.0);
    fn divs<'a>(node: &'a crate::types::WebCore, out: &mut Vec<&'a crate::types::WebCore>) {
        if node.tag == "div" { out.push(node); }
        for child in &node.children { divs(child, out); }
    }
    let mut found = Vec::new();
    divs(&doc.root, &mut found);
    let heights: Vec<f32> = found.iter().map(|div| div.layout.content_rect.h).collect();
    assert_eq!(heights.len(), 6);
    assert!(heights[..5].iter().all(|h| (h - heights[0]).abs() < 0.01), "{heights:?}");
    let locale = |index: usize| found[index].style.font.content_locale;
    assert_eq!(locale(3), crate::types::CjkLocale::Japanese);
    assert_eq!(locale(5), crate::types::CjkLocale::None);
}

#[test]
fn explicit_script_subtags_select_the_cjk_writing_system() {
    use crate::types::CjkLocale::{self, Japanese, Korean, None, SimplifiedChinese, TraditionalChinese};
    for (tag, expected) in [
        ("ain-Kana", Japanese), ("ja-Hang", Korean), ("en-Jamo", Korean),
        ("ko-Hani", SimplifiedChinese), ("en-Hanb", SimplifiedChinese),
        ("zh-Hans-TW", SimplifiedChinese), ("en-Hant", TraditionalChinese),
        ("zh-yue-HK", TraditionalChinese), ("zh-yue-Latn", None),
        ("en-x-Kana", None), ("x-Kana", None), ("zh-u-ca-hans", SimplifiedChinese),
    ] {
        assert_eq!(CjkLocale::from_language(tag), expected, "{tag}");
    }

    let mut renderer = crate::Renderer::new();
    let doc = renderer.load_html(r#"<!doctype html><html lang=ja>
        <div lang=ain-Kana><span id=kana>アイヌ</span></div>
        <div lang=ja-Hang><span id=hang>도쿄</span></div>
        <div lang=ja-Latn><span id=latn>Tokyo</span></div>"#, 400.0);
    for (selector, expected) in [("#kana", Japanese), ("#hang", Korean), ("#latn", None)] {
        let node = crate::dom::query_selector(&doc.root, selector).unwrap();
        assert_eq!(node.style.font.content_locale, expected, "{selector}");
    }
}

/// Chrome 156 (macOS) resolves the generic families by content language
/// (css-fonts-4 §5): under `lang=ja` the default and `sans-serif` face is
/// Hiragino Kaku Gothic and `serif` Hiragino Mincho, also for Latin text, so
/// `<div lang=ja><span>Abc xyz</span></div>` at 20px has a 30px line (23px
/// without `lang`). `monospace` and named families keep their faces, and
/// the computed value stays the authored stack.
#[test]
fn generic_families_resolve_by_content_language() {
    use crate::layout::inline_layout::{resolve_css_family, ResolvedFamily};
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(r#"<body style="margin:0;font-size:20px">
        <div id=ja lang=ja><span>Abc xyz</span></div>
        <div id=serif lang=ja style="font-family:serif"><span>Abc xyz</span></div>
        <div id=mono lang=ja style="font-family:monospace">Abc</div>
        <div id=named lang=ja style="font-family:Arial, sans-serif">Abc</div>
        <div lang=ja><div id=en lang=en>Abc</div></div>
        <div id=plain><span>Abc xyz</span></div>
        <div id=zh lang=zh-TW>Abc</div>
        </body>"#, 400.0);
    let id = |name: &str| doc.get_element_by_id(name).unwrap();
    let (ja, serif, mono, named, en, plain, zh) =
        (id("ja"), id("serif"), id("mono"), id("named"), id("en"), id("plain"), id("zh"));
    assert_eq!(doc.computed_style_property(ja, "font-family"), "sans-serif");
    assert_eq!(doc.computed_style_property(serif, "font-family"), "serif");
    let family = |doc: &crate::Document, node: u32| {
        let style = doc.get_computed_style(node).unwrap();
        match resolve_css_family(&renderer.font_system, &style.font.font_family) {
            ResolvedFamily::Named(name) => name.to_string(),
            other => format!("{other:?}"),
        }
    };
    // Installed and drawable (macOS 26's hvgl-only PingFang is not).
    let installed = |name: &str| renderer.font_system.db().faces()
        .any(|face| face.families.iter().any(|(family, _)| family == name)
            && crate::fonts::face_is_drawable(renderer.font_system.db(), face.id));
    assert_eq!(family(&doc, en), family(&doc, plain), "an inner lang=en resolves as without lang");
    assert_eq!(family(&doc, mono), {
        let style = doc.get_computed_style(mono).unwrap();
        assert!(!style.font.font_family.starts_with('\u{0}'), "monospace is not tagged");
        family(&doc, mono)
    });
    if installed("Arial") { assert_eq!(family(&doc, named), "Arial"); }
    if !installed("Hiragino Kaku Gothic ProN") { return; }
    assert_eq!(family(&doc, ja), "Hiragino Kaku Gothic ProN");
    if installed("Hiragino Mincho ProN") { assert_eq!(family(&doc, serif), "Hiragino Mincho ProN"); }
    if installed("PingFang TC") { assert_eq!(family(&doc, zh), "PingFang TC"); }
    let height = |doc: &crate::Document, node: u32| doc.find_webcore(node).unwrap().layout.content_rect.h;
    assert!((height(&doc, ja) - 30.0).abs() < 0.5, "Hiragino line: {}", height(&doc, ja));
    assert!((height(&doc, plain) - 23.0).abs() < 0.5, "default line: {}", height(&doc, plain));
}

/// HTML §3.2.6.2: an element with no `lang` on itself or an ancestor takes
/// the pragma-set default language, so `<meta http-equiv=content-language>`
/// picks the CJK generic faces as `<html lang>` would; an explicit `lang`
/// still wins.
#[test]
fn content_language_pragma_sets_the_default_content_locale() {
    let doc = crate::parse_html(r#"<!doctype html><meta http-equiv="content-language" content="ja">
        <div id=d>Abc</div><div id=k lang=ko>Abc</div>"#);
    let locale = |name: &str| doc.get_computed_style(doc.get_element_by_id(name).unwrap()).unwrap().font.content_locale;
    assert_eq!(locale("d"), crate::types::CjkLocale::Japanese);
    assert_eq!(locale("k"), crate::types::CjkLocale::Korean);
    let plain = crate::parse_html("<!doctype html><div id=d>Abc</div>");
    let d = plain.get_element_by_id("d").unwrap();
    assert_eq!(plain.get_computed_style(d).unwrap().font.content_locale, crate::types::CjkLocale::None);
}

/// A `::first-line`/`::first-letter` that sets `font-family` takes the
/// originating element's content language, as every pseudo-element
/// inherits from its element; text in a `lang` child on the first line
/// re-tags the copied stack with its own language
/// (`inherit::copy_non_logical_property_from_style`).
#[test]
fn first_line_and_first_letter_families_follow_the_content_language() {
    use crate::types::CjkLocale;
    let doc = crate::parse_html(r#"<!doctype html><style>p::first-line{font-family:serif}
        p::first-letter{font-family:sans-serif}</style><p id=p lang=ja>Abc</p><p id=q>Abc</p>"#);
    let style = |name: &str| doc.get_computed_style(doc.get_element_by_id(name).unwrap()).unwrap();
    let p = style("p");
    for pseudo in [p.first_line_style.as_ref().unwrap(), p.first_letter_style.as_ref().unwrap()] {
        assert_eq!(pseudo.font.content_locale, CjkLocale::Japanese);
        assert_eq!(CjkLocale::split_family(&pseudo.font.font_family).0, CjkLocale::Japanese);
    }
    let q = style("q");
    assert_eq!(CjkLocale::split_family(&q.first_line_style.as_ref().unwrap().font.font_family).0, CjkLocale::None);
    // The first-line stack copied onto `lang=ko` text takes Korean.
    let mut text = (*q).clone();
    text.font.content_locale = CjkLocale::Korean;
    crate::css::inherit::copy_property_from_style(&mut text, p.first_line_style.as_ref().unwrap(), "font-family");
    assert_eq!(CjkLocale::split_family(&text.font.font_family), (CjkLocale::Korean, "serif"));
}

/// `system-ui` follows the content language like `sans-serif` (Chrome on
/// macOS takes U+76F4 under `lang=ja` from Hiragino Sans and under `lang=zh`
/// from PingFang through the system font's cascade; WPT css-fonts
/// `system-ui-ja`, `-zh`, `-ja-vs-zh`): the language's sans faces follow the
/// generic before the next family, and a `system-ui` stack is tagged.
#[test]
fn system_ui_follows_the_content_language() {
    use crate::css::font::{font_families_for_render, generic_follows_language, ScriptGenericFamily};
    use crate::types::CjkLocale;
    assert!(generic_follows_language("Ahem, system-ui, mplus, serif"));
    assert!(!generic_follows_language("monospace, system-ui"));
    let families = font_families_for_render("\u{0}jAhem, system-ui, mplus, serif");
    let names: Vec<(String, Option<ScriptGenericFamily>)> = families.iter()
        .map(|family| (family.name.clone(), family.script_generic)).collect();
    assert_eq!(names, vec![
        ("Ahem".into(), None), ("system-ui".into(), None),
        ("sans-serif".into(), Some(ScriptGenericFamily::Language(CjkLocale::Japanese, false))),
        ("mplus".into(), None),
        ("serif".into(), Some(ScriptGenericFamily::Language(CjkLocale::Japanese, true))),
        ("serif".into(), None)]);
}

/// css-fonts-4 §5: a fixed-pitch primary falls back through CoreText's
/// fixed-pitch cascade (Menlo, Monaco, Courier New, Ayuthaya for Thai), as
/// Chrome does on macOS. Chrome 157 at 13px: `monospace` Arabic
/// `روزی روزگاری` 93.64px wide in a 16px line (Courier New), Hebrew 70.25px
/// (16px), Thai `ภาษาไทย` 54.09px (18px, Ayuthaya). Ahem (`isFixedPitch` 0),
/// `ui-monospace`, Helvetica and `Georgia, monospace` (Georgia is the
/// primary) keep the ordinary cascade: 64.97px, 61.14px, 64.86px. WPT
/// css-overflow `block-ellipsis-bidi-002…004`.
#[cfg(target_os = "macos")]
#[test]
fn fixed_pitch_primaries_fall_back_through_the_fixed_pitch_cascade() {
    let wpt = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt");
    let mut fonts = webcanvas::fonts::new_font_system();
    let _ = fonts.db_mut().load_font_file(wpt.join("fonts/Ahem.ttf"));
    let face = |fonts: &cosmic_text::FontSystem, name: &str| fonts.db().faces()
        .find(|face| face.families.iter().any(|(family, _)| family == name)).map(|face| face.id);
    let (Some(menlo), Some(_), Some(arial)) = (face(&fonts, "Menlo"), face(&fonts, "Courier New"), face(&fonts, "Arial"))
    else { return; };
    let uses = |name: &str| face(&fonts, name).is_some_and(|id| crate::fonts::uses_fixed_pitch_cascade(&fonts, id));
    assert!(crate::fonts::uses_fixed_pitch_cascade(&fonts, menlo));
    assert!(!crate::fonts::uses_fixed_pitch_cascade(&fonts, arial));
    assert!(!uses("Ahem"), "Ahem is not fixed-pitch to CoreText");
    for legacy in ["Monaco", "Courier", "Courier New"] {
        assert!(face(&fonts, legacy).is_none() || uses(legacy), "{legacy}");
    }
    assert!(!uses(".SF NS Mono"));
    let mut renderer = crate::Renderer::from_font_system(fonts);
    let doc = renderer.load_html("<style>body{margin:0;font-size:13px}div{width:max-content}</style>\
        <div id=ar style=font-family:monospace>روزی روزگاری</div>\
        <div id=he style=font-family:monospace>שלום עולם</div>\
        <div id=th style=font-family:monospace>ภาษาไทย</div>\
        <div id=missing style='font-family:\"No Such Face\", monospace'>روزی روزگاری</div>\
        <div id=courier style=font-family:Courier>שלום עולם</div>\
        <div id=ahem style=font-family:Ahem>שלום עולם</div>\
        <div id=helvetica style=font-family:Helvetica>שלום עולם</div>\
        <div id=ui style=font-family:ui-monospace>روزی روزگاری</div>\
        <div id=georgia style='font-family:Georgia, monospace'>روزی روزگاری</div>", 800.0);
    let rect = |id| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    for (id, width, height) in [("ar", 93.64, 16.0), ("he", 70.25, 16.0), ("missing", 93.64, 16.0), ("courier", 70.22, 16.0)] {
        let r = rect(id);
        assert!((r.w - width).abs() < 0.6, "{id}: {r:?}");
        assert_eq!(r.h, height, "{id}: {r:?}");
    }
    if face(&renderer.font_system, "Ayuthaya").is_some() {
        let r = rect("th");
        assert!((r.w - 54.09).abs() < 0.6 && r.h == 18.0, "th: {r:?}");
    }
    // Ordinary cascade: proportional Hebrew/Arabic faces, well under 0.6em.
    for (id, mono_width) in [("ahem", 75.4), ("helvetica", 70.25), ("ui", 93.64), ("georgia", 93.64)] {
        assert!(rect(id).w < mono_width - 4.0, "{id}: {:?}", rect(id));
    }
}

/// CSSOM serializes string-valued computed values with double quotes and
/// minimal escaping (cssom-1 §"serialize a string"), and font family names
/// that are a sequence of identifiers stay unquoted. Expected values are Chrome
/// 157's `getComputedStyle()` (2026-11-14 probe), which agrees with the spec
/// for every case here.
#[test]
fn string_valued_computed_properties_serialize_like_chrome() {
    let cases: &[(&str, &str, &str)] = &[
        ("content", r#""a\"b""#, r#""a\"b""#),
        ("content", "'x'", r#""x""#),
        ("content", r#""\41 b""#, r#""Ab""#),
        ("content", "open-quote", "open-quote"),
        ("quotes", r#""«" "»" '‹' '›'"#, r#""«" "»" "‹" "›""#),
        ("quotes", "auto", "auto"),
        ("font-family", r#""Times New Roman", serif"#, r#""Times New Roman", serif"#),
        ("font-family", "Times New Roman", r#""Times New Roman""#),
        ("font-family", "'Arial'", "Arial"),
        ("font-family", r#""a\"b""#, r#""a\"b""#),
        ("font-family", r#""serif""#, r#""serif""#),
        ("font-feature-settings", r#""liga" 0, 'smcp'"#, r#""liga" 0, "smcp""#),
        ("font-feature-settings", r#""kern" on"#, r#""kern""#),
        ("font-variation-settings", "'wght' 400", r#""wght" 400"#),
        ("font-language-override", r#""TRK""#, r#""TRK""#),
        ("font-language-override", "'SRB'", r#""SRB""#),
        ("hyphenate-character", r#""-""#, r#""-""#),
        ("hyphenate-character", r"'\2010'", "\"\u{2010}\""),
        ("text-overflow", "'abc'", r#""abc""#),
        ("list-style-type", r#""-""#, r#""-""#),
        ("grid-template-areas", r#"'a b' "c d""#, r#""a b" "c d""#),
        ("grid-template-areas", "'a  .'", r#""a .""#),
        ("text-emphasis-style", "'x'", r#""x""#),
        ("animation-name", r#""foo""#, "foo"),
        ("animation-name", "foo", "foo"),
        ("counter-reset", "c 2", "c 2"),
        ("will-change", "transform, opacity", "transform, opacity"),
        ("container-name", "a b", "a b"),
        ("font-variant-alternates", "styleset(a, b)", "styleset(a, b)"),
    ];
    let mut html = String::from("<style>body{display:grid}</style>");
    for (i, (property, value, _)) in cases.iter().enumerate() {
        let value = value.replace('&', "&amp;").replace('\'', "&#39;");
        html.push_str(&format!("<div id=s{i} style='{property}:{value}'></div>"));
    }
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(&html, 800.0);
    let mut failures = Vec::new();
    for (i, (property, value, expected)) in cases.iter().enumerate() {
        let id = doc.get_element_by_id(&format!("s{i}")).unwrap();
        let actual = doc.computed_style_property(id, property);
        if actual != *expected { failures.push(format!("{property}: {value} -> {actual:?}, want {expected:?}")); }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
