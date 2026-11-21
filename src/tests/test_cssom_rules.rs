//! CSSOM rule objects for `@page` / margin rules (css-page-3 §8) and
//! `@counter-style` (css-counter-styles-3 §9.2). Expected strings are
//! Chrome 155's; setter rejections follow WPT `css-counter-styles/cssom`.

use crate::css::cssom_rules::{COUNTER_STYLE_RULE, MARGIN_RULE, PAGE_RULE};
use crate::css::Stylesheet;

fn sheet(css: &str) -> Stylesheet {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add_author(css);
    sheet
}

#[test]
fn page_rule_objects_serialize_and_mutate_like_cssom() {
    let mut sheet = sheet(r#"@page :first { margin: 1in; size: a4; @top-left { content: "x"; } }
        @page { }
        @page named:left { margin-top: 2cm !important; }"#);
    assert_eq!(sheet.page_rules.len(), 3, "an empty @page rule is kept");
    let texts: Vec<String> = sheet.page_rules.iter().map(|rule| rule.css_text()).collect();
    assert_eq!(texts, [r#"@page :first { margin: 1in; size: a4; @top-left { content: "x"; } }"#,
        "@page { }", "@page named:left { margin-top: 2cm !important; }"]);
    let first = &mut sheet.page_rules[0];
    assert_eq!(first.rule_type(), PAGE_RULE);
    assert_eq!(first.selector_text(), ":first");
    assert_eq!(first.style_css_text(), "margin: 1in; size: a4;");
    assert_eq!(first.css_rules().len(), 1);
    let margin = &first.css_rules()[0];
    assert_eq!((margin.rule_type(), margin.margin_name()), (MARGIN_RULE, "top-left"));
    assert_eq!(margin.css_text(), r#"@top-left { content: "x"; }"#);
    let margin = &mut first.css_rules_mut()[0];
    assert!(margin.set_style_property("content", r#""updated""#, ""));
    assert_eq!(margin.style_property_value("content"), r#""updated""#);

    assert!(first.set_selector_text("foo:right"));
    assert_eq!(first.selector_text(), "foo:right");
    assert!(!first.set_selector_text("foo bar"), "whitespace inside a page selector");
    assert_eq!(first.selector_text(), "foo:right");

    assert!(!first.set_style_property("size", "bogus", ""), "Chrome ignores an invalid size");
    assert_eq!(first.style_property_value("size"), "a4");
    assert!(first.set_style_property("margin-left", "3px", "important"));
    assert_eq!(first.style_property_priority("margin-left"), "important");
    assert!(first.set_style_property("color", "red", ""));
    assert_eq!(first.style_property_value("color"), "red");
    assert!(!first.set_style_property("color", "nonsense-color", ""));
    assert_eq!(first.remove_style_property("color"), "red");
    assert_eq!(first.style_property_value("color"), "");
    assert_eq!(sheet.page_rules[2].style_property_priority("margin-top"), "important");

    // The page context sees CSSOM changes.
    let page = crate::css::page::PageInfo::nth(0, false);
    assert!(sheet.page_rules[1].set_style_property("size", "200px 300px", ""));
    let resolved = sheet.resolve_page(&page);
    assert_eq!((resolved.width, resolved.height), (200.0, 300.0));
}

#[test]
fn counter_style_rule_objects_follow_the_idl_setters() {
    let mut sheet = sheet(r#"@counter-style foo { system: fixed 3; symbols: A "B" C; suffix: ") "; range: 1  5, 7 infinite; }
        @counter-style alpha { system: alphabetic; symbols: A B C; }
        @counter-style add { system: additive; additive-symbols: 2 C, 1 B, 0 A; }
        @counter-style ext { system: extends decimal; }"#);
    let rule = &mut sheet.counter_styles[0];
    assert_eq!(rule.rule_type(), COUNTER_STYLE_RULE);
    assert_eq!(rule.css_text(), r#"@counter-style foo { system: fixed 3; symbols: A "B" C; suffix: ") "; range: 1 5, 7 infinite; }"#);
    assert_eq!(rule.counter_style_name(), "foo");
    assert_eq!(rule.descriptor("system"), "fixed 3");
    assert_eq!(rule.descriptor("symbols"), r#"A "B" C"#);
    assert_eq!(rule.descriptor("prefix"), "");

    // name (WPT cssom-name-setter-invalid / -getter; Chrome lowercases predefined names).
    for invalid in ["", "123", "initial", "inherit", "unset", "none", "disc", "DISC", "decimal"] {
        assert!(!rule.set_counter_style_name(invalid), "{invalid:?}");
    }
    assert!(rule.set_counter_style_name("Bar"));
    assert_eq!(rule.counter_style_name(), "Bar");
    assert!(rule.set_counter_style_name("Lower-Roman"));
    assert_eq!(rule.counter_style_name(), "lower-roman");

    // system (WPT cssom-system-setter-*): same family only.
    for invalid in ["123", "extends none", "extends decimal decimal", "numeric", "extends lower-roman"] {
        assert!(!rule.set_descriptor("system", invalid), "{invalid:?}");
    }
    assert!(rule.set_descriptor("system", "fixed"));
    assert_eq!(rule.descriptor("system"), "fixed 1");
    assert!(sheet.counter_styles[3].set_descriptor("system", "extends upper-alpha"));
    let rule = &mut sheet.counter_styles[0];

    // prefix/suffix, pad, negative, range, fallback invalid values.
    for (name, invalid) in [("prefix", r#""(" "(""#), ("prefix", ")"), ("prefix", "123"),
        ("suffix", "("), ("pad", r#"-1 "0""#), ("pad", "3"), ("pad", r#"3 "X" "Y""#),
        ("negative", "X Y Z"), ("range", "1 2 3"), ("range", "3 1"), ("range", "1 infinity"),
        ("fallback", "none"), ("fallback", "lower-roman upper-roman"), ("symbols", ""), ("symbols", "1 2 *")]
    {
        assert!(!rule.set_descriptor(name, invalid), "{name}: {invalid:?}");
    }
    assert!(rule.set_descriptor("symbols", "X"), "fixed takes one symbol");
    assert!(rule.set_descriptor("prefix", r#""(""#));
    assert_eq!(rule.css_text(), r#"@counter-style lower-roman { system: fixed 1; symbols: X; prefix: "("; suffix: ") "; range: 1 5, 7 infinite; }"#);
    assert!(rule.prefix.is_some(), "typed descriptors recompile");

    assert!(!sheet.counter_styles[1].set_descriptor("symbols", "A"), "alphabetic needs two symbols");
    assert!(!sheet.counter_styles[1].set_descriptor("additive-symbols", "1 A"), "not additive");
    for invalid in ["", "A B C", "1 B, 2 C, 0 A", "2 C C, 1 B, 0 A"] {
        assert!(!sheet.counter_styles[2].set_descriptor("additive-symbols", invalid), "{invalid:?}");
    }
    assert!(sheet.counter_styles[2].set_descriptor("additive-symbols", "3 D, 0 Z"));
    assert!(!sheet.counter_styles[3].set_descriptor("symbols", "A B"), "extends takes no symbols");
}

#[test]
fn document_counter_style_rule_changes_restyle_markers() {
    let mut r = crate::Renderer::new();
    let mut doc = r.load_html("<!doctype html><style>@counter-style foo { system: cyclic; symbols: A; suffix: ' '; }\
        @counter-style ext { system: extends decimal; suffix: ' '; }\
        li { list-style-type: foo } #e, #f { list-style-type: ext } #b { list-style-type: bar }</style>\
        <ol><li id=li>x</li><li id=b>y</li></ol><ol><li id=e>z</li></ol>", 400.0);
    let li = doc.get_element_by_id("li").unwrap();
    let marker_of = |doc: &mut crate::Document, name: &str| {
        let _ = doc.computed_style_property(li, "color");
        crate::tests::harness::find_box(&doc.root, &|node| node.attributes.get("id").is_some_and(|id| id == name))
            .unwrap().style.marker_content.clone()
    };
    let marker = |doc: &mut crate::Document| marker_of(doc, "li");
    assert_eq!(marker(&mut doc), "A ");
    assert_eq!(doc.counter_style_rules().len(), 2);
    assert_eq!(doc.with_counter_style_rule(0, |rule| rule.set_descriptor("symbols", "Z")), Some(true));
    assert_eq!(marker(&mut doc), "Z ");
    assert_eq!(marker_of(&mut doc, "e"), "1 ");
    assert_eq!(doc.with_counter_style_rule(1, |rule| rule.set_descriptor("system", "extends upper-alpha")), Some(true));
    assert_eq!(marker_of(&mut doc, "e"), "A ", "extends now names upper-alpha");
    // An undefined name is `decimal` (css-counter-styles-3 §3).
    let undefined = marker_of(&mut doc, "b");
    assert_eq!(undefined, "2. ", "bar is undefined");
    assert_eq!(doc.with_counter_style_rule(0, |rule| rule.set_counter_style_name("bar")), Some(true));
    assert_eq!(marker_of(&mut doc, "b"), "Z ", "the renamed rule defines bar");
    assert_eq!(marker(&mut doc), "1. ", "foo is gone: decimal");
    assert_eq!(doc.with_counter_style_rule(2, |_| ()), None);
}

#[test]
fn position_try_rule_objects_accept_only_position_try_properties() {
    // Expected strings are Chrome 155's; the `!important` and disallowed
    // property rejections follow WPT css-anchor-position
    // at-position-try-cssom / at-position-try-allowed-declarations.
    let mut sheet = sheet(r#"@position-try --a { top: anchor(bottom); color: red; left: anchor(--x right); margin: 1px 2px; }
        @position-try --b { }"#);
    assert_eq!(sheet.position_try.len(), 2);
    let rule = &mut sheet.position_try[0];
    assert_eq!(rule.rule_type(), crate::css::cssom_rules::UNTYPED_RULE);
    assert_eq!(rule.rule_name(), "--a");
    assert_eq!(rule.css_text(), "@position-try --a { top: anchor(bottom); left: anchor(--x right); margin: 1px 2px; }");
    assert_eq!(rule.style_property_value("color"), "", "a disallowed property is dropped at parse time");
    assert_eq!(rule.style_property_value("top"), "anchor(bottom)");

    assert!(!rule.set_style_property("color", "red", ""));
    assert!(!rule.set_style_property("width", "10px", "important"));
    assert!(!rule.set_style_property("width", "bogus", ""));
    assert!(rule.set_style_property("width", "10px", ""));
    assert_eq!(rule.style_css_text(), "top: anchor(bottom); left: anchor(--x right); margin: 1px 2px; width: 10px;");
    assert_eq!(rule.remove_style_property("top"), "anchor(bottom)");
    assert_eq!(rule.style_property_value("top"), "");
    rule.set_style_css_text("color: red; top: 10px;");
    assert_eq!(rule.style_css_text(), "top: 10px;");
    assert_eq!(sheet.position_try[1].css_text(), "@position-try --b { }");
}

#[test]
fn position_try_rule_edits_restyle_anchored_boxes() {
    let html = r#"<style>
        body { margin: 0 }
        #anchor { anchor-name: --x; position: absolute; left: 100px; top: 50px; width: 40px; height: 20px }
        #t { position: absolute; position-anchor: --x; position-try-fallbacks: --f; width: 10px; height: 10px;
             left: 1000px; top: 0 }
        @position-try --f { left: anchor(left); top: anchor(bottom); }
    </style><div id=anchor></div><div id=t></div>"#;
    let mut frame = crate::frame::EngineFrame::new(crate::parse_html(html), 400.0, 300.0);
    frame.update_frame();
    let at = |frame: &crate::frame::EngineFrame| {
        let rect = frame.doc.find_webcore(frame.doc.get_element_by_id("t").unwrap()).unwrap().layout.border_rect;
        (rect.x, rect.y)
    };
    assert_eq!(at(&frame), (100.0, 70.0), "the fallback applies when the base overflows");
    assert_eq!(frame.doc.with_position_try_rule(0, |rule| rule.set_style_property("top", "anchor(top)", "")), Some(true));
    frame.update_frame();
    assert_eq!(at(&frame), (100.0, 50.0));
    assert_eq!(frame.doc.with_position_try_rule(0, |rule| rule.set_style_property("color", "red", "")), Some(false));
}
