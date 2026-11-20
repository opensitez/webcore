use super::*;
use crate::types::{ComputedStyle, ContainerType};

fn matches(condition: &str, style: Option<&ComputedStyle>, kind: ContainerType) -> bool {
    evaluate_container_with_context(condition, 200.0, 100.0, kind, style,
        800.0, 400.0, Some(20.0))
}

#[test]
fn container_unknown_features_survive_negation_and_eager_boolean_support_checks() {
    let mut style = ComputedStyle::default();
    std::sync::Arc::make_mut(&mut style.custom_props).insert("--on".into(), "ready".into());
    for query in [
        "not style(unknown-property:red)",
        "NOT style(unknown-property:red)",
        "style(not (unknown-property:red))",
        "not not style(unknown-property:red)",
        "style((--on:ready) or (unknown-property:red))",
        "style((unknown-property:red) or (--on:ready))",
        "not (style(--absent) and style(unknown-property:red))",
        "not (style(unknown-property:red) and style(--absent))",
        "(style(--on:ready) or style(unknown-property:red))",
        "style(not ((--on:ready) and (unknown-property:red)))",
        "not style(font:16px serif)",
        "style(not (width:1cqi))",
        "not (imaginary-feature:1)",
        "((width > 10px) or (imaginary-feature:1))",
        "not ((width > 500px) and (imaginary-feature:1))",
    ] {
        assert!(!matches(query, Some(&style), ContainerType::Size), "{query}");
    }
    for query in ["not style(--absent)", "style(not (--on:other))",
        "not style(color:blue)", "(style(--on:ready) and (width > 10px))",
        "((width > 10px) and (height < 500px))"]
    {
        assert!(matches(query, Some(&style), ContainerType::Size), "{query}");
    }
    assert!(!matches("not style(--absent)", None, ContainerType::Size));
    assert!(!matches("not (width > 500px)", Some(&style), ContainerType::Normal));
}

#[test]
fn container_unknown_comma_branches_remain_independent() {
    let style = ComputedStyle::default();
    for query in [
        "not style(unknown-property:red), (width > 10px)",
        "(width > 10px), not style(unknown-property:red)",
        "style(unknown-property:red), style(color:black)",
    ] {
        assert!(matches(query, Some(&style), ContainerType::Size), "{query}");
    }
    assert!(!matches("style(unknown-property:red), (width > 500px)", Some(&style), ContainerType::Size));
}

#[test]
fn container_boolean_properties_use_initial_values_not_presence() {
    let mut style = ComputedStyle::default();
    for query in ["style(display)", "style(position)", "style(padding)", "style(margin)"] {
        assert!(!matches(query, Some(&style), ContainerType::Normal), "{query}");
    }
    super::apply_property(&mut style, "display", "block");
    super::apply_property(&mut style, "padding-left", "12px");
    for query in ["style(display)", "style(DISPLAY)", r"style(d\69 splay)",
        "style(padding)", "style((display) and (padding) and (not (position)))"]
    {
        assert!(matches(query, Some(&style), ContainerType::Normal), "{query}");
    }
    for query in ["not style(future-property)", "style(not (font))",
        "style((display) or (future-property))"]
    {
        assert!(!matches(query, Some(&style), ContainerType::Normal), "{query}");
    }
    super::apply_property(&mut style, "padding-left", "initial");
    assert!(!matches("style(padding)", Some(&style), ContainerType::Normal));
}

#[test]
fn container_boolean_property_document_updates_match_initial_baselines() {
    let mut doc = crate::parse_html(r#"<!doctype html><style>
        #panel { container-name:panel; }
        #target { color:red; }
        @container panel style((display) and (padding) and (not (position))) { #target { color:green; } }
        </style><div id=panel><div id=target>Target</div></div>"#);
    let panel = doc.get_element_by_id("panel").unwrap();
    let target = doc.get_element_by_id("target").unwrap();
    let mut engine = crate::layout::LayoutEngine::new();
    engine.viewport_h = 400.0;
    for (display, padding, position, expected) in [
        ("block", "0px", "static", crate::Color::rgb(255, 0, 0)),
        ("block", "12px", "static", crate::Color::rgb(0, 128, 0)),
        ("block", "12px", "relative", crate::Color::rgb(255, 0, 0)),
        ("inline", "12px", "static", crate::Color::rgb(255, 0, 0)),
        ("block", "12px", "static", crate::Color::rgb(0, 128, 0)),
    ] {
        doc.set_style_property(panel, "display", display);
        doc.set_style_property(panel, "padding-left", padding);
        doc.set_style_property(panel, "position", position);
        engine.layout(&mut doc, 800.0);
        assert_eq!(doc.get_computed_style(target).unwrap().text.color, expected,
            "{display}/{padding}/{position}");
        engine.layout(&mut doc, 800.0);
        assert_eq!(doc.get_computed_style(target).unwrap().text.color, expected);
    }
}

#[test]
fn container_unknown_document_rules_do_not_match_via_not_or_short_circuit() {
    let mut doc = crate::parse_html(r#"<!doctype html><style>
        #panel { container-name:panel; --on:ready; }
        .target { color:red; }
        @container panel not style(unknown-property:red) { .blocked { color:blue; } }
        @container panel style((--on:ready) or (unknown-property:red)) { .blocked { color:blue; } }
        @container panel not style(unknown-property:red), panel style(--on:ready) { .allowed { color:green; } }
        </style><div id=panel><div id=blocked class="target blocked">Blocked</div>
        <div id=allowed class="target allowed">Allowed</div></div>"#);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.viewport_h = 400.0;
    for width in [800.0, 600.0, 800.0] {
        engine.layout(&mut doc, width);
        assert_eq!(doc.get_computed_style(doc.get_element_by_id("blocked").unwrap()).unwrap().text.color,
            crate::Color::rgb(255, 0, 0));
        assert_eq!(doc.get_computed_style(doc.get_element_by_id("allowed").unwrap()).unwrap().text.color,
            crate::Color::rgb(0, 128, 0));
    }
}

/// css-conditional-5 §5.2 (WPT at-container-style-parsing): a `style()` body
/// outside the `<style-query>` grammar is `<general-enclosed>`, so
/// `(X) or (not (X))` stays unknown; grammatical bodies stay known.
#[test]
fn container_style_general_enclosed_bodies_evaluate_unknown() {
    let style = ComputedStyle::default();
    let tautology = |condition: &str| format!("({condition}) or (not ({condition}))");
    for condition in ["style(--foo: bar;)", "style(style(--foo: bar))", "style(10px < 10em > 10)",
        "style( < 10em)", "style(10px < 10em !)", "style(10px ! < 10em)",
        "style((--a: 1) and (--b: 2) or (--c: 3))"]
    {
        assert!(!matches(&tautology(condition), Some(&style), ContainerType::Normal), "{condition}");
        assert!(!super::style_query_is_known(&condition["style(".len()..condition.len() - 1]), "{condition}");
    }
    for condition in ["style(--my-prop: foo)", "style(--my-prop: foo - bar ())",
        "style(not ((--foo: calc(10px + 2em)) and ((--foo: url(x)))))",
        "style((--foo: bar) or (--bar: 10px))", "style(--my-prop:)", "style(--my-prop: )",
        "style(--foo: bar !important)", "style(--foo)", "style(--my-prop: attr(data-foo))",
        "style(--foo >= --bar)", "style(--foo = --bar)", "style(10px > 10em)", "style(10px = --bar)",
        "style(10px <= calc(10em + 20em))", "style(--foo < --bar <= --baz)",
        "style(--foo >= --bar > --baz)", "style(10px < 10em < 10)", "style(var(--p) < calc(100 + 200))",
        "style(attr(data-foo type(<number>)) < var(--p) < var(--q))", "style(--foo < initial)",
        "style(10px <= env(safe-area-inset-top) < 20px)", "style(--x: a and b)"]
    {
        assert!(super::style_query_is_known(&condition["style(".len()..condition.len() - 1]), "{condition}");
    }
}

/// css-values-5 §7.7 / css-conditional-5 §5.2 (WPT style-query-custom-attr-change,
/// style-query-attr-change-svg, query-evaluation-style): `attr()` in a
/// `style()` value reads the query container's attributes, and an attribute
/// change on the container re-answers the query.
#[test]
fn container_style_query_attr_reads_the_query_container() {
    let mut doc = crate::parse_html(r#"<!doctype html><style>
        #target { color:red; }
        @container style(--p: attr(data-v)) { #target { color:green; } }
        @container style(1px < attr(data-len type(<length>)) < 10px) { #target { background-color:green; } }
        #c { --p: "yes" }
        </style><div id=c data-v=no data-len=50px><div id=target>T</div></div>"#);
    let c = doc.get_element_by_id("c").unwrap();
    let target = doc.get_element_by_id("target").unwrap();
    let mut engine = crate::layout::LayoutEngine::new();
    engine.viewport_h = 400.0;
    engine.layout(&mut doc, 800.0);
    let style = |doc: &crate::Document| doc.get_computed_style(target).unwrap().clone();
    assert_eq!(style(&doc).text.color, crate::Color::rgb(255, 0, 0));
    doc.set_attribute(c, "data-v", "yes");
    doc.set_attribute(c, "data-len", "5px");
    engine.layout(&mut doc, 800.0);
    assert_eq!(style(&doc).text.color, crate::Color::rgb(0, 128, 0));
    assert_eq!(style(&doc).background.background_color, crate::Color::rgb(0, 128, 0));
}

/// WPT style-query-registered-custom-root-relative-units-change: `rlh` in a
/// `style()` value follows a change of the root's line height (the
/// container's own style, under a body with its own line height, does not
/// change).
#[test]
fn container_style_query_rlh_follows_root_line_height_changes() {
    let mut doc = crate::parse_html(r#"<!doctype html><style>
        @property --length { syntax: "<length>"; initial-value: 0px; inherits: false; }
        :root, body { font-size: 16px; line-height: 20px; }
        #c { --length: 100px; }
        #t1, #t2 { color: red; }
        @container style(--length: 10rem) { #t1 { color: green; } }
        @container style(--length: 10rlh) { #t2 { color: green; } }
        </style><div id=c><div id=t1>1</div><div id=t2>2</div></div>"#);
    let root = doc.document_element().unwrap();
    let color = |doc: &crate::Document, id: &str|
        doc.get_computed_style(doc.get_element_by_id(id).unwrap()).unwrap().text.color;
    let mut engine = crate::layout::LayoutEngine::new();
    engine.viewport_h = 400.0;
    engine.layout(&mut doc, 800.0);
    assert_eq!((color(&doc, "t1"), color(&doc, "t2")), (crate::Color::rgb(255, 0, 0), crate::Color::rgb(255, 0, 0)));
    doc.set_style_property(root, "font-size", "10px");
    engine.layout(&mut doc, 800.0);
    assert_eq!(color(&doc, "t1"), crate::Color::rgb(0, 128, 0), "rem");
    doc.set_style_property(root, "line-height", "10px");
    engine.layout(&mut doc, 800.0);
    let first = (color(&doc, "t2"), doc.stylesheet.root_line_height.get());
    engine.layout(&mut doc, 800.0);
    assert_eq!(color(&doc, "t2"), crate::Color::rgb(0, 128, 0), "rlh (first {first:?})");
    assert_eq!(first.0, crate::Color::rgb(0, 128, 0), "rlh after one layout (first {first:?})");
}
