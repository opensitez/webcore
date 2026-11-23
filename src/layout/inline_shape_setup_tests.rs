use super::*;
use std::cell::Cell;

thread_local! {
    static FIRST_FACE_RETURNS: Cell<Option<usize>> = const { Cell::new(None) };
}

pub(super) fn record_first_face_return() {
    FIRST_FACE_RETURNS.with(|count| {
        if let Some(value) = count.get() { count.set(Some(value + 1)); }
    });
}

struct FirstFaceScope(Option<usize>, bool);
impl FirstFaceScope {
    fn enter() -> Self {
        Self(FIRST_FACE_RETURNS.with(|count| count.replace(Some(0))),
            INLINE_SHAPE_BASELINE.with(|flag| flag.replace(false)))
    }
}
impl Drop for FirstFaceScope {
    fn drop(&mut self) {
        FIRST_FACE_RETURNS.with(|count| count.set(self.0));
        INLINE_SHAPE_BASELINE.with(|flag| flag.set(self.1));
    }
}

fn exact_spans(actual: &[ResolvedCssFontSpan<'_>], expected: &[ResolvedCssFontSpan<'_>]) {
    assert_eq!(actual.len(), expected.len());
    for (a, b) in actual.iter().zip(expected) {
        assert_eq!((a.text, &a.attrs), (b.text, &b.attrs));
        match (&a.resolved, &b.resolved) {
            (Some(a), Some(b)) => {
                let crate::fonts::ResolvedFace { physical_face_id, shaping_face_id,
                    physical_weight, physical_style, bound_attrs, request,
                    capabilities, missing_bold, missing_style, raster_options } = a;
                assert_eq!((physical_face_id, shaping_face_id, physical_weight, physical_style,
                    bound_attrs, request, missing_bold, missing_style, raster_options),
                    (&b.physical_face_id, &b.shaping_face_id, &b.physical_weight, &b.physical_style,
                        &b.bound_attrs, &b.request, &b.missing_bold, &b.missing_style, &b.raster_options));
                assert_eq!(capabilities, &b.capabilities);
                assert_eq!(capabilities.weight_range.map(f32::to_bits), b.capabilities.weight_range.map(f32::to_bits));
                assert_eq!(capabilities.weight_axis.map(|range| range.map(f32::to_bits)),
                    b.capabilities.weight_axis.map(|range| range.map(f32::to_bits)));
            }
            (None, None) => {}
            _ => panic!("resolved face provenance differs"),
        }
    }
}

fn shape_selected(fs: &mut cosmic_text::FontSystem, spans: &[ResolvedCssFontSpan<'_>],
    attrs: &Attrs<'_>) -> Vec<InlineShapedRun> {
    let mut buffer = Buffer::new_empty(Metrics::new(20.0, 24.0));
    for span in spans { crate::fonts::prepare_variable_weight(fs, &span.attrs.as_attrs()); }
    buffer.set_rich_text(spans.iter().map(|span| (span.text, span.attrs.as_attrs())),
        attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(fs, false);
    buffer.layout_runs().map(|run| InlineShapedRun {
        glyphs: run.glyphs.to_vec(), width: run.line_w, rtl: run.rtl,
    }).collect()
}

fn first_face_parity<'a>(fs: &mut cosmic_text::FontSystem, text: &'a str, families: &str,
    attrs: &Attrs<'_>, eligible: bool) -> Vec<ResolvedCssFontSpan<'a>> {
    let _scope = FirstFaceScope::enter();
    let synthesis = webcanvas::fonts::FontSynthesis::default();
    let expected = {
        let _baseline = Baseline::enter();
        resolved_css_font_spans(fs, text, families, attrs, synthesis)
    };
    assert_eq!(FIRST_FACE_RETURNS.with(Cell::get), Some(0), "oracle must use original collation");
    let actual = resolved_css_font_spans(fs, text, families, attrs, synthesis);
    assert_eq!(FIRST_FACE_RETURNS.with(Cell::get), Some(usize::from(eligible)), "text={text:?}");
    exact_spans(&actual, &expected);
    if !fs.db().is_empty() {
        let old_glyphs = shape_selected(fs, &expected, attrs);
        let new_glyphs = shape_selected(fs, &actual, attrs);
        if text.chars().any(char::is_alphanumeric) {
            assert!(old_glyphs.iter().any(|run| run.width > 0.0 && !run.glyphs.is_empty()),
                "visible source must produce advancing oracle glyphs: {text:?}");
        }
        exact(&new_glyphs, &old_glyphs);
    }
    actual
}

#[test]
fn inline_shape_setup_first_face_complete_ascii_and_control_unicode() {
    let mut fs = cache_test_font_system(false);
    let family = "Rune Cache Fixture";
    for attrs in [Attrs::new().family(Family::Name(family)).metadata(7),
        Attrs::new().family(Family::Name(family)).weight(Weight::BOLD)
            .style(CTextStyle::Oblique).metadata(23)] {
        for text in ["ordinary ASCII ffi 123", "a\t\r\nb", "a\u{200d}\u{fe0f}", "\u{200c}\u{200d}"] {
            let spans = first_face_parity(&mut fs, text, family, &attrs, true);
            assert_eq!(spans.len(), 1);
            assert_eq!(spans[0].text, text);
            assert!(spans[0].resolved.is_some());
        }
        let spans = first_face_parity(&mut fs, "A\u{e000}B", family, &attrs, false);
        assert_eq!(spans.len(), 3);
        assert!(spans[1].resolved.is_none(), "missing PUA must retain unresolved provenance");
        assert!(first_face_parity(&mut fs, "", family, &attrs, false).is_empty());
    }
}

#[test]
fn inline_shape_setup_first_face_partial_fallback_ranges_and_changed_environment() {
    let mut fs = cache_test_font_system(false);
    let first = fs.db().faces().next().unwrap().id;
    let mut face = fs.db().face(first).unwrap().clone();
    face.id = fontdb::ID::dummy();
    face.families = vec![("Setup Second".into(), fontdb::Language::English_UnitedStates)];
    let second = fs.db_mut().push_face_info(face);
    let declaration = |family: &str, range: &str| crate::css::FontFaceDecl {
        family: family.into(), unicode_range: Some(range.into()), ..Default::default()
    };
    crate::fonts::record_css_face(&mut fs, first, &declaration("Rune Cache Fixture", "U+0041"));
    crate::fonts::record_css_face(&mut fs, second, &declaration("Setup Second", "U+0042"));
    let attrs = Attrs::new().family(Family::Name("Rune Cache Fixture")).metadata(41);
    let families = "Rune Cache Fixture, Setup Second";
    let spans = first_face_parity(&mut fs, "AB", families, &attrs, false);
    assert_eq!(spans.len(), 2);
    assert_eq!(spans[0].resolved.as_ref().unwrap().physical_face_id, first);
    assert_eq!(spans[1].resolved.as_ref().unwrap().physical_face_id, second);
    // A later candidate covering everything is not the first-candidate fast path.
    let spans = first_face_parity(&mut fs, "B", families, &attrs, false);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].resolved.as_ref().unwrap().physical_face_id, second);
    let count = fs.db().len();
    crate::fonts::record_css_face(&mut fs, first, &declaration("Rune Cache Fixture", "U+0041-0042"));
    assert_eq!(fs.db().len(), count);
    let spans = first_face_parity(&mut fs, "AB", families, &attrs, true);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].resolved.as_ref().unwrap().physical_face_id, first);
    let generic = Attrs::new().family(Family::Serif);
    fs.db_mut().set_serif_family("Rune Cache Fixture");
    let spans = first_face_parity(&mut fs, "B", "serif", &generic, true);
    assert_eq!(spans[0].resolved.as_ref().unwrap().physical_face_id, first);
    fs.db_mut().set_serif_family("Setup Second");
    assert_eq!(fs.db().len(), count);
    let spans = first_face_parity(&mut fs, "B", "serif", &generic, true);
    assert_eq!(spans[0].resolved.as_ref().unwrap().physical_face_id, second);
}

#[test]
fn inline_shape_setup_first_face_no_face_then_arrival() {
    let mut fs = cosmic_text::FontSystem::new_with_locale_and_db(
        "en-US".into(), fontdb::Database::new());
    let family = "Rune Cache Fixture";
    let attrs = Attrs::new().family(Family::Name(family));
    let spans = first_face_parity(&mut fs, "office", family, &attrs, false);
    assert_eq!(spans.len(), 1);
    assert!(spans[0].resolved.is_none());
    let source = cache_test_font_system(false);
    let mut face = source.db().faces().next().unwrap().clone();
    face.id = fontdb::ID::dummy();
    let id = fs.db_mut().push_face_info(face);
    let spans = first_face_parity(&mut fs, "office", family, &attrs, true);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].resolved.as_ref().unwrap().physical_face_id, id);
}

fn cluster_parity(text: &str) {
    use unicode_segmentation::UnicodeSegmentation;
    let expected: Vec<_> = text.grapheme_indices(true).collect();
    let actual = css_font_clusters(text);
    assert_eq!(actual, expected, "cluster offsets and slices for {text:?}");
    assert_eq!(actual.iter().map(|(_, cluster)| *cluster).collect::<String>(), text);
    for (offset, cluster) in actual {
        assert!(!cluster.is_empty());
        assert!(text.is_char_boundary(offset));
        assert!(text.is_char_boundary(offset + cluster.len()));
        assert_eq!(cluster.as_ptr(), text[offset..].as_ptr(), "must borrow the original input");
    }
}

#[test]
fn inline_shape_setup_css_font_clusters_all_ascii_pairs_match_unicode_oracle() {
    cluster_parity("");
    for first in 0u8..=127 {
        let single = [first];
        cluster_parity(std::str::from_utf8(&single).unwrap());
        for second in 0u8..=127 {
            let pair = [first, second];
            cluster_parity(std::str::from_utf8(&pair).unwrap());
        }
    }
    let all_ascii: String = (0u8..=127).map(char::from).collect();
    cluster_parity(&all_ascii);
    for text in ["\r\n", "\r\r\n", "\r\n\n", "\r\n\r\n", "a\r\nb\r\nc\r",
        "\0\t\r\n\x7f", "ordinary ASCII words ffi 0123456789"] {
        cluster_parity(text);
    }
    assert_eq!(css_font_clusters("a\r\nb"), [(0, "a"), (1, "\r\n"), (3, "b")]);
}

#[test]
fn inline_shape_setup_css_font_clusters_unicode_emoji_and_crlf_match_oracle() {
    for text in ["a\u{301} e\u{308}", "\u{301}a", "\u{0600}A",
        "\u{05d0}\u{05d1} Latin \u{0627}\u{0644}\u{0639}",
        "\u{1100}\u{1161}\u{11a8}", "\u{0915}\u{094d}\u{0937}",
        "\u{1f469}\u{200d}\u{1f4bb}", "\u{1f44d}\u{1f3fd}",
        "\u{1f1fa}\u{1f1f8}\u{1f1e8}\u{1f1e6}\u{1f1ef}",
        "1\u{fe0f}\u{20e3}", "x\u{200d}\u{fe0f}",
        "a\r\n\u{301}b\r\n\u{1f469}\u{200d}\u{1f4bb}\n",
        "\u{e000}\0\t\r\n\u{6c34}\u{2003}tail"] {
        cluster_parity(text);
        // Force the Unicode branch with ASCII control boundaries on both sides.
        for prefix in ["", "a\r", "a\r\n", "\0\t"] {
            for suffix in ["", "\n", "\r\nZ", "\x7f"] {
                cluster_parity(&format!("{prefix}{text}{suffix}"));
            }
        }
    }
}

struct Baseline(bool);
impl Baseline {
    fn enter() -> Self { Self(INLINE_SHAPE_BASELINE.with(|flag| flag.replace(true))) }
}
impl Drop for Baseline {
    fn drop(&mut self) { INLINE_SHAPE_BASELINE.with(|flag| flag.set(self.0)); }
}

// Deliberately retain the old constructor and explicit second shaping pass.
// Do not route this oracle through the production buffer setup helper.
fn old_shape(fs: &mut cosmic_text::FontSystem, text: &str, family: &str,
    attrs: &Attrs<'_>, metrics: Metrics, synthesis: webcanvas::fonts::FontSynthesis)
    -> Vec<InlineShapedRun> {
    let mut buffer = Buffer::new(fs, metrics);
    let spans = resolved_css_font_spans(fs, text, family, attrs, synthesis);
    for span in &spans { crate::fonts::prepare_variable_weight(fs, &span.attrs.as_attrs()); }
    buffer.set_rich_text(spans.iter().map(|span| (span.text, span.attrs.as_attrs())),
        attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(fs, false);
    buffer.layout_runs().map(|run| InlineShapedRun {
        glyphs: run.glyphs.to_vec(), width: run.line_w, rtl: run.rtl,
    }).collect()
}

fn exact(actual: &[InlineShapedRun], expected: &[InlineShapedRun]) {
    assert_eq!(actual.len(), expected.len(), "run count");
    for (a, b) in actual.iter().zip(expected) {
        assert_eq!((a.width.to_bits(), a.rtl), (b.width.to_bits(), b.rtl));
        assert_eq!(a.glyphs.len(), b.glyphs.len());
        for (a, b) in a.glyphs.iter().zip(&b.glyphs) {
            // Exhaustive destructuring makes newly added glyph fields a compile
            // error until the oracle explicitly accounts for them.
            let cosmic_text::LayoutGlyph { start, end, font_size, font_weight,
                line_height_opt, font_id, glyph_id, x, y, w, level, x_offset,
                y_offset, color_opt, metadata, cache_key_flags } = a;
            assert_eq!((start, end, font_weight, font_id, glyph_id, level,
                color_opt, metadata, cache_key_flags),
                (&b.start, &b.end, &b.font_weight, &b.font_id, &b.glyph_id,
                    &b.level, &b.color_opt, &b.metadata, &b.cache_key_flags));
            assert_eq!([font_size.to_bits(), x.to_bits(), y.to_bits(), w.to_bits(),
                x_offset.to_bits(), y_offset.to_bits()],
                [b.font_size.to_bits(), b.x.to_bits(), b.y.to_bits(), b.w.to_bits(),
                    b.x_offset.to_bits(), b.y_offset.to_bits()]);
            assert_eq!(line_height_opt.map(f32::to_bits), b.line_height_opt.map(f32::to_bits));
        }
    }
}

fn parity(fs: &mut cosmic_text::FontSystem, text: &str, family: &str,
    attrs: &Attrs<'_>, metrics: Metrics, synthesis: webcanvas::fonts::FontSynthesis) {
    let _baseline = Baseline::enter();
    // Keep face IDs and mappings identical without allowing the old sequence
    // to prewarm the actual FontSystem's shaping/fallback state.
    let mut reference = cosmic_text::FontSystem::new_with_locale_and_db(
        fs.locale().to_string(), fs.db().clone());
    let expected = old_shape(&mut reference, text, family, attrs, metrics, synthesis);
    if !text.is_empty() {
        assert!(expected.iter().any(|run| !run.glyphs.is_empty()),
            "nonempty fixture must produce oracle glyphs");
    }
    if text.chars().any(char::is_alphanumeric) {
        assert!(expected.iter().any(|run| run.width > 0.0),
            "visible fixture must produce positive oracle advance");
    }
    let scope = inline_shaping_scope(fs);
    let actual = cached_inline_shape_with_synthesis(fs, scope, text, family, attrs, metrics, synthesis);
    exact(&actual, &expected);
    let repeated = cached_inline_shape_with_synthesis(fs, scope, text, family, attrs, metrics, synthesis);
    assert!(!std::rc::Rc::ptr_eq(&actual, &repeated), "baseline must bypass result-cache hits");
    exact(&repeated, &expected);
    if !text.is_empty() {
        assert!(actual.iter().any(|run| !run.glyphs.is_empty()), "nonempty fixture must shape glyphs");
    }
    if text == "\u{e000}" {
        assert!(actual.iter().flat_map(|run| &run.glyphs).any(|glyph| glyph.glyph_id == 0),
            "the single-face Latin fixture must exercise unresolved PUA fallback");
    }
}

#[test]
fn inline_shape_setup_old_sequence_exact_multilingual_attributes() {
    let mut fs = cache_test_font_system(false);
    let family = "Rune Cache Fixture";
    for text in ["", "office ffi AV", "a\u{301} e\u{308}",
        "Latin \u{05d0}\u{05d1}\u{05d2} \u{0627}\u{0644}\u{0639}\u{0631}\u{0628}\u{064a}\u{0629}",
        "first\nsecond\r\nthird", "a\t b\t", "\u{e000}", "x\u{200d}\u{fe0f}"] {
        for size in [12.0, 31.5] {
            for style in [CTextStyle::Normal, CTextStyle::Italic, CTextStyle::Oblique] {
                let mut features = cosmic_text::FontFeatures::new();
                features.disable(cosmic_text::FeatureTag::STANDARD_LIGATURES)
                    .disable(cosmic_text::FeatureTag::KERNING);
                for attrs in [Attrs::new().family(Family::Name(family)).metadata(17),
                    Attrs::new().family(Family::Name(family)).weight(Weight::BOLD)
                        .style(style).stretch(Stretch::Condensed).metadata(29)
                        .color(cosmic_text::Color::rgb(17, 53, 91)).font_features(features)] {
                    parity(&mut fs, text, family, &attrs, Metrics::new(size, size * 1.25),
                        webcanvas::fonts::FontSynthesis::default());
                }
            }
        }
    }
}

#[test]
fn inline_shape_setup_old_sequence_font_arrival_and_same_count_environment() {
    let mut fs = cache_test_font_system(false);
    let family = "Late Setup Fixture, Rune Cache Fixture";
    let attrs = Attrs::new().family(Family::Name("Rune Cache Fixture")).metadata(31);
    let check = |fs: &mut cosmic_text::FontSystem| {
        for text in ["office ffi", "\u{e000}", "a\u{301}\n\u{05d0}"] {
            parity(fs, text, family, &attrs, Metrics::new(20.0, 24.0),
                webcanvas::fonts::FontSynthesis::default());
        }
        parity(fs, "generic ffi", "serif", &Attrs::new().family(Family::Serif),
            Metrics::new(20.0, 24.0), webcanvas::fonts::FontSynthesis::default());
    };
    check(&mut fs);
    let before = fs.db().len();
    let mut face = fs.db().faces().next().unwrap().clone();
    face.id = fontdb::ID::dummy();
    face.families = vec![("Late Setup Fixture".into(), fontdb::Language::English_UnitedStates)];
    let late_id = fs.db_mut().push_face_info(face);
    assert_eq!(fs.db().len(), before + 1);
    check(&mut fs);
    {
        let _baseline = Baseline::enter();
        let scope = inline_shaping_scope(&fs);
        let shaped = cached_inline_shape_with_synthesis(&mut fs, scope, "office", family,
            &attrs, Metrics::new(20.0, 24.0), webcanvas::fonts::FontSynthesis::default());
        let glyphs: Vec<_> = shaped.iter().flat_map(|run| &run.glyphs).collect();
        assert!(!glyphs.is_empty());
        assert!(glyphs.iter().all(|glyph| glyph.font_id == late_id),
            "arrival must change the selected face, not just the database size");
    }
    let count = fs.db().len();
    fs.db_mut().set_serif_family("Late Setup Fixture");
    fs.db_mut().set_sans_serif_family("Rune Cache Fixture");
    assert_eq!(fs.db().len(), count);
    check(&mut fs);
    fs = cosmic_text::FontSystem::new_with_locale_and_db("ar".into(), fs.db().clone());
    assert_eq!(fs.db().len(), count);
    check(&mut fs);
    reset_font_family_caches();
    check(&mut fs);
}

fn old_probe(fs: &mut cosmic_text::FontSystem, text: &str) -> fontdb::ID {
    let attrs = Attrs::new().family(Family::Serif);
    let mut buffer = Buffer::new(fs, Metrics::new(16.0, 16.0));
    buffer.set_text(text, &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(fs, false);
    buffer.layout_runs().next().unwrap().glyphs.first().unwrap().font_id
}

#[test]
fn inline_shape_setup_old_probe_matches_three_metric_fallbacks() {
    let mut fs = cache_test_font_system(false);
    fs.db_mut().set_serif_family("Absent Setup Generic");
    assert!(fs.db().query(&fontdb::Query { families: &[Family::Serif],
        weight: Weight::NORMAL, style: CTextStyle::Normal, stretch: Stretch::Normal }).is_none(),
        "must execute fallback probes rather than direct database selection");
    let mut reference = cosmic_text::FontSystem::new_with_locale_and_db(
        fs.locale().to_string(), fs.db().clone());
    let x_id = old_probe(&mut reference, "x");
    let zero_id = old_probe(&mut reference, "0");
    let font = fs.get_font(x_id, Weight::NORMAL).unwrap();
    let m = font.metrics();
    let units = f32::from(m.units_per_em);
    let expected = (m.ascent / units, -m.descent / units, m.leading.max(0.0) / units);
    let actual = measure_font_ratios(&mut fs, "serif", Weight::NORMAL,
        CTextStyle::Normal, Stretch::Normal).unwrap();
    assert_eq!([actual.0.to_bits(), actual.1.to_bits(), actual.2.to_bits()],
        [expected.0.to_bits(), expected.1.to_bits(), expected.2.to_bits()]);
    let font = fs.get_font(zero_id, Weight::NORMAL).unwrap();
    let m = font.metrics();
    let units = f32::from(m.units_per_em);
    let swash = font.as_swash();
    let advance = |ch| swash.glyph_metrics(&[]).advance_width(swash.charmap().map(ch)) / units * 16.0;
    let family = fs.db().face(zero_id).unwrap().families[0].0.clone();
    let expected = if super::has_invalid_average_char_width(&family) {
        (advance('0'), advance('0'))
    } else {
        (advance('x').max(advance('x').round()), (m.ascent / units * 16.0).round())
    };
    let actual = control_character_widths(&mut fs, "serif", 16.0,
        FontWeight::Normal, FontStyle::Normal, 100.0).unwrap();
    assert_eq!([actual.0.to_bits(), actual.1.to_bits()], [expected.0.to_bits(), expected.1.to_bits()]);
    let expected = fs.db().with_face_data(zero_id, |data, index| {
        let font = swash::FontRef::from_index(data, index as usize).unwrap();
        let m = font.metrics(&[]);
        let scale = 1.0 / f32::from(m.units_per_em);
        let usable = |value: f32| (value.is_finite() && value > 0.0).then_some(value * scale);
        let advance = |ch| {
            let glyph = font.charmap().map(ch);
            (glyph != 0).then(|| usable(font.glyph_metrics(&[]).advance_width(glyph))).flatten()
        };
        [usable(m.x_height), advance('0'), advance('\u{6c34}'),
            usable(m.cap_height).or_else(|| usable(m.ascent))].map(|v| v.map(f32::to_bits))
    }).unwrap();
    let actual = font_relative_face_ratios(&mut fs, "serif", 400, FontStyle::Normal, 100.0).horizontal;
    assert_eq!([actual.ex, actual.ch, actual.ic, actual.cap].map(|v| v.map(f32::to_bits)), expected);
}
