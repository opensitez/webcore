//! Checked scroll spacing: padding accepts nonnegative length-percentages and
//! auto; margins accept signed lengths, never percentages (Scroll Snap 1).

use crate::types::{ComputedStyle, CssLength, LogicalDeclaration, LogicalSlot, PhysicalSide};
use super::value_parse::{self, BoxLengthGrammar};

pub(crate) const ANIMATION_LONGHANDS: &[&str] = &[
    "scroll-padding-top", "scroll-padding-right", "scroll-padding-bottom", "scroll-padding-left",
    "scroll-margin-top", "scroll-margin-right", "scroll-margin-bottom", "scroll-margin-left",
    "scroll-padding-block-start", "scroll-padding-block-end", "scroll-padding-inline-start", "scroll-padding-inline-end",
    "scroll-margin-block-start", "scroll-margin-block-end", "scroll-margin-inline-start", "scroll-margin-inline-end",
];

pub(crate) fn shorthand_longhands(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "scroll-padding" => &ANIMATION_LONGHANDS[..4],
        "scroll-margin" => &ANIMATION_LONGHANDS[4..8],
        "scroll-padding-block" => &ANIMATION_LONGHANDS[8..10],
        "scroll-padding-inline" => &ANIMATION_LONGHANDS[10..12],
        "scroll-margin-block" => &ANIMATION_LONGHANDS[12..14],
        "scroll-margin-inline" => &ANIMATION_LONGHANDS[14..16],
        _ => return None,
    })
}

pub(crate) fn longhand_is_padding(name: &str) -> Option<bool> {
    use super::properties::PropertyId::*;
    Some(match super::properties::resolve(name) {
        ScrollPaddingTop | ScrollPaddingRight | ScrollPaddingBottom | ScrollPaddingLeft
        | ScrollPaddingBlockStart | ScrollPaddingBlockEnd | ScrollPaddingInlineStart | ScrollPaddingInlineEnd => true,
        ScrollMarginTop | ScrollMarginRight | ScrollMarginBottom | ScrollMarginLeft
        | ScrollMarginBlockStart | ScrollMarginBlockEnd | ScrollMarginInlineStart | ScrollMarginInlineEnd => false,
        _ => return None,
    })
}

pub(crate) fn animation_value<'a>(style: &'a ComputedStyle, name: &str) -> Option<&'a CssLength> {
    use super::properties::PropertyId::*;
    let (mode, direction) = style.logical_property_axes();
    let id = super::properties::physical_longhand(super::properties::resolve(name), mode, direction);
    let (is_padding, side) = match id {
        ScrollPaddingTop => (true, PhysicalSide::Top),
        ScrollPaddingRight => (true, PhysicalSide::Right),
        ScrollPaddingBottom => (true, PhysicalSide::Bottom),
        ScrollPaddingLeft => (true, PhysicalSide::Left),
        ScrollMarginTop => (false, PhysicalSide::Top),
        ScrollMarginRight => (false, PhysicalSide::Right),
        ScrollMarginBottom => (false, PhysicalSide::Bottom),
        ScrollMarginLeft => (false, PhysicalSide::Left),
        _ => return None,
    };
    Some(get(style, is_padding, side))
}

pub(crate) fn parse_animation_value(name: &str, source: &str) -> Option<CssLength> {
    if longhand_is_padding(name)? { padding(source) } else { margin(source) }
}

pub(crate) fn inline_expansion(name: &str, source: &str) -> Option<Vec<(&'static str, String)>> {
    let names = shorthand_longhands(name)?;
    if super::apply::value_needs_substitution(source) { return None; }
    if let Some(keyword) = super::rule::css_wide_keyword(source) {
        return Some(names.iter().map(|name| (*name, keyword.to_owned())).collect());
    }
    let is_padding = longhand_is_padding(names[0])?;
    if names.len() == 4 { shorthand(source, is_padding)?; } else { pair(source, is_padding)?; }
    let tokens = super::syntax::split_component_tokens(source);
    let indices = match tokens.len() {
        1 => [0, 0, 0, 0],
        2 => [0, 1, 0, 1],
        3 => [0, 1, 2, 1],
        _ => [0, 1, 2, 3],
    };
    Some(names.iter().enumerate().map(|(index, name)| (*name, tokens[indices[index]].to_owned())).collect())
}

pub(super) fn padding(source: &str) -> Option<CssLength> {
    let tokens = super::syntax::split_component_tokens(source);
    if tokens.len() != 1 { return None; }
    padding_component(tokens[0])
}

fn padding_component(source: &str) -> Option<CssLength> {
    if super::syntax::keyword_eq(source.trim(), "auto") { return Some(CssLength::Auto); }
    value_parse::parse_box_length(source, BoxLengthGrammar::Padding)
}

pub(super) fn margin(source: &str) -> Option<CssLength> {
    let tokens = super::syntax::split_component_tokens(source);
    if tokens.len() != 1 { return None; }
    margin_component(tokens[0])
}

fn margin_component(source: &str) -> Option<CssLength> {
    // The dimension check must precede simplification: even a canceled 0%
    // remains outside the <length> grammar.
    if super::calc::is_math_function(source) {
        return super::calc::parse_math_length_without_percentage(source);
    }
    let length = value_parse::parse_box_length(source, BoxLengthGrammar::Offset)?;
    (!matches!(length, CssLength::Auto) && !length.has_percentage()).then_some(length)
}

pub(super) fn pair(source: &str, is_padding: bool) -> Option<[CssLength; 2]> {
    let tokens = super::syntax::split_component_tokens(source);
    if !(1..=2).contains(&tokens.len()) { return None; }
    let parse = if is_padding { padding_component } else { margin_component };
    let start = parse(tokens[0])?;
    let end = if tokens.len() == 2 { parse(tokens[1])? } else { start.clone() };
    Some([start, end])
}

// Rejected physical declarations must not enqueue an old field value over a
// preceding logical declaration that has not been mapped yet.
pub(super) fn apply_physical(style: &mut ComputedStyle, id: super::properties::PropertyId,
    source: &str) -> Option<bool> {
    use super::properties::PropertyId::*;
    let (is_padding, side) = match id {
        ScrollPadding => (true, None),
        ScrollMargin => (false, None),
        ScrollPaddingTop => (true, Some(PhysicalSide::Top)),
        ScrollPaddingRight => (true, Some(PhysicalSide::Right)),
        ScrollPaddingBottom => (true, Some(PhysicalSide::Bottom)),
        ScrollPaddingLeft => (true, Some(PhysicalSide::Left)),
        ScrollMarginTop => (false, Some(PhysicalSide::Top)),
        ScrollMarginRight => (false, Some(PhysicalSide::Right)),
        ScrollMarginBottom => (false, Some(PhysicalSide::Bottom)),
        ScrollMarginLeft => (false, Some(PhysicalSide::Left)),
        _ => return None,
    };
    if let Some(side) = side {
        let value = if is_padding { padding(source) } else { margin(source) };
        let Some(value) = value else { return Some(false); };
        set(style, is_padding, side, value);
    } else {
        let Some(values) = shorthand(source, is_padding) else { return Some(false); };
        for (side, value) in [PhysicalSide::Top, PhysicalSide::Right, PhysicalSide::Bottom, PhysicalSide::Left].into_iter().zip(values) {
            set(style, is_padding, side, value);
        }
    }
    Some(true)
}

pub(super) fn note(style: &mut ComputedStyle, slot: LogicalSlot, source: &str, is_padding: bool) {
    let value = if is_padding { padding(source) } else { margin(source) };
    if let Some(value) = value {
        style.rare_mut().logical_declarations.push(LogicalDeclaration::Length(slot, value));
    }
}

pub(super) fn note_pair(style: &mut ComputedStyle, start: LogicalSlot, end: LogicalSlot,
    source: &str, is_padding: bool) {
    let Some([first, second]) = pair(source, is_padding) else { return; };
    let declarations = &mut style.rare_mut().logical_declarations;
    declarations.push(LogicalDeclaration::Length(start, first));
    declarations.push(LogicalDeclaration::Length(end, second));
}

pub(super) fn get(style: &ComputedStyle, is_padding: bool, side: PhysicalSide) -> &CssLength {
    match (is_padding, side) {
        (true, PhysicalSide::Top) => &style.scroll_padding_top,
        (true, PhysicalSide::Right) => &style.scroll_padding_right,
        (true, PhysicalSide::Bottom) => &style.scroll_padding_bottom,
        (true, PhysicalSide::Left) => &style.scroll_padding_left,
        (false, PhysicalSide::Top) => &style.scroll_margin_top,
        (false, PhysicalSide::Right) => &style.scroll_margin_right,
        (false, PhysicalSide::Bottom) => &style.scroll_margin_bottom,
        (false, PhysicalSide::Left) => &style.scroll_margin_left,
    }
}

pub(super) fn set(style: &mut ComputedStyle, is_padding: bool, side: PhysicalSide, value: CssLength) {
    let target = match (is_padding, side) {
        (true, PhysicalSide::Top) => &mut style.scroll_padding_top,
        (true, PhysicalSide::Right) => &mut style.scroll_padding_right,
        (true, PhysicalSide::Bottom) => &mut style.scroll_padding_bottom,
        (true, PhysicalSide::Left) => &mut style.scroll_padding_left,
        (false, PhysicalSide::Top) => &mut style.scroll_margin_top,
        (false, PhysicalSide::Right) => &mut style.scroll_margin_right,
        (false, PhysicalSide::Bottom) => &mut style.scroll_margin_bottom,
        (false, PhysicalSide::Left) => &mut style.scroll_margin_left,
    };
    *target = value;
}

pub(super) fn shorthand(source: &str, is_padding: bool) -> Option<[CssLength; 4]> {
    let tokens = super::syntax::split_component_tokens(source);
    if !(1..=4).contains(&tokens.len()) { return None; }
    let parse: fn(&str) -> Option<CssLength> = if is_padding { padding_component } else { margin_component };
    let top = parse(tokens[0])?;
    let right = if tokens.len() > 1 { parse(tokens[1])? } else { top.clone() };
    let bottom = if tokens.len() > 2 { parse(tokens[2])? } else { top.clone() };
    let left = if tokens.len() > 3 { parse(tokens[3])? } else { right.clone() };
    Some([top, right, bottom, left])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::{apply_css_value, apply_property, properties::resolve, rule::pre_parse_value};
    use crate::types::ComputedStyle;

    fn seeded() -> ComputedStyle {
        let mut style = ComputedStyle::default();
        apply_property(&mut style, "scroll-padding", "11px 12px 13px 14px");
        apply_property(&mut style, "scroll-margin", "21px 22px 23px 24px");
        style
    }

    #[test]
    fn logical_scroll_spacing_grammar_atomic_serial_compiled_supports() {
        for family in ["padding", "margin"] {
            for axis in ["block", "inline"] {
                let property = format!("scroll-{family}-{axis}");
                for source in ["0", "1px 2em", "1e2px/**/calc(2em + 3vw)"] {
                    parity(&property, source, true);
                }
                for source in ["", "1.px", "1px nope", "1px 2px 3px", "1px / 2px", "1px,2px"] {
                    parity(&property, source, false);
                }
                let (valid, invalid) = if family == "padding" {
                    ("auto calc(2em + 10%)", "1px -2%")
                } else { ("-2em calc(1em - 3px)", "1px calc(2px + 0%)") };
                parity(&property, valid, true);
                parity(&property, invalid, false);
                for end in ["start", "end"] {
                    let longhand = format!("{property}-{end}");
                    parity(&longhand, if family == "padding" { "auto" } else { "-2px" }, true);
                    for source in ["1.px", "1px 2px", "none"] { parity(&longhand, source, false); }
                }
            }
        }
        // Rejection must preserve queued declarations as well as physical fields.
        for (property, invalid) in [("scroll-padding-left", "-1px"),
            ("scroll-padding", "1px nope"), ("scroll-margin-left", "10%"),
            ("scroll-margin", "1px 2%"), ("scroll-padding-inline", "1px nope"),
            ("scroll-margin-block", "1px 2%")]
        {
            let mut style = seeded();
            apply_property(&mut style, "scroll-padding-inline-start", "33px");
            apply_property(&mut style, "scroll-margin-inline-start", "44px");
            let before = style.clone();
            apply_property(&mut style, property, invalid);
            assert_eq!(style, before, "{property}: {invalid}");
        }
    }

    #[test]
    fn logical_scroll_spacing_final_axes_and_physical_precedence() {
        // Values below are independently listed in physical TRBL order.
        for (wm, dir, values) in [
            ("horizontal-tb", "ltr", [3.0, 2.0, 4.0, 1.0]),
            ("horizontal-tb", "rtl", [3.0, 1.0, 4.0, 2.0]),
            ("vertical-rl", "ltr", [1.0, 3.0, 2.0, 4.0]),
            ("vertical-rl", "rtl", [2.0, 3.0, 1.0, 4.0]),
            ("vertical-lr", "ltr", [1.0, 4.0, 2.0, 3.0]),
            ("vertical-lr", "rtl", [2.0, 4.0, 1.0, 3.0]),
            ("sideways-rl", "ltr", [1.0, 3.0, 2.0, 4.0]),
            ("sideways-lr", "ltr", [2.0, 4.0, 1.0, 3.0]),
            ("sideways-lr", "rtl", [1.0, 4.0, 2.0, 3.0]),
        ] {
            for family in ["padding", "margin"] {
                let mut style = ComputedStyle::default();
                apply_property(&mut style, &format!("scroll-{family}-inline"), "1px 2px");
                apply_property(&mut style, &format!("scroll-{family}-block"), "3px 4px");
                apply_property(&mut style, "writing-mode", wm);
                apply_property(&mut style, "direction", dir);
                super::super::apply::finalize_logical(&mut style);
                for (side, value) in [PhysicalSide::Top, PhysicalSide::Right, PhysicalSide::Bottom, PhysicalSide::Left].into_iter().zip(values) {
                    assert_eq!(get(&style, family == "padding", side), &CssLength::Px(value), "{wm} {dir} {family} {side:?}");
                }
                apply_property(&mut style, &format!("scroll-{family}-inline"), "5px 6px");
                apply_property(&mut style, &format!("scroll-{family}"), "7px 8px 9px 10px");
                super::super::apply::finalize_logical(&mut style);
                for (side, value) in [PhysicalSide::Top, PhysicalSide::Right, PhysicalSide::Bottom, PhysicalSide::Left].into_iter().zip([7.0, 8.0, 9.0, 10.0]) {
                    assert_eq!(get(&style, family == "padding", side), &CssLength::Px(value));
                }
            }
        }
        let ordinary = ComputedStyle::default();
        let mut physical = ordinary.clone();
        apply_property(&mut physical, "scroll-margin", "2px");
        assert!(physical.rare().logical_declarations.is_empty());
        assert_eq!(physical.rare, ordinary.rare);
    }

    #[test]
    fn logical_scroll_spacing_inherit_remaps_parent_axes_and_resets() {
        let mut parent = ComputedStyle::default();
        apply_property(&mut parent, "scroll-padding-inline", "10% auto");
        apply_property(&mut parent, "scroll-margin-inline", "-3px 4px");
        apply_property(&mut parent, "direction", "rtl");
        // copy_property also handles rollback snapshots with queued declarations.
        let mut child = ComputedStyle::default();
        for property in ["scroll-padding-inline", "scroll-margin-inline"] {
            super::super::inherit::copy_property_from_style(&mut child, &parent, property);
        }
        apply_property(&mut child, "writing-mode", "vertical-lr");
        super::super::apply::finalize_logical(&mut child);
        assert_eq!(child.scroll_padding_top, CssLength::Percent(10.0));
        assert_eq!(child.scroll_padding_bottom, CssLength::Auto);
        assert_eq!(child.scroll_margin_top, CssLength::Px(-3.0));
        assert_eq!(child.scroll_margin_bottom, CssLength::Px(4.0));
        for keyword in ["initial", "unset"] {
            apply_property(&mut child, "scroll-padding-inline", "12px 13px");
            apply_property(&mut child, "scroll-margin-inline", "12px 13px");
            apply_property(&mut child, "scroll-padding-inline", keyword);
            apply_property(&mut child, "scroll-margin-inline", keyword);
            super::super::apply::finalize_logical(&mut child);
            assert_eq!(child.scroll_padding_top, CssLength::Auto);
            assert_eq!(child.scroll_padding_bottom, CssLength::Auto);
            assert_eq!(child.scroll_margin_top, CssLength::Zero);
            assert_eq!(child.scroll_margin_bottom, CssLength::Zero);
        }
    }

    #[test]
    fn logical_scroll_spacing_cssom_substitution_layers_and_direction_updates() {
        let mut doc = crate::parse_html(r#"<style>
            @layer early, late;
            @layer early { #subject { scroll-margin-inline:7px 8px; scroll-padding-inline:9px 10px } }
            @layer late { #subject { scroll-margin-inline:1px 2px; scroll-padding-inline:3px 4px;
                scroll-margin-inline:revert-layer; scroll-padding-inline:revert-layer } }
            #parent { scroll-margin-inline:11px 12px; direction:rtl }
            #child { direction:ltr; scroll-margin-inline:inherit }
            #variable { --spacing:13px 14px;scroll-padding-block:var(--spacing);writing-mode:vertical-rl }
            </style><div id=subject></div><div id=parent><div id=child></div></div><div id=variable></div>"#);
        crate::layout::LayoutEngine::new().layout(&mut doc, 800.0);
        let subject = doc.get_element_by_id("subject").unwrap();
        let child = doc.get_element_by_id("child").unwrap();
        let variable = doc.get_element_by_id("variable").unwrap();
        assert_eq!(doc.computed_style_property_current(subject, "scroll-margin-inline"), "7px 8px");
        assert_eq!(doc.computed_style_property_current(subject, "scroll-padding-inline"), "9px 10px");
        assert_eq!(doc.computed_style_property_current(child, "scroll-margin-inline"), "11px 12px");
        assert_eq!(doc.computed_style_property_current(variable, "scroll-padding-right"), "13px");
        for (property, valid, invalid) in [("scroll-margin-inline", "-2px 3px", "1px 20%"),
            ("scroll-padding-block", "auto 20%", "1px -2px"),
            ("scroll-margin-block-end", "4px", "auto"),
            ("scroll-padding-inline-start", "10%", "1.px")]
        {
            doc.set_style_property(subject, property, valid);
            let before = doc.get_attribute(subject, "style").unwrap().to_owned();
            assert!(doc.get_style_property(subject, property).is_some());
            doc.set_style_property(subject, property, invalid);
            assert_eq!(doc.get_attribute(subject, "style").unwrap(), before);
        }
        doc.set_style_property(subject, "direction", "rtl");
        crate::layout::LayoutEngine::new().layout(&mut doc, 800.0);
        assert_eq!(doc.computed_style_property_current(subject, "scroll-margin-right"), "-2px");
        assert_eq!(doc.computed_style_property_current(subject, "scroll-padding-right"), "10%");
    }

    fn parity(property: &str, source: &str, valid: bool) {
        assert_eq!(crate::css::supports_condition_matches(&format!("({property}:{source})")), valid,
            "supports: {property}: {source}");
        let mut serial = seeded();
        apply_property(&mut serial, property, source);
        let mut compiled = seeded();
        let id = resolve(property);
        apply_css_value(&mut compiled, id, &pre_parse_value(id, source));
        assert_eq!(serial, compiled, "compiled: {property}: {source}");
        if !valid { assert_eq!(serial, seeded(), "invalid: {property}: {source}"); }
    }

    #[test]
    fn scroll_spacing_grammar_lengths_math_signs_and_percentage_types() {
        for property in ["scroll-margin-top", "scroll-margin-right", "scroll-margin-bottom", "scroll-margin-left"] {
            for source in ["0", "-0", "1e2px", "-.5em", "2rem", "3vw", "4cqi",
                "calc(1em - 2px)", "min(-2px, 1rem)", "clamp(-2em, 1vw, 3em)",
                r"1\70 x", "/*leading*/-2px/**/"] {
                parity(property, source, true);
            }
            for source in ["10%", "auto", "none", "min-content", "fit-content(2px)",
                "calc(1% + 2px)", "calc(10% - 10% + 1px)", "min(0%, 1px)",
                "calc(2)", "1.px", "1.e2px", "1", "1px 2px"] {
                parity(property, source, false);
            }
        }
        for property in ["scroll-padding-top", "scroll-padding-right", "scroll-padding-bottom", "scroll-padding-left"] {
            for source in ["auto", r"\61 uto", "0", "1e2px", ".5em", "20%",
                "calc(1em + 2%)", "min(2rem, 10%)", "calc(-2px)", "/*leading*/2px/**/"] {
                parity(property, source, true);
            }
            for source in ["-1px", "-2%", "-3em", "none", "min-content", "fit-content(2px)",
                "calc(2)", "1.px", "1.e2px", "1", "1px 2px"] {
                parity(property, source, false);
            }
        }
    }

    #[test]
    fn scroll_spacing_grammar_shorthands_expand_after_whole_value_validation() {
        for (source, values) in [("1px", [1.0; 4]), ("1px 2px", [1.0, 2.0, 1.0, 2.0]),
            ("1px 2px 3px", [1.0, 2.0, 3.0, 2.0]), ("1px 2px 3px 4px", [1.0, 2.0, 3.0, 4.0])] {
            for is_padding in [false, true] {
                assert_eq!(shorthand(source, is_padding).unwrap(), values.map(CssLength::Px));
                parity(if is_padding { "scroll-padding" } else { "scroll-margin" }, source, true);
            }
        }
        for (property, source) in [("scroll-padding", "auto 10% calc(1em + 2%) 0"),
            ("scroll-margin", "-2px/**/0 calc(1em - 2px) 3vw")] {
            parity(property, source, true);
        }
        for property in ["scroll-padding", "scroll-margin"] {
            for source in ["", "1px garbage", "1px 2px garbage", "1px 2px 3px garbage",
                "1px 2px 3px 4px 5px", "1px,2px", "1px / 2px", "1.px 2px"] {
                parity(property, source, false);
            }
        }
        for source in ["1px 10%", "1px calc(0% + 2px)", "auto 1px"] {
            parity("scroll-margin", source, false);
        }
        for source in ["1px -2px", "1px 2px -3%"] { parity("scroll-padding", source, false); }
    }

    #[test]
    fn scroll_spacing_grammar_preserves_context_in_math() {
        let margin = margin("calc(2em + 3vw - 4px)").unwrap();
        assert_eq!(margin.resolve_vp(10.0, 0.0, 16.0, 200.0, 100.0), 22.0);
        assert_eq!(margin.resolve_vp(20.0, 0.0, 16.0, 400.0, 100.0), 48.0);
        let padding = padding("calc(10% + 2em)").unwrap();
        assert_eq!(padding.resolve_vp(10.0, 200.0, 16.0, 800.0, 600.0), 40.0);
        assert_eq!(padding.resolve_vp(20.0, 400.0, 16.0, 800.0, 600.0), 80.0);
    }

    #[test]
    fn scroll_spacing_grammar_cssom_rejects_invalid_without_replacing_source() {
        let mut doc = crate::parse_html("<div id=subject></div>");
        let id = doc.get_element_by_id("subject").unwrap();
        for (property, valid, invalid) in [
            ("scroll-margin", "1px 2px 3px 4px", "1px 2px calc(0% + 3px)"),
            ("scroll-margin-top", "-2em", "10%"),
            ("scroll-padding", "auto 20% 3em 0", "1px -2px"),
            ("scroll-padding-left", "10%", "fit-content(2px)"),
        ] {
            doc.set_style_property(id, property, valid);
            assert!(doc.get_style_property(id, property).is_some(), "{property}");
            let before = doc.get_attribute(id, "style").unwrap().to_owned();
            doc.set_style_property(id, property, invalid);
            assert_eq!(doc.get_attribute(id, "style").unwrap(), before, "{property}");
        }
    }

    #[test]
    fn scroll_spacing_grammar_substitution_inheritance_and_resets() {
        let mut doc = crate::parse_html(r#"<style>
            #parent{scroll-margin:-1px 2px 3px 4px;scroll-padding:auto 10% 2em 0}
            #inherited{scroll-margin:inherit;scroll-padding:inherit}
            #variable{--margin:-2px 0;--padding:auto 20%;scroll-margin:var(--margin);scroll-padding:var(--padding)}
            #reset{scroll-margin:12px;scroll-padding:12px;scroll-margin:initial;scroll-padding:unset}
            </style><div id=parent><div id=inherited></div></div><div id=variable></div><div id=reset></div>"#);
        crate::layout::LayoutEngine::new().layout(&mut doc, 800.0);
        let parent = &crate::dom::query_selector(&doc.root, "#parent").unwrap().style;
        let inherited = &crate::dom::query_selector(&doc.root, "#inherited").unwrap().style;
        assert_eq!(parent.scroll_margin_top, inherited.scroll_margin_top);
        assert_eq!(parent.scroll_margin_right, inherited.scroll_margin_right);
        assert_eq!(parent.scroll_padding_top, inherited.scroll_padding_top);
        assert_eq!(parent.scroll_padding_right, inherited.scroll_padding_right);
        let variable = &crate::dom::query_selector(&doc.root, "#variable").unwrap().style;
        assert_eq!(variable.scroll_margin_top, CssLength::Px(-2.0));
        assert_eq!(variable.scroll_padding_top, CssLength::Auto);
        assert_eq!(variable.scroll_padding_right, CssLength::Percent(20.0));
        let reset = &crate::dom::query_selector(&doc.root, "#reset").unwrap().style;
        let defaults = ComputedStyle::default();
        assert_eq!(reset.scroll_margin_top, defaults.scroll_margin_top);
        assert_eq!(reset.scroll_padding_top, defaults.scroll_padding_top);
    }
}
