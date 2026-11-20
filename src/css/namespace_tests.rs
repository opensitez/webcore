use super::*;

const SVG: &str = "http://www.w3.org/2000/svg";
const XML: &str = "http://www.w3.org/XML/1998/namespace";

fn bindings(source: &str) -> NamespaceBindings {
    let mut state = NamespaceState::default();
    parse_stylesheet_definitions_with_namespaces_cleaned(
        &strip_css_comments(source), &[], &mut state);
    state.bindings
}

fn namespace(selector: &CssSelector) -> Option<&NamespaceConstraint> {
    selector.parts.iter().find_map(|part| {
        if let SelectorPart::Namespace(namespace) = part { Some(namespace) } else { None }
    })
}

#[test]
fn css_namespace_expanded_types_and_attributes_preserve_case() {
    let context = bindings(&format!("@namespace S '{SVG}'; @namespace xml url('{XML}');"));
    for (source, expected) in [("S|textPath", NamespaceConstraint::Uri(SVG.into())),
        ("*|textPath", NamespaceConstraint::Any), ("|textPath", NamespaceConstraint::None)] {
        let parsed = parse_selector_with_namespaces(source, &context);
        assert!(parsed.valid, "{source}");
        assert_eq!(namespace(&parsed), Some(&expected));
        assert!(parsed.parts.iter().any(|part| matches!(part, SelectorPart::Tag(name) if name == "textPath")));
        assert_eq!(parsed.specificity(), 1);
    }
    for (source, expected) in [("[xml|space='preserve']", NamespaceConstraint::Uri(XML.into())),
        ("[*|space]", NamespaceConstraint::Any), ("[|space]", NamespaceConstraint::None),
        ("[space]", NamespaceConstraint::None)] {
        let parsed = parse_selector_with_namespaces(source, &context);
        assert!(parsed.valid, "{source}");
        assert!(matches!(&parsed.parts[0], SelectorPart::Attribute { namespace, name, .. }
            if namespace == &expected && name == "space"));
        assert_eq!(parsed.specificity(), 10);
    }
    assert!(!parse_selector_with_namespaces("s|textPath", &context).valid);
    assert!(parse_selector_with_namespaces(r"\53|textPath", &context).valid);
}

#[test]
fn css_namespace_default_applies_to_types_and_implicit_universals_not_attributes() {
    let context = bindings(&format!("@namespace '{SVG}';"));
    for source in ["rect", "*", ".selected", "[space]", ":hover", "#chosen"] {
        let parsed = parse_selector_with_namespaces(source, &context);
        assert!(parsed.valid, "{source}");
        assert_eq!(namespace(&parsed), Some(&NamespaceConstraint::Uri(SVG.into())));
        for part in &parsed.parts {
            if let SelectorPart::Attribute { namespace, .. } = part {
                assert_eq!(namespace, &NamespaceConstraint::None);
            }
        }
    }
    let context = bindings("@namespace ''; @namespace empty ''; ");
    for source in ["rect", "empty|rect"] {
        assert_eq!(namespace(&parse_selector_with_namespaces(source, &context)), Some(&NamespaceConstraint::None));
    }
}

#[test]
fn css_namespace_logical_subject_defaults_and_forgiving_resolution() {
    let context = bindings("@namespace 'urn:default'; @namespace x 'urn:x';");
    for function in ["is", "where", "not"] {
        let parsed = parse_selector_with_namespaces(&format!("*|*:{function}(.a > .b, *)"), &context);
        assert!(parsed.valid);
        let list = parsed.parts.iter().find_map(|part| match part {
            SelectorPart::Is(list) | SelectorPart::Where(list) => Some(list.as_slice()),
            SelectorPart::Not(inner) => {
                if let SelectorPart::Is(list) = &inner.parts[0] { Some(list.as_slice()) } else { None }
            }
            _ => None,
        }).unwrap();
        assert!(matches!(&list[0].parts[0], SelectorPart::Namespace(_)), "ancestor retains default");
        let last = list[0].parts.iter().rposition(|part| matches!(part, SelectorPart::Combinator(_))).unwrap();
        assert!(!list[0].parts[last + 1..].iter().any(|part| matches!(part, SelectorPart::Namespace(_))));
        assert!(namespace(&list[1]).is_some(), "explicit universal retains default");
    }
    for function in ["is", "where"] {
        let parsed = parse_selector_with_namespaces(&format!("*|*:{function}(x|rect, missing|rect)"), &context);
        assert!(parsed.valid);
        assert!(parsed.parts.iter().any(|part| match part {
            SelectorPart::Is(list) | SelectorPart::Where(list) => list.len() == 1,
            _ => false,
        }));
    }
    for function in ["not", "has"] {
        assert!(!parse_selector_with_namespaces(&format!(":{function}(x|rect, missing|rect)"), &context).valid);
    }
}

#[test]
fn css_namespace_order_duplicates_nested_rules_and_separate_sources() {
    let mut state = NamespaceState::default();
    let source = "@import 'other.css'; @namespace x 'urn:first'; @namespace x 'urn:last';
        @media all { x|rect {color:red} @namespace x 'urn:nested'; x|path {color:blue} }
        @namespace x 'urn:late'; x|text {color:green}";
    let rules = parse_stylesheet_definitions_with_namespaces_cleaned(source, &[], &mut state).0.unwrap();
    assert_eq!(rules.len(), 3);
    assert!(rules.iter().all(|rule| namespace(&rule.selectors[0]) == Some(&NamespaceConstraint::Uri("urn:last".into()))));
    assert_eq!(state.declarations.len(), 2);
    assert!(parse_stylesheet("x|rect{color:red}").unwrap().is_empty());
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add(source);
    let count = sheet.rules.len();
    sheet.parse_and_add("x|rect{color:orange}");
    assert_eq!(sheet.rules.len(), count, "aggregate sheet additions do not share bindings");
}

#[test]
fn css_namespace_supports_scope_and_global_definitions_use_sheet_bindings() {
    let css = "@namespace x 'urn:x';
        @supports selector(x|rect) { x|rect{color:red} @font-face{font-family:X;src:url(x.woff)} @page{margin:1px} }
        @supports selector(missing|rect) { .bad{color:red} }
        @scope (missing|rect) { .bad{color:red} }
        @scope (x|rect) { .good{color:green} }";
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add(css);
    assert_eq!(sheet.rules.len(), 2);
    assert_eq!(sheet.font_faces.len(), 1);
    assert_eq!(sheet.page_rules.len(), 1);
    let context = bindings("@namespace x 'urn:x';");
    assert!(supports_condition_matches_with_namespaces("selector(x|rect)", &context));
    assert!(!supports_condition_matches("selector(x|rect)"));
    assert!(!supports_condition_matches_with_namespaces("selector(:is(x|rect,missing|rect))", &context));
}

#[test]
fn css_namespace_streamed_fragments_share_only_explicit_source_state() {
    let mut state = NamespaceState::default();
    let mut sheet = Stylesheet::default();
    let media = MediaConditions::default();
    sheet.parse_and_add_streamed_group_with_namespaces("@namespace x url('urn:relative');",
        "https://example.test/css/a.css", &media, &[], &mut state);
    let group = GroupRule::parse_with_namespaces("@supports selector(x|rect)", "", &state.bindings).unwrap();
    state.close();
    sheet.parse_and_add_streamed_group_with_namespaces("x|rect{color:red}", "https://example.test/css/a.css",
        &media, &[group], &mut state);
    sheet.parse_and_add_streamed_group_with_namespaces("@namespace x 'urn:late'; x|path{color:red}",
        "https://example.test/css/a.css", &media, &[], &mut state);
    assert_eq!(sheet.rules.len(), 2);
    assert!(sheet.rules.iter().all(|rule| namespace(&rule.selectors[0]) == Some(&NamespaceConstraint::Uri("urn:relative".into()))));
    let mut imported = Stylesheet::default();
    imported.parse_and_add_streamed_group_with_namespaces("x|rect{color:red}", "https://example.test/import.css",
        &media, &[], &mut NamespaceState::default());
    assert!(imported.rules.is_empty());
}

#[test]
fn css_namespace_uri_identifiers_and_declaration_spelling_survive_base_resolution() {
    let css = "@namespace X url('relative/path'); @namespace 'default-name'; X|rect{background:url(image.png)}";
    let resolved = super::super::selector::namespace::resolve_urls(css, "https://example.test/css/main.css");
    assert!(resolved.starts_with("@namespace X url('relative/path'); @namespace 'default-name';"));
    assert!(resolved.contains("https://example.test/css/image.png"));
    let mut state = NamespaceState::default();
    let rules = parse_stylesheet_definitions_with_namespaces_cleaned(&resolved, &[], &mut state).0.unwrap();
    assert_eq!(namespace(&rules[0].selectors[0]), Some(&NamespaceConstraint::Uri("relative/path".into())));
    assert_eq!(state.declarations[0], "@namespace X url('relative/path');");
    for source in ["@namespace x url(urn:x);", "@namespace x u\\72l('urn:x');", "@namespace \\78 'urn:x';"] {
        assert_eq!(bindings(source).resolve("x"), Some(NamespaceConstraint::Uri("urn:x".into())));
    }
    assert_eq!(bindings(r"@namespace x url(a\ );").resolve("x"), Some(NamespaceConstraint::Uri("a ".into())));
}

#[test]
fn css_namespace_expanded_name_constraints_match_without_prefix_assumptions() {
    let context = bindings(&format!("@namespace svg '{SVG}'; @namespace xml '{XML}';"));
    let mut node = WebCore::new("textPath");
    node.namespaces = crate::types::NamespaceMetadata::shared(crate::types::Namespace::Svg);
    assert!(parse_selector_with_namespaces("svg|textPath", &context).matches_box(&node));
    assert!(!parse_selector_with_namespaces("svg|textpath", &context).matches_box(&node));
    assert!(!parse_selector_with_namespaces("|textPath", &context).matches_box(&node));
    assert!(parse_selector("*|textPath").matches_box(&node));
}

#[test]
fn css_namespace_declaration_grammar_and_ignored_rule_ordering() {
    for declaration in ["@namespace x;", "@namespace * 'urn:x';", "@namespace x url(a b);",
        "@namespace x 'urn:x' extra;", "@namespace x 12;", "@namespace x { color:red }"] {
        assert!(bindings(declaration).resolve("x").is_none(), "{declaration}");
    }
    let source = "@unknown; @unknown { .opaque{color:red} } @namespace x 'urn:x'; x|rect{color:green}";
    assert_eq!(parse_stylesheet(source).unwrap().len(), 1);
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add(&format!("@unknown {{}} @namespace x 'urn:x'; @supports selector(x|rect){{@page{{margin:2px}}}}"));
    assert_eq!(sheet.page_rules.len(), 1);
    for barrier in [".a{color:red}", "@layer named;", "@media all{}", "@font-face{font-family:X;src:url(x)}"] {
        let context = bindings(&format!("{barrier} @namespace x 'urn:x';"));
        assert!(context.resolve("x").is_none(), "{barrier}");
    }
    let context = bindings(r"@namespace \2a 'urn:literal-star'; @namespace X 'urn:upper';");
    for source in [r"\2a|rect", "X/**/|/**/rect", "[X/**/|/**/space]"] {
        assert!(parse_selector_with_namespaces(source, &context).valid, "{source}");
    }
    for source in ["x|rect", "X |rect", "X| rect", "[X |space]", "[X| space]"] {
        // Whitespace can form a valid descendant selector, but never a QName.
        let parsed = parse_selector_with_namespaces(source, &context);
        if source == "X |rect" {
            assert!(parsed.valid);
            assert!(parsed.parts.iter().any(|part| matches!(part, SelectorPart::Combinator(_))));
        } else { assert!(!parsed.valid, "{source}"); }
    }
}
