use super::font_size_probe::Scope;
use crate::css::{apply_cascade_vp, properties::PropertyId, rule::pre_parse_value, Stylesheet};
use crate::types::{ComputedStyle, CssLength, CssValue, WebCore};

fn sheet(css: &str) -> Stylesheet {
    let mut sheet = Stylesheet::default();
    sheet.parse_and_add_author(css);
    sheet.rebuild_index();
    sheet
}

fn item(id: u32, tag: &str, class: &str) -> WebCore {
    let mut node = WebCore::new(tag);
    node.node_id = id;
    node.attributes.insert("id", format!("node-{id}"));
    node.attributes.insert("class", class);
    node
}

fn assert_full_styles(actual: &WebCore, expected: &WebCore) {
    assert_eq!(actual.tag, expected.tag);
    assert_eq!(actual.attributes, expected.attributes);
    assert_eq!(actual.text, expected.text);
    assert_eq!(actual.style.as_ref(), expected.style.as_ref(),
        "full style (including ownership and state/pseudo styles) for {} {:?}",
        actual.tag, actual.attributes.get("id"));
    assert_eq!(actual.children.len(), expected.children.len());
    for (actual, expected) in actual.children.iter().zip(&expected.children) {
        assert_full_styles(actual, expected);
    }
}

fn snapshots(input: &WebCore, css: &str, raw: bool) -> Vec<WebCore> {
    let _scope = Scope::enter(raw);
    let sheet = sheet(css);
    let mut tree = input.clone();
    let mut snapshots = Vec::new();
    // First application, same-tree repeat, changed inheritance/root/viewport,
    // repeat, then returning to the original inputs. No global cache clearing.
    for (width, height, parent_px, root_px) in [
        (640.0, 480.0, 20.0, 16.0), (640.0, 480.0, 20.0, 16.0),
        (1024.0, 768.0, 30.0, 24.0), (1024.0, 768.0, 30.0, 24.0),
        (640.0, 480.0, 20.0, 16.0),
    ] {
        let mut parent = ComputedStyle::default();
        parent.font.font_size = CssLength::Px(parent_px);
        parent.text.color = crate::types::Color::rgb(12, 34, 56);
        apply_cascade_vp(&mut tree, &sheet, Some(&parent), root_px,
            width, height, 0, false);
        snapshots.push(tree.clone());
    }
    snapshots
}

fn parity(input: &WebCore, css: &str) -> Vec<WebCore> {
    let actual = snapshots(input, css, false);
    let expected = snapshots(input, css, true);
    for (actual, expected) in actual.iter().zip(&expected) {
        assert_full_styles(actual, expected);
    }
    assert_full_styles(&actual[0], &actual[1]);
    assert_full_styles(&actual[2], &actual[3]);
    assert_full_styles(&actual[0], &actual[4]);
    actual
}

#[test]
fn font_size_typed_preparation_exact_raw_parser_work_cold_and_warm() {
    let css = ".item { font-size:1.25em }";
    let mut input = item(1, "main", "root");
    for id in 2..66 { input.children.push(item(id, "p", "item")); }
    let mut runs = Vec::new();
    for raw in [false, true] {
        let scope = Scope::enter(raw);
        let value = pre_parse_value(PropertyId::FontSize, "1.25em");
        assert_eq!(scope.count(), usize::from(!raw), "one typed preparation parse");
        assert!(matches!((&value, raw), (CssValue::Length(CssLength::Em(_)), false)
            | (CssValue::Raw(_), true)));
        let sheet = sheet(css);
        let mut tree = input.clone();
        let mut outputs = Vec::new();
        for round in 0..3 {
            scope.reset();
            apply_cascade_vp(&mut tree, &sheet, None, 16.0, 800.0, 600.0, 0, false);
            assert_eq!(scope.count(), if raw { 64 + usize::from(round == 0) } else { 0 },
                "64 applications: the raw oracle parses each assignment, and validates the value once per thread");
            assert_eq!(tree.children.len(), 64);
            for child in &tree.children {
                assert_eq!(child.style.font.font_size, CssLength::Px(20.0));
                assert_ne!(child.style.local_inherited_properties, 0);
            }
            outputs.push(tree.clone());
        }
        runs.push(outputs);
    }
    for (actual, expected) in runs[0].iter().zip(&runs[1]) {
        assert_full_styles(actual, expected);
    }
}

#[test]
fn font_size_typed_full_style_inheritance_units_invalid_keywords_and_contexts() {
    let mut input = item(1, "main", "root");
    let mut parent = item(2, "section", "parent");
    let mut button = item(3, "button", "item");
    button.children.push(item(4, "span", "leaf"));
    parent.children.push(button);
    parent.children.push(item(5, "input", "item"));
    parent.children.push(item(6, "li", "item"));
    input.children.push(parent);
    for source in [
        "14px", "1.25em", "1EM", "2rem", "80%", "2ex", "2ch", "1cap", "1ic", "1lh", "1rlh",
        "3vw", "4vh", "2vmin", "2vmax", "2vi", "2vb", "2cqw",
        "calc(1em + 1rem + 1vw)", "CALC(1em + 1rem)", "min(2em, 35px)", "max(1em, 25px)",
        "clamp(10px, 2vw, 40px)", "smaller", "larger", "medium", "XX-LARGE", "0",
        "-1px", "2", "nonsense", "inherit", "initial", "unset", "revert", "revert-layer",
    ] {
        for mode in ["horizontal-tb", "vertical-rl"] {
            let css = format!(r#"
                @layer base, theme;
                main {{ writing-mode:{mode}; color:#234567 }}
                .parent {{ font-size:150% }}
                @layer base {{ .item {{ font-size:17px }} }}
                @layer theme {{ .item {{ font-size:13px; font-size:{source}; color:currentColor }} }}
                .leaf {{ font-size:inherit }}
                li.item {{ display:list-item; list-style-position:inside }}
                .item::before {{ content:'x'; font-size:{source}; color:inherit }}
                li.item::marker {{ content:'m'; font-size:{source} }}
                .item:hover {{ font-size:{source}; opacity:.8 }}
                .item:visited {{ font-size:{source}; color:#123456 }}
            "#);
            let result = parity(&input, &css);
            let button = &result[0].children[0].children[0];
            assert!(button.style.before_style.is_some(), "{source}/{mode}: pseudo required");
            assert!(button.style.hover_style.is_some(), "{source}/{mode}: state replay required");
            assert!(matches!(button.style.font.font_size, CssLength::Px(_)),
                "canonical finalization must compute font-size: {source}/{mode}");
        }
    }
}

#[test]
fn font_size_typed_font_shorthand_important_inline_and_variable_parity() {
    let mut input = item(1, "main", "root");
    let mut child = item(2, "button", "item");
    child.children.push(item(3, "span", "leaf"));
    input.children.push(child);
    for declarations in [
        "font:italic 18px/1.4 serif; font-size:1.5em",
        "font-size:1.5em; font:italic 18px/1.4 serif",
        "--size:2em; font-size:var(--size)",
        "--other:.6; opacity:var(--other); font-size:1.5em",
        "font-size:var(--absent,2rem)", "font-size:var(--absent)",
        "font-size:var(--absent,nonsense)", "font-size:var(--absent,inherit)",
        "font-size:var(--absent,initial)", "font-size:var(--absent,revert-layer)",
        "font-size:env(safe-area-inset-top, 12px)",
        "font-size:22px !important", "font-size:inherit !important",
    ] {
        let css = format!(r#"
            main {{ --inherited:24px; font-size:110% }}
            .item {{ {declarations} }}
            .item::before {{ content:'a'; --pseudo:1.25em; font-size:var(--pseudo) }}
            .item:hover {{ font-size:var(--inherited); color:red }}
            .leaf {{ font-size:var(--inherited) }}
        "#);
        for inline in [None, Some("font-size:var(--inline,125%); --inline:140%; color:inherit"),
            Some("font-size:150% !important")]
        {
            let mut input = input.clone();
            if let Some(inline) = inline { input.children[0].attributes.insert("style", inline); }
            let results = parity(&input, &css);
            if inline.is_none() {
                let expected = match declarations {
                    "--size:2em; font-size:var(--size)" => Some(44.0),
                    "font-size:var(--absent,2rem)" => Some(32.0),
                    "font-size:var(--absent)" | "font-size:var(--absent,nonsense)"
                        | "font-size:var(--absent,inherit)" => Some(22.0),
                    "font-size:var(--absent,initial)" => Some(16.0),
                    "font-size:22px !important" => Some(22.0),
                    _ => None,
                };
                if let Some(expected) = expected {
                    let CssLength::Px(actual) = results[0].children[0].style.font.font_size else {
                        panic!("variable winner must be computed");
                    };
                    assert!((actual - expected).abs() < 0.001, "{declarations}: {actual}");
                }
            }
        }
    }
    // Inline important wins author important, but not UA important. Both
    // stylesheet tiers and inline application must retain their original order.
    input.children[0].attributes.insert("style", "font-size:29px !important");
    for raw in [false, true] {
        let _scope = Scope::enter(raw);
        let mut sheet = Stylesheet::default();
        sheet.parse_and_add(".item { font-size:31px !important }");
        sheet.parse_and_add_author(".item { font-size:23px !important }");
        sheet.rebuild_index();
        let mut tree = input.clone();
        apply_cascade_vp(&mut tree, &sheet, None, 16.0, 800.0, 600.0, 0, false);
        assert_eq!(tree.children[0].style.font.font_size, CssLength::Px(31.0));
    }
}

#[test]
fn font_size_typed_keeps_substitution_and_invalid_sources_on_raw_path() {
    let _scope = Scope::enter(false);
    for source in ["var(--size)", "var(--size,1em)", "env(safe-area-inset-top)",
        "nonsense", "-1px", "2"]
    {
        assert!(matches!(pre_parse_value(PropertyId::FontSize, source), CssValue::Raw(_)),
            "must retain the original contextual/invalid source: {source}");
    }
    for source in ["inherit", "initial", "unset", "revert", "revert-layer", "\\69 nherit"] {
        assert!(!matches!(pre_parse_value(PropertyId::FontSize, source),
            CssValue::Length(_) | CssValue::Raw(_)), "CSS-wide keyword: {source}");
    }
    for (source, symbolic) in [
        ("1.5em", CssLength::Em(1.5)), ("2rem", CssLength::Rem(2.0)),
        ("50%", CssLength::Percent(50.0)), ("10vw", CssLength::Vw(10.0)),
    ] {
        let CssValue::Length(actual) = pre_parse_value(PropertyId::FontSize, source) else {
            panic!("static symbolic value must be prepared: {source}");
        };
        assert_eq!(actual, symbolic);
    }
}

#[test]
fn font_size_typed_finalizes_relative_values_after_inheritance_and_root_changes() {
    let mut input = item(1, "main", "root");
    input.children.push(item(2, "p", "item"));
    for (source, first, changed) in [
        ("1.5em", 30.0, 45.0), ("2rem", 32.0, 48.0),
        ("50%", 10.0, 15.0), ("10vw", 64.0, 102.4),
        ("calc(1em + 1rem + 1vw)", 42.4, 64.24),
    ] {
        let result = parity(&input, &format!(".item {{ font-size:{source} }}"));
        for (index, expected) in [(0, first), (2, changed)] {
            let CssLength::Px(actual) = result[index].children[0].style.font.font_size else {
                panic!("font-size must be finalized: {source}");
            };
            assert!((actual - expected).abs() < 0.001, "{source}: {actual} != {expected}");
        }
    }
    input.tag = "html".into();
    let result = parity(&input, "html { font-size:20px } .item { font-size:2rem }");
    for tree in result {
        assert_eq!(tree.style.font.font_size, CssLength::Px(20.0));
        assert_eq!(tree.children[0].style.font.font_size, CssLength::Px(40.0));
    }
}

#[test]
fn font_size_typed_invalid_and_css_wide_winners_preserve_fallback_and_ownership() {
    let mut input = item(1, "main", "root");
    input.children.push(item(2, "p", "item"));
    for (source, expected) in [
        ("-1px", 13.0), ("2", 13.0), ("nonsense", 13.0),
        ("inherit", 20.0), ("unset", 20.0), ("initial", 16.0),
        ("revert", 20.0), ("revert-layer", 17.0),
    ] {
        let css = format!(r#"
            @layer base, theme;
            @layer base {{ .item {{ font-size:17px }} }}
            @layer theme {{ .item {{ font-size:13px; font-size:{source} }} }}
        "#);
        let result = parity(&input, &css);
        assert_eq!(result[0].children[0].style.font.font_size, CssLength::Px(expected), "{source}");
    }
}

#[test]
fn font_size_typed_probe_scopes_restore_oracle_and_counts() {
    let outer = Scope::enter(false);
    assert!(matches!(pre_parse_value(PropertyId::FontSize, "2em"), CssValue::Length(_)));
    assert_eq!(outer.count(), 1);
    {
        let inner = Scope::enter(true);
        assert!(matches!(pre_parse_value(PropertyId::FontSize, "2em"), CssValue::Raw(_)));
        assert_eq!(inner.count(), 0);
        assert_eq!(super::parse_font_size_checked("2em"), Some(CssLength::Em(2.0)));
        assert_eq!(inner.count(), 1);
    }
    assert_eq!(outer.count(), 1);
    assert!(matches!(pre_parse_value(PropertyId::FontSize, "2em"), CssValue::Length(_)));
    assert_eq!(outer.count(), 2);
}
