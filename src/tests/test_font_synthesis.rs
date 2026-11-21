use crate::css::apply_property;
use crate::types::ComputedStyle;
use webcanvas::fonts::{FontSynthesis, FontSynthesisStyle};

#[test]
fn font_synthesis_style_parser_and_shared_policy_are_lossless() {
    let mut style = ComputedStyle::default();
    assert_eq!(style.font_synthesis(), FontSynthesis::default());
    for (value, expected) in [
        ("none", FontSynthesisStyle::None),
        ("auto", FontSynthesisStyle::Auto),
        ("oblique-only", FontSynthesisStyle::ObliqueOnly),
        ("OBLIQUE-ONLY", FontSynthesisStyle::ObliqueOnly),
        (r"oblique-\6f nly", FontSynthesisStyle::ObliqueOnly),
        ("/* before */ oblique-only /* after */", FontSynthesisStyle::ObliqueOnly),
    ] {
        apply_property(&mut style, "font-synthesis-style", value);
        assert_eq!(style.font.font_synthesis_style, expected, "{value}");
        assert_eq!(style.font_synthesis().style, expected);
    }
    for invalid in ["italic", "oblique", "oblique-only auto", "none,auto", "'none'", "auto()", "oblique-/**/only"] {
        apply_property(&mut style, "font-synthesis-style", invalid);
        assert_eq!(style.font.font_synthesis_style, FontSynthesisStyle::ObliqueOnly, "{invalid}");
    }
    apply_property(&mut style, "font-synthesis-weight", "none");
    apply_property(&mut style, "font-synthesis-small-caps", "none");
    apply_property(&mut style, "font-synthesis-position", "none");
    assert_eq!(style.font_synthesis(), FontSynthesis {
        weight: false, style: FontSynthesisStyle::ObliqueOnly, small_caps: false, position: false, upright_oblique: false, size_adjust: None,
    });
}

#[test]
fn font_synthesis_shorthands_preserve_existing_resets() {
    let mut style = ComputedStyle::default();
    for (value, expected) in [
        ("none", FontSynthesis { weight: false, style: FontSynthesisStyle::None, small_caps: false, position: false , upright_oblique: false, size_adjust: None }),
        ("style", FontSynthesis { weight: false, style: FontSynthesisStyle::Auto, small_caps: false, position: false , upright_oblique: false, size_adjust: None }),
        ("weight small-caps position", FontSynthesis { weight: true, style: FontSynthesisStyle::None, small_caps: true, position: true , upright_oblique: false, size_adjust: None }),
        // `auto` is not a `font-synthesis` value (WPT, Chrome 155).
        ("weight style small-caps position", FontSynthesis::default()),
    ] {
        apply_property(&mut style, "font-synthesis-style", "oblique-only");
        apply_property(&mut style, "font-synthesis", value);
        assert_eq!(style.font_synthesis(), expected, "{value}");
    }
    apply_property(&mut style, "font-synthesis-style", "oblique-only");
    apply_property(&mut style, "font", "initial");
    assert_eq!(style.font.font_synthesis_style, FontSynthesisStyle::ObliqueOnly);
    apply_property(&mut style, "font-synthesis-style", "initial");
    assert_eq!(style.font.font_synthesis_style, FontSynthesisStyle::Auto);
}

#[test]
fn font_synthesis_oblique_only_inheritance_and_cssom_match_both_paths() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<style>#host{font-synthesis:none;font-synthesis-style:oblique-only}#explicit{font-synthesis-style:inherit}#unset{font-synthesis-style:unset}#initial{font-synthesis-style:initial}#shorthand{font-synthesis:style}#hidden{display:none}</style><div id=host><span id=child>Child</span><span id=explicit>Explicit</span><span id=unset>Unset</span><span id=initial>Initial</span><span id=shorthand>Shorthand</span><span id=hidden>Hidden</span></div>", 400.0);
    for (name, expected_style, shorthand) in [
        // css-fonts-4 lists `oblique-only` in the shorthand (WPT
        // `font-synthesis-computed`; Chrome 155 lacks it).
        ("host", "oblique-only", "oblique-only"), ("child", "oblique-only", "oblique-only"),
        ("explicit", "oblique-only", "oblique-only"), ("unset", "oblique-only", "oblique-only"),
        ("hidden", "oblique-only", "oblique-only"), ("initial", "auto", "style"),
        ("shorthand", "auto", "style"),
    ] {
        let id = doc.get_element_by_id(name).unwrap();
        for (property, expected) in [("font-synthesis-style", expected_style), ("font-synthesis", shorthand)] {
            assert_eq!(doc.computed_style_property(id, property), expected, "{name}/{property}");
            assert_eq!(doc.computed_style_property_current(id, property), expected, "current {name}/{property}");
        }
    }
    let host = doc.get_element_by_id("host").unwrap();
    doc.set_attribute(host, "style", "font-synthesis-style:none");
    renderer.layout_engine().layout(&mut doc, 400.0);
    for name in ["host", "child", "explicit", "unset", "hidden"] {
        let id = doc.get_element_by_id(name).unwrap();
        assert_eq!(doc.computed_style_property_current(id, "font-synthesis-style"), "none", "{name}");
        assert_eq!(doc.get_node(id).unwrap().style.font_synthesis().style, FontSynthesisStyle::None);
    }
}
