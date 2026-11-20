//! `@keyframes` extraction.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(crate) struct KeyframeRule {
    pub name: String,
    pub stops: Arc<Vec<KeyframeStop>>,
    /// The keyframe blocks as written, for the CSSOM (`cssRules`,
    /// `cssText`, `keyText`, `appendRule`/`deleteRule`/`findRule`); `stops`
    /// is derived from them.
    pub blocks: Arc<Vec<KeyframeBlock>>,
    pub media_condition: MediaConditions,
    pub layer: String,
    pub author_origin: bool,
}

/// One keyframe block as written (a `CSSKeyframeRule`, css-animations-1
/// §6.1): its key list normalized to percentages (`from, 50%` →
/// `0%, 50%`) and its declarations in source order. `!important`
/// declarations are ignored in keyframes (css-animations-1 §3), so they
/// are not kept.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct KeyframeBlock {
    pub key_text: String,
    pub declarations: Vec<(String, String)>,
}

impl KeyframeBlock {
    /// `CSSKeyframeRule.cssText`: `50%, 75% { color: red; }`.
    pub(crate) fn css_text(&self) -> String {
        let block: Vec<String> = self.declarations.iter().map(|(name, value)| format!("{name}: {value};")).collect();
        if block.is_empty() { format!("{} {{ }}", self.key_text) } else { format!("{} {{ {} }}", self.key_text, block.join(" ")) }
    }
}

/// A keyframe selector list (`from, 50%`) normalized to `0%, 50%`, or
/// `None` when any selector is invalid.
pub(crate) fn keyframe_key_list(prelude: &str) -> Option<String> {
    let keys = prelude.split(',').map(|selector| keyframe_selector_offset(selector.trim())
        .map(|offset| super::calc::serialize_math_literal(offset * 100.0, "%")))
        .collect::<Option<Vec<_>>>()?;
    Some(keys.join(", "))
}

/// The keyframe blocks of a `@keyframes` body, in source order; a block
/// with an invalid selector is dropped, as `parse_keyframe_stops` drops it.
pub(crate) fn parse_keyframe_blocks(block: &str) -> Vec<KeyframeBlock> {
    super::parser::rule_blocks(block).filter(|rule| rule.name.is_none()).filter_map(|rule| {
        let key_text = keyframe_key_list(rule.prelude)?;
        let (normal, _) = parse_declarations_important(rule.body);
        Some(KeyframeBlock { key_text, declarations: normal.iter().cloned().collect() })
    }).collect()
}

/// The stops a list of blocks gives, through the same parse as a sheet.
pub(crate) fn keyframe_stops_from_blocks(blocks: &[KeyframeBlock]) -> Vec<KeyframeStop> {
    let body: Vec<String> = blocks.iter().map(KeyframeBlock::css_text).collect();
    parse_keyframe_stops(&body.join(" "))
}

// ─── @keyframes extraction ────────────────────────────────────────────────────

/// Parse all `@keyframes` (and `@-webkit-keyframes`) blocks from a CSS string.
pub fn extract_keyframes(css: &str) -> HashMap<String, Vec<KeyframeStop>> {
    let cleaned = strip_css_comments(css);
    extract_keyframes_cleaned(&cleaned)
}

pub(crate) fn extract_keyframes_cleaned(css: &str) -> HashMap<String, Vec<KeyframeStop>> {
    let mut out: HashMap<String, Vec<KeyframeStop>> = HashMap::new();
    for rule in super::parser::global_rule_blocks(css) {
        if rule.name.as_ref().is_some_and(|name| {
            name.eq_ignore_ascii_case("keyframes") || name.eq_ignore_ascii_case("-webkit-keyframes")
        }) {
            if let Some(name) = keyframes_name(rule.prelude) {
                out.insert(name, parse_keyframe_stops(rule.body));
            }
        }
    }
    out
}

pub(super) fn keyframes_name(prelude: &str) -> Option<String> {
    if matches!(prelude.as_bytes().first(), Some(b'\'' | b'"')) {
        let (name, rest) = super::apply::consume_css_string(prelude)?;
        return (!name.is_empty() && rest.trim().is_empty()).then_some(name);
    }
    let (name, consumed, function) = super::syntax::name_token(prelude)?;
    if function
        || consumed != prelude.len()
        || [
            "none",
            "initial",
            "inherit",
            "unset",
            "revert",
            "revert-layer",
            "default",
        ]
        .iter()
        .any(|keyword| name.eq_ignore_ascii_case(keyword))
    {
        return None;
    }
    Some(name.into_owned())
}

/// Parse the body of a `@keyframes` block into a sorted list of stops.
pub(super) fn parse_keyframe_stops(block: &str) -> Vec<KeyframeStop> {
    let mut stops: Vec<KeyframeStop> = Vec::new();
    for rule in super::parser::rule_blocks(block) {
        if rule.name.is_some() {
            continue;
        }
        let Some(offsets) = rule
            .prelude
            .split(',')
            .map(|selector| keyframe_selector_offset(selector.trim()))
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };

        let (props, _) = parse_declarations_important(rule.body);
        let timing_fn = props
            .get("animation-timing-function")
            .or_else(|| props.get("-webkit-animation-timing-function"))
            .and_then(|value| super::animation::parse_easing_checked(value));
        let composition = props.get("animation-composition")
            .and_then(|value| match super::syntax::keyword_token(value.trim())?.to_ascii_lowercase().as_str() {
                "replace" => Some(AnimationComposition::Replace),
                "add" => Some(AnimationComposition::Add),
                "accumulate" => Some(AnimationComposition::Accumulate),
                _ => None,
            });
        let mut prop_vec: Vec<(String, String)> = props
            .iter()
            .filter_map(|(k, v)| {
                if matches!(
                    k.as_str(),
                    "animation-timing-function" | "-webkit-animation-timing-function"
                ) {
                    return None;
                }
                if !keyframe_property_is_animatable(k.strip_prefix("-webkit-").unwrap_or(k)) {
                    return None;
                }
                // css-cascade-6 §7.4: the animation origin has no earlier
                // rule, so `revert-rule` leaves the property out of this
                // keyframe and the underlying value fills it (as
                // `revert-layer` does; WPT css-animations/revert-rule-keyframes).
                if super::rule::css_wide_keyword(v) == Some("revert-rule") {
                    return None;
                }
                // Normalize color values to rgba() so interpolation works.
                let is_color_prop = matches!(
                    k.as_str(),
                    "color"
                        | "background-color"
                        | "border-color"
                        | "border-top-color"
                        | "border-right-color"
                        | "border-bottom-color"
                        | "border-left-color"
                        | "outline-color"
                        | "accent-color"
                        | "fill"
                        | "stroke"
                        | "flood-color"
                        | "stop-color"
                        | "lighting-color"
                );
                if is_color_prop {
                    if let Some(c) = parse_color(&v) {
                        return Some((
                            k.clone(),
                            format!(
                                "rgba({},{},{},{})",
                                c.r,
                                c.g,
                                c.b,
                                (c.a as f32 / 255.0 * 1000.0).round() / 1000.0
                            ),
                        ));
                    }
                }
                Some((k.clone(), v.clone()))
            })
            .collect();
        expand_text_stroke_keyframe_properties(&mut prop_vec);

        for offset in offsets {
            merge_keyframe_stop(&mut stops, offset, &prop_vec, timing_fn.as_ref(), composition.as_ref());
        }
    }

    stops.sort_by(|a, b| {
        a.offset
            .partial_cmp(&b.offset)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    stops
}

/// css-animations-1 §3: keyframe declarations of properties that cannot be
/// animated are ignored. Chrome 154 drops each of these from
/// `getKeyframes()` and leaves the computed value untouched
/// (`$S/animations/kf.html`); `display` and the other discrete properties stay.
fn keyframe_property_is_animatable(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    !(["animation", "transition", "scroll-timeline", "view-timeline", "container"]
        .iter().any(|family| name == *family || name.strip_prefix(family).is_some_and(|rest| rest.starts_with('-')))
        || matches!(name.as_str(), "direction" | "unicode-bidi" | "writing-mode" | "text-orientation"
            | "contain" | "will-change" | "interpolate-size" | "timeline-scope" | "text-combine-upright"))
}

fn set_text_stroke_keyframe_property(properties: &mut Vec<(String, String)>, name: &str, value: &str) {
    if let Some(index) = properties.iter().position(|(property, _)| property == name) {
        properties.remove(index);
    }
    properties.push((name.into(), value.into()));
}

fn paint_shorthand_id(name: &str) -> Option<super::properties::PropertyId> {
    match name {
        "fill" => Some(super::properties::PropertyId::Fill),
        "stroke" => Some(super::properties::PropertyId::Stroke),
        _ => None,
    }
}

fn is_unprefixed_paint_property(name: &str) -> bool {
    (matches!(name, "fill" | "stroke") || name.starts_with("fill-") || name.starts_with("stroke-"))
        && super::fill_stroke::is_property(super::properties::resolve(name))
}

fn is_paint_keyframe_property(name: &str) -> bool {
    matches!(name, "-webkit-text-stroke" | "-webkit-text-stroke-width"
        | "-webkit-text-stroke-color" | "-webkit-text-fill-color")
        || is_unprefixed_paint_property(name)
}

fn component_shorthand_longhands(name: &str) -> Option<&'static [&'static str]> {
    super::scroll_spacing::shorthand_longhands(name).or_else(||
        crate::dom::computed_style::grid_shorthand_longhands(name)).or_else(|| {
        matches!(name, "place-content" | "place-items" | "place-self")
            .then(|| super::box_alignment::shorthand_longhands(super::properties::resolve(name))).flatten()
    })
}

fn is_component_longhand(name: &str) -> bool {
    super::scroll_spacing::longhand_is_padding(name).is_some()
        || crate::dom::computed_style::GRID_LONGHANDS.contains(&name) || super::box_alignment::LONGHANDS.contains(&name)
}

fn expand_component_shorthand(name: &str, value: &str) -> Option<Vec<(&'static str, String)>> {
    if super::scroll_spacing::shorthand_longhands(name).is_some() {
        return super::scroll_spacing::inline_expansion(name, value);
    }
    if crate::dom::computed_style::grid_shorthand_longhands(name).is_some() {
        crate::dom::computed_style::expand_grid_shorthand(name, value)
    } else { super::box_alignment::inline_expansion(super::properties::resolve(name), value) }
}

pub(crate) fn expand_text_stroke_keyframe_properties(properties: &mut Vec<(String, String)>) {
    if properties.iter().any(|(name, _)|
        component_shorthand_longhands(name).is_some() || is_component_longhand(name)) {
        let declarations = std::mem::take(properties);
        for (name, value) in declarations {
            if component_shorthand_longhands(&name).is_some() {
                if super::apply::value_needs_substitution(&value) {
                    set_text_stroke_keyframe_property(properties, &name, &value);
                } else if let Some(expanded) = expand_component_shorthand(&name, &value) {
                    for (name, value) in expanded { set_text_stroke_keyframe_property(properties, name, &value); }
                }
            } else if is_component_longhand(&name) {
                if super::parser::declaration_is_valid(&name, &value) {
                    set_text_stroke_keyframe_property(properties, &name, &value);
                }
            } else { properties.push((name, value)); }
        }
    }
    const WIDTH: &str = "-webkit-text-stroke-width";
    const COLOR: &str = "-webkit-text-stroke-color";
    let Some(first) = properties.iter().position(|(property, _)| is_paint_keyframe_property(property))
        else { return; };
    let declarations = properties.split_off(first);
    for (property, value) in declarations {
        if let Some(id) = paint_shorthand_id(&property) {
            if super::apply::value_needs_substitution(&value) {
                set_text_stroke_keyframe_property(properties, &property, &value);
            } else if let Some(expanded) = super::fill_stroke::inline_expansion(id, &value) {
                for (name, value) in expanded {
                    set_text_stroke_keyframe_property(properties, name, &value);
                }
            }
        } else if is_unprefixed_paint_property(&property) {
            let id = super::properties::resolve(&property);
            // Feature queries intentionally remain conservative; typed declaration
            // validity, not advertised paint support, governs animation storage.
            if super::rule::css_wide_keyword(&value).is_some()
                || super::apply::value_needs_substitution(&value)
                || super::fill_stroke::declaration_valid(id, &value)
            { set_text_stroke_keyframe_property(properties, &property, &value); }
        } else if property == "-webkit-text-stroke" {
            let components = if let Some(keyword) = super::rule::css_wide_keyword(&value) {
                Some((keyword, keyword))
            } else {
                super::text_stroke::stroke_components(&value)
                    .map(|(width, color)| (width.unwrap_or("0px"), color.unwrap_or("currentcolor")))
            };
            if let Some((width, color)) = components {
                set_text_stroke_keyframe_property(properties, WIDTH, width);
                set_text_stroke_keyframe_property(properties, COLOR, color);
            } else if super::apply::value_needs_substitution(&value) {
                // Pending shorthand substitution must keep both components together.
                set_text_stroke_keyframe_property(properties, &property, &value);
            }
        } else if matches!(property.as_str(), WIDTH | COLOR | "-webkit-text-fill-color") {
            if super::parser::supports_declaration_matches(&property, &value) {
                set_text_stroke_keyframe_property(properties, &property, &value);
            }
        } else {
            properties.push((property, value));
        }
    }
}

/// Variable shorthands must become longhand tracks before underlying discovery.
/// Retain syntax, not resolved lengths/colors, so sample context remains live.
pub(crate) fn prepare_text_stroke_keyframes(stops: &[KeyframeStop], style: &ComputedStyle)
    -> Option<Vec<KeyframeStop>>
{
    if !stops.iter().any(|stop| stop.properties.iter().any(|(name, value)|
        paint_shorthand_id(name).is_some()
            || component_shorthand_longhands(name).is_some()
            || name == "-webkit-text-stroke" && super::apply::value_needs_substitution(value))) {
        return None;
    }
    let mut prepared = stops.to_vec();
    for stop in &mut prepared {
        let declarations = std::mem::take(&mut stop.properties);
        for (name, value) in declarations {
            if let Some(longhands) = component_shorthand_longhands(&name) {
                let pending = super::apply::value_needs_substitution(&value);
                let value = if pending {
                    super::apply::resolve_var_references_for_color_scheme(
                        &value, &style.custom_props, &style.text.color_scheme)
                } else { value };
                if pending {
                    stop.properties.retain(|(name, _)| !longhands.contains(&name.as_str()));
                }
                if let Some(expanded) = expand_component_shorthand(&name, &value) {
                    for (name, value) in expanded {
                        set_text_stroke_keyframe_property(&mut stop.properties, name, &value);
                    }
                }
                continue;
            }
            let shorthand = paint_shorthand_id(&name);
            if (name == "-webkit-text-stroke" || shorthand.is_some())
                && super::apply::value_needs_substitution(&value) {
                let value = super::apply::resolve_var_references_for_color_scheme(
                    &value, &style.custom_props, &style.text.color_scheme);
                // A winning pending shorthand owns all components even if its
                // substituted value is invalid; earlier declarations cannot revive.
                stop.properties.retain(|(name, _)| {
                    if let Some(id) = shorthand {
                        !super::fill_stroke::property_def(id).unwrap().longhands.iter()
                            .any(|id| super::fill_stroke::property_def(*id).unwrap().name == name.as_str())
                    } else { !matches!(name.as_str(), "-webkit-text-stroke-width" | "-webkit-text-stroke-color") }
                });
                let mut expanded = vec![(name, value)];
                expand_text_stroke_keyframe_properties(&mut expanded);
                expanded.retain(|(name, _)| name != "-webkit-text-stroke" && paint_shorthand_id(name).is_none());
                for (name, value) in expanded {
                    set_text_stroke_keyframe_property(&mut stop.properties, &name, &value);
                }
            } else if let Some(id) = shorthand {
                if let Some(expanded) = super::fill_stroke::inline_expansion(id, &value) {
                    for (name, value) in expanded {
                        set_text_stroke_keyframe_property(&mut stop.properties, name, &value);
                    }
                }
            } else if is_paint_keyframe_property(&name)
                || is_component_longhand(&name)
            {
                set_text_stroke_keyframe_property(&mut stop.properties, &name, &value);
            } else {
                stop.properties.push((name, value));
            }
        }
    }
    Some(prepared)
}

#[cfg(test)]
mod box_alignment_keyframe_tests {
    use super::*;

    #[test]
    fn box_alignment_keyframes_expand_complete_components_and_preserve_fallback_order() {
        let stops = parse_keyframe_stops("to{fill:red;fill:bogus;place-items:safe center;\
            align-items:auto;justify-items:unsafe self-end;place-content:last baseline}");
        let value = |name: &str| stops[0].properties.iter().find(|(property, _)| property == name).unwrap().1.as_str();
        assert_eq!(value("align-items"), "safe center");
        assert_eq!(value("justify-items"), "unsafe self-end");
        assert_eq!(value("align-content"), "last baseline");
        assert_eq!(value("justify-content"), "start");
        assert!(stops[0].properties.iter().any(|(name, _)| name == "fill-color"));
        assert!(!stops[0].properties.iter().any(|(name, _)| name.starts_with("place-")));
        for keyword in ["initial", "inherit", "unset", "revert", "revert-layer"] {
            let stops = parse_keyframe_stops(&format!("to{{place-self:{keyword}}}"));
            assert_eq!(stops[0].properties.len(), 2);
            assert!(stops[0].properties.iter().all(|(_, value)| value == keyword));
        }
    }

    #[test]
    fn box_alignment_keyframes_pending_preparation_owns_both_tracks_atomically() {
        let stops = parse_keyframe_stops("to{align-items:start;place-items:var(--position);justify-items:unsafe end}");
        let mut style = ComputedStyle::default();
        super::super::apply_property(&mut style, "--position", "safe center");
        let prepared = prepare_text_stroke_keyframes(&stops, &style).unwrap();
        assert_eq!(prepared[0].properties, vec![("align-items".into(), "safe center".into()),
            ("justify-items".into(), "unsafe end".into())]);
        super::super::apply_property(&mut style, "--position", "safe stretch");
        let invalid = prepare_text_stroke_keyframes(&stops, &style).unwrap();
        assert_eq!(invalid[0].properties, vec![("justify-items".into(), "unsafe end".into())]);
        let stops = parse_keyframe_stops("to{place-items:var(--position);justify-items:center}\
            to{place-items:var(--position)}");
        super::super::apply_property(&mut style, "--position", "unsafe self-start");
        let prepared = prepare_text_stroke_keyframes(&stops, &style).unwrap();
        assert_eq!(prepared[0].properties.len(), 2);
        assert!(prepared[0].properties.iter().all(|(_, value)| value == "unsafe self-start"));
        assert_eq!(stops[0].properties.iter().filter(|(name, _)| name == "place-items").count(), 1,
            "preparation leaves the shared specified stops untouched");
    }
}

#[cfg(test)]
mod grid_keyframe_integration_tests {
    use super::*;

    #[test]
    fn grid_keyframe_preprocessing_preserves_unrelated_invalid_paint_fallbacks() {
        let expected = parse_keyframe_stops("to{fill:red;stroke:blue;grid:none}");
        let actual = parse_keyframe_stops("to{fill:red;fill:bogus;stroke:blue;stroke:bogus;grid:none}");
        assert_eq!(actual[0].properties, expected[0].properties);
        assert!(actual[0].properties.iter().any(|(name, _)| name == "fill-color"));
        assert!(actual[0].properties.iter().any(|(name, _)| name == "stroke-color"));
    }

    #[test]
    fn grid_keyframe_invalid_longhands_preserve_expanded_and_direct_fallbacks() {
        let expected = parse_keyframe_stops("to{grid:20px / 40px}");
        let actual = parse_keyframe_stops("to{grid:20px / 40px;grid-template-rows:bogus;\
            grid-template-columns:1.fr;grid-template-areas:'a a' 'a b';\
            grid-auto-rows:bogus;grid-auto-columns:-1px;grid-auto-flow:row column}");
        assert_eq!(actual[0].properties, expected[0].properties);
        let direct = parse_keyframe_stops("to{grid-auto-rows:7px;grid-auto-rows:bogus}");
        assert_eq!(direct[0].properties, vec![("grid-auto-rows".into(), "7px".into())]);
        let pending = parse_keyframe_stops("to{grid:20px / 40px;grid-auto-rows:var(--row);\
            grid-auto-rows:bogus}");
        assert_eq!(pending[0].properties.iter().filter(|(name, _)| name == "grid-auto-rows").count(), 1);
        assert_eq!(pending[0].properties.iter().find(|(name, _)| name == "grid-auto-rows").unwrap().1,
            "var(--row)");
    }

    #[test]
    fn grid_keyframe_expansion_preserves_six_resets_order_and_wide_keywords() {
        let stops = parse_keyframe_stops("to{grid-auto-rows:99px;grid:20px / 40px;grid-auto-rows:7px}");
        let values = &stops[0].properties;
        assert_eq!(values.len(), 6);
        let get = |name| values.iter().find(|(property, _)| property == name).unwrap().1.as_str();
        assert_eq!(get("grid-template-rows"), "20px");
        assert_eq!(get("grid-auto-rows"), "7px");
        assert_eq!(get("grid-auto-columns"), "auto");
        for keyword in ["initial", "inherit", "unset", "revert", "revert-layer"] {
            let stops = parse_keyframe_stops(&format!("to{{grid:{keyword}}}"));
            assert_eq!(stops[0].properties.len(), 6);
            assert!(stops[0].properties.iter().all(|(_, value)| value == keyword));
        }
        let stops = parse_keyframe_stops("to{grid-auto-rows:7px;grid-template:20px / 40px}");
        assert_eq!(stops[0].properties.iter().find(|(name, _)| name == "grid-auto-rows").unwrap().1, "7px");
    }

    #[test]
    fn grid_keyframe_pending_preparation_resolves_atomically_before_underlying_discovery() {
        let stops = parse_keyframe_stops("to{grid-auto-rows:99px;grid:var(--tracks);grid-auto-rows:7px}");
        let mut style = ComputedStyle::default();
        super::super::apply_property(&mut style, "--tracks", "20px / auto-flow dense 30px");
        let prepared = prepare_text_stroke_keyframes(&stops, &style).unwrap();
        assert_eq!(prepared[0].properties.len(), 6);
        assert!(!prepared[0].properties.iter().any(|(name, _)| name == "grid"));
        assert_eq!(prepared[0].properties.iter().find(|(name, _)| name == "grid-auto-columns").unwrap().1, "30px");
        assert_eq!(prepared[0].properties.iter().find(|(name, _)| name == "grid-auto-rows").unwrap().1, "7px");
        super::super::apply_property(&mut style, "--tracks", "20px / auto-flow auto-flow");
        let invalid = prepare_text_stroke_keyframes(&stops, &style).unwrap();
        assert_eq!(invalid[0].properties, vec![("grid-auto-rows".into(), "7px".into())]);
        let stops = parse_keyframe_stops("to{grid-auto-rows:99px;grid:var(--missing)}");
        assert!(prepare_text_stroke_keyframes(&stops, &style).unwrap()[0].properties.is_empty());
    }
}

fn keyframe_selector_offset(sel: &str) -> Option<f32> {
    if let Some((word, consumed, false)) = super::syntax::name_token(sel) {
        if consumed != sel.len() {
            return None;
        }
        return if word.eq_ignore_ascii_case("from") {
            Some(0.0)
        } else if word.eq_ignore_ascii_case("to") {
            Some(1.0)
        } else {
            None
        };
    }
    let (pct, unit, consumed) = super::syntax::numeric_token(sel)?;
    (unit == "%" && consumed == sel.len() && (0.0..=100.0).contains(&pct)).then_some(pct / 100.0)
}

fn merge_keyframe_stop(
    stops: &mut Vec<KeyframeStop>,
    offset: f32,
    properties: &[(String, String)],
    timing_fn: Option<&EasingFn>,
    composition: Option<&AnimationComposition>,
) {
    // CSS Animations 2 §4: same-offset keyframes merge only when their easing
    // and composite operation also match; otherwise each stays its own keyframe.
    if let Some(stop) = stops.iter_mut().find(|s| s.offset == offset
        && s.timing_fn.as_ref() == timing_fn && s.composition.as_ref() == composition)
    {
        for (name, value) in properties {
            if is_paint_keyframe_property(name)
                || is_component_longhand(name) || component_shorthand_longhands(name).is_some()
            {
                set_text_stroke_keyframe_property(&mut stop.properties, name, value);
            } else if let Some((_, existing)) = stop.properties.iter_mut().find(|(k, _)| k == name) {
                *existing = value.clone();
            } else {
                stop.properties.push((name.clone(), value.clone()));
            }
        }
    } else {
        stops.push(KeyframeStop {
            offset,
            properties: properties.to_vec(),
            timing_fn: timing_fn.cloned(),
            composition: composition.cloned(),
        });
    }
}

#[cfg(test)]
mod scroll_spacing_keyframe_tests {
    use super::*;

    fn properties(stop: &KeyframeStop) -> HashMap<&str, &str> {
        stop.properties.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect()
    }

    #[test]
    fn scroll_spacing_animation_shorthands_expand_before_underlying_discovery() {
        for (property, source, expected) in [
            ("scroll-margin", "1px 2px 3px", vec!["1px", "2px", "3px", "2px"]),
            ("scroll-padding", "auto 10%", vec!["auto", "10%", "auto", "10%"]),
            ("scroll-margin-block", "-2em 3rem", vec!["-2em", "3rem"]),
            ("scroll-margin-inline", "4px", vec!["4px", "4px"]),
            ("scroll-padding-block", "calc(1px)calc(2px)", vec!["calc(1px)", "calc(2px)"]),
            ("scroll-padding-inline", "/*leading*/auto/**/20%", vec!["auto", "20%"]),
        ] {
            let stops = parse_keyframe_stops(&format!("to{{{property}:{source}}}"));
            let values = properties(&stops[0]);
            assert!(!values.contains_key(property));
            let names = super::super::scroll_spacing::shorthand_longhands(property).unwrap();
            assert_eq!(values.len(), names.len());
            for (name, expected) in names.iter().zip(expected) { assert_eq!(values[name], expected); }
            let style = ComputedStyle::default();
            let underlying = crate::types::extract_keyframe_style_for(&style, |name| values.contains_key(name));
            assert_eq!(underlying.len(), names.len());
            for name in names { assert_eq!(underlying[*name], if property.starts_with("scroll-padding") { "auto" } else { "0px" }); }
        }
    }

    #[test]
    fn scroll_spacing_animation_keyframe_source_order_invalid_and_duplicate_offsets() {
        let stops = parse_keyframe_stops("to{scroll-margin-inline:1px 2px;scroll-margin-inline-start:3px;\
            scroll-margin-inline:4px nope;scroll-padding-top:5px;scroll-padding:6px 7px}\
            100%{scroll-margin-inline-end:8px}");
        let values = properties(&stops[0]);
        assert_eq!(values["scroll-margin-inline-start"], "3px");
        assert_eq!(values["scroll-margin-inline-end"], "8px");
        assert_eq!(values["scroll-padding-top"], "6px");
        assert_eq!(values["scroll-padding-left"], "7px");
        for keyword in ["initial", "inherit", "unset", "revert", "revert-layer"] {
            let stops = parse_keyframe_stops(&format!("to{{scroll-padding-block:{keyword}}}"));
            assert!(stops[0].properties.iter().all(|(_, value)| value == keyword));
            assert_eq!(stops[0].properties.len(), 2);
        }
    }

    #[test]
    fn scroll_spacing_animation_pending_pairs_expand_atomically_and_sparse_endpoints() {
        let stops = parse_keyframe_stops("50%{scroll-margin-inline-start:1px;scroll-margin-inline:var(--spacing);\
            scroll-margin-inline-end:9px}");
        let mut style = ComputedStyle::default();
        for (name, value) in [("scroll-margin-inline", "5px 6px"), ("--spacing", "2em 3rem")] {
            apply_property(&mut style, name, value);
        }
        crate::css::finalize_logical(&mut style);
        let prepared = prepare_text_stroke_keyframes(&stops, &style).unwrap();
        assert_eq!(properties(&prepared[0])["scroll-margin-inline-start"], "2em");
        assert_eq!(properties(&prepared[0])["scroll-margin-inline-end"], "9px");
        let underlying = crate::types::extract_keyframe_style_for(&style, |name|
            prepared.iter().any(|stop| stop.properties.iter().any(|(property, _)| property == name)));
        assert_eq!(underlying.len(), 2);
        assert_eq!(underlying["scroll-margin-inline-start"], "5px");
        assert_eq!(underlying["scroll-margin-inline-end"], "6px");
        for invalid in ["1px 2px 3px", "1px 20%", "var(--missing)"] {
            apply_property(&mut style, "--spacing", invalid);
            let prepared = prepare_text_stroke_keyframes(&stops, &style).unwrap();
            let values = properties(&prepared[0]);
            assert!(!values.contains_key("scroll-margin-inline-start"), "{invalid}");
            assert_eq!(values["scroll-margin-inline-end"], "9px");
        }
        let ordinary = parse_keyframe_stops("to{opacity:.5}");
        assert!(prepare_text_stroke_keyframes(&ordinary, &style).is_none());
    }
}

#[cfg(test)]
mod fill_stroke_keyframe_tests {
    use super::*;

    fn properties(stop: &KeyframeStop) -> HashMap<&str, &str> {
        stop.properties.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect()
    }

    #[test]
    fn fill_stroke_keyframes_expand_typed_shorthands_before_track_discovery() {
        let stops = parse_keyframe_stops("to{fill:url(#paint), red;stroke:blue;stroke-width:4px;\
            -webkit-text-stroke:2px gold;-webkit-text-fill-color:transparent}");
        let values = properties(&stops[0]);
        for (id, source) in [(super::super::properties::PropertyId::Fill, "url(#paint), red"),
            (super::super::properties::PropertyId::Stroke, "blue")] {
            for (name, expected) in super::super::fill_stroke::inline_expansion(id, source).unwrap() {
                assert_eq!(values[name], expected, "{name}");
            }
        }
        assert!(!values.contains_key("fill"));
        assert!(!values.contains_key("stroke"));
        assert_eq!(values["stroke-width"], "4px");
        assert_eq!(values["-webkit-text-stroke-width"], "2px");
        assert_eq!(values["-webkit-text-stroke-color"], "gold");
        assert_eq!(values["-webkit-text-fill-color"], "transparent");
        assert!(prepare_text_stroke_keyframes(&stops, &ComputedStyle::default()).is_none());
    }

    #[test]
    fn fill_stroke_keyframes_css_wide_resets_do_not_reset_geometry_or_opacity() {
        for keyword in ["initial", "inherit", "unset", "revert", "revert-layer", r"\69 nitial"] {
            let stops = parse_keyframe_stops(&format!(
                "to{{fill-opacity:.4;stroke-width:3px;fill:{keyword};stroke:{keyword}}}"));
            let values = properties(&stops[0]);
            let canonical = super::super::rule::css_wide_keyword(keyword).unwrap();
            for prefix in ["fill", "stroke"] {
                for suffix in ["color", "image", "origin", "position", "size", "repeat"] {
                    assert_eq!(values[format!("{prefix}-{suffix}").as_str()], canonical);
                }
                assert!(!values.contains_key(prefix));
            }
            assert_eq!(values["fill-opacity"], ".4");
            assert_eq!(values["stroke-width"], "3px");
        }
    }

    #[test]
    fn fill_stroke_keyframes_declaration_order_invalid_values_and_duplicate_offsets() {
        let stops = parse_keyframe_stops("50%,to{fill-color:green;fill:red;fill-color:white;\
            fill:url(#bad),;fill-image:url(#top);fill-image:url(#bad),;\
            stroke-color:green;stroke:blue;stroke-color:gold;stroke:blue red}\
            50%{fill:blue;stroke-color:white}");
        assert_eq!(stops.len(), 2);
        let middle = properties(&stops[0]);
        let end = properties(&stops[1]);
        assert_eq!(parse_color(middle["fill-color"]), Some(Color::rgb(0, 0, 255)));
        assert_eq!(middle["fill-image"], "none");
        assert_eq!(end["fill-color"], "white");
        assert_eq!(end["fill-image"], "url(#top)");
        assert_eq!(middle["stroke-color"], "white");
        assert_eq!(end["stroke-color"], "gold");
        for stop in &stops { assert_eq!(properties(stop).len(), stop.properties.len()); }
    }

    #[test]
    fn fill_stroke_keyframes_pending_shorthands_resolve_atomically_in_cached_preparation() {
        let stops = parse_keyframe_stops("50%{fill:var(--first);stroke:var(--missing,blue)}\
            50%{fill-image:url(#old);fill:var(--last);fill-color:white}");
        let mut style = ComputedStyle::default();
        apply_property(&mut style, "--first", "url(#first) red");
        apply_property(&mut style, "--last", "red");
        let prepared = prepare_text_stroke_keyframes(&stops, &style).unwrap();
        let values = properties(&prepared[0]);
        assert_eq!(values["fill-image"], "none");
        assert_eq!(values["fill-color"], "white");
        assert_eq!(parse_color(values["stroke-color"]), Some(Color::rgb(0, 0, 255)));
        assert!(!values.contains_key("fill"));
        assert!(!values.contains_key("stroke"));
        assert_eq!(properties(&stops[0])["fill"], "var(--last)", "source remains immutable");

        apply_property(&mut style, "--last", "url(#bad),");
        let invalid = prepare_text_stroke_keyframes(&stops, &style).unwrap();
        let invalid = properties(&invalid[0]);
        assert_eq!(invalid["fill-color"], "white", "later longhand still wins");
        for suffix in ["image", "origin", "position", "size", "repeat"] {
            assert!(!invalid.contains_key(format!("fill-{suffix}").as_str()),
                "invalid pending shorthand must not revive earlier components");
        }
        apply_property(&mut style, "--last", "initial");
        let reset = prepare_text_stroke_keyframes(&stops, &style).unwrap();
        assert_eq!(properties(&reset[0])["fill-image"], "initial");
        assert_eq!(properties(&reset[0])["fill-color"], "white");
        let ordinary = parse_keyframe_stops("to{opacity:.5;transform:translateX(10px)}");
        assert!(prepare_text_stroke_keyframes(&ordinary, &style).is_none());
    }
}

#[cfg(test)]
mod text_stroke_keyframe_tests {
    use super::*;

    fn properties(stop: &KeyframeStop) -> HashMap<&str, &str> {
        stop.properties.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect()
    }

    #[test]
    fn text_stroke_keyframes_expand_before_underlying_endpoint_collection() {
        let stops = parse_keyframe_stops("to{-webkit-text-stroke:red .1em}");
        let stop = &stops[0];
        assert_eq!(stop.offset, 1.0);
        assert_eq!(stop.properties.len(), 2);
        let values = properties(stop);
        assert_eq!(values["-webkit-text-stroke-width"], ".1em");
        assert_eq!(values["-webkit-text-stroke-color"], "red");
        assert!(!values.contains_key("-webkit-text-stroke"));
        let mut style = ComputedStyle::default();
        style.rare_mut().text_stroke_width = CssLength::Px(2.0);
        style.rare_mut().text_stroke_color = Some(Color::WHITE);
        let underlying = crate::types::extract_animation_style_for(&style, |property|
            stop.properties.iter().any(|(name, _)| name == property));
        assert_eq!(underlying.len(), 2);
        assert_eq!(underlying["-webkit-text-stroke-width"], "2px");
        assert_eq!(parse_color(&underlying["-webkit-text-stroke-color"]), Some(Color::WHITE));
    }

    #[test]
    fn text_stroke_keyframes_reset_omitted_components_and_expand_css_wide_keywords() {
        for (source, width, color) in [("2px", "2px", "currentcolor"),
            ("blue", "0px", "blue"), ("initial", "initial", "initial"),
            (r"\69 nherit", "inherit", "inherit"), ("unset", "unset", "unset"),
            ("revert", "revert", "revert"), ("revert-layer", "revert-layer", "revert-layer")] {
            let stops = parse_keyframe_stops(&format!("to{{-webkit-text-stroke:{source}}}"));
            let values = properties(&stops[0]);
            assert_eq!(values["-webkit-text-stroke-width"], width, "{source}");
            assert_eq!(values["-webkit-text-stroke-color"], color, "{source}");
        }
    }

    #[test]
    fn text_stroke_keyframes_respect_declaration_order_invalid_fallbacks_and_duplicate_offsets() {
        let stops = parse_keyframe_stops("50%,to{-webkit-text-stroke-width:9px;\
            -webkit-text-stroke:1px red;-webkit-text-stroke-color:blue;\
            -webkit-text-stroke:1.px green;-webkit-text-stroke-width:2.px;\
            -webkit-text-fill-color:white;-webkit-text-fill-color:bogus}\
            50%{-webkit-text-stroke:3px}");
        assert_eq!(stops.len(), 2);
        let middle = properties(&stops[0]);
        let end = properties(&stops[1]);
        assert_eq!(middle["-webkit-text-stroke-width"], "3px");
        assert_eq!(middle["-webkit-text-stroke-color"], "currentcolor");
        assert_eq!(end["-webkit-text-stroke-width"], "1px");
        assert_eq!(end["-webkit-text-stroke-color"], "blue");
        assert_eq!(end["-webkit-text-fill-color"], "white");
        for stop in &stops {
            assert_eq!(properties(stop).len(), stop.properties.len());
        }
    }

    #[test]
    fn text_stroke_keyframes_keep_variables_pending_and_do_not_alias_unprefixed_stroke() {
        let stops = parse_keyframe_stops("to{-webkit-text-stroke:var(--paint);\
            -webkit-text-fill-color:var(--fill);stroke:blue;stroke-width:4px;opacity:.5}");
        let values = properties(&stops[0]);
        assert_eq!(values["-webkit-text-stroke"], "var(--paint)");
        assert_eq!(values["-webkit-text-fill-color"], "var(--fill)");
        assert_eq!(values["stroke-width"], "4px");
        assert_eq!(parse_color(values["stroke-color"]), Some(Color::rgb(0, 0, 255)));
        assert_eq!(values["stroke-image"], "none");
        assert!(!values.contains_key("stroke"));
        assert_eq!(values["opacity"], ".5");
        assert!(!values.contains_key("-webkit-text-stroke-width"));
    }

    #[test]
    fn text_stroke_var_preparation_preserves_order_and_resets_missing_components() {
        let stops = parse_keyframe_stops("to{-webkit-text-stroke:var(--first);\
            -webkit-text-stroke-width:9px;-webkit-text-stroke:var(--last);\
            -webkit-text-stroke-color:white}");
        let mut style = ComputedStyle::default();
        apply_property(&mut style, "--first", "1px red");
        apply_property(&mut style, "--last", "calc(.2em + 1px) blue");
        let prepared = prepare_text_stroke_keyframes(&stops, &style).unwrap();
        let values = properties(&prepared[0]);
        assert_eq!(values.len(), 2);
        assert_eq!(values["-webkit-text-stroke-width"], "calc(.2em + 1px)");
        assert_eq!(values["-webkit-text-stroke-color"], "white");
        apply_property(&mut style, "--last", "blue");
        let prepared = prepare_text_stroke_keyframes(&stops, &style).unwrap();
        assert_eq!(properties(&prepared[0])["-webkit-text-stroke-width"], "0px");
        assert!(properties(&stops[0]).contains_key("-webkit-text-stroke"));
        let plain = parse_keyframe_stops("to{opacity:.5;-webkit-text-stroke:1px red}");
        assert!(prepare_text_stroke_keyframes(&plain, &style).is_none());
    }

    #[test]
    fn text_stroke_var_preparation_handles_fallback_invalid_values_and_duplicate_offsets() {
        let stops = parse_keyframe_stops("50%{-webkit-text-stroke:var(--missing,2px red)}\
            50%{-webkit-text-stroke-width:9px;-webkit-text-stroke:var(--paint)}");
        let mut style = ComputedStyle::default();
        apply_property(&mut style, "--paint", "3px blue");
        let prepared = prepare_text_stroke_keyframes(&stops, &style).unwrap();
        let values = properties(&prepared[0]);
        assert_eq!(values["-webkit-text-stroke-width"], "3px");
        assert_eq!(values["-webkit-text-stroke-color"], "blue");
        apply_property(&mut style, "--paint", "3px blue red");
        assert!(prepare_text_stroke_keyframes(&stops, &style).unwrap()[0].properties.is_empty());
        let fallback = parse_keyframe_stops("to{-webkit-text-stroke:var(--missing,2px red)}");
        let prepared = prepare_text_stroke_keyframes(&fallback, &style).unwrap();
        assert_eq!(properties(&prepared[0])["-webkit-text-stroke-width"], "2px");
    }
}
