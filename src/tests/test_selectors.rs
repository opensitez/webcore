// Ported from tests/test_selectors.cpp

use crate::css::{AncestorInfo, AttrOp, Combinator, SelectorPart, parse_selector};
use crate::types::*;

#[test]
fn filtered_nth_keeps_live_siblings_through_anonymous_layout_wrappers() {
    for (content, selector) in [
        ("<span id=first></span><div>Block</div><span id=last></span>",
            "#last:nth-child(2 of :empty)"),
        ("<span id=first><b></b></span><div>Block</div><span id=last><b></b></span>",
            "#last:nth-child(2 of :has(> b))"),
        ("<span id=first></span><div>Block</div><span id=last></span>",
            "#first:nth-last-child(2 of :empty)"),
        ("<span></span><span></span><div id=block>Block</div><span></span><span></span>",
            "#block:nth-last-child(3 of span:nth-last-of-type(-n+2), div)"),
    ] {
        let html = format!("<!doctype html><section>{content}</section>");
        let unlaid = crate::parse_html(&html);
        assert_eq!(unlaid.query_selector_all(selector).len(), 1, "before: {selector}");
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&html, 500.0);
        for pass in 0..2 {
            if pass != 0 {
                doc.root.layout.layout_dirty = true;
                renderer.layout_engine().layout(&mut doc, 500.0);
            }
            assert_eq!(doc.query_selector_all(selector).len(), 1, "after {pass}: {selector}");
        }
    }
}

#[test]
fn has_grammar_rejects_nested_relations_through_nonforgiving_wrappers() {
    for source in [
        "#anchor:has(+ .next:has(b))", ".a:has(.b:has(.c))",
        ".a:has(:not(:has(b)))", ".a:has(:nth-child(1 of :has(b)))",
        r".a:has(:h\61 s(b))", ".a:has(.ok, .b:has(b))",
        ".a:has(::before)", ".a:has(:not(::after))",
        ".a:has(:host(:has(b)))", ".a:has(:host-context(:has(b)))",
    ] {
        assert!(!parse_selector(source).valid, "{source}");
    }
    for source in [".a:has(b):has(i)", ".a:not(:has(b))", ".a:is(:has(b),.ok)"] {
        assert!(parse_selector(source).valid, "{source}");
    }
}

#[test]
fn nested_has_is_discarded_by_forgiving_lists_in_its_parse_context() {
    let doc = crate::parse_html("<div id=anchor><div class=ok><b></b></div></div>");
    for function in ["is", "where"] {
        let empty = format!("#anchor:has(:{function}(:has(b)))");
        assert!(parse_selector(&empty).valid, "{empty}");
        assert!(doc.query_selector_all(&empty).is_empty(), "{empty}");
        let mixed = format!("#anchor:has(:{function}(:has(b),.ok))");
        assert!(parse_selector(&mixed).valid, "{mixed}");
        assert_eq!(doc.query_selector_all(&mixed), vec![doc.get_element_by_id("anchor").unwrap()]);
    }
    assert!(doc.query_selector_all("#anchor:has([data-value=':has(b)'])").is_empty());
    assert!(parse_selector("#anchor:has([data-value=':has(b)'])").valid);
    for function in ["host", "host-context"] {
        let parsed = parse_selector(&format!(".a:has(:{function}(:is(:has(b),.ok)))"));
        assert!(parsed.valid);
        assert_eq!(crate::html::serializer::serialize_selector(&parsed),
            format!(".a:has(:{function}(:is(.ok)))"));
    }
}

#[test]
fn has_context_is_shared_by_rule_lists_and_selector_support_queries() {
    let doc = crate::tests::harness::parse_and_layout(
        "<style>#anchor{width:10px}#anchor,#anchor:has(+ .next:has(b)){width:20px}@supports selector(#anchor:has(+ .next:has(b))){#anchor{width:30px}}@supports selector(#anchor:has(:is(.ok,:has(b)))){#anchor{width:40px}}</style><div id=anchor><i class=ok></i></div><div class=next><b></b></div>",
        400.0,
    );
    assert_eq!(crate::dom::query_selector(&doc.root,"#anchor").unwrap().layout.content_rect.w,10.0);
}

#[test]
fn default_selector_follows_form_owner_and_tree_order() {
    let doc = crate::parse_html(r#"
        <button id=external form=first disabled>External first</button>
        <form id=first><button id=later>Later</button><input type=submit id=last></form>
        <form id=second><button type=button id=ordinary>Not submit</button>
          <input type=IMAGE id=image><button id=after>Later</button></form>
        <button id=unowned>No form</button>
        <form id=third><button id=detached form=missing>No owner</button>
          <button type=unknown id=invalidtype>Submit default</button></form>
        <input type=text checked id=notcheck>
        <input type=checkbox checked id=check><input type=radio checked id=radio>
        <select><option selected id=option>Selected</option><option>Other</option></select>
    "#);
    let expected = ["external", "image", "invalidtype", "check", "radio", "option"]
        .map(|id| doc.get_element_by_id(id).unwrap());
    assert_eq!(doc.query_selector_all(":default"), expected);
    assert_eq!(doc.implicit_submission_target(doc.get_element_by_id("first").unwrap()), None);
    assert_eq!(doc.implicit_submission_target(doc.get_element_by_id("second").unwrap()),
        doc.get_element_by_id("image"));
    assert!(doc.query_selector_all("#later:default,#last:default,#ordinary:default,#unowned:default,#detached:default,#notcheck:default").is_empty());
}

#[test]
fn default_selector_recascades_after_form_association_changes() {
    let doc = crate::parse_html(r#"<style>:default { color:red }</style>
        <button id=external form=first>External</button>
        <form id=first><button id=inner>Inner</button></form>"#);
    let mut frame = crate::frame::EngineFrame::new(doc, 500.0, 400.0);
    frame.update_frame();
    let external = frame.doc.get_element_by_id("external").unwrap();
    let inner = frame.doc.get_element_by_id("inner").unwrap();
    assert_eq!(frame.doc.find_webcore(external).unwrap().style.color, Color::rgb(255,0,0));
    frame.doc.set_attribute(external, "form", "missing");
    frame.update_frame();
    let doc = &frame.doc;
    assert_eq!(doc.query_selector_all("button:default"), vec![inner]);
    assert_eq!(doc.find_webcore(inner).unwrap().style.color, Color::rgb(255,0,0));
    assert_ne!(doc.find_webcore(external).unwrap().style.color, Color::rgb(255,0,0));
}

#[test]
fn descendant_of_adjacent_sibling_keeps_ancestors_sibling_context() {
    let doc = crate::html::parse_html(
        r#"<style>
            body { margin: 0 }
            .header + .banner .ad { display:flex; min-height:94px; padding:30px 0 }
            .header + .other .ad { display:none }
        </style>
        <div class="header"></div>
        <div class="banner"><div id="ad" class="ad"></div></div>"#,
    );
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();
    let id = frame.doc.get_element_by_id("ad").unwrap();
    let ad = frame.doc.find_webcore(id).unwrap();
    assert_eq!(ad.style.display, Display::Flex);
    assert!((ad.layout.border_rect.h - 154.0).abs() < 1.0);
}

// ── Basic Selector Matching ───────────────────────────────────────────────────

#[test]
fn selectors_tag_match() {
    let mut b = WebCore::new("p");
    assert!(parse_selector("p").matches_box(&b));
    assert!(!parse_selector("div").matches_box(&b));
}

#[test]
fn selectors_class_match() {
    let mut b = WebCore::new("div");
    b.attributes.insert("class", "foo bar");
    assert!(parse_selector(".foo").matches_box(&b));
    assert!(parse_selector(".bar").matches_box(&b));
    assert!(!parse_selector(".baz").matches_box(&b));
}

#[test]
fn selectors_id_match() {
    let mut b = WebCore::new("div");
    b.attributes.insert("id", "main");
    assert!(parse_selector("#main").matches_box(&b));
    assert!(!parse_selector("#other").matches_box(&b));
}

#[test]
fn selectors_class_tokens_use_only_html_ascii_whitespace() {
    let mut node = WebCore::new("div");
    for separator in [' ', '\t', '\n', '\r', '\x0c'] {
        node.attributes.insert("class", format!("alpha{separator}beta"));
        assert!(parse_selector(".alpha.beta").matches_box(&node));
    }
    for separator in ['\u{a0}', '\u{2003}', '\u{202f}', '\x0b'] {
        node.attributes.insert("class", format!("alpha{separator}beta"));
        assert!(!parse_selector(".alpha").matches_box(&node), "{separator:?}");
        assert!(!parse_selector(".beta").matches_box(&node), "{separator:?}");
        let selector = format!(".alpha\\{:x} beta", u32::from(separator));
        assert!(parse_selector(&selector).matches_box(&node), "{selector}");
    }
}

#[test]
fn selectors_tag_and_class_combined() {
    let mut b = WebCore::new("p");
    b.attributes.insert("class", "intro");
    assert!(parse_selector("p.intro").matches_box(&b));
    assert!(!parse_selector("div.intro").matches_box(&b));
}

#[test]
fn selectors_tag_and_id_combined() {
    let mut b = WebCore::new("div");
    b.attributes.insert("id", "header");
    assert!(parse_selector("div#header").matches_box(&b));
    assert!(!parse_selector("p#header").matches_box(&b));
}

#[test]
fn selectors_universal_selector() {
    let b = WebCore::new("span");
    assert!(parse_selector("*").matches_box(&b));
}

#[test]
fn selectors_multiple_class_selector() {
    let mut b = WebCore::new("div");
    b.attributes.insert("class", "foo bar baz");
    assert!(parse_selector(".foo.bar").matches_box(&b));
    assert!(parse_selector(".foo.baz").matches_box(&b));
    assert!(!parse_selector(".foo.missing").matches_box(&b));
}

// ── Attribute Selectors ───────────────────────────────────────────────────────

#[test]
fn selectors_attr_exists() {
    let sel = parse_selector("[href]");
    assert!(sel.parts.iter().any(|p| matches!(
        p,
        SelectorPart::Attribute {
            op: AttrOp::Exists,
            ..
        }
    )));
}

#[test]
fn selectors_attr_equals() {
    let sel = parse_selector("[dir=\"rtl\"]");
    assert!(sel.parts.iter().any(|p| matches!(p,
        SelectorPart::Attribute { op: AttrOp::Eq, value, .. } if value == "rtl"
    )));
}

#[test]
fn selectors_attr_quoted_brackets_match_full_value() {
    let mut card = WebCore::new("div");
    card.attributes.insert("data-components", "['chapo']");
    let selector = parse_selector(r#"div[data-components="['chapo']"]"#);
    assert!(selector.valid);
    assert!(selector.matches_box(&card));
    assert!(!parse_selector(r#"div[data-components="['other']"]"#).matches_box(&card));
}

#[test]
fn selectors_attr_prefix() {
    let sel = parse_selector("[class^=\"btn\"]");
    assert!(sel.parts.iter().any(|p| matches!(
        p,
        SelectorPart::Attribute {
            op: AttrOp::StartsWith,
            ..
        }
    )));
}

#[test]
fn selectors_attribute_tokens_preserve_quoted_operators_and_escapes() {
    let mut node = WebCore::new("div");
    for (selector, name, value) in [
        (r#"[data-label="a~=b"]"#, "data-label", "a~=b"),
        (r#"[data-label="a|=b^=c$=d*=e"]"#, "data-label", "a|=b^=c$=d*=e"),
        (r#"[data-label="say\"hi"]"#, "data-label", "say\"hi"),
        (r#"[data-\6c abel=\66 oo]"#, "data-label", "foo"),
        (r#"[data-label="a\5d b"]"#, "data-label", "a]b"),
        (r#"[data-label="FOO"\69]"#, "data-label", "foo"),
        (r#"[data-label=foo/**/i]"#, "data-label", "FOO"),
        (r#"[data-label/* ] ' */~=foo]"#, "data-label", "foo bar"),
    ] {
        node.attributes.insert(name, value);
        let parsed = parse_selector(selector);
        assert!(parsed.valid, "{selector}");
        assert!(parsed.matches_box(&node), "{selector}");
        assert!(crate::css::parser::supports_condition_matches(
            &format!("selector({selector})")), "{selector}");
    }
}

#[test]
fn selectors_attribute_grammar_rejects_invalid_values_and_modifiers() {
    for selector in ["[]", "[=foo]", "[x=]", "[x=123]", "[x=foo bar]",
        "[x='foo' bogus]", "[x='foo' i s]", "[x='foo' ii]", "[x~ =foo]",
        "[x=foo()]", "[x='foo' extra=value]", "[x i]", "[x='foo\nbar']",
        "[x~/**/=foo]", "[x^/**/=foo]", "[x$/**/=foo]", "[x*/**/=foo]",
        "[x|/**/=foo]"] {
        assert!(!parse_selector(selector).valid, "{selector}");
        assert!(!crate::css::parser::supports_condition_matches(
            &format!("selector({selector})")), "{selector}");
    }
}

#[test]
fn selectors_attribute_matching_uses_ascii_tokens_and_nonempty_substrings() {
    let mut node = WebCore::new("div");
    node.attributes.insert("data-label", "ÉFOO-bar baz\u{a0}qux");
    for selector in [r#"[data-label^="éfoo" i]"#, r#"[data-label$=""]"#,
        r#"[data-label^=""]"#, r#"[data-label*=""]"#, r#"[data-label~=""]"#,
        r#"[data-label~=baz]"#, r#"[data-label~=qux]"#] {
        assert!(!parse_selector(selector).matches_box(&node), "{selector}");
    }
    for selector in [r#"[data-label^="Éfoo" i]"#, r#"[data-label*="FOO-BAR" i]"#,
        r#"[data-label$="QUX" i]"#, r#"[data-label~="Éfoo-BAR" i]"#,
        r#"[data-label~="baz\a0 qux"]"#] {
        assert!(parse_selector(selector).matches_box(&node), "{selector}");
    }
    node.attributes.insert("lang", "EN-us");
    assert!(parse_selector("[lang|=en i]").matches_box(&node));
    assert!(!parse_selector("[lang|=en s]").matches_box(&node));
    node.attributes.insert("data-label", "");
    assert!(parse_selector(r#"[data-label=""]"#).matches_box(&node));
}

#[test]
fn selectors_attribute_rules_apply_to_streamed_html_before_completion() {
    let mut frame = crate::frame::EngineFrame::empty(400.0, 300.0);
    frame.start_streaming("https://example.test/");
    frame.feed_html_chunk(br#"<style>[data-label="a~=b"]{color:green}
        [data-label="a~=b" bogus]{color:red}</style><p id=sample data-label="a~=b">First"#);
    frame.update_frame();
    let id = frame.doc.get_element_by_id("sample").unwrap();
    assert_eq!(frame.doc.get_box_by_id(id).unwrap().style.color, Color::rgb(0, 128, 0));
    frame.feed_html_chunk(b" chunk</p>");
    frame.update_frame();
    assert_eq!(frame.doc.get_box_by_id(id).unwrap().style.color, Color::rgb(0, 128, 0));
}

#[test]
fn selectors_attr_suffix() {
    let sel = parse_selector("[src$=\".png\"]");
    assert!(sel.parts.iter().any(|p| matches!(
        p,
        SelectorPart::Attribute {
            op: AttrOp::EndsWith,
            ..
        }
    )));
}

#[test]
fn selectors_attr_substring() {
    let sel = parse_selector("[class*=\"mid\"]");
    assert!(sel.parts.iter().any(|p| matches!(
        p,
        SelectorPart::Attribute {
            op: AttrOp::Contains,
            ..
        }
    )));
}

#[test]
fn selectors_attr_with_tag() {
    let sel = parse_selector("a[href]");
    assert!(
        sel.parts
            .iter()
            .any(|p| matches!(p, SelectorPart::Tag(t) if t == "a"))
    );
    assert!(
        sel.parts
            .iter()
            .any(|p| matches!(p, SelectorPart::Attribute { .. }))
    );
}

// ── Structural Pseudo-Classes (parsing) ───────────────────────────────────────

#[test]
fn selectors_first_child_parsing() {
    let sel = parse_selector("p:first-child");
    assert!(
        sel.parts
            .iter()
            .any(|p| matches!(p, SelectorPart::PseudoClass(n) if n == "first-child"))
    );
}

#[test]
fn selectors_last_child_parsing() {
    let sel = parse_selector("p:last-child");
    assert!(
        sel.parts
            .iter()
            .any(|p| matches!(p, SelectorPart::PseudoClass(n) if n == "last-child"))
    );
}

#[test]
fn selectors_nth_child_parsing() {
    let sel = parse_selector("li:nth-child(2n+1)");
    assert!(
        sel.parts
            .iter()
            .any(|p| matches!(p, SelectorPart::Nth { a: 2, b: 1, from_end: false, of_type: false }))
    );
}

#[test]
fn selectors_only_child_parsing() {
    let sel = parse_selector("p:only-child");
    assert!(
        sel.parts
            .iter()
            .any(|p| matches!(p, SelectorPart::PseudoClass(n) if n == "only-child"))
    );
}

#[test]
fn selectors_empty_parsing() {
    let sel = parse_selector("div:empty");
    assert!(
        sel.parts
            .iter()
            .any(|p| matches!(p, SelectorPart::PseudoClass(n) if n == "empty"))
    );
}

// ── Combinator Parsing ────────────────────────────────────────────────────────

#[test]
fn selectors_descendant_combinator() {
    let sel = parse_selector("div p");
    assert!(
        sel.parts
            .iter()
            .any(|p| matches!(p, SelectorPart::Combinator(Combinator::Descendant)))
    );
}

#[test]
fn selectors_child_combinator() {
    let sel = parse_selector("div > p");
    assert!(
        sel.parts
            .iter()
            .any(|p| matches!(p, SelectorPart::Combinator(Combinator::Child)))
    );
}

#[test]
fn selectors_adjacent_sibling() {
    let sel = parse_selector("h1 + p");
    assert!(
        sel.parts
            .iter()
            .any(|p| matches!(p, SelectorPart::Combinator(Combinator::AdjacentSibling)))
    );
}

#[test]
fn selectors_general_sibling() {
    let sel = parse_selector("h1 ~ p");
    assert!(
        sel.parts
            .iter()
            .any(|p| matches!(p, SelectorPart::Combinator(Combinator::GeneralSibling)))
    );
}

// ── Child combinator with surrounding whitespace ──────────────────────────────

#[test]
fn selectors_child_combinator_no_spurious_descendant() {
    // "div > p" must parse to exactly [Tag("div"), Child, Tag("p")] — no extra Descendant.
    let sel = parse_selector("div > p");
    let combinators: Vec<_> = sel
        .parts
        .iter()
        .filter(|p| matches!(p, SelectorPart::Combinator(_)))
        .collect();
    assert_eq!(combinators.len(), 1, "expected exactly 1 combinator");
    assert!(matches!(
        combinators[0],
        SelectorPart::Combinator(Combinator::Child)
    ));
}

#[test]
fn selectors_child_universal_no_spurious_descendant() {
    // ".grid-3 > *" must have exactly one combinator (Child), not Child + Descendant.
    let sel = parse_selector(".grid-3 > *");
    let combinators: Vec<_> = sel
        .parts
        .iter()
        .filter(|p| matches!(p, SelectorPart::Combinator(_)))
        .collect();
    assert_eq!(
        combinators.len(),
        1,
        "expected exactly 1 combinator, got extra from trailing space after '>'"
    );
    assert!(matches!(
        combinators[0],
        SelectorPart::Combinator(Combinator::Child)
    ));
    // Should end with Universal
    assert!(matches!(sel.parts.last(), Some(SelectorPart::Universal)));
}

#[test]
fn selectors_child_universal_matches_direct_child() {
    // ".grid-3 > *" must match a direct child of .grid-3, not a grandchild.
    use crate::css::AncestorInfo;
    let sel = parse_selector(".grid-3 > *");
    let child = WebCore::new("div");

    // Direct child: parent is .grid-3
    let direct_ancestors = vec![AncestorInfo {
        tag: "div".into(),
        attributes: crate::dom::attrs::AttrMap::from([("class".to_string(), "grid-3".to_string())])
            .into(),
        child_index: 0,
        sibling_count: 3,
        ..Default::default()
    }];
    assert!(
        sel.matches_with_ancestors(&child, 0, 3, &direct_ancestors),
        "should match a direct child of .grid-3"
    );

    // Grandchild: parent is a plain div inside .grid-3
    let grandchild_ancestors = vec![
        AncestorInfo {
            tag: "div".into(),
            attributes: crate::dom::attrs::AttrMap::from([(
                "class".to_string(),
                "grid-3".to_string(),
            )])
            .into(),
            child_index: 0,
            sibling_count: 1,
            ..Default::default()
        },
        AncestorInfo {
            tag: "div".into(),
            attributes: Default::default(),
            child_index: 0,
            sibling_count: 1,
            ..Default::default()
        },
    ];
    assert!(
        !sel.matches_with_ancestors(&child, 0, 1, &grandchild_ancestors),
        "should NOT match a grandchild of .grid-3"
    );
}

#[test]
fn ancestor_snapshots_share_immutable_attributes_and_siblings() {
    let attributes = crate::dom::attrs::AttrMap::from([("class".into(), "parent".into())]);
    let ancestor = crate::css::AncestorInfo {
        attributes: std::sync::Arc::new(attributes),
        siblings: Default::default(),
        prev_siblings: std::sync::Arc::new(vec![crate::css::SiblingInfo::default()]),
        ..Default::default()
    };
    let copy = ancestor.clone();
    assert!(std::sync::Arc::ptr_eq(
        &ancestor.attributes,
        &copy.attributes
    ));
    assert!(std::sync::Arc::ptr_eq(
        &ancestor.prev_siblings,
        &copy.prev_siblings
    ));
}

// ── nth-child keyword shorthands ──────────────────────────────────────────────

#[test]
fn selectors_nth_child_odd() {
    // :nth-child(odd) == 2n+1
    let sel = parse_selector("li:nth-child(odd)");
    // Parsed: child_index 0 (pos=1, odd) should match; child_index 1 (pos=2, even) should not
    let mut b_first = WebCore::new("li");
    let ancestors = vec![AncestorInfo {
        tag: "ul".into(),
        attributes: Default::default(),
        child_index: 0,
        sibling_count: 4,
        ..Default::default()
    }];
    assert!(sel.matches_with_ancestors(&b_first, 0, 4, &ancestors));
    assert!(!sel.matches_with_ancestors(&b_first, 1, 4, &ancestors));
}

#[test]
fn selectors_nth_child_even() {
    // :nth-child(even) == 2n
    let sel = parse_selector("li:nth-child(even)");
    let ancestors = vec![AncestorInfo {
        tag: "ul".into(),
        attributes: Default::default(),
        child_index: 0,
        sibling_count: 4,
        ..Default::default()
    }];
    let b = WebCore::new("li");
    assert!(!sel.matches_with_ancestors(&b, 0, 4, &ancestors)); // pos=1, odd
    assert!(sel.matches_with_ancestors(&b, 1, 4, &ancestors)); // pos=2, even
}

#[test]
fn selectors_nth_child_simple_number() {
    // :nth-child(3) matches only the 3rd child (child_index=2)
    let sel = parse_selector("li:nth-child(3)");
    let ancestors = vec![AncestorInfo {
        tag: "ul".into(),
        attributes: Default::default(),
        child_index: 0,
        sibling_count: 4,
        ..Default::default()
    }];
    let b = WebCore::new("li");
    assert!(!sel.matches_with_ancestors(&b, 0, 4, &ancestors));
    assert!(!sel.matches_with_ancestors(&b, 1, 4, &ancestors));
    assert!(sel.matches_with_ancestors(&b, 2, 4, &ancestors)); // pos=3
    assert!(!sel.matches_with_ancestors(&b, 3, 4, &ancestors));
}

#[test]
fn selectors_first_child_match() {
    // li:first-child should match first child only
    let sel = parse_selector("li:first-child");
    let ancestors = vec![AncestorInfo {
        tag: "ul".into(),
        attributes: Default::default(),
        child_index: 0,
        sibling_count: 2,
        ..Default::default()
    }];
    let b = WebCore::new("li");
    assert!(sel.matches_with_ancestors(&b, 0, 2, &ancestors)); // first child
    assert!(!sel.matches_with_ancestors(&b, 1, 2, &ancestors)); // second child
}

#[test]
fn selectors_last_child_match() {
    // li:last-child should match last child only
    let sel = parse_selector("li:last-child");
    let ancestors = vec![AncestorInfo {
        tag: "ul".into(),
        attributes: Default::default(),
        child_index: 0,
        sibling_count: 2,
        ..Default::default()
    }];
    let b = WebCore::new("li");
    assert!(!sel.matches_with_ancestors(&b, 0, 2, &ancestors)); // first child
    assert!(sel.matches_with_ancestors(&b, 1, 2, &ancestors)); // last child
}

#[test]
fn selectors_only_child_match() {
    // p:only-child should match when sibling_count == 1
    let sel = parse_selector("p:only-child");
    let ancestors_single = vec![AncestorInfo {
        tag: "div".into(),
        attributes: Default::default(),
        child_index: 0,
        sibling_count: 1,
        ..Default::default()
    }];
    let ancestors_two = vec![AncestorInfo {
        tag: "div".into(),
        attributes: Default::default(),
        child_index: 0,
        sibling_count: 2,
        ..Default::default()
    }];
    let b = WebCore::new("p");
    assert!(sel.matches_with_ancestors(&b, 0, 1, &ancestors_single)); // only child
    assert!(!sel.matches_with_ancestors(&b, 0, 2, &ancestors_two)); // has sibling
}

#[test]
fn selectors_descendant_match() {
    // "div p" should match a p whose ancestor is a div
    let sel = parse_selector("div p");
    let b = WebCore::new("p");
    let ancestors = vec![AncestorInfo {
        tag: "div".into(),
        attributes: Default::default(),
        child_index: 0,
        sibling_count: 1,
        ..Default::default()
    }];
    assert!(sel.matches_with_ancestors(&b, 0, 1, &ancestors));
    // "span p" should not match when ancestor is div
    let sel2 = parse_selector("span p");
    assert!(!sel2.matches_with_ancestors(&b, 0, 1, &ancestors));
}

#[test]
fn selectors_child_match() {
    // "div>p" (no spaces) should match p that is a direct child of div.
    // Note: the parser inserts an extra Descendant combinator for whitespace
    // around ">", so we use the no-space form to get a clean Child selector.
    let sel = parse_selector("div>p");
    let b = WebCore::new("p");
    let ancestors = vec![AncestorInfo {
        tag: "div".into(),
        attributes: Default::default(),
        child_index: 0,
        sibling_count: 1,
        ..Default::default()
    }];
    assert!(sel.matches_with_ancestors(&b, 0, 1, &ancestors));
}

#[test]
fn selectors_deep_descendant_match() {
    // "div p" should match p nested inside section inside div.
    // "div>p" (direct child) should NOT match (p's parent is section).
    // "section>p" should match (section is direct parent).
    let sel_desc = parse_selector("div p");
    let sel_child = parse_selector("div>p");
    let sel_sec_child = parse_selector("section>p");
    let b = WebCore::new("p");
    // ancestors listed outermost-first: div → section → p
    let ancestors = vec![
        AncestorInfo {
            tag: "div".into(),
            attributes: Default::default(),
            child_index: 0,
            sibling_count: 1,
            ..Default::default()
        },
        AncestorInfo {
            tag: "section".into(),
            attributes: Default::default(),
            child_index: 0,
            sibling_count: 1,
            ..Default::default()
        },
    ];
    // "div p" — descendant match (div is ancestor)
    assert!(sel_desc.matches_with_ancestors(&b, 0, 1, &ancestors));
    // "div>p" — direct child: p's parent is section, not div → should NOT match
    assert!(!sel_child.matches_with_ancestors(&b, 0, 1, &ancestors));
    // "section>p" — direct child of section → should match
    assert!(sel_sec_child.matches_with_ancestors(&b, 0, 1, &ancestors));
}

// ── Specificity ───────────────────────────────────────────────────────────────

#[test]
fn selectors_specificity() {
    let sel1 = parse_selector("#main");
    let sel2 = parse_selector(".container");
    let sel3 = parse_selector("div");
    assert!(sel1.specificity() > sel2.specificity());
    assert!(sel2.specificity() > sel3.specificity());
}

// ── :nth-child ignores #text siblings ────────────────────────────────────────

/// Regression: the HTML parser creates #text nodes for whitespace between
/// elements.  If these are counted for :nth-child, the indices are wrong and
/// selectors like .dot:nth-child(1/2/3) match the wrong (or no) elements.
/// The cascade must count only element siblings, not text nodes.
#[test]
fn nth_child_ignores_text_node_siblings() {
    use super::harness::parse_and_layout;

    // Three divs separated by whitespace — the parser creates #text nodes
    // between them.  The :nth-child selectors must still use element-only index.
    let doc = parse_and_layout(
        r#"
        <style>
        .box:nth-child(1) { background: red; }
        .box:nth-child(2) { background: green; }
        .box:nth-child(3) { background: blue; }
        </style>
        <div id="wrap">
          <div class="box" id="b1"></div>
          <div class="box" id="b2"></div>
          <div class="box" id="b3"></div>
        </div>
    "#,
        400.0,
    );

    let b1 = super::harness::find_box(&doc.root, &|b| {
        b.attributes.get("id").map(|s| s == "b1").unwrap_or(false)
    })
    .expect("b1 not found");
    let b2 = super::harness::find_box(&doc.root, &|b| {
        b.attributes.get("id").map(|s| s == "b2").unwrap_or(false)
    })
    .expect("b2 not found");
    let b3 = super::harness::find_box(&doc.root, &|b| {
        b.attributes.get("id").map(|s| s == "b3").unwrap_or(false)
    })
    .expect("b3 not found");

    // Red = (255,0,0), Green = (0,128,0), Blue = (0,0,255)
    let red = crate::css::parse_color("red").unwrap();
    let green = crate::css::parse_color("green").unwrap();
    let blue = crate::css::parse_color("blue").unwrap();

    assert_eq!(
        b1.style.background_color.r, red.r,
        "b1 (nth-child 1) should have red background, got {:?}",
        b1.style.background_color
    );
    assert_eq!(
        b2.style.background_color.g, green.g,
        "b2 (nth-child 2) should have green background, got {:?}",
        b2.style.background_color
    );
    assert_eq!(
        b3.style.background_color.b, blue.b,
        "b3 (nth-child 3) should have blue background, got {:?}",
        b3.style.background_color
    );
}

/// Regression: loading dots animation — each .dot:nth-child(n) rule sets a
/// different animation-delay.  With text-node counting off, all three nth-child
/// rules miss all three dots (they fall on whitespace positions) so only the
/// element that accidentally matches gets an animation.
#[test]
fn nth_child_animation_delay_per_dot() {
    use super::harness::parse_and_layout;

    let doc = parse_and_layout(
        r#"
        <style>
        @keyframes pulse { from { opacity: 0; } to { opacity: 1; } }
        .dot:nth-child(1) { animation: pulse 1s linear 0s    infinite; }
        .dot:nth-child(2) { animation: pulse 1s linear 0.2s  infinite; }
        .dot:nth-child(3) { animation: pulse 1s linear 0.4s  infinite; }
        </style>
        <div class="dots">
          <div class="dot" id="d1"></div>
          <div class="dot" id="d2"></div>
          <div class="dot" id="d3"></div>
        </div>
    "#,
        400.0,
    );

    let d1 = super::harness::find_box(&doc.root, &|b| {
        b.attributes.get("id").map(|s| s == "d1").unwrap_or(false)
    })
    .expect("d1 not found");
    let d2 = super::harness::find_box(&doc.root, &|b| {
        b.attributes.get("id").map(|s| s == "d2").unwrap_or(false)
    })
    .expect("d2 not found");
    let d3 = super::harness::find_box(&doc.root, &|b| {
        b.attributes.get("id").map(|s| s == "d3").unwrap_or(false)
    })
    .expect("d3 not found");

    assert_eq!(
        d1.style.rare().animations.len(),
        1,
        "d1 should have 1 animation"
    );
    assert_eq!(
        d2.style.rare().animations.len(),
        1,
        "d2 should have 1 animation"
    );
    assert_eq!(
        d3.style.rare().animations.len(),
        1,
        "d3 should have 1 animation"
    );

    assert!(
        (d1.style.rare().animations[0].delay_ms - 0.0).abs() < 1.0,
        "d1 delay should be 0ms, got {}",
        d1.style.rare().animations[0].delay_ms
    );
    assert!(
        (d2.style.rare().animations[0].delay_ms - 200.0).abs() < 1.0,
        "d2 delay should be 200ms, got {}",
        d2.style.rare().animations[0].delay_ms
    );
    assert!(
        (d3.style.rare().animations[0].delay_ms - 400.0).abs() < 1.0,
        "d3 delay should be 400ms, got {}",
        d3.style.rare().animations[0].delay_ms
    );
}

// ── Soundness guard for the parallel matching pass ───────────────────────────

/// **The `unsafe impl Sync for MatchNode` in `css/cascade_parallel.rs` rests on
/// one invariant: selector matching reads DOM and element state and NEVER
/// touches `layout`.** `WebCore` is not `Sync` solely because `LayoutBox` holds
/// a `Cell<f32>` intrinsic-width memo, so a matcher that reached into `layout`
/// would turn the parallel pass into a data race.
///
/// The invariant was documented in a comment, which nothing enforces. This
/// checks it: if you need `layout` while matching, the parallel pass is no
/// longer sound and that `unsafe impl` has to go — do not silence this test.
#[test]
fn selector_matching_never_reads_layout() {
    /// First line of code (comments stripped) that touches `layout`, if any.
    fn offending(src: &str) -> Option<(usize, String)> {
        src.lines().enumerate().find_map(|(i, line)| {
            let code = line.split("//").next().unwrap_or("");
            code.contains(".layout")
                .then(|| (i + 1, line.trim().to_string()))
        })
    }
    // The check must be able to fail: a matcher that reads `layout` is caught,
    // and prose about layout in a comment is not.
    assert!(
        offending("let w = node.layout.margin_rect.w;").is_some(),
        "the guard cannot detect a real `.layout` read"
    );
    assert!(
        offending("// nothing here touches .layout at all").is_none(),
        "the guard trips on a comment"
    );

    for (name, src) in [
        ("css/matching.rs", include_str!("../css/matching.rs")),
        ("css/selector.rs", include_str!("../css/selector.rs")),
    ] {
        if let Some((line_no, text)) = offending(src) {
            panic!(
                "{name}:{line_no} reads `.layout` during selector matching, which \
                    voids the `unsafe impl Sync for MatchNode` in \
                    css/cascade_parallel.rs:\n  {text}"
            );
        }
    }
}

// ── Functional pseudo-class argument lists (selectors-4) ────────────────────

#[test]
fn empty_forgiving_selector_lists_do_not_match_every_element() {
    assert!(!crate::css::parse_selector("").valid);
    assert!(crate::css::parse_selector(":is()").valid);
    assert!(crate::css::parse_selector(":where( , )").valid);
    assert!(crate::css::parse_selector(":is(:unknown)").valid);
    assert!(crate::css::parse_selector(":is(body, :unknown)").valid);

    let mut doc = crate::html::parse_html(
        "<style>:is() { position: absolute; left: 50% } body { position: static }</style><body>x</body>",
    );
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    let body = doc
        .root
        .children
        .iter()
        .find(|node| node.tag == "body")
        .unwrap();
    assert_eq!(body.style.position, crate::types::Position::Static);
}

/// **`:is()`/`:not()`/`:where()` argument lists split on TOP-LEVEL commas only.**
/// A naive `split(',')` tears a nested list apart at the inner commas, so
/// `:where(:not(iframe, canvas, img, svg, video))` — the modern-reset idiom —
/// becomes a far weaker selector than written.
#[test]
fn not_with_a_comma_list_excludes_every_branch() {
    let doc = crate::html::parse_html(
        "<style>div :is(:not(a, b), c) { color: rgb(1,2,3) }</style>\
         <div><a id=x>a</a><b id=y>b</b><i id=z>i</i></div>",
    );
    let mut d = doc;
    let mut eng = crate::layout::LayoutEngine::new();
    eng.layout(&mut d, 400.0);
    fn by_id<'a>(n: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if n.attributes.get("id").map(String::as_str) == Some(id) {
            return Some(n);
        }
        for c in &n.children {
            if let Some(f) = by_id(c, id) {
                return Some(f);
            }
        }
        None
    }
    let hit = |id: &str| {
        let c = by_id(&d.root, id).unwrap().style.color;
        (c.r, c.g, c.b) == (1, 2, 3)
    };
    // `:not(a, b)` must exclude BOTH <a> and <b>; <i> matches it.
    assert!(!hit("x"), "<a> must not match :not(a, b)");
    assert!(
        !hit("y"),
        "<b> must not match :not(a, b) — the inner list was split wrong"
    );
    assert!(hit("z"), "<i> matches :not(a, b)");
}

/// `:has()` takes a selector LIST — `:has(h1, h2)` is "has an h1 OR an h2",
/// not "has an h1 containing an h2".
#[test]
fn has_with_a_comma_list_is_an_or() {
    let mut doc = crate::html::parse_html(
        "<style>section:has(h1, h2) { color: rgb(4,5,6) }</style>\
         <section id=a><h2>x</h2></section><section id=b><p>y</p></section>",
    );
    let mut eng = crate::layout::LayoutEngine::new();
    eng.layout(&mut doc, 400.0);
    fn by_id<'a>(n: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if n.attributes.get("id").map(String::as_str) == Some(id) {
            return Some(n);
        }
        for c in &n.children {
            if let Some(f) = by_id(c, id) {
                return Some(f);
            }
        }
        None
    }
    let hit = |id: &str| {
        let c = by_id(&doc.root, id).unwrap().style.color;
        (c.r, c.g, c.b) == (4, 5, 6)
    };
    assert!(hit("a"), "a section containing an h2 matches :has(h1, h2)");
    assert!(!hit("b"), "a section with neither must not match");
}

/// **`:lang()` matches on the element's language**, which comes from the
/// nearest `lang` attribute on itself or an ancestor (selectors-4 §8.2). It
/// parsed as a valid pseudo-class and then always answered `false`.
#[test]
fn lang_matches_the_inherited_language() {
    let doc = crate::tests::harness::parse_and_layout(
        "<style>:lang(fr) { color: rgb(1,2,3) }</style>\
         <div lang=fr><p id=inside>bonjour</p></div><p id=outside>hello</p>",
        400.0,
    );
    fn by_id<'a>(n: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if n.attributes.get("id").map(String::as_str) == Some(id) {
            return Some(n);
        }
        for c in &n.children {
            if let Some(f) = by_id(c, id) {
                return Some(f);
            }
        }
        None
    }
    let col = |id: &str| {
        let c = by_id(&doc.root, id).unwrap().style.color;
        (c.r, c.g, c.b)
    };
    assert_eq!(
        col("inside"),
        (1, 2, 3),
        "an element inherits lang from its ancestor"
    );
    assert_ne!(
        col("outside"),
        (1, 2, 3),
        "an element outside the lang subtree must not match"
    );
}

#[test]
fn language_ranges_work_in_cascade_queries_and_feature_checks() {
    let mut doc = crate::tests::harness::parse_and_layout(
        r#"<style>
        p:lang(fr, "de-*-DE") { color:rgb(1,2,3); }
        p:lang("*-Latn") { background-color:rgb(4,5,6); }
        p:lang("") { color:rgb(7,8,9); }
        p:lang(de, *) { color:red; }
        </style><div lang=de-Latn-DE><p id=good>good</p><div lang=""><p id=empty>empty</p></div></div>
        <p id=private lang=de-x-DE>private</p><p id=und lang=und>und</p>"#,
        400.0,
    );
    let good = doc.get_element_by_id("good").unwrap();
    let empty = doc.get_element_by_id("empty").unwrap();
    assert_eq!(
        doc.get_node(good).unwrap().style.color,
        crate::Color::rgb(1, 2, 3)
    );
    assert_eq!(
        doc.get_node(good).unwrap().style.background_color,
        crate::Color::rgb(4, 5, 6)
    );
    assert_eq!(
        doc.get_node(empty).unwrap().style.color,
        crate::Color::rgb(7, 8, 9)
    );
    for (selector, matches) in [
        (r#"#good:lang(fr, "de-*-DE")"#, true),
        (r#"#good:lang(\*-Latn)"#, true),
        (r#"#private:lang("de-*-DE")"#, false),
        (r#"#empty:lang("*")"#, false),
        (r#"#empty:lang("")"#, true),
        (r#"#und:lang("*")"#, true),
    ] {
        assert_eq!(
            doc.query_selector(selector).is_some(),
            matches,
            "{selector}"
        );
    }
    for selector in [
        ":lang",
        ":lang()",
        ":lang(en,)",
        ":lang(en fr)",
        ":lang(*)",
        ":lang(en,*)",
    ] {
        assert!(!crate::css::parse_selector(selector).valid, "{selector}");
        assert!(
            !crate::css::supports_condition_matches(&format!("selector({selector})")),
            "{selector}"
        );
    }
    for selector in [
        ":lang(fr,en)",
        r#":lang("*-Latn")"#,
        r#":lang(\*-Latn)"#,
        r#":lang("")"#,
    ] {
        assert!(crate::css::parse_selector(selector).valid, "{selector}");
        assert!(
            crate::css::supports_condition_matches(&format!("selector({selector})")),
            "{selector}"
        );
    }
    let scope = doc.get_node(good).unwrap().node_id;
    doc.set_attribute(scope, "lang", "fr");
    assert!(doc.query_selector("#good:lang(fr)").is_some());
    assert!(doc.query_selector(r#"#good:lang("*-Latn")"#).is_none());
}

#[test]
fn language_ranges_follow_parallel_and_incremental_cascade() {
    for extra_rules in [0, 1001] {
        let mut root = crate::WebCore::new("main");
        root.node_id = 1;
        root.attributes.insert("lang", "de-Latn-DE");
        for id in [2, 3] {
            let mut child = crate::WebCore::new("p");
            child.node_id = id;
            if id == 3 {
                child.attributes.insert("lang", "");
            }
            root.children.push(child);
        }
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add(
            r#"p:lang("de-*-DE"){color:red}p:lang(fr){color:green}p:lang(""){color:blue}"#,
        );
        for i in 0..extra_rules {
            sheet.parse_and_add(&format!(".unused{i}{{color:black}}"));
        }
        sheet.rebuild_index();
        crate::css::apply_cascade(&mut root, &sheet, None, 16.0);
        assert_eq!(root.children[0].style.color, crate::Color::rgb(255, 0, 0));
        assert_eq!(root.children[1].style.color, crate::Color::rgb(0, 0, 255));
        crate::css::clear_cascade_dirty(&mut root);
        root.attributes.insert("lang", "fr");
        root.cascade_dirty = true;
        crate::css::apply_cascade_incremental(
            &mut root,
            &sheet,
            None,
            16.0,
            800.0,
            600.0,
            0,
            false,
            &std::collections::HashSet::new(),
        );
        assert_eq!(root.children[0].style.color, crate::Color::rgb(0, 128, 0));
        assert_eq!(root.children[1].style.color, crate::Color::rgb(0, 0, 255));
    }
}

/// `:dir(rtl)` matches on the element's directionality.
#[test]
fn dir_matches_the_directionality() {
    let doc = crate::tests::harness::parse_and_layout(
        "<style>:dir(rtl) { color: rgb(4,5,6) }</style>\
         <div dir=rtl><p id=r>مرحبا</p></div><p id=l>hello</p>",
        400.0,
    );
    fn by_id<'a>(n: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if n.attributes.get("id").map(String::as_str) == Some(id) {
            return Some(n);
        }
        for c in &n.children {
            if let Some(f) = by_id(c, id) {
                return Some(f);
            }
        }
        None
    }
    let col = |id: &str| {
        let c = by_id(&doc.root, id).unwrap().style.color;
        (c.r, c.g, c.b)
    };
    assert_eq!(
        col("r"),
        (4, 5, 6),
        "an element in an rtl subtree matches :dir(rtl)"
    );
    assert_ne!(
        col("l"),
        (4, 5, 6),
        "an ltr element must not match :dir(rtl)"
    );
}

#[test]
fn dir_auto_matches_first_strong_text_and_inherits() {
    let doc = crate::tests::harness::parse_and_layout(
        "<style>:dir(rtl) { color: rgb(4,5,6); background-color: rgb(7,8,9) }</style>\
         <div id=outer dir=auto><span id=child>123 مرحبا</span></div>\
         <div dir=auto><span id=latin>123 hello</span></div>\
         <div dir=auto><span id=neutral>123 !</span></div>\
         <div id=excluded dir=auto><span dir=rtl>مرحبا</span><span>hello</span></div>\
         <div dir=rtl><span id=neutral_auto dir=auto>123 !</span></div>",
        400.0,
    );
    fn by_id<'a>(n: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if n.attributes.get("id").map(String::as_str) == Some(id) {
            return Some(n);
        }
        n.children.iter().find_map(|c| by_id(c, id))
    }
    let color = |id: &str| {
        let c = by_id(&doc.root, id).unwrap().style.color;
        (c.r, c.g, c.b)
    };
    assert_eq!(color("outer"), (4, 5, 6));
    assert_eq!(color("child"), (4, 5, 6));
    assert_ne!(color("latin"), (4, 5, 6));
    assert_ne!(color("neutral"), (4, 5, 6));
    assert_ne!(color("excluded"), (4, 5, 6));
    let outer_bg = by_id(&doc.root, "outer").unwrap().style.background_color;
    assert_eq!((outer_bg.r, outer_bg.g, outer_bg.b), (7, 8, 9));
    let c = by_id(&doc.root, "child").unwrap().style.background_color;
    assert_eq!((c.r, c.g, c.b), (7, 8, 9));
    let c = by_id(&doc.root, "neutral_auto")
        .unwrap()
        .style
        .background_color;
    assert_ne!((c.r, c.g, c.b), (7, 8, 9));
}

#[test]
fn bdi_without_valid_dir_uses_its_own_text_direction() {
    let doc = crate::tests::harness::parse_and_layout(
        "<style>:dir(rtl) { background-color: rgb(7,8,9) }</style>\
         <div dir=ltr><bdi id=implicit>مرحبا</bdi><bdi id=invalid dir=foo>مرحبا</bdi>\
         <bdi id=explicit dir=ltr>مرحبا</bdi></div>",
        400.0,
    );
    fn by_id<'a>(n: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if n.attributes.get("id").map(String::as_str) == Some(id) {
            return Some(n);
        }
        n.children.iter().find_map(|c| by_id(c, id))
    }
    let color = |id: &str| {
        let c = by_id(&doc.root, id).unwrap().style.background_color;
        (c.r, c.g, c.b)
    };
    assert_eq!(color("implicit"), (7, 8, 9));
    assert_eq!(color("invalid"), (7, 8, 9));
    assert_ne!(color("explicit"), (7, 8, 9));
}

#[test]
fn dir_auto_form_controls_use_value_direction() {
    let doc = crate::tests::harness::parse_and_layout(
        "<style>:dir(rtl) { background-color: rgb(7,8,9) }</style>\
         <input id=text dir=auto value='مرحبا'>\
         <textarea id=area dir=auto>مرحبا</textarea>\
         <input id=radio type=radio dir=auto value='مرحبا'>",
        400.0,
    );
    fn by_id<'a>(n: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if n.attributes.get("id").map(String::as_str) == Some(id) {
            return Some(n);
        }
        n.children.iter().find_map(|c| by_id(c, id))
    }
    let color = |id: &str| {
        let c = by_id(&doc.root, id).unwrap().style.background_color;
        (c.r, c.g, c.b)
    };
    assert_eq!(color("text"), (7, 8, 9));
    assert_eq!(color("area"), (7, 8, 9));
    assert_ne!(color("radio"), (7, 8, 9));
}

#[test]
fn dir_auto_input_value_change_updates_selector_match() {
    let mut frame = crate::frame::EngineFrame::new(
        crate::html::parse_html(
            "<style>input:dir(rtl) { background-color: rgb(7,8,9) }</style>\
             <input id=field dir=auto value='hello'>",
        ),
        400.0,
        300.0,
    );
    let id = frame.doc.get_element_by_id("field").unwrap();
    let background = |frame: &crate::frame::EngineFrame| {
        let c = frame.doc.find_webcore(id).unwrap().style.background_color;
        (c.r, c.g, c.b)
    };
    frame.update_frame();
    assert_ne!(background(&frame), (7, 8, 9));

    frame.doc.set_value(id, "مرحبا");
    frame.update_frame();
    assert_eq!(background(&frame), (7, 8, 9));

    frame.doc.set_value(id, "hello");
    frame.update_frame();
    assert_ne!(background(&frame), (7, 8, 9));
}

#[test]
fn dir_auto_descendant_text_change_updates_ancestor_and_child() {
    let mut frame = crate::frame::EngineFrame::new(
        crate::html::parse_html(
            "<style>:dir(rtl) { background-color: rgb(7,8,9) }</style>\
             <div id=outer dir=auto><span id=child>hello</span></div>",
        ),
        400.0,
        300.0,
    );
    let outer = frame.doc.get_element_by_id("outer").unwrap();
    let child = frame.doc.get_element_by_id("child").unwrap();
    let background = |frame: &crate::frame::EngineFrame, id| {
        let c = frame.doc.find_webcore(id).unwrap().style.background_color;
        (c.r, c.g, c.b)
    };
    frame.update_frame();
    assert_ne!(background(&frame, outer), (7, 8, 9));
    assert_ne!(background(&frame, child), (7, 8, 9));

    frame.doc.set_text_content(child, "مرحبا");
    frame.update_frame();
    assert_eq!(background(&frame, outer), (7, 8, 9));
    assert_eq!(background(&frame, child), (7, 8, 9));
}

#[test]
fn telephone_input_defaults_to_ltr_in_rtl_parent() {
    let doc = crate::tests::harness::parse_and_layout(
        "<style>input:dir(ltr) { background-color: rgb(7,8,9) }</style>\
         <div dir=rtl><input id=phone type=tel><input id=invalid type=tel dir=foo>\
         <input id=text type=text></div>",
        400.0,
    );
    fn by_id<'a>(n: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if n.attributes.get("id").map(String::as_str) == Some(id) {
            return Some(n);
        }
        n.children.iter().find_map(|c| by_id(c, id))
    }
    let background = |id: &str| {
        let n = by_id(&doc.root, id).unwrap();
        let c = n.style.background_color;
        ((c.r, c.g, c.b), n.style.direction)
    };
    assert_eq!(background("phone"), ((7, 8, 9), Direction::LTR));
    assert_eq!(background("invalid"), ((7, 8, 9), Direction::LTR));
    assert_ne!(background("text").0, (7, 8, 9));
}

#[test]
fn open_and_closed_match_details_state() {
    let doc = crate::tests::harness::parse_and_layout(
        "<style>details:open { color: rgb(1,2,3) } details:closed { background-color: rgb(4,5,6) }</style>\
         <details id=o open><summary>open</summary></details>\
         <details id=c><summary>closed</summary></details>",
        400.0,
    );
    fn by_id<'a>(n: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if n.attributes.get("id").map(String::as_str) == Some(id) {
            return Some(n);
        }
        for c in &n.children {
            if let Some(f) = by_id(c, id) {
                return Some(f);
            }
        }
        None
    }
    let open = by_id(&doc.root, "o").unwrap();
    let closed = by_id(&doc.root, "c").unwrap();
    assert_eq!(
        (open.style.color.r, open.style.color.g, open.style.color.b),
        (1, 2, 3)
    );
    assert_ne!(
        (
            closed.style.color.r,
            closed.style.color.g,
            closed.style.color.b
        ),
        (1, 2, 3)
    );
    assert_eq!(
        (
            closed.style.background_color.r,
            closed.style.background_color.g,
            closed.style.background_color.b
        ),
        (4, 5, 6)
    );
}

#[test]
fn target_and_target_within_match_document_fragment() {
    let mut doc = crate::html::parse_html_with_base(
        "<style>\
             :target { color: rgb(1,2,3) }\
             section:target-within { background-color: rgb(4,5,6) }\
         </style>\
         <section id=outer><p id=hit>target</p></section>\
         <section id=other><p>other</p></section>",
        "https://example.test/page#hit",
    );
    crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);

    fn by_id<'a>(n: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
        if n.attributes.get("id").map(String::as_str) == Some(id) {
            return Some(n);
        }
        for c in &n.children {
            if let Some(f) = by_id(c, id) {
                return Some(f);
            }
        }
        None
    }

    let target = by_id(&doc.root, "hit").unwrap();
    let outer = by_id(&doc.root, "outer").unwrap();
    let other = by_id(&doc.root, "other").unwrap();
    assert_eq!(
        (
            target.style.color.r,
            target.style.color.g,
            target.style.color.b
        ),
        (1, 2, 3)
    );
    assert_eq!(
        (
            outer.style.background_color.r,
            outer.style.background_color.g,
            outer.style.background_color.b
        ),
        (4, 5, 6)
    );
    assert_ne!(
        (
            other.style.background_color.r,
            other.style.background_color.g,
            other.style.background_color.b
        ),
        (4, 5, 6)
    );
}

#[test]
fn local_link_matches_same_document_urls() {
    let mut doc = crate::html::parse_html_with_base(
        "<style>\
             a:local-link { color: rgb(1,2,3) }\
         </style>\
         <a id=hash href=\"#section\">hash</a>\
         <a id=absolute href=\"https://example.test/dir/page.html?x=1#other\">absolute</a>\
         <a id=query href=\"https://example.test/dir/page.html?x=2#section\">query</a>\
         <a id=other href=\"https://example.test/dir/other.html#section\">other</a>",
        "https://example.test/dir/page.html?x=1#section",
    );
    crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);

    fn color_of(doc: &crate::types::Document, id: &str) -> (u8, u8, u8) {
        fn by_id<'a>(n: &'a crate::types::WebCore, id: &str) -> Option<&'a crate::types::WebCore> {
            if n.attributes.get("id").map(String::as_str) == Some(id) {
                return Some(n);
            }
            for c in &n.children {
                if let Some(f) = by_id(c, id) {
                    return Some(f);
                }
            }
            None
        }
        let style = &by_id(&doc.root, id).unwrap().style;
        (style.color.r, style.color.g, style.color.b)
    }

    assert_eq!(color_of(&doc, "hash"), (1, 2, 3));
    assert_eq!(color_of(&doc, "absolute"), (1, 2, 3));
    assert_ne!(color_of(&doc, "query"), (1, 2, 3));
    assert_ne!(color_of(&doc, "other"), (1, 2, 3));
}
