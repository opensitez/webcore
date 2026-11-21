use super::*;
use crate::css::properties::PropertyId;

fn checked(source: &str) -> VerticalAlign {
    parse_vertical_align_checked(source).unwrap_or_else(|| panic!("valid vertical-align rejected: {source}"))
}

#[test]
fn vertical_align_grammar_keywords_signed_dimensions_and_math_share_typed_admission() {
    for (source, expected) in [
        ("baseline", VerticalAlign::Baseline), ("sub", VerticalAlign::Sub),
        ("SUPER", VerticalAlign::Super), (r"s\75 per", VerticalAlign::Super),
        ("top", VerticalAlign::Top), ("text-top", VerticalAlign::TextTop),
        ("middle", VerticalAlign::Middle), ("bottom", VerticalAlign::Bottom),
        ("text-bottom", VerticalAlign::TextBottom),
        ("-2px", VerticalAlign::Length(CssLength::Px(-2.0))),
        ("+.5em", VerticalAlign::Length(CssLength::Em(0.5))),
        ("-25%", VerticalAlign::Length(CssLength::Percent(-25.0))),
        (r"2\70 x", VerticalAlign::Length(CssLength::Px(2.0))),
        ("/*a*/ -2px /*b*/", VerticalAlign::Length(CssLength::Px(-2.0))),
        ("0", VerticalAlign::Length(CssLength::Zero)),
        ("-0e2", VerticalAlign::Length(CssLength::Zero)),
    ] {
        assert_eq!(checked(source), expected, "{source}");
        assert!(crate::css::parser::supports_declaration_matches("vertical-align", source), "{source}");
        let parsed = crate::css::pre_parse_value(PropertyId::VerticalAlign, source);
        assert!(matches!(parsed, CssValue::VerticalAlign(_)), "not prepared: {source}");
        let mut direct = ComputedStyle::default();
        crate::css::apply_property(&mut direct, "vertical-align", source);
        let mut compiled = ComputedStyle::default();
        crate::css::apply_css_value(&mut compiled, PropertyId::VerticalAlign, &parsed);
        assert_eq!(direct.box_.vertical_align, expected, "direct {source}");
        assert_eq!(compiled.box_.vertical_align, expected, "compiled {source}");
    }
    for (source, expected) in [
        ("calc(20% + 1em)", 28.0), ("min(10%, 2px)", 2.0),
        ("max(-5px, -1px)", -1.0), ("clamp(-5px, -2px, 0px)", -2.0),
        ("calc(1e2px / 2)", 50.0),
    ] {
        let VerticalAlign::Length(value) = checked(source) else { panic!("length expected") };
        assert!((value.resolve(20.0, 40.0, 16.0) - expected).abs() < 0.001, "{source}");
        assert!(crate::css::parser::supports_declaration_matches("vertical-align", source));
        assert!(matches!(crate::css::pre_parse_value(PropertyId::VerticalAlign, source), CssValue::VerticalAlign(_)));
    }
}

#[test]
fn vertical_align_grammar_invalid_declarations_preserve_direct_and_compiled_values() {
    for source in ["", "bogus", "auto", "none", "normal", "stretch", "min-content",
        "fit-content(2px)", "1", "-2", "1.", "10.%", "2 px", "2/**/px",
        "top bottom", "1px 2px", "calc(1 + 2)", "calc(1deg)", "calc(2px +)",
        "first baseline", "last baseline", "baseline 2px", "inherit junk"] {
        assert!(parse_vertical_align_checked(source).is_none(), "{source}");
        assert!(!crate::css::parser::supports_declaration_matches("vertical-align", source), "{source}");
        let mut direct = ComputedStyle::default();
        direct.box_.vertical_align = VerticalAlign::Super;
        crate::css::apply_property(&mut direct, "vertical-align", source);
        assert_eq!(direct.box_.vertical_align, VerticalAlign::Super, "direct {source}");
        let parsed = crate::css::pre_parse_value(PropertyId::VerticalAlign, source);
        let mut compiled = ComputedStyle::default();
        compiled.box_.vertical_align = VerticalAlign::Super;
        crate::css::apply_css_value(&mut compiled, PropertyId::VerticalAlign, &parsed);
        assert_eq!(compiled.box_.vertical_align, VerticalAlign::Super, "compiled {source}");
    }
}

#[test]
fn vertical_align_grammar_stylesheet_inline_and_supports_rules_admit_legacy_lengths() {
    let mut doc = crate::parse_html(r#"<!doctype html><style>
        body { font:20px/40px sans-serif }
        #length { vertical-align:super; vertical-align:-4px; vertical-align:auto }
        #percent { vertical-align:-25% }
        #math { vertical-align:calc(20% + 1em) }
        #escaped { vertical-align:s\75 per }
        @supports (vertical-align:-.2em) { #conditional { vertical-align:-3px } }
        @supports (vertical-align:auto) { #conditional { vertical-align:top } }
        </style><p>Text <span id=length>Length</span><span id=percent>Percent</span>
        <span id=math>Math</span><span id=escaped>Escaped</span><span id=conditional>Conditional</span>
        <span id=inline style='vertical-align:-4px'>Inline</span></p>"#);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 600.0);
    for (id, expected) in [("length", "-4px"), ("percent", "-25%"),
        ("escaped", "super"), ("conditional", "-3px"), ("inline", "-4px")] {
        assert_eq!(doc.computed_style_property(doc.get_element_by_id(id).unwrap(), "vertical-align"), expected, "{id}");
    }
    let math = doc.find_webcore(doc.get_element_by_id("math").unwrap()).unwrap();
    let VerticalAlign::Length(value) = &math.style.box_.vertical_align else { panic!("math declaration dropped") };
    assert!((value.resolve(20.0, 40.0, 16.0) - 28.0).abs() < 0.001);
}

#[test]
fn vertical_align_grammar_cssom_replacement_and_css_wide_values_keep_cascade_semantics() {
    let mut doc = crate::parse_html("<!doctype html><style>#parent{vertical-align:-6px}#target{vertical-align:super}</style><p id=parent>Text <span id=target>Target</span></p>");
    let id = doc.get_element_by_id("target").unwrap();
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    for (source, expected) in [("-25%", "-25%"), ("-4px", "-4px"), ("auto", "-4px"),
        ("1px 2px", "-4px"), ("inherit", "-6px"), ("initial", "baseline"),
        ("inherit", "-6px"), ("unset", "baseline")] {
        doc.set_style_property(id, "vertical-align", source);
        engine.layout(&mut doc, 400.0);
        assert_eq!(doc.computed_style_property(id, "vertical-align"), expected, "setProperty {source}");
    }
    for source in ["inherit", "initial", "unset", "revert", "revert-layer"] {
        assert!(crate::css::parser::supports_declaration_matches("vertical-align", source));
    }
}

#[test]
fn vertical_align_grammar_pending_variables_use_shared_checked_application() {
    let mut doc = crate::parse_html("<!doctype html><style>#parent{--shift:-4px;vertical-align:9px}#valid{vertical-align:var(--shift)}#invalid{--bad:auto;vertical-align:super;vertical-align:var(--bad)}#fallback{vertical-align:var(--missing,-25%)}</style><p id=parent>Text <span id=valid>Valid</span><span id=invalid>Invalid winning variable</span><span id=fallback>Fallback</span></p>");
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    for (id, expected) in [("valid", "-4px"), ("invalid", "baseline"), ("fallback", "-25%")] {
        assert_eq!(doc.computed_style_property(doc.get_element_by_id(id).unwrap(), "vertical-align"), expected, "{id}");
    }
}

/// CSS 2.1 §10.8.1: `top`/`bottom` align the box's (signed) margin edge with
/// the line box, so a negative margin lets an atomic inline overhang its
/// line. `margin_rect` never shrinks below the border box, which used to
/// put a `margin-bottom:-75px` inline-block's border bottom on the line
/// bottom (WPT CSS2 `zorder/z-index-020`). Chrome 154: the 100px box on a
/// 25px line at y=25 starts at 25; a `margin-top:-30px` top-aligned box
/// starts 30px above its line.
#[test]
fn edge_aligned_atomics_honour_negative_margins() {
    let doc = crate::tests::harness::parse_and_layout(r#"<!doctype html><style>
        body{margin:0}.c{width:200px;height:300px;font-size:0;line-height:0}
        .c div{width:80px;height:80px;padding:10px}</style>
        <div class=c id=c><div style="margin-bottom:-75px"></div>
        <div id=b style="display:inline-block;vertical-align:bottom;margin-bottom:-75px;margin-left:50px"></div>
        <div id=n style="margin-left:100px"></div></div>
        <div class=c id=c2><div id=t style="display:inline-block;vertical-align:top;margin-top:-30px"></div>
        <div id=n2></div></div>"#, 800.0);
    let rect = |id: &str| crate::dom::query_selector(&doc.root, &format!("#{id}")).unwrap().layout.border_rect;
    let top = |id: &str, c: &str| rect(id).y - rect(c).y;
    assert!((top("b", "c") - 25.0).abs() < 0.5, "{:?}", rect("b"));
    assert!((top("n", "c") - 50.0).abs() < 0.5, "{:?}", rect("n"));
    assert!((top("t", "c2") + 30.0).abs() < 0.5, "{:?}", rect("t"));
    assert!((top("n2", "c2") - 70.0).abs() < 0.5, "{:?}", rect("n2"));
}
