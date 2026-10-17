use super::{apply_css_value, apply_property, properties::PropertyId, rule::pre_parse_value};
use crate::types::{ComputedStyle, CssLength, CssValue};

#[test]
fn border_spacing_grammar_serial_compiled_and_supports_agree() {
    for (source, horizontal, vertical) in [
        ("0", CssLength::Zero, CssLength::Zero),
        ("2px", CssLength::Px(2.0), CssLength::Px(2.0)),
        ("1em 2rem", CssLength::Em(1.0), CssLength::Rem(2.0)),
        ("/* leading */ 3px/**/4px", CssLength::Px(3.0), CssLength::Px(4.0)),
        ("calc(1px + 2px)calc(2px + 3px)", CssLength::Px(3.0), CssLength::Px(5.0)),
    ] {
        assert!(super::supports_condition_matches(&format!("(border-spacing:{source})")), "{source}");
        let mut serial = ComputedStyle::default();
        apply_property(&mut serial, "border-spacing", source);
        let prepared = pre_parse_value(PropertyId::BorderSpacing, source);
        assert!(matches!(&prepared, CssValue::LengthPair(_)), "{source}: {prepared:?}");
        let mut compiled = ComputedStyle::default();
        apply_css_value(&mut compiled, PropertyId::BorderSpacing, &prepared);
        assert_eq!(serial, compiled, "{source}");
        assert_eq!(serial.border_spacing_h, horizontal, "{source}");
        assert_eq!(serial.border_spacing_v, vertical, "{source}");
    }
    for source in ["calc(2em + 3px)", "clamp(1px, 2vw, 8px)", "calc(-5px)",
        "min(4px, 2px) max(3px, 6px)"] {
        assert!(super::value_parse::parse_border_spacing(source).is_some(), "{source}");
        assert!(super::supports_condition_matches(&format!("(border-spacing:{source})")), "{source}");
    }
}

#[test]
fn border_spacing_grammar_invalid_values_preserve_both_axes_and_ownership() {
    for source in ["", "-1px", "1px -2px", "auto", "none", "thin", "1", "0 0 0",
        "1px 2px 3px", "1px,2px", "10%", "calc(2px + 1%)", "calc(1% - 1%)",
        "calc(2)", "fit-content(1px)", "1px2px", "min(1px, 2%)"] {
        assert!(!super::supports_condition_matches(&format!("(border-spacing:{source})")), "{source}");
        let mut style = ComputedStyle::default();
        apply_property(&mut style, "border-spacing", "7px 9px");
        let expected = style.clone();
        apply_property(&mut style, "border-spacing", source);
        assert_eq!(style, expected, "serial {source}");
        apply_css_value(&mut style, PropertyId::BorderSpacing,
            &pre_parse_value(PropertyId::BorderSpacing, source));
        assert_eq!(style, expected, "compiled {source}");
        let mut inherited = ComputedStyle::default();
        let before = inherited.clone();
        apply_property(&mut inherited, "border-spacing", source);
        assert_eq!(inherited, before, "invalid declaration must not claim local inheritance: {source}");
    }
}

#[test]
fn border_spacing_grammar_cssom_and_streamed_declarations_remain_atomic() {
    let mut doc = crate::parse_html("<!doctype html><style>table{border-spacing:7px 9px}</style><table id=t><tr><td>A</td><td>B</td></tr></table>");
    let id = doc.get_element_by_id("t").unwrap();
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 500.0);
    assert_eq!(doc.computed_style_property_current(id, "border-spacing"), "7px 9px");
    doc.set_style_property(id, "border-spacing", "3px 4px");
    engine.layout(&mut doc, 500.0);
    assert_eq!(doc.computed_style_property_current(id, "border-spacing"), "3px 4px");
    let authored = doc.get_attribute(id, "style").unwrap().to_owned();
    doc.set_style_property(id, "border-spacing", "1px 2px 3px");
    assert_eq!(doc.get_attribute(id, "style").unwrap(), authored);
    doc.remove_style_property(id, "border-spacing");
    assert!(doc.add_streamed_inline_stylesheet("table{border-spacing:5px; border-spacing:-1px}".into(), String::new()));
    doc.style_dirty = true;
    engine.invalidate_cascade();
    engine.layout(&mut doc, 500.0);
    assert_eq!(doc.computed_style_property_current(id, "border-spacing"), "5px");
}

#[test]
fn border_spacing_grammar_variables_and_css_wide_values_follow_the_cascade() {
    let mut doc = crate::parse_html("<!doctype html><style>section{border-spacing:11px 13px}table{border-spacing:inherit}#a{--x:3px;--y:5px;border-spacing:var(--x)var(--y)}#b{border-spacing:initial}#c{border-spacing:unset}#e{--bad:-2px;border-spacing:5px;border-spacing:var(--bad)}</style><section><table id=a><tr><td>A</td></tr></table><table id=b><tr><td>B</td></tr></table><table id=c><tr><td>C</td></tr></table><table id=d><tr><td>D</td></tr></table><table id=e><tr><td>E</td></tr></table></section>");
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 500.0);
    for (name, expected) in [("a", "3px 5px"), ("b", "0px"), ("c", "11px 13px"),
        ("d", "11px 13px"), ("e", "11px 13px")] {
        let id = doc.get_element_by_id(name).unwrap();
        assert_eq!(doc.computed_style_property_current(id, "border-spacing"), expected, "{name}");
    }
    let id = doc.get_element_by_id("a").unwrap();
    doc.set_style_property(id, "--x", "8px");
    engine.layout(&mut doc, 500.0);
    assert_eq!(doc.computed_style_property_current(id, "border-spacing"), "8px 5px");
}
