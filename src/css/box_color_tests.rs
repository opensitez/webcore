use super::*;
use crate::types::*;

#[test]
fn column_rule_initial_width_and_shorthand_reset_follow_line_rule_grammar() {
    let mut style = ComputedStyle::default();
    assert_eq!(style.layout.column_rule_width, apply::initial_border_width());
    style.text.color = Color::rgb(40, 80, 120);
    apply_property(&mut style, "column-rule", "thick dashed red");
    apply_property(&mut style, "column-rule", "solid");
    assert_eq!(style.layout.column_rule_width, apply::initial_border_width());
    assert_eq!(style.layout.column_rule_style, BorderStyle::Solid);
    finalize_current_color(&mut style);
    assert_eq!(style.layout.column_rule_color, style.text.color);
    assert_ne!(style.border.box_current_color_props & CURRENT_COLOR_COLUMN_RULE, 0);

    apply_property(&mut style, "column-rule", "blue");
    assert_eq!(style.layout.column_rule_style, BorderStyle::None);
    assert_eq!(style.layout.column_rule_width, apply::initial_border_width());
    assert_eq!(style.layout.column_rule_color, Color::rgb(0, 0, 255));
    assert_eq!(style.border.box_current_color_props & CURRENT_COLOR_COLUMN_RULE, 0);
}

#[test]
fn column_rule_width_keywords_and_math_share_typed_and_direct_application() {
    let id = properties::PropertyId::ColumnRuleWidth;
    for value in ["thin", "MEDIUM", "thick", "2em", "calc(2px + 3px)", "0"] {
        let mut direct = ComputedStyle::default();
        let mut prepared = ComputedStyle::default();
        apply_property(&mut direct, "column-rule-width", value);
        apply_css_value(&mut prepared, id, &pre_parse_value(id, value));
        assert_eq!(direct.layout.column_rule_width, prepared.layout.column_rule_width, "{value}");
        assert_eq!(direct.layout.column_rule_width, value_parse::parse_border_width(value).unwrap());
        assert!(supports::declaration_value(id, value), "{value}");
    }
}

#[test]
fn column_rule_invalid_declarations_preserve_all_channels_and_supports_rejects_them() {
    for (name, value) in [
        ("column-rule", "solid dashed"),
        ("column-rule", "red blue"),
        ("column-rule", "1px 2px solid"),
        ("column-rule", "solid nonsense"),
        ("column-rule", "solid 10%"),
        ("column-rule-width", "-1px"),
        ("column-rule-width", "10%"),
        ("column-rule-width", "auto"),
        ("column-rule-style", "auto"),
        ("column-rule-color", "nonsense"),
    ] {
        let id = properties::resolve(name);
        assert!(!supports::declaration_value(id, value), "{name}: {value}");
        for prepared in [false, true] {
            let mut style = ComputedStyle::default();
            apply_property(&mut style, "column-rule", "5px double red");
            let before = style.clone();
            if prepared { apply_css_value(&mut style, id, &pre_parse_value(id, value)); }
            else { apply_property(&mut style, name, value); }
            assert_eq!(style.layout.column_rule_width, before.layout.column_rule_width, "{name}: {value}");
            assert_eq!(style.layout.column_rule_style, before.layout.column_rule_style, "{name}: {value}");
            assert_eq!(style.layout.column_rule_color, before.layout.column_rule_color, "{name}: {value}");
            assert_eq!(style.border.box_current_color_props, before.border.box_current_color_props);
        }
    }
}

#[test]
fn implicit_box_current_colors_resolve_without_rare_allocation() {
    let mut style = ComputedStyle::default();
    for color in [Color::rgb(30, 70, 110), Color::rgb(170, 40, 90)] {
        style.text.color = color;
        finalize_current_color(&mut style);
        for actual in [style.border.border_top_color, style.border.border_right_color,
            style.border.border_bottom_color, style.border.border_left_color, style.layout.column_rule_color]
        {
            assert_eq!(actual, color);
        }
        assert!(style.rare.is_none(), "implicit currentColor must not allocate per node");
    }
}

#[test]
fn box_current_color_ownership_survives_finalization_and_concrete_overrides() {
    let mut style = ComputedStyle::default();
    apply_property(&mut style, "border-color", "transparent currentcolor red");
    apply_property(&mut style, "column-rule", "3px solid currentcolor");
    for color in [Color::rgb(30, 70, 110), Color::rgb(170, 40, 90)] {
        style.text.color = color;
        finalize_current_color(&mut style);
        assert_eq!(style.border.border_top_color, Color::TRANSPARENT);
        assert_eq!(style.border.border_right_color, color);
        assert_eq!(style.border.border_bottom_color, Color::rgb(255, 0, 0));
        assert_eq!(style.border.border_left_color, color);
        assert_eq!(style.layout.column_rule_color, color);
    }
    for (property, value) in [("border-right-color", "blue"), ("column-rule-color", "transparent")] {
        let id = properties::resolve(property);
        apply_css_value(&mut style, id, &pre_parse_value(id, value));
    }
    style.text.color = Color::rgb(50, 150, 80);
    finalize_current_color(&mut style);
    assert_eq!(style.border.border_right_color, Color::rgb(0, 0, 255));
    assert_eq!(style.layout.column_rule_color, Color::TRANSPARENT);
    apply_property(&mut style, "border-right-color", "initial");
    apply_property(&mut style, "column-rule-color", "initial");
    finalize_current_color(&mut style);
    assert_eq!(style.border.border_right_color, style.text.color);
    assert_eq!(style.layout.column_rule_color, style.text.color);
}

#[test]
fn logical_and_inherited_box_colors_keep_currentcolor_or_concrete_ownership() {
    let mut parent = ComputedStyle::default();
    parent.text.color = Color::rgb(180, 30, 40);
    apply_property(&mut parent, "border-right-color", "transparent");
    apply_property(&mut parent, "column-rule-color", "currentcolor");
    finalize_current_color(&mut parent);
    let mut child = ComputedStyle::default();
    child.text.color = Color::rgb(20, 60, 190);
    inherit::copy_property_from_parent(&mut child, &parent, "border-color");
    inherit::copy_property_from_parent(&mut child, &parent, "column-rule-color");
    apply_property(&mut child, "border-inline-start-color", "green");
    finalize_logical(&mut child);
    finalize_current_color(&mut child);
    assert_eq!(child.border.border_top_color, child.text.color);
    assert_eq!(child.border.border_right_color, Color::TRANSPARENT);
    assert_eq!(child.border.border_left_color, Color::rgb(0, 128, 0));
    assert_eq!(child.layout.column_rule_color, child.text.color);
}
