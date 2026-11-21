//! The CSSOM rule list (cssom-1 §6.4.5 `cssRules`, `insertRule`,
//! `deleteRule`) across style rules and the at-rules kept in per-kind lists,
//! and `CSSFontFeatureValuesRule` (css-fonts-4 §6.9.4). Expected orders are
//! Chrome 155's; map behavior follows WPT `cssom/CSSFontFeatureValuesRule`.

use crate::css::cssom_rules::{CssomRuleKind, CssomRuleRef, FONT_FEATURE_VALUES_RULE, KEYFRAMES_RULE};
use crate::css::font_feature_values::FeatureValueType;
use crate::css::Stylesheet;

fn sheet(css: &str) -> Stylesheet {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add_author(css);
    sheet
}

const MIXED: &str = r#"a{color:red}
@font-feature-values Foo, "Bar Baz" { @styleset { nice: 12; two: 3 4; } @annotation { circled: 1 } @character-variant { cv: 2 1; } }
@page :first { margin: 1cm }
b{color:blue}
@counter-style x { system: cyclic; symbols: A; }
@keyframes k { from { opacity: 0 } to { opacity: 1 } }
@position-try --p { top: 1px }
c{color:green}"#;

#[test]
fn css_rules_interleave_at_rules_in_source_order() {
    let sheet = sheet(MIXED);
    assert_eq!(sheet.css_rules(), [
        "a { color: red; }",
        // Chrome 155 lists `two` before `nice` (hash order); WPT's
        // serialization round trips keep source order.
        r#"@font-feature-values Foo, "Bar Baz" { @annotation { circled: 1; } @character-variant { cv: 2 1; } @styleset { nice: 12; two: 3 4; } }"#,
        "@page :first { margin: 1cm; }",
        "b { color: blue; }",
        "@counter-style x { system: cyclic; symbols: A; }",
        "@keyframes k { \n  0% { opacity: 0; }\n  100% { opacity: 1; }\n}",
        "@position-try --p { top: 1px; }",
        "c { color: green; }",
    ]);
    assert_eq!(sheet.keyframe_rules[0].rule_type(), KEYFRAMES_RULE);
    assert_eq!(sheet.keyframe_rules[0].rule_name(), "k");
}

/// cssom-1 §6.4.3: `a, b { … }` is one `CSSStyleRule` (the cascade keeps one
/// rule per selector), and an empty rule is listed; `insertRule()` takes a
/// selector list and `deleteRule()` removes every rule of the list.
#[test]
fn selector_lists_and_empty_rules_are_single_cssom_entries() {
    let mut sheet = sheet("a, b { color: red } c { } @page { } d , e,f { color: blue }");
    assert_eq!(sheet.css_rules(), ["a, b { color: red; }", "c { }", "@page { }", "d, e, f { color: blue; }"]);
    assert_eq!(sheet.rules.len(), 6);
    assert_eq!(sheet.insert_rule("g, h { color: green }", 1), Ok(1));
    assert_eq!(sheet.insert_rule("i { }", 3), Ok(3));
    assert_eq!(sheet.css_rules(), ["a, b { color: red; }", "g, h { color: green; }", "c { }", "i { }", "@page { }",
        "d, e, f { color: blue; }"]);
    assert_eq!(sheet.insert_rule("x { color: red } y { color: red }", 0), Err("SyntaxError".to_string()));
    sheet.delete_rule(0).unwrap();
    assert_eq!(sheet.css_rules(), ["g, h { color: green; }", "c { }", "i { }", "@page { }", "d, e, f { color: blue; }"]);
    sheet.delete_rule(4).unwrap();
    sheet.delete_rule(2).unwrap();
    assert_eq!(sheet.css_rules(), ["g, h { color: green; }", "c { }", "@page { }"]);
    assert_eq!(sheet.rules.len(), 3);
    // An empty rule takes no part in matching; the list's rules cascade.
    let mut doc = crate::html::parse_html("<style>p, span { color: rgb(1, 2, 3) } p { } span { }</style>\
        <p id=p>x</p><span id=s>y</span>");
    let p = doc.get_element_by_id("p").unwrap();
    let s = doc.get_element_by_id("s").unwrap();
    assert_eq!(doc.computed_style_property(p, "color"), "rgb(1, 2, 3)");
    assert_eq!(doc.computed_style_property(s, "color"), "rgb(1, 2, 3)");
    let listed = doc.style_sheet_css_rules(0).unwrap();
    let author: Vec<&str> = listed.iter().map(String::as_str)
        .filter(|text| ["p, span { color: rgb(1, 2, 3); }", "p { }", "span { }"].contains(text)).collect();
    assert_eq!(author, ["p, span { color: rgb(1, 2, 3); }", "p { }", "span { }"]);
}

/// `@font-face` (`CSSFontFaceRule`, type 5) and `@property`
/// (`CSSPropertyRule`) rules are listed at their source positions, inserted
/// and deleted; a deleted or inserted registration re-resolves.
#[test]
fn font_face_and_property_rules_are_listed_inserted_and_deleted() {
    let mut sheet = sheet("a{color:red} @font-face { font-family: Foo; src: url(foo.woff2); font-weight: 700 }\
        @property --x { syntax: \"<length>\"; inherits: false; initial-value: 0px }\
        b{color:blue} @property --y { syntax: \"*\"; inherits: true }");
    assert_eq!(sheet.css_rules(), [
        "a { color: red; }",
        "@font-face { font-family: Foo; src: url(foo.woff2); font-weight: 700; }",
        "@property --x { syntax: \"<length>\"; inherits: false; initial-value: 0px; }",
        "b { color: blue; }",
        "@property --y { syntax: \"*\"; inherits: true; }",
    ]);
    assert_eq!(sheet.font_faces[0].rule_type(), crate::css::cssom_rules::FONT_FACE_RULE);
    assert_eq!(sheet.insert_rule("@font-face { font-family: \"Bar Baz\"; src: local(Bar) }", 0), Ok(0));
    assert_eq!(sheet.insert_rule("@property --z { syntax: \"<length>\"; inherits: false; initial-value: 0px }", 3), Ok(3));
    assert_eq!(sheet.insert_rule("@property --bad { syntax: \"<length>\" }", 0), Err("SyntaxError".to_string()),
        "a registration needs `inherits`");
    assert_eq!(sheet.css_rules()[0], "@font-face { font-family: \"Bar Baz\"; src: local(Bar); }");
    assert_eq!(sheet.css_rules()[3], "@property --z { syntax: \"<length>\"; inherits: false; initial-value: 0px; }");
    assert_eq!(sheet.css_rules().len(), 7);
    assert_eq!(sheet.font_faces.len(), 2);
    assert_eq!(sheet.property_registrations.len(), 3);
    sheet.delete_rule(0).unwrap();
    sheet.delete_rule(1).unwrap();
    assert_eq!(sheet.css_rules(), [
        "a { color: red; }",
        "@property --z { syntax: \"<length>\"; inherits: false; initial-value: 0px; }",
        "@property --x { syntax: \"<length>\"; inherits: false; initial-value: 0px; }",
        "b { color: blue; }",
        "@property --y { syntax: \"*\"; inherits: true; }",
    ]);
    assert!(sheet.font_faces.is_empty());
}

/// cssom-1 §6.4.3 `CSSStyleRule.selectorText` setter (WPT
/// `selectorText-modification-restyle-001`): the new list replaces the old
/// one, the declarations stay, the document restyles; an invalid list or a
/// non-style index changes nothing.
#[test]
fn selector_text_setter_replaces_the_list_and_keeps_declarations() {
    let mut doc = crate::html::parse_html("<style>@namespace bogus url(http://example.com/bogus);\
        bogus|div { color: rgb(1, 2, 3) } p, span { color: rgb(4, 5, 6) } @page { }</style>\
        <div id=d>d</div><p id=p>p</p><i id=i>i</i>");
    let color = |doc: &mut crate::Document, name: &str| {
        let id = doc.get_element_by_id(name).unwrap();
        doc.computed_style_property(id, "color")
    };
    assert_eq!(color(&mut doc, "d"), "rgb(0, 0, 0)");
    let listed = doc.style_sheet_css_rules(0).unwrap();
    let index = listed.iter().position(|text| text.starts_with("bogus|div")).unwrap();
    assert!(doc.set_style_sheet_rule_selector_text(0, index, "div"));
    assert_eq!(color(&mut doc, "d"), "rgb(1, 2, 3)", "restyled with the new selector");
    assert!(!doc.set_style_sheet_rule_selector_text(0, index, "div:bogus"), "an invalid list is ignored");
    assert!(!doc.set_style_sheet_rule_selector_text(0, index, "div { } p"), "two rules are not a list");
    assert_eq!(doc.style_sheet_css_rules(0).unwrap()[index], "div { color: rgb(1, 2, 3); }");
    assert!(doc.set_style_sheet_rule_selector_text(0, index + 1, "i , b"));
    let listed = doc.style_sheet_css_rules(0).unwrap();
    assert_eq!(&listed[index + 1..index + 3], ["i, b { color: rgb(4, 5, 6); }", "@page { }"]);
    assert_eq!(color(&mut doc, "p"), "rgb(0, 0, 0)");
    assert_eq!(color(&mut doc, "i"), "rgb(4, 5, 6)");
    assert!(!doc.set_style_sheet_rule_selector_text(0, index + 2, "x"), "not a style rule");
    assert!(!doc.set_style_sheet_rule_selector_text(0, 100_000, "x"));
    assert!(!doc.set_style_sheet_rule_selector_text(1, index, "x"));
}

/// css-animations-1 §6.2 `CSSKeyframesRule`: `cssRules`/`keyText`,
/// `appendRule`, `deleteRule`, `findRule`; a sheet edit re-resolves the
/// keyframes animations sample.
#[test]
fn keyframes_rule_lists_appends_deletes_and_finds_keyframes() {
    // Chrome 155: blocks as written, a key list one block, keys as
    // percentages, `!important` declarations dropped.
    let mut sheet = sheet("@keyframes k { from { opacity: 0 } 50%, to { opacity: 1; top: 1px !important } }");
    let rule = &sheet.keyframe_rules[0];
    assert_eq!(rule.css_rules(), ["0% { opacity: 0; }", "50%, 100% { opacity: 1; }"]);
    assert_eq!(rule.key_text(1).as_deref(), Some("50%, 100%"));
    assert_eq!(rule.key_text(2), None);
    assert_eq!(rule.find_rule("FROM").as_deref(), Some("0% { opacity: 0; }"));
    assert_eq!(rule.find_rule("50%, to").as_deref(), Some("50%, 100% { opacity: 1; }"));
    assert_eq!(rule.find_rule("50%"), None, "a single key names no listed block");
    assert_eq!(rule.find_rule("25%"), None);
    assert_eq!(sheet.keyframes["k"].len(), 3, "the stops still split the list");
    assert_eq!(sheet.with_keyframes_rule(0, |rule| {
        let ok = rule.append_rule("25% { opacity: 0.25 }");
        let again = rule.append_rule("25% { width: 1px }");
        let bad = rule.append_rule("bogus { opacity: 0 }");
        (ok, again, bad, rule.css_rules())
    }), Some((true, true, false, vec![
        "0% { opacity: 0; }".to_string(), "50%, 100% { opacity: 1; }".to_string(),
        "25% { opacity: 0.25; }".to_string(), "25% { width: 1px; }".to_string(),
    ])));
    assert_eq!(sheet.keyframes["k"].len(), 4, "animations see the appended keyframes (same-offset blocks merge)");
    assert_eq!(sheet.with_keyframes_rule(0, |rule| (rule.delete_rule("25%"), rule.find_rule("25%"), rule.css_rules().len())),
        Some((true, Some("25% { opacity: 0.25; }".to_string()), 3)), "deleteRule removes the last match");
    assert_eq!(sheet.with_keyframes_rule(0, |rule| (rule.delete_rule("25%"), rule.delete_rule("25%"))), Some((true, false)));
    assert_eq!(sheet.keyframes["k"].len(), 3);
    assert_eq!(sheet.with_keyframes_rule(1, |_| ()), None);
    // Through the document, with a restyle.
    let mut doc = crate::html::parse_html("<style>@keyframes k { to { opacity: 0 } }</style><p>x</p>");
    assert_eq!(doc.keyframes_rules().len(), 1);
    assert_eq!(doc.with_keyframes_rule(0, |rule| rule.append_rule("from { opacity: 1 }")), Some(true));
    assert_eq!(doc.keyframes_rules()[0].css_rules(), ["100% { opacity: 0; }", "0% { opacity: 1; }"]);
}

/// cssom-1 §6.7.1 `CSSStyleRule.style` `setProperty`/`removeProperty`/
/// `getPropertyValue`/`getPropertyPriority`: a valid value edits the
/// declaration in place for every rule of the selector list, an empty value
/// removes it, an invalid value or priority is ignored, and the document
/// restyles.
#[test]
fn style_rule_property_setters_edit_the_declarations_in_place() {
    let mut doc = crate::html::parse_html("<style>p, span { color: rgb(1, 2, 3); margin: 1px } @page { }</style>\
        <p id=p>p</p><span id=s>s</span>");
    let listed = doc.style_sheet_css_rules(0).unwrap();
    let index = listed.iter().position(|text| text.starts_with("p, span")).unwrap();
    let text = |doc: &crate::Document| doc.style_sheet_css_rules(0).unwrap()[index].clone();
    assert_eq!(doc.style_sheet_rule_property(0, index, "color"), Some(("rgb(1, 2, 3)".to_string(), false)));
    assert_eq!(doc.style_sheet_rule_property(0, index, "width"), None);
    assert!(doc.set_style_sheet_rule_property(0, index, "COLOR", "rgb(4, 5, 6)", ""));
    assert_eq!(text(&doc), "p, span { color: rgb(4, 5, 6); margin: 1px; }", "edited in place");
    assert!(!doc.set_style_sheet_rule_property(0, index, "color", "bogus", ""), "an invalid value is ignored");
    assert!(!doc.set_style_sheet_rule_property(0, index, "color", "red", "urgent"), "an invalid priority is ignored");
    assert!(!doc.set_style_sheet_rule_property(0, index, "not-a-property", "red", ""));
    assert!(doc.set_style_sheet_rule_property(0, index, "width", "10px", "important"));
    assert_eq!(text(&doc), "p, span { color: rgb(4, 5, 6); margin: 1px; width: 10px !important; }");
    assert_eq!(doc.style_sheet_rule_property(0, index, "width"), Some(("10px".to_string(), true)));
    assert!(doc.set_style_sheet_rule_property(0, index, "width", "20px", ""), "the priority can drop");
    assert_eq!(doc.style_sheet_rule_property(0, index, "width"), Some(("20px".to_string(), false)));
    assert_eq!(doc.remove_style_sheet_rule_property(0, index, "margin"), Some("1px".to_string()));
    assert_eq!(doc.remove_style_sheet_rule_property(0, index, "margin"), None);
    assert!(doc.set_style_sheet_rule_property(0, index, "width", "", ""), "an empty value removes");
    assert!(doc.set_style_sheet_rule_property(0, index, "--x", "a b", ""));
    assert_eq!(text(&doc), "p, span { color: rgb(4, 5, 6); --x: a b; }");
    for name in ["p", "s"] {
        let id = doc.get_element_by_id(name).unwrap();
        assert_eq!(doc.computed_style_property(id, "color"), "rgb(4, 5, 6)", "#{name} restyled");
        assert_eq!(doc.computed_style_property(id, "margin-left"), "0px");
    }
    assert!(!doc.set_style_sheet_rule_property(0, index + 1, "color", "red", ""), "@page is not a style rule");
    assert_eq!(doc.style_sheet_rule_property(0, index + 1, "color"), None);
    assert!(!doc.set_style_sheet_rule_property(1, index, "color", "red", ""));
}

#[test]
fn css_rules_order_holds_inside_groups_nesting_and_across_sources() {
    let mut sheet = sheet("x{color:red} @media screen { y{color:red} @page :left {margin:1px} z{color:red} } w{color:red}");
    let refs = sheet.cssom_rule_refs();
    assert_eq!(refs, [CssomRuleRef::Style(0), CssomRuleRef::Style(1), CssomRuleRef::Other(CssomRuleKind::Page, 0),
        CssomRuleRef::Style(2), CssomRuleRef::Style(3)]);
    sheet.parse_and_add_author("p { color: red; & span { color: blue } } @page { } q{color:red}");
    let texts = sheet.css_rules();
    assert_eq!(texts.len(), 9);
    assert_eq!(texts[2], "@page :left { margin: 1px; }");
    assert_eq!(texts[7], "@page { }", "after both of the nested rule's style rules: {texts:?}");
    assert_eq!(texts[8], "q { color: red; }");
    // Rules of another sheet appended later keep their own positions.
    let mut fragment = Stylesheet::default();
    fragment.parse_and_add_author("@counter-style c { system: cyclic; symbols: C; } r{color:red}");
    sheet.append_fragment(fragment);
    let texts = sheet.css_rules();
    assert_eq!(texts[9], "@counter-style c { system: cyclic; symbols: C; }");
    assert_eq!(texts[10], "r { color: red; }");
}

#[test]
fn insert_and_delete_rule_cover_every_rule_kind() {
    let mut sheet = sheet(MIXED);
    assert_eq!(sheet.insert_rule("@font-feature-values A { @swash { s: 1 } }", 2), Ok(2));
    assert_eq!(sheet.insert_rule("@page { margin: 2px }", 0), Ok(0));
    assert_eq!(sheet.insert_rule("@keyframes q { to { margin-left: 5px } }", 3), Ok(3));
    assert_eq!(sheet.insert_rule("@counter-style y { system: fixed; symbols: B; }", 100),
        Err("IndexSizeError".to_string()));
    assert_eq!(sheet.css_rules(), [
        "@page { margin: 2px; }",
        "a { color: red; }",
        r#"@font-feature-values Foo, "Bar Baz" { @annotation { circled: 1; } @character-variant { cv: 2 1; } @styleset { nice: 12; two: 3 4; } }"#,
        "@keyframes q { \n  100% { margin-left: 5px; }\n}",
        "@font-feature-values A { @swash { s: 1; } }",
        "@page :first { margin: 1cm; }",
        "b { color: blue; }",
        "@counter-style x { system: cyclic; symbols: A; }",
        "@keyframes k { \n  0% { opacity: 0; }\n  100% { opacity: 1; }\n}",
        "@position-try --p { top: 1px; }",
        "c { color: green; }",
    ]);
    // The per-kind lists stay in rule-list order, and keyframes resolve.
    assert_eq!(sheet.page_rules[0].selector_text(), "");
    assert_eq!(sheet.font_feature_values[1].font_family(), "A");
    assert_eq!(sheet.keyframe_rules.iter().map(|rule| rule.name.as_str()).collect::<Vec<_>>(), ["q", "k"]);
    assert!(sheet.keyframes.contains_key("q"));

    // Chrome 155's sequence: delete `a`, then the inserted keyframes.
    assert_eq!(sheet.delete_rule(1), Ok(()));
    assert_eq!(sheet.delete_rule(2), Ok(()));
    assert_eq!(sheet.css_rules(), [
        "@page { margin: 2px; }",
        r#"@font-feature-values Foo, "Bar Baz" { @annotation { circled: 1; } @character-variant { cv: 2 1; } @styleset { nice: 12; two: 3 4; } }"#,
        "@font-feature-values A { @swash { s: 1; } }",
        "@page :first { margin: 1cm; }",
        "b { color: blue; }",
        "@counter-style x { system: cyclic; symbols: A; }",
        "@keyframes k { \n  0% { opacity: 0; }\n  100% { opacity: 1; }\n}",
        "@position-try --p { top: 1px; }",
        "c { color: green; }",
    ]);
    assert!(!sheet.keyframes.contains_key("q"));
    assert!(sheet.keyframes.contains_key("k"));
    assert_eq!(sheet.delete_rule(9), Err("IndexSizeError".to_string()));

    // A style rule inserted between two at-rules lands between them.
    assert_eq!(sheet.insert_rule("d { color: red; }", 2), Ok(2));
    assert_eq!(sheet.css_rules()[1..4].to_vec(), [
        r#"@font-feature-values Foo, "Bar Baz" { @annotation { circled: 1; } @character-variant { cv: 2 1; } @styleset { nice: 12; two: 3 4; } }"#,
        "d { color: red; }",
        "@font-feature-values A { @swash { s: 1; } }",
    ]);
    // Removing every rule empties every list.
    while !sheet.css_rules().is_empty() { sheet.delete_rule(0).unwrap(); }
    assert!(sheet.rules.is_empty() && sheet.page_rules.is_empty() && sheet.counter_styles.is_empty()
        && sheet.position_try.is_empty() && sheet.font_feature_values.is_empty() && sheet.keyframe_rules.is_empty());
    assert!(sheet.keyframes.is_empty());
}

#[test]
fn insert_rule_rejects_invalid_or_multiple_at_rules() {
    let mut sheet = sheet("a{color:red}");
    for text in ["@page { } b { color: red }", "@keyframes none { to { color: red } }",
        "@counter-style none { system: cyclic; symbols: A; }", "@font-feature-values serif { }",
        "@page { } @page { }", "@position-try notdashed { top: 1px }"] {
        assert_eq!(sheet.insert_rule(text, 0), Err("SyntaxError".to_string()), "{text}");
    }
    assert_eq!(sheet.css_rules(), ["a { color: red; }"]);
    // Comments before the at-keyword do not hide it.
    assert_eq!(sheet.insert_rule("/* c */ @page :right { margin: 0 }", 1), Ok(1));
    assert_eq!(sheet.css_rules()[1], "@page :right { margin: 0; }");
    // Author insertion gives counter styles the author origin.
    assert_eq!(sheet.insert_author_rule("@counter-style z { system: cyclic; symbols: Z; }", 0), Ok(0));
    assert!(sheet.counter_styles[0].author_origin);
}

#[test]
fn font_feature_values_rule_objects_follow_cssom() {
    let mut sheet = Stylesheet::default();
    sheet.insert_rule("@font-feature-values test_family { @annotation { the_first: 6; }
        @styleset { yo: 7; del: 4; di: 10 9 4 5; } }", 0).unwrap();
    let rule = &mut sheet.font_feature_values[0];
    assert_eq!(rule.rule_type(), FONT_FEATURE_VALUES_RULE);
    assert_eq!(rule.feature_size(FeatureValueType::Annotation), 1);
    assert_eq!(rule.feature_size(FeatureValueType::Styleset), 3);
    assert_eq!(rule.feature_get(FeatureValueType::Styleset, "di"), Some(vec![10, 9, 4, 5]));
    assert_eq!(rule.feature_get(FeatureValueType::Annotation, "the_first"), Some(vec![6]));
    for kind in [FeatureValueType::Stylistic, FeatureValueType::Swash, FeatureValueType::Ornaments,
        FeatureValueType::CharacterVariant, FeatureValueType::HistoricalForms] {
        assert_eq!(rule.feature_size(kind), 0);
    }
    assert_eq!(rule.font_family(), "test_family");

    assert!(rule.set_font_family("test_changed_family"));
    assert_eq!(rule.font_family(), "test_changed_family");
    assert!(!rule.set_font_family("serif"), "a generic family is not a <family-name>");
    assert!(!rule.set_font_family("a, , b"));
    assert!(rule.set_font_family("'Two Words', X"));
    assert_eq!(rule.font_family(), r#""Two Words", X"#);

    assert!(rule.feature_set(FeatureValueType::Styleset, "di", &[43]));
    assert_eq!(rule.feature_get(FeatureValueType::Styleset, "di"), Some(vec![43]));
    assert!(rule.feature_set(FeatureValueType::Styleset, "di", &[43, 22]));
    assert_eq!(rule.feature_size(FeatureValueType::Styleset), 3);
    assert!(rule.feature_set(FeatureValueType::Styleset, "new", &[1]));
    assert_eq!(rule.feature_map(FeatureValueType::Styleset).iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(),
        ["yo", "del", "di", "new"], "a set keeps an entry's place");
    assert!(!rule.feature_set(FeatureValueType::Swash, "s", &[1, 2]));
    assert!(!rule.feature_set(FeatureValueType::CharacterVariant, "c", &[1, 2, 3]));
    assert!(!rule.feature_set(FeatureValueType::Styleset, "e", &[]));
    assert!(rule.feature_delete(FeatureValueType::Styleset, "yo"));
    assert!(!rule.feature_delete(FeatureValueType::Styleset, "yo"));
    rule.feature_clear(FeatureValueType::Annotation);
    assert_eq!(rule.feature_size(FeatureValueType::Annotation), 0);
    assert_eq!(rule.css_text(), r#"@font-feature-values "Two Words", X { @styleset { del: 4; di: 43 22; new: 1; } }"#);

    // A repeated name keeps its first place and its last value (Chrome 155).
    let repeated = Stylesheet::default();
    let mut repeated = repeated;
    repeated.parse_and_add("@font-feature-values Bar { @styleset { a: 1; b: 2; a: 3; } }");
    assert_eq!(repeated.css_rules(), ["@font-feature-values Bar { @styleset { a: 3; b: 2; } }"]);

    // Rules for the same family stay separate objects.
    sheet.insert_rule("@font-feature-values Two Words { @annotation { baric: 17; } @ornaments { fooic: 1; } }", 1).unwrap();
    assert_eq!(sheet.font_feature_values.len(), 2);
    assert_eq!(sheet.font_feature_values[0].feature_get(FeatureValueType::Annotation, "baric"), None);
    assert_eq!(sheet.font_feature_values[1].feature_size(FeatureValueType::Ornaments), 1);
}

#[test]
fn font_feature_values_serialization_round_trips_in_source_order() {
    // WPT test_font_feature_values_parsing `serializationSame` cases.
    for (source, expected) in [
        ("@styleset { blah: 3; super-blah: 4 5;\n  more-blah: 5 6 7;\n }", "@styleset { blah: 3; super-blah: 4 5; more-blah: 5 6 7; }"),
        ("@character-variant { blah: 111 13; }", "@character-variant { blah: 111 13; }"),
        ("@styleset { abc: 1 2 3", "@styleset { abc: 1 2 3; }"),
        ("@styleset { abc: 1 2 3, def: 1; }", ""),
    ] {
        let mut sheet = Stylesheet::default();
        assert_eq!(sheet.insert_rule(&format!("@font-feature-values bongo {{ {source} }}"), 0), Ok(0), "{source}");
        let expected = if expected.is_empty() { "@font-feature-values bongo { }".to_string() }
            else { format!("@font-feature-values bongo {{ {expected} }}") };
        assert_eq!(sheet.css_rules(), [expected.clone()]);
        let mut again = Stylesheet::default();
        again.insert_rule(&expected, 0).unwrap();
        assert_eq!(again.css_rules(), [expected]);
    }
}

#[test]
fn document_rule_list_inserts_at_rules_and_restyles() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>p { color: red; }</style><p id=p>x</p>", 400.0);
    let count = doc.style_sheet_css_rules(0).unwrap().len();
    assert_eq!(doc.insert_style_sheet_rule(0, "@font-feature-values Fam { @swash { s: 2 } }", count), Ok(count));
    assert_eq!(doc.style_sheet_css_rules(0).unwrap()[count], "@font-feature-values Fam { @swash { s: 2; } }");
    assert_eq!(doc.font_feature_values_rules().len(), 1);
    assert_eq!(doc.with_font_feature_values_rule(0, |rule| rule.feature_set(FeatureValueType::Swash, "t", &[3])), Some(true));
    assert!(doc.style_dirty);
    assert_eq!(doc.style_sheet_css_rules(0).unwrap()[count], "@font-feature-values Fam { @swash { s: 2; t: 3; } }");
    assert_eq!(doc.delete_style_sheet_rule(0, count), Ok(()));
    assert!(doc.font_feature_values_rules().is_empty());
}

#[test]
fn cssom_insert_rule_rejects_trailing_tokens_without_editing_rules() {
    let mut sheet = sheet("p { color: green; } @media all { div { color: green; } }");
    let before = sheet.grouped_css_rules(&[]).unwrap();
    let syntax_error = Err("SyntaxError".to_string());
    assert_eq!(sheet.insert_rule_in(&[], "p { color: red; } garbage", 1, true), syntax_error);
    assert_eq!(sheet.insert_rule_in(&[], "@media all { p { color: red; } } garbage", 1, true), syntax_error);
    assert_eq!(sheet.insert_rule_in(&[1], "div { color: red; } /* comment */ garbage", 1, true), syntax_error);
    assert_eq!(sheet.grouped_css_rules(&[]).unwrap(), before);
    assert_eq!(sheet.insert_rule_in(&[1], r#"div[data-x="}"] { color: blue; } /* comment */"#, 1, true), Ok(1));
    assert_eq!(sheet.insert_rule_in(&[], "p { & > span { color: blue; } } /* comment */", 2, true), Ok(2));
    let nested_before = sheet.grouped_css_rules(&[2]).unwrap();
    assert_eq!(sheet.insert_rule_in(&[2], "& > strong { color: red; } garbage", 1, true), syntax_error);
    assert_eq!(sheet.grouped_css_rules(&[2]).unwrap(), nested_before);
}

#[test]
fn source_cssom_style_and_groups_follow_imports_and_namespaces() {
    let mut sheet = sheet("@import url(a.css); @namespace svg url(http://www.w3.org/2000/svg);");
    let before = sheet.grouped_css_rules(&[]).unwrap();
    let hierarchy = Err("HierarchyRequestError".to_string());
    let malformed = "p { color: green } q { color: blue }";
    assert_eq!(sheet.insert_rule_in(&[], malformed, 3, true), Err("IndexSizeError".to_string()));
    assert_eq!(sheet.insert_rule_in(&[], malformed, 0, true), Err("SyntaxError".to_string()));
    assert_eq!(sheet.insert_rule_in(&[], "p { color: green }", 0, true), hierarchy);
    assert_eq!(sheet.insert_rule_in(&[], "p { color: green }", 1, true), hierarchy);
    assert_eq!(sheet.insert_rule_in(&[], "@media all { p { color: blue } }", 1, true), hierarchy);
    assert_eq!(sheet.grouped_css_rules(&[]).unwrap(), before);
    assert_eq!(sheet.insert_rule_in(&[], "@import url(b.css);", 1, true), Ok(1));
    assert_eq!(sheet.insert_rule_in(&[], "@namespace math url(http://example.test/math);", 3, true), Ok(3));
    assert_eq!(sheet.insert_rule_in(&[], "@media all { p { color: blue } }", 4, true), Ok(4));
    assert_eq!(sheet.insert_rule_in(&[], "p { color: green }", 5, true), Ok(5));
    assert_eq!(sheet.grouped_css_rules(&[]).unwrap().len(), 6);
}

/// Top-level `@import`, `@namespace` and `@layer` statements are listed
/// (`CSSImportRule` type 3, `CSSNamespaceRule` type 10,
/// `CSSLayerStatementRule`) in Chrome 155's `cssText` forms; misplaced
/// `@import`/`@namespace` are not. A `@layer` statement in a grouping rule
/// is listed in that group (round 5; flat here, in the group in the tree).
/// `insertRule` follows cssom-1 §6.4.5's ordering checks.
#[test]
fn statement_at_rules_are_listed_inserted_and_deleted() {
    use crate::css::cssom_rules::{IMPORT_RULE, NAMESPACE_RULE};
    let mut sheet = sheet("@layer base, theme; @import 'a.css' screen; @namespace svg url(http://www.w3.org/2000/svg);\
        a { color: red } @import url(late.css); @namespace x url(y); @media screen { @layer inner; b { color: blue } }\
        @layer last;");
    assert_eq!(sheet.css_rules(), [
        "@layer base, theme;",
        "@import url(\"a.css\") screen;",
        "@namespace svg url(\"http://www.w3.org/2000/svg\");",
        "a { color: red; }",
        "@layer inner;",
        "b { color: blue; }",
        "@layer last;",
    ]);
    assert_eq!(sheet.grouped_css_rules(&[]).unwrap()[4], "@media screen {\n  @layer inner;\n  b { color: blue; }\n}");
    assert_eq!(sheet.statement_rules[1].rule_type(), IMPORT_RULE);
    assert_eq!(sheet.statement_rules[2].rule_type(), NAMESPACE_RULE);
    assert_eq!(sheet.statement_rules[0].name_list(), ["base", "theme"]);
    // `@import` after a style rule, `@namespace` once style rules exist.
    assert_eq!(sheet.insert_rule("@import url(b.css);", 4), Err("HierarchyRequestError".to_string()));
    assert_eq!(sheet.insert_rule("@namespace z url(q);", 3), Err("InvalidStateError".to_string()));
    assert_eq!(sheet.insert_rule("@import url(b.css);", 2), Ok(2));
    assert_eq!(sheet.insert_rule("@layer extra;", 8), Ok(8));
    assert!(sheet.layer_order.iter().any(|name| name == "extra"));
    assert_eq!(sheet.css_rules()[2], "@import url(\"b.css\");");
    assert_eq!(sheet.css_rules()[8], "@layer extra;");
    sheet.delete_rule(0).unwrap();
    assert_eq!(sheet.css_rules()[0], "@import url(\"a.css\") screen;");
    assert_eq!(sheet.css_rules().len(), 8);
    // A layer block is not a statement: its style rules list flat.
    assert_eq!(sheet.insert_rule("@layer blockish { c { color: green } }", 0), Ok(0));
    assert_eq!(sheet.css_rules()[0], "c { color: green; }");
    // A document's UA `@namespace` statements are UA-origin; its own are author.
    let doc = crate::html::parse_html("<style>@layer page;</style><p>x</p>");
    let origins: Vec<(String, bool)> = doc.stylesheet.statement_rules.iter()
        .map(|rule| (rule.css_text(), rule.author_origin)).collect();
    assert!(origins.contains(&("@layer page;".to_string(), true)), "{origins:?}");
    assert!(origins.iter().filter(|(text, _)| text.starts_with("@namespace")).all(|(_, author)| !author), "{origins:?}");
}
