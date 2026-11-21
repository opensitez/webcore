use super::{contains_valid_var_function, supports_condition_matches, supports_declaration_matches};

#[test]
fn supports_var_grammar_rejects_malformed_adjacent_and_nested_references() {
    for value in [
        "var(--ok)var()",
        "var()var(--ok)",
        "var(--ok, var())",
        "var(--ok, var( /**/ ))",
        "calc(1px + var(--ok) + var())",
        "var(--ok) function([var(,red)])",
        "var(--ok) var(--a!, red)",
        "var(--ok) var(--a;)",
    ] {
        assert_eq!(contains_valid_var_function(value), Err(()), "{value}");
        for property in ["width", "color", "content"] {
            assert!(!supports_declaration_matches(property, value), "{property}: {value}");
            assert!(!supports_condition_matches(&format!("({property}:{value})")), "condition {property}: {value}");
        }
    }
    // css-variables-2: the name argument is a `<declaration-value>` at parse
    // time and is parsed as a `<custom-property-name>` only when the
    // function is replaced (WPT `variable-supports-30/64`,
    // `variable-declaration-29`), so these are valid here and resolve to the
    // fallback (or the guaranteed-invalid value) at computed-value time.
    // Chrome 156 drops them at parse time.
    for value in [
        "var(--ok) var(invalid)", "var(invalid) var(--ok)", "var(--ok, var(invalid))",
        "var(--ok, var(--bad name))", "var(--ok) function([var(--bad name)])", "var(--ok) var(--)",
        "var(1px)", "var(1px, red)",
    ] {
        assert_eq!(contains_valid_var_function(value), Ok(true), "{value}");
        for property in ["width", "color", "content"] {
            assert!(supports_declaration_matches(property, value), "{property}: {value}");
            assert!(supports_condition_matches(&format!("({property}:{value})")), "condition {property}: {value}");
        }
    }
}

#[test]
fn supports_var_grammar_checks_fallback_declaration_values_and_lexical_errors() {
    for value in [
        "var(--ok, !important)", "var(--ok, red !bad)", "var(--ok, red; blue)",
        "var(--ok, var(--inner, !bad))", "var(--ok); color:red", "var(--ok) !bad",
        "var(--ok) ]", "var(--ok, [red})", "var(--ok) url(a\"b)",
        "var(--ok) \"bad\nstring\"",
    ] {
        assert_eq!(contains_valid_var_function(value), Err(()), "{value:?}");
        assert!(!supports_declaration_matches("width", value), "{value:?}");
    }
}

#[test]
fn supports_var_grammar_preserves_deferred_values_adjacent_functions_and_empty_fallbacks() {
    for value in [
        "var(--a)var(--b)", "var(--a,) var(--b)", "var(--a, var(--b,))",
        "var(--a, red, blue)", "calc(var(--a) + var(--b))", "unrecognized var(--a)",
        "function([var(--a)] {var(--b)})", "var(--a, function(!;))",
        "var(--a, function(!; !;))", "function({!; var(--a)})",
        "var(/**/--a/**/, var(--b))", r"v\61 r(--a) VAR(--b)", r"var(--\61 )",
    ] {
        assert_eq!(contains_valid_var_function(value), Ok(true), "{value}");
        assert!(supports_declaration_matches("width", value), "{value}");
        assert!(supports_condition_matches(&format!("(width:{value})")), "condition {value}");
    }
    assert!(supports_condition_matches("(width:var(--a)!important)"));
    assert!(supports_declaration_matches("width", "var(--a)!/**/important"));
}

#[test]
fn supports_var_grammar_respects_opaque_strings_and_url_tokens() {
    for value in [r#""var(--a)""#, r#"url("var(--a)")"#, "url(var--a)"] {
        assert_eq!(contains_valid_var_function(value), Ok(false), "{value}");
        assert!(!supports_declaration_matches("width", value), "{value}");
    }
    assert!(supports_declaration_matches("content", r#"url("var(--a).svg") / "label""#));
    assert!(supports_declaration_matches("content", r#""var(invalid)""#));
    assert!(!supports_declaration_matches("content", "url(image.svg) bogus"));
    assert!(!supports_declaration_matches("not-a-property", "var(--a)"));
}

#[test]
fn supports_var_grammar_preserves_css_eof_recovery_without_hiding_bad_arguments() {
    for value in ["var(--a", "function(var(--a)", "[var(--a)", "var(--a, var(--b"] {
        assert_eq!(contains_valid_var_function(value), Ok(true), "{value}");
        assert!(supports_declaration_matches("width", value), "{value}");
    }
    for value in ["var(--a) var(", "var(--a, var(", "var(--a) function(]"] {
        assert_eq!(contains_valid_var_function(value), Err(()), "{value}");
        assert!(!supports_declaration_matches("width", value), "{value}");
    }
}

#[test]
fn supports_var_grammar_uses_iterative_nested_component_validation() {
    let mut value = "function(".repeat(512);
    value.push_str("var(--a, var(--b,))");
    value.push_str(&")".repeat(512));
    assert_eq!(contains_valid_var_function(&value), Ok(true));
    value.push_str("var()");
    assert_eq!(contains_valid_var_function(&value), Err(()));
}

#[test]
fn supports_custom_property_values_check_var_fallbacks_but_not_names() {
    // WPT variable-supports-41/42 (Chrome 156 agrees): a top-level `!` in a
    // var() fallback makes the custom property declaration unsupported.
    assert!(supports_condition_matches("(--a: a) and (not (--a: var(--b,!)))"));
    assert!(supports_condition_matches("not (--a: var(--b,!important))"));
    // WPT variable-supports-64: the name is checked at computed-value time.
    assert!(supports_condition_matches("(--a: a) and (--a: var(1px))"));
    for value in ["var(--b)", "var(--b,)", "var(--b, f(!;))", "x var(--b, red) !important", ""] {
        assert!(supports_condition_matches(&format!("(--a: {value})")), "{value}");
    }
}
