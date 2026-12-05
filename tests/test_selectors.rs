// Ported from cpptests/test_selectors.cpp
//
// Scope: portable tests for CSS selector parsing, specificity, and matching.
//
// Skipped tests (reason noted per test):
//   - FirstChildMatch / LastChildMatch / OnlyChildMatch (C++ SimpleSelector form):
//     these used a manually-built C++ SimpleSelector struct; ported below using
//     load_html + matches_with_ancestors instead.

use webcore::css::{AttrOp, Combinator, SelectorPart, parse_selector};
use webcore::parse_html;
use webcore::types::CssLength;

#[test]
fn relational_subject_terms_keep_context_after_left_relation_matching() {
    let html = "<main class=owner><p class=before></p><section id=anchor><span class=badge></span></section><aside class=after></aside></main>";
    for doc in [parse_html(html), webcore::load_html(html, 400.0)] {
        let anchor = doc.get_element_by_id("anchor").unwrap();
        for (source, matches) in [
            (".owner #anchor:has(.badge)", true),
            (".owner > #anchor:has(.badge):has(span)", true),
            (".before + #anchor:has(+ .after)", true),
            (".before ~ #anchor:has(.badge)", true),
            (".owner > .before + #anchor:has(.badge)", true),
            (".owner:has(.badge) > #anchor:has(.badge)", true),
            (".owner #anchor:is(:has(.badge))", true),
            (".owner #anchor:where(:has(.badge))", true),
            (".owner #anchor:not(:has(.missing))", true),
            (".owner #anchor:has(.missing)", false),
            (".owner #anchor:has(.badge):has(.missing)", false),
            (".owner > #anchor:has(span:nth-child(1))", true),
            (".before + #anchor:has(span:nth-of-type(1))", true),
            (".missing #anchor:has(.badge)", false),
            (".missing > #anchor:has(.badge)", false),
            (".missing + #anchor:has(.badge)", false),
            (".missing ~ #anchor:has(.badge)", false),
            (".owner #anchor:has(.badge):focus", false),
        ] {
            let expected = if matches { vec![anchor] } else { vec![] };
            assert_eq!(doc.query_selector_all(source), expected, "{source}");
        }
    }
}

#[test]
fn deferred_relational_terms_apply_in_the_production_cascade() {
    let doc = webcore::load_html("<style>\
        .owner:has(.outside) > #anchor:has(.inside){color:green}\
        .owner:has(.inside) > #anchor:has(.outside){color:red}\
        .owner > .before + #anchor:has(.inside){background-color:blue}\
        .missing #anchor:has(.inside){color:red}\
        .owner #anchor:has(.inside):has(.missing){color:red}\
        .owner #anchor:has(.inside:nth-child(1)){border-top:3px solid black}\
        </style><main class=owner><span class=outside></span><p class=before></p>\
        <section id=anchor><span class=inside>Inside</span></section></main>", 400.0);
    let anchor = doc.get_node(doc.get_element_by_id("anchor").unwrap()).unwrap();
    assert_eq!(anchor.style.text.color, webcore::types::Color::rgb(0, 128, 0));
    assert_eq!(anchor.style.background.background_color, webcore::types::Color::rgb(0, 0, 255));
}

#[test]
fn filtered_nth_uses_shared_attribute_structural_and_complex_matching() {
    let doc = parse_html("<section class=row><p id=one class=pick data-on></p>Text<span id=two class=pick data-on></span><p id=excluded></p><label id=three data-on></label><p id=four class=pick data-on></p></section>");
    for (selector, expected) in [
        ("span:nth-child(2 of [data-on])", "two"),
        ("label:nth-last-child(2 of [data-on])", "three"),
        ("label:nth-child(2 of :not(.pick))", "three"),
        ("p:nth-child(2 of :nth-child(odd))", "excluded"),
        ("p:nth-child(2 of :nth-last-child(odd))", "excluded"),
        ("span:nth-last-child(2 of :nth-of-type(1))", "two"),
        ("p:nth-child(3 of .row > .pick)", "four"),
        ("p:nth-child(2 of .pick + *)", "excluded"),
        ("p:nth-last-child(1 of .pick ~ *)", "four"),
        ("span:nth-child(2 of :is([data-on],label))", "two"),
        ("p:nth-child(2 of :nth-child(2 of .pick,label),#excluded)", "excluded"),
    ] {
        assert!(parse_selector(selector).valid, "{selector}");
        assert_eq!(doc.query_selector_all(selector), vec![doc.get_element_by_id(expected).unwrap()], "{selector}");
    }
    let doc = webcore::load_html("<style>span:nth-child(2 of [data-on]){color:green}p:nth-child(2 of :nth-last-child(odd)){color:green}</style><section><p data-on></p><span id=two data-on>Second</span><p id=excluded>Third</p><label data-on></label><p data-on></p></section>", 400.0);
    for id in ["two", "excluded"] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.get_node(node).unwrap().style.text.color, webcore::types::Color::rgb(0, 128, 0), "{id}");
    }
}

#[test]
fn filtered_nth_keeps_live_control_state_and_ancestor_positions() {
    let mut doc = parse_html("<section><input id=first type=checkbox checked><input id=second type=checkbox><input id=third type=checkbox checked></section>");
    let first = doc.get_element_by_id("first").unwrap();
    let second = doc.get_element_by_id("second").unwrap();
    let third = doc.get_element_by_id("third").unwrap();
    assert_eq!(doc.query_selector_all("input:nth-child(2 of :checked)"), vec![third]);
    doc.set_checked(second, true);
    doc.set_checked(first, false);
    assert_eq!(doc.query_selector_all("input:nth-child(1 of :checked)"), vec![second]);
    assert_eq!(doc.query_selector_all("input:nth-last-child(1 of :checked)"), vec![third]);
    let html = "<style>section:nth-child(2 of [data-row]) > span{color:green}</style><main><section data-row><span></span></section>Text<section><span></span></section><section data-row><span id=target>Target</span></section></main>";
    let doc = webcore::load_html(html, 400.0);
    let target = doc.get_element_by_id("target").unwrap();
    assert_eq!(doc.query_selector_all("section:nth-child(2 of [data-row]) > span"), vec![target]);
    assert_eq!(doc.get_node(target).unwrap().style.text.color, webcore::types::Color::rgb(0, 128, 0));
}

#[test]
fn post_layout_queries_keep_logical_sibling_and_type_positions() {
    let html = "<section class=row><p id=one class=pick data-on>First</p>Text<span id=two class=pick data-on>Second</span><p id=excluded>Third</p><label id=three data-on>Fourth</label><p id=four class=pick data-on>Fifth</p></section>";
    let parsed = parse_html(html);
    let laid_out = webcore::load_html(html, 400.0);
    for selector in [
        ".row > *", "span:nth-child(2)", "label:nth-last-child(2)",
        "p:nth-of-type(2)", "p:nth-last-of-type(2)",
        "p + span", "span + p", "span ~ label", "label + p",
        "span:nth-child(2 of [data-on])", "label:nth-last-child(2 of [data-on])",
        "p:nth-child(2 of :nth-child(odd))", "p:nth-child(2 of .pick + *)",
    ] {
        let ids = |doc: &webcore::types::Document| doc.query_selector_all(selector).into_iter()
            .map(|id| doc.get_node(id).unwrap().attributes.get("id").cloned().unwrap_or_default())
            .collect::<Vec<_>>();
        assert_eq!(ids(&laid_out), ids(&parsed), "{selector}");
    }
}

#[test]
fn has_descendants_keep_structural_and_filtered_positions_after_layout() {
    let html = "<main id=anchor><section><p>First</p>Text<span data-on>Second</span><p data-on>Third</p></section></main>";
    for doc in [parse_html(html), webcore::load_html(html, 400.0)] {
        let anchor = doc.get_element_by_id("anchor").unwrap();
        for selector in ["main:has(span:nth-child(2))", "main:has(p:nth-of-type(2))",
            "main:has(> section > p:nth-last-child(1))",
            "main:has(p:nth-child(2 of [data-on]))", "main:has(span + p)"] {
            assert_eq!(doc.query_selector_all(selector), vec![anchor], "{selector}");
        }
        assert!(doc.query_selector_all("main:has(span:first-child)").is_empty());
    }
}

#[test]
fn has_sibling_chains_preserve_anchor_and_real_positions() {
    let html = "<section><p id=anchor></p>Text<div class=next><em id=nested>Nested</em></div><p class=after data-on>After</p><p class=last data-on>Last</p></section>";
    for doc in [parse_html(html), webcore::load_html(html, 400.0)] {
        let anchor = doc.get_element_by_id("anchor").unwrap();
        for selector in ["#anchor:has(+ .next)", "#anchor:has(+ .next > em)",
            "#anchor:has(+ .next + .after)", "#anchor:has(~ p:nth-child(4))",
            "#anchor:has(~ p:nth-last-child(1))", "#anchor:has(~ p:nth-child(2 of [data-on]))"] {
            assert_eq!(doc.query_selector_all(selector), vec![anchor], "{selector}");
        }
        for selector in ["#anchor:has(+ em)", "#anchor:has(~ em)",
            "#anchor:has(+ .after)", "#anchor:has(+ .next > strong)",
            "#anchor:has(~ p:first-child)", "#anchor:has(+ .next + .last)"] {
            assert!(doc.query_selector_all(selector).is_empty(), "{selector}");
        }
    }
    let doc = webcore::load_html("<style>#anchor:has(+ .next + .after){color:green}#anchor:has(+ em){color:red}</style><section><p id=anchor>Anchor</p><div class=next><em>Nested</em></div><p class=after>After</p></section>", 400.0);
    assert_eq!(doc.get_node(doc.get_element_by_id("anchor").unwrap()).unwrap().style.text.color,
        webcore::types::Color::rgb(0, 128, 0));
}

#[test]
fn ancestor_has_preserves_following_sibling_nodes() {
    let html = "<main><section class=card><em id=target>Target</em></section>Text<section class=card data-on><span></span></section><section class=last></section></main>";
    for doc in [parse_html(html), webcore::load_html(html, 400.0)] {
        let target = doc.get_element_by_id("target").unwrap();
        for selector in [".card:has(+ .card) > em", ".card:has(+ .card) em",
            ".card:has(~ .last) em", ".card:has(+ section:nth-child(2 of .card)) em",
            ".card:has(+ section:nth-child(2 of main > .card)) em"] {
            assert_eq!(doc.query_selector_all(selector), vec![target], "{selector}");
        }
        assert!(doc.query_selector_all(".card:has(+ .last) em").is_empty());
    }
    let doc = webcore::load_html("<style>.card:has(+ .card) > em{color:green}</style><main><section class=card><em id=target>Target</em></section><section class=card></section></main>", 400.0);
    assert_eq!(doc.get_node(doc.get_element_by_id("target").unwrap()).unwrap().style.text.color,
        webcore::types::Color::rgb(0, 128, 0));
}

#[test]
fn ancestor_has_forward_dependency_keeps_wrapped_and_descendant_matches() {
    let html = "<style>.card:is(:has(+ .next)) > em{color:green}.card:has(.a + .b) em{background-color:blue}</style><main><section class=card><span class=a></span>Text<span class=b></span><em id=target>Target</em></section>Text<section class=next></section><section class=last></section></main>";
    for doc in [parse_html(html), webcore::load_html(html, 400.0)] {
        let target = doc.get_element_by_id("target").unwrap();
        for relation in [" > em", " em"] {
            for anchor in [
                ".card:not(:not(:has(+ .next)))",
                ".card:is(.missing,:has(+ .next))",
                ".card:where(:has(~ .last))",
                ".card:nth-child(1 of :has(+ .next))",
                ".card:nth-last-child(2 of :where(:has(~ .last)))",
                ".card:has(.missing,+ .next)",
                ".card:has(> .missing,~ .last)",
                ".card:has(.a + .b)",
                ".card:not(:has(.b + .a))",
                ".card:where(:has(> .a + .b))",
            ] {
                let selector = format!("{anchor}{relation}");
                assert!(parse_selector(&selector).valid, "{selector}");
                assert_eq!(doc.query_selector_all(&selector), vec![target], "{selector}");
            }
            for anchor in [
                ".card:not(:has(+ .next))",
                ".card:is(:has(+ .last))",
                ".card:where(:has(~ .missing))",
                ".card:nth-child(1 of :has(+ .last))",
                ".card:nth-last-child(1 of :where(:has(~ .last)))",
                ".card:has(.missing,+ .last)",
                ".card:has(.b + .a)",
            ] {
                let selector = format!("{anchor}{relation}");
                assert!(parse_selector(&selector).valid, "{selector}");
                assert!(doc.query_selector_all(&selector).is_empty(), "{selector}");
            }
        }
    }
    let doc = webcore::load_html(html, 400.0);
    let target = doc.get_node(doc.get_element_by_id("target").unwrap()).unwrap();
    assert_eq!(target.style.text.color, webcore::types::Color::rgb(0, 128, 0));
    assert_eq!(target.style.background.background_color, webcore::types::Color::rgb(0, 0, 255));
}

#[test]
fn ancestor_has_forward_dependency_keeps_independent_cascade_matches() {
    let body = "<main><section class=card><span class=a></span>Text<span class=b></span><em id=target>Target</em></section>Text<section class=next></section><section class=last></section></main>";
    for relation in [" > em", " em"] {
        for (anchor, matches) in [
            (".card:not(:not(:has(+ .next)))", true),
            (".card:is(.missing,:has(+ .next))", true),
            (".card:where(:has(~ .last))", true),
            (".card:nth-child(1 of :has(+ .next))", true),
            (".card:nth-last-child(2 of :where(:has(~ .last)))", true),
            (".card:has(.missing,+ .next)", true),
            (".card:has(> .missing,~ .last)", true),
            (".card:has(.a + .b)", true),
            (".card:not(:has(.b + .a))", true),
            (".card:where(:has(> .a + .b))", true),
            (".card:not(:has(+ .next))", false),
            (".card:is(:has(+ .last))", false),
            (".card:where(:has(~ .missing))", false),
            (".card:nth-child(1 of :has(+ .last))", false),
            (".card:nth-last-child(1 of :where(:has(~ .last)))", false),
            (".card:has(.missing,+ .last)", false),
            (".card:has(.b + .a)", false),
        ] {
            let selector = format!("{anchor}{relation}");
            assert!(parse_selector(&selector).valid, "{selector}");
            let html = format!("<style>#target{{color:red}}{selector}{{color:green!important}}</style>{body}");
            let doc = webcore::load_html(&html, 400.0);
            let target = doc.get_node(doc.get_element_by_id("target").unwrap()).unwrap();
            let expected = if matches {
                webcore::types::Color::rgb(0, 128, 0)
            } else {
                webcore::types::Color::rgb(255, 0, 0)
            };
            assert_eq!(target.style.text.color, expected, "{selector}");
        }
    }
}

#[test]
fn container_rules_use_element_only_filtered_sibling_positions() {
    let doc = webcore::load_html("<style>main{container-type:inline-size}@container (min-width:1px){span:nth-child(2 of [data-on]){color:green}label:nth-last-child(2 of [data-on]){color:green}}</style><main><section><p data-on></p>Text<span id=two data-on>Second</span><p></p><label id=three data-on>Third</label><p data-on></p></section></main>", 400.0);
    for id in ["two", "three"] {
        let node = doc.get_element_by_id(id).unwrap();
        let parent = doc.get_node(doc.parent_node(node)).unwrap();
        assert!(doc.stylesheet.has_sibling_sensitive_rules);
        assert_eq!(doc.get_node(node).unwrap().style.text.color, webcore::types::Color::rgb(0, 128, 0), "{id}: siblings {:?}",
            parent.children.iter().map(|child| (&child.tag, child.node_id)).collect::<Vec<_>>());
    }
}

#[test]
fn filtered_nth_compiles_real_selector_lists_once() {
    let doc = parse_html("<section><p id=one class=pick></p><span id=two class=pick></span><p id=excluded></p><label id=three></label><p id=four class=pick></p></section>");
    for (source, expected) in [
        ("span:nth-child(2 of .pick,label)", "two"),
        ("label:nth-last-child(2 of .pick,label)", "three"),
        ("p:nth-child(4 of .pick,label)", "four"),
    ] {
        let selector = parse_selector(source);
        assert!(selector.valid, "{source}");
        assert!(selector.parts.iter().any(|part| matches!(part,
            SelectorPart::NthFiltered { selectors, .. } if selectors.len() == 2)));
        let found = doc.query_selector_all(source);
        assert_eq!(found, vec![doc.get_element_by_id(expected).unwrap()], "{source}");
        let serialized = webcore::html::serializer::serialize_selector(&selector);
        assert_eq!(doc.query_selector_all(&serialized), found, "{serialized}");
        assert_eq!(parse_selector(&serialized).specificity(), selector.specificity());
    }
    for source in ["p:nth-child(2 of .pick,)", "p:nth-child(2 of ,label)",
        "p:nth-child(2 of .pick,:unknown)", "p:nth-child(2 of ::before)"] {
        assert!(!parse_selector(source).valid, "{source}");
    }
    let doc = webcore::load_html("<style>span:nth-child(2 of .pick,label){color:green}</style><section><p class=pick></p><span id=two class=pick>Second</span><label></label></section>", 400.0);
    let node = doc.get_element_by_id("two").unwrap();
    assert_eq!(doc.get_node(node).unwrap().style.text.color, webcore::types::Color::rgb(0, 128, 0));
    let hovered = parse_selector("p:nth-child(1 of :hover,.pick)");
    assert!(hovered.has_hover);
    assert!(!hovered.is_simple);
    let negated = parse_selector("p:nth-last-child(1 of :not(:hover),.pick)");
    assert!(negated.has_negated_hover);
    let mut sheet = webcore::css::Stylesheet::default();
    sheet.parse_and_add_author("p:nth-child(1 of :hover,.pick){color:green}");
    sheet.rebuild_index();
    assert!(sheet.has_sibling_sensitive_rules);
}

#[test]
fn selector_lists_preserve_escaped_commas_and_string_brackets() {
    let doc = parse_html("<section><p id=comma class='a,b'></p><p id=bracket data-label=']'></p><p id=plain class=plain></p></section>");
    for selector in [r":is(.a\,b,.plain)", r":where(.a\,b,.plain)"] {
        let parsed = parse_selector(selector);
        assert!(parsed.valid, "{selector}");
        assert_eq!(doc.query_selector_all(selector).len(), 2, "{selector}");
    }
    let selector = r#":is([data-label="]"],.plain)"#;
    assert!(parse_selector(selector).valid);
    assert_eq!(doc.query_selector_all(selector).len(), 2);
    let doc = webcore::load_html(r#"<style>.a\,b, [data-label="]"], .plain { color: green; }</style><section><p id=comma class='a,b'></p><p id=bracket data-label=']'></p><p id=plain class=plain></p></section>"#, 400.0);
    for id in ["comma", "bracket", "plain"] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.get_node(node).unwrap().style.text.color, webcore::types::Color::rgb(0, 128, 0), "{id}");
    }
}

#[test]
fn nth_specificity_includes_filter_not_only_matching_branch() {
    for (selector, specificity) in [
        ("li:nth-child(2 of .pick)", 21),
        ("li:nth-last-child(2 of #pick)", 111),
        ("li:nth-child(2 of :is(.pick,#absent))", 111),
        ("li:nth-child(2 of :where(#pick))", 11),
        (r"li:nth-child(2 \6f f .pick)", 21),
    ] {
        let parsed = parse_selector(selector);
        assert!(parsed.valid, "{selector}");
        assert_eq!(parsed.specificity(), specificity, "{selector}");
    }
}

#[test]
fn filtered_nth_specificity_controls_the_real_cascade() {
    for (filter, expected) in [
        (".pick", webcore::types::Color::rgb(0, 128, 0)),
        (":is(.pick,#absent)", webcore::types::Color::rgb(0, 128, 0)),
        (":where(.pick)", webcore::types::Color::rgb(255, 0, 0)),
    ] {
        let doc = webcore::load_html(&format!("<style>p:nth-child(1 of {filter}){{color:green}}.pick.pick{{color:red}}</style><section><p id=target class=pick>Target</p></section>"), 400.0);
        let id = doc.get_element_by_id("target").unwrap();
        assert_eq!(doc.get_node(id).unwrap().style.text.color, expected, "{filter}");
    }
}

#[test]
fn nth_formula_validation_preserves_token_boundaries() {
    for formula in ["odd", "EVEN", "2N+1", "+n - 2", "-n- 3", "2n - 1", r"2\6e +1", r"\6e + 2"] {
        assert!(parse_selector(&format!("p:nth-child({formula})")).valid, "{formula}");
    }
    for formula in ["2 n", "+ n", "+ 2n", "2n + -1", "2n bogus", "2n+", "2.0n", "2e0n", "n 2", "n--2", "n- +2"] {
        assert!(!parse_selector(&format!("p:nth-child({formula})")).valid, "{formula}");
        let css = format!("@supports selector(p:nth-child({formula})) {{ p {{ color: red; }} }}");
        assert!(webcore::css::parse_stylesheet(&css).unwrap_or_default().is_empty(), "{formula}");
    }
    assert!(!parse_selector("p:nth-of-type(2 of .pick)").valid);
    for selector in ["p:nth-child", "p:nth-last-child", "p:nth-of-type", "p:nth-last-of-type"] {
        assert!(!parse_selector(selector).valid, "{selector}");
    }
    let css = "@supports selector(p:nth-child(2 of :is(p,:unknown))) { p { color: red; } }";
    assert!(webcore::css::parse_stylesheet(css).unwrap_or_default().is_empty());
}

#[test]
fn nth_formula_matching_handles_escapes_signs_and_large_offsets() {
    let doc = parse_html("<section><p></p><p></p><p></p><p></p><p></p></section>");
    for (formula, count) in [
        ("ODD", 3), ("2N + 1", 3), ("-n + 3", 3), ("n- 3", 5),
        (r"2\6e +1", 3), (r"\6e - 2", 5), ("0n+2", 1),
        ("2147483648n-2147483646", 1), ("-9223372036854775808n+3", 1),
    ] {
        assert_eq!(doc.query_selector_all(&format!("p:nth-child({formula})")).len(), count, "{formula}");
    }
}

#[test]
fn compiled_nth_variants_keep_positions_and_cssom_roundtrips() {
    let doc = parse_html("<section><p id=one></p>Text<p id=two></p><label id=label></label><p id=three></p><span id=last></span></section>");
    for (source, expected) in [
        ("p:nth-child(2)", "two"),
        ("p:nth-last-child(2)", "three"),
        ("p:nth-of-type(2)", "two"),
        ("p:nth-last-of-type(2)", "two"),
        ("p:nth-last-of-type(2) + label", "label"),
        ("p:nth-last-child(4) + label", "label"),
        ("p:nth-of-type(2) ~ span", "last"),
        ("p:nth-last-of-type(1) + span", "last"),
    ] {
        let parsed = parse_selector(source);
        assert!(parsed.valid, "{source}");
        assert!(parsed.parts.iter().any(|part| matches!(part, SelectorPart::Nth { .. })), "{source}");
        assert!(!parsed.is_simple, "{source}");
        let result = doc.query_selector_all(source);
        assert_eq!(result, vec![doc.get_element_by_id(expected).unwrap()], "{source}");
        let serialized = webcore::html::serializer::serialize_selector(&parsed);
        assert_eq!(doc.query_selector_all(&serialized), result, "{serialized}");
        assert_eq!(parse_selector(&serialized).specificity(), parsed.specificity());
    }
    let doc = webcore::load_html("<style>p:nth-last-of-type(2) + label { color: green; } p:nth-last-of-type(1) + span { color: green; }</style><section><p></p><p></p><label id=label></label><p></p><span id=last></span></section>", 400.0);
    for id in ["label", "last"] {
        let node = doc.get_element_by_id(id).unwrap();
        assert_eq!(doc.get_node(node).unwrap().style.text.color, webcore::types::Color::rgb(0, 128, 0), "{id}");
    }
}

#[test]
fn compiled_nth_keeps_nested_sibling_invalidation_metadata() {
    for selector in [
        "p:nth-child(2)", "p:nth-last-child(2)", "p:nth-of-type(2)",
        "p:nth-last-of-type(2)", "p:is(:nth-child(2))",
        "p:where(:nth-of-type(2))", "p:not(:nth-last-child(2))",
        "section:has(p:nth-child(2))",
    ] {
        let mut sheet = webcore::css::Stylesheet::default();
        sheet.parse_and_add_author(&format!("{selector} {{ color: green; }}"));
        sheet.rebuild_index();
        assert!(sheet.has_sibling_sensitive_rules, "{selector}");
    }
}

#[test]
fn nth_filtered_keyword_is_decoded_without_merging_selector_tokens() {
    let doc = parse_html("<section><p class='pick'></p><p></p><p class='pick'></p><p class='pick'></p></section>");
    for selector in [
        r"p:nth-child(2 \6f f .pick)",
        r"p:nth-last-child(2 o\66 .pick)",
        "p:nth-child(2 OF.pick)",
    ] {
        assert!(parse_selector(selector).valid, "{selector}");
        assert_eq!(doc.query_selector_all(selector).len(), 1, "{selector}");
    }
    for selector in ["p:nth-child(2 .of)", "p:nth-child(2 of)", "p:nth-child(2 of .pick[)"] {
        assert!(!parse_selector(selector).valid, "{selector}");
    }
}

// ─── Helper: find a box in the tree matching a predicate ─────────────────────

fn find_box<'a, F>(root: &'a webcore::WebCore, pred: &F) -> Option<&'a webcore::WebCore>
where
    F: Fn(&webcore::WebCore) -> bool,
{
    if pred(root) {
        return Some(root);
    }
    for child in &root.children {
        if let Some(b) = find_box(child, pred) {
            return Some(b);
        }
    }
    None
}

// ─── Helper: build an AncestorInfo for a box ─────────────────────────────────

fn ancestor_info(
    b: &webcore::WebCore,
    child_index: usize,
    sibling_count: usize,
) -> webcore::css::AncestorInfo {
    webcore::css::AncestorInfo {
        tag: b.tag.clone(),
        namespaces: b.namespaces.clone(),
        attributes: b.attributes.clone().into(),
        child_index,
        sibling_count,
        type_child_index: child_index,
        type_sibling_count: sibling_count,
        node_id: b.node_id,
        auto_direction: None,
        siblings: Default::default(),
        prev_siblings: Vec::new().into(),
        shadow_host: false,
        focus_host: false,
    }
}

// ============================================================
// Basic Selector Matching  (TagMatch, ClassMatch, IdMatch, etc.)
// ============================================================

#[test]
fn tag_match() {
    let doc = parse_html("<html><body><p id=\"target\">text</p></body></html>");
    let p = find_box(&doc.root, &|b| b.tag == "p").expect("p should exist");
    assert!(
        parse_selector("p").matches_box(p),
        "p selector should match <p>"
    );
    assert!(
        !parse_selector("div").matches_box(p),
        "div selector should not match <p>"
    );
}

#[test]
fn class_match() {
    let doc = parse_html("<html><body><div class=\"foo bar\">text</div></body></html>");
    let div = find_box(&doc.root, &|b| {
        b.tag == "div" && b.attributes.contains_key("class")
    })
    .expect("div.foo.bar should exist");
    assert!(parse_selector(".foo").matches_box(div), ".foo should match");
    assert!(parse_selector(".bar").matches_box(div), ".bar should match");
    assert!(
        !parse_selector(".baz").matches_box(div),
        ".baz should not match"
    );
}

#[test]
fn id_match() {
    let doc = parse_html("<html><body><div id=\"main\">text</div></body></html>");
    let div = find_box(&doc.root, &|b| {
        b.attributes.get("id").map(|v| v == "main").unwrap_or(false)
    })
    .expect("div#main should exist");
    assert!(
        parse_selector("#main").matches_box(div),
        "#main should match"
    );
    assert!(
        !parse_selector("#other").matches_box(div),
        "#other should not match"
    );
}

#[test]
fn tag_and_class_combined() {
    let doc = parse_html("<html><body><p class=\"intro\">text</p></body></html>");
    let p = find_box(&doc.root, &|b| b.tag == "p").expect("p should exist");
    assert!(
        parse_selector("p.intro").matches_box(p),
        "p.intro should match"
    );
    assert!(
        !parse_selector("div.intro").matches_box(p),
        "div.intro should not match <p>"
    );
}

#[test]
fn tag_and_id_combined() {
    let doc = parse_html("<html><body><div id=\"header\">text</div></body></html>");
    let div = find_box(&doc.root, &|b| {
        b.tag == "div"
            && b.attributes
                .get("id")
                .map(|v| v == "header")
                .unwrap_or(false)
    })
    .expect("div#header should exist");
    assert!(
        parse_selector("div#header").matches_box(div),
        "div#header should match"
    );
    assert!(
        !parse_selector("p#header").matches_box(div),
        "p#header should not match div"
    );
}

#[test]
fn universal_selector() {
    let doc = parse_html("<html><body><span>text</span></body></html>");
    let span = find_box(&doc.root, &|b| b.tag == "span").expect("span should exist");
    assert!(
        parse_selector("*").matches_box(span),
        "* should match any element"
    );
}

#[test]
fn adjacent_sibling_then_child_first_child_applies() {
    let doc = parse_html(
        r#"
        <style>
          #root > .site-header-wrapper + main > :first-child { padding-top: 120px; }
        </style>
        <div id="root">
          <div class="site-header-wrapper"></div>
          <main>
            <section id="hero"></section>
            <section></section>
          </main>
        </div>
        "#,
    );
    let hero = find_box(&doc.root, &|b| {
        b.attributes.get("id").is_some_and(|id| id == "hero")
    })
    .expect("hero section");
    assert_eq!(hero.style.spacing.padding_top, CssLength::Px(120.0));
}

#[test]
fn multiple_class_selector() {
    let doc = parse_html("<html><body><div class=\"foo bar baz\">text</div></body></html>");
    let div = find_box(&doc.root, &|b| {
        b.tag == "div" && b.attributes.contains_key("class")
    })
    .expect("div.foo.bar.baz should exist");
    assert!(
        parse_selector(".foo.bar").matches_box(div),
        ".foo.bar should match"
    );
    assert!(
        parse_selector(".foo.baz").matches_box(div),
        ".foo.baz should match"
    );
    assert!(
        !parse_selector(".foo.missing").matches_box(div),
        ".foo.missing should not match"
    );
}

// ============================================================
// Combinator Matching
// ============================================================

#[test]
fn descendant_match() {
    // <div><p>…</p></div> — "div p" should match the p
    let doc = parse_html("<html><body><div><p id=\"inner\">text</p></div></body></html>");
    let p = find_box(&doc.root, &|b| b.tag == "p").expect("p should exist");
    // Build ancestor chain: html > body > div > p
    // We need the div ancestor
    let div = find_box(&doc.root, &|b| b.tag == "div").expect("div should exist");

    let ancestors = vec![
        ancestor_info(&doc.root, 0, 1), // html (child 0 of root sentinel)
        // body
        {
            let body = find_box(&doc.root, &|b| b.tag == "body").expect("body");
            ancestor_info(body, 0, 1)
        },
        ancestor_info(div, 0, 1), // div
    ];

    assert!(
        parse_selector("div p").matches_with_ancestors(p, 0, 1, &ancestors),
        "div p should match p inside div"
    );
    assert!(
        !parse_selector("span p").matches_with_ancestors(p, 0, 1, &ancestors),
        "span p should not match p inside div"
    );
}

#[test]
fn child_match() {
    // <div><p>…</p></div> — "div>p" (child combinator) should match the p.
    // Note: the parser requires no spaces around ">" for correct parse when used
    // in matching context — "div > p" inserts a trailing Descendant combinator
    // after the ">", so we use "div>p" here for the matching assertion.
    let doc = parse_html("<html><body><div><p>text</p></div></body></html>");
    let div = find_box(&doc.root, &|b| b.tag == "div").expect("div should exist");
    let p = find_box(&doc.root, &|b| b.tag == "p").expect("p should exist");

    let body = find_box(&doc.root, &|b| b.tag == "body").expect("body");
    let ancestors = vec![
        ancestor_info(&doc.root, 0, 1),
        ancestor_info(body, 0, 1),
        ancestor_info(div, 0, 1),
    ];

    assert!(
        parse_selector("div>p").matches_with_ancestors(p, 0, 1, &ancestors),
        "div>p should match direct child p of div"
    );
}

#[test]
fn deep_descendant_match() {
    // <div><section><p>…</p></section></div>
    let doc = parse_html("<html><body><div><section><p>text</p></section></div></body></html>");
    let div = find_box(&doc.root, &|b| b.tag == "div").expect("div");
    let section = find_box(&doc.root, &|b| b.tag == "section").expect("section");
    let p = find_box(&doc.root, &|b| b.tag == "p").expect("p");
    let body = find_box(&doc.root, &|b| b.tag == "body").expect("body");

    let ancestors = vec![
        ancestor_info(&doc.root, 0, 1),
        ancestor_info(body, 0, 1),
        ancestor_info(div, 0, 1),
        ancestor_info(section, 0, 1),
    ];

    // "div p" — descendant — should match
    assert!(
        parse_selector("div p").matches_with_ancestors(p, 0, 1, &ancestors),
        "div p should match p nested inside div > section"
    );

    // "div>p" — direct child — should NOT match (p's parent is section, not div).
    // Uses no-space form since "div > p" with spaces generates an extra Descendant
    // combinator in the parser (parser quirk), breaking child combinator matching.
    assert!(
        !parse_selector("div>p").matches_with_ancestors(p, 0, 1, &ancestors),
        "div>p should not match p that is a grandchild of div"
    );

    // "section>p" — direct child — should match
    assert!(
        parse_selector("section>p").matches_with_ancestors(p, 0, 1, &ancestors),
        "section>p should match p as direct child of section"
    );
}

// ============================================================
// Attribute Selector Parsing
// ============================================================

#[test]
fn attr_exists() {
    let sel = parse_selector("[href]");
    let found = sel.parts.iter().any(|p| {
        matches!(
            p,
            SelectorPart::Attribute {
                op: AttrOp::Exists,
                ..
            }
        )
    });
    assert!(
        found,
        "[href] should produce an Attribute {{ op: Exists }} part"
    );
}

#[test]
fn attr_equals() {
    let sel = parse_selector("[dir=\"rtl\"]");
    let found = sel.parts.iter().any(
        |p| matches!(p, SelectorPart::Attribute { op: AttrOp::Eq, value, .. } if value == "rtl"),
    );
    assert!(
        found,
        "[dir=\"rtl\"] should produce Attribute {{ op: Eq, value: \"rtl\" }}"
    );
}

#[test]
fn attr_prefix() {
    let sel = parse_selector("[class^=\"btn\"]");
    let found = sel.parts.iter().any(|p| {
        matches!(
            p,
            SelectorPart::Attribute {
                op: AttrOp::StartsWith,
                ..
            }
        )
    });
    assert!(
        found,
        "[class^=\"btn\"] should produce Attribute {{ op: StartsWith }}"
    );
}

#[test]
fn attr_suffix() {
    let sel = parse_selector("[src$=\".png\"]");
    let found = sel.parts.iter().any(|p| {
        matches!(
            p,
            SelectorPart::Attribute {
                op: AttrOp::EndsWith,
                ..
            }
        )
    });
    assert!(
        found,
        "[src$=\".png\"] should produce Attribute {{ op: EndsWith }}"
    );
}

#[test]
fn attr_substring() {
    let sel = parse_selector("[class*=\"mid\"]");
    let found = sel.parts.iter().any(|p| {
        matches!(
            p,
            SelectorPart::Attribute {
                op: AttrOp::Contains,
                ..
            }
        )
    });
    assert!(
        found,
        "[class*=\"mid\"] should produce Attribute {{ op: Contains }}"
    );
}

#[test]
fn attr_with_tag() {
    // "a[href]" — must have a Tag("a") part AND an Attribute { op: Exists } part
    let sel = parse_selector("a[href]");
    let has_tag = sel
        .parts
        .iter()
        .any(|p| matches!(p, SelectorPart::Tag(t) if t == "a"));
    let has_attr = sel.parts.iter().any(|p| {
        matches!(
            p,
            SelectorPart::Attribute {
                op: AttrOp::Exists,
                ..
            }
        )
    });
    assert!(has_tag, "a[href] should contain Tag(\"a\")");
    assert!(has_attr, "a[href] should contain an Attribute part");
}

// ============================================================
// Structural Pseudo-Class Parsing
// ============================================================

#[test]
fn first_child_parsing() {
    let sel = parse_selector("p:first-child");
    let found = sel
        .parts
        .iter()
        .any(|p| matches!(p, SelectorPart::PseudoClass(name) if name == "first-child"));
    assert!(
        found,
        "p:first-child should store PseudoClass(\"first-child\")"
    );
}

#[test]
fn last_child_parsing() {
    let sel = parse_selector("p:last-child");
    let found = sel
        .parts
        .iter()
        .any(|p| matches!(p, SelectorPart::PseudoClass(name) if name == "last-child"));
    assert!(
        found,
        "p:last-child should store PseudoClass(\"last-child\")"
    );
}

#[test]
fn nth_child_parsing_coefficients() {
    let sel = parse_selector("li:nth-child(2n+1)");
    let found = sel
        .parts
        .iter()
        .any(|p| matches!(p, SelectorPart::Nth { a: 2, b: 1, from_end: false, of_type: false }));
    assert!(found);
}

#[test]
fn nth_child_odd_coefficients() {
    let sel = parse_selector("li:nth-child(odd)");
    let found = sel
        .parts
        .iter()
        .any(|p| matches!(p, SelectorPart::Nth { a: 2, b: 1, from_end: false, of_type: false }));
    assert!(found);
}

#[test]
fn nth_child_even_coefficients() {
    let sel = parse_selector("li:nth-child(even)");
    let found = sel
        .parts
        .iter()
        .any(|p| matches!(p, SelectorPart::Nth { a: 2, b: 0, from_end: false, of_type: false }));
    assert!(found);
}

#[test]
fn nth_child_simple_number_coefficients() {
    let sel = parse_selector("li:nth-child(3)");
    let found = sel
        .parts
        .iter()
        .any(|p| matches!(p, SelectorPart::Nth { a: 0, b: 3, from_end: false, of_type: false }));
    assert!(found);
}

#[test]
fn only_child_parsing() {
    let sel = parse_selector("p:only-child");
    let found = sel
        .parts
        .iter()
        .any(|p| matches!(p, SelectorPart::PseudoClass(name) if name == "only-child"));
    assert!(
        found,
        "p:only-child should store PseudoClass(\"only-child\")"
    );
}

#[test]
fn empty_parsing() {
    let sel = parse_selector("div:empty");
    let found = sel
        .parts
        .iter()
        .any(|p| matches!(p, SelectorPart::PseudoClass(name) if name == "empty"));
    assert!(found, "div:empty should store PseudoClass(\"empty\")");
}

// ============================================================
// Structural Pseudo-Class Matching  (using matches_with_ancestors)
// ============================================================

#[test]
fn first_child_match() {
    // <ul><li>first</li><li>second</li></ul>
    // li:first-child should match the first li but not the second.
    let sel = parse_selector("li:first-child");
    let doc = parse_html("<html><body><ul><li>first</li><li>second</li></ul></body></html>");
    let ul = find_box(&doc.root, &|b| b.tag == "ul").expect("ul");
    let body = find_box(&doc.root, &|b| b.tag == "body").expect("body");

    // Ancestors for any li: html > body > ul
    let base_ancestors = vec![
        ancestor_info(&doc.root, 0, 1),
        ancestor_info(body, 0, 1),
        ancestor_info(ul, 0, 1),
    ];

    // First li: child_index=0, sibling_count=2
    let li_first = ul
        .children
        .iter()
        .find(|b| b.tag == "li")
        .expect("first li");
    assert!(
        sel.matches_with_ancestors(li_first, 0, 2, &base_ancestors),
        "li:first-child should match the first li (child_index=0)"
    );

    // Second li: child_index=1
    let li_second = ul
        .children
        .iter()
        .filter(|b| b.tag == "li")
        .nth(1)
        .expect("second li");
    assert!(
        !sel.matches_with_ancestors(li_second, 1, 2, &base_ancestors),
        "li:first-child should not match the second li (child_index=1)"
    );
}

#[test]
fn last_child_match() {
    // li:last-child should match the last li but not the first.
    let sel = parse_selector("li:last-child");
    let doc = parse_html("<html><body><ul><li>first</li><li>second</li></ul></body></html>");
    let ul = find_box(&doc.root, &|b| b.tag == "ul").expect("ul");
    let body = find_box(&doc.root, &|b| b.tag == "body").expect("body");

    let base_ancestors = vec![
        ancestor_info(&doc.root, 0, 1),
        ancestor_info(body, 0, 1),
        ancestor_info(ul, 0, 1),
    ];

    let li_first = ul
        .children
        .iter()
        .find(|b| b.tag == "li")
        .expect("first li");
    let li_second = ul
        .children
        .iter()
        .filter(|b| b.tag == "li")
        .nth(1)
        .expect("second li");

    assert!(
        !sel.matches_with_ancestors(li_first, 0, 2, &base_ancestors),
        "li:last-child should not match the first li"
    );
    assert!(
        sel.matches_with_ancestors(li_second, 1, 2, &base_ancestors),
        "li:last-child should match the second li (child_index=1, sibling_count=2)"
    );
}

#[test]
fn only_child_match() {
    // p:only-child — a <p> that is the sole child of <div> should match.
    let sel = parse_selector("p:only-child");
    let doc = parse_html(
        "<html><body><div id=\"one\"><p>solo</p></div>\
         <div id=\"two\"><p>first</p><p>second</p></div></body></html>",
    );
    let body = find_box(&doc.root, &|b| b.tag == "body").expect("body");

    // div#one — its <p> is the only child
    let div_one = find_box(&doc.root, &|b| {
        b.tag == "div" && b.attributes.get("id").map(|v| v == "one").unwrap_or(false)
    })
    .expect("div#one");

    let ancestors_one = vec![
        ancestor_info(&doc.root, 0, 1),
        ancestor_info(body, 0, 2),
        ancestor_info(div_one, 0, 2),
    ];
    let p_solo = div_one
        .children
        .iter()
        .find(|b| b.tag == "p")
        .expect("solo p");
    assert!(
        sel.matches_with_ancestors(p_solo, 0, 1, &ancestors_one),
        "p:only-child should match when p is the sole child"
    );

    // div#two — its first <p> has a sibling, so it's NOT only-child
    let div_two = find_box(&doc.root, &|b| {
        b.tag == "div" && b.attributes.get("id").map(|v| v == "two").unwrap_or(false)
    })
    .expect("div#two");

    let ancestors_two = vec![
        ancestor_info(&doc.root, 0, 1),
        ancestor_info(body, 1, 2),
        ancestor_info(div_two, 0, 2),
    ];
    let p_first_of_two = div_two
        .children
        .iter()
        .find(|b| b.tag == "p")
        .expect("first p of two");
    assert!(
        !sel.matches_with_ancestors(p_first_of_two, 0, 2, &ancestors_two),
        "p:only-child should NOT match when p has a sibling"
    );
}

// ============================================================
// Specificity Tests
// ============================================================

#[test]
fn specificity_tag_only() {
    // "p" → elements=1 → 1
    assert_eq!(parse_selector("p").specificity(), 1);
}

#[test]
fn specificity_class_only() {
    // ".foo" → classes=1 → 10
    assert_eq!(parse_selector(".foo").specificity(), 10);
}

#[test]
fn specificity_id_only() {
    // "#main" → ids=1 → 100
    assert_eq!(parse_selector("#main").specificity(), 100);
}

#[test]
fn specificity_tag_and_class() {
    // "p.intro" → tag=1, class=1 → 11
    assert_eq!(parse_selector("p.intro").specificity(), 11);
}

#[test]
fn specificity_tag_and_id() {
    // "div#header" → tag=1, id=1 → 101
    assert_eq!(parse_selector("div#header").specificity(), 101);
}

#[test]
fn specificity_universal() {
    // "*" → 0
    assert_eq!(parse_selector("*").specificity(), 0);
}

#[test]
fn specificity_multiple_classes() {
    // ".foo.bar" → 2 classes → 20
    assert_eq!(parse_selector(".foo.bar").specificity(), 20);
}

#[test]
fn specificity_descendant_combinator() {
    // "div p" → tag(div)=1 + tag(p)=1 → 2
    assert_eq!(parse_selector("div p").specificity(), 2);
}

#[test]
fn specificity_child_combinator() {
    // "div > p" → tag(div)=1 + tag(p)=1 → 2
    assert_eq!(parse_selector("div > p").specificity(), 2);
}

#[test]
fn specificity_id_beats_class() {
    let id_spec = parse_selector("#main").specificity();
    let class_spec = parse_selector(".container").specificity();
    assert!(
        id_spec > class_spec,
        "#main ({}) should have higher specificity than .container ({})",
        id_spec,
        class_spec
    );
}

#[test]
fn specificity_class_beats_tag() {
    let class_spec = parse_selector(".container").specificity();
    let tag_spec = parse_selector("div").specificity();
    assert!(
        class_spec > tag_spec,
        ".container ({}) should have higher specificity than div ({})",
        class_spec,
        tag_spec
    );
}

#[test]
fn specificity_attribute_selector() {
    // "[href]" → attribute counts as class-level → 10
    assert_eq!(parse_selector("[href]").specificity(), 10);
}

#[test]
fn specificity_tag_plus_attribute() {
    // "a[href]" → tag=1, attr=10 → 11
    assert_eq!(parse_selector("a[href]").specificity(), 11);
}

#[test]
fn specificity_pseudo_class() {
    // "p:first-child" → tag=1, pseudo-class=10 → 11
    assert_eq!(parse_selector("p:first-child").specificity(), 11);
}

#[test]
fn specificity_nth_child() {
    // "li:nth-child(2n+1)" → tag=1, pseudo-class=10 → 11
    assert_eq!(parse_selector("li:nth-child(2n+1)").specificity(), 11);
}

// ============================================================
// Attribute Selector Matching
// ============================================================

#[test]
fn attr_exists_matching() {
    let doc = parse_html("<html><body><a href=\"http://example.com\">link</a></body></html>");
    let a = find_box(&doc.root, &|b| b.tag == "a").expect("a should exist");
    assert!(
        parse_selector("[href]").matches_box(a),
        "[href] should match <a href=...>"
    );
    assert!(
        !parse_selector("[src]").matches_box(a),
        "[src] should not match <a> without src attribute"
    );
}

#[test]
fn attr_equals_matching() {
    let doc = parse_html("<html><body><div dir=\"rtl\">text</div></body></html>");
    let div = find_box(&doc.root, &|b| b.tag == "div").expect("div should exist");
    assert!(
        parse_selector("[dir=\"rtl\"]").matches_box(div),
        "[dir=\"rtl\"] should match div[dir=rtl]"
    );
    assert!(
        !parse_selector("[dir=\"ltr\"]").matches_box(div),
        "[dir=\"ltr\"] should not match div[dir=rtl]"
    );
}

#[test]
fn attr_starts_with_matching() {
    let doc = parse_html("<html><body><button class=\"btn-primary\">OK</button></body></html>");
    let btn = find_box(&doc.root, &|b| b.tag == "button").expect("button should exist");
    assert!(
        parse_selector("[class^=\"btn\"]").matches_box(btn),
        "[class^=\"btn\"] should match class starting with btn"
    );
    assert!(
        !parse_selector("[class^=\"icon\"]").matches_box(btn),
        "[class^=\"icon\"] should not match class not starting with icon"
    );
}

#[test]
fn attr_ends_with_matching() {
    let doc = parse_html("<html><body><img src=\"photo.png\"/></body></html>");
    let img = find_box(&doc.root, &|b| b.tag == "img").expect("img should exist");
    assert!(
        parse_selector("[src$=\".png\"]").matches_box(img),
        "[src$=\".png\"] should match src ending with .png"
    );
    assert!(
        !parse_selector("[src$=\".jpg\"]").matches_box(img),
        "[src$=\".jpg\"] should not match src ending with .png"
    );
}

#[test]
fn attr_contains_matching() {
    let doc = parse_html("<html><body><div class=\"left-middle-right\">text</div></body></html>");
    let div = find_box(&doc.root, &|b| b.tag == "div").expect("div should exist");
    assert!(
        parse_selector("[class*=\"mid\"]").matches_box(div),
        "[class*=\"mid\"] should match class containing mid"
    );
    assert!(
        !parse_selector("[class*=\"top\"]").matches_box(div),
        "[class*=\"top\"] should not match class not containing top"
    );
}

// ============================================================
// Combinator Parsing (structural, no matching needed)
// ============================================================

#[test]
fn descendant_combinator_parsed() {
    let sel = parse_selector("div p");
    assert!(
        sel.parts
            .iter()
            .any(|p| matches!(p, SelectorPart::Combinator(Combinator::Descendant))),
        "\"div p\" should contain a Descendant combinator"
    );
}

#[test]
fn child_combinator_parsed() {
    let sel = parse_selector("div > p");
    assert!(
        sel.parts
            .iter()
            .any(|p| matches!(p, SelectorPart::Combinator(Combinator::Child))),
        "\"div > p\" should contain a Child combinator"
    );
}

#[test]
fn adjacent_sibling_combinator_parsed() {
    let sel = parse_selector("h1 + p");
    assert!(
        sel.parts
            .iter()
            .any(|p| matches!(p, SelectorPart::Combinator(Combinator::AdjacentSibling))),
        "\"h1 + p\" should contain an AdjacentSibling combinator"
    );
}

#[test]
fn general_sibling_combinator_parsed() {
    let sel = parse_selector("h1 ~ p");
    assert!(
        sel.parts
            .iter()
            .any(|p| matches!(p, SelectorPart::Combinator(Combinator::GeneralSibling))),
        "\"h1 ~ p\" should contain a GeneralSibling combinator"
    );
}

// ============================================================
// Child Combinator: Cascade Application Tests
// These verify that child-combinator rules actually apply via
// the full cascade (load_html), not just selector matching.
// ============================================================

use webcore::load_html;
use webcore::types::{Color, Float, FontWeight};

fn find_by_id<'a>(root: &'a webcore::WebCore, id: &str) -> Option<&'a webcore::WebCore> {
    if root.attributes.get("id").map(|v| v == id).unwrap_or(false) {
        return Some(root);
    }
    for c in &root.children {
        if let Some(r) = find_by_id(c, id) {
            return Some(r);
        }
    }
    None
}

// .parent > .child rule applies color to direct child, not grandchild
#[test]
fn child_combinator_class_applies_to_direct_child() {
    let doc = load_html(
        r#"
        <style>
          .parent > .child { color: red; }
        </style>
        <div class="parent">
          <span id="direct" class="child">direct</span>
          <div><span id="indirect" class="child">indirect</span></div>
        </div>
    "#,
        800.0,
    );
    let direct = find_by_id(&doc.root, "direct").expect("direct child");
    let indirect = find_by_id(&doc.root, "indirect").expect("indirect child");
    assert_eq!(
        direct.style.text.color,
        Color::rgb(255, 0, 0),
        "direct child should be red"
    );
    assert_ne!(
        indirect.style.text.color,
        Color::rgb(255, 0, 0),
        "grandchild should NOT be red"
    );
}

// .parent > .child does NOT match when the element has a different parent class
#[test]
fn child_combinator_wrong_parent_not_matched() {
    let doc = load_html(
        r#"
        <style>
          .box > .child { color: blue; }
        </style>
        <div class="other">
          <span id="s" class="child">text</span>
        </div>
    "#,
        800.0,
    );
    let s = find_by_id(&doc.root, "s").expect("span");
    assert_ne!(
        s.style.text.color,
        Color::rgb(0, 0, 255),
        "wrong parent class should not apply child rule"
    );
}

// .parent > .child does NOT match a non-direct descendant
#[test]
fn child_combinator_not_grandchild() {
    let doc = load_html(
        r#"
        <style>
          .outer > .target { color: green; }
        </style>
        <div class="outer">
          <div class="middle">
            <span id="t" class="target">text</span>
          </div>
        </div>
    "#,
        800.0,
    );
    let t = find_by_id(&doc.root, "t").expect("target");
    assert_ne!(
        t.style.text.color,
        Color::rgb(0, 128, 0),
        "grandchild should not match .outer > .target"
    );
}

// Multi-class compound selector on parent: .wrap.mod > .item
#[test]
fn child_combinator_compound_parent_class() {
    let doc = load_html(
        r#"
        <style>
          .wrap.mod > .item { font-weight: bold; }
        </style>
        <div class="wrap mod">
          <span id="yes" class="item">yes</span>
        </div>
        <div class="wrap">
          <span id="no" class="item">no</span>
        </div>
    "#,
        800.0,
    );
    let yes = find_by_id(&doc.root, "yes").expect("yes span");
    let no = find_by_id(&doc.root, "no").expect("no span");
    assert_eq!(
        yes.style.font.font_weight,
        FontWeight::Bold,
        ".wrap.mod > .item should be bold"
    );
    assert_ne!(
        no.style.font.font_weight,
        FontWeight::Bold,
        ".wrap (without .mod) > .item should not be bold"
    );
}

// Multi-rule with child combinator: `.a > .b, .c > .d` both apply
#[test]
fn child_combinator_multi_selector_rule() {
    let doc = load_html(
        r#"
        <style>
          .a > .b, .c > .d { color: blue; }
        </style>
        <div class="a"><span id="ab" class="b">ab</span></div>
        <div class="c"><span id="cd" class="d">cd</span></div>
        <div class="a"><span id="ad" class="d">ad</span></div>
    "#,
        800.0,
    );
    let ab = find_by_id(&doc.root, "ab").expect("ab");
    let cd = find_by_id(&doc.root, "cd").expect("cd");
    let ad = find_by_id(&doc.root, "ad").expect("ad");
    assert_eq!(
        ab.style.text.color,
        Color::rgb(0, 0, 255),
        ".a > .b should be blue"
    );
    assert_eq!(
        cd.style.text.color,
        Color::rgb(0, 0, 255),
        ".c > .d should be blue"
    );
    assert_ne!(
        ad.style.text.color,
        Color::rgb(0, 0, 255),
        ".a > .d should NOT be blue"
    );
}

// Chained child combinator: div > ul > li
#[test]
fn child_combinator_chained() {
    let doc = load_html(
        r#"
        <style>
          div > ul > li { color: red; }
        </style>
        <div>
          <ul>
            <li id="direct">direct li</li>
          </ul>
        </div>
        <ul>
          <li id="no-div">no div parent</li>
        </ul>
    "#,
        800.0,
    );
    let direct = find_by_id(&doc.root, "direct").expect("direct li");
    let no_div = find_by_id(&doc.root, "no-div").expect("no-div li");
    assert_eq!(
        direct.style.text.color,
        Color::rgb(255, 0, 0),
        "div > ul > li should be red"
    );
    assert_ne!(
        no_div.style.text.color,
        Color::rgb(255, 0, 0),
        "ul > li without div should not be red"
    );
}

// Child combinator with tag > class
#[test]
fn child_combinator_tag_parent_class_child() {
    let doc = load_html(
        r#"
        <style>
          nav > .item { color: red; }
        </style>
        <nav>
          <span id="yes" class="item">yes</span>
        </nav>
        <div>
          <span id="no" class="item">no</span>
        </div>
    "#,
        800.0,
    );
    let yes = find_by_id(&doc.root, "yes").expect("yes");
    let no = find_by_id(&doc.root, "no").expect("no");
    assert_eq!(
        yes.style.text.color,
        Color::rgb(255, 0, 0),
        "nav > .item should be red"
    );
    assert_ne!(
        no.style.text.color,
        Color::rgb(255, 0, 0),
        "div > .item should not be red"
    );
}

// Real-world pattern: .container > .main-wrap { float:left } — the slashdot pattern
#[test]
fn child_combinator_float_left_applied() {
    let doc = load_html(
        r#"
        <style>
          .container > .main-wrap { float: left; }
        </style>
        <div class="container">
          <div id="mw" class="main-wrap">content</div>
        </div>
        <div class="other">
          <div id="nomw" class="main-wrap">content</div>
        </div>
    "#,
        800.0,
    );
    let mw = find_by_id(&doc.root, "mw").expect("main-wrap in container");
    let nomw = find_by_id(&doc.root, "nomw").expect("main-wrap in other");
    assert_eq!(
        mw.style.box_.float,
        Float::Left,
        ".container > .main-wrap should be float:left"
    );
    assert_eq!(
        nomw.style.box_.float,
        Float::None,
        ".other > .main-wrap should not be float:left"
    );
}

// Child combinator with margin applied — closer to real layout test
#[test]
fn child_combinator_margin_right_applied() {
    let doc = load_html(
        r#"
        <style>
          .wrap.has-rail > .content { margin-right: 320px; }
        </style>
        <div class="wrap has-rail" style="width:800px;">
          <div id="yes" class="content">main</div>
        </div>
        <div class="wrap" style="width:800px;">
          <div id="no" class="content">main</div>
        </div>
    "#,
        800.0,
    );
    let yes = find_by_id(&doc.root, "yes").expect("yes");
    let no = find_by_id(&doc.root, "no").expect("no");
    // yes: margin-right:320 on content inside wrap.has-rail → content_w = 800-320 = 480
    assert!(
        (yes.layout.content_rect.w - 480.0).abs() < 5.0,
        ".wrap.has-rail > .content should have width ~480 (800-320), got {}",
        yes.layout.content_rect.w
    );
    assert!(
        (no.layout.content_rect.w - 800.0).abs() < 5.0,
        ".wrap > .content (no .has-rail) should have full width ~800, got {}",
        no.layout.content_rect.w
    );
}
