//! css-counter-styles-3 rule validity and resolution edge cases.

use super::*;

fn sheet(css: &str) -> Stylesheet {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add(css);
    sheet
}

/// The marker text; a name that defines no counter style is `decimal`.
fn marker(sheet: &Stylesheet, name: &str, value: i32) -> String {
    resolve_custom_counter_style_marker(sheet, name, value).unwrap_or_else(|| format!("{value}. "))
}

/// §3: the six non-overridable names, `none` and CSS-wide keywords can't
/// name a rule; such rules are ignored.
#[test]
fn reserved_counter_style_names_cannot_be_redefined() {
    let rules = sheet("@counter-style decimal{system:cyclic;symbols:x}\
        @counter-style DISC{system:cyclic;symbols:y}@counter-style none{system:cyclic;symbols:z}\
        @counter-style inherit{system:cyclic;symbols:z}@counter-style square{system:cyclic;symbols:z}");
    assert_eq!(marker(&rules, "decimal", 3), "3. ");
    assert!(!marker(&rules, "disc", 1).contains('y'));
    assert!(!marker(&rules, "square", 1).contains('z'));
    assert_eq!(marker(&rules, "none", 2), "2. ");
    assert_eq!(marker(&rules, "inherit", 2), "2. ");
    // Overriding other predefined styles is allowed.
    let lower = sheet("@counter-style lower-alpha{system:cyclic;symbols:Q;suffix:''}");
    assert_eq!(marker(&lower, "lower-alpha", 2), "Q");
}

/// §3.1 descriptor requirements: rules missing required symbols are invalid.
#[test]
fn rules_without_the_symbols_their_system_needs_are_ignored() {
    for css in [
        "@counter-style x{system:cyclic}",
        "@counter-style x{system:alphabetic;symbols:a}",
        "@counter-style x{system:numeric;symbols:a}",
        "@counter-style x{system:additive;additive-symbols:1 a, 5 b}",
        "@counter-style x{system:additive;additive-symbols:5 a, 5 b}",
        "@counter-style x{system:additive;additive-symbols:-1 a}",
        "@counter-style x{system:extends decimal;symbols:a b}",
    ] {
        let rules = sheet(css);
        assert_eq!(marker(&rules, "x", 2), "2. ", "{css}");
    }
    // An invalid `system` value is dropped, leaving the initial `symbolic`.
    assert_eq!(marker(&sheet("@counter-style x{system:bogus;symbols:a}"), "x", 2), "aa. ");
}

/// §3.1.7 `extends` cycles and unknown targets, and unknown fallbacks,
/// resolve to `decimal`.
#[test]
fn extends_cycles_and_unknown_references_use_decimal() {
    let rules = sheet("@counter-style a{system:extends b}@counter-style b{system:extends a}\
        @counter-style c{system:extends nowhere;suffix:') '}\
        @counter-style d{system:fixed;symbols:p q;fallback:nowhere}");
    assert_eq!(marker(&rules, "a", 4), "4. ");
    assert_eq!(marker(&rules, "b", 4), "4. ");
    assert_eq!(marker(&rules, "c", 4), "4) ");
    assert_eq!(marker(&rules, "d", 2), "q. ");
    assert_eq!(marker(&rules, "d", 3), "3. ");
}

/// §3.1 systems: fixed with a first value, alphabetic/symbolic bounds, and
/// the negative sign only for systems that use it.
#[test]
fn systems_respect_their_ranges_and_negative_use() {
    let rules = sheet("@counter-style f{system:fixed 3;symbols:a b;suffix:''}\
        @counter-style al{system:alphabetic;symbols:a b;suffix:''}\
        @counter-style cy{system:cyclic;symbols:a b;suffix:'';negative:'~'}\
        @counter-style nu{system:numeric;symbols:'0' '1';suffix:'';negative:'(' ')'}\
        @counter-style sy{system:symbolic;symbols:'*' '+';suffix:''}");
    assert_eq!(marker(&rules, "f", 3), "a");
    assert_eq!(marker(&rules, "f", 4), "b");
    assert_eq!(marker(&rules, "f", 5), "5", "fallback keeps the requesting suffix");
    assert_eq!(marker(&rules, "al", 3), "aa");
    assert_eq!(marker(&rules, "al", 0), "0");
    assert_eq!(marker(&rules, "cy", -1), "a");
    assert_eq!(marker(&rules, "nu", -5), "(101)");
    assert_eq!(marker(&rules, "sy", 3), "**");
    assert_eq!(marker(&rules, "sy", 4), "++");
}

/// Names are case-sensitive custom identifiers, except the predefined ones.
#[test]
fn custom_names_match_case_sensitively() {
    let rules = sheet("@counter-style Foo{system:cyclic;symbols:F;suffix:''}");
    assert_eq!(marker(&rules, "Foo", 1), "F");
    assert_eq!(marker(&rules, "foo", 1), "1. ");
}
