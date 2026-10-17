//! Checked paint-order declaration grammar; omitted phases are appended at paint time.

use crate::types::{ComputedStyle, PaintOrder, PaintPhase};

pub(crate) fn parse(value: &str) -> Option<PaintOrder> {
    if super::syntax::keyword_eq(value, "normal") { return Some(PaintOrder::NORMAL); }
    let tokens = super::syntax::split_component_tokens(value);
    if tokens.is_empty() || tokens.len() > 3 { return None; }
    let mut phases = [PaintPhase::Fill; 3];
    for (index, token) in tokens.iter().enumerate() {
        phases[index] = if super::syntax::keyword_eq(token, "fill") { PaintPhase::Fill }
            else if super::syntax::keyword_eq(token, "stroke") { PaintPhase::Stroke }
            else if super::syntax::keyword_eq(token, "markers") { PaintPhase::Markers }
            else { return None; };
    }
    PaintOrder::from_specified(&phases[..tokens.len()])
}

pub(crate) fn set(style: &mut ComputedStyle, order: PaintOrder) {
    let value = (order != PaintOrder::NORMAL).then_some(order);
    if style.rare().paint_order != value { style.rare_mut().paint_order = value; }
}

pub(super) fn apply(style: &mut ComputedStyle, source: &str) {
    if let Some(order) = parse(source) { set(style, order); }
}

pub(super) fn copy(dst: &mut ComputedStyle, src: &ComputedStyle) { set(dst, src.paint_order()); }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::properties::PropertyId;

    #[test]
    fn paint_order_grammar_completes_missing_phases_without_changing_serialization() {
        for (source, expected, before) in [
            ("normal", [PaintPhase::Fill, PaintPhase::Stroke, PaintPhase::Markers], false),
            ("fill", [PaintPhase::Fill, PaintPhase::Stroke, PaintPhase::Markers], false),
            ("stroke", [PaintPhase::Stroke, PaintPhase::Fill, PaintPhase::Markers], true),
            ("markers", [PaintPhase::Markers, PaintPhase::Fill, PaintPhase::Stroke], false),
            ("markers stroke", [PaintPhase::Markers, PaintPhase::Stroke, PaintPhase::Fill], true),
            ("stroke markers fill", [PaintPhase::Stroke, PaintPhase::Markers, PaintPhase::Fill], true),
        ] {
            let order = parse(source).unwrap();
            assert_eq!(order.phases(), expected, "{source}");
            assert_eq!(order.stroke_before_fill(), before, "{source}");
            assert_eq!(order.to_css(), source);
            assert!(crate::css::parser::supports_declaration_matches("paint-order", source));
        }
        assert_eq!(parse(r"STROKE/**/m\61 rkers").unwrap().to_css(), "stroke markers");
        assert_eq!(parse(r"\6e ormal"), Some(PaintOrder::NORMAL));
        assert_ne!(parse("normal"), parse("fill stroke markers"));
        let mut style = ComputedStyle::default();
        assert_eq!(style.paint_order(), PaintOrder::NORMAL);
        apply(&mut style, "normal");
        let parent = style.clone();
        style.inherit_from(&parent);
        assert!(style.rare.is_none(), "normal order must not allocate rare storage");
    }

    #[test]
    fn paint_order_invalid_declarations_preserve_raw_compiled_and_cssom_values() {
        for source in ["", "fill fill", "stroke stroke", "markers markers", "normal fill",
            "normal normal", "fill, stroke", "fill stroke markers fill", "stroke junk",
            "stroke()", "stroke !important"] {
            assert!(parse(source).is_none(), "{source}");
            assert!(!crate::css::parser::supports_declaration_matches("paint-order", source), "{source}");
            for compiled in [false, true] {
                let mut style = ComputedStyle::default();
                apply(&mut style, "markers stroke");
                let before = style.clone();
                if compiled {
                    let value = crate::css::pre_parse_value(PropertyId::PaintOrder, source);
                    crate::css::apply::apply_css_value(&mut style, PropertyId::PaintOrder, &value);
                } else { crate::css::apply_property(&mut style, "paint-order", source); }
                assert_eq!(style, before, "{source}, compiled={compiled}");
            }
        }
        let mut doc = crate::parse_html("<span id=a></span>");
        let id = doc.get_element_by_id("a").unwrap();
        for source in ["stroke", "markers stroke", "fill stroke markers", "normal"] {
            doc.set_style_property(id, "paint-order", source);
            assert_eq!(doc.computed_style_property(id, "paint-order"), source);
        }
        let before = doc.get_attribute(id, "style");
        doc.set_style_property(id, "paint-order", "fill fill");
        assert_eq!(doc.get_attribute(id, "style"), before);
    }

    #[test]
    fn paint_order_inherits_resets_rolls_back_and_samples_discretely() {
        let mut doc = crate::parse_html(r#"<style>
            @layer base { #rollback { paint-order:markers stroke } }
            @layer top { #rollback { paint-order:fill; paint-order:revert-layer } }
            #parent { paint-order:stroke }
            #own { paint-order:normal }
            #variable { --order:markers stroke; paint-order:var(--order) }
            #initial { paint-order:initial }
            #inherit { paint-order:inherit }
            </style><div id=parent><span id=child>x</span><span id=own>x</span>
            <span id=initial>x</span><span id=inherit>x</span></div>
            <span id=rollback>x</span><span id=variable>x</span>"#);
        crate::css::apply_cascade_vp(&mut doc.root, &doc.stylesheet, None,
            16.0, 800.0, 600.0, 0, false);
        for (id, expected) in [("parent", "stroke"), ("child", "stroke"), ("own", "normal"),
            ("initial", "normal"), ("inherit", "stroke"), ("rollback", "markers stroke"),
            ("variable", "markers stroke")] {
            let node = doc.get_box_by_id(doc.get_element_by_id(id).unwrap()).unwrap();
            assert_eq!(node.style.paint_order().to_css(), expected, "{id}");
            assert!(!node.style.uses_unprefixed_fill());
            assert!(!node.style.uses_unprefixed_stroke());
        }
        let mut style = ComputedStyle::default();
        let value = crate::css::pre_parse_value(PropertyId::PaintOrder, "stroke markers");
        assert!(matches!(value, crate::types::CssValue::PaintOrder(_)));
        crate::css::apply::apply_css_value(&mut style, PropertyId::PaintOrder, &value);
        let snapshot = crate::types::animation_helpers::extract_animation_style_for(&style,
            |property| property == "paint-order");
        assert_eq!(snapshot["paint-order"], "stroke markers");
        assert!(crate::types::animation_helpers::is_discrete_transition_property("paint-order"));
        assert!(!crate::types::animation_runtime::animation_property_affects_layout("paint-order"));
        for (t, expected) in [(0.0, "normal"), (0.499, "normal"),
            (0.5, "stroke markers"), (1.0, "stroke markers")] {
            assert_eq!(crate::types::animation_helpers::interpolate_property_value(
                "paint-order", "normal", "stroke markers", t), expected);
        }
    }
}
