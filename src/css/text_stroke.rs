//! Compatibility text fill and stroke properties; no changes to glyph metrics.
use crate::types::{Color, ComputedStyle, CssLength};

pub(crate) fn parse_width(value: &str) -> Option<CssLength> {
    super::value_parse::parse_border_width(value)
}

pub(crate) fn parse_color(value: &str) -> Option<Option<Color>> {
    let value = value.trim();
    if super::syntax::keyword_eq(value, "currentcolor") {
        Some(None)
    } else {
        super::value_parse::parse_color(value).map(Some)
    }
}

struct StrokeComponents<'a> {
    width: Option<(&'a str, CssLength)>,
    color: Option<(&'a str, Option<Color>)>,
}

fn parse_components(value: &str) -> Option<StrokeComponents<'_>> {
    let parts = super::syntax::split_component_values(value);
    if parts.is_empty() || parts.len() > 2 { return None; }
    let mut width = None;
    let mut color = None;
    for part in parts {
        if let Some(parsed) = parse_width(part) {
            if width.replace((part, parsed)).is_some() { return None; }
        } else {
            let parsed = parse_color(part)?;
            if color.replace((part, parsed)).is_some() { return None; }
        }
    }
    Some(StrokeComponents { width, color })
}

pub(super) fn parse_stroke(value: &str) -> Option<(CssLength, Option<Color>)> {
    let parsed = parse_components(value)?;
    Some((parsed.width.map_or(CssLength::Zero, |(_, value)| value),
        parsed.color.and_then(|(_, value)| value)))
}

pub(crate) fn stroke_components(value: &str) -> Option<(Option<&str>, Option<&str>)> {
    let parsed = parse_components(value)?;
    Some((parsed.width.map(|(source, _)| source), parsed.color.map(|(source, _)| source)))
}

pub(super) fn apply_width(style: &mut ComputedStyle, value: &str) {
    if let Some(width) = parse_width(value) {
        if style.rare().text_stroke_width != width { style.rare_mut().text_stroke_width = width; }
    }
}

pub(super) fn apply_stroke_color(style: &mut ComputedStyle, value: &str) {
    if let Some(color) = parse_color(value) {
        if style.rare().text_stroke_color != color { style.rare_mut().text_stroke_color = color; }
    }
}

pub(super) fn apply_fill_color(style: &mut ComputedStyle, value: &str) {
    if let Some(color) = parse_color(value) {
        if style.rare().text_fill_color != color { style.rare_mut().text_fill_color = color; }
    }
}

pub(super) fn apply_stroke(style: &mut ComputedStyle, value: &str) {
    let Some((width, color)) = parse_stroke(value) else { return; };
    if style.rare().text_stroke_width != width || style.rare().text_stroke_color != color {
        let rare = style.rare_mut();
        rare.text_stroke_width = width;
        rare.text_stroke_color = color;
    }
}

pub(super) fn copy_width(dst: &mut ComputedStyle, src: &ComputedStyle) {
    if dst.rare().text_stroke_width != src.rare().text_stroke_width {
        dst.rare_mut().text_stroke_width = src.rare().text_stroke_width.clone();
    }
}

pub(super) fn copy_stroke_color(dst: &mut ComputedStyle, src: &ComputedStyle) {
    if dst.rare().text_stroke_color != src.rare().text_stroke_color {
        dst.rare_mut().text_stroke_color = src.rare().text_stroke_color;
    }
}

pub(super) fn copy_fill_color(dst: &mut ComputedStyle, src: &ComputedStyle) {
    if dst.rare().text_fill_color != src.rare().text_fill_color {
        dst.rare_mut().text_fill_color = src.rare().text_fill_color;
    }
}

pub(super) fn finalize(style: &mut ComputedStyle, resolve: &impl Fn(&CssLength) -> f32) {
    super::fill_stroke::finalize(style, resolve);
    let width = &style.rare().text_stroke_width;
    if matches!(width, CssLength::Zero) || matches!(width, CssLength::Px(value) if *value >= 0.0) { return; }
    let computed = CssLength::Px(resolve(width).max(0.0));
    style.rare_mut().text_stroke_width = computed;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::{apply_property, properties::PropertyId};

    #[test]
    fn webkit_text_paint_defaults_and_inheritance_do_not_allocate_rare_storage() {
        let parent = ComputedStyle::default();
        assert_eq!(parent.rare().text_stroke_width, CssLength::Zero);
        assert_eq!(crate::types::RareStyle::default().text_stroke_width, CssLength::Zero);
        assert_eq!(parent.rare().text_stroke_color, None);
        assert_eq!(parent.rare().text_fill_color, None);
        let mut child = ComputedStyle::default();
        child.inherit_from(&parent);
        assert!(child.rare.is_none());
        apply_property(&mut child, "-webkit-text-stroke", "0 currentcolor");
        apply_property(&mut child, "-webkit-text-fill-color", "currentcolor");
        assert!(child.rare.is_none());
        for name in ["-webkit-text-stroke-width", "-webkit-text-stroke-color", "-webkit-text-fill-color"] {
            let id = crate::css::properties::resolve(name);
            assert!(crate::css::properties::is_inherited(id), "{name}");
            assert!(crate::css::property_defs::get(PropertyId::All).longhands.contains(&id));
        }
    }

    #[test]
    fn webkit_text_paint_grammar_and_invalid_overrides_are_atomic() {
        for value in ["1px red", "red .1em", "thin", "medium blue", "thick",
            "0", "white", "currentcolor", "calc(1px + .1em) rgb(255 0 0)",
            r"1p\78 /**/ current\63 olor"] {
            assert!(crate::css::parser::supports_declaration_matches("-webkit-text-stroke", value), "{value}");
        }
        for value in ["", "1.", "1.px", "1", "-1px", "10%", "calc(1%)",
            "calc(1)", "calc(1px + 1%)", "1px 2px", "red blue", "1px red junk",
            "none", "inherit red"] {
            assert!(!crate::css::parser::supports_declaration_matches("-webkit-text-stroke", value), "{value}");
            for compiled in [false, true] {
                let mut style = ComputedStyle::default();
                apply_property(&mut style, "-webkit-text-stroke", "2px red");
                apply_property(&mut style, "-webkit-text-fill-color", "blue");
                let before = style.clone();
                if compiled {
                    let value = crate::css::pre_parse_value(PropertyId::WebkitTextStroke, value);
                    crate::css::apply::apply_css_value(&mut style, PropertyId::WebkitTextStroke, &value);
                } else {
                    apply_property(&mut style, "-webkit-text-stroke", value);
                }
                assert_eq!(style, before, "{value}, compiled={compiled}");
            }
        }
        let mut style = ComputedStyle::default();
        apply_property(&mut style, "-webkit-text-fill-color", "blue");
        let color = style.text.color;
        apply_property(&mut style, "-webkit-text-stroke", "2px red");
        apply_property(&mut style, "-webkit-text-stroke", "white");
        assert_eq!(style.rare().text_stroke_width, CssLength::Zero);
        assert_eq!(style.rare().text_stroke_color, Some(Color::WHITE));
        apply_property(&mut style, "-webkit-text-stroke", "thin");
        assert_eq!(style.rare().text_stroke_width, CssLength::Px(1.0));
        assert_eq!(style.rare().text_stroke_color, None);
        assert_eq!(style.rare().text_fill_color, Some(Color::rgb(0, 0, 255)));
        assert_eq!(style.text.color, color);
    }

    #[test]
    fn webkit_text_paint_width_math_and_keyword_computation() {
        for (source, expected) in [("thin", 1.0), ("medium", 3.0), ("thick", 5.0),
            (".1em", 2.0), (".25rem", 4.0), ("1vw", 8.0),
            ("calc(.1em + 1px)", 3.0), ("min(3px, .2em)", 3.0),
            ("calc(-1px)", 0.0)] {
            let mut style = ComputedStyle::default();
            apply_property(&mut style, "-webkit-text-stroke-width", source);
            assert!(crate::css::parser::supports_declaration_matches("-webkit-text-stroke-width", source), "{source}");
            finalize(&mut style, &|length| length.resolve_vp(20.0, 0.0, 16.0, 800.0, 600.0));
            let width = style.rare().text_stroke_width.resolve_vp(20.0, 0.0, 16.0, 800.0, 600.0);
            assert!((width - expected).abs() < 0.00001, "{source}: {width}");
        }
    }

    #[test]
    fn webkit_text_paint_serial_parallel_inline_and_pseudo_inheritance() {
        let html = r#"<style>
            #parent { color:red; font-size:20px; -webkit-text-stroke:calc(.1em + 1px) currentcolor }
            #child { color:blue; font-size:50px }
            #own { color:green; -webkit-text-stroke:1px white; -webkit-text-fill-color:black }
            #child::before { content:'x'; font-size:40px }
            #parent::after { content:'y'; font-size:40px; -webkit-text-stroke-width:.1em }
            </style><div id=parent><span id=child>Child</span>
            <span id=own>Own</span><span id=inline style='-webkit-text-stroke:2px black;-webkit-text-fill-color:transparent'>Inline</span></div>"#;
        for parallel in [false, true] {
            let mut doc = crate::parse_html(html);
            if parallel {
                let empty = std::collections::HashSet::new();
                crate::css::apply_cascade_parallel(&mut doc.root, &doc.stylesheet, None,
                    16.0, 800.0, 600.0, 0, false, &empty, &empty, 0, "");
            } else {
                crate::css::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None,
                    16.0, 800.0, 600.0, 0, false);
            }
            let node = |id| doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap();
            assert_eq!(node("parent").style.rare().text_stroke_width, CssLength::Px(3.0));
            let child = &node("child").style;
            assert_eq!(child.rare().text_stroke_width, CssLength::Px(3.0));
            assert_eq!(child.rare().text_stroke_color, None);
            assert_eq!(child.rare().text_stroke_color.unwrap_or(child.text.color), Color::rgb(0, 0, 255));
            assert_eq!(child.before_style.as_ref().unwrap().rare().text_stroke_width, CssLength::Px(3.0));
            assert_eq!(node("parent").style.after_style.as_ref().unwrap().rare().text_stroke_width, CssLength::Px(4.0));
            assert_eq!(node("own").style.rare().text_stroke_color, Some(Color::WHITE));
            assert_eq!(node("own").style.rare().text_fill_color, Some(Color::BLACK));
            assert_eq!(node("inline").style.rare().text_stroke_width, CssLength::Px(2.0));
            assert_eq!(node("inline").style.rare().text_fill_color, Some(Color::TRANSPARENT));
        }
    }

    #[test]
    fn webkit_text_paint_variables_keywords_and_layer_rollback() {
        let mut doc = crate::parse_html(r#"<style>
            @layer base, top;
            @layer base { #rollback { -webkit-text-stroke:2px red } }
            @layer top { #rollback { -webkit-text-stroke:3px blue; -webkit-text-stroke:revert-layer } }
            #parent { color:red; font-size:20px; -webkit-text-stroke:2px red; -webkit-text-fill-color:blue }
            #variable { --paint:calc(.1em + 1px) white; -webkit-text-stroke:var(--paint) }
            #invalid { --bad:1px red blue; -webkit-text-stroke:var(--bad) }
            #initial { -webkit-text-stroke:initial; -webkit-text-fill-color:initial; color:green }
            #unset { -webkit-text-stroke:unset; -webkit-text-fill-color:unset }
            #inherit { -webkit-text-stroke:4px black; -webkit-text-stroke:inherit }
            </style><div id=parent><span id=variable></span><span id=invalid></span>
            <span id=initial></span><span id=unset></span><span id=inherit></span></div><div id=rollback></div>"#);
        let node = |id| doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap();
        assert_eq!(node("variable").style.rare().text_stroke_width, CssLength::Px(3.0));
        assert_eq!(node("variable").style.rare().text_stroke_color, Some(Color::WHITE));
        assert_eq!(node("invalid").style.rare().text_stroke_width, CssLength::Px(2.0));
        assert_eq!(node("invalid").style.rare().text_stroke_color, Some(Color::rgb(255, 0, 0)));
        assert_eq!(node("initial").style.rare().text_stroke_width, CssLength::Zero);
        assert_eq!(node("initial").style.rare().text_fill_color, None);
        for id in ["unset", "inherit", "rollback"] {
            assert_eq!(node(id).style.rare().text_stroke_width, CssLength::Px(2.0), "{id}");
            assert_eq!(node(id).style.rare().text_stroke_color, Some(Color::rgb(255, 0, 0)), "{id}");
        }
        let initial = doc.get_element_by_id("initial").unwrap();
        assert_eq!(doc.computed_style_property(initial, "-webkit-text-fill-color"), "rgb(0, 128, 0)");
    }

    #[test]
    fn webkit_text_paint_cssom_and_computed_style_preserve_atomic_shorthands() {
        let mut doc = crate::parse_html("<div id=a style='color:blue;font-size:20px'></div>");
        let id = doc.get_element_by_id("a").unwrap();
        doc.set_style_property(id, "-webkit-text-stroke", "red .1em");
        assert_eq!(doc.get_style_property(id, "-webkit-text-stroke-width").as_deref(), Some(".1em"));
        assert_eq!(doc.get_style_property(id, "-webkit-text-stroke-color").as_deref(), Some("red"));
        assert_eq!(doc.computed_style_property(id, "-webkit-text-stroke-width"), "2px");
        assert_eq!(doc.computed_style_property(id, "-webkit-text-stroke"), "2px rgb(255, 0, 0)");
        for (name, invalid) in [("-webkit-text-stroke", "1px red blue"),
            ("-webkit-text-stroke-width", "1.px"), ("-webkit-text-stroke-color", "bogus"),
            ("-webkit-text-fill-color", "red blue")] {
            let before = doc.get_attribute(id, "style");
            doc.set_style_property(id, name, invalid);
            assert_eq!(doc.get_attribute(id, "style"), before, "{name}: {invalid}");
        }
        doc.set_style_property(id, "-webkit-text-stroke", "2px");
        assert_eq!(doc.computed_style_property(id, "-webkit-text-stroke-color"), "rgb(0, 0, 255)");
        doc.set_style_property(id, "-webkit-text-fill-color", "transparent");
        assert_eq!(doc.computed_style_property(id, "-webkit-text-fill-color"), "rgba(0, 0, 0, 0)");
        doc.set_style_property(id, "-webkit-text-stroke", r"\69 nitial");
        assert_eq!(doc.computed_style_property(id, "-webkit-text-stroke-width"), "0px");
    }
}
