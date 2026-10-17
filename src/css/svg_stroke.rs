//! Shared checked SVG stroke distance grammar.

use crate::types::CssLength;
use std::sync::Arc;

pub(crate) fn parse_distance(value: &str, nonnegative: bool) -> Option<CssLength> {
    if let Some(number) = super::calc::parse_css_number(value) {
        if nonnegative && number < 0.0 && !super::calc::is_math_function(value.trim()) {
            return None;
        }
        return Some(if number == 0.0 { CssLength::Zero } else { CssLength::Px(number) });
    }
    let grammar = if nonnegative { super::value_parse::BoxLengthGrammar::Padding }
        else { super::value_parse::BoxLengthGrammar::Offset };
    let length = super::value_parse::parse_box_length(value, grammar)?;
    (!length.is_auto()).then_some(length)
}

pub(crate) fn parse_dasharray(value: &str) -> Option<Arc<[CssLength]>> {
    if super::syntax::keyword_eq(value, "none") { return Some(Arc::from([])); }
    let mut distances = Vec::new();
    for group in super::split_top_level_commas(value) {
        let tokens = super::syntax::split_component_tokens(group);
        if tokens.is_empty() { return None; }
        for token in tokens { distances.push(parse_distance(token, true)?); }
    }
    (!distances.is_empty()).then(|| distances.into())
}

pub(crate) fn compute_distances(
    array: &mut Option<Arc<[CssLength]>>,
    offset: &mut CssLength,
    resolve: &impl Fn(&CssLength) -> f32,
) {
    let needs_context = |length: &CssLength| !matches!(length,
        CssLength::Px(_) | CssLength::Percent(_) | CssLength::Zero);
    if let Some(values) = array.as_mut()
        && values.iter().any(needs_context)
    {
        for value in Arc::make_mut(values) {
            super::calc::compute_length_percentage(value, resolve);
        }
    }
    super::calc::compute_length_percentage(offset, resolve);
}

pub(crate) fn finalize(style: &mut crate::types::ComputedStyle,
    resolve: &impl Fn(&CssLength) -> f32,
) {
    if style.rare().svg_stroke_dasharray.is_none()
        && style.rare().svg_stroke_dashoffset.is_none() { return; }
    let rare = style.rare_mut();
    let mut offset = rare.svg_stroke_dashoffset.take().unwrap_or(CssLength::Zero);
    compute_distances(&mut rare.svg_stroke_dasharray, &mut offset, resolve);
    if offset != CssLength::Zero { rare.svg_stroke_dashoffset = Some(offset); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_dash_grammar_preserves_units_and_checks_the_entire_list() {
        for value in ["none", "0", "2 3 4", "2px, 3em, 4%", "calc(2px + 3%) 4"] {
            assert!(parse_dasharray(value).is_some(), "{value}");
            assert!(crate::css::parser::supports_declaration_matches("stroke-dasharray", value));
        }
        for value in ["", "auto", "-2 3", "2px -3em", "2,,3", "2,", ",2", "2 garbage"] {
            assert!(parse_dasharray(value).is_none(), "{value}");
            assert!(!crate::css::parser::supports_declaration_matches("stroke-dasharray", value));
        }
        assert!(matches!(parse_dasharray("2px 3em 4%").unwrap().as_ref(),
            [CssLength::Px(2.0), CssLength::Em(3.0), CssLength::Percent(4.0)]));
        assert_eq!(parse_distance("-2", false), Some(CssLength::Px(-2.0)));
    }

    #[test]
    fn svg_dash_typed_and_raw_application_share_values_and_resets() {
        use crate::css::properties::{resolve, PropertyId};
        use crate::types::{ComputedStyle, CssValue, SPECIFIED_SVG_DASHARRAY};
        let values = parse_dasharray("2em, 3%").unwrap();
        let mut typed = ComputedStyle::default();
        crate::css::apply_css_value(&mut typed, PropertyId::StrokeDasharray,
            &CssValue::LengthList(values.clone()));
        assert!(Arc::ptr_eq(typed.rare().svg_stroke_dasharray.as_ref().unwrap(), &values));
        let mut raw = ComputedStyle::default();
        crate::css::apply_property(&mut raw, "stroke-dasharray", "2em, 3%");
        assert_eq!(raw.rare().svg_stroke_dasharray, typed.rare().svg_stroke_dasharray);
        crate::css::apply_property(&mut raw, "stroke-dasharray", "-1px");
        assert_eq!(raw.rare().svg_stroke_dasharray, typed.rare().svg_stroke_dasharray);
        (crate::css::property_defs::get(resolve("stroke-dasharray")).copy)(&mut raw, &typed);
        assert!(Arc::ptr_eq(raw.rare().svg_stroke_dasharray.as_ref().unwrap(), &values));
        crate::css::apply_css_value(&mut raw, PropertyId::StrokeDasharray, &CssValue::Initial);
        assert!(raw.rare().svg_stroke_dasharray.is_none());
        assert_ne!(raw.rare().specified_svg_paint_props & SPECIFIED_SVG_DASHARRAY, 0);
    }

    #[test]
    fn svg_dash_inherits_computed_font_distances_without_copying_absolute_lists() {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html_vp("<!doctype html><style>#parent{font-size:10px;stroke-dasharray:1em 20%;stroke-dashoffset:.5em}#child{font-size:20px}</style><svg width='100' height='100'><g id='parent'><path id='child' d='M0 50H100'/></g></svg>", 100.0, 100.0);
        let parent = doc.get_element_by_id("parent").unwrap();
        let child = doc.get_element_by_id("child").unwrap();
        assert_eq!(doc.computed_style_property_current(child, "stroke-dasharray"), "10px, 20%");
        assert_eq!(doc.computed_style_property_current(child, "stroke-dashoffset"), "5px");
        let a = doc.get_computed_style(parent).unwrap().rare().svg_stroke_dasharray.as_ref().unwrap();
        let b = doc.get_computed_style(child).unwrap().rare().svg_stroke_dasharray.as_ref().unwrap();
        assert!(Arc::ptr_eq(a, b));
    }
}
