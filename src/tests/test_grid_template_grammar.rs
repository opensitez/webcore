use super::*;
use crate::css::{apply_css_value, apply_property, properties::PropertyId};

fn grid_shorthand_seed() -> ComputedStyle {
    let mut style = ComputedStyle::default();
    for (property, value) in [
        ("grid-template", "[old] 31px / [old] repeat(auto-fit,22px)"),
        ("grid-template-areas", "\"old\""),
        ("grid-auto-rows", "11px 12px"),
        ("grid-auto-columns", "13px 14px"),
        ("grid-auto-flow", "column dense"),
        ("gap", "7px 9px"),
        ("grid-area", "2 / 3 / 4 / 5"),
    ] { apply_property(&mut style, property, value); }
    style
}

#[test]
fn grid_shorthand_grammar_expands_both_flow_axes_and_resets_six_longhands() {
    assert_ne!(crate::css::properties::resolve("grid"), PropertyId::GridTemplate);
    assert_eq!(crate::css::property_defs::get(PropertyId::Grid).longhands.len(), 6);
    for (source, declarations) in [
        ("auto-flow dense 20px 40px / [left] repeat(2,1fr)", vec![
            ("grid-template-columns", "[left] repeat(2,1fr)"),
            ("grid-auto-rows", "20px 40px"), ("grid-auto-flow", "row dense")]),
        ("dense auto-flow 20px 40px / [left] repeat(2,1fr)", vec![
            ("grid-template-columns", "[left] repeat(2,1fr)"),
            ("grid-auto-rows", "20px 40px"), ("grid-auto-flow", "row dense")]),
        ("[top] 40px 60px / dense auto-flow 80px 120px", vec![
            ("grid-template-rows", "[top] 40px 60px"),
            ("grid-auto-columns", "80px 120px"), ("grid-auto-flow", "column dense")]),
        ("[top] 40px 60px / auto-flow dense 80px 120px", vec![
            ("grid-template-rows", "[top] 40px 60px"),
            ("grid-auto-columns", "80px 120px"), ("grid-auto-flow", "column dense")]),
        ("auto-flow / none", vec![]),
        ("none / auto-flow", vec![("grid-auto-flow", "column")]),
        ("none", vec![]),
        ("\"a a\" 30px / 1fr 2fr", vec![
            ("grid-template", "\"a a\" 30px / 1fr 2fr")]),
    ] {
        let mut expected = ComputedStyle::default();
        // Resetting previously populated rare fields retains their allocation.
        // Compare every value without requiring optional storage to be compacted.
        expected.rare_mut();
        apply_property(&mut expected, "gap", "7px 9px");
        apply_property(&mut expected, "grid-area", "2 / 3 / 4 / 5");
        for (property, value) in declarations { apply_property(&mut expected, property, value); }
        let mut serial = grid_shorthand_seed();
        apply_property(&mut serial, "grid", source);
        assert_eq!(serial, expected, "serial: {source}");
        let mut prepared = grid_shorthand_seed();
        apply_css_value(&mut prepared, PropertyId::Grid,
            &crate::css::rule::pre_parse_value(PropertyId::Grid, source));
        assert_eq!(prepared, expected, "prepared: {source}");
    }
}

#[test]
fn grid_shorthand_grammar_valid_forms_share_supports_and_cssom() {
    assert!(validate_grid("auto-flow / repeat(1000000000,1px)"));
    for source in ["auto-flow minmax(0,1fr) fit-content(30%) / 1fr",
        "1fr / auto-flow calc(10px + 2%) 0", "auto-flow / subgrid [a] [b]",
        "subgrid [a] / auto-flow", "[auto-flow] 30px / 1fr", "\"auto-flow\" / 1fr",
        "AUTO-FLOW/**/DENSE 0 / 1fr", r"auto\2d flow d\65 nse 20px / 1fr"] {
        assert!(validate_grid(source), "{source}");
        assert!(crate::css::supports_condition_matches(&format!("(grid:{source})")), "{source}");
        let mut doc = crate::parse_html("<div id=grid></div>");
        let id = doc.get_element_by_id("grid").unwrap();
        doc.set_style_property(id, "grid", source);
        assert!(doc.get_style_property(id, "grid").is_some(), "{source}");
        let mut serial = ComputedStyle::default();
        apply_property(&mut serial, "grid", source);
        let mut prepared = ComputedStyle::default();
        apply_css_value(&mut prepared, PropertyId::Grid,
            &crate::css::rule::pre_parse_value(PropertyId::Grid, source));
        assert_eq!(serial, prepared, "{source}");
    }
}

#[test]
fn grid_shorthand_grammar_invalid_forms_preserve_all_style_and_cssom() {
    let baseline = grid_shorthand_seed();
    let mut doc = crate::parse_html("<div id=grid style='grid:auto-flow 20px / 1fr'></div>");
    let id = doc.get_element_by_id("grid").unwrap();
    let before = doc.get_attribute(id, "style").unwrap().to_owned();
    for source in ["", "auto-flow", "auto-flow /", "/ auto-flow", "auto-flow / auto-flow",
        "auto-flow dense dense / 1fr", "auto-flow auto-flow / 1fr", "dense / 1fr",
        "auto-flow 10px dense / 1fr", "10px auto-flow / 1fr",
        "auto-flow [a] 20px / 1fr", "auto-flow repeat(2,20px) / 1fr",
        "auto-flow none / 1fr", "auto-flow 1.px / 1fr", "1fr / auto-flow 1.fr",
        "auto-flow 12 / 1fr", "auto-flow / 1fr / 1fr", "\"a\" / auto-flow",
        "\"a a\" \"a b\" / 1fr 1fr"] {
        assert!(!validate_grid(source), "{source}");
        assert!(!crate::css::supports_condition_matches(&format!("(grid:{source})")), "{source}");
        let mut serial = baseline.clone();
        apply_property(&mut serial, "grid", source);
        assert_eq!(serial, baseline, "serial: {source}");
        let mut prepared = baseline.clone();
        apply_css_value(&mut prepared, PropertyId::Grid,
            &crate::css::rule::pre_parse_value(PropertyId::Grid, source));
        assert_eq!(prepared, baseline, "prepared: {source}");
        // The CSSOM empty string removes a declaration rather than parsing it.
        if !source.is_empty() {
            doc.set_style_property(id, "grid", source);
            assert_eq!(doc.get_attribute(id, "style").unwrap(), before, "{source}");
        }
    }
}

#[test]
fn grid_shorthand_grammar_css_wide_resets_and_inherits_every_longhand() {
    for keyword in ["initial", "unset", "revert", "revert-layer"] {
        let mut style = grid_shorthand_seed();
        apply_property(&mut style, "grid", keyword);
        let mut expected = ComputedStyle::default();
        expected.rare_mut();
        apply_property(&mut expected, "gap", "7px 9px");
        apply_property(&mut expected, "grid-area", "2 / 3 / 4 / 5");
        assert_eq!(style, expected, "{keyword}");
        let mut compiled = grid_shorthand_seed();
        apply_css_value(&mut compiled, PropertyId::Grid,
            &crate::css::rule::pre_parse_value(PropertyId::Grid, keyword));
        assert_eq!(compiled, expected, "compiled: {keyword}");
        assert!(crate::css::supports_condition_matches(&format!("(grid:{keyword})")));
    }
    let mut doc = crate::parse_html(r#"<style>
        #parent {grid:40px / dense auto-flow 20px 30px}
        #inherited {grid:inherit}
        @layer base {#rollback {grid:auto-flow 10px 15px / 60px}}
        @layer top {#rollback {grid:none;grid:revert-layer}}
        </style><div id=parent><div id=inherited></div></div><div id=rollback></div>"#);
    crate::layout::LayoutEngine::new().layout(&mut doc, 500.0);
    let inherited = &crate::dom::query_selector(&doc.root, "#inherited").unwrap().style;
    let parent = &crate::dom::query_selector(&doc.root, "#parent").unwrap().style;
    for id in crate::css::property_defs::get(PropertyId::Grid).longhands {
        let mut copied = ComputedStyle::default();
        let name = crate::css::property_defs::get(*id).name;
        crate::css::inherit::copy_property_from_style(&mut copied, parent, name);
        let mut actual = ComputedStyle::default();
        crate::css::inherit::copy_property_from_style(&mut actual, inherited, name);
        assert_eq!(actual, copied, "{id:?}");
    }
    let rollback = &crate::dom::query_selector(&doc.root, "#rollback").unwrap().style;
    assert_eq!(rollback.layout.grid_auto_flow, GridAutoFlow::Row);
    assert_eq!(rollback.layout.grid_auto_rows, GridTrackSize::fixed(10.0));
    assert_eq!(rollback.rare().grid_auto_rows_tail, vec![GridTrackSize::fixed(15.0)]);
    assert_eq!(rollback.rare().grid_template_columns, vec![GridTrackSize::fixed(60.0)]);
}

#[test]
fn grid_shorthand_grammar_prepared_and_substituted_payloads_keep_their_contracts() {
    let compiled = crate::css::rule::pre_parse_value(PropertyId::Grid,
        "auto-flow minmax(calc(10px + 2%),max(20px,3em)) / repeat(2048,1px)");
    let CssValue::PreparedGridTemplate(payload) = &compiled else { panic!("expected prepared grid") };
    let cloned = compiled.clone();
    let CssValue::PreparedGridTemplate(shared) = &cloned else { unreachable!() };
    assert!(std::sync::Arc::ptr_eq(payload, shared));
    let PreparedGridTemplateValue::Grid(grid) = &payload.value else { panic!("expected grid payload") };
    assert!(payload.heap_bytes() > grid.template.columns.tracks.capacity() * std::mem::size_of::<GridTrackSize>()
        + grid.auto_rows.capacity() * std::mem::size_of::<GridTrackSize>());
    assert_eq!(prepared_grid_template_heap_bytes([&compiled, &cloned]), payload.heap_bytes());
    let mut detached = payload.as_ref().clone();
    detached.source = "not reparsable".into();
    let mut expected = ComputedStyle::default();
    apply_css_value(&mut expected, PropertyId::Grid, &compiled);
    let mut actual = ComputedStyle::default();
    crate::css::property_defs::apply_prepared_grid_template(&mut actual, &detached);
    assert_eq!(actual, expected);
    assert!(matches!(crate::css::rule::pre_parse_value(PropertyId::Grid, "var(--grid)"), CssValue::Raw(_)));
    let mut doc = crate::parse_html(r#"<style>#grid{--grid:auto-flow 20px 30px / 1fr;grid:var(--grid)}</style><div id=grid></div>"#);
    crate::layout::LayoutEngine::new().layout(&mut doc, 500.0);
    let style = &crate::dom::query_selector(&doc.root, "#grid").unwrap().style;
    assert_eq!(style.layout.grid_auto_rows, GridTrackSize::fixed(20.0));
    assert_eq!(style.rare().grid_auto_rows_tail, vec![GridTrackSize::fixed(30.0)]);
}

#[test]
fn grid_shorthand_grammar_streamed_append_reuses_payload_and_matches_cold_layout() {
    let base = "body{margin:0}#grid{display:grid;width:300px;grid:auto-flow 10px / 1fr}";
    let update = "#grid{grid:dense auto-flow 30px 40px / 80px 1fr}";
    let html = "<div id=grid><div id=a></div><div id=b></div><div id=c></div></div>";
    let mut warm = crate::parse_html(&format!("<style>{base}</style>{html}"));
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut warm, 500.0);
    let old = template_payload(warm.stylesheet.rules.iter().find(|rule|
        rule.compiled_decls.iter().any(|(id, _)| *id == PropertyId::Grid)).unwrap());
    let mut fragment = crate::css::Stylesheet::default();
    fragment.parse_and_add_author(update);
    fragment.rebuild_index();
    let incoming = template_payload(&fragment.rules[0]);
    warm.stylesheet.append_fragment(fragment);
    warm.stylesheet.rebuild_index();
    warm.style_dirty = true;
    crate::dom::mark_layout_dirty(&mut warm.root);
    engine.layout(&mut warm, 500.0);
    for payload in [&old, &incoming] {
        assert!(warm.stylesheet.rules.iter().flat_map(|rule| &rule.compiled_decls).any(|(_, value)|
            matches!(value, CssValue::PreparedGridTemplate(value) if std::sync::Arc::ptr_eq(value, payload))));
    }
    let mut cold = crate::parse_html(&format!("<style>{base}{update}</style>{html}"));
    crate::layout::LayoutEngine::new().layout(&mut cold, 500.0);
    for (selector, width, height) in [("#grid", 300.0, 70.0), ("#a", 80.0, 30.0),
        ("#b", 220.0, 30.0), ("#c", 80.0, 40.0)] {
        let actual = crate::dom::query_selector(&warm.root, selector).unwrap();
        let expected = crate::dom::query_selector(&cold.root, selector).unwrap();
        assert_eq!(actual.style, expected.style, "{selector}");
        assert_eq!(actual.layout.border_rect, expected.layout.border_rect, "{selector}");
        assert_eq!((actual.layout.border_rect.w, actual.layout.border_rect.h), (width, height), "{selector}");
    }
}

#[test]
fn grid_template_grammar_area_tokens_decode_strings_and_normalize_null_cells() {
    let rows = parse_grid_template_areas_checked(r#""a...b" "c.d""#).unwrap();
    assert_eq!(rows, vec![vec!["a", ".", "b"], vec!["c", ".", "d"]]);
    let rows = parse_grid_template_areas_checked(r#""\31 st \31 st" 'other other'"#).unwrap();
    assert_eq!(rows, vec![vec!["1st", "1st"], vec!["other", "other"]]);
    assert_eq!(parse_grid_template_areas_checked("\"a"), Some(vec![vec!["a".into()]]),
        "CSS string tokens recover at EOF");
    assert!(parse_grid_template_areas_checked("\"a\nb\"").is_none());
    assert_eq!(parse_grid_template_areas_checked("NONE"), Some(Vec::new()));
}

#[test]
fn grid_template_grammar_unicode_area_boundaries_accept_literal_and_decoded_names() {
    for point in [0xB7, 0xC0, 0xD6, 0xD8, 0xF6, 0xF8, 0x37D, 0x37F, 0x1FFF,
        0x200C, 0x200D, 0x203F, 0x2040, 0x2070, 0x218F, 0x2C00, 0x2FEF,
        0x3001, 0xD7FF, 0xF900, 0xFDCF, 0xFDF0, 0xFFFD, 0x10000, 0x10FFFF] {
        let ch = char::from_u32(point).unwrap();
        for source in [format!("\"{ch}\""), format!("\"\\{point:x} \"")] {
            let rows = parse_grid_template_areas_checked(&source).unwrap();
            assert_eq!(rows, vec![vec![ch.to_string()]], "U+{point:04X}: {source:?}");
            for (property, value) in [("grid-template-areas", source.clone()),
                ("grid-template", format!("{source} / 1fr"))] {
                assert!(crate::css::supports_condition_matches(&format!("({property}:{value})")),
                    "U+{point:04X}: {property}");
                let mut serial = ComputedStyle::default();
                apply_property(&mut serial, property, &value);
                assert_eq!(serial.rare().grid_template_areas, rows);
                let id = crate::css::properties::resolve(property);
                let mut compiled = ComputedStyle::default();
                apply_css_value(&mut compiled, id, &crate::css::rule::pre_parse_value(id, &value));
                assert_eq!(serial, compiled);
            }
        }
    }
}

#[test]
fn grid_template_grammar_unicode_trash_is_not_a_string_syntax_error_and_preserves_style() {
    let mut baseline = ComputedStyle::default();
    apply_property(&mut baseline, "grid-template", r#"[top] "old" 30px / [left] 1fr"#);
    for point in [0x80, 0x9F, 0xA0, 0xB6, 0xB8, 0xBF, 0xD7, 0xF7, 0x37E,
        0x2000, 0x200B, 0x200E, 0x203E, 0x2041, 0x206F, 0x2190, 0x2BFF,
        0x2FF0, 0x3000, 0xE000, 0xF8FF, 0xFDD0, 0xFDEF, 0xFFFE, 0xFFFF] {
        let ch = char::from_u32(point).unwrap();
        for source in [format!("\"a{ch}b\""), format!("\"a\\{point:x} b\"")] {
            let (decoded, end) = crate::css::syntax::string_token(&source).unwrap();
            assert_eq!(end, source.len());
            assert_eq!(decoded, format!("a{ch}b"), "string decoding must precede cell classification");
            assert!(parse_grid_template_areas_checked(&source).is_none(), "U+{point:04X}");
            for (property, value) in [("grid-template-areas", source.clone()),
                ("grid-template", format!("{source} / 1fr"))] {
                assert!(!crate::css::supports_condition_matches(&format!("({property}:{value})")),
                    "U+{point:04X}: {property}");
                let mut serial = baseline.clone();
                apply_property(&mut serial, property, &value);
                assert_eq!(serial, baseline, "U+{point:04X}: serial {property}");
                let id = crate::css::properties::resolve(property);
                let mut compiled = baseline.clone();
                apply_css_value(&mut compiled, id, &crate::css::rule::pre_parse_value(id, &value));
                assert_eq!(compiled, baseline, "U+{point:04X}: compiled {property}");
            }
        }
    }
}

#[test]
fn grid_template_grammar_rejects_nonrectangular_ragged_and_trailing_area_input() {
    for source in [r#""a a" "a b""#, r#""a . a""#, r#""a b" "c""#,
        r#""""#, r#""  ""#, r#""a/b""#, r#""a,b""#, r#""a" garbage"#,
        "none \"a\"", "", "[]", r#""a\""#] {
        assert!(parse_grid_template_areas_checked(source).is_none(), "{source:?}");
    }
}

#[test]
fn grid_template_grammar_ascii_rows_sizes_and_boundary_line_names() {
    let source = r#"[top] "head head" 40px [header-end] [main-start] "nav main" minmax(0,1fr) [bottom] / [left] 120px [middle] 1fr [right]"#;
    let parsed = parse_grid_template_checked(source).unwrap();
    assert_eq!(parsed.rows.tracks.len(), 2);
    assert_eq!(parsed.rows.tracks[0], GridTrackSize::fixed(40.0));
    assert_eq!(parsed.rows.tracks[1].kind, GridTrackKind::MinMax);
    assert_eq!(parsed.rows.line_names["header-end"], [1]);
    assert_eq!(parsed.rows.line_names["main-start"], [1]);
    assert_eq!(parsed.rows.line_names["bottom"], [2]);
    assert_eq!(parsed.columns.line_names["middle"], [1]);
    assert_eq!(parsed.areas, vec![vec!["head", "head"], vec!["nav", "main"]]);
    let parsed = parse_grid_template_checked(r#""a""b" calc(60px / 2)"#).unwrap();
    assert_eq!(parsed.rows.tracks[0].kind, GridTrackKind::Auto);
    assert_eq!(parsed.rows.tracks[1].calc_length.as_ref().unwrap().resolve(16.0, 100.0, 16.0), 30.0);
    assert!(parsed.columns.tracks.is_empty());
}

#[test]
fn grid_template_grammar_checked_forms_and_atomic_publication_agree_with_supports() {
    assert!(validate_grid_template("repeat(1000000000, 1px) / 1fr"),
        "feature queries must not expand numeric repeats");
    let mut baseline = ComputedStyle::default();
    apply_property(&mut baseline, "grid-template", "[top] 10px / [left] repeat(2,20px)");
    apply_property(&mut baseline, "grid-template-areas", r#""old old""#);
    for source in [r#""a a" "a b" / 1fr 1fr"#, r#""a" repeat(2,10px)"#,
        r#""a" / repeat(2,10px)"#, r#""a" / subgrid"#, r#""a" / none"#,
        r#""a" / 1.px"#, r#"[a] [b] [c] "x""#, r#""a" 10px 20px"#,
        r#""a" / 10px / 20px"#, r#""a" trailing"#] {
        assert!(!crate::css::supports_condition_matches(&format!("(grid-template:{source})")), "{source}");
        let mut serial = baseline.clone();
        apply_property(&mut serial, "grid-template", source);
        assert_eq!(serial, baseline, "serial: {source}");
        let compiled = crate::css::rule::pre_parse_value(PropertyId::GridTemplate, source);
        assert!(matches!(&compiled, CssValue::PreparedGridTemplate(_)));
        let mut prepared = baseline.clone();
        apply_css_value(&mut prepared, PropertyId::GridTemplate, &compiled);
        assert_eq!(prepared, baseline, "prepared: {source}");
    }
    for source in [r#""a a" 40px "b c" / 120px 1fr"#, r#""a""#,
        r#"[top] "a" calc(60px / 2) [bottom] / minmax(0,1fr)"#,
        "none", "calc(60px / 2) / 1fr"] {
        assert!(crate::css::supports_condition_matches(&format!("(grid-template:{source})")), "{source}");
        let mut serial = baseline.clone();
        apply_property(&mut serial, "grid-template", source);
        let mut prepared = baseline.clone();
        apply_css_value(&mut prepared, PropertyId::GridTemplate,
            &crate::css::rule::pre_parse_value(PropertyId::GridTemplate, source));
        assert_eq!(serial, prepared, "{source}");
    }
}

#[test]
fn grid_template_grammar_longhand_cssom_rejects_invalid_areas_without_mutation() {
    let mut document = crate::parse_html("<div id=grid></div>");
    let id = document.get_element_by_id("grid").unwrap();
    for property in ["grid-template-areas", "grid-template"] {
        let valid = if property == "grid-template" { r#""a a" 30px / 1fr 1fr"# }
            else { r#""a a""# };
        document.set_style_property(id, property, valid);
        let before = document.get_attribute(id, "style").unwrap().to_owned();
        for invalid in [r#""a a" "a b""#, r#""a" trash"#] {
            document.set_style_property(id, property, invalid);
            assert_eq!(document.get_attribute(id, "style").unwrap(), before, "{property}: {invalid}");
            assert!(!crate::css::supports_condition_matches(&format!("({property}:{invalid})")));
        }
    }
}

#[test]
fn grid_template_grammar_resets_only_explicit_grid_and_all_old_line_metadata() {
    let mut style = ComputedStyle::default();
    apply_property(&mut style, "grid-auto-columns", "17px 23px");
    apply_property(&mut style, "grid-auto-rows", "19px");
    apply_property(&mut style, "grid-auto-flow", "column dense");
    let implicit = style.clone();
    apply_property(&mut style, "grid-template-columns", "[old] repeat(auto-fit,20px)");
    apply_property(&mut style, "grid-template-rows", "subgrid [old]");
    apply_property(&mut style, "grid-template", r#"[top] "a" [bottom]"#);
    assert!(!style.layout.subgrid_rows && !style.layout.subgrid_columns);
    assert!(style.rare().auto_repeat_columns.is_empty());
    assert!(!style.rare().auto_fit_columns);
    assert!(style.layout.grid_col_line_names.is_empty());
    assert!(!style.layout.grid_row_line_names.contains_key("old"));
    assert_eq!(style.rare().grid_template_rows[0].kind, GridTrackKind::Auto);
    apply_property(&mut style, "grid-template", "none");
    assert_eq!(style, implicit);
}

#[test]
fn grid_template_grammar_prepared_values_share_payload_and_never_reparse_at_application() {
    let source = r#"[top] "a b" 30px / 20px 1fr"#;
    let compiled = crate::css::rule::pre_parse_value(PropertyId::GridTemplate, source);
    let cloned = compiled.clone();
    let (CssValue::PreparedGridTemplate(first), CssValue::PreparedGridTemplate(second)) = (&compiled, &cloned)
        else { panic!("expected prepared template") };
    assert!(std::sync::Arc::ptr_eq(first, second));
    let mut expected = ComputedStyle::default();
    apply_property(&mut expected, "grid-template", source);
    let mut detached = first.as_ref().clone();
    detached.source = "invalid source cannot be reparsed".into();
    let mut actual = ComputedStyle::default();
    crate::css::property_defs::apply_prepared_grid_template(&mut actual, &detached);
    assert_eq!(actual, expected);
    assert!(matches!(crate::css::rule::pre_parse_value(PropertyId::GridTemplate,
        r#""a" var(--row) / 1fr"#), CssValue::Raw(_)));
}

#[test]
fn grid_template_grammar_streamed_preparation_matches_cold_cascade_and_layout() {
    let base = "body{margin:0}.grid{display:grid;width:300px;grid-template:10px / 1fr}";
    let update = r#".grid{grid-template:[top] "a b" 30px [middle] "a c" 40px [bottom] / 80px 1fr}.a{grid-area:a}.b{grid-area:b}.c{grid-area:c}"#;
    let html = "<div id=grid class=grid><div id=a class=a></div><div id=b class=b></div><div id=c class=c></div></div>";
    let mut warm = crate::parse_html(html);
    warm.stylesheet.parse_and_add_author(base);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut warm, 500.0);
    let mut fragment = crate::css::Stylesheet::default();
    fragment.parse_and_add_author(update);
    fragment.rebuild_index();
    let payload = fragment.rules.iter().flat_map(|rule| rule.compiled_decls.iter())
        .find_map(|(_, value)| match value { CssValue::PreparedGridTemplate(value) => Some(value.clone()), _ => None })
        .unwrap();
    warm.stylesheet.append_fragment(fragment);
    warm.stylesheet.rebuild_index();
    // Direct sheet mutation must mirror Document's streamed-update contract:
    // layout dirtiness alone does not request a fresh cascade.
    warm.style_dirty = true;
    crate::dom::mark_layout_dirty(&mut warm.root);
    engine.layout(&mut warm, 500.0);
    let mut cold = crate::parse_html(&format!("<style>{base}{update}</style>{html}"));
    crate::layout::LayoutEngine::new().layout(&mut cold, 500.0);
    assert!(warm.stylesheet.rules.iter().flat_map(|rule| rule.compiled_decls.iter()).any(|(_, value)|
        matches!(value, CssValue::PreparedGridTemplate(value) if std::sync::Arc::ptr_eq(value, &payload))));
    for (selector, width, height) in [("#grid", 300.0, 70.0), ("#a", 80.0, 70.0),
        ("#b", 220.0, 30.0), ("#c", 220.0, 40.0)] {
        let actual = crate::dom::query_selector(&warm.root, selector).unwrap();
        let expected = crate::dom::query_selector(&cold.root, selector).unwrap();
        assert_eq!(actual.layout.border_rect, expected.layout.border_rect, "{selector}");
        assert_eq!(actual.style, expected.style, "{selector}");
        assert_eq!((actual.layout.border_rect.w, actual.layout.border_rect.h), (width, height), "{selector}");
    }
}

#[test]
fn grid_template_heap_large_repeat_and_nested_math_are_charged() {
    let prepared = prepare_grid_template(PropertyId::GridTemplate,
        "repeat(2048,minmax(calc(10px + 2%),max(20px,3em))) / 1fr");
    let PreparedGridTemplateValue::Template(template) = &prepared.value else { unreachable!() };
    let inline_tracks = template.rows.tracks.capacity() * std::mem::size_of::<GridTrackSize>();
    assert!(prepared.heap_bytes() > inline_tracks + 2048 * std::mem::size_of::<CalcNode>());
    let scalar = prepare_grid_template(PropertyId::GridTemplate, "1px / 1px");
    assert!(prepared.heap_bytes() > scalar.heap_bytes() + inline_tracks);
    let value = CssLength::CalcExpr(Box::new(CalcNode::Function(CssMathFunction::Min, vec![
        CalcNode::Value(CssLength::Calc(Box::new([0.0; 6]))),
        CalcNode::Mul(Box::new(CalcNode::Value(CssLength::Px(2.0))), 0.5),
    ])));
    let CssLength::CalcExpr(node) = &value else { unreachable!() };
    let CalcNode::Function(_, args) = node.as_ref() else { unreachable!() };
    let expected = std::mem::size_of::<CalcNode>()
        + args.capacity() * std::mem::size_of::<CalcNode>()
        + std::mem::size_of::<[f32; 6]>() + std::mem::size_of::<CalcNode>();
    assert_eq!(length_heap_bytes(&value), expected, "boxed nodes and inline function arguments count once");
}

#[test]
fn grid_template_heap_area_source_and_vector_capacities_count_once() {
    let prepared = prepare_grid_template(PropertyId::GridTemplateAreas, r#""longname longname" "other other""#);
    let PreparedGridTemplateValue::Areas(areas) = &prepared.value else { unreachable!() };
    let mut expected = std::mem::size_of::<PreparedGridTemplate>() + prepared.source.capacity()
        + areas.capacity() * std::mem::size_of::<Vec<String>>();
    for row in areas {
        expected += row.capacity() * std::mem::size_of::<String>();
        expected += row.iter().map(String::capacity).sum::<usize>();
    }
    assert_eq!(prepared.heap_bytes(), expected);
    let mut reserved = prepared.as_ref().clone();
    let before = reserved.heap_bytes();
    let old_capacity = reserved.source.capacity();
    reserved.source.reserve(100);
    assert_eq!(reserved.heap_bytes() - before, reserved.source.capacity() - old_capacity);
    let named = prepare_grid_template(PropertyId::GridTemplate, r#"[start] "a" 30px [end] / 1fr"#);
    let mut cleared = named.as_ref().clone();
    let before = cleared.heap_bytes();
    let PreparedGridTemplateValue::Template(template) = &mut cleared.value else { unreachable!() };
    let owned_names = template.rows.line_names.iter().map(|(name, positions)|
        name.capacity() + positions.capacity() * std::mem::size_of::<usize>()).sum::<usize>();
    template.rows.line_names.clear();
    assert_eq!(before - cleared.heap_bytes(), owned_names,
        "clearing names releases owned keys/positions, but retains hash table capacity");
}

#[test]
fn grid_template_heap_shared_payloads_deduplicate_across_rules_and_importance() {
    let prepared = prepare_grid_template(PropertyId::GridTemplate, r#"[start] "a b" 30px [end] / 20px 1fr"#);
    let value = CssValue::PreparedGridTemplate(prepared.clone());
    let mut sheet = crate::css::Stylesheet::default();
    for _ in 0..2 {
        let mut rule = crate::css::CssRule::default();
        rule.compiled_decls.push((PropertyId::GridTemplate, value.clone()));
        rule.compiled_important.push((PropertyId::GridTemplate, value.clone()));
        sheet.rules.push(rule);
    }
    let values = || sheet.rules.iter().flat_map(|rule|
        rule.compiled_decls.iter().chain(rule.compiled_important.iter())).map(|(_, value)| value);
    assert_eq!(prepared_grid_template_heap_bytes(values()), prepared.heap_bytes());
    let with_payload = crate::stylesheet_cache_bytes(&sheet);
    for rule in &mut sheet.rules {
        for (_, value) in rule.compiled_decls.iter_mut().chain(rule.compiled_important.iter_mut()) {
            *value = CssValue::Initial;
        }
    }
    assert_eq!(with_payload - crate::stylesheet_cache_bytes(&sheet), prepared.heap_bytes());
    assert_eq!(prepared_grid_template_heap_bytes([&CssValue::Initial]), 0);
}

fn template_payload(rule: &crate::css::CssRule) -> std::sync::Arc<PreparedGridTemplate> {
    rule.compiled_decls.iter().find_map(|(_, value)| match value {
        CssValue::PreparedGridTemplate(value) => Some(value.clone()), _ => None,
    }).unwrap()
}

#[test]
fn grid_template_grammar_streamed_authentication_preserves_old_and_incoming_preparation() {
    for prepared_destination in [false, true] {
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author(r#".old{grid-template:"old" / 1fr}"#);
        let old = if prepared_destination {
            sheet.rebuild_index(); Some(template_payload(&sheet.rules[0]))
        } else { None };
        let mut fragment = crate::css::Stylesheet::default();
        fragment.parse_and_add_author(r#".new{grid-template:"new" / 1fr}"#);
        fragment.rebuild_index();
        let incoming = template_payload(&fragment.rules[0]);
        let before = crate::css::rule::DECLARATION_COMPILATIONS.with(|count| count.get());
        sheet.append_fragment(fragment);
        sheet.rebuild_index();
        assert_eq!(crate::css::rule::DECLARATION_COMPILATIONS.with(|count| count.get()) - before,
            usize::from(!prepared_destination));
        assert!(std::sync::Arc::ptr_eq(&incoming, &template_payload(&sheet.rules[1])));
        if let Some(old) = old {
            assert!(std::sync::Arc::ptr_eq(&old, &template_payload(&sheet.rules[0])));
        }
        assert!(sheet.cascade_preparation_is_current());
    }
}

#[test]
fn grid_template_grammar_streamed_authentication_rejects_same_count_mutations_and_compiles_raw_rules() {
    for mutation in 0..3 {
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_author(r#".old{grid-template:"old" / 1fr}"#);
        sheet.rebuild_index();
        let old = template_payload(&sheet.rules[0]);
        let mut fragment = crate::css::Stylesheet::default();
        fragment.parse_and_add_author(r#".new{grid-template:"new" / 1fr}"#);
        if mutation != 0 { fragment.rebuild_index(); }
        if mutation == 1 {
            fragment.rules[0].declarations.insert("grid-template".into(), r#""changed" / 1fr"#.into());
        } else if mutation == 2 {
            fragment.rules[0].compiled_decls[0].1 = CssValue::Initial;
        }
        let before = crate::css::rule::DECLARATION_COMPILATIONS.with(|count| count.get());
        sheet.append_fragment(fragment);
        sheet.rebuild_index();
        assert_eq!(crate::css::rule::DECLARATION_COMPILATIONS.with(|count| count.get()) - before, 1);
        assert!(std::sync::Arc::ptr_eq(&old, &template_payload(&sheet.rules[0])));
        let actual = template_payload(&sheet.rules[1]);
        let PreparedGridTemplateValue::Template(template) = &actual.value else { unreachable!() };
        assert_eq!(template.areas[0][0], if mutation == 1 { "changed" } else { "new" });
    }
}
