use super::*;
use std::cell::Cell;

thread_local! {
    static REFERENCE: Cell<bool> = const { Cell::new(false) };
    static DISCARDED_CLONES: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn reference_enabled() -> bool { REFERENCE.with(Cell::get) }

// Frozen original constructor followed by the original span-site overwrite.
pub(super) fn reference_resolve(face: &FamilyFace, synthesis: FontSynthesis,
    bound_attrs: AttrsOwned) -> ResolvedFace {
    let request = FontRequest { synthesis, ..face.request };
    let missing_bold = face.capabilities.missing_bold(request.weight);
    let missing_style = request.style != cosmic_text::Style::Normal
        && face.capabilities.style == cosmic_text::Style::Normal;
    DISCARDED_CLONES.with(|count| count.set(count.get() + 1));
    let mut resolved = ResolvedFace {
        physical_face_id: face.id, shaping_face_id: face.shaping_face_id,
        physical_weight: face.physical_weight,
        physical_style: face.physical_style, bound_attrs: face.attrs.clone(),
        request, capabilities: face.capabilities, missing_bold, missing_style,
        raster_options: synthesis.resolve(missing_bold, missing_style, request.style),
    };
    resolved.bound_attrs = bound_attrs;
    resolved
}

fn measure<T>(reference: bool, operation: impl FnOnce() -> T) -> (T, usize) {
    struct Restore(bool, usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            REFERENCE.with(|value| value.set(self.0));
            DISCARDED_CLONES.with(|value| value.set(self.1));
        }
    }
    let _restore = Restore(REFERENCE.with(|value| value.replace(reference)),
        DISCARDED_CLONES.with(|value| value.replace(0)));
    let result = operation();
    (result, DISCARDED_CLONES.with(Cell::get))
}

fn assert_resolved(actual: &ResolvedFace, expected: &ResolvedFace) {
    assert_eq!(actual.physical_face_id, expected.physical_face_id);
    assert_eq!(actual.shaping_face_id, expected.shaping_face_id);
    assert_eq!(actual.physical_weight, expected.physical_weight);
    assert_eq!(actual.physical_style, expected.physical_style);
    assert_eq!(actual.bound_attrs, expected.bound_attrs);
    assert_eq!(actual.request, expected.request);
    assert_eq!(actual.capabilities, expected.capabilities);
    assert_eq!(actual.missing_bold, expected.missing_bold);
    assert_eq!(actual.missing_style, expected.missing_style);
    assert_eq!(actual.raster_options, expected.raster_options);
}

#[test]
fn prepared_binding_matches_original_constructor_and_removes_discarded_clones() {
    let mut features = cosmic_text::FontFeatures::new();
    for i in 0..16 {
        let tag: [u8; 4] = format!("{i:04}").as_bytes().try_into().unwrap();
        features.set(cosmic_text::FeatureTag::new(&tag), i);
    }
    let source = AttrsOwned::new(&Attrs::new().family(fontdb::Family::Name("Original"))
        .metadata(11).font_features(features));
    let face = FamilyFace {
        id: fontdb::ID::dummy(), shaping_face_id: fontdb::ID::dummy(), attrs: source.clone(),
        ranges: vec![(0, 0x10ffff)], features: None,
        request: FontRequest { weight: Weight::BOLD, style: cosmic_text::Style::Italic,
            synthesis: FontSynthesis::default(), axes: Default::default() },
        physical_weight: Weight::NORMAL, physical_style: cosmic_text::Style::Normal,
        capabilities: FaceCapabilities { source: FaceCapabilitySource::CssDescriptor,
            weight_range: [400., 400.], style: cosmic_text::Style::Normal,
            weight_axis: Some([100., 900.]), auto_weight: false, slant_range: None,
            slant_axis: None, width_range: None, descriptor_slant: None },
    };
    let candidate = AttrsOwned::new(&Attrs::new().family(fontdb::Family::Name("Prepared"))
        .weight(Weight::NORMAL).metadata(37));
    assert_ne!(source, candidate);
    for policy in [FontSynthesis::default(),
        FontSynthesis { weight: false, ..Default::default() },
        FontSynthesis { style: webcanvas::fonts::FontSynthesisStyle::None, ..Default::default() }] {
        let (old, old_work) = measure(true, || (0..64)
            .map(|_| face.resolve_synthesis_with_attrs(policy, candidate.clone())).collect::<Vec<_>>());
        let (new, new_work) = measure(false, || (0..64)
            .map(|_| face.resolve_synthesis_with_attrs(policy, candidate.clone())).collect::<Vec<_>>());
        assert_eq!((old_work, new_work), (64, 0));
        for (actual, expected) in new.iter().zip(&old) { assert_resolved(actual, expected); }
        assert_eq!(face.attrs, source, "supplied attrs must not mutate source face binding");
        let expected = reference_resolve(&face, policy, source.clone());
        assert_resolved(&face.resolve_synthesis(policy), &expected);
    }
}

#[test]
fn prepared_binding_cold_spans_and_glyph_layout_match_original_overwrite() {
    use crate::layout::inline_layout::resolved_css_font_spans;
    use cosmic_text::{Buffer, Metrics, Shaping};
    let seed = crate::layout::inline_layout::cache_test_font_system(false);
    let database = seed.db().clone();
    for range in [None, Some("U+41") ] {
        for text in ["AV office", "A\u{0301}B", "A\u{1f600}B", ""] {
            let run = |reference| {
                // Independent FontSystem/cache from identical source database, never replay.
                let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), database.clone());
                let id = fonts.db().faces().next().unwrap().id;
                record_css_face(&mut fonts, id, &crate::css::FontFaceDecl {
                    family: "Rune Cache Fixture".into(), weight: Some("400".into()),
                    unicode_range: range.map(str::to_owned),
                    feature_settings: Some("'liga' off, 'kern' on".into()), ..Default::default()
                });
                let mut features = cosmic_text::FontFeatures::new();
                features.set(cosmic_text::FeatureTag::new(b"liga"), 1);
                let attrs = Attrs::new().family(fontdb::Family::Name("Rune Cache Fixture"))
                    .weight(Weight::BOLD).style(cosmic_text::Style::Italic)
                    .metadata(37).font_features(features);
                let (spans, work) = measure(reference, || resolved_css_font_spans(
                    &mut fonts, text, "Rune Cache Fixture, Missing", &attrs, FontSynthesis::default()));
                let mut buffer = Buffer::new(&mut fonts, Metrics::new(24., 30.));
                buffer.set_rich_text(spans.iter().map(|span| (span.text, span.attrs.as_attrs())),
                    &attrs, Shaping::Advanced, None);
                buffer.shape_until_scroll(&mut fonts, false);
                if !text.is_empty() {
                    assert!(buffer.layout_runs().any(|run| !run.glyphs.is_empty()),
                        "nonempty fixture must shape glyphs before parity comparison");
                }
                let glyphs: Vec<_> = buffer.layout_runs().map(|run|
                    (run.line_w.to_bits(), format!("{:?}", run.glyphs))).collect();
                (spans, glyphs, work)
            };
            let (old_spans, old_glyphs, old_work) = run(true);
            let (new_spans, new_glyphs, new_work) = run(false);
            assert_eq!(old_spans.len(), new_spans.len());
            assert_eq!(new_work, 0);
            if !text.is_empty() { assert!(old_work > 0, "exercise the old discarded clone"); }
            else { assert_eq!(old_work, 0); }
            for (actual, expected) in new_spans.iter().zip(&old_spans) {
                assert_eq!(actual.text, expected.text);
                assert_eq!(actual.attrs, expected.attrs);
                match (&actual.resolved, &expected.resolved) {
                    (Some(actual), Some(expected)) => assert_resolved(actual, expected),
                    (None, None) => {},
                    _ => panic!("selected/fallback binding changed"),
                }
            }
            assert_eq!(new_glyphs, old_glyphs, "cold shaping geometry/identity must match");
        }
    }
}
