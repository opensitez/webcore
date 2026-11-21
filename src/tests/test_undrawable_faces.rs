//! css-fonts-4 §5: a face whose glyphs the rasterizer cannot draw is not an
//! available face. macOS 26's PingFang keeps its outlines only in Apple's
//! `hvgl` table; bound by the `lang=zh` generic it shaped whole runs, Latin
//! included, into blank lines (zh.wikipedia.org). Matching must move on to
//! the next family and then to system fallback (`fonts::face_is_drawable`).
//! The predicate is general: the tests below use Latin and Hebrew faces with
//! their outlines removed, through every path that binds a face: a named
//! family, `local()`, a `url()` web font and the system fallback cascade.

use crate::layout::inline_layout::{resolve_css_family, ResolvedFamily};

fn read_font(path: &std::path::Path) -> Option<Vec<u8>> {
    let data = std::fs::read(path).ok();
    if data.is_none() { eprintln!("{} is missing; skipping", path.display()); }
    data
}

fn ahem() -> Option<Vec<u8>> {
    read_font(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data/wpt/wpt/fonts/Ahem.ttf"))
}

/// `data` (a font or collection) with every `glyf` table renamed, to a tag
/// that keeps the directory sorted: `cmap`, `hmtx` and the line metrics stay,
/// the outlines are gone, as in an hvgl-only face.
fn without_outlines(mut data: Vec<u8>) -> Vec<u8> {
    let read32 = |data: &[u8], at: usize| u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) as usize;
    let offsets: Vec<usize> = if &data[..4] == b"ttcf" {
        (0..read32(&data, 8)).map(|face| read32(&data, 12 + 4 * face)).collect()
    } else { vec![0] };
    for offset in offsets {
        let tables = u16::from_be_bytes([data[offset + 4], data[offset + 5]]) as usize;
        for record in 0..tables {
            let at = offset + 12 + 16 * record;
            if &data[at..at + 4] == b"glyf" { data[at..at + 4].copy_from_slice(b"glyz"); }
        }
    }
    data
}

fn data_url(data: &[u8]) -> String {
    use base64::Engine;
    format!("data:font/ttf;base64,{}", base64::engine::general_purpose::STANDARD.encode(data))
}

/// Dark pixels painted for `html` (black text on white) at 400×120, after
/// any web fonts have loaded.
fn dark_pixels(renderer: &mut crate::Renderer, html: &str) -> usize {
    let mut doc = renderer.load_html_vp(html, 400.0, 120.0);
    super::harness::finish_pending_document_fonts(renderer, &mut doc, 400.0);
    let mut pixmap = tiny_skia::Pixmap::new(400, 120).unwrap();
    pixmap.fill(tiny_skia::Color::WHITE);
    renderer.render(&mut doc, &mut pixmap, 1.0);
    pixmap.pixels().iter().filter(|pixel| pixel.red() < 128 && pixel.alpha() > 128).count()
}

/// A system font set plus Ahem without outlines, installed as the family
/// `TestUndrawable` (PostScript name `TestUndrawable-Regular`).
fn with_hollow_family(hollow: Vec<u8>) -> cosmic_text::FontSystem {
    let mut fonts = webcanvas::fonts::new_font_system();
    let before: Vec<_> = fonts.db().faces().map(|face| face.id).collect();
    fonts.db_mut().load_font_data(hollow);
    let added: Vec<_> = fonts.db().faces().filter(|face| !before.contains(&face.id)).cloned().collect();
    for mut face in added {
        fonts.db_mut().remove_face(face.id);
        face.families = vec![("TestUndrawable".into(), fontdb::Language::English_UnitedStates)];
        face.post_script_name = "TestUndrawable-Regular".into();
        fonts.db_mut().push_face_info(face);
    }
    fonts
}

#[test]
fn face_without_outlines_is_skipped_and_text_still_paints() {
    let Some(ahem) = ahem() else { return; };
    let hollow = without_outlines(ahem.clone());
    assert!(crate::fonts::font_data_is_drawable(&ahem, 0));
    assert!(!crate::fonts::font_data_is_drawable(&hollow, 0), "cmap without outline tables");

    let fonts = with_hollow_family(hollow.clone());
    let id = fonts.db().faces().find(|face| face.families.iter().any(|(name, _)| name == "TestUndrawable")).unwrap().id;
    assert!(!crate::fonts::face_is_drawable(fonts.db(), id));
    crate::layout::inline_layout::reset_font_family_caches();
    assert!(!matches!(resolve_css_family(&fonts, "\"TestUndrawable\", serif"),
        ResolvedFamily::Named(name) if &*name == "TestUndrawable"), "an undrawable family is not available");

    // Before the fix every cluster bound the hollow face (its cmap covers
    // them): the line kept its size and painted nothing. Each path must fall
    // through to `serif`.
    let mut renderer = crate::Renderer::from_font_system(fonts);
    let reference = dark_pixels(&mut renderer,
        "<body style='margin:0'><div style='font:40px serif;color:black'>Hollow XXXX</div>");
    assert!(reference > 400, "serif paints: {reference}");
    let named = dark_pixels(&mut renderer,
        "<body style='margin:0'><div style='font:40px \"TestUndrawable\", serif;color:black'>Hollow XXXX</div>");
    assert!(named * 2 > reference, "named family: {named} vs serif {reference}");
    // css-fonts-4 §4.3.2: an unusable `local()` face fails like a missing one.
    let local = dark_pixels(&mut renderer, "<style>@font-face{font-family:LocalHollow;\
        src:local('TestUndrawable-Regular')}</style><body style='margin:0'>\
        <div style='font:40px LocalHollow, serif;color:black'>Hollow XXXX</div>");
    assert!(local * 2 > reference, "local(): {local} vs serif {reference}");
    // A downloaded web font whose file has no outlines.
    let web = dark_pixels(&mut renderer, &format!("<style>@font-face{{font-family:WebHollow;\
        src:url({})}}</style><body style='margin:0'>\
        <div style='font:40px WebHollow, serif;color:black'>Hollow XXXX</div>", data_url(&hollow)));
    assert!(web * 2 > reference, "url(): {web} vs serif {reference}");
}

/// The system fallback cascade with no CSS family for the script: Hebrew
/// in Helvetica (which has no Hebrew) falls back through CoreText's list,
/// whose first entry is Lucida Grande. With Lucida Grande's outlines removed
/// the cascade must skip it (`ChromeMacFallback` forbids undrawable
/// families) and draw with the next face.
#[cfg(target_os = "macos")]
#[test]
fn undrawable_face_early_in_the_fallback_cascade_is_skipped() {
    let mut fonts = webcanvas::fonts::new_font_system();
    let lucida: Vec<_> = fonts.db().faces()
        .filter(|face| face.families.iter().any(|(name, _)| name == "Lucida Grande"))
        .map(|face| (face.id, face.source.clone())).collect();
    let Some(path) = lucida.iter().find_map(|(_, source)| match source {
        fontdb::Source::File(path) | fontdb::Source::SharedFile(path, _) => Some(path.clone()),
        _ => None,
    }) else { eprintln!("Lucida Grande is not installed; skipping"); return; };
    if !fonts.db().faces().any(|face| face.families.iter().any(|(name, _)| name == "Helvetica")) { return; }
    let Some(data) = read_font(&path) else { return; };
    for (id, _) in &lucida { fonts.db_mut().remove_face(*id); }
    fonts.db_mut().load_font_data(without_outlines(data));
    let hollow: Vec<_> = fonts.db().faces()
        .filter(|face| face.families.iter().any(|(name, _)| name == "Lucida Grande")).map(|face| face.id).collect();
    assert!(!hollow.is_empty() && hollow.iter().all(|id| !crate::fonts::face_is_drawable(fonts.db(), *id)));
    let mut renderer = crate::Renderer::from_font_system(fonts);
    let painted = dark_pixels(&mut renderer,
        "<body style='margin:0'><div style='font:40px Helvetica;color:black'>שלום עולם</div>");
    assert!(painted > 400, "Hebrew past an undrawable Lucida Grande must paint: {painted}");
}

/// The coordinator's repro: under `lang=zh` the language generic is PingFang
/// SC, undrawable on macOS 26/27. The whole run, Latin and Han, must paint as
/// it does without `lang`. The authored stack `"PingFang SC", "Microsoft
/// YaHei", "Noto Sans CJK SC", sans-serif` is the generic's list before the
/// installed fallbacks (Hiragino Sans GB, Heiti) were added: it still paints
/// through the predicate alone, so the list order is a preference, not what
/// makes the text visible.
#[test]
fn lang_zh_run_with_latin_and_han_paints_glyphs() {
    let mut renderer = crate::Renderer::new();
    // The bug needs an installed PingFang the rasterizer cannot draw.
    let pingfang = renderer.font_system.db().faces()
        .find(|face| face.families.iter().any(|(name, _)| name == "PingFang SC")).map(|face| face.id);
    if !pingfang.is_some_and(|id| !crate::fonts::face_is_drawable(renderer.font_system.db(), id)) {
        eprintln!("no undrawable PingFang SC installed; skipping");
        return;
    }
    let html = |attrs: &str| format!("<body style='margin:0;font-size:20px;color:black'>\
        <p {attrs}>zh: 欢迎来到维基百科</p>");
    let plain = dark_pixels(&mut renderer, &html(""));
    assert!(plain > 200, "baseline text paints: {plain}");
    for attrs in ["lang=zh", "lang=zh-CN", "lang=zh-Hans", "lang=zh-TW",
        "style='font-family:\"PingFang SC\", sans-serif'", "style='font-family:\"PingFang TC\"'",
        "style='font-family:\"PingFang SC\", \"Microsoft YaHei\", \"Noto Sans CJK SC\", sans-serif'",
        "style='font-family:\"PingFang TC\", \"Microsoft JhengHei\", \"Noto Sans CJK TC\", sans-serif'",
        "style='font-family:Helvetica'"] {
        let painted = dark_pixels(&mut renderer, &html(attrs));
        assert!(painted * 2 > plain, "{attrs}: {painted} dark pixels vs {plain} without lang");
    }
    // The family the run binds is one the rasterizer draws.
    let doc = renderer.load_html("<p id=p lang=zh-CN>zh</p>", 400.0);
    let style = doc.get_computed_style(doc.get_element_by_id("p").unwrap()).unwrap();
    if let ResolvedFamily::Named(name) = resolve_css_family(&renderer.font_system, &style.font.font_family) {
        let face = renderer.font_system.db().faces()
            .find(|face| face.families.iter().any(|(family, _)| family.as_str() == &*name)).unwrap().id;
        assert!(crate::fonts::face_is_drawable(renderer.font_system.db(), face), "{name}");
    }
}
