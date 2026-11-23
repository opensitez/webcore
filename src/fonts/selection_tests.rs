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
        buffer.set_rich_text(spans.iter().map(|span| (span.text, span.attrs.as_attrs())),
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
        buffer.set_text("B", &fallback_attrs, Shaping::Advanced, None);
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
                synthetic_bold: true, synthetic_italic: true, slant_axis: None, width_axis: None, synthetic_angle: None, palette: 0, upright_oblique: false,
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
            synthetic_bold: true, synthetic_italic: true, slant_axis: None, width_axis: None, synthetic_angle: None, palette: 0, upright_oblique: false,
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
                synthetic_bold: bold, synthetic_italic: slant, slant_axis: None, width_axis: None, synthetic_angle: None, palette: 0, upright_oblique: false,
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
                buffer.set_rich_text(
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

fn exact_match_lookup_shapes(actual: &[(u32, bool, Vec<cosmic_text::LayoutGlyph>)],
    expected: &[(u32, bool, Vec<cosmic_text::LayoutGlyph>)]) {
    assert!(expected.iter().any(|(_, _, glyphs)| !glyphs.is_empty()),
        "font lookup oracle must contain shaped glyphs");
    assert_eq!(actual.len(), expected.len());
    for ((width, rtl, glyphs), (old_width, old_rtl, old_glyphs)) in actual.iter().zip(expected) {
        assert_eq!((width, rtl, glyphs.len()), (old_width, old_rtl, old_glyphs.len()));
        for (a, b) in glyphs.iter().zip(old_glyphs) {
            // New backend glyph fields must be explicitly added to this oracle.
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

#[test]
fn match_lookup_elision_exact_selection_shapes_and_call_counts() {
    std::thread::spawn(|| {
        use super::family_selection::{matching_family_faces, take_match_lookup_work,
            test_match_lookup_sequence};
        // Static, negative, variable alias, static composite, variable composite.
        for (variable, composite, missing) in [(false, false, false), (false, false, true),
            (true, false, false), (false, true, false), (true, true, false)] {
            let mut source = font_system(if variable {
                with_weight_axis(latin_fixture())
            } else { latin_fixture() });
            if composite {
                let base = source.db().faces().find(|face| face.families[0].0 == "Probe")
                    .unwrap().clone();
                let mut second = base.clone();
                second.id = fontdb::ID::dummy();
                let second = source.db_mut().push_face_info(second);
                for (id, range) in [(base.id, "U+0041"), (second, "U+0042-007A")] {
                    super::record_css_face(&mut source, id, &crate::css::FontFaceDecl {
                        family: "Probe".into(), weight: Some("100 900".into()),
                        unicode_range: Some(range.into()), ..Default::default()
                    });
                }
            }
            let environment = super::capture_css_face_environment(&mut source);
            let database = source.db().clone();
            let family = if missing { "Absent Lookup Fixture" } else { "Probe" };
            let mut features = cosmic_text::FontFeatures::new();
            features.disable(cosmic_text::FeatureTag::STANDARD_LIGATURES);
            let attrs = Attrs::new().family(Family::Name(family)).weight(Weight(330))
                .metadata(37).color(cosmic_text::Color::rgb(17, 53, 91)).font_features(features);
            let resolve = |original| {
                let mut worker = FontSystem::new_with_locale_and_db("en-US".into(), database.clone());
                let _environment = super::install_css_face_environment(&mut worker, &environment).unwrap();
                let mut selections = Vec::new();
                // A forced cold-cache second pass exercises existing aliases, not a warm hit.
                for pass in 0..2 {
                    let selected = test_match_lookup_sequence(original, || {
                        let before = worker.db().len();
                        let faces = matching_family_faces(&mut worker, &attrs);
                        let inserted = worker.db().len() - before;
                        assert_eq!(take_match_lookup_work(),
                            [if original || inserted != 0 { 2 } else { 1 }, 1]);
                        if pass == 0 {
                            assert_eq!(inserted, if missing { 0 } else if composite { 2 }
                                else { usize::from(variable) });
                        } else {
                            assert_eq!(inserted, 0, "existing aliases must be reused");
                        }
                        assert_eq!(faces.len(), if missing { 0 } else if composite { 2 } else { 1 });
                        let signature = |faces: &[super::family_selection::FamilyFace]| faces.iter()
                            .map(|face| (face.id, face.attrs.clone(), face.ranges.clone())).collect::<Vec<_>>();
                        let selected = signature(&faces);
                        let warm = matching_family_faces(&mut worker, &attrs);
                        assert_eq!(take_match_lookup_work(), [1, 0],
                            "the stored weak token must authenticate the final generation");
                        assert_eq!(signature(&warm), selected);
                        selected
                    });
                    selections.push(selected);
                }
                assert_eq!(selections[0], selections[1]);
                let (span_signature, glyphs) = test_match_lookup_sequence(original, || {
                    let text = "AB office ffi AV\na\u{301}";
                    let spans = crate::layout::inline_layout::css_font_spans(
                        &mut worker, text, family, &attrs);
                    let span_signature = spans.iter().map(|(text, attrs)|
                        ((*text).to_string(), attrs.clone())).collect::<Vec<_>>();
                    let mut buffer = Buffer::new(&mut worker, Metrics::new(24.0, 28.0));
                    buffer.set_rich_text(
                        spans.iter().map(|(text, attrs)| (*text, attrs.as_attrs())),
                        &attrs, Shaping::Advanced, None);
                    buffer.shape_until_scroll(&mut worker, false);
                    let glyphs = buffer.layout_runs().map(|run|
                        (run.line_w.to_bits(), run.rtl, run.glyphs.to_vec())).collect::<Vec<_>>();
                    assert!(glyphs.iter().any(|(_, _, glyphs)| !glyphs.is_empty()));
                    (span_signature, glyphs)
                });
                (selections, span_signature, glyphs, worker.db().len())
            };
            let (expected, old_spans, old_glyphs, old_faces) = resolve(true);
            let (actual, spans, glyphs, faces) = resolve(false);
            assert_eq!(actual, expected);
            assert_eq!(spans, old_spans, "all bound attributes and span ranges must match");
            assert_eq!(faces, old_faces);
            exact_match_lookup_shapes(&glyphs, &old_glyphs);
        }
    }).join().unwrap();
}

#[test]
fn match_lookup_elision_keeps_generation_and_css_revision_authentication() {
    std::thread::spawn(|| {
        use super::family_selection::{matching_family_faces, take_match_lookup_work,
            test_match_lookup_sequence};
        for original in [true, false] {
            test_match_lookup_sequence(original, || {
                let mut fonts = font_system(latin_fixture());
                let check = |fonts: &mut FontSystem, attrs: &Attrs<'_>, miss: bool| {
                    let faces = matching_family_faces(fonts, attrs);
                    assert_eq!(take_match_lookup_work(),
                        [if original && miss { 2 } else { 1 }, usize::from(miss)]);
                    faces
                };
                let attrs = Attrs::new().family(Family::Name("Probe")).weight(Weight(100));
                let first = check(&mut fonts, &attrs, true)[0].id;
                check(&mut fonts, &attrs, false);
                let mut replacement = fonts.db().face(first).unwrap().clone();
                let count = fonts.db().len();
                fonts.db_mut().remove_face(first);
                replacement.id = fontdb::ID::dummy();
                let replacement = fonts.db_mut().push_face_info(replacement);
                assert_eq!(fonts.db().len(), count);
                assert_eq!(check(&mut fonts, &attrs, true)[0].id, replacement);
                check(&mut fonts, &attrs, false);

                super::record_css_face(&mut fonts, replacement, &crate::css::FontFaceDecl {
                    family: "Probe".into(), weight: Some("100".into()),
                    unicode_range: Some("U+0041".into()), ..Default::default()
                });
                assert_eq!(check(&mut fonts, &attrs, true)[0].ranges, vec![(0x41, 0x41)]);
                check(&mut fonts, &attrs, false);

                let generic = Attrs::new().family(Family::Serif).weight(Weight(100));
                fonts.db_mut().set_serif_family("Probe");
                assert_eq!(check(&mut fonts, &generic, true)[0].id, replacement);
                check(&mut fonts, &generic, false);
                fonts.db_mut().set_serif_family("Unrelated");
                assert_ne!(check(&mut fonts, &generic, true)[0].id, replacement);
                assert_eq!(fonts.db().len(), count);

                let missing = Attrs::new().family(Family::Name("Late Lookup Fixture"));
                assert!(check(&mut fonts, &missing, true).is_empty());
                check(&mut fonts, &missing, false);
                let mut late = fonts.db().face(replacement).unwrap().clone();
                late.id = fontdb::ID::dummy();
                late.families = vec![("Late Lookup Fixture".into(), fontdb::Language::English_UnitedStates)];
                let late = fonts.db_mut().push_face_info(late);
                assert_eq!(check(&mut fonts, &missing, true)[0].id, late);

                let mut independent = FontSystem::new_with_locale_and_db("en-US".into(), fonts.db().clone());
                check(&mut independent, &attrs, true);
                check(&mut independent, &attrs, false);
            });
        }
    }).join().unwrap();
}

fn lazy_match_lookup_fixture() -> (FontSystem, fontdb::ID, String, Weight) {
    let mut database = fontdb::Database::new();
    database.load_font_data(latin_fixture());
    let binary = database.faces().next().unwrap().id;
    assert!(matches!(database.face(binary).unwrap().source, fontdb::Source::Binary(_)));
    database.load_font_file(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../webcanvas/assets/fonts/VeraMono.ttf")).unwrap();
    let target = database.faces().find(|face| matches!(face.source, fontdb::Source::File(_)))
        .unwrap();
    let (target, family, weight) = (target.id, target.families[0].0.clone(), target.weight);
    let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), database);
    super::record_css_face(&mut fonts, binary, &crate::css::FontFaceDecl {
        family: "Unrelated Binary Promotion Registration".into(), ..Default::default()
    });
    assert!(matches!(fonts.db().face(target).unwrap().source, fontdb::Source::File(_)),
        "registering the binary face must leave the target unloaded");
    (fonts, target, family, weight)
}

#[test]
fn lazy_file_promotion_get_font_and_declaration_preserve_match_arc_identity() {
    std::thread::spawn(|| {
        for through_declaration in [false, true] {
            let (mut fonts, target, family, weight) = lazy_match_lookup_fixture();
            let attrs = Attrs::new().family(Family::Name(&family)).weight(weight);
            let count = fonts.db().len();
            let resources = webcanvas::fonts::font_resource_signature(&fonts);
            let before = fonts.get_font_matches(&attrs);
            assert!(matches!(fonts.db().face(target).unwrap().source, fontdb::Source::File(_)),
                "the initial match lookup must not prewarm the target");
            if through_declaration {
                super::family_selection::test_unregistered_declaration(&mut fonts, target, weight);
            } else {
                assert!(fonts.get_font(target, weight).is_some());
            }
            assert_eq!(fonts.db().len(), count);
            assert!(!matches!(fonts.db().face(target).unwrap().source, fontdb::Source::File(_)),
                "the target must actually promote, not merely produce a cached match list");
            assert_ne!(webcanvas::fonts::font_resource_signature(&fonts), resources);
            let after = fonts.get_font_matches(&attrs);
            assert!(std::sync::Arc::ptr_eq(&before, &after),
                "lazy promotion changed match generation (declaration={through_declaration}); \
                 alias-only refresh requires review before changing production");
        }
    }).join().unwrap();
}

#[test]
fn lazy_file_promotion_match_lookup_original_parity_and_warm_counts() {
    std::thread::spawn(|| {
        use super::family_selection::{matching_family_faces, take_match_lookup_work,
            test_match_lookup_sequence};
        let (mut source, target, family, weight) = lazy_match_lookup_fixture();
        let environment = super::capture_css_face_environment(&mut source);
        let database = source.db().clone();
        let attrs = Attrs::new().family(Family::Name(&family)).weight(weight)
            .metadata(43).color(cosmic_text::Color::rgb(29, 61, 97));
        let resolve = |original| {
            let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), database.clone());
            let _environment = super::install_css_face_environment(&mut fonts, &environment).unwrap();
            test_match_lookup_sequence(original, || {
                let count = fonts.db().len();
                let resources = webcanvas::fonts::font_resource_signature(&fonts);
                let before = fonts.get_font_matches(&attrs);
                assert!(matches!(fonts.db().face(target).unwrap().source, fontdb::Source::File(_)),
                    "each independent path must begin with an unloaded target");
                let faces = matching_family_faces(&mut fonts, &attrs);
                assert_eq!(take_match_lookup_work(), [if original { 2 } else { 1 }, 1]);
                assert_eq!(fonts.db().len(), count, "this gate must not create aliases");
                assert!(!matches!(fonts.db().face(target).unwrap().source, fontdb::Source::File(_)));
                assert_ne!(webcanvas::fonts::font_resource_signature(&fonts), resources);
                let after = fonts.get_font_matches(&attrs);
                assert!(std::sync::Arc::ptr_eq(&before, &after),
                    "promotion changed match generation; stop for production review");
                let signature = |faces: &[super::family_selection::FamilyFace]| faces.iter()
                    .map(|face| (face.id, face.attrs.clone(), face.ranges.clone())).collect::<Vec<_>>();
                assert_eq!(faces.len(), 1);
                assert_eq!(faces[0].id, target);
                let selected = signature(&faces);
                let warm = matching_family_faces(&mut fonts, &attrs);
                let warm_counts = take_match_lookup_work();
                assert_eq!(warm_counts, [1, 0], "the post-promotion generation must authenticate");
                assert_eq!(signature(&warm), selected);

                let spans = crate::layout::inline_layout::css_font_spans(
                    &mut fonts, "office ffi AV\na\u{301}", &family, &attrs);
                let span_signature = spans.iter().map(|(text, attrs)|
                    ((*text).to_string(), attrs.clone())).collect::<Vec<_>>();
                let mut buffer = Buffer::new(&mut fonts, Metrics::new(24.0, 28.0));
                buffer.set_rich_text(
                    spans.iter().map(|(text, attrs)| (*text, attrs.as_attrs())),
                    &attrs, Shaping::Advanced, None);
                buffer.shape_until_scroll(&mut fonts, false);
                let glyphs = buffer.layout_runs().map(|run|
                    (run.line_w.to_bits(), run.rtl, run.glyphs.to_vec())).collect::<Vec<_>>();
                assert!(glyphs.iter().any(|(_, _, glyphs)| !glyphs.is_empty()));
                (selected, span_signature, glyphs, warm_counts)
            })
        };
        let (expected, old_spans, old_glyphs, old_warm) = resolve(true);
        let (actual, spans, glyphs, warm) = resolve(false);
        assert_eq!(actual, expected);
        assert_eq!(spans, old_spans);
        assert_eq!(warm, old_warm);
        exact_match_lookup_shapes(&glyphs, &old_glyphs);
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
        // Bound attrs carry the request's metadata, bumped by one in a
        // multi-span run (`resolved_css_font_spans`: cosmic-text 0.19 drops a
        // span equal to the buffer defaults; WPT `font-palette-31`).
        assert_eq!(bound.metadata, 18);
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
    buffer.set_text("Devenez", &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(fonts, false);
    let glyphs: Vec<_> = buffer
        .layout_runs()
        .flat_map(|r| {
            r.glyphs
                .iter()
                .map(|g| (g.font_id, g.font_weight, g.glyph_id))
        })
        .collect();
    assert!(!glyphs.is_empty(), "Devenez must produce shaped glyphs");
    glyphs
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
    for (id, weight, glyph) in unprepared {
        assert_eq!(fonts.db().face(id).unwrap().families[0].0, "Probe");
        assert_eq!(weight, attrs.weight);
        assert_ne!(glyph, 0);
    }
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
    buffer.set_text("Devenez", &attrs, Shaping::Advanced, None);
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

#[test]
fn variable_axis_is_clamped_to_the_descriptor_weight_range() {
    // css-fonts-4 §7.1 step 4: the used weight is clamped to the face's
    // `font-weight` descriptor before it reaches the `wght` axis; `auto`
    // leaves the axis free.
    for (descriptor, requested, applied) in [
        (Some("200 500"), 700, 500), (Some("200 500"), 100, 200), (Some("200 500"), 330, 330),
        (Some("600"), 300, 600), (Some("auto"), 700, 700), (None, 700, 700),
    ] {
        let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), fontdb::Database::new());
        let id = register_variable(&mut fonts, "Clamp");
        super::record_css_face(&mut fonts, id, &crate::css::FontFaceDecl {
            family: "Clamp".into(), weight: descriptor.map(Into::into), ..Default::default()
        });
        let attrs = Attrs::new().family(Family::Name("Clamp")).weight(Weight(requested));
        let faces = super::matching_family_faces(&mut fonts, &attrs);
        assert_eq!(faces.len(), 1, "{descriptor:?}");
        assert_eq!(faces[0].attrs.as_attrs().weight, Weight(applied), "{descriptor:?} {requested}");
    }
}

/// css-fonts-4 §4.3: an `@font-face` rule without a `font-weight` descriptor
/// is weight `normal`, and as the family's only face it serves every
/// requested weight. Lato-Medium (whose own name table says "Lato", 500)
/// must therefore shape identically at 300, 400, 500 and 700 under
/// `font-synthesis: none` (WPT css-fonts `font-synthesis-weight`).
#[test]
fn web_face_without_weight_descriptor_serves_every_weight() {
    std::thread::spawn(|| {
        use crate::layout::inline_layout::resolved_css_font_spans;
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/data/wpt/wpt/fonts/Lato-Medium.ttf");
        let Ok(bytes) = std::fs::read(path) else { return; };
        let mut fonts = webcanvas::fonts::new_font_system();
        let declaration = crate::css::FontFaceDecl { family: "lato".into(), ..Default::default() };
        assert!(crate::layout::load_font_face_bytes(&mut fonts, &declaration, std::sync::Arc::new(bytes)));
        let policy = webcanvas::fonts::FontSynthesis { weight: false, ..Default::default() };
        let mut shaped = |weight: u16| -> (Vec<String>, Vec<u16>, i32) {
            let attrs = Attrs::new().family(Family::Name("lato")).weight(Weight(weight));
            let spans = resolved_css_font_spans(&mut fonts, "Filler text", "lato", &attrs, policy);
            let mut buffer = Buffer::new(&mut fonts, Metrics::new(48.0, 60.0));
            buffer.set_rich_text(spans.iter().map(|span| (span.text, span.attrs.as_attrs())),
                &attrs, Shaping::Advanced, None);
            buffer.shape_until_scroll(&mut fonts, false);
            let glyphs: Vec<_> = buffer.layout_runs().flat_map(|run| run.glyphs.iter().cloned()).collect();
            let families = glyphs.iter().map(|glyph| fonts.db().face(glyph.font_id)
                .map(|face| format!("{:?}/{}", face.families, face.weight.0)).unwrap_or_default()).collect();
            let width = glyphs.iter().map(|glyph| glyph.w).sum::<f32>().round() as i32;
            (families, glyphs.iter().map(|glyph| glyph.glyph_id).collect(), width)
        };
        let medium = shaped(500);
        assert!(medium.0.iter().all(|family| family.to_ascii_lowercase().contains("lato")), "{medium:?}");
        for weight in [300, 400, 700] {
            let other = shaped(weight);
            assert_eq!((&other.1, other.2), (&medium.1, medium.2), "weight {weight}: {other:?} vs {medium:?}");
        }
    }).join().unwrap();
}

/// UAX #9 L2: in a right-to-left run the logically first character is drawn
/// rightmost, also when its glyph comes from another font than its
/// neighbours (WPT css-content `quotes-005` reference: quote marks from the
/// primary face, Arabic letters from a fallback face).
#[test]
fn rtl_font_fallback_sub_runs_read_right_to_left() {
    std::thread::spawn(|| {
        use crate::layout::inline_layout::{bidi_visual_glyphs, resolved_css_font_spans};
        let mut fonts = webcanvas::fonts::new_font_system();
        let text = "\u{201d}\u{648}\u{627}\u{62d}\u{62f} \u{2019}\u{627}\u{62b}\u{646}\u{64a}\u{646}\u{644}\u{2018}\u{201c}";
        for family in ["serif", "Times", "Helvetica"] {
        let attrs = match family { "serif" => Attrs::new().family(Family::Serif), name => Attrs::new().family(Family::Name(name)) };
        let spans = resolved_css_font_spans(&mut fonts, text, family, &attrs, Default::default());
        let mut buffer = Buffer::new(&mut fonts, Metrics::new(32.0, 40.0));
        buffer.set_rich_text(spans.iter().map(|span| (span.text, span.attrs.as_attrs())),
            &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut fonts, false);
        let run = buffer.layout_runs().next().unwrap();
        let glyphs = bidi_visual_glyphs(run.glyphs);
        let x_of = |start: usize| glyphs.iter().find(|glyph| glyph.start == start).unwrap().x;
        // Logical order is right to left: each mark sits beyond its word.
        let marks: Vec<_> = text.char_indices().filter(|(_, c)| "\u{201c}\u{201d}\u{2018}\u{2019}".contains(*c))
            .map(|(at, _)| x_of(at)).collect();
        let dump = || format!("{family}: {:?} -> {:?}", run.glyphs.iter().map(|glyph| (glyph.start, glyph.x.round(), glyph.font_id)).collect::<Vec<_>>(),
            glyphs.iter().map(|glyph| (glyph.start, glyph.x.round())).collect::<Vec<_>>());
        assert!(marks.windows(2).all(|pair| pair[0] > pair[1]), "{marks:?} {}", dump());
        assert!(glyphs.iter().all(|glyph| glyph.x <= marks[0]), "the opening mark is rightmost: {}", dump());
        }
    }).join().unwrap();
}

/// css-fonts-4 §4.7: the first available font's metrics take the matched
/// face's `size-adjust`, not the family's last declaration (WPT
/// `italic-oblique-fallback`: one file as a 100% normal and a 50% oblique face).
#[test]
fn first_font_metrics_use_the_matched_face_size_adjust() {
    std::thread::spawn(|| {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/data/wpt/wpt/css/css-fonts/resources/markA.ttf");
        let Ok(bytes) = std::fs::read(path) else { return; };
        let mut fonts = webcanvas::fonts::new_font_system();
        for (style, adjust) in [("normal", None), ("oblique", Some("50%"))] {
            let declaration = crate::css::FontFaceDecl {
                family: "test1".into(), style: Some(style.into()), size_adjust: adjust.map(Into::into),
                ..Default::default()
            };
            assert!(crate::layout::load_font_face_bytes(&mut fonts, &declaration, std::sync::Arc::new(bytes.clone())));
        }
        let adjust = |fonts: &mut FontSystem, style| super::matched_face_size_adjust(fonts, "test1",
            Weight::NORMAL, style, cosmic_text::Stretch::Normal);
        assert_eq!(adjust(&mut fonts, cosmic_text::Style::Normal), Some(1.0));
        assert_eq!(adjust(&mut fonts, cosmic_text::Style::Oblique), Some(0.5));
        // An italic request falls back to the oblique face (csswg-drafts #9389).
        assert_eq!(adjust(&mut fonts, cosmic_text::Style::Italic), Some(0.5));
    }).join().unwrap();
}

/// csswg-drafts #7999 (WPT `synthetic-bold-out-of-capabilities-range`): a
/// variable face whose `wght` axis (400–500) is its capability clamps a 900
/// request to the axis instead of synthesizing bold; a `400` descriptor on
/// the same file still synthesizes.
#[test]
fn variable_axis_capability_does_not_synthesize_bold_beyond_the_axis() {
    std::thread::spawn(|| {
        let path = concat!(env!("CARGO_MANIFEST_DIR"),
            "/data/wpt/wpt/css/css-fonts/support/fonts/RobotoExtremo-VF-wght-400-500.subset.ttf");
        let Ok(bytes) = std::fs::read(path) else { return; };
        for (descriptor, missing) in [(None, false), (Some("auto"), false), (Some("400"), true)] {
            let mut fonts = webcanvas::fonts::new_font_system();
            let declaration = crate::css::FontFaceDecl {
                family: "inter".into(), weight: descriptor.map(Into::into), ..Default::default()
            };
            assert!(crate::layout::load_font_face_bytes(&mut fonts, &declaration, std::sync::Arc::new(bytes.clone())));
            let attrs = Attrs::new().family(Family::Name("inter")).weight(Weight::BLACK);
            let selected = super::matching_family_faces(&mut fonts, &attrs);
            assert_eq!(selected.len(), 1);
            let resolved = selected[0].resolve_synthesis(webcanvas::fonts::FontSynthesis::default());
            assert_eq!(resolved.capabilities.weight_axis, Some([400.0, 500.0]));
            assert_eq!(resolved.missing_bold, missing, "descriptor={descriptor:?}");
            assert_eq!(resolved.raster_options.synthetic_bold, missing);
        }
    }).join().unwrap();
}

/// css-fonts-4 §2.8 `font-synthesis-style: oblique-only` (csswg-drafts#9390,
/// WPT `font-synthesis-style-oblique-only`): an italic request falls back to
/// a normal face, not an oblique one; `auto`/`none` keep the oblique fallback.
#[test]
fn oblique_only_italic_request_skips_oblique_faces() {
    std::thread::spawn(|| {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/data/wpt/wpt/css/css-fonts/resources/");
        let (Ok(a), Ok(b)) = (std::fs::read(format!("{dir}markA.ttf")), std::fs::read(format!("{dir}markB.ttf")))
            else { return; };
        let mut fonts = webcanvas::fonts::new_font_system();
        for (bytes, style) in [(a, "normal"), (b, "oblique")] {
            let declaration = crate::css::FontFaceDecl {
                family: "test".into(), style: Some(style.into()), ..Default::default()
            };
            assert!(crate::layout::load_font_face_bytes(&mut fonts, &declaration, std::sync::Arc::new(bytes)));
        }
        let mut matched = |policy| {
            let mut style = crate::types::ComputedStyle::default();
            style.font.font_style = crate::types::FontStyle::Italic;
            style.font.font_synthesis_style = policy;
            let mut attrs = Attrs::new().family(Family::Name("test")).style(cosmic_text::Style::Italic);
            if let Some(features) = style.shaping_font_features() {
                attrs = attrs.font_features((*features).clone());
            }
            let faces = super::matching_family_faces(&mut fonts, &attrs);
            assert!(!faces.is_empty());
            // Shaping re-queries the bound family with the italic request,
            // which must still reach the matched face.
            for face in &faces {
                let bound = face.attrs.as_attrs();
                let Family::Name(family) = bound.family else { panic!("named binding") };
                let shaped = fonts.db().query(&fontdb::Query {
                    families: &[fontdb::Family::Name(family)],
                    weight: bound.weight, stretch: bound.stretch, style: bound.style,
                }).unwrap();
                assert_eq!(fonts.db().face(shaped).unwrap().style, fonts.db().face(face.id).unwrap().style);
            }
            faces.iter().map(|face| fonts.db().face(face.id).unwrap().style).collect::<Vec<_>>()
        };
        use webcanvas::fonts::FontSynthesisStyle as Policy;
        assert_eq!(matched(Policy::ObliqueOnly), vec![cosmic_text::Style::Normal]);
        assert_eq!(matched(Policy::Auto), vec![cosmic_text::Style::Oblique]);
        assert_eq!(matched(Policy::None), vec![cosmic_text::Style::Oblique]);
    }).join().unwrap();
}

/// css-fonts-4 §7.1 steps 4/9: a variable face with a `slnt` axis supplies
/// `font-style: oblique <angle>` as `slnt = -angle` (clamped to the
/// descriptor's oblique range) without synthesis, and an explicit
/// `font-variation-settings: 'slnt' N` sets the axis directly
/// (WPT `font-face-style-{auto,default}-variable`).
#[test]
fn oblique_angle_and_slnt_settings_drive_the_slant_axis() {
    std::thread::spawn(|| {
        use crate::layout::inline_layout::resolved_css_font_spans;
        let path = concat!(env!("CARGO_MANIFEST_DIR"),
            "/data/wpt/wpt/css/css-fonts/support/fonts/Inter-VF.subset.ttf");
        let Ok(bytes) = std::fs::read(path) else { return; };
        let bytes = std::sync::Arc::new(bytes);
        let options = |descriptor: Option<&str>, style: crate::types::FontStyle, angle: Option<f32>,
            slnt: Option<f32>| {
            let mut fonts = webcanvas::fonts::new_font_system();
            let declaration = crate::css::FontFaceDecl {
                family: "inter".into(), style: descriptor.map(Into::into), ..Default::default()
            };
            assert!(crate::layout::load_font_face_bytes(&mut fonts, &declaration, bytes.clone()));
            let mut computed = crate::types::ComputedStyle::default();
            computed.font.font_style = style;
            computed.font.font_style_oblique_angle = angle;
            if let Some(value) = slnt {
                computed.rare_mut().font_variation_settings = vec![("slnt".into(), value)];
            }
            let mut attrs = Attrs::new().family(Family::Name("inter")).style(match style {
                crate::types::FontStyle::Oblique => cosmic_text::Style::Oblique,
                crate::types::FontStyle::Italic => cosmic_text::Style::Italic,
                crate::types::FontStyle::Normal => cosmic_text::Style::Normal,
            });
            if let Some(features) = computed.shaping_font_features() {
                attrs = attrs.font_features((*features).clone());
            }
            let policy = webcanvas::fonts::FontSynthesis::default();
            let spans = resolved_css_font_spans(&mut fonts, "text", "inter", &attrs, policy);
            let resolved = spans[0].resolved.as_ref().expect("the web face");
            (resolved.raster_options.synthetic_italic, resolved.raster_options.slant_axis)
        };
        use crate::types::FontStyle::{Italic, Normal, Oblique};
        for descriptor in [None, Some("auto")] {
            assert_eq!(options(descriptor, Oblique, Some(10.0), None), (false, Some(-1000)));
            assert_eq!(options(descriptor, Oblique, Some(5.0), None), (false, Some(-500)));
            // Bare `oblique` is 14deg, clamped to the face's -10..0 axis.
            assert_eq!(options(descriptor, Oblique, None, None), (false, Some(-1000)));
            assert_eq!(options(descriptor, Normal, None, None), (false, None));
            // No `ital` axis: italic is still synthesized.
            assert_eq!(options(descriptor, Italic, None, None), (true, None));
        }
        // The WPT reference: an `oblique 10deg 0deg` face with explicit settings.
        assert_eq!(options(Some("oblique 10deg 0deg"), Normal, None, Some(-5.0)), (false, Some(-500)));
        assert_eq!(options(Some("oblique 0deg 4deg"), Oblique, Some(10.0), None), (false, Some(-400)));
        // A `normal` descriptor does not lend its axis to an oblique request.
        assert_eq!(options(Some("normal"), Oblique, Some(10.0), None), (true, None));
        // css-fonts-4 §7.1 steps 6/10: a `font-variation-settings` descriptor
        // `slnt` applies, and the property's `slnt` overrides it (WPT
        // `font-variation-settings-descriptor-01`).
        for (property, expected) in [(None, -1000), (Some(-5.0), -500)] {
            let mut fonts = webcanvas::fonts::new_font_system();
            let declaration = crate::css::FontFaceDecl {
                family: "inter".into(), variation_settings: Some("'slnt' -20".into()), ..Default::default()
            };
            assert!(crate::layout::load_font_face_bytes(&mut fonts, &declaration, bytes.clone()));
            let mut computed = crate::types::ComputedStyle::default();
            if let Some(value) = property {
                computed.rare_mut().font_variation_settings = vec![("slnt".into(), value)];
            }
            let mut attrs = Attrs::new().family(Family::Name("inter"));
            if let Some(features) = computed.shaping_font_features() {
                attrs = attrs.font_features((*features).clone());
            }
            let spans = resolved_css_font_spans(&mut fonts, "text", "inter", &attrs,
                webcanvas::fonts::FontSynthesis::default());
            let resolved = spans[0].resolved.as_ref().expect("the web face");
            assert_eq!(resolved.raster_options.slant_axis, Some(expected), "property={property:?}");
        }
    }).join().unwrap();
}

/// css-fonts-4 §5.2 over descriptor ranges (WPT `css-fonts/matching`): stretch
/// is narrowed before style, style (oblique angles with their search
/// directions) before weight, and the chosen face's axes take the request
/// clamped to its ranges (`slnt` is the negated angle).
#[test]
fn descriptor_ranges_match_stretch_then_oblique_angle_then_weight() {
    std::thread::spawn(|| {
        use crate::layout::inline_layout::resolved_css_font_spans;
        let path = concat!(env!("CARGO_MANIFEST_DIR"),
            "/data/wpt/wpt/css/css-fonts/matching/resources/variabletest_matching.ttf");
        let Ok(bytes) = std::fs::read(path) else { return; };
        let bytes = std::sync::Arc::new(bytes);
        let resolve = |faces: &[(&str, &str, &str)], stretch: f32, angle: Option<f32>, weight: u16| {
            let mut fonts = webcanvas::fonts::new_font_system();
            for (stretch, style, weight) in faces {
                let declaration = crate::css::FontFaceDecl { family: "variable_axes".into(),
                    stretch: Some((*stretch).into()), style: Some((*style).into()),
                    weight: Some((*weight).into()), ..Default::default() };
                assert!(crate::layout::load_font_face_bytes(&mut fonts, &declaration, bytes.clone()));
            }
            let mut computed = crate::types::ComputedStyle::default();
            computed.font.font_stretch = stretch;
            computed.font.font_style = if angle.is_some() { crate::types::FontStyle::Oblique }
                else { crate::types::FontStyle::Normal };
            computed.font.font_style_oblique_angle = angle;
            let mut attrs = Attrs::new().family(Family::Name("variable_axes")).weight(Weight(weight))
                .stretch(crate::layout::inline_layout::stretch_from_percent(stretch))
                .style(if angle.is_some() { cosmic_text::Style::Oblique } else { cosmic_text::Style::Normal });
            if let Some(features) = computed.shaping_font_features() {
                attrs = attrs.font_features((*features).clone());
            }
            let policy = webcanvas::fonts::FontSynthesis { weight: false, style: webcanvas::fonts::FontSynthesisStyle::None,
                ..Default::default() };
            let spans = resolved_css_font_spans(&mut fonts, "MNOP", "variable_axes", &attrs, policy);
            let resolved = spans[0].resolved.as_ref().expect("a web face");
            (resolved.raster_options.width_axis, resolved.raster_options.slant_axis,
                resolved.bound_attrs.as_attrs().weight.0)
        };
        // fixed-stretch-style-over-weight: style wins over weight.
        let fixed = [("100%", "oblique -67.5deg -45deg", "700 800"), ("100%", "oblique 45deg 67.5deg", "200 300")];
        assert_eq!(resolve(&fixed, 100.0, Some(-90.0), 100), (None, Some(6750), 700));
        assert_eq!(resolve(&fixed, 100.0, Some(-20.0), 400), (None, Some(4500), 700));
        assert_eq!(resolve(&fixed, 100.0, None, 500), (None, Some(-4500), 300));
        assert_eq!(resolve(&fixed, 100.0, Some(20.0), 600), (None, Some(-4500), 300));
        assert_eq!(resolve(&fixed, 100.0, Some(90.0), 900), (None, Some(-6750), 300));
        // stretch-distance-over-weight-distance: stretch wins over style and weight.
        let distance = [("62.5% 75%", "oblique 45deg 67.5deg", "700 800"), ("62.5% 75%", "oblique 90deg", "200 300"),
            ("125% 150%", "oblique -67.5deg -45deg", "200 300"), ("125% 150%", "oblique -90deg", "700 800")];
        assert_eq!(resolve(&distance, 50.0, Some(-90.0), 100), (Some(6250), Some(-4500), 700));
        assert_eq!(resolve(&distance, 200.0, Some(90.0), 900), (Some(15000), Some(4500), 300));
    }).join().unwrap();
}

/// css-fonts-4 §4.7: `size-adjust` scales only the glyphs of its own face.
/// Shaping runs at the family's scale (the first available font), and a
/// fallback span is resized back to the unadjusted size (WPT `size-adjust-01`).
#[test]
fn size_adjust_resizes_only_spans_of_its_face() {
    std::thread::spawn(|| {
        use crate::layout::inline_layout::{resolved_css_font_spans, set_font_metric_override, FontMetricOverride};
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/data/wpt/wpt/fonts/Ahem.ttf");
        let Ok(bytes) = std::fs::read(path) else { return; };
        let mut fonts = webcanvas::fonts::new_font_system();
        let declaration = crate::css::FontFaceDecl { family: "large-font".into(),
            size_adjust: Some("150%".into()), unicode_range: Some("U+20,U+41-5A".into()), ..Default::default() };
        assert!(crate::layout::load_font_face_bytes(&mut fonts, &declaration, std::sync::Arc::new(bytes)));
        set_font_metric_override("large-font", FontMetricOverride { size_adjust: Some(1.5), ..Default::default() });
        let family = "large-font, sans-serif";
        let attrs = Attrs::new().family(Family::Name("large-font"));
        let policy = webcanvas::fonts::FontSynthesis::default();
        let text = "AbC";
        let spans = resolved_css_font_spans(&mut fonts, text, family, &attrs, policy);
        let shaped = super::caps_shaping(&mut fonts, text, &spans, Metrics::new(60.0, 100.0), policy, family, 1.0)
            .expect("the fallback span is resized");
        let sizes: Vec<_> = shaped.spans.iter().map(|(range, attrs)| (&shaped.text[range.clone()],
            attrs.metrics_opt.map(|metrics| Metrics::from(metrics).font_size))).collect();
        assert_eq!(sizes, vec![("A", None), ("b", Some(40.0)), ("C", None)]);
        set_font_metric_override("large-font", FontMetricOverride::default());
    }).join().unwrap();
}

/// Shapes `text` in the web face `family` loaded from a WPT font with the
/// given private markers, through the variant binding layout and paint use
/// (`caps_shaping`); returns the glyph ids and the shaping face families.
fn shape_with_markers(path: &str, family: &str, text: &str, markers: &[(cosmic_text::FeatureTag, u32)],
    size: f32) -> Option<(Vec<u16>, Vec<String>)> {
    let bytes = std::fs::read(path).ok()?;
    let mut fonts = webcanvas::fonts::new_font_system();
    let declaration = crate::css::FontFaceDecl { family: family.into(), ..Default::default() };
    assert!(crate::layout::load_font_face_bytes(&mut fonts, &declaration, std::sync::Arc::new(bytes)));
    let mut features = cosmic_text::FontFeatures::new();
    for &(tag, value) in markers { features.set(tag, value); }
    let attrs = Attrs::new().family(Family::Name(family)).font_features(features);
    let policy = webcanvas::fonts::FontSynthesis::default();
    let spans = crate::layout::inline_layout::resolved_css_font_spans(&mut fonts, text, family, &attrs, policy);
    let metrics = Metrics::new(size, size * 1.25);
    let shaped = super::caps_shaping(&mut fonts, text, &spans, metrics, policy, family, 1.0);
    let mut buffer = Buffer::new(&mut fonts, metrics);
    match &shaped {
        Some(shaped) => buffer.set_rich_text(shaped.rich_text(), &attrs, Shaping::Advanced, None),
        None => buffer.set_rich_text(spans.iter().map(|span| (span.text, span.attrs.as_attrs())),
            &attrs, Shaping::Advanced, None),
    }
    buffer.shape_until_scroll(&mut fonts, false);
    let glyphs: Vec<_> = buffer.layout_runs().flat_map(|run| run.glyphs.iter().cloned()).collect();
    let faces = glyphs.iter().map(|glyph| fonts.db().face(glyph.font_id)
        .map(|face| face.families[0].0.clone()).unwrap_or_default()).collect();
    WIDTH.with(|width| width.set(buffer.layout_runs().map(|run| run.line_w).sum()));
    Some((glyphs.iter().map(|glyph| glyph.glyph_id).collect(), faces))
}

thread_local! {
    /// The line width of the last `shape_with_markers` call.
    static WIDTH: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) };
}

/// css-fonts-4 §7.1: a requested `wdth` reaches the advances too (the
/// shaper only sees `wght`, so the variant carries located advances; WPT
/// css-fonts `font-face-stretch-*-variable` references).
#[test]
fn variation_settings_move_advances() {
    std::thread::spawn(|| {
        let path = concat!(env!("CARGO_MANIFEST_DIR"),
            "/data/wpt/wpt/css/css-fonts/support/fonts/RobotoExtremo-VF.subset.ttf");
        let marker = super::face_variants::VARIATIONS_MARKER;
        let none = super::face_variants::NO_OPTICAL_SIZING_MARKER;
        let width = |markers: &[(cosmic_text::FeatureTag, u32)]| {
            shape_with_markers(path, "roboto", "Filler Text", markers, 40.0)
                .map(|_| WIDTH.with(|width| width.get()))
        };
        let Some(normal) = width(&[(none, 1)]) else { return; };
        let narrow = super::face_variants::intern_variations(&[(*b"wdth", 50.0)]);
        let condensed = width(&[(none, 1), (marker, narrow)]).unwrap();
        assert!(condensed < normal - 5.0, "wdth 50 narrows the advances: {condensed} vs {normal}");
        // `font-stretch: 50%` on this web face (descriptor `auto`, whose
        // width instances move advances) takes the same width
        // (WPT `font-face-stretch-auto-variable`).
        let stretch = super::feature_selection::STRETCH_MARKER;
        let stretched = width(&[(none, 1), (stretch, 5000)]).unwrap();
        assert!((stretched - condensed).abs() < 0.01, "font-stretch 50%: {stretched} vs {condensed}");
    }).join().unwrap();
}

/// css-fonts-4 §6.2 / HTML `lang`: the content language selects the
/// OpenType language system. Lato's Turkish system has no `fi` ligature
/// (WPT css-fonts `lang-attribute-affects-rendering`, `font-language-override-01`).
#[test]
fn content_language_selects_the_opentype_language_system() {
    std::thread::spawn(|| {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/data/wpt/wpt/fonts/Lato-Medium.ttf");
        let language = super::face_variants::LANGUAGE_MARKER;
        let tag = |value: &str| super::face_variants::opentype_language(value);
        let Some((english, _)) = shape_with_markers(path, "lato", "fi", &[], 50.0) else { return; };
        let (turkish, faces) = shape_with_markers(path, "lato", "fi", &[(language, tag("tr"))], 50.0).unwrap();
        assert_eq!(english.len(), 1, "the default system ligates fi");
        assert_eq!(turkish.len(), 2, "the Turkish system does not: {turkish:?}");
        assert!(faces.iter().all(|face| face.contains(":x:")), "shaped by the variant: {faces:?}");
        let (german, faces) = shape_with_markers(path, "lato", "fi", &[(language, tag("de"))], 50.0).unwrap();
        assert_eq!(german, english, "a language the face shapes like the default");
        let _ = faces;
    }).join().unwrap();
}

/// css-fonts-4 §7.1: `font-variation-settings` axes beyond `wght` reach the
/// shaper. variabletest_box substitutes `r` through `rvrn` from FVTT 5
/// (WPT css-fonts `variations/variable-gsub`).
#[test]
fn variation_settings_reach_feature_variations_in_shaping() {
    std::thread::spawn(|| {
        let path = concat!(env!("CARGO_MANIFEST_DIR"),
            "/data/wpt/wpt/css/css-fonts/variations/resources/variabletest_box.ttf");
        let marker = super::face_variants::VARIATIONS_MARKER;
        let none = super::face_variants::NO_OPTICAL_SIZING_MARKER;
        let Some((base, _)) = shape_with_markers(path, "box", "r", &[(none, 1)], 100.0) else { return; };
        let low = super::face_variants::intern_variations(&[(*b"FVTT", 2.0)]);
        let high = super::face_variants::intern_variations(&[(*b"FVTT", 10.0)]);
        let (below, _) = shape_with_markers(path, "box", "r", &[(none, 1), (marker, low)], 100.0).unwrap();
        let (above, faces) = shape_with_markers(path, "box", "r", &[(none, 1), (marker, high)], 100.0).unwrap();
        assert_eq!(below, base, "below FVTT 5 the base glyph stays");
        assert_ne!(above, base, "rvrn substitutes from FVTT 5: {faces:?}");
        let (upper, _) = shape_with_markers(path, "box", "R", &[(none, 1)], 100.0).unwrap();
        eprintln!("r@10 {above:?} R {upper:?} r {base:?}");
    }).join().unwrap();
}

/// css-fonts-4 §4.1: a document's `@font-face` rules leave with it. An
/// `ascent-override` on a `local()` alias named like the installed family
/// must not reach the next document of the same renderer (navigation) or
/// another renderer on the thread (the WPT probe gives each page a fresh
/// renderer: `ascent-descent-override` once overrode `Ahem` for
/// `font-colorization`'s reference, which uses the installed Ahem).
#[test]
fn document_font_face_overrides_leave_with_the_document() {
    let overriding = r#"<style>
        @font-face { font-family: Arial; src: local("Arial"); ascent-override: 200%; descent-override: 50%; }
        #m { font-family: Arial; font-size: 20px; }</style><div id="m">A</div>"#;
    let plain = r#"<style>#m { font-family: Arial; font-size: 20px; }</style><div id="m">A</div>"#;
    let height = |renderer: &mut crate::Renderer, html: &str| {
        let mut doc = renderer.load_html(html, 400.0);
        crate::tests::harness::finish_pending_document_fonts(renderer, &mut doc, 400.0);
        crate::tests::test_grid::find_by_id(&doc.root, "m").unwrap().layout.content_rect.h
    };
    let mut renderer = crate::Renderer::new();
    let arial = fontdb::Query { families: &[fontdb::Family::Name("Arial")], ..Default::default() };
    if renderer.font_system.db().query(&arial).is_none() {
        eprintln!("Arial is unavailable on this host — skipping");
        return;
    }
    let natural = height(&mut renderer, plain);
    let overridden = height(&mut renderer, overriding);
    assert!((overridden - 50.0).abs() <= 1.0, "overridden line box: {overridden}, natural {natural}");
    assert_eq!(height(&mut renderer, plain), natural, "navigation retires the previous document's faces");
    {
        let mut other = crate::Renderer::new();
        let overridden = height(&mut other, overriding);
        assert!((overridden - 50.0).abs() <= 1.0, "second renderer: {overridden}");
    }
    assert_eq!(height(&mut renderer, plain), natural, "a dropped renderer's document leaves no overrides");
}

/// css-fonts-4 §4.7: an `@font-face` `font-feature-settings` descriptor
/// applies to every word shaped with the face (WPT
/// `font-feature-settings-descriptor-binary`: `"smcp" 1` on a Roboto subset
/// renders "Filler text" as small capitals; a word whose first letter has
/// no small-cap variant kept the feature from the whole word).
#[test]
fn descriptor_feature_settings_apply_to_every_word() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"),
        "/data/wpt/wpt/css/css-fonts/font-feature-settings-descriptor-binary.html");
    let Ok(html) = std::fs::read_to_string(path) else { return; };
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(&html, 800.0);
    crate::tests::harness::finish_pending_document_fonts(&mut renderer, &mut doc, 800.0);
    let fonts = &mut renderer.font_system;
    let attrs = Attrs::new().family(Family::Name("Roboto Regular"));
    let smcp = cosmic_text::FeatureTag::new(b"smcp");
    for text in ["Filler", "iller", "text", "def", "Filler text"] {
        let spans = crate::layout::inline_layout::css_font_spans(fonts, text, "Roboto Regular", &attrs);
        assert!(!spans.is_empty(), "{text}");
        let dump: Vec<_> = spans.iter().map(|(piece, span)| (piece, span.family_owned.clone(), span.weight,
            span.font_features.features.clone())).collect();
        // Every piece the descriptor's face shapes carries its features. A
        // cluster the subset lacks (`F`) takes the platform fallback's face
        // (CoreText's cascade gives Helvetica), a family of its own, so it is
        // its own shaping run and cannot strip them from its neighbours; an
        // uncovered cluster that keeps the CSS name takes them along
        // (`resolved_css_font_spans`).
        for (piece, span) in &spans {
            let own_face = matches!(&span.family_owned, cosmic_text::FamilyOwned::Name(name) if &**name == "Roboto Regular");
            assert!(!own_face || span.font_features.features.iter().any(|feature| feature.tag == smcp && feature.value == 1),
                "{text:?}: piece {piece:?} lacks the descriptor's smcp: {dump:?}");
        }
        assert!(spans.iter().any(|(_, span)| matches!(&span.family_owned,
            cosmic_text::FamilyOwned::Name(name) if &**name == "Roboto Regular")), "{text:?}: {dump:?}");
    }
    // The glyphs of "iller" inside "Filler" are its small capitals.
    let glyphs = |fonts: &mut FontSystem, text: &str| -> Vec<u16> {
        let spans = crate::layout::inline_layout::css_font_spans(fonts, text, "Roboto Regular", &attrs);
        let mut buffer = Buffer::new_empty(Metrics::new(40.0, 48.0));
        buffer.set_rich_text(spans.iter().map(|(piece, span)| (*piece, span.as_attrs())), &attrs,
            Shaping::Advanced, None);
        buffer.shape_until_scroll(fonts, false);
        buffer.layout_runs().flat_map(|run| run.glyphs.iter().map(|glyph| glyph.glyph_id)).collect()
    };
    let whole = glyphs(fonts, "Filler");
    let tail = glyphs(fonts, "iller");
    assert_eq!(whole[1..], tail[..], "the small capitals of \"iller\" inside \"Filler\"");
    let plain = glyphs(fonts, "iller");
    let _ = plain;
}

/// css-fonts-4 §7.1: an `@font-face` `font-variation-settings` `wght`
/// applies after `font-weight` and before the property's settings (WPT
/// `font-variation-settings-descriptor-04`).
#[test]
fn descriptor_weight_axis_follows_font_weight_and_precedes_the_property() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"),
        "/data/wpt/wpt/css/css-fonts/support/fonts/RobotoExtremo-VF.subset.ttf");
    let Ok(bytes) = std::fs::read(path) else { return; };
    let mut fonts = webcanvas::fonts::new_font_system();
    let declaration = crate::css::FontFaceDecl { family: "roboto".into(),
        variation_settings: Some("'wdth' 125, 'wght' 600.7".into()), ..Default::default() };
    assert!(crate::layout::load_font_face_bytes(&mut fonts, &declaration, std::sync::Arc::new(bytes)));
    let family = Family::Name("roboto");
    // The subset maps only `e`, `t` and `x`: those pieces bind to the face
    // (through its internal alias) and carry its weight; the others keep
    // the element's. `dump` names each piece's binding.
    let weights = |fonts: &mut FontSystem, attrs: &Attrs<'_>| -> (Vec<u16>, String) {
        let spans = crate::layout::inline_layout::css_font_spans(fonts, "Filler Text", "roboto", attrs);
        let dump = format!("{:?}", spans.iter().map(|(piece, span)| (piece, span.family_owned.clone(), span.weight))
            .collect::<Vec<_>>());
        let bound: Vec<u16> = spans.iter().filter(|(piece, _)| piece.chars().all(|c| "etx".contains(c)))
            .map(|(_, span)| span.weight.0).collect();
        assert_eq!(bound.len(), 2, "{dump}");
        (bound, dump)
    };
    let (bound, dump) = weights(&mut fonts, &Attrs::new().family(family));
    assert_eq!(bound, vec![600, 600], "descriptor wght over font-weight: {dump}");
    // `font-weight: 400; font-variation-settings: 'wght' 300`: the marker
    // carries both, and the folded request weight is what callers pass.
    let mut features = cosmic_text::FontFeatures::new();
    features.set(super::feature_selection::PROPERTY_WEIGHT_AXIS_MARKER, (400 << 16) | 300);
    let property = Attrs::new().family(family).weight(Weight(300)).font_features(features);
    let (bound, dump) = weights(&mut fonts, &property);
    assert_eq!(bound, vec![300, 300], "the property's wght wins: {dump}");
}

/// Dot-prefixed system UI faces (`.AppleSystemUIFont`, `.SF NS Mono`) are
/// not reachable by name, as in Chrome and WebKit (WPT css-fonts
/// `standard-font-family`); only `system-ui` reaches them.
#[test]
fn dot_prefixed_system_faces_are_not_reachable_by_name() {
    let mut fonts = webcanvas::fonts::new_font_system();
    let mut hidden = fonts.db().faces().next().unwrap().clone();
    hidden.id = fontdb::ID::dummy();
    hidden.families = vec![(".Hidden UI Face".into(), fontdb::Language::English_UnitedStates)];
    fonts.db_mut().push_face_info(hidden);
    crate::layout::inline_layout::clear_font_family_caches();
    let resolved = crate::layout::inline_layout::resolve_css_family(&fonts, "'.Hidden UI Face', monospace");
    assert!(!matches!(&resolved, crate::layout::inline_layout::ResolvedFamily::Named(name) if name.starts_with('.')),
        "{resolved:?}");
    let attrs = Attrs::new();
    let spans = crate::layout::inline_layout::css_font_spans(&mut fonts, "x", "'.Hidden UI Face', monospace", &attrs);
    let families: Vec<_> = spans.iter().map(|(_, span)| span.family_owned.clone()).collect();
    assert!(families.iter().all(|family| !matches!(family,
        cosmic_text::FamilyOwned::Name(name) if name.starts_with('.'))), "no span binds to a dot-prefixed name: {families:?}");
}

/// css-fonts-4 §5.2: a stack with no available family uses the default
/// face, the one the initial `font-family` gives (WPT css-fonts
/// `font-family-name-017`: `CSSTest Unknown` renders like no `font-family`).
#[test]
fn unknown_families_fall_back_to_the_initial_default_face() {
    let fonts = webcanvas::fonts::new_font_system();
    crate::layout::inline_layout::clear_font_family_caches();
    let initial = crate::types::ComputedStyle::default().font.font_family.clone();
    let resolved = crate::layout::inline_layout::resolve_css_family(&fonts, "Missing Unknown Family");
    let default = crate::layout::inline_layout::resolve_css_family(&fonts, &initial);
    assert_eq!(format!("{resolved:?}"), format!("{default:?}"), "initial {initial:?}");
}

/// css-fonts-4 §2.1.1: `system-ui` is the platform UI cascade. On macOS the
/// main system face has no Arabic, so `system-ui` used to pass Arabic
/// clusters to the next authored family (WPT css-fonts `system-ui-ar`,
/// `system-ui-ur`: a size-adjusted Naskh that must not be used); the SF
/// script faces now cover them, and Latin keeps the main face.
#[cfg(target_os = "macos")]
#[test]
fn system_ui_covers_arabic_script_with_the_platform_script_face() {
    std::thread::spawn(|| {
        use crate::layout::inline_layout::resolved_css_font_spans;
        let mut fonts = FontSystem::new();
        let has = |fonts: &FontSystem, name: &str| fonts.db().faces()
            .any(|face| face.families.iter().any(|(family, _)| family == name));
        if !has(&fonts, ".SF Arabic") || !has(&fonts, "System Font") { return; }
        let family_of = |fonts: &FontSystem, id: fontdb::ID| fonts.db().face(id)
            .map(|face| face.families[0].0.clone()).unwrap_or_default();
        let attrs = Attrs::new();
        let policy = webcanvas::fonts::FontSynthesis::default();
        let spans = resolved_css_font_spans(&mut fonts, "\u{633}\u{644}\u{627}\u{645}",
            "Ahem, system-ui, serif", &attrs, policy);
        assert_eq!(spans.len(), 1);
        let arabic = family_of(&fonts, spans[0].resolved.as_ref().unwrap().physical_face_id);
        assert_eq!(arabic, ".SF Arabic");
        let spans = resolved_css_font_spans(&mut fonts, "AB", "system-ui, serif", &attrs, policy);
        let latin = family_of(&fonts, spans[0].resolved.as_ref().unwrap().physical_face_id);
        assert!(latin == "System Font" || latin == ".AppleSystemUIFont", "{latin}");
    }).join().unwrap();
}
