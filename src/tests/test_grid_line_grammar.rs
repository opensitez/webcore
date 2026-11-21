use super::*;
use crate::css::properties::PropertyId;

#[test]
fn grid_line_grammar_integer_math_named_components_and_compiled_payload_share_admission() {
    for (source, expected) in [("auto", "auto"), ("-2", "-2"), ("calc(2 * -1)", "-2"),
        ("calc(9 / 3)", "3"), ("min(4, 2)", "2"), ("calc(1.5)", "2"),
        ("content", "content"), ("calc(1 + 1) content", "2 content"),
        ("content calc(1 + 1)", "2 content"), ("span calc(4 / 2)", "span 2"),
        ("span content", "span content"), ("content calc(4 / 2) span", "span 2 content"),
        (r"\73 pan 2 c\6f ntent", "span 2 content"), ("2/**/content", "2 content"),
        (r"calc(2) a\.b", r"2 a\.b")] {
        assert_eq!(parse_grid_line_checked(source).unwrap().css(), expected, "{source}");
        assert!(crate::css::parser::supports_declaration_matches("grid-column-end", source), "{source}");
        let prepared = crate::css::pre_parse_value(PropertyId::GridColumnEnd, source);
        let CssValue::PreparedGridPlacement(payload) = &prepared else { panic!("not prepared: {source}") };
        let cloned = prepared.clone();
        let CssValue::PreparedGridPlacement(shared) = &cloned else { unreachable!() };
        assert!(std::sync::Arc::ptr_eq(payload, shared));
        let mut direct = ComputedStyle::default();
        crate::css::apply_property(&mut direct, "grid-column-end", source);
        let mut compiled = ComputedStyle::default();
        crate::css::apply_css_value(&mut compiled, PropertyId::GridColumnEnd, &prepared);
        assert_eq!(direct, compiled, "direct/compiled: {source}");
        assert_eq!(computed_grid_line(&direct, 3).css(), expected, "{source}");
    }
    let mut ordinary = ComputedStyle::default();
    crate::css::apply_property(&mut ordinary, "grid-column-end", "calc(2 * -1)");
    assert_eq!(ordinary.layout.grid_column_end, -2);
    assert!(ordinary.layout.grid_column_end_name.is_empty());
    assert!(ordinary.rare.is_none(), "ordinary numeric placement needs no rare storage");
}

#[test]
fn grid_line_grammar_invalid_lists_preserve_previous_style_atomically() {
    for (property, source) in [
        ("grid-column-end", "0"), ("grid-column-end", "calc(0)"), ("grid-column-end", "calc(.1)"),
        ("grid-column-end", "1."), ("grid-column-end", "2px"),
        ("grid-column-end", "calc(2px)"), ("grid-column-end", "calc(2 +)"),
        ("grid-column-end", "calc(1 + 2px)"), ("grid-column-end", "1 2"),
        ("grid-column-end", "one two"), ("grid-column-end", "auto one"),
        ("grid-column-end", "span"), ("grid-column-end", "span 0"),
        ("grid-column-end", "span -2"), ("grid-column-end", "span span 2"),
        ("grid-column-end", "span 2 3"), ("grid-column-end", "default"),
        // `span` outside the `<integer> || <custom-ident>` pair (Chrome 155).
        ("grid-column-end", "content span 2"), ("grid-column-end", "2 span first"),
        ("grid-column", "2 / calc(2 +)"), ("grid-column", "2 / 3 / 4"),
        ("grid-row", "2 /"), ("grid-area", "1 / 2 / 3 / 4 / 5"),
    ] {
        assert!(!crate::css::parser::supports_declaration_matches(property, source), "{property}: {source}");
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "grid-area", "2 / 3 / span 4 / 6");
        let before = style.clone();
        crate::css::apply_property(&mut style, property, source);
        assert_eq!(style, before, "direct {property}: {source}");
        crate::css::apply_css_value(&mut style, properties::resolve(property),
            &crate::css::pre_parse_value(properties::resolve(property), source));
        assert_eq!(style, before, "compiled {property}: {source}");
    }
}

#[test]
fn grid_line_grammar_span_math_range_matches_chrome_supports_and_computed_cssom() {
    let mut doc = crate::parse_html("<!doctype html><div id=target></div>");
    let id = doc.get_element_by_id("target").unwrap();
    let mut engine = crate::layout::LayoutEngine::new();
    for (source, valid, expected) in [("span calc(0)", true, "span 1"),
        ("span calc(-2)", true, "span 1"), ("span calc(.1)", true, "span 1"),
        ("span -2", false, "span 1"), ("calc(0)", false, "span 1"), ("calc(.1)", false, "span 1")] {
        assert_eq!(crate::css::parser::supports_declaration_matches("grid-column-end", source), valid, "{source}");
        let before = doc.get_style_property(id, "grid-column-end");
        doc.set_style_property(id, "grid-column-end", source);
        if !valid { assert_eq!(doc.get_style_property(id, "grid-column-end"), before, "invalid setter: {source}"); }
        engine.layout(&mut doc, 400.0);
        assert_eq!(doc.computed_style_property_current(id, "grid-column-end"), expected, "{source}");
    }
    doc.set_style_property(id, "grid-column", "2 / span calc(-2)");
    assert_eq!(doc.get_style_property(id, "grid-column-end").as_deref(), Some("span calc(-2)"),
        "specified math must not prematurely become computed span 1");
    engine.layout(&mut doc, 400.0);
    assert_eq!(doc.computed_style_property_current(id, "grid-column-end"), "span 1");
}

#[test]
fn grid_line_grammar_named_projection_is_prepared_once_not_per_cascade_target() {
    let prepared = prepare_grid_placement(PropertyId::GridColumn, "heading calc(1 + 1) / span 3 heading").unwrap();
    GRID_LINE_PROJECTIONS.with(|count| count.set(0));
    for _ in 0..16 {
        let mut style = ComputedStyle::default();
        apply_prepared_grid_placement(&mut style, &prepared);
        assert_eq!(style.layout.grid_column_start_name, "2 heading");
        assert_eq!(style.layout.grid_column_end_name, "span 3 heading");
        assert!(style.rare.is_none());
    }
    assert_eq!(GRID_LINE_PROJECTIONS.with(|count| count.get()), 0);
}

#[test]
fn grid_line_grammar_authored_cssom_expands_reconstructs_resets_and_preserves_pending_shorthands() {
    let mut doc = crate::parse_html("<!doctype html><div id=target></div>");
    let id = doc.get_element_by_id("target").unwrap();
    for (property, value, expected) in [
        ("grid-row", "content", vec![("grid-row-start", "content"), ("grid-row-end", "content")]),
        ("grid-column", "2 / -2", vec![("grid-column-start", "2"), ("grid-column-end", "-2")]),
        ("grid-area", "1 / 2 / span 3 / 5", vec![("grid-row-start", "1"), ("grid-column-start", "2"),
            ("grid-row-end", "span 3"), ("grid-column-end", "5")]),
    ] {
        doc.set_style_property(id, property, value);
        assert_eq!(doc.get_style_property(id, property).as_deref(), Some(value), "shorthand {property}");
        for (name, expected) in expected { assert_eq!(doc.get_style_property(id, name).as_deref(), Some(expected), "{property}: {name}"); }
    }
    doc.set_style_property(id, "grid-row", "2");
    assert_eq!(doc.get_style_property(id, "grid-row-end").as_deref(), Some("auto"));
    assert_eq!(doc.get_style_property(id, "grid-row").as_deref(), Some("2"));
    doc.set_style_property(id, "grid-row-end", "4");
    assert_eq!(doc.get_style_property(id, "grid-row").as_deref(), Some("2 / 4"));
    doc.set_style_property(id, "grid-column", "2 / -2 !important");
    for name in ["grid-column-start", "grid-column-end"] {
        assert_eq!(doc.get_style_property_priority(id, name).as_deref(), Some("important"));
    }
    doc.set_style_property(id, "grid-column-end", "-3");
    assert_eq!(doc.get_style_property(id, "grid-column").as_deref(), Some(""), "mixed priorities");
    doc.set_style_property(id, "grid-area", "inherit");
    assert_eq!(doc.get_style_property(id, "grid-area").as_deref(), Some("inherit"));
    for name in GRID_PLACEMENT_LONGHANDS { assert_eq!(doc.get_style_property(id, name).as_deref(), Some("inherit")); }
    doc.set_style_property(id, "grid-area", "var(--placement)");
    assert_eq!(doc.get_style_property(id, "grid-area").as_deref(), Some("var(--placement)"));
    for name in GRID_PLACEMENT_LONGHANDS { assert_eq!(doc.get_style_property(id, name).as_deref(), Some("")); }
    let before = doc.get_attribute(id, "style");
    doc.set_style_property(id, "grid-area", "1 / 2 / span -3 / 5");
    assert_eq!(doc.get_attribute(id, "style"), before, "invalid replacement is atomic");
    doc.set_style_property(id, "grid-area", "");
    for name in GRID_PLACEMENT_LONGHANDS { assert!(doc.get_style_property(id, name).is_none_or(|value| value.is_empty())); }
    doc.set_attribute(id, "style", "grid-column:2 / -2!important; grid-row:heading 2");
    assert_eq!(doc.get_style_property(id, "grid-column-start").as_deref(), Some("2"));
    assert_eq!(doc.get_style_property_priority(id, "grid-column-end").as_deref(), Some("important"));
    assert_eq!(doc.get_style_property(id, "grid-row-start").as_deref(), Some("2 heading"));
    assert_eq!(doc.get_style_property(id, "grid-row-end").as_deref(), Some("auto"));
}

#[test]
fn grid_line_grammar_shorthands_balance_math_slashes_and_copy_only_bare_names() {
    for (property, source, expected) in [
        ("grid-column", "calc(8 / 4) / calc(-8 / 4)", ["auto", "2", "auto", "-2"]),
        ("grid-row", "content", ["content", "auto", "content", "auto"]),
        ("grid-row", "calc(2) content", ["2 content", "auto", "auto", "auto"]),
        ("grid-area", "content", ["content", "content", "content", "content"]),
        ("grid-area", "calc(4 / 2) / content", ["2", "content", "auto", "content"]),
        ("grid-area", "1 / 2 / span calc(6 / 2)", ["1", "2", "span 3", "auto"]),
    ] {
        assert!(crate::css::parser::supports_declaration_matches(property, source));
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, property, source);
        let actual = (0..4).map(|index| computed_grid_line(&style, index).css()).collect::<Vec<_>>();
        assert_eq!(actual, expected, "{property}: {source}");
    }
}

#[test]
fn grid_line_grammar_large_negative_lines_never_alias_spans_or_overflow() {
    for source in ["-10000", "-2147483648", "calc(-10000 * 2)", "2147483647", "span 2147483647"] {
        let parsed = parse_grid_line_checked(source).unwrap();
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "grid-column-end", source);
        assert_eq!(computed_grid_line(&style, 3).css(), parsed.css(), "{source}");
        assert_eq!(style.layout.grid_column_end <= -GRID_SPAN_ENCODING_OFFSET, parsed.span, "legacy projection: {source}");
        let mut copied = ComputedStyle::default();
        (crate::css::property_defs::get(PropertyId::GridColumnEnd).copy)(&mut copied, &style);
        assert_eq!(computed_grid_line(&copied, 3).css(), parsed.css(), "copy: {source}");
        crate::css::apply_property(&mut copied, "grid-column-end", "initial");
        assert_eq!(computed_grid_line(&copied, 3).css(), "auto");
        assert!(copied.rare().grid_placement.is_none(), "reset releases exceptional metadata");
    }
}

#[test]
fn grid_line_grammar_shared_and_exceptional_payload_memory_is_counted_once() {
    let value = crate::css::pre_parse_value(PropertyId::GridColumnEnd, "-10000");
    let one = prepared_grid_template_heap_bytes([&value]);
    assert!(one >= std::mem::size_of::<PreparedGridPlacement>() + std::mem::size_of::<ParsedGridLine>());
    assert_eq!(prepared_grid_template_heap_bytes([&value, &value]), one);
    let mut style = ComputedStyle::default();
    crate::css::apply_css_value(&mut style, PropertyId::GridColumnEnd, &value);
    let mut seen = HashSet::new();
    let retained = retained_grid_placement_heap_bytes(&style, &mut seen);
    assert!(retained >= std::mem::size_of::<ParsedGridLine>());
    let cloned = style.clone();
    assert_eq!(retained_grid_placement_heap_bytes(&cloned, &mut seen),
        std::mem::size_of::<[Option<std::sync::Arc<ParsedGridLine>>; 4]>());
}

#[test]
fn grid_line_grammar_viewport_number_calculations_finalize_and_refresh_on_resize() {
    let mut doc = crate::parse_html("<!doctype html><style>#target{grid-column-end:calc(100vw / 100px)}</style><div id=target>Text</div>");
    let id = doc.get_element_by_id("target").unwrap();
    let mut engine = crate::layout::LayoutEngine::new();
    for (width, expected) in [(600.0, "6"), (300.0, "3"), (600.0, "6")] {
        engine.layout(&mut doc, width);
        assert_eq!(doc.computed_style_property_current(id, "grid-column-end"), expected, "width={width}");
    }
}

#[test]
fn grid_line_grammar_stylesheet_cssom_vars_and_numeric_end_geometry_match_literal_reference() {
    let html = "<!doctype html><style>body{margin:0;background:white;font:20px 'Rune Cache Fixture'}\
        #grid{display:grid;width:960px;grid-template-columns:repeat(12,1fr)}\
        #target{grid-column:2 / calc(2 * -1);height:60px;background:#c44262}\
        #target{grid-column-end:calc(2 +)}</style><div id=grid><div id=target>Heading</div></div>";
    for dpr in [1.0, 2.0] {
        let mut renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        let mut doc = renderer.load_html_vp(html, 1000.0, 160.0);
        let id = doc.get_element_by_id("target").unwrap();
        let node = doc.get_node(id).unwrap();
        assert_eq!((node.style.layout.grid_column_start, node.style.layout.grid_column_end), (2, -2));
        assert!((node.layout.border_rect.x - 80.0).abs() < 0.01);
        assert!((node.layout.border_rect.w - 800.0).abs() < 0.01);
        assert_eq!(doc.computed_style_property_current(id, "grid-column-end"), "-2");
        let mut actual = tiny_skia::Pixmap::new((1000.0 * dpr) as u32, (160.0 * dpr) as u32).unwrap();
        renderer.render(&mut doc, &mut actual, dpr);
        let mut fresh = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
        let mut reference = fresh.load_html_vp(&html.replace("calc(2 * -1)", "-2"), 1000.0, 160.0);
        let mut expected = tiny_skia::Pixmap::new(actual.width(), actual.height()).unwrap();
        fresh.render(&mut reference, &mut expected, dpr);
        assert!(actual.data() == expected.data(), "numeric math/literal pixels DPR={dpr}, first differing byte={:?}",
            actual.data().iter().zip(expected.data()).position(|(a,b)| a != b));
        doc.set_style_property(id, "grid-column-end", "calc(-6 / 3)");
        let before = doc.get_style_property(id, "grid-column-end");
        doc.set_style_property(id, "grid-column-end", "calc(2px)");
        assert_eq!(doc.get_style_property(id, "grid-column-end"), before);
        doc.set_style_property(id, "--end", "calc(2 * -1)");
        doc.set_style_property(id, "grid-column", "2 / var(--end)");
        renderer.layout_engine().layout(&mut doc, 1000.0);
        assert_eq!(doc.computed_style_property_current(id, "grid-column-end"), "-2");
        doc.set_style_property(id, "--end", "span span 2");
        renderer.layout_engine().layout(&mut doc, 1000.0);
        assert_eq!(doc.computed_style_property_current(id, "grid-column-start"), "auto");
        assert_eq!(doc.computed_style_property_current(id, "grid-column-end"), "auto");
    }
}
