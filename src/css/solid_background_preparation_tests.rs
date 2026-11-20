use super::solid_background_probe::Scope;
use crate::css::{apply_cascade_vp, apply_css_value, apply_property, properties::PropertyId,
    rule::pre_parse_value, Stylesheet};
use crate::types::{Color, ComputedStyle, CssValue, WebCore};

fn sheet(css: &str) -> Stylesheet {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add_author(css);
    sheet.rebuild_index();
    sheet
}

fn node(id: u32, tag: &str) -> WebCore {
    let mut node = WebCore::new(tag);
    node.node_id = id;
    node.attributes.insert("id", format!("node-{id}"));
    node.attributes.insert("class", "item");
    if tag == "a" { node.attributes.insert("href", "/target"); }
    node
}

fn assert_tree(actual: &WebCore, expected: &WebCore) {
    assert_eq!(actual.tag, expected.tag);
    assert_eq!(actual.attributes, expected.attributes);
    assert_eq!(actual.text, expected.text);
    assert_eq!(actual.style.as_ref(), expected.style.as_ref(),
        "complete style, ownership, rare, state and pseudo values: {} {:?}",
        actual.tag, actual.attributes.get("id"));
    assert_eq!(actual.children.len(), expected.children.len());
    for (actual, expected) in actual.children.iter().zip(&expected.children) {
        assert_tree(actual, expected);
    }
}

#[test]
fn solid_background_typed_exact_color_parser_and_raw_application_work() {
    let mut input = WebCore::new("main");
    input.node_id = 1;
    for id in 2..66 { input.children.push(node(id, "p")); }
    let mut runs = Vec::new();
    for raw in [false, true] {
        let scope = Scope::enter(raw);
        let value = pre_parse_value(PropertyId::Background, "#123456");
        assert_eq!(scope.work(), [usize::from(!raw), 0]);
        assert!(matches!((&value, raw), (CssValue::Color(_), false) | (CssValue::Raw(_), true)));
        let sheet = sheet(".item { background:#123456 }");
        assert_eq!(sheet.rules.len(), 1, "serial cascade and TLS counter fixture");
        let mut tree = input.clone();
        let mut outputs = Vec::new();
        for _ in 0..3 {
            scope.reset();
            apply_cascade_vp(&mut tree, &sheet, None, 16.0, 800.0, 600.0, 0, false);
            assert_eq!(scope.work(), if raw { [192, 64] } else { [0, 0] },
                "three color parser entries and one raw shorthand per matched element");
            for child in &tree.children {
                assert_eq!(child.style.background.background_color, Color::rgb(0x12, 0x34, 0x56));
            }
            outputs.push(tree.clone());
        }
        runs.push(outputs);
    }
    for (actual, expected) in runs[0].iter().zip(&runs[1]) { assert_tree(actual, expected); }
}

#[test]
fn solid_background_typed_reuses_exact_reset_and_preserves_blend_and_other_properties() {
    let mut seed = ComputedStyle::default();
    for (prop, value) in [
        ("color", "#987654"), ("font-size", "22px"), ("opacity", ".7"),
        ("background", "url(a.png) left top / 30px 40px no-repeat fixed padding-box, linear-gradient(red,blue) center / cover repeat content-box"),
        ("background-blend-mode", "multiply, screen"),
        ("background-color", "currentColor"), ("margin", "1px 2px"),
    ] { apply_property(&mut seed, prop, value); }
    assert!(!seed.rare().additional_background_layers.is_empty(), "multilayer seed required");
    assert!(seed.rare().current_color_props != 0, "deferred currentColor seed required");
    for source in ["red", "transparent", "#12345678", "rgb(10 20 30 / .5)", "hsl(120 50% 50%)", "Red/**/"] {
        let _scope = Scope::enter(false);
        let prepared = pre_parse_value(PropertyId::Background, source);
        assert!(matches!(prepared, CssValue::Color(_)), "must actually take typed path: {source}");
        let mut typed = seed.clone();
        let mut raw = seed.clone();
        apply_css_value(&mut typed, PropertyId::Background, &prepared);
        apply_property(&mut raw, "background", source);
        assert_eq!(typed, raw, "full reset/currentColor/blend parity: {source}");
        assert!(typed.background.background_image_url.is_empty());
        assert!(typed.rare().additional_background_layers.is_empty());
        assert_eq!(typed.background.background_blend_mode, seed.background.background_blend_mode);
        assert_eq!(typed.rare().background_list_lengths, raw.rare().background_list_lengths);
    }
}

#[test]
fn solid_background_typed_contextual_composite_and_invalid_sources_stay_raw() {
    let _scope = Scope::enter(false);
    for source in [
        "currentColor", "Canvas", "light-dark(red, blue)", "var(--bg)",
        "env(example, red)", "red blue", "red, blue", "rgb(1,2)",
        "url(a.png)", "linear-gradient(red,blue)", "red no-repeat", "none",
        "inherit", "initial", "unset", "revert", "revert-layer",
    ] {
        assert!(matches!(pre_parse_value(PropertyId::Background, source), CssValue::Raw(_)),
            "leave existing shorthand handling unchanged: {source}");
    }
}

fn canonical_runs(input: &WebCore, css: &str, raw: bool) -> Vec<WebCore> {
    let _scope = Scope::enter(raw);
    let mut sheet = sheet(css);
    let mut tree = input.clone();
    let mut out = Vec::new();
    for (width, height) in [(640.0, 480.0), (640.0, 480.0), (1024.0, 768.0)] {
        apply_cascade_vp(&mut tree, &sheet, None, 16.0, width, height, 0, false);
        out.push(tree.clone());
    }
    // Normal authoritative author publication, including a warm source change.
    sheet.parse_and_add_author(".item { background:#abcdef !important }");
    sheet.rebuild_index();
    apply_cascade_vp(&mut tree, &sheet, None, 16.0, 1024.0, 768.0, 0, false);
    out.push(tree);
    out
}

#[test]
fn solid_background_typed_canonical_full_style_layers_order_vars_state_pseudo_parity() {
    let mut input = WebCore::new("main");
    input.node_id = 1;
    for (id, tag) in [(2, "a"), (3, "button"), (4, "input")] {
        input.children.push(node(id, tag));
    }
    for source in ["#123456", "transparent", "rgb(10 20 30 / .5)", "red/**/",
        "var(--bg)", "var(--missing, blue)", "var(--missing)", "red blue",
        "Canvas", "light-dark(red,blue)", "inherit", "initial", "unset", "revert", "revert-layer"]
    {
        let css = format!(r#"
            @layer base, theme;
            main {{ --bg:#226644; color:#987654; color-scheme:dark }}
            @layer base {{ .item {{ background:url(a.png) left / cover no-repeat, linear-gradient(red,blue) }} }}
            @layer theme {{ .item {{
                background-blend-mode:multiply,screen;
                background-color:currentColor; background:{source};
            }} }}
            .item {{ --alpha:.8; opacity:var(--alpha); background:{source} !important }}
            .item:hover {{ background:blue }}
            .item:visited {{ background:#abcdef }}
            .item::before {{ content:'x'; background:{source}; background-color:currentColor }}
            .item::after {{ content:'y'; background:red; background-position:20% 30% }}
        "#);
        let actual = canonical_runs(&input, &css, false);
        let expected = canonical_runs(&input, &css, true);
        for (actual, expected) in actual.iter().zip(&expected) { assert_tree(actual, expected); }
        assert_tree(&actual[0], &actual[1]);
        assert!(actual[0].children[0].style.hover_style.is_some());
        assert!(actual[0].children[0].style.before_style.is_some());
    }
    for inline in ["background:red", "background:var(--bg)", "background:blue !important",
        "background-color:currentColor; background:transparent; background-image:url(last.png)"]
    {
        let mut input = input.clone();
        input.children[0].attributes.insert("style", inline);
        let css = "main { --bg:red } .item { background:green !important }";
        let actual = canonical_runs(&input, css, false);
        let expected = canonical_runs(&input, css, true);
        for (actual, expected) in actual.iter().zip(&expected) { assert_tree(actual, expected); }
    }
}

#[test]
fn solid_background_typed_probe_scopes_restore_oracle_and_work() {
    let outer = Scope::enter(false);
    assert!(matches!(pre_parse_value(PropertyId::Background, "red"), CssValue::Color(_)));
    assert_eq!(outer.work(), [1, 0]);
    {
        let inner = Scope::enter(true);
        assert!(matches!(pre_parse_value(PropertyId::Background, "red"), CssValue::Raw(_)));
        assert_eq!(inner.work(), [0, 0]);
        apply_property(&mut ComputedStyle::default(), "background", "red");
        assert_eq!(inner.work(), [3, 1]);
    }
    assert_eq!(outer.work(), [1, 0]);
    assert!(matches!(pre_parse_value(PropertyId::Background, "red"), CssValue::Color(_)));
    assert_eq!(outer.work(), [2, 0]);
}
