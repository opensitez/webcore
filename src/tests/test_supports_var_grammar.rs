use super::{contains_valid_var_function, supports_condition_matches, supports_declaration_matches};

#[test]
fn supports_var_grammar_rejects_malformed_adjacent_and_nested_references() {
    for value in [
        "var(--ok) var(invalid)",
        "var(invalid) var(--ok)",
        "var(--ok)var()",
        "var(--ok, var(invalid))",
        "var(--ok, var(--bad name))",
        "calc(1px + var(--ok) + var())",
        "var(--ok) function([var(--bad name)])",
        "var(--ok) var(--)",
    ] {
        assert_eq!(contains_valid_var_function(value), Err(()), "{value}");
        for property in ["width", "color", "content"] {
            assert!(!supports_declaration_matches(property, value), "{property}: {value}");
            assert!(!supports_condition_matches(&format!("({property}:{value})")), "condition {property}: {value}");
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
    for value in ["var(--a) var(invalid", "var(--a, var(--", "var(--a) function(]"] {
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
    value.push_str("var(invalid)");
    assert_eq!(contains_valid_var_function(&value), Err(()));
}
