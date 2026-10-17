use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Weight};

#[test]
fn resolved_span_transport_preserves_request_binding_and_legacy_attrs() {
    std::thread::spawn(|| {
        use crate::layout::inline_layout::{css_font_spans, resolved_css_font_spans};
        let (mut fonts, id) = synthesis_fixture(Weight::NORMAL, cosmic_text::Style::Normal, false,
            Some(crate::css::FontFaceDecl { weight: Some("400".into()), ..Default::default() }));
        let attrs = Attrs::new().family(Family::Name("Synthesis Probe"))
            .weight(Weight::BOLD).style(cosmic_text::Style::Oblique).metadata(37);
        let policy = webcanvas::fonts::FontSynthesis::default();
        let spans = resolved_css_font_spans(&mut fonts, "AB", "Synthesis Probe", &attrs, policy);
        assert_eq!(spans.len(), 1);
        let resolved = spans[0].resolved.as_ref().unwrap();
        assert_eq!(resolved.physical_face_id, id);
        assert_eq!(resolved.request.weight, Weight::BOLD);
        assert_eq!(resolved.request.style, cosmic_text::Style::Oblique);
        assert_eq!(resolved.request.synthesis, policy);
        assert_eq!(resolved.bound_attrs, spans[0].attrs);
        assert_eq!(spans[0].attrs.as_attrs().weight, Weight::NORMAL);
        assert_eq!(spans[0].attrs.as_attrs().metadata, attrs.metadata);
        assert_eq!(spans[0].attrs.as_attrs().cache_key_flags, attrs.cache_key_flags);
        let old = css_font_spans(&mut fonts, "AB", "Synthesis Probe", &attrs);
        assert_eq!(old, spans.iter().map(|span| (span.text, span.attrs.clone())).collect::<Vec<_>>());
    }).join().unwrap();
}

#[test]
fn shaped_alias_resolves_original_css_capabilities_without_weight_flags() {
    std::thread::spawn(|| {
        use crate::layout::inline_layout::{resolved_css_font_spans, resolve_shaped_glyph_synthesis};
        let (mut fonts, id) = synthesis_fixture(Weight::NORMAL, cosmic_text::Style::Normal, true,
            Some(crate::css::FontFaceDecl { weight: Some("400".into()), ..Default::default() }));
        let attrs = Attrs::new().family(Family::Name("Synthesis Probe")).weight(Weight::BOLD);
        let policy = webcanvas::fonts::FontSynthesis::default();
        let spans = resolved_css_font_spans(&mut fonts, "AB", "Synthesis Probe", &attrs, policy);
        let resolved = spans[0].resolved.as_ref().unwrap();
        assert_eq!(resolved.physical_face_id, id);
        assert_ne!(resolved.shaping_face_id, id);
        let mut buffer = Buffer::new(&mut fonts, Metrics::new(20.0, 24.0));
        buffer.set_rich_text(&mut fonts, spans.iter().map(|span| (span.text, span.attrs.as_attrs())),
            &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut fonts, false);
        let keys: Vec<_> = buffer.layout_runs().flat_map(|run| run.glyphs.iter())
            .map(|glyph| glyph.physical((0.0, 0.0), 1.0).cache_key).collect();
        assert!(!keys.is_empty());
        for key in keys {
            assert_eq!(key.font_id, resolved.shaping_face_id);
            assert!(resolve_shaped_glyph_synthesis(&mut fonts, key, &spans,
                attrs.weight, attrs.style, policy).synthetic_bold,
                "alias weight 700 must not replace declared normal capability");
            let denied = webcanvas::fonts::FontSynthesis { weight: false, ..policy };
            assert!(!resolve_shaped_glyph_synthesis(&mut fonts, key, &spans,
                attrs.weight, attrs.style, denied).synthetic_bold);
            assert_eq!(key.flags, attrs.cache_key_flags);
        }
    }).join().unwrap();
}

#[test]
fn shaped_fallback_uses_actual_face_and_authenticated_css_descriptor() {
    std::thread::spawn(|| {
        use crate::layout::inline_layout::{resolved_css_font_spans, resolve_shaped_glyph_synthesis};
        let (mut fonts, _) = synthesis_fixture(Weight::NORMAL, cosmic_text::Style::Normal, false, None);
        let attrs = Attrs::new().family(Family::Name("Synthesis Probe"))
            .weight(Weight::BOLD).style(cosmic_text::Style::Italic);
        let policy = webcanvas::fonts::FontSynthesis::default();
        let selected = resolved_css_font_spans(&mut fonts, "A", "Synthesis Probe", &attrs, policy);
        let mut fallback = fonts.db().faces().next().unwrap().clone();
        fallback.id = fontdb::ID::dummy();
        fallback.families = vec![("True Fallback".into(), fontdb::Language::English_UnitedStates)];
        fallback.weight = Weight::BOLD;
        fallback.style = cosmic_text::Style::Italic;
        let id = fonts.db_mut().push_face_info(fallback);
        let fallback_attrs = attrs.clone().family(Family::Name("True Fallback"));
        let mut buffer = Buffer::new(&mut fonts, Metrics::new(20.0, 24.0));
        buffer.set_text(&mut fonts, "B", &fallback_attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut fonts, false);
        let key = buffer.layout_runs().next().unwrap().glyphs[0].physical((0.0, 0.0), 1.0).cache_key;
        assert_eq!(key.font_id, id);
        assert_eq!(resolve_shaped_glyph_synthesis(&mut fonts, key, &selected,
            attrs.weight, attrs.style, policy), webcanvas::fonts::GlyphRasterOptions::default(),
            "real fallback bold/italic must not inherit selected regular face synthesis");
        crate::fonts::record_css_face(&mut fonts, id, &crate::css::FontFaceDecl {
            family: "True Fallback".into(), weight: Some("400".into()),
            style: Some("normal".into()), ..Default::default() });
        assert_eq!(resolve_shaped_glyph_synthesis(&mut fonts, key, &selected,
            attrs.weight, attrs.style, policy), webcanvas::fonts::GlyphRasterOptions {
                synthetic_bold: true, synthetic_italic: true,
            }, "fallback CSS capabilities, not physical metadata, are authoritative");
        let unresolved = resolved_css_font_spans(&mut fonts, "B", "Not Installed", &attrs, policy);
        assert!(unresolved[0].resolved.is_none());
        assert_eq!(unresolved[0].attrs.as_attrs().weight, attrs.weight);
        assert!(resolve_shaped_glyph_synthesis(&mut fonts, key, &unresolved,
            attrs.weight, attrs.style, policy).synthetic_bold);
    }).join().unwrap();
}

fn synthesis_fixture(weight: Weight, style: cosmic_text::Style, variable: bool,
    declaration: Option<crate::css::FontFaceDecl>) -> (FontSystem, fontdb::ID) {
    let mut database = fontdb::Database::new();
    let bytes = if variable { with_weight_axis(latin_fixture()) } else { latin_fixture() };
    database.load_font_data(bytes);
    let mut face = database.faces().next().unwrap().clone();
    face.id = fontdb::ID::dummy();
    face.families = vec![("Synthesis Probe".into(), fontdb::Language::English_UnitedStates)];
    face.weight = weight;
    face.style = style;
    let id = database.push_face_info(face);
    let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), database);
    if let Some(mut declaration) = declaration {
        declaration.family = "Synthesis Probe".into();
        super::record_css_face(&mut fonts, id, &declaration);
    }
    (fonts, id)
}

#[test]
fn synthesis_resolver_preserves_original_request_before_physical_binding() {
    std::thread::spawn(|| {
        let (mut fonts, id) = synthesis_fixture(Weight::NORMAL, cosmic_text::Style::Normal, false, None);
        let attrs = Attrs::new().family(Family::Name("Synthesis Probe"))
            .weight(Weight::BOLD).style(cosmic_text::Style::Oblique);
        let selected = super::matching_family_faces(&mut fonts, &attrs);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].attrs.as_attrs().weight, Weight::NORMAL);
        let resolved = selected[0].resolve_synthesis(webcanvas::fonts::FontSynthesis::default());
        assert_eq!(resolved.physical_face_id, id);
        assert_eq!(resolved.physical_weight, Weight::NORMAL);
        assert_eq!(resolved.physical_style, cosmic_text::Style::Normal);
        assert_eq!(resolved.request.weight, Weight::BOLD);
        assert_eq!(resolved.request.style, cosmic_text::Style::Oblique);
        assert_eq!(resolved.bound_attrs.as_attrs().weight, Weight::NORMAL);
        assert!(resolved.missing_bold && resolved.missing_style);
        assert_eq!(resolved.raster_options, webcanvas::fonts::GlyphRasterOptions {
            synthetic_bold: true, synthetic_italic: true,
        });
    }).join().unwrap();
}

#[test]
fn synthesis_resolver_css_descriptors_override_physical_weight_and_style() {
    std::thread::spawn(|| {
        for (physical_weight, physical_style, declared_weight, declared_style, bold, slant) in [
            (Weight::NORMAL, cosmic_text::Style::Normal, "700", "italic", false, false),
            (Weight::BOLD, cosmic_text::Style::Italic, "400", "normal", true, true),
            (Weight::NORMAL, cosmic_text::Style::Normal, "100 900", "oblique", false, false),
        ] {
            let declaration = crate::css::FontFaceDecl { weight: Some(declared_weight.into()),
                style: Some(declared_style.into()), ..Default::default() };
            let (mut fonts, id) = synthesis_fixture(physical_weight, physical_style, false, Some(declaration));
            let attrs = Attrs::new().family(Family::Name("Synthesis Probe"))
                .weight(Weight::BOLD).style(cosmic_text::Style::Italic);
            let selected = super::matching_family_faces(&mut fonts, &attrs);
            assert_eq!(selected.len(), 1);
            let resolved = selected[0].resolve_synthesis(webcanvas::fonts::FontSynthesis::default());
            assert_eq!(resolved.physical_face_id, id);
            assert_eq!(resolved.physical_weight, physical_weight);
            assert_eq!(resolved.capabilities.source, super::FaceCapabilitySource::CssDescriptor);
            assert_eq!((resolved.missing_bold, resolved.missing_style), (bold, slant));
            assert_eq!(resolved.raster_options, webcanvas::fonts::GlyphRasterOptions {
                synthetic_bold: bold, synthetic_italic: slant,
            }, "{declared_weight}/{declared_style}");
        }
        let (mut fonts, _) = synthesis_fixture(Weight::BOLD, cosmic_text::Style::Italic, false, None);
        let attrs = Attrs::new().family(Family::Name("Synthesis Probe"))
            .weight(Weight::BOLD).style(cosmic_text::Style::Italic);
        let resolved = super::matching_family_faces(&mut fonts, &attrs)[0]
            .resolve_synthesis(webcanvas::fonts::FontSynthesis::default());
        assert_eq!(resolved.capabilities.source, super::FaceCapabilitySource::Installed);
        assert_eq!(resolved.raster_options, webcanvas::fonts::GlyphRasterOptions::default());
        let (mut fonts, _) = synthesis_fixture(Weight::BOLD, cosmic_text::Style::Italic, false,
            Some(crate::css::FontFaceDecl::default()));
        let resolved = super::matching_family_faces(&mut fonts, &attrs)[0]
            .resolve_synthesis(webcanvas::fonts::FontSynthesis::default());
        assert!(resolved.missing_bold && resolved.missing_style,
            "omitted CSS descriptors supply normal capabilities, not the file's bold/italic metadata");
    }).join().unwrap();
}

#[test]
fn synthesis_resolver_ranges_variable_axes_and_auto_descriptors() {
    std::thread::spawn(|| {
        for (variable, descriptor, missing) in [
            (false, Some("400"), true),
            (false, Some("700"), false),
            (false, Some("100 900"), false),
            (false, Some("auto"), true),
            (true, Some("100 900"), false),
            (true, Some("100 500"), true),
            (true, Some("auto"), false),
            (true, Some("400"), true),
            (true, None, false),
        ] {
            let declaration = descriptor.map(|weight| crate::css::FontFaceDecl {
                weight: Some(weight.into()), ..Default::default()
            });
            let (mut fonts, _) = synthesis_fixture(Weight::NORMAL, cosmic_text::Style::Normal, variable, declaration);
            let attrs = Attrs::new().family(Family::Name("Synthesis Probe")).weight(Weight::BOLD);
            let selected = super::matching_family_faces(&mut fonts, &attrs);
            assert_eq!(selected.len(), 1);
            let resolved = selected[0].resolve_synthesis(webcanvas::fonts::FontSynthesis::default());
            assert_eq!(resolved.missing_bold, missing, "variable={variable} descriptor={descriptor:?}");
            assert_eq!(resolved.raster_options.synthetic_bold, missing);
            assert_eq!(resolved.request.weight, Weight::BOLD);
            assert_eq!(resolved.capabilities.weight_axis.is_some(), variable);
        }
    }).join().unwrap();
}

#[test]
fn synthesis_resolver_oblique_only_preserves_requested_style_and_real_slants() {
    std::thread::spawn(|| {
        use webcanvas::fonts::{FontSynthesis, FontSynthesisStyle};
        for requested in [cosmic_text::Style::Normal, cosmic_text::Style::Italic, cosmic_text::Style::Oblique] {
            let (mut fonts, _) = synthesis_fixture(Weight::NORMAL, cosmic_text::Style::Normal, false, None);
            let attrs = Attrs::new().family(Family::Name("Synthesis Probe")).style(requested);
            let selected = super::matching_family_faces(&mut fonts, &attrs);
            for policy in [FontSynthesisStyle::Auto, FontSynthesisStyle::None, FontSynthesisStyle::ObliqueOnly] {
                let synthesis = FontSynthesis { style: policy, ..Default::default() };
                let resolved = selected[0].resolve_synthesis(synthesis);
                let expected = match policy {
                    FontSynthesisStyle::Auto => requested != cosmic_text::Style::Normal,
                    FontSynthesisStyle::None => false,
                    FontSynthesisStyle::ObliqueOnly => requested == cosmic_text::Style::Oblique,
                };
                assert_eq!(resolved.request.style, requested);
                assert_eq!(resolved.request.synthesis.style, policy);
                assert_eq!(resolved.raster_options.synthetic_italic, expected);
            }
        }
        for supplied in [cosmic_text::Style::Italic, cosmic_text::Style::Oblique] {
            let (mut fonts, _) = synthesis_fixture(Weight::NORMAL, supplied, false, None);
            let attrs = Attrs::new().family(Family::Name("Synthesis Probe")).style(cosmic_text::Style::Italic);
            let resolved = super::matching_family_faces(&mut fonts, &attrs)[0]
                .resolve_synthesis(FontSynthesis::default());
            assert!(!resolved.missing_style);
            assert!(!resolved.raster_options.synthetic_italic);
        }
    }).join().unwrap();
}

#[test]
fn synthesis_resolver_cached_selection_recomputes_permission_without_aliasing() {
    std::thread::spawn(|| {
        use webcanvas::fonts::{FontSynthesis, FontSynthesisStyle};
        let (mut fonts, _) = synthesis_fixture(Weight::NORMAL, cosmic_text::Style::Normal, false, None);
        let attrs = Attrs::new().family(Family::Name("Synthesis Probe"))
            .weight(Weight::BOLD).style(cosmic_text::Style::Oblique);
        let count = fonts.db().len();
        let enabled = FontSynthesis::default();
        let disabled = FontSynthesis { weight: false, style: FontSynthesisStyle::None, ..enabled };
        for policy in [enabled, disabled, enabled] {
            let selected = super::matching_family_faces(&mut fonts, &attrs);
            let before = selected[0].attrs.clone();
            let resolved = selected[0].resolve_synthesis(policy);
            assert_eq!(resolved.raster_options.synthetic_bold, policy.weight);
            assert_eq!(resolved.raster_options.synthetic_italic, policy.style != FontSynthesisStyle::None);
            assert_eq!(selected[0].attrs, before);
            assert_eq!(resolved.bound_attrs, before);
            assert_eq!(fonts.db().len(), count, "policy must not mutate matching weights or create aliases");
        }
    }).join().unwrap();
}

#[test]
fn synthesis_resolver_descriptor_provenance_survives_worker_transfer() {
    std::thread::spawn(|| {
        let declaration = crate::css::FontFaceDecl { weight: Some("700".into()),
            style: Some("italic".into()), ..Default::default() };
        let (mut source, id) = synthesis_fixture(Weight::NORMAL, cosmic_text::Style::Normal, false, Some(declaration));
        let environment = super::capture_css_face_environment(&mut source);
        let database = source.db().clone();
        std::thread::spawn(move || {
            let mut worker = FontSystem::new_with_locale_and_db("en-US".into(), database);
            let _scope = super::install_css_face_environment(&mut worker, &environment).unwrap();
            let attrs = Attrs::new().family(Family::Name("Synthesis Probe"))
                .weight(Weight::BOLD).style(cosmic_text::Style::Italic);
            let resolved = super::matching_family_faces(&mut worker, &attrs)[0]
                .resolve_synthesis(webcanvas::fonts::FontSynthesis::default());
            assert_eq!(resolved.physical_face_id, id);
            assert_eq!(resolved.physical_weight, Weight::NORMAL);
            assert_eq!(resolved.capabilities.source, super::FaceCapabilitySource::CssDescriptor);
            assert_eq!(resolved.request.weight, Weight::BOLD);
            assert_eq!(resolved.raster_options, webcanvas::fonts::GlyphRasterOptions::default());
        }).join().unwrap();
    }).join().unwrap();
}

#[test]
fn cold_family_resolution_filters_style_stretch_before_loading_and_preserves_selection() {
    // New threads isolate the registration environment without changing global
    // profiling state or depending on the test runner's scheduling.
    std::thread::spawn(|| {
        for variable in [false, true] {
            let bytes = if variable { with_weight_axis(latin_fixture()) } else { latin_fixture() };
            let mut source = font_system(bytes);
            let base = source.db().faces().find(|face| face.families[0].0 == "Probe").unwrap().clone();
            // Three weights in each of six stretch/style groups. Keep physical
            // sources shared so the fixture also exercises alias identity.
            for stretch in [fontdb::Stretch::Normal, fontdb::Stretch::Condensed] {
                for style in [fontdb::Style::Normal, fontdb::Style::Italic, fontdb::Style::Oblique] {
                    for weight in [100, 400, 700] {
                        let mut face = base.clone();
                        face.id = fontdb::ID::dummy();
                        face.weight = Weight(weight);
                        face.stretch = stretch;
                        face.style = style;
                        source.db_mut().push_face_info(face);
                    }
                }
            }
            let database = source.db().clone();
            for style in [fontdb::Style::Normal, fontdb::Style::Italic, fontdb::Style::Oblique] {
                for stretch in [fontdb::Stretch::Normal, fontdb::Stretch::Condensed, fontdb::Stretch::Expanded] {
                    for weight in [100, 330, 400, 550, 900] {
                        let attrs = Attrs::new().family(Family::Name("Probe"))
                            .weight(Weight(weight)).style(style).stretch(stretch);
                        let mut legacy = FontSystem::new_with_locale_and_db("en-US".into(), database.clone());
                        let mut optimized = FontSystem::new_with_locale_and_db("en-US".into(), database.clone());
                        let (expected, old_work) = super::family_selection::test_family_resolution(&mut legacy, &attrs, true);
                        let (actual, new_work) = super::family_selection::test_family_resolution(&mut optimized, &attrs, false);
                        let signature = |faces: Vec<super::family_selection::FamilyFace>| faces.into_iter()
                            .map(|face| (face.id, face.attrs, face.ranges)).collect::<Vec<_>>();
                        assert_eq!(signature(actual), signature(expected), "variable={variable} {attrs:?}");
                        assert_eq!(old_work, [19, 19]);
                        assert_eq!(new_work[0], 0, "unregistered candidates must not load fonts");
                        assert!(new_work[1] <= 4, "only the winning style/stretch group needs axis inspection");
                        assert_eq!(optimized.db().len(), legacy.db().len(), "physical aliases must match");
                    }
                }
            }
        }
    }).join().unwrap();
}

#[test]
fn cold_family_resolution_preserves_registered_ranges_order_and_variable_aliases() {
    std::thread::spawn(|| {
        let mut fonts = font_system(with_weight_axis(latin_fixture()));
        let base = fonts.db().faces().find(|face| face.families[0].0 == "Probe").unwrap().clone();
        let mut ids = Vec::new();
        for style in [fontdb::Style::Normal, fontdb::Style::Italic, fontdb::Style::Oblique] {
            for range in ["U+41-5A", "U+41-7A"] {
                let mut face = base.clone();
                face.id = fontdb::ID::dummy();
                face.style = style;
                let id = fonts.db_mut().push_face_info(face);
                super::record_css_face(&mut fonts, id, &crate::css::FontFaceDecl {
                    family: "Probe".into(), weight: Some("100 900".into()),
                    unicode_range: Some(range.into()), ..Default::default()
                });
                ids.push(id);
            }
        }
        let environment = super::capture_css_face_environment(&mut fonts);
        let database = fonts.db().clone();
        for style in [fontdb::Style::Normal, fontdb::Style::Italic, fontdb::Style::Oblique] {
            let attrs = Attrs::new().family(Family::Name("Probe")).weight(Weight(330)).style(style);
            let resolve = |legacy| {
                let mut worker = FontSystem::new_with_locale_and_db("en-US".into(), database.clone());
                let _scope = super::install_css_face_environment(&mut worker, &environment).unwrap();
                let (faces, work) = super::family_selection::test_family_resolution(&mut worker, &attrs, legacy);
                let spans = crate::layout::inline_layout::css_font_spans(
                    &mut worker, "Aa De", "Probe,Unrelated", &attrs);
                let mut buffer = Buffer::new(&mut worker, Metrics::new(24.0, 28.0));
                buffer.set_rich_text(&mut worker,
                    spans.iter().map(|(text, attrs)| (*text, attrs.as_attrs())),
                    &attrs, Shaping::Advanced, None);
                buffer.shape_until_scroll(&mut worker, false);
                let glyphs = buffer.layout_runs().flat_map(|run| run.glyphs.iter().map(|glyph|
                    (glyph.font_id, glyph.font_weight, glyph.glyph_id, glyph.x.to_bits(), glyph.w.to_bits())))
                    .collect::<Vec<_>>();
                assert!(!glyphs.is_empty());
                (faces.into_iter().map(|face| (face.id, face.attrs, face.ranges)).collect::<Vec<_>>(), work, glyphs)
            };
            let (expected, old_work, expected_glyphs) = resolve(true);
            let (actual, new_work, actual_glyphs) = resolve(false);
            assert_eq!(actual, expected);
            assert_eq!(actual_glyphs, expected_glyphs, "coverage and physical glyph advances must match");
            assert_eq!(old_work, [7, 7]);
            assert!(new_work[0] <= 3 && new_work[1] <= 3);
            let index = match style { fontdb::Style::Normal => 0, fontdb::Style::Italic => 2, _ => 4 };
            assert_eq!(actual[0].0, ids[index + 1], "last overlapping declaration wins");
            assert_eq!(actual[0].1.as_attrs().weight, Weight(330));
            assert_eq!(actual[0].2, vec![(0x41, 0x7a)]);
        }
    }).join().unwrap();
}

fn latin_fixture() -> Vec<u8> {
    super::eot::decode_for_page(
        include_bytes!("../tests/fixtures/fonts/roboto-v20-latin-regular.eot"),
        "https://example.test/",
    )
    .unwrap()
}

// Add a weight-axis table to the existing licensed Latin fixture. Its outlines
// stay static; this isolates variable-face matching from platform fonts/codecs.
fn with_weight_axis(bytes: Vec<u8>) -> Vec<u8> {
    let count = u16::from_be_bytes(bytes[4..6].try_into().unwrap()) as usize;
    let directory_end = 12 + count * 16;
    let mut result = bytes[..directory_end].to_vec();
    result.resize(directory_end + 16, 0);
    result.extend_from_slice(&bytes[directory_end..]);
    for entry in result[12..directory_end].chunks_exact_mut(16) {
        let offset = u32::from_be_bytes(entry[8..12].try_into().unwrap());
        entry[8..12].copy_from_slice(&(offset + 16).to_be_bytes());
    }
    let count = count as u16 + 1;
    result[4..6].copy_from_slice(&count.to_be_bytes());
    let power = 1u16 << count.ilog2();
    result[6..8].copy_from_slice(&(power * 16).to_be_bytes());
    result[8..10].copy_from_slice(&(count.ilog2() as u16).to_be_bytes());
    result[10..12].copy_from_slice(&((count - power) * 16).to_be_bytes());
    while result.len() % 4 != 0 {
        result.push(0);
    }
    let offset = result.len() as u32;
    let mut table = Vec::new();
    for value in [1u16, 0, 16, 2, 1, 20, 0, 8] {
        table.extend_from_slice(&value.to_be_bytes());
    }
    table.extend_from_slice(b"wght");
    for value in [100u32, 400, 900] {
        table.extend_from_slice(&(value << 16).to_be_bytes());
    }
    table.extend_from_slice(&[0, 0, 1, 0]);
    let checksum = table.chunks_exact(4).fold(0u32, |sum, word| {
        sum.wrapping_add(u32::from_be_bytes(word.try_into().unwrap()))
    });
    let entry = &mut result[directory_end..directory_end + 16];
    entry[..4].copy_from_slice(b"fvar");
    entry[4..8].copy_from_slice(&checksum.to_be_bytes());
    entry[8..12].copy_from_slice(&offset.to_be_bytes());
    entry[12..16].copy_from_slice(&(table.len() as u32).to_be_bytes());
    let mut entries: Vec<[u8; 16]> = result[12..directory_end + 16]
        .chunks_exact(16)
        .map(|entry| entry.try_into().unwrap())
        .collect();
    entries.sort_by_key(|entry| u32::from_be_bytes(entry[..4].try_into().unwrap()));
    for (target, entry) in result[12..directory_end + 16]
        .chunks_exact_mut(16)
        .zip(entries)
    {
        target.copy_from_slice(&entry);
    }
    result.extend_from_slice(&table);
    result
}

fn font_system(bytes: Vec<u8>) -> FontSystem {
    let mut db = fontdb::Database::new();
    db.load_font_data(bytes);
    let mut preferred = db.faces().next().unwrap().clone();
    preferred.id = fontdb::ID::dummy();
    preferred.families = vec![("Probe".into(), fontdb::Language::English_UnitedStates)];
    preferred.weight = Weight(100);
    db.push_face_info(preferred);
    let mut fallback_db = fontdb::Database::new();
    fallback_db.load_font_data(latin_fixture());
    let mut fallback = fallback_db.faces().next().unwrap().clone();
    fallback.id = fontdb::ID::dummy();
    fallback.families = [".SF NS", "Noto Sans", "Segoe UI", "Unrelated"]
        .map(|s| (s.into(), fontdb::Language::English_UnitedStates))
        .to_vec();
    fallback.weight = Weight(300);
    db.push_face_info(fallback);
    FontSystem::new_with_locale_and_db("en-US".into(), db)
}

fn with_character_subset(mut bytes: Vec<u8>, text: &str) -> Vec<u8> {
    let font = swash::FontRef::from_index(&bytes, 0).unwrap();
    let mut mappings: Vec<_> = text
        .chars()
        .map(|c| (c as u32, font.charmap().map(c)))
        .collect();
    mappings.sort_unstable();
    mappings.dedup();
    assert!(mappings.iter().all(|(_, glyph)| *glyph != 0));
    let mut cmap = Vec::new();
    for value in [0u16, 1, 3, 10] {
        cmap.extend_from_slice(&value.to_be_bytes());
    }
    cmap.extend_from_slice(&12u32.to_be_bytes());
    cmap.extend_from_slice(&12u16.to_be_bytes());
    cmap.extend_from_slice(&0u16.to_be_bytes());
    for value in [16 + mappings.len() as u32 * 12, 0, mappings.len() as u32] {
        cmap.extend_from_slice(&value.to_be_bytes());
    }
    for (codepoint, glyph) in mappings {
        for value in [codepoint, codepoint, glyph as u32] {
            cmap.extend_from_slice(&value.to_be_bytes());
        }
    }
    while bytes.len() % 4 != 0 {
        bytes.push(0);
    }
    let offset = bytes.len() as u32;
    let count = u16::from_be_bytes(bytes[4..6].try_into().unwrap()) as usize;
    let entry = bytes[12..12 + count * 16]
        .chunks_exact_mut(16)
        .find(|entry| &entry[..4] == b"cmap")
        .unwrap();
    let checksum = cmap.chunks_exact(4).fold(0u32, |sum, word| {
        sum.wrapping_add(u32::from_be_bytes(word.try_into().unwrap()))
    });
    entry[4..8].copy_from_slice(&checksum.to_be_bytes());
    entry[8..12].copy_from_slice(&offset.to_be_bytes());
    entry[12..16].copy_from_slice(&(cmap.len() as u32).to_be_bytes());
    bytes.extend_from_slice(&cmap);
    bytes
}

#[test]
fn disjoint_variable_subsets_remain_in_preferred_family() {
    reset_preparation_cache();
    let mut fonts = font_system(with_character_subset(
        with_weight_axis(latin_fixture()),
        "D",
    ));
    let mut source = fontdb::Database::new();
    source.load_font_data(with_character_subset(
        with_weight_axis(latin_fixture()),
        "evenz",
    ));
    let mut face = source.faces().next().unwrap().clone();
    face.id = fontdb::ID::dummy();
    face.families = vec![("Probe".into(), fontdb::Language::English_UnitedStates)];
    face.weight = Weight(100);
    let second = fonts.db_mut().push_face_info(face);
    let first = fonts
        .db()
        .query(&fontdb::Query {
            families: &[Family::Name("Probe")],
            weight: Weight(100),
            ..Default::default()
        })
        .unwrap();
    let declarations = [
        crate::css::FontFaceDecl {
            family: "Probe".into(),
            weight: Some("100 900".into()),
            unicode_range: Some("U+44".into()),
            ..Default::default()
        },
        crate::css::FontFaceDecl {
            family: "Probe".into(),
            weight: Some("100 900".into()),
            unicode_range: Some("U+65-7A".into()),
            ..Default::default()
        },
    ];
    // Register in reverse arrival order, then restore authored order.
    super::record_css_face(&mut fonts, second, &declarations[1]);
    super::record_css_face(&mut fonts, first, &declarations[0]);
    super::sync_css_face_order(&mut fonts, &declarations);
    let attrs = Attrs::new()
        .family(Family::Name("Probe"))
        .weight(Weight(300));
    for weight in [300, 330] {
        let attrs = attrs.clone().weight(Weight(weight));
        let spans = crate::layout::inline_layout::css_font_spans(
            &mut fonts,
            "Devenez",
            "Probe,Unrelated",
            &attrs,
        );
        assert_eq!(spans.len(), 2);
        let count = fonts.db().len();
        let again = crate::layout::inline_layout::css_font_spans(
            &mut fonts,
            "Devenez",
            "Probe,Unrelated",
            &attrs,
        );
        assert_eq!(fonts.db().len(), count, "face bindings must be reused");
        assert_eq!(spans, again);
        let mut buffer = Buffer::new(&mut fonts, Metrics::new(96.0, 120.0));
        buffer.set_rich_text(
            &mut fonts,
            spans.iter().map(|(text, attrs)| (*text, attrs.as_attrs())),
            &attrs,
            Shaping::Advanced,
            None,
        );
        buffer.shape_until_scroll(&mut fonts, false);
        let glyphs: Vec<_> = buffer
            .layout_runs()
            .flat_map(|run| run.glyphs.iter())
            .collect();
        assert_eq!(glyphs.len(), 7);
        for glyph in glyphs {
            assert_eq!(glyph.font_weight, Weight(weight));
            assert!(
                fonts
                    .db()
                    .face(glyph.font_id)
                    .unwrap()
                    .families
                    .iter()
                    .any(|(family, _)| family == "Probe")
            );
            assert_ne!(glyph.glyph_id, 0);
        }
    }
}

#[test]
fn composite_subsets_intersect_ranges_and_cmap_and_last_declaration_wins() {
    let mut fonts = font_system(with_weight_axis(latin_fixture()));
    let first = fonts
        .db()
        .query(&fontdb::Query {
            families: &[Family::Name("Probe")],
            weight: Weight(100),
            ..Default::default()
        })
        .unwrap();
    let second = register_variable(&mut fonts, "Probe");
    let mut source = fontdb::Database::new();
    source.load_font_data(with_character_subset(
        with_weight_axis(latin_fixture()),
        "D",
    ));
    let mut last = source.faces().next().unwrap().clone();
    last.id = fontdb::ID::dummy();
    last.families = vec![("Probe".into(), fontdb::Language::English_UnitedStates)];
    last.weight = Weight(100);
    let last = fonts.db_mut().push_face_info(last);
    let declarations: Vec<_> = ["U+44", "U+44,U+65-7A", "U+0-7F"]
        .into_iter()
        .map(|range| crate::css::FontFaceDecl {
            family: "Probe".into(),
            weight: Some("100 900".into()),
            unicode_range: Some(range.into()),
            ..Default::default()
        })
        .collect();
    for index in [2, 0, 1] {
        super::record_css_face(
            &mut fonts,
            [first, second, last][index],
            &declarations[index],
        );
    }
    super::sync_css_face_order(&mut fonts, &declarations);
    let attrs = Attrs::new()
        .family(Family::Name("Probe"))
        .weight(Weight(330))
        .metadata(17);
    let spans = crate::layout::inline_layout::css_font_spans(
        &mut fonts,
        "DevenezA",
        "Probe,Unrelated",
        &attrs,
    );
    assert_eq!(
        spans.iter().map(|(text, _)| *text).collect::<Vec<_>>(),
        ["D", "evenez", "A"]
    );
    for (span, expected) in spans[..2].iter().zip([last, second]) {
        let bound = span.1.as_attrs();
        assert_eq!(bound.metadata, 17);
        let selected = fonts
            .db()
            .query(&fontdb::Query {
                families: &[bound.family],
                weight: bound.weight,
                style: bound.style,
                stretch: bound.stretch,
            })
            .unwrap();
        match (
            &fonts.db().face(expected).unwrap().source,
            &fonts.db().face(selected).unwrap().source,
        ) {
            (fontdb::Source::Binary(a), fontdb::Source::Binary(b)) => {
                assert!(std::sync::Arc::ptr_eq(a, b))
            }
            _ => panic!("binding must share the selected subset's bytes"),
        }
    }
    assert_eq!(spans[2].1.as_attrs().family, Family::Name("Unrelated"));
    // An authored reordering must invalidate candidate order even without DB edits.
    super::sync_css_face_order(
        &mut fonts,
        &[
            declarations[2].clone(),
            declarations[1].clone(),
            declarations[0].clone(),
        ],
    );
    let reordered = crate::layout::inline_layout::css_font_spans(&mut fonts, "D", "Probe", &attrs);
    let bound = reordered[0].1.as_attrs();
    let selected = fonts
        .db()
        .query(&fontdb::Query {
            families: &[bound.family],
            weight: bound.weight,
            style: bound.style,
            stretch: bound.stretch,
        })
        .unwrap();
    match (
        &fonts.db().face(first).unwrap().source,
        &fonts.db().face(selected).unwrap().source,
    ) {
        (fontdb::Source::Binary(a), fontdb::Source::Binary(b)) => {
            assert!(std::sync::Arc::ptr_eq(a, b))
        }
        _ => panic!("last authored declaration should now be the first subset"),
    }
}

#[test]
fn composite_faces_keep_best_weight_class_before_coverage_fallback() {
    let mut fonts = font_system(with_character_subset(
        with_weight_axis(latin_fixture()),
        "D",
    ));
    let first = fonts
        .db()
        .query(&fontdb::Query {
            families: &[Family::Name("Probe")],
            weight: Weight(100),
            ..Default::default()
        })
        .unwrap();
    super::record_css_face(
        &mut fonts,
        first,
        &crate::css::FontFaceDecl {
            family: "Probe".into(),
            weight: Some("100 350".into()),
            ..Default::default()
        },
    );
    let heavier = register_variable(&mut fonts, "Probe");
    super::record_css_face(
        &mut fonts,
        heavier,
        &crate::css::FontFaceDecl {
            family: "Probe".into(),
            weight: Some("700 900".into()),
            ..Default::default()
        },
    );
    let attrs = Attrs::new()
        .family(Family::Name("Probe"))
        .weight(Weight(330));
    let spans =
        crate::layout::inline_layout::css_font_spans(&mut fonts, "De", "Probe,Unrelated", &attrs);
    assert_eq!(spans.len(), 2);
    assert_eq!(spans[1].1.as_attrs().family, Family::Name("Unrelated"));
}

fn shape(fonts: &mut FontSystem, weight: Weight) -> Vec<(fontdb::ID, Weight, u16)> {
    let attrs = Attrs::new().family(Family::Name("Probe")).weight(weight);
    let mut buffer = Buffer::new(fonts, Metrics::new(96.0, 120.0));
    buffer.set_text(fonts, "Devenez", &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(fonts, false);
    buffer
        .layout_runs()
        .flat_map(|r| {
            r.glyphs
                .iter()
                .map(|g| (g.font_id, g.font_weight, g.glyph_id))
        })
        .collect()
}

#[test]
fn variable_weight_keeps_preferred_family_and_requested_axis() {
    let mut fonts = font_system(with_weight_axis(latin_fixture()));
    let attrs = Attrs::new()
        .family(Family::Name("Probe"))
        .weight(Weight(300));
    let before = fonts.db().len();
    let unprepared = shape(&mut fonts, attrs.weight);
    assert_eq!(unprepared.len(), 7);
    assert!(
        unprepared
            .iter()
            .all(|(id, _, _)| fonts.db().face(*id).unwrap().families[0].0 != "Probe")
    );
    super::prepare_variable_weight(&mut fonts, &attrs);
    assert_eq!(fonts.db().len(), before + 1);
    for _ in 0..3 {
        super::prepare_variable_weight(&mut fonts, &attrs);
        assert_eq!(fonts.db().len(), before + 1, "aliases must be reused");
        let glyphs = shape(&mut fonts, attrs.weight);
        assert_eq!(glyphs.len(), 7);
        for (id, weight, glyph) in glyphs {
            assert_eq!(weight, Weight(300));
            assert_ne!(glyph, 0);
            assert_eq!(fonts.db().face(id).unwrap().families[0].0, "Probe");
        }
    }
    for weight in [100, 400, 700, 900] {
        let attrs = attrs.clone().weight(Weight(weight));
        super::prepare_variable_weight(&mut fonts, &attrs);
        let glyphs = shape(&mut fonts, attrs.weight);
        assert_eq!(glyphs.len(), 7);
        assert!(glyphs.iter().all(|(id, actual, _)| *actual == attrs.weight
            && fonts.db().face(*id).unwrap().families[0].0 == "Probe"));
    }
}

#[test]
fn variable_weight_preparation_does_not_alias_static_or_missing_faces() {
    let mut fonts = font_system(latin_fixture());
    let before = fonts.db().len();
    for family in ["Probe", "Missing"] {
        let attrs = Attrs::new()
            .family(Family::Name(family))
            .weight(Weight(300));
        super::prepare_variable_weight(&mut fonts, &attrs);
        assert_eq!(fonts.db().len(), before);
    }
}

fn reset_preparation_cache() {
    super::PREPARED_WEIGHT_MATCHES.with(|cache| cache.borrow_mut().clear());
    super::WEIGHT_PREPARATION_WORK.with(|work| work.set((0, 0)));
}

fn preparation_work() -> (usize, usize) {
    super::WEIGHT_PREPARATION_WORK.with(|work| work.get())
}

fn register_variable(fonts: &mut FontSystem, family: &str) -> fontdb::ID {
    let mut source = fontdb::Database::new();
    source.load_font_data(with_weight_axis(latin_fixture()));
    let mut face = source.faces().next().unwrap().clone();
    face.id = fontdb::ID::dummy();
    face.families = vec![(family.into(), fontdb::Language::English_UnitedStates)];
    face.weight = Weight(100);
    fonts.db_mut().push_face_info(face)
}

#[test]
fn weight_preparation_caches_static_missing_and_alias_results() {
    reset_preparation_cache();
    let mut fonts = font_system(latin_fixture());
    for family in ["Probe", "Missing"] {
        let attrs = Attrs::new()
            .family(Family::Name(family))
            .weight(Weight(300));
        for _ in 0..8 {
            super::prepare_variable_weight(&mut fonts, &attrs);
        }
    }
    assert_eq!(preparation_work(), (2, 1));
    let mut variable = font_system(with_weight_axis(latin_fixture()));
    let attrs = Attrs::new()
        .family(Family::Name("Probe"))
        .weight(Weight(300));
    for _ in 0..8 {
        super::prepare_variable_weight(&mut variable, &attrs);
    }
    assert_eq!(preparation_work(), (3, 2));
}

#[test]
fn weight_preparation_rechecks_registered_and_same_count_replaced_faces() {
    reset_preparation_cache();
    let mut fonts = font_system(latin_fixture());
    let missing = Attrs::new()
        .family(Family::Name("Late"))
        .weight(Weight(300));
    super::prepare_variable_weight(&mut fonts, &missing);
    assert_eq!(preparation_work(), (1, 0));
    let source = register_variable(&mut fonts, "Late");
    super::prepare_variable_weight(&mut fonts, &missing);
    assert_eq!(preparation_work(), (2, 1));
    let alias = fonts
        .db()
        .query(&fontdb::Query {
            families: &[missing.family],
            weight: missing.weight,
            ..Default::default()
        })
        .unwrap();
    match (
        &fonts.db().face(source).unwrap().source,
        &fonts.db().face(alias).unwrap().source,
    ) {
        (fontdb::Source::Binary(a), fontdb::Source::Binary(b)) => {
            assert!(std::sync::Arc::ptr_eq(a, b))
        }
        _ => panic!("fixture should keep shared binary font bytes"),
    }
    let attrs = Attrs::new()
        .family(Family::Name("Probe"))
        .weight(Weight(300));
    super::prepare_variable_weight(&mut fonts, &attrs);
    let old = fonts
        .db()
        .query(&fontdb::Query {
            families: &[attrs.family],
            weight: Weight(100),
            ..Default::default()
        })
        .unwrap();
    let count = fonts.db().len();
    fonts.db_mut().remove_face(old);
    register_variable(&mut fonts, "Probe");
    assert_eq!(fonts.db().len(), count);
    super::prepare_variable_weight(&mut fonts, &attrs);
    assert_eq!(
        fonts.db().len(),
        count + 1,
        "same-count replacement must get a new alias"
    );
    assert_eq!(preparation_work(), (4, 3));
}

#[test]
fn weight_preparation_rechecks_generic_mapping_and_independent_systems() {
    reset_preparation_cache();
    let mut fonts = font_system(latin_fixture());
    register_variable(&mut fonts, "Variable");
    fonts.db_mut().set_sans_serif_family("Probe");
    let attrs = Attrs::new().family(Family::SansSerif).weight(Weight(300));
    super::prepare_variable_weight(&mut fonts, &attrs);
    let count = fonts.db().len();
    fonts.db_mut().set_sans_serif_family("Variable");
    super::prepare_variable_weight(&mut fonts, &attrs);
    assert_eq!(fonts.db().len(), count + 1);
    let mut independent = font_system(latin_fixture());
    independent.db_mut().set_sans_serif_family("Probe");
    super::prepare_variable_weight(&mut independent, &attrs);
    assert_eq!(preparation_work(), (3, 3));
}

#[test]
fn weight_preparation_tokens_are_bounded_and_do_not_retain_font_systems() {
    reset_preparation_cache();
    let mut fonts = font_system(latin_fixture());
    let mut retained_matches = Vec::new();
    for weight in 1..=300 {
        let attrs = Attrs::new()
            .family(Family::Name("Probe"))
            .weight(Weight(weight));
        retained_matches.push(fonts.get_font_matches(&attrs));
        super::prepare_variable_weight(&mut fonts, &attrs);
    }
    super::PREPARED_WEIGHT_MATCHES.with(|cache| assert_eq!(cache.borrow().len(), 256));
    drop(fonts);
    drop(retained_matches);
    super::PREPARED_WEIGHT_MATCHES.with(|cache| {
        assert!(cache.borrow().iter().all(|token| token.upgrade().is_none()));
    });
    let mut replacement = font_system(with_weight_axis(latin_fixture()));
    let attrs = Attrs::new()
        .family(Family::Name("Probe"))
        .weight(Weight(300));
    super::prepare_variable_weight(&mut replacement, &attrs);
    super::PREPARED_WEIGHT_MATCHES.with(|cache| assert_eq!(cache.borrow().len(), 1));
}

#[test]
#[ignore = "requires WEBCORE_FONT_SELECTION_PROBE pointing at downloaded WOFF2"]
fn downloaded_variable_font_selection_probe() {
    let bytes = std::fs::read(std::env::var("WEBCORE_FONT_SELECTION_PROBE").unwrap()).unwrap();
    let bytes = super::decode(&bytes).unwrap();
    let mut db = fontdb::Database::new();
    db.load_font_data(bytes);
    let mut face = db.faces().next().unwrap().clone();
    face.id = fontdb::ID::dummy();
    face.families = vec![("Probe".into(), fontdb::Language::English_UnitedStates)];
    face.weight = Weight(100);
    db.push_face_info(face);
    let static_bytes = super::eot::decode_for_page(
        include_bytes!("../tests/fixtures/fonts/roboto-v20-latin-regular.eot"),
        "https://example.test/",
    )
    .unwrap();
    let mut fallback_db = fontdb::Database::new();
    fallback_db.load_font_data(static_bytes);
    let mut fallback = fallback_db.faces().next().unwrap().clone();
    fallback.id = fontdb::ID::dummy();
    fallback.families = [".SF NS", "Noto Sans", "Segoe UI", "Unrelated"]
        .map(|s| (s.into(), fontdb::Language::English_UnitedStates))
        .to_vec();
    fallback.weight = Weight(300);
    db.push_face_info(fallback);
    let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
    let id = fonts
        .db()
        .query(&fontdb::Query {
            families: &[Family::Name("Probe")],
            weight: Weight(300),
            ..Default::default()
        })
        .unwrap();
    fonts.db().with_face_data(id, |data, index| {
        let font = swash::FontRef::from_index(data, index as usize).unwrap();
        println!(
            "axes: {:?}",
            font.variations()
                .map(|a| (a.tag(), a.min_value(), a.default_value(), a.max_value()))
                .collect::<Vec<_>>()
        );
        for c in "Devenez".chars() {
            assert_ne!(font.charmap().map(c), 0, "missing {c}");
        }
    });
    let attrs = Attrs::new()
        .family(Family::Name("Probe"))
        .weight(Weight(300));
    super::prepare_variable_weight(&mut fonts, &attrs);
    let id = fonts
        .db()
        .query(&fontdb::Query {
            families: &[attrs.family],
            weight: attrs.weight,
            ..Default::default()
        })
        .unwrap();
    let mut buffer = Buffer::new(&mut fonts, Metrics::new(96.0, 120.0));
    buffer.set_text(&mut fonts, "Devenez", &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(&mut fonts, false);
    let ids: Vec<_> = buffer
        .layout_runs()
        .flat_map(|r| {
            r.glyphs
                .iter()
                .map(|g| (g.font_id, g.font_weight, g.glyph_id))
        })
        .collect();
    println!("query: {id:?}; glyphs: {ids:?}");
    assert!(!ids.is_empty());
    assert!(ids.iter().all(|g| g.0 == id));
}
