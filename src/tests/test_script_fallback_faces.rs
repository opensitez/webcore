//! System fallback for scripts the primary face lacks follows CoreText's
//! ordinary cascade, as Chrome does on macOS. cosmic-text's own table listed
//! Ayuthaya (a fixed-pitch face) for Thai, so th.wikipedia drew every Thai
//! letter spaced out, ~14% wider than Chrome, and Gujarati/Telugu/Gurmukhi
//! took the older Sangam/MN faces. Chrome 157 (sitesr2/t_scripts.html): each
//! `sans-serif` run is exactly as wide as the run in the face named below.

#[cfg(target_os = "macos")]
#[test]
fn script_fallback_uses_coretext_ordinary_cascade_faces() {
    let fonts = webcanvas::fonts::new_font_system();
    let has = |name: &str| fonts.db().faces().any(|face| face.families.iter().any(|(family, _)| family == name));
    let cases = [
        ("thai", "Thonburi", "เว็บเบราว์เซอร์ภาษาไทย"),
        ("guj", "Kohinoor Gujarati", "વેબબ્રાઉઝર"),
        ("telu", "Kohinoor Telugu", "వెబ్బ్రౌజర్"),
        ("beng", "Kohinoor Bangla", "ওয়েবব্রাউজার"),
        ("taml", "Tamil Sangam MN", "இணையஉலாவி"),
    ];
    let cases: Vec<_> = cases.into_iter().filter(|(_, face, _)| has(face)).collect();
    if cases.is_empty() { return; }
    let mut renderer = crate::Renderer::from_font_system(fonts);
    let mut html = String::from("<style>body{margin:0}div{width:max-content;font-size:24px}</style>");
    for (id, face, text) in &cases {
        html += &format!("<div id={id}-fb style='font-family:Helvetica'>{text}</div>\
            <div id={id}-face style=\"font-family:'{face}'\">{text}</div>");
    }
    let doc = renderer.load_html(&html, 800.0);
    let width = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap().w;
    for (id, face, _) in &cases {
        let (fallback, named) = (width(&format!("{id}-fb")), width(&format!("{id}-face")));
        assert!((fallback - named).abs() < 0.6, "{id}: fallback run {fallback}px, {face} {named}px");
    }
}

/// The CoreText-derived face for each script is installed, drawable and
/// covers the script's sample (else the list keeps cosmic-text's faces).
#[cfg(target_os = "macos")]
#[test]
fn coretext_script_faces_are_installed_drawable_and_cover_their_sample() {
    use unicode_script::Script as S;
    let fonts = webcanvas::fonts::new_font_system();
    let db = fonts.db();
    for script in [S::Thai, S::Devanagari, S::Bengali, S::Gujarati, S::Telugu, S::Tamil, S::Gurmukhi,
        S::Kannada, S::Malayalam, S::Khmer, S::Lao, S::Sinhala, S::Myanmar, S::Ethiopic, S::Tibetan, S::Armenian]
    {
        let sample = crate::renderer::coretext_cascade::sample(script).expect("sample");
        let Some(family) = crate::renderer::coretext_cascade::family_for(&sample) else { continue };
        if family.starts_with('.') { continue; }
        let Some(face) = db.faces().find(|face| face.families.iter().any(|(name, _)| *name == family)) else {
            continue; // not in fontdb: the cluster keeps cosmic-text's list
        };
        assert!(crate::fonts::face_is_drawable(db, face.id), "{script:?}: {family} is not drawable");
        let covers = db.with_face_data(face.id, |data, index| {
            let font = swash::FontRef::from_index(data, index as usize)?;
            let charmap = font.charmap();
            Some(sample.chars().all(|ch| charmap.map(ch) != 0))
        }).flatten();
        assert_eq!(covers, Some(true), "{script:?}: {family} lacks {sample}");
    }
    // Thai is the regression: CoreText's ordinary cascade is Thonburi, not
    // the fixed-pitch Ayuthaya cosmic-text listed.
    if let Some(thai) = crate::renderer::coretext_cascade::family_for("กขค") {
        assert_ne!(thai, "Ayuthaya");
    }
}

/// The face each span of `text` binds in `families` on the system font set.
#[cfg(target_os = "macos")]
fn span_faces(fonts: &mut cosmic_text::FontSystem, families: &str, text: &str) -> Vec<(String, String)> {
    let attrs = cosmic_text::Attrs::new();
    crate::layout::inline_layout::resolved_css_font_spans(fonts, text, families, &attrs,
        webcanvas::fonts::FontSynthesis::default()).into_iter().map(|span| {
            let family = match span.attrs.family_owned.as_family() {
                cosmic_text::Family::Name(name) => name.to_owned(),
                other => format!("{other:?}"),
            };
            (span.text.to_owned(), family)
        }).collect()
}

/// Chrome's macOS fallback asks CoreText for the text being shaped, from the
/// run's primary font (`CTFontCreateForString`): Arabic "ب" takes Geeza Pro,
/// also from a primary CoreText does not know (Ahem), where the per-script
/// sample (U+0620, which Geeza Pro lacks) sent every Arabic letter to Noto
/// Nastaliq Urdu (WPT css-text `eol-spaces-bidi-003`, aljazeera).
#[cfg(target_os = "macos")]
#[test]
fn coretext_fallback_follows_the_cluster_not_a_script_sample() {
    use crate::renderer::coretext_cascade::family_for_cluster;
    let mut fonts = webcanvas::fonts::new_font_system();
    let has = |fonts: &cosmic_text::FontSystem, name: &str|
        fonts.db().faces().any(|face| face.families.iter().any(|(family, _)| family == name));
    if !has(&fonts, "Geeza Pro") { return; }
    assert_eq!(family_for_cluster("Ahem", "ب").as_deref(), Some("Geeza Pro"));
    // A rare letter's answer is its own; it does not move common letters.
    let _ = family_for_cluster("Helvetica", "\u{0620}");
    assert_eq!(family_for_cluster("Helvetica", "ب").as_deref(), Some("Geeza Pro"));
    if has(&fonts, "Thonburi") {
        assert_eq!(family_for_cluster("Helvetica", "ก").as_deref(), Some("Thonburi"));
    }
    // One run of Latin and Arabic: the CSS face keeps the Latin, the
    // CoreText face binds the Arabic, through the shared span resolution.
    let spans = span_faces(&mut fonts, "Helvetica", "abc بيت");
    assert!(spans.iter().any(|(text, face)| text.contains('a') && face == "Helvetica"), "{spans:?}");
    assert!(spans.iter().any(|(text, face)| text.contains('ب') && face == "Geeza Pro"), "{spans:?}");
}
