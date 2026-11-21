use super::*;
use crate::css::properties::PropertyId;

fn components(style: &ComputedStyle) -> (TextDecoration, TextDecorationStyle, Option<Color>, CssLength, bool) {
    (style.box_.text_decoration, style.box_.text_decoration_style, style.box_.text_decoration_color,
        style.box_.text_decoration_thickness.clone(), style.rare().text_decoration_from_font)
}

#[test]
fn text_decoration_grammar_longhands_prepare_typed_values_once() {
    for (id, property, source) in [
        (PropertyId::TextDecorationLine, "text-decoration-line", "underline overline"),
        (PropertyId::TextDecorationStyle, "text-decoration-style", "wavy"),
    ] {
        let parsed = crate::css::pre_parse_value(id, source);
        assert!(matches!(parsed, CssValue::TextDecorationLine(_) | CssValue::TextDecorationStyle(_)));
        let mut direct = ComputedStyle::default();
        crate::css::apply_property(&mut direct, property, source);
        let mut compiled = ComputedStyle::default();
        crate::css::apply_css_value(&mut compiled, id, &parsed);
        assert_eq!(components(&compiled), components(&direct));
    }
    let source = "underline wavy rgb(12,110,80) 3px";
    let value = crate::css::pre_parse_value(PropertyId::TextDecoration, source);
    let cloned = value.clone();
    let (CssValue::TextDecoration(first), CssValue::TextDecoration(second)) = (value, cloned)
        else { panic!("checked shorthand must retain its prepared components") };
    assert!(std::sync::Arc::ptr_eq(&first, &second));
}

#[test]
fn text_decoration_grammar_checked_categories_are_atomic_and_shared() {
    for source in ["underline", "underline overline line-through blink", "none dashed blue 3px",
        "rgb(12, 110, 80) wavy underline overline 3px", "underline calc(1px + 1px)",
        "AUTO currentColor", r"\75 nderline /* gap */ wavy red", "20% underline", "0", "underline from-font"] {
        assert!(parse_text_decoration(source).is_some(), "{source}");
        assert!(crate::css::parser::supports_declaration_matches("text-decoration", source), "{source}");
        let parsed = crate::css::pre_parse_value(PropertyId::TextDecoration, source);
        assert!(matches!(parsed, CssValue::TextDecoration(_)), "not prepared: {source}");
        let mut direct = ComputedStyle::default();
        crate::css::apply_property(&mut direct, "text-decoration", source);
        let mut compiled = ComputedStyle::default();
        crate::css::apply_css_value(&mut compiled, PropertyId::TextDecoration, &parsed);
        assert_eq!(components(&direct), components(&compiled), "{source}");
    }
    for source in ["", "underline red blue", "underline dotted wavy", "underline underline",
        "none underline", "underline none", "none none", "red currentColor", "auto 2px",
        "1px 2px", "underline 1", "underline 1.", "underline 10.%", "underline -2px",
        "underline calc(1 + 2)", "underline calc(2px +)", "underline garbage", "inherit underline"] {
        assert!(parse_text_decoration(source).is_none(), "{source}");
        assert!(!crate::css::parser::supports_declaration_matches("text-decoration", source), "{source}");
        let mut direct = ComputedStyle::default();
        crate::css::apply_property(&mut direct, "text-decoration", "overline dashed blue 7px");
        let previous = direct.clone();
        crate::css::apply_property(&mut direct, "text-decoration", source);
        assert_eq!(direct, previous, "direct invalid {source}");
        crate::css::apply_css_value(&mut direct, PropertyId::TextDecoration,
            &crate::css::pre_parse_value(PropertyId::TextDecoration, source));
        assert_eq!(direct, previous, "compiled invalid {source}");
    }
}

#[test]
fn text_decoration_grammar_from_font_retains_identity_through_inherit_reset_and_cssom() {
    let mut default = ComputedStyle::default();
    crate::css::apply_property(&mut default, "text-decoration-thickness", "auto");
    assert!(default.rare.is_none(), "ordinary auto must not allocate rare storage");
    assert!(matches!(crate::css::pre_parse_value(PropertyId::TextDecorationThickness, "from-font"),
        CssValue::TextDecorationThicknessFromFont));
    let mut doc = crate::parse_html(r#"<!doctype html><style>
        #parent { text-decoration:underline from-font }
        #child { text-decoration:inherit }
        #reset { text-decoration:underline from-font; text-decoration:overline }
        </style><div id=parent><span id=child>Child</span><span id=reset>Reset</span></div>"#);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 500.0);
    for name in ["parent", "child"] {
        assert_eq!(computed(&doc, doc.get_element_by_id(name).unwrap())[3], "from-font");
    }
    assert_eq!(computed(&doc, doc.get_element_by_id("reset").unwrap())[3], "auto");
    let child = doc.get_element_by_id("child").unwrap();
    for (value, expected) in [("from-font", "from-font"), ("3px", "3px"),
        ("from-font", "from-font"), ("initial", "auto")] {
        doc.set_style_property(child, "text-decoration-thickness", value);
        engine.layout(&mut doc, 500.0);
        assert_eq!(computed(&doc, child)[3], expected, "{value}");
    }
}

#[test]
fn text_decoration_grammar_longhands_reject_duplicates_without_mutation() {
    for (property, valid, invalid) in [
        ("text-decoration-line", "underline overline", "underline underline"),
        ("text-decoration-line", "blink", "none blink"),
        ("text-decoration-style", "wavy", "dotted wavy"),
        ("text-decoration-color", "red", "red blue"),
        ("text-decoration-thickness", "3px", "1px 2px"),
        ("text-decoration-thickness", "auto", "1."),
    ] {
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, property, valid);
        let previous = style.clone();
        crate::css::apply_property(&mut style, property, invalid);
        assert_eq!(style, previous, "{property}: {invalid}");
        assert!(!crate::css::parser::supports_declaration_matches(property, invalid));
    }
}

#[test]
fn text_decoration_grammar_prepared_payload_is_shared_and_resets_four_components() {
    let parsed = crate::css::pre_parse_value(PropertyId::TextDecoration, "underline");
    let cloned = parsed.clone();
    let (CssValue::TextDecoration(first), CssValue::TextDecoration(second)) = (&parsed, &cloned)
        else { panic!("expected shared prepared shorthand") };
    assert!(std::sync::Arc::ptr_eq(first, second));
    let mut style = ComputedStyle::default();
    crate::css::apply_property(&mut style, "text-decoration", "overline wavy red 8px");
    crate::css::apply_css_value(&mut style, PropertyId::TextDecoration, &parsed);
    assert!(style.box_.text_decoration.underline);
    assert!(!style.box_.text_decoration.overline);
    assert_eq!(style.box_.text_decoration_style, TextDecorationStyle::Solid);
    assert_eq!(style.box_.text_decoration_color, None);
    assert_eq!(style.box_.text_decoration_thickness, CssLength::Auto);
    assert_eq!(crate::css::property_defs::get(PropertyId::TextDecoration).longhands,
        &[PropertyId::TextDecorationLine, PropertyId::TextDecorationStyle,
            PropertyId::TextDecorationColor, PropertyId::TextDecorationThickness]);
    let mut copied = ComputedStyle::default();
    crate::css::apply_property(&mut style, "text-decoration", "overline wavy red 8px");
    (crate::css::property_defs::get(PropertyId::TextDecoration).copy)(&mut copied, &style);
    assert_eq!(components(&copied), components(&style));
}

fn computed(doc: &crate::Document, id: u32) -> Vec<String> {
    TEXT_DECORATION_LONGHANDS.iter().map(|name| doc.computed_style_property_current(id, name)).collect()
}

#[test]
fn text_decoration_grammar_stylesheet_resets_duplicates_math_and_currentcolor_match_reference() {
    let mut doc = crate::parse_html(r#"<!doctype html><style>
        body { color:rgb(24,52,58) }
        #reset { text-decoration-color:red; text-decoration-thickness:8px; text-decoration:underline }
        #duplicate { text-decoration:underline red blue; text-decoration:underline dotted wavy;
            text-decoration:underline underline }
        #combined { text-decoration:rgb(12,110,80) wavy underline overline 3px }
        #math { text-decoration:underline calc(1px + 1px) }
        #dynamic { text-decoration:underline; color:blue }
        #blink { text-decoration:underline blink }
        </style><p id=reset>reset</p><p id=duplicate>duplicate</p><p id=combined>combined</p>
        <p id=math>math</p><p id=dynamic>dynamic</p><p id=blink>blink</p>"#);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 600.0);
    for (name, expected) in [
        ("reset", ["underline", "solid", "rgb(24, 52, 58)", "auto"]),
        ("duplicate", ["none", "solid", "rgb(24, 52, 58)", "auto"]),
        ("combined", ["underline overline", "wavy", "rgb(12, 110, 80)", "3px"]),
        ("math", ["underline", "solid", "rgb(24, 52, 58)", "2px"]),
        ("dynamic", ["underline", "solid", "rgb(0, 0, 255)", "auto"]),
        ("blink", ["underline blink", "solid", "rgb(24, 52, 58)", "auto"]),
    ] {
        assert_eq!(computed(&doc, doc.get_element_by_id(name).unwrap()), expected, "{name}");
    }
    for (name, expected) in [("reset", "underline"), ("duplicate", "none"),
        ("combined", "underline overline 3px wavy rgb(12, 110, 80)"), ("math", "underline 2px"),
        ("dynamic", "underline"), ("blink", "underline blink")] {
        assert_eq!(doc.computed_style_property_current(doc.get_element_by_id(name).unwrap(), "text-decoration"),
            expected, "computed shorthand {name}");
    }
}

#[test]
fn text_decoration_grammar_csswide_copy_reset_and_rollback_include_thickness() {
    for id in [PropertyId::TextDecoration, PropertyId::TextDecorationLine,
        PropertyId::TextDecorationStyle, PropertyId::TextDecorationColor, PropertyId::TextDecorationThickness] {
        assert!(!crate::css::properties::is_inherited(id), "{id:?}");
        assert!(!crate::css::property_defs::get(id).inherited, "{id:?}");
    }
    assert!(crate::css::properties::is_inherited(PropertyId::TextDecorationSkipInk));
    let mut doc = crate::parse_html(r#"<!doctype html><style>
        #parent { text-decoration:overline wavy red 8px }
        #inherit { text-decoration:inherit }
        #initial { text-decoration:underline blue 3px; text-decoration:initial }
        #unset { text-decoration:underline blue 3px; text-decoration:unset }
        #longhands { text-decoration:underline blue 3px; text-decoration-line:unset;
            text-decoration-style:unset; text-decoration-color:unset; text-decoration-thickness:unset }
        #parent { color:rgb(24,52,58) }
        @layer first, second;
        @layer first { #rollback { text-decoration:overline dotted green 6px } }
        @layer second { #rollback { text-decoration:underline red 2px; text-decoration:revert-layer } }
        </style><div id=parent><span id=inherit>I</span><span id=initial>I</span>
        <span id=unset>U</span><span id=longhands>L</span><span id=ordinary>O</span><span id=rollback>R</span></div>"#);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 600.0);
    let parent = doc.get_element_by_id("parent").unwrap();
    assert_eq!(computed(&doc, doc.get_element_by_id("inherit").unwrap()), computed(&doc, parent));
    for name in ["initial", "unset", "longhands", "ordinary"] {
        let values = computed(&doc, doc.get_element_by_id(name).unwrap());
        assert_eq!(values[0], "none", "{name}");
        assert_eq!(values[1], "solid", "{name}");
        assert_eq!(values[2], "rgb(24, 52, 58)", "{name}");
        assert_eq!(values[3], "auto", "{name}");
    }
    assert_eq!(computed(&doc, doc.get_element_by_id("rollback").unwrap()),
        ["overline", "dotted", "rgb(0, 128, 0)", "6px"]);
}

#[test]
fn text_decoration_grammar_cssom_four_longhand_expansion_pending_vars_and_removal() {
    let mut doc = crate::parse_html("<!doctype html><p id=target>Text</p>");
    let id = doc.get_element_by_id("target").unwrap();
    let mut engine = crate::layout::LayoutEngine::new();
    doc.set_style_property(id, "text-decoration", "rgb(12,110,80) wavy underline overline 3px !important");
    assert_eq!(doc.get_style_property(id, "text-decoration-thickness").as_deref(), Some("3px"));
    assert_eq!(doc.get_style_property(id, "text-decoration-line").as_deref(), Some("underline overline"));
    let old = doc.get_attribute(id, "style");
    doc.set_style_property(id, "text-decoration", "underline red blue");
    assert_eq!(doc.get_attribute(id, "style"), old);
    doc.set_style_property(id, "text-decoration", "underline");
    assert_eq!(doc.get_style_property(id, "text-decoration").as_deref(), Some("underline"));
    engine.layout(&mut doc, 400.0);
    assert_eq!(doc.get_style_property(id, "text-decoration-thickness").as_deref(), Some("initial"));
    assert_eq!(computed(&doc, id)[3], "auto");
    doc.set_style_property(id, "--decoration", "overline dotted blue 5px");
    doc.set_style_property(id, "text-decoration", "var(--decoration)");
    assert_eq!(doc.get_style_property(id, "text-decoration").as_deref(), Some("var(--decoration)"));
    assert_eq!(doc.get_style_property(id, "text-decoration-thickness").as_deref(), Some(""));
    engine.layout(&mut doc, 400.0);
    assert_eq!(computed(&doc, id), ["overline", "dotted", "rgb(0, 0, 255)", "5px"]);
    doc.set_style_property(id, "--decoration", "underline red blue");
    engine.layout(&mut doc, 400.0);
    assert_eq!(computed(&doc, id)[0], "none");
    assert_eq!(computed(&doc, id)[3], "auto");
    doc.set_style_property(id, "text-decoration", "initial");
    assert_eq!(doc.get_style_property(id, "text-decoration").as_deref(), Some("initial"));
    assert_eq!(doc.get_style_property(id, "text-decoration-thickness").as_deref(), Some("initial"));
    doc.set_style_property(id, "text-decoration", "");
    assert!(doc.get_style_property(id, "text-decoration-thickness").is_none_or(|value| value.is_empty()));
}

#[test]
fn text_decoration_grammar_contextual_colors_and_inherited_copy_do_not_capture_or_rebind_color() {
    let mut doc = crate::parse_html(r#"<!doctype html><style>
        #parent { color:red; text-decoration:underline currentColor 4px }
        #child { color:blue; text-decoration-color:currentColor; text-decoration:inherit }
        #mix { text-decoration:underline color-mix(in srgb, red, blue) }
        #light { color-scheme:light; text-decoration:underline light-dark(red, blue) }
        #dark { color-scheme:dark; text-decoration:underline light-dark(red, blue) }
        </style><div id=parent><span id=child>Inherited</span></div>
        <p id=mix>Mixed</p><p id=light>Light</p><p id=dark>Dark</p>"#);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 500.0);
    // CSS Color 4 §6.4: currentcolor computes to itself, so `inherit` copies the
    // keyword and it resolves against the child's own blue `color`.
    for (name, color) in [("parent", "rgb(255, 0, 0)"), ("child", "rgb(0, 0, 255)"),
        ("light", "rgb(255, 0, 0)"), ("dark", "rgb(0, 0, 255)")] {
        assert_eq!(computed(&doc, doc.get_element_by_id(name).unwrap())[2], color, "{name}");
    }
    let expected = parse_color("color-mix(in srgb, red, blue)").unwrap();
    let mixed = doc.find_webcore(doc.get_element_by_id("mix").unwrap()).unwrap();
    assert_eq!(mixed.style.box_.text_decoration_color, Some(expected));
    for source in ["underline light-dark(red, blue)", "underline color-mix(in srgb, CanvasText, CanvasText)"] {
        assert!(matches!(crate::css::pre_parse_value(PropertyId::TextDecoration, source), CssValue::Raw(_)),
            "contextual color must remain per-element: {source}");
    }
    let mut authored = crate::parse_html("<p id=target style='text-decoration:underline wavy red 3px !important'>Text</p>");
    let id = authored.get_element_by_id("target").unwrap();
    assert_eq!(authored.get_style_property(id, "text-decoration-thickness").as_deref(), Some("3px"));
    assert_eq!(authored.get_style_property_priority(id, "text-decoration-thickness").as_deref(), Some("important"));
    authored.set_style_property(id, "text-decoration-thickness", "5px");
    assert_eq!(authored.get_style_property(id, "text-decoration").as_deref(), Some(""), "mixed priorities cannot serialize a shorthand");
}

#[test]
fn text_decoration_grammar_cssom_canonical_order_and_omitted_initial_components_match_chrome() {
    let mut doc = crate::parse_html("<!doctype html><p id=target>Text</p>");
    let id = doc.get_element_by_id("target").unwrap();
    for (source, shorthand, expected) in [
        ("underline", "underline", ["underline", "initial", "initial", "initial"]),
        ("from-font", "from-font", ["initial", "initial", "initial", "from-font"]),
        ("underline wavy red 3px", "underline 3px wavy red", ["underline", "wavy", "red", "3px"]),
    ] {
        doc.set_style_property(id, "text-decoration", source);
        assert_eq!(doc.get_style_property(id, "text-decoration").as_deref(), Some(shorthand), "{source}");
        for (name, value) in TEXT_DECORATION_LONGHANDS.iter().zip(expected) {
            assert_eq!(doc.get_style_property(id, name).as_deref(), Some(value), "{source}: {name}");
        }
    }
    let mut doc = crate::parse_html(r#"<!doctype html><style>
        #symbolic { color:red; text-decoration:underline currentColor; color:blue }
        #explicit { color:red; text-decoration:underline red }
        #parent { color:red; text-decoration:underline currentColor 4px }
        #child { color:blue; text-decoration:inherit }
        </style><p id=symbolic>Symbolic</p><p id=explicit>Explicit</p>
        <div id=parent><span id=child>Inherited</span></div>"#);
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 500.0);
    // CSS Color 4: currentcolor computes to itself and inherits as a keyword,
    // not as the parent's resolved red. Decoration propagation is separate.
    for (name, expected) in [("symbolic", "underline"), ("explicit", "underline rgb(255, 0, 0)"),
        ("parent", "underline 4px"), ("child", "underline 4px")] {
        assert_eq!(doc.computed_style_property_current(doc.get_element_by_id(name).unwrap(), "text-decoration"),
            expected, "{name}");
    }
    let child = doc.find_webcore(doc.get_element_by_id("child").unwrap()).unwrap();
    assert!(child.style.rare().text_decoration_current_color, "inherit keeps currentcolor symbolic");
    assert_eq!(child.style.box_.text_decoration_color.unwrap_or(child.style.text.color), parse_color("blue").unwrap());
    assert_eq!(child.style.text.color, parse_color("blue").unwrap());
}

/// A `currentcolor` decoration follows the text's colour: the
/// `-webkit-text-stroke-color` when the text is stroked (and the stroke
/// colour is set and opaque), else the `-webkit-text-fill-color`, each
/// defaulting to `color` (Chrome 156; WPT `text-decoration-color`).
#[test]
fn currentcolor_decorations_take_the_text_stroke_or_fill_color() {
    let doc = crate::Renderer::new().load_html("<!doctype html><style>u{text-decoration:underline}</style>
        <u id=plain style='color:gray'>a</u>
        <u id=set style='color:gray;text-decoration-color:blue'>a</u>
        <u id=fill style='color:gray;-webkit-text-fill-color:green'>a</u>
        <u id=stroke style='color:gray;-webkit-text-stroke:1px red;-webkit-text-fill-color:green'>a</u>
        <u id=clear style='color:gray;-webkit-text-stroke:1px transparent;-webkit-text-fill-color:green'>a</u>
        <u id=zero style='color:gray;-webkit-text-stroke:0 red'>a</u>", 400.0);
    let color = |id: &str| doc.get_node(doc.get_element_by_id(id).unwrap()).unwrap().style.used_text_decoration_color();
    let named = |name: &str| match name {
        "gray" => crate::types::Color::rgba(128, 128, 128, 255),
        "blue" => crate::types::Color::rgba(0, 0, 255, 255),
        "green" => crate::types::Color::rgba(0, 128, 0, 255),
        _ => crate::types::Color::rgba(255, 0, 0, 255),
    };
    assert_eq!(color("plain"), named("gray"));
    assert_eq!(color("set"), named("blue"));
    assert_eq!(color("fill"), named("green"));
    assert_eq!(color("stroke"), named("red"));
    assert_eq!(color("clear"), named("green"), "a transparent stroke does not colour the line");
    assert_eq!(color("zero"), named("gray"));
    assert_eq!(crate::types::DecorationOrigin::of(&doc.get_node(doc.get_element_by_id("stroke").unwrap()).unwrap().style).color,
        named("red"));
}

/// css-text-decor-3 §2.1: the lines deriving from one decorating box keep a
/// single thickness and position on a line, so a raised, smaller `<sup>`
/// inside an underlined paragraph carries the paragraph's underline at the
/// paragraph's baseline (WPT `text-decoration-subelements-002/003`).
#[test]
fn a_decorating_box_keeps_one_underline_thickness_and_position_under_a_superscript() {
    let mut renderer = crate::Renderer::new();
    let mut doc = renderer.load_html("<!doctype html><style>*{margin:0}body{background:white}
        div{font:32px sans-serif;color:transparent;text-decoration:underline green;text-decoration-skip-ink:none}</style>
        <div><span id=a>ab</span><sup id=s>2</sup><span id=b>cd</span></div>", 400.0);
    let mut pm = tiny_skia::Pixmap::new(400, 80).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let rect = |id: &str| doc.get_bounding_client_rect(doc.get_element_by_id(id).unwrap()).unwrap();
    let green_rows = |r: crate::types::Rect| -> Vec<u32> {
        let x = (r.x + r.w / 2.0) as u32;
        (0..80).filter(|&y| {
            let p = pm.pixel(x, y).unwrap();
            p.green() > 100 && p.red() < 80 && p.blue() < 80
        }).collect()
    };
    let (a, s, b) = (green_rows(rect("a")), green_rows(rect("s")), green_rows(rect("b")));
    assert!(a.len() >= 2, "32px text underlines 3px thick: {a:?}");
    assert_eq!(a, s, "the superscript carries the paragraph's underline unchanged");
    assert_eq!(a, b);
}
