use super::*;

fn pair(value: &str) -> [CssLength; 2] {
    crate::css::value_parse::parse_border_spacing(value)
        .unwrap_or_else(|| panic!("invalid animated border-spacing: {value}"))
}

fn sample(from: &str, to: &str, progress: f32) -> [CssLength; 2] {
    pair(&interpolate_property_value("border-spacing", from, to, progress))
}

fn resolve(value: &[CssLength; 2], font: f32, root: f32, viewport: [f32; 2]) -> [f32; 2] {
    std::array::from_fn(|axis| value[axis].resolve_vp(font, 0.0, root, viewport[0], viewport[1]))
}

fn near(actual: [f32; 2], expected: [f32; 2]) {
    for axis in 0..2 {
        assert!((actual[axis] - expected[axis]).abs() < 0.001,
            "axis {axis}: actual={actual:?}, expected={expected:?}");
    }
}

#[test]
fn border_spacing_animation_snapshots_are_request_driven_and_capture_both_axes() {
    let mut style = ComputedStyle::default();
    crate::css::apply_property(&mut style, "border-spacing", "4px 8px");
    STYLE_PROPERTIES_SERIALIZED.with(|count| count.set(0));
    assert!(extract_animation_style_for(&style, |_| false).is_empty());
    assert_eq!(STYLE_PROPERTIES_SERIALIZED.with(|count| count.get()), 0);
    let requested = |property: &str| property == "border-spacing";
    let values = extract_animation_style_for(&style, requested);
    assert_eq!(values.len(), 1);
    assert_eq!(values["border-spacing"], "4px 8px");
    assert_eq!(STYLE_PROPERTIES_SERIALIZED.with(|count| count.get()), 1);
    assert!(!extract_transitionable_style_for(&style, |_| false).contains_key("border-spacing"));
    assert_eq!(extract_transitionable_style_for(&style, requested)["border-spacing"], "4px 8px");
    assert_eq!(extract_animation_style_for(&ComputedStyle::default(), requested)["border-spacing"], "0px 0px");
    crate::css::apply_property(&mut style, "border-spacing", "12px");
    assert_eq!(extract_keyframe_style_for(&style, requested)["border-spacing"], "12px 12px");
}

#[test]
fn border_spacing_animation_pairs_expand_single_values_and_interpolate_independently() {
    for (progress, expected) in [(0.0, [4.0, 4.0]), (0.25, [6.0, 8.0]),
        (0.5, [8.0, 12.0]), (1.0, [12.0, 20.0])] {
        near(resolve(&sample("4px", "12px 20px", progress), 16.0, 16.0, [800.0, 600.0]), expected);
    }
    assert!(!transition_values_are_discrete("border-spacing", "1em", "10px 2rem"));
    assert!(transition_property_matches("all", "border-spacing"));
    assert!(transition_property_matches("border-spacing", "border-spacing"));
    assert!(!transition_property_matches("border", "border-spacing"));
}

#[test]
fn border_spacing_animation_mixed_lengths_keep_font_viewport_and_logical_axis_context() {
    let values = sample("1em 2rem", "30px 4vw", 0.5);
    near(resolve(&values, 20.0, 10.0, [1000.0, 600.0]), [25.0, 30.0]);
    near(resolve(&values, 40.0, 20.0, [500.0, 300.0]), [35.0, 30.0]);
    for value in &values {
        assert!(!value.has_percentage());
        assert_eq!(value.resolve_vp(20.0, 0.0, 10.0, 1000.0, 600.0),
            value.resolve_vp(20.0, 999.0, 10.0, 1000.0, 600.0), "no invented percentage basis");
    }
    let values = sample("1vi 2vb", "3vi 4vb", 0.5);
    for (axes, expected) in [(ViewportAxes::Horizontal, [20.0, 18.0]),
        (ViewportAxes::Vertical, [12.0, 30.0])] {
        near(std::array::from_fn(|axis| values[axis].resolve_vp_in(
            20.0, 0.0, 10.0, 1000.0, 600.0, axes)), expected);
    }
}

#[test]
fn border_spacing_animation_clamps_computed_endpoints_and_overshooting_samples() {
    near(resolve(&sample("calc(0px - 10px)", "10px", 0.5), 16.0, 16.0, [800.0, 600.0]), [5.0, 5.0]);
    near(resolve(&sample("10px 40px", "20px 10px", 1.5), 16.0, 16.0, [800.0, 600.0]), [25.0, 0.0]);
    near(resolve(&sample("10px", "20px", -2.0), 16.0, 16.0, [800.0, 600.0]), [0.0, 0.0]);
    for invalid in ["10%", "calc(1px + 10%)", "-2px", "auto", "1px 2px 3px", "1."] {
        assert!(transition_values_are_discrete("border-spacing", invalid, "10px"), "{invalid}");
        assert!(transition_values_are_discrete("border-spacing", "10px", invalid), "{invalid}");
    }
}

#[test]
fn border_spacing_animation_endpoint_cache_reuses_typed_pairs_without_freezing_context() {
    ORIGIN_SAMPLE_CACHE.with(|cache| cache.borrow_mut().clear());
    let source = "1em calc(2rem + 1vw)";
    let Some(CssValue::LengthPair(a)) = parsed_length_component_sample("border-spacing", source) else { panic!("valid pair") };
    let Some(CssValue::LengthPair(b)) = parsed_length_component_sample("border-spacing", source) else { panic!("valid pair") };
    assert!(std::sync::Arc::ptr_eq(&a, &b));
    near(resolve(&a, 20.0, 10.0, [1000.0, 600.0]), [20.0, 30.0]);
    near(resolve(&b, 40.0, 20.0, [500.0, 300.0]), [40.0, 45.0]);
    for index in 0..ORIGIN_SAMPLE_CACHE_ENTRIES * 2 {
        assert!(parsed_length_component_sample("border-spacing", &format!("{index}px")).is_some());
    }
    ORIGIN_SAMPLE_CACHE.with(|cache| assert!(cache.borrow().values().map(HashMap::len).sum::<usize>() <= ORIGIN_SAMPLE_CACHE_ENTRIES));
}

#[test]
fn border_spacing_animation_sparse_keyframes_resolve_vars_and_use_both_underlying_axes() {
    let mut renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
    let mut doc = renderer.load_html_vp("<!doctype html><style>body{margin:0}\
        #owner{--spacing:20px 40px;border-spacing:4px 8px;animation:spacing 1s linear}\
        @keyframes spacing{50%{border-spacing:var(--spacing)}}\
        </style><table id=owner><tr><td>Text</td></tr></table>", 320.0, 160.0);
    let id = doc.get_element_by_id("owner").unwrap();
    let start = doc.active_animations[0].start_time;
    for elapsed in [250, 750] {
        doc.tick_animations(start + std::time::Duration::from_millis(elapsed));
        let values = &doc.animation_overrides[&id];
        let value = &values.iter().find(|(property, _)| property == "border-spacing").unwrap().1;
        near(resolve(&pair(value), 16.0, 16.0, [320.0, 160.0]), [12.0, 24.0]);
    }
}

#[test]
fn border_spacing_animation_normal_transitions_capture_and_sample_the_pair() {
    let mut renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
    let mut doc = renderer.load_html_vp("<!doctype html><style>\
        #owner{border-spacing:4px 8px;transition:border-spacing 1s linear}\
        </style><table id=owner><tr><td>Text</td></tr></table>", 320.0, 160.0);
    let id = doc.get_element_by_id("owner").unwrap();
    let start = std::time::Instant::now();
    doc.sync_transitions(start);
    crate::css::apply_property(std::sync::Arc::make_mut(&mut doc.find_webcore_mut(id).unwrap().style),
        "border-spacing", "20px 40px");
    doc.sync_transitions(start + std::time::Duration::from_millis(100));
    doc.tick_animations(start + std::time::Duration::from_millis(600));
    let values = &doc.animation_overrides[&id];
    let value = &values.iter().find(|(property, _)| property == "border-spacing").unwrap().1;
    near(resolve(&pair(value), 16.0, 16.0, [320.0, 160.0]), [12.0, 24.0]);
}

#[test]
fn border_spacing_animation_scoped_inheritance_resolves_non_table_owner_before_child_font() {
    for keyframes in [false, true] {
        let effect = if keyframes { "animation:spacing 1s linear" }
            else { "transition:border-spacing 1s linear" };
        let source = format!("<!doctype html><style>html{{font:12px 'Rune Cache Fixture'}}\
            body{{margin:0}}#owner{{font-size:20px;border-spacing:1em 1ch;{effect}}}\
            .table{{display:table;font-size:40px;border-collapse:separate}}#explicit{{border-spacing:inherit}}\
            #local{{border-spacing:7px 9px}}\
            @keyframes spacing{{from{{border-spacing:1em 1ch}}to{{border-spacing:3em 3ch}}}}\
            </style><div id=owner><div class=table id=natural><div style='display:table-row'><div style='display:table-cell'>Natural</div></div></div>\
            <table class=table id=explicit><tr><td>Explicit inheritance</td></tr></table>\
            <table class=table id=local><tr><td>Local declaration</td></tr></table></div>");
        let mut renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        let mut doc = renderer.load_html_vp(&source, 400.0, 300.0);
        let owner_id = doc.get_element_by_id("owner").unwrap();
        let owner_style = doc.find_webcore(owner_id).unwrap().style.clone();
        let ch = crate::layout::inline_layout::font_relative_ratios(&mut renderer.font_system, &owner_style).ch.unwrap();
        let root_font_px = doc.root_font_px();
        let start = if keyframes { doc.active_animations[0].start_time }
            else {
                let start = std::time::Instant::now();
                doc.sync_transitions(start);
                let root_ratios = crate::layout::inline_layout::font_relative_ratios(
                    &mut renderer.font_system, &doc.root.style);
                let style = std::sync::Arc::make_mut(&mut doc.find_webcore_mut(owner_id).unwrap().style);
                crate::css::apply_property(style, "border-spacing", "3em 3ch");
                // A transition's after-change target is computed in its owner,
                // just as in the real cascade, before endpoint discovery.
                crate::css::table_spacing::bind_owner_context(style, 20.0, root_font_px,
                    [400.0, 300.0], QueryContainerSizes::default());
                crate::css::table_spacing::finalize(style, &mut renderer.font_system, root_ratios, None);
                doc.sync_transitions(start);
                start
            };
        for elapsed in [250, 750] {
            doc.tick_animations(start + std::time::Duration::from_millis(elapsed));
            let overrides = doc.animation_overrides.clone();
            let restore = crate::css::apply_animation_overrides_scoped_with_context(
                &mut doc.root, &overrides, Some(&mut renderer.font_system), [400.0, 300.0], root_font_px);
            let expected = 20.0 * (1.0 + 2.0 * elapsed as f32 / 1000.0);
            for id in ["owner", "natural", "explicit"] {
                let style = &doc.find_webcore(doc.get_element_by_id(id).unwrap()).unwrap().style;
                assert!(matches!(style.border_spacing_h, CssLength::Px(_)),
                    "{id}: horizontal sample must be computed before inheritance (keyframes={keyframes})");
                assert!(matches!(style.border_spacing_v, CssLength::Px(_)),
                    "{id}: measured ch sample must be computed before inheritance (keyframes={keyframes})");
                near([style.border_spacing_h.resolve(40.0, 0.0, root_font_px),
                    style.border_spacing_v.resolve(40.0, 0.0, root_font_px)], [expected, expected * ch]);
            }
            let local = &doc.find_webcore(doc.get_element_by_id("local").unwrap()).unwrap().style;
            assert_eq!(local.border_spacing_h, CssLength::Px(7.0));
            assert_eq!(local.border_spacing_v, CssLength::Px(9.0));
            crate::css::restore_animation_overrides(&mut doc.root, restore);
        }
    }
}
