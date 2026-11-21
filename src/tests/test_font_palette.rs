//! `font-palette` and `@font-palette-values` (css-fonts-4 §9.1–§9.2) over
//! the WPT COLRv0/CPAL test font (16 palettes of 8 entries; glyph `A` draws
//! entries 3 and 7). Skipped when the WPT checkout is missing.

use crate::renderer::Renderer;

fn wpt_fonts_dir() -> Option<std::path::PathBuf> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/css/css-fonts");
    dir.join("resources/COLR-palettes-test-font.ttf").exists().then_some(dir)
}

fn font_url(dir: &std::path::Path, file: &str) -> String {
    use base64::Engine;
    let font = std::fs::read(dir.join("resources").join(file)).unwrap();
    format!("data:font/ttf;base64,{}", base64::engine::general_purpose::STANDARD.encode(&font))
}

fn render(dir: &std::path::Path, css: &str, palette: &str) -> tiny_skia::Pixmap {
    let url = font_url(dir, "COLR-palettes-test-font.ttf");
    render_html(&format!("<style>body{{margin:0}} @font-face {{ font-family: COLR-test-font; \
        src: url({url}); }} {css}</style>\
        <div style=\"font: 48px 'COLR-test-font'; font-palette: {palette};\">A</div>"))
}

fn render_html(html: &str) -> tiny_skia::Pixmap {
    let html = html.to_string();
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(&html, 120.0);
    super::harness::finish_pending_document_fonts(&mut renderer, &mut doc, 120.0);
    let mut pixmap = tiny_skia::Pixmap::new(120, 80).unwrap();
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap
}

fn colors(pixmap: &tiny_skia::Pixmap) -> std::collections::BTreeSet<[u8; 3]> {
    pixmap.pixels().iter().filter(|pixel| pixel.alpha() == 255)
        .map(|pixel| [pixel.red(), pixel.green(), pixel.blue()]).collect()
}

#[test]
fn font_palette_picks_cpal_palettes_and_palette_values_rules() {
    let Some(dir) = wpt_fonts_dir() else { return };
    let rules = "@font-palette-values --One { font-family: COLR-test-font; base-palette: 1; } \
        @font-palette-values --Green { font-family: \"colr-TEST-font\"; override-colors: 3 #00FF00, 7 #00FF00, 99 red; } \
        @font-palette-values --Elsewhere { font-family: Other; base-palette: 1; } \
        @font-palette-values --Far { font-family: COLR-test-font; base-palette: 400; }";
    let normal = render(&dir, rules, "normal");
    assert!(colors(&normal).len() > 1, "the color glyph paints: {:?}", colors(&normal));
    for same in ["--Elsewhere", "--Missing", "--Far"] {
        assert_eq!(render(&dir, rules, same).data(), normal.data(),
            "{same} behaves as normal (no rule for the family, or base-palette past the palettes)");
    }
    for other in ["light", "dark", "--One"] {
        assert_ne!(render(&dir, rules, other).data(), normal.data(), "{other} picks another palette");
    }
    let green = render(&dir, rules, "--Green");
    let painted = colors(&green);
    // swash's layer blit tops out at alpha 254, so full green lands a step
    // off pure #00FF00; neutral greys are the antialiased edges.
    assert!(painted.iter().any(|&[r, g, b]| g >= 250 && r <= 4 && b <= 4), "{painted:?}");
    assert!(painted.iter().all(|&[r, g, b]| r.abs_diff(b) <= 2 && g >= r),
        "both entries overridden: only green ink and neutral edges: {painted:?}");
    assert!(colors(&normal).iter().any(|&[r, g, b]| r.abs_diff(b) > 2 || g < r),
        "palette 0's entries 3 and 7 are not green");
}

/// A palette glyph rendered by the explicit-palette path matches swash's own
/// `ColorOutline(n)` rendering of the same CPAL palette byte for byte.
#[test]
fn explicit_palette_rasterization_matches_swash_color_outlines() {
    let Some(dir) = wpt_fonts_dir() else { return };
    let mut database = cosmic_text::fontdb::Database::new();
    database.load_font_data(std::fs::read(dir.join("resources/COLR-palettes-test-font.ttf")).unwrap());
    let id = database.faces().next().unwrap().id;
    let mut fonts = cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), database);
    let font = fonts.get_font(id, cosmic_text::Weight::NORMAL).unwrap();
    let glyph = font.as_swash().charmap().map('A');
    let palettes: Vec<Vec<[u8; 4]>> = font.as_swash().color_palettes()
        .map(|palette| (0..palette.len()).map(|entry| palette.get(entry)).collect()).collect();
    assert!(palettes.len() > 2);
    let key = cosmic_text::CacheKey::new(id, glyph, 48.0, (0.0, 0.0), cosmic_text::Weight::NORMAL,
        cosmic_text::CacheKeyFlags::empty()).0;
    let mut cache = webcanvas::fonts::GlyphRasterCache::new();
    let mut context = swash::scale::ScaleContext::new();
    for (index, colors) in palettes.iter().enumerate() {
        let options = webcanvas::fonts::GlyphRasterOptions {
            palette: webcanvas::fonts::intern_glyph_palette(colors), ..Default::default() };
        let ours = cache.image(&mut fonts, key, options).clone().unwrap();
        let mut scaler = context.builder(font.as_swash()).size(48.0).hint(true).build();
        let expected = swash::scale::Render::new(&[swash::scale::Source::ColorOutline(index as u16)])
            .format(swash::zeno::Format::Alpha).render(&mut scaler, glyph).unwrap();
        assert_eq!((ours.placement.left, ours.placement.top, ours.placement.width, ours.placement.height),
            (expected.placement.left, expected.placement.top, expected.placement.width, expected.placement.height));
        assert_eq!(ours.content, expected.content);
        let differing: Vec<_> = ours.data.iter().zip(&expected.data).enumerate()
            .filter(|(_, (a, b))| a != b).map(|(at, (a, b))| (at, *a, *b)).take(8).collect();
        let plain = cache.image(&mut fonts, key, Default::default()).clone().unwrap();
        assert!(ours.data == expected.data, "palette {index}: {} bytes, first {differing:?}; \
            default path equals expected: {}", ours.data.len(), plain.data == expected.data && index == 0);
    }
}

#[test]
fn font_palette_computes_inherits_and_survives_the_font_shorthand() {
    let mut style = crate::types::ComputedStyle::default();
    assert_eq!(style.font.font_palette, "normal");
    crate::css::apply_property(&mut style, "font-palette", "Dark");
    assert_eq!(style.font.font_palette, "dark");
    crate::css::apply_property(&mut style, "font-palette", "none");
    assert_eq!(style.font.font_palette, "dark", "invalid values are dropped");
    crate::css::apply_property(&mut style, "font", "50px colr");
    assert_eq!(style.font.font_palette, "dark", "`font` does not reset font-palette");
    crate::css::apply_property(&mut style, "font-palette", "--Pitchfork");
    let mut child = crate::types::ComputedStyle::default();
    child.inherit_from(&style);
    assert_eq!(child.font.font_palette, "--Pitchfork");
}

/// `@font-palette-values` takes its place in `cssRules`, so `deleteRule` and
/// `insertRule` indices line up (WPT `palette-values-rule-delete` deletes
/// index 1 after an `@font-face`).
#[test]
fn palette_values_rules_sit_in_the_cssom_rule_list() {
    let mut sheet = crate::css::Stylesheet::default();
    sheet.parse_and_add("@font-face { font-family: X; src: url(x.ttf); } \
        @font-palette-values --MyPalette { font-family: X; base-palette: 1; } p { color: red }");
    let rules = sheet.css_rules();
    assert_eq!(rules.len(), 3, "{rules:?}");
    assert_eq!(rules[1], "@font-palette-values --MyPalette { font-family: X; base-palette: 1; }");
    sheet.delete_rule(1).unwrap();
    assert!(sheet.font_palette_values.is_empty());
    assert_eq!(sheet.css_rules().len(), 2);
    sheet.insert_rule("@font-palette-values --B { override-colors: 0 #00ff00 }", 0).unwrap();
    assert_eq!(sheet.font_palette_values[0].override_colors_text(), "0 rgb(0, 255, 0)");
    assert!(sheet.css_rules()[0].starts_with("@font-palette-values --B"));
}

/// WPT `font-palette-empty-font-family`: `font-family: ""` is a valid
/// `@font-face` and `@font-palette-values` family, matched by `font: 48px ''`.
#[test]
fn empty_string_font_family_registers_and_takes_its_palette() {
    let Some(dir) = wpt_fonts_dir() else { return };
    let url = font_url(&dir, "COLR-palettes-test-font.ttf");
    let page = |family: &str| render_html(&format!("<style>body{{margin:0}} \
        @font-face {{ font-family: \"{family}\"; src: url({url}); }} \
        @font-palette-values --MyPalette {{ font-family: \"{family}\"; base-palette: 1; }}</style>\
        <div style=\"font: 48px '{family}'; font-palette: --MyPalette;\">A</div>"));
    let mut style = crate::types::ComputedStyle::default();
    crate::css::apply_property(&mut style, "font", "48px ''");
    assert_eq!(style.font.font_family, "\"\"", "the shorthand keeps the empty family");
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(&format!("<style>@font-face {{ font-family: \"\"; src: url({url}); }}</style>\
        <p style=\"font: 48px ''\">A</p>"), 120.0);
    super::harness::finish_pending_document_fonts(&mut renderer, &mut doc, 120.0);
    assert!(renderer.font_system.db().faces().any(|face| face.families.iter().any(|(name, _)| name.is_empty())),
        "the empty family is registered");
    let empty = page("");
    let named = page("COLR-test-font");
    assert!(colors(&named).len() > 1);
    let differing = empty.pixels().iter().zip(named.pixels()).filter(|(a, b)| a != b).count();
    assert_eq!(differing, 0, "the empty family draws the color glyph with palette 1: {:?}", colors(&empty));
}

/// WPT `font-palette-31`: one file under two `@font-face` families, each with
/// its own `--MyPalette` base palette; `A` (family 1's unicode-range) takes
/// palette 5 and `B` (family 2) palette 2 within one text run.
#[test]
fn one_file_under_two_families_takes_each_familys_palette() {
    let Some(dir) = wpt_fonts_dir() else { return };
    let url = font_url(&dir, "COLR-palettes-test-font.ttf");
    let faces = format!("@font-face {{ font-family: COLR-test-font1; src: url({url}); unicode-range: U+41; }} \
        @font-face {{ font-family: COLR-test-font2; src: url({url}); }} \
        @font-face {{ font-family: COLR-test-font; src: url({url}); }} \
        @font-palette-values --MyPalette {{ font-family: COLR-test-font1; base-palette: 5; }} \
        @font-palette-values --MyPalette {{ font-family: COLR-test-font2; base-palette: 2; }} \
        @font-palette-values --P5 {{ font-family: COLR-test-font; base-palette: 5; }} \
        @font-palette-values --P2 {{ font-family: COLR-test-font; base-palette: 2; }}");
    let test = render_html(&format!("<style>body{{margin:0}} {faces}</style><div style=\"font: 48px \
        'COLR-test-font1', 'COLR-test-font2'; font-palette: --MyPalette;\">AB</div>"));
    let reference = render_html(&format!("<style>body{{margin:0}} {faces}</style><div style=\"font: 48px \
        'COLR-test-font';\"><span style=\"font-palette: --P5\">A</span><span style=\"font-palette: --P2\">B</span></div>"));
    // Diagnostics: the shaped glyph faces of the run against its spans.
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html(&format!("<style>{faces}</style><p style=\"font-family: \
        'COLR-test-font1', 'COLR-test-font2'\">AB</p>"), 120.0);
    super::harness::finish_pending_document_fonts(&mut renderer, &mut doc, 120.0);
    let fonts = &mut renderer.font_system;
    let mut style = crate::types::ComputedStyle::default();
    style.font.font_palette = "--MyPalette".into();
    let compiled = crate::fonts::compile_variant_features(
        crate::fonts::variant_feature_key(&style), None);
    let attrs = cosmic_text::Attrs::new().font_features((*compiled.features).clone());
    let spans = crate::layout::inline_layout::resolved_css_font_spans(fonts, "AB",
        "'COLR-test-font1', 'COLR-test-font2'", &attrs, Default::default());
    let span_ids: Vec<_> = spans.iter().map(|span| (span.text, span.resolved.as_ref()
        .map(|face| (face.physical_face_id, face.shaping_face_id)))).collect();
    let mut buffer = cosmic_text::Buffer::new(fonts, cosmic_text::Metrics::new(48.0, 60.0));
    buffer.set_rich_text(spans.iter().map(|span| (span.text, span.attrs.as_attrs())), &attrs,
        cosmic_text::Shaping::Advanced, None);
    buffer.shape_until_scroll(fonts, false);
    let glyphs: Vec<_> = buffer.layout_runs().flat_map(|run| run.glyphs.iter())
        .map(|glyph| glyph.physical((0.0, 0.0), 1.0).cache_key).collect();
    let glyph_ids: Vec<_> = glyphs.iter().map(|key| (key.font_id,
        crate::layout::inline_layout::resolve_shaped_glyph_synthesis(fonts, *key, &spans,
            attrs.weight, attrs.style, Default::default()).palette,
        spans.iter().map(|span| span.attrs.font_features.features.len()).collect::<Vec<_>>())).collect();
    let differing = test.data().chunks_exact(4).zip(reference.data().chunks_exact(4))
        .filter(|(a, b)| a != b).count();
    assert_eq!(differing, 0, "spans {span_ids:?} glyphs {glyph_ids:?}");
}
