use crate::css::{apply_property, supports_condition_matches};
use crate::types::ComputedStyle;
use webcanvas::canvas::FontKerning;

fn tags(style: &ComputedStyle) -> Vec<(String, u32)> {
    style.shaping_font_features().into_iter()
        .flat_map(|features| features.features.clone())
        .map(|feature| (String::from_utf8_lossy(feature.tag.as_bytes()).into_owned(), feature.value))
        .collect()
}

#[test]
fn font_kerning_checked_grammar_and_supports_preserve_invalid_declarations() {
    let mut style = ComputedStyle::default();
    assert_eq!(style.font.font_kerning, FontKerning::Auto);
    for (value, expected) in [
        ("none", FontKerning::None), ("auto", FontKerning::Auto),
        ("normal", FontKerning::Normal), ("NORMAL", FontKerning::Normal),
        (r"\6e ormal", FontKerning::Normal),
        ("/*before*/normal/*after*/", FontKerning::Normal),
    ] {
        assert!(supports_condition_matches(&format!("(font-kerning: {value})")), "{value}");
        apply_property(&mut style, "font-kerning", value);
        assert_eq!(style.font.font_kerning, expected, "{value}");
    }
    for value in ["", "0", "on", "off", "normal none", "none,auto", "'none'",
        "normal()", "nor/**/mal"] {
        assert!(!supports_condition_matches(&format!("(font-kerning: {value})")), "{value}");
        apply_property(&mut style, "font-kerning", value);
        assert_eq!(style.font.font_kerning, FontKerning::Normal, "{value}");
    }
}

#[test]
fn font_kerning_inheritance_cssom_and_font_resets_are_lossless() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html(r#"<style>
        #host{font-kerning:none}#inherit{font-kerning:inherit}#unset{font-kerning:unset}
        #initial{font-kerning:initial}#font{font-kerning:none;font:16px monospace}
        #fontInitial{font-kerning:none;font:initial}#fontInherit{font:inherit}
        #hidden{display:none}
        </style><div id=host><span id=child>Child</span><span id=inherit>Inherit</span>
        <span id=unset>Unset</span><span id=initial>Initial</span><span id=font>Font</span>
        <span id=fontInitial>FontInitial</span><span id=fontInherit>FontInherit</span>
        <span id=hidden>Hidden</span></div>"#, 600.0);
    for (name, expected) in [("host", "none"), ("child", "none"), ("inherit", "none"),
        ("unset", "none"), ("hidden", "none"), ("initial", "auto"),
        ("font", "auto"), ("fontInitial", "auto"), ("fontInherit", "none")] {
        let id = doc.get_element_by_id(name).unwrap();
        assert_eq!(doc.computed_style_property(id, "font-kerning"), expected, "{name}");
        assert_eq!(doc.computed_style_property_current(id, "font-kerning"), expected, "current {name}");
    }
    let host = doc.get_element_by_id("host").unwrap();
    doc.set_attribute(host, "style", "font-kerning:normal");
    renderer.layout_engine().layout(&mut doc, 600.0);
    for name in ["host", "child", "inherit", "unset", "hidden", "fontInherit"] {
        let id = doc.get_element_by_id(name).unwrap();
        assert_eq!(doc.computed_style_property_current(id, "font-kerning"), "normal", "{name}");
        assert_eq!(doc.get_node(id).unwrap().style.font.font_kerning, FontKerning::Normal);
    }
}

#[test]
fn font_kerning_feature_keys_cover_both_axes_and_explicit_precedence() {
    let mut style = ComputedStyle::default();
    let auto = super::variant_feature_key(&style);
    assert!(auto.is_empty());
    assert!(style.shaping_font_features().is_none());
    style.font.font_kerning = FontKerning::Normal;
    apply_property(&mut style, "font-variant", "normal");
    assert_eq!(style.font.font_kerning, FontKerning::Normal);
    let normal = super::variant_feature_key(&style);
    style.prepare_shaping_font_features();
    let original = style.shaping_font_features().unwrap();
    assert_eq!(tags(&style), [("kern".into(), 1)]);
    style.font.font_kerning = FontKerning::None;
    let none = super::variant_feature_key(&style);
    assert_ne!(auto, normal);
    assert_ne!(auto, none);
    assert_ne!(normal, none);
    assert_eq!(tags(&style), [("kern".into(), 0)]);
    // css-fonts-4 §6.3: vertical upright text carries `vkrn` as well.
    style.text.writing_mode = crate::types::WritingMode::VerticalRL;
    assert_eq!(tags(&style), [("kern".into(), 0), ("vkrn".into(), 0)]);
    // `normal` there enables only the vertical pairs; `kern` is horizontal
    // and stays off (WPT `font-kerning-03`).
    style.font.font_kerning = FontKerning::Normal;
    assert_eq!(tags(&style), [("kern".into(), 0), ("vkrn".into(), 1)]);
    // Upright vertical text under `auto` takes HarfBuzz's vertical defaults:
    // `vkrn` on and `kern` off, beside the `vert` alternates (WPT
    // `font-kerning-03`, the `font-feature-settings: "vkrn" on` line).
    style.font.font_kerning = FontKerning::Auto;
    style.text.text_orientation = crate::types::TextOrientation::Upright;
    let mut upright = tags(&style);
    upright.sort();
    assert_eq!(upright, [("kern".into(), 0), ("vert".into(), 1), ("vkrn".into(), 1)]);
    style.font.font_kerning = FontKerning::None;
    let mut upright = tags(&style);
    upright.sort();
    assert_eq!(upright, [("kern".into(), 0), ("vert".into(), 1), ("vkrn".into(), 0)]);
    style.text.text_orientation = crate::types::TextOrientation::Sideways;
    assert_eq!(tags(&style), [("kern".into(), 0)]);
    style.text.writing_mode = crate::types::WritingMode::HorizontalTB;
    style.text.text_orientation = crate::types::TextOrientation::Mixed;
    style.prepare_shaping_font_features();
    assert!(!std::sync::Arc::ptr_eq(&original, &style.shaping_font_features().unwrap()));
    apply_property(&mut style, "font-feature-settings", "'kern' 1, 'vkrn' 0");
    assert_eq!(tags(&style), [("kern".into(), 1), ("vkrn".into(), 0)]);
    style.font.font_kerning = FontKerning::Normal;
    assert_eq!(tags(&style), [("kern".into(), 1), ("vkrn".into(), 0)]);
    apply_property(&mut style, "font-feature-settings", "normal");
    style.font.font_kerning = FontKerning::Auto;
    style.prepare_shaping_font_features();
    assert!(style.shaping_font_features().is_none());
    apply_property(&mut style, "font-feature-settings", "'kern' 0");
    assert_eq!(tags(&style), [("kern".into(), 0)]);
}

#[test]
fn font_kerning_inline_cssom_shorthand_expands_reset_only_longhand() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<span id=target>Kerning</span>", 400.0);
    let id = doc.get_element_by_id("target").unwrap();
    doc.set_style_property(id, "font-kerning", "none");
    assert_eq!(doc.get_style_property(id, "font-kerning").as_deref(), Some("none"));
    doc.set_style_property(id, "font-kerning", "invalid");
    assert_eq!(doc.get_style_property(id, "font-kerning").as_deref(), Some("none"));
    doc.set_style_property(id, "font", "16px monospace");
    assert_eq!(doc.get_style_property(id, "font-kerning").as_deref(), Some("auto"));
    renderer.layout_engine().layout(&mut doc, 400.0);
    assert_eq!(doc.computed_style_property_current(id, "font-kerning"), "auto");
    doc.set_style_property(id, "font", "inherit");
    assert_eq!(doc.get_style_property(id, "font-kerning").as_deref(), Some("inherit"));
    let reset_only = ["font-kerning", "font-feature-settings", "font-variation-settings",
        "font-variant-alternates", "font-variant-caps", "font-variant-east-asian",
        "font-variant-emoji", "font-variant-ligatures", "font-variant-numeric",
        "font-variant-position"];
    for (value, expected) in [("inherit", "inherit"), ("initial", "initial"),
        ("unset", "unset"), ("revert", "revert"), ("revert-layer", "revert-layer"),
        (r"/*before*/\69 nherit/*after*/", "inherit")] {
        doc.set_style_property(id, "font", "16px monospace");
        doc.set_style_property(id, "font", &format!("{value} !important"));
        for property in reset_only {
            assert_eq!(doc.get_style_property(id, property).as_deref(), Some(expected),
                "{property} after font:{value}");
            assert_eq!(doc.get_style_property_priority(id, property).as_deref(), Some("important"),
                "priority for {property} after font:{value}");
        }
    }
    doc.set_style_property(id, "font", "16px monospace");
    for (property, expected) in [("font-kerning", "auto"), ("font-feature-settings", "normal"),
        ("font-variation-settings", "normal"), ("font-variant-ligatures", "normal")] {
        assert_eq!(doc.get_style_property(id, property).as_deref(), Some(expected));
    }
}

#[test]
fn font_kerning_bundled_font_advances_match_explicit_features_and_cache_updates() {
    let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
    let mut style = ComputedStyle::default();
    let mut measure = |style: &ComputedStyle, scale| {
        let features = style.shaping_font_features();
        crate::layout::inline_layout::measure_text_width_fs_attrs_features(
            &mut fonts, "AVAVAV ToToTo", 40.0, cosmic_text::Weight::NORMAL,
            cosmic_text::Style::Normal, scale, "Roboto", cosmic_text::Stretch::Normal,
            features.as_deref(), None)
    };
    for scale in [1.0, 2.0] {
        style.font.font_kerning = FontKerning::Auto;
        apply_property(&mut style, "font-feature-settings", "normal");
        let automatic = measure(&style, scale);
        style.font.font_kerning = FontKerning::Normal;
        let normal = measure(&style, scale);
        style.font.font_kerning = FontKerning::None;
        let none = measure(&style, scale);
        assert!(none > normal + 1.0, "fixture must contain measurable kerning: {normal} vs {none}");
        assert_eq!(automatic, normal, "auto preserves the fixture shaper default");
        style.font.font_kerning = FontKerning::Auto;
        apply_property(&mut style, "font-feature-settings", "'kern' 0, 'vkrn' 0");
        assert_eq!(measure(&style, scale), none);
        apply_property(&mut style, "font-feature-settings", "'kern' 1, 'vkrn' 1");
        assert_eq!(measure(&style, scale), normal);
        style.font.font_kerning = FontKerning::None;
        assert_eq!(measure(&style, scale), normal, "explicit settings win");
        apply_property(&mut style, "font-feature-settings", "normal");
        assert_eq!(measure(&style, scale), none, "warm cached features must not leak");
    }
}
