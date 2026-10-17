use super::{apply_css_value, apply_property, properties::PropertyId, rule::pre_parse_value};
use crate::types::{CaptionSide, ComputedStyle, CssValue};

#[test]
fn caption_side_grammar_serial_compiled_and_supports_share_checked_keywords() {
    for (source, expected) in [
        ("top", CaptionSide::Top), ("BOTTOM", CaptionSide::Bottom),
        ("left", CaptionSide::Left), ("right", CaptionSide::Right),
        ("block-start", CaptionSide::BlockStart), ("block-end", CaptionSide::BlockEnd),
        ("inline-start", CaptionSide::InlineStart), ("inline-end", CaptionSide::InlineEnd),
        (r"l\65 ft", CaptionSide::Left), ("/*a*/right/*b*/", CaptionSide::Right),
    ] {
        assert!(super::supports_condition_matches(&format!("(caption-side:{source})")), "{source}");
        let prepared = pre_parse_value(PropertyId::CaptionSide, source);
        assert!(matches!(prepared, CssValue::CaptionSide(side) if side == expected), "{source}");
        let mut serial = ComputedStyle::default();
        apply_property(&mut serial, "caption-side", source);
        let mut compiled = ComputedStyle::default();
        apply_css_value(&mut compiled, PropertyId::CaptionSide, &prepared);
        assert_eq!(serial, compiled, "{source}");
        assert_eq!(serial.caption_side, expected, "{source}");
    }
}

#[test]
fn caption_side_grammar_invalid_values_preserve_style_and_inheritance_ownership() {
    for source in ["", "auto", "none", "center", "inline", "top bottom", "left,right",
        "right junk", "1px", "inherit top", "var()"] {
        assert!(!super::supports_condition_matches(&format!("(caption-side:{source})")), "{source}");
        for initial in [None, Some("inline-end")] {
            let mut style = ComputedStyle::default();
            if let Some(value) = initial { apply_property(&mut style, "caption-side", value); }
            let expected = style.clone();
            apply_property(&mut style, "caption-side", source);
            assert_eq!(style, expected, "serial {source}");
            apply_css_value(&mut style, PropertyId::CaptionSide,
                &pre_parse_value(PropertyId::CaptionSide, source));
            assert_eq!(style, expected, "compiled {source}");
        }
    }
}

#[test]
fn caption_side_grammar_cssom_variables_and_css_wide_values_keep_inheritance() {
    let mut doc = crate::parse_html("<!doctype html><style>#owner{caption-side:right;--side:left}\
        #var{caption-side:var(--side)}#bad{--bad:auto;caption-side:top;caption-side:var(--bad)}\
        </style><section id=owner><div id=child></div><div id=var></div><div id=bad></div></section>");
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 500.0);
    for (name, expected) in [("child", "right"), ("var", "left"), ("bad", "right")] {
        let id = doc.get_element_by_id(name).unwrap();
        assert_eq!(doc.computed_style_property_current(id, "caption-side"), expected, "{name}");
    }
    let child = doc.get_element_by_id("child").unwrap();
    for (value, expected) in [("left", "left"), ("invalid", "left"), ("initial", "top"),
        ("inherit", "right"), ("unset", "right"), ("inline-start", "inline-start")] {
        doc.set_style_property(child, "caption-side", value);
        engine.layout(&mut doc, 500.0);
        assert_eq!(doc.computed_style_property_current(child, "caption-side"), expected, "{value}");
    }
}

#[test]
fn caption_side_grammar_streamed_styles_keep_source_order_and_invalid_recovery() {
    let mut doc = crate::parse_html("<!doctype html><style>section{caption-side:left}</style><section id=owner><div id=child></div></section>");
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 500.0);
    let child = doc.get_element_by_id("child").unwrap();
    assert_eq!(doc.computed_style_property_current(child, "caption-side"), "left");
    assert!(doc.add_streamed_inline_stylesheet("section{caption-side:right;caption-side:invalid}".into(), String::new()));
    doc.style_dirty = true;
    engine.invalidate_cascade();
    engine.layout(&mut doc, 500.0);
    assert_eq!(doc.computed_style_property_current(child, "caption-side"), "right");
}
