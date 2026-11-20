//! The animation and transition shorthand parsers.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

// ─── Animation / transition shorthand parsers ─────────────────────────────────

/// Parse an `animation-timing-function` value into an `EasingFn`.
pub fn parse_easing(s: &str) -> EasingFn {
    parse_easing_checked(s).unwrap_or(EasingFn::Ease)
}

pub(crate) fn parse_easing_checked(s: &str) -> Option<EasingFn> {
    if let Some(keyword) = super::syntax::keyword_token(s) {
        return Some(match keyword.to_ascii_lowercase().as_str() {
        "linear" => EasingFn::Linear,
        "ease" => EasingFn::Ease,
        "ease-in" => EasingFn::EaseIn,
        "ease-out" => EasingFn::EaseOut,
        "ease-in-out" => EasingFn::EaseInOut,
        "step-start" => EasingFn::StepStart,
        "step-end" => EasingFn::StepEnd,
        _ => return None,
        });
    }
    let (leading, _) = super::syntax::trivia_prefix(s);
    let source = &s[leading..];
    let (name, body_start, function) = super::syntax::name_token(source)?;
    if !function { return None; }
    let (inner, end) = super::syntax::function_body(source, body_start)?;
    let (trailing, _) = super::syntax::trivia_prefix(&source[end..]);
    if end + trailing != source.len() { return None; }
    Some(match name.to_ascii_lowercase().as_str() {
        "cubic-bezier" => {
            let parts = super::value_parse::split_top_level_commas(inner);
            let [x1, y1, x2, y2] = parts.as_slice() else { return None; };
            let x = |value: &str| {
                let components = super::syntax::split_component_values(value);
                let [value] = components.as_slice() else { return None; };
                let number = easing_number(value)?;
                if super::calc::is_math_function(value) { Some(number.clamp(0.0, 1.0)) }
                else { (0.0..=1.0).contains(&number).then_some(number) }
            };
            EasingFn::CubicBezier(x(x1)?, easing_number(y1)?, x(x2)?, easing_number(y2)?)
        }
        "steps" => {
            let parts = super::value_parse::split_top_level_commas(inner);
            if !(1..=2).contains(&parts.len()) { return None; }
            let tokens = super::syntax::split_component_values(parts[0]);
            let [integer] = tokens.as_slice() else { return None; };
            let count = super::calc::parse_css_integer(integer)?;
            let keyword = match parts.get(1) {
                Some(part) => Some(super::syntax::keyword_token(part)?),
                None => None,
            };
            let keyword = keyword.map(|name| name.to_ascii_lowercase());
            let position = match keyword.as_deref() {
                Some("start" | "jump-start") => StepPosition::JumpStart,
                None | Some("end" | "jump-end") => StepPosition::JumpEnd,
                Some("jump-none") if count > 1 => StepPosition::JumpNone,
                Some("jump-both") => StepPosition::JumpBoth,
                _ => return None,
            };
            if count <= 0 {
                return None;
            }
            EasingFn::Steps(count as u32, position)
        }
        "linear" => EasingFn::LinearPoints(parse_linear_points(inner)?),
        _ => return None,
    })
}

fn easing_number(value: &str) -> Option<f32> {
    let components = super::syntax::split_component_values(value);
    let [value] = components.as_slice() else { return None; };
    if super::calc::is_math_function(value) {
        return super::calc::parse_css_number(value);
    }
    let (number, unit, end) = super::syntax::numeric_token(value)?;
    (unit.is_empty() && end == value.len() && number.is_finite()).then_some(number)
}

pub(crate) fn parse_easing_list(value: &str) -> Option<Vec<EasingFn>> {
    super::value_parse::split_top_level_commas(value).into_iter()
        .map(parse_easing_checked).collect()
}

#[cfg(test)]
mod easing_grammar_tests {
    use super::*;

    #[test]
    fn easing_functions_share_tokens_and_typed_math() {
        assert_eq!(parse_easing_checked(r"\65 ase-in"), Some(EasingFn::EaseIn));
        assert_eq!(parse_easing_checked(r"/*lead*/st\65 ps(calc(1 + 2), JUMP-END)/*tail*/"),
            Some(EasingFn::Steps(3, StepPosition::JumpEnd)));
        assert_eq!(parse_easing_checked("cubic-bezier(calc(1 / 2), min(0, 1), .5, max(1, 0))"),
            Some(EasingFn::CubicBezier(0.5, 0.0, 0.5, 1.0)));
        assert_eq!(parse_easing_checked("cubic-bezier(calc(-1),0,calc(2),1)"),
            Some(EasingFn::CubicBezier(0.0, 0.0, 1.0, 1.0)));
        assert_eq!(parse_easing_checked("cubic-bezier(/* x */calc(-1),0,/* x */calc(2),1)"),
            Some(EasingFn::CubicBezier(0.0, 0.0, 1.0, 1.0)));
        let expected = Some(EasingFn::LinearPoints(vec![(0.0, 0.0), (0.25, 0.5), (0.5, 0.5), (1.0, 1.0)].into_iter()
            .map(|(input, output)| LinearEasingPoint { input, output, input_specified: true }).collect()));
        assert_eq!(parse_easing_checked("linear(0% 0, 25% calc(1 / 2) 50%, 100% 1)"), expected);
        assert_eq!(parse_easing_checked("linear(0 0%, .5 25% 50%, 1 100%)"), expected);
        for invalid in ["ease junk", "steps (2)", "steps(2,)", "steps(0)", "steps(1,jump-none)",
            "steps(1.0)", "steps(2e0)", "cubic-bezier(1.,0,1,1)", "cubic-bezier(2,0,1,1)",
            "cubic-bezier(.5, calc(1px),.5,1)", "linear(0,1)junk", "linear(0,1,)",
            "linear(0 1,1)", "linear(0 10% 20% 30%,1)", "linear(0%,1%)"] {
            assert!(parse_easing_checked(invalid).is_none(), "{invalid}");
        }
    }

    #[test]
    fn linear_easing_canonicalization_and_endpoint_segments_follow_spec() {
        let parse = |source| parse_easing_checked(source).unwrap();
        let negative = parse("linear(0 -100%, 1 100%)");
        assert_eq!(negative, EasingFn::LinearPoints(vec![(-1.0, 0.0), (1.0, 1.0)].into_iter()
            .map(|(input, output)| LinearEasingPoint { input, output, input_specified: true }).collect()));
        assert_eq!(crate::types::animation_helpers::apply_easing(&negative, 0.0), 0.5);
        let single = parse("linear(.4)");
        for t in [-1.0, 0.0, 0.5, 1.0, 2.0] {
            assert_eq!(crate::types::animation_helpers::apply_easing(&single, t), 0.4);
        }
        let extrapolated = parse("linear(0 25%, 1 75%)");
        assert_eq!(crate::types::animation_helpers::apply_easing(&extrapolated, 0.0), -0.5);
        assert_eq!(crate::types::animation_helpers::apply_easing(&extrapolated, 1.0), 1.5);
        let duplicate = parse("linear(0 0%, .5 50%, 1 50%, 2 100%)");
        assert_eq!(crate::types::animation_helpers::apply_easing(&duplicate, 0.5), 1.0);
    }

    #[test]
    fn linear_easing_computed_readback_round_trips_control_points() {
        let mut doc = crate::parse_html("<div id='sample'></div>");
        let node = doc.get_element_by_id("sample").unwrap();
        let source = "linear(0 0%, .5 25% 50%, 1 100%)";
        for property in ["animation-timing-function", "transition-timing-function"] {
            doc.set_style_property(node, property, source);
            let serialized = doc.computed_style_property(node, property);
            assert_eq!(serialized, "linear(0 0%, 0.5 25%, 0.5 50%, 1 100%)");
            assert_eq!(parse_easing_checked(&serialized), parse_easing_checked(source));
        }
    }

    #[test]
    fn linear_easing_cssom_preserves_omitted_inputs_and_expands_double_positions() {
        let mut doc = crate::parse_html("<div id='sample'></div>");
        let node = doc.get_element_by_id("sample").unwrap();
        for (source, expected) in [
            ("linear(0, 0.25, 1)", "linear(0, 0.25, 1)"),
            ("linear(0 20%, 0.5 10%, 1)", "linear(0 20%, 0.5 20%, 1)"),
            ("linear(0, 0.25 25% 75%, 1)", "linear(0, 0.25 25%, 0.25 75%, 1)"),
            ("linear(.4)", "linear(0.4)"),
            ("linear(0 -100%, .5, 1 100%)", "linear(0 -100%, 0.5, 1 100%)"),
        ] {
            for (shorthand, prefix) in [("animation", "pulse 2s"), ("transition", "opacity 2s")] {
                let property = format!("{shorthand}-timing-function");
                doc.set_style_property(node, shorthand, &format!("{prefix} {source}"));
                assert_eq!(doc.get_style_property(node, &property).as_deref(), Some(expected));
                assert_eq!(doc.computed_style_property(node, &property), expected);
                let parsed = parse_easing_checked(source).unwrap();
                let round_trip = parse_easing_checked(expected).unwrap();
                assert_eq!(parsed, round_trip);
                for progress in [-0.5, 0.0, 0.25, 0.5, 1.0, 1.5] {
                    assert_eq!(crate::types::animation_helpers::apply_easing(&parsed, progress),
                        crate::types::animation_helpers::apply_easing(&round_trip, progress));
                }
            }
        }
    }

    #[test]
    fn easing_longhand_lists_reject_atomically() {
        for animation in [false, true] {
            let mut style = ComputedStyle::default();
            super::super::apply_property(&mut style, if animation { "animation" } else { "transition" },
                if animation { "pulse 1s, glow 2s" } else { "opacity 1s, width 2s" });
            let property = if animation { "animation-timing-function" } else { "transition-timing-function" };
            let read = |style: &ComputedStyle| -> Vec<EasingFn> {
                if animation { style.rare().animations.iter().map(|v| v.timing_fn.clone()).collect() }
                else { style.rare().transitions.iter().map(|v| v.timing_fn.clone()).collect() }
            };
            let valid = r"\65 ase-in, st\65 ps(calc(2 + 1), jump-end)";
            super::super::apply_property(&mut style, property, valid);
            let prior = read(&style);
            assert_eq!(prior, [EasingFn::EaseIn, EasingFn::Steps(3, StepPosition::JumpEnd)]);
            let id = properties::resolve(property);
            assert!(super::super::supports::declaration_value(id, valid));
            for invalid in ["linear, nonsense", "linear,", "linear,,ease", "linear, steps(0)"] {
                assert!(!super::super::supports::declaration_value(id, invalid));
                super::super::apply_property(&mut style, property, invalid);
                assert_eq!(read(&style), prior, "{property}: {invalid}");
            }
        }
    }

    #[test]
    fn streamed_easing_lists_update_existing_elements_before_eof() {
        let mut frame = crate::frame::EngineFrame::empty(700.0, 500.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<style>#target {animation:pulse 1s, glow 2s;
            transition:opacity 1s, width 2s}</style><div id=target>Timing</div>"#);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("target").unwrap();
        frame.feed_html_chunk(br#"<style>#target {--curve:st\65 ps(calc(1 + 2), jump-end);
            animation-timing-function:var(--curve), linear;
            transition-timing-function:var(--curve), linear}</style>"#);
        frame.update_frame();
        let read = |frame: &crate::frame::EngineFrame| {
            let style = &frame.doc.get_box_by_id(id).unwrap().style;
            (style.rare().animations.iter().map(|v| v.timing_fn.clone()).collect::<Vec<_>>(),
                style.rare().transitions.iter().map(|v| v.timing_fn.clone()).collect::<Vec<_>>())
        };
        let expected = vec![EasingFn::Steps(3, StepPosition::JumpEnd), EasingFn::Linear];
        assert_eq!(read(&frame), (expected.clone(), expected.clone()));
        frame.feed_html_chunk(br#"<style>#target {animation-timing-function:linear,;
            transition-timing-function:linear, cubic-bezier(2,0,1,1)}</style>"#);
        frame.update_frame();
        assert_eq!(read(&frame), (expected.clone(), expected));
    }
}

/// Parse an `animation` shorthand value (comma-separated list of animations).
pub fn parse_animation_shorthand(s: &str) -> Vec<ParsedAnimation> {
    parse_animation_checked(s).unwrap_or_default().into_iter()
        .filter(|animation| !animation.name.is_empty()).collect()
}

pub(crate) fn parse_animation_checked(s: &str) -> Option<Vec<ParsedAnimation>> {
    super::value_parse::split_top_level_commas(s).into_iter()
        .map(|part| parse_single_animation(part.trim())).collect()
}

fn parse_single_animation(s: &str) -> Option<ParsedAnimation> {
    let mut animation = ParsedAnimation::default();
    let mut got_name = false;
    let mut time_count = 0;
    let mut got_easing = false;
    let mut got_iteration = false;
    let mut got_direction = false;
    let mut got_fill = false;
    let mut got_play = false;
    let tokens = super::syntax::split_component_values(s);
    if tokens.is_empty() { return None; }
    for tok in tokens {
        if matches!(tok.as_bytes().first(), Some(b'\'' | b'"')) {
            if got_name { return None; }
            animation.name = super::keyframes::keyframes_name(tok)?;
            got_name = true;
            continue;
        }
        if let Some(ms) = parse_time_ms(tok) {
            if time_count == 2 { return None; }
            if time_count == 0 {
                animation.duration_ms = nonnegative_time(tok, ms)?;
            } else {
                animation.delay_ms = ms;
            }
            time_count += 1;
            continue;
        }
        let identifier = super::syntax::keyword_token(tok);
        let normalized = identifier.as_ref().map(|name| name.to_ascii_lowercase());
        if !got_easing {
            if let Some(easing) = parse_easing_checked(tok) {
                animation.timing_fn = easing;
                got_easing = true;
                continue;
            }
        }
        match normalized.as_deref() {
            Some("normal" | "reverse" | "alternate" | "alternate-reverse") if !got_direction => {
                animation.direction = match normalized.as_deref().unwrap() {
                    "reverse" => AnimDirection::Reverse,
                    "alternate" => AnimDirection::Alternate,
                    "alternate-reverse" => AnimDirection::AlternateReverse,
                    _ => AnimDirection::Normal,
                };
                got_direction = true; continue;
            }
            Some("none" | "forwards" | "backwards" | "both") if !got_fill => {
                animation.fill_mode = match normalized.as_deref().unwrap() {
                    "forwards" => FillMode::Forwards,
                    "backwards" => FillMode::Backwards,
                    "both" => FillMode::Both,
                    _ => FillMode::None,
                };
                got_fill = true; continue;
            }
            Some("running" | "paused") if !got_play => {
                animation.play_state_paused = normalized.as_deref() == Some("paused");
                got_play = true; continue;
            }
            Some("infinite") if !got_iteration => {
                animation.iteration_count = f32::INFINITY;
                got_iteration = true; continue;
            }
            _ => {}
        }
        if !got_iteration {
            if let Some(n) = super::calc::parse_nonnegative_number(tok) {
                animation.iteration_count = n;
                got_iteration = true; continue;
            }
        }
        // Keywords fill their longhand first; a later occurrence can name keyframes.
        if got_name { return None; }
        animation.name = if normalized.as_deref() == Some("none") { String::new() }
            else { super::keyframes::keyframes_name(tok)? };
        got_name = true;
    }
    Some(animation)
}

#[cfg(test)]
mod animation_grammar_tests {
    use super::*;

    #[test]
    fn animation_shorthand_checks_whole_lists_and_component_assignment() {
        for invalid in ["", "pulse 1s,", ",pulse 1s", "pulse 1s, glow garbage",
            "pulse 1s 2s 3s", "pulse -1s", "pulse -2", "pulse 2 3",
            "pulse linear ease", "pulse reverse alternate", "pulse both none",
            "pulse paused running", "pulse cubic-bezier(2,0,0,1)", "pulse steps(0)",
            "pulse add", "inherit 1s", "default 1s", "pulse 1 s"] {
            assert!(parse_animation_checked(invalid).is_none(), "{invalid}");
            assert!(!super::super::supports::declaration_value(properties::PropertyId::Animation, invalid), "{invalid}");
        }
        let parsed = parse_animation_checked(r"p\75 lse 2S -5MS EASE-IN 3 ALTERNATE BOTH PAUSED").unwrap();
        assert_eq!(parsed[0].name, "pulse");
        assert_eq!(parsed[0].duration_ms, 2000.0);
        assert_eq!(parsed[0].delay_ms, -5.0);
        assert_eq!(parsed[0].iteration_count, 3.0);
        assert_eq!(parsed[0].direction, AnimDirection::Alternate);
        assert_eq!(parsed[0].fill_mode, FillMode::Both);
        assert!(parsed[0].play_state_paused);
        for (source, name) in [("3s none backwards", "backwards"),
            ("1s ease linear", "linear"), ("1s reverse normal", "normal"),
            ("1s infinite infinite", "infinite"), ("1s paused running", "running")] {
            assert_eq!(parse_animation_checked(source).unwrap()[0].name, name);
        }
        for valid in ["1s", "none", "none 2s, pulse 3s", "none none", "add 1s",
            "pulse calc(-1s)", r"pulse 1s st\65 ps(2, jump-end)"] {
            assert!(parse_animation_checked(valid).is_some(), "{valid}");
            assert!(super::super::supports::declaration_value(properties::PropertyId::Animation, valid), "{valid}");
        }
    }

    #[test]
    fn animation_shorthand_preserves_disabled_list_slots_and_invalid_prior_values() {
        let mut style = ComputedStyle::default();
        super::super::apply_property(&mut style, "animation", "none 2s, pulse 3s paused");
        assert_eq!(style.rare().animations.len(), 2);
        assert_eq!(style.rare().animations[0].name, "");
        assert_eq!(style.rare().animations[0].duration_ms, 2000.0);
        let prior = style.rare().animation_longhands.clone();
        super::super::apply_property(&mut style, "animation", "glow 1s, pulse 1s 2s 3s");
        assert_eq!(style.rare().animation_longhands, prior);
        super::super::apply_property(&mut style, "animation-name", "first, second");
        assert_eq!(style.rare().animations[0].duration_ms, 2000.0);
        assert_eq!(style.rare().animations[1].duration_ms, 3000.0);
        super::super::apply_property(&mut style, "animation-composition", "add, accumulate");
        super::super::apply_property(&mut style, "animation", "none 2s, glow 3s");
        assert_eq!(style.rare().animation_longhands.as_ref().unwrap()
            .values(AnimationLonghand::Composition).len(), 1);
        assert!(style.rare().animations.iter().all(|v| v.composition == AnimationComposition::Replace));
    }

    #[test]
    fn streamed_animation_shorthand_uses_checked_parser_and_cssom() {
        let mut frame = crate::frame::EngineFrame::empty(700.0, 500.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<style>#target {animation:pulse 2s paused}</style><div id=target>Timing</div>"#);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("target").unwrap();
        frame.feed_html_chunk(br#"<style>#target {animation:glow 1s, pulse 1s 2s 3s}</style>"#);
        frame.update_frame();
        assert_eq!(frame.doc.computed_style_property(id, "animation-name"), "pulse");
        frame.doc.set_style_property(id, "animation", "none 2s, glow 3s paused");
        frame.mark_style_dirty();
        frame.update_frame();
        assert_eq!(frame.doc.computed_style_property(id, "animation-name"), "none, glow");
        assert_eq!(frame.doc.computed_style_property(id, "animation-duration"), "2s, 3s");
        frame.doc.set_style_property(id, "animation", "other 1s, glow -2s");
        frame.mark_style_dirty();
        frame.update_frame();
        assert_eq!(frame.doc.computed_style_property(id, "animation-name"), "none, glow");
        assert_eq!(frame.doc.computed_style_property(id, "animation-duration"), "2s, 3s");
        frame.doc.set_style_property(id, "--motion", "shine 4s paused");
        frame.doc.set_style_property(id, "animation", "var(--motion)");
        frame.mark_style_dirty();
        frame.update_frame();
        assert_eq!(frame.doc.computed_style_property(id, "animation-name"), "shine");
        assert_eq!(frame.doc.computed_style_property(id, "animation-duration"), "4s");
        frame.doc.set_style_property(id, "animation", "initial");
        frame.mark_style_dirty();
        frame.update_frame();
        assert_eq!(frame.doc.computed_style_property(id, "animation-name"), "none");
        assert_eq!(frame.doc.computed_style_property(id, "animation-duration"), "0s");
    }
}

/// Parse a `transition` shorthand value (comma-separated list of transitions).
pub fn parse_transition_shorthand(s: &str) -> Vec<ParsedTransition> {
    parse_transition_computed_lists(s).into_iter()
        .filter(|transition| transition.property != "none").collect()
}

pub(crate) fn parse_transition_computed_lists(s: &str) -> Vec<ParsedTransition> {
    parse_transition_checked(s).unwrap_or_default()
}

/// Decode a property identifier without accepting animation-name strings.
fn transition_property_identifier(s: &str) -> Option<String> {
    let name = super::syntax::keyword_token(s)?;
    let lower = name.to_ascii_lowercase();
    if matches!(lower.as_str(), "initial" | "inherit" | "unset" | "revert" | "revert-layer" | "default") {
        return None;
    }
    Some(if name.starts_with("--") { name.into_owned() } else { lower })
}

pub(crate) fn parse_transition_property_list(s: &str) -> Option<Vec<String>> {
    let properties = super::split_top_level_commas(s)
        .into_iter()
        .map(transition_property_identifier)
        .collect::<Option<Vec<_>>>()?;
    if properties.len() > 1 && properties.iter().any(|property| property == "none") {
        return None;
    }
    Some(properties)
}

pub(crate) fn parse_transition_checked(s: &str) -> Option<Vec<ParsedTransition>> {
    let transitions = super::split_top_level_commas(s)
        .into_iter()
        .map(|part| parse_single_transition(part.trim()))
        .collect::<Option<Vec<_>>>()?;
    if transitions.len() > 1 && transitions.iter().any(|transition| transition.property == "none") {
        return None;
    }
    Some(transitions)
}

fn parse_single_transition(s: &str) -> Option<ParsedTransition> {
    let mut property = String::new();
    let mut duration_ms = 0.0f32;
    let mut delay_ms = 0.0f32;
    let mut timing_fn = EasingFn::Ease;
    let mut time_count = 0;
    let mut got_easing = false;
    let mut got_behavior = false;
    let mut allow_discrete = false;

    let tokens = super::syntax::split_component_values(s);
    if tokens.is_empty() { return None; }
    for tok in tokens {
        let identifier = super::syntax::keyword_token(tok);
        let normalized = identifier.as_ref().map(|name| name.to_ascii_lowercase());
        if matches!(normalized.as_deref(), Some("allow-discrete" | "normal")) {
            if got_behavior { return None; }
            got_behavior = true;
            allow_discrete = normalized.as_deref() == Some("allow-discrete");
            continue;
        }
        if let Some(ms) = parse_time_ms(tok) {
            if time_count == 2 { return None; }
            if time_count == 0 {
                duration_ms = nonnegative_time(tok, ms)?;
            } else {
                delay_ms = ms;
            }
            time_count += 1;
            continue;
        }
        if let Some(easing) = parse_easing_checked(tok) {
            if got_easing { return None; }
            got_easing = true;
            timing_fn = easing;
            continue;
        }
        if !property.is_empty() { return None; }
        property = transition_property_identifier(tok)?;
    }

    if property.is_empty() {
        property = "all".to_string();
    }
    Some(ParsedTransition {
        property,
        duration_ms,
        delay_ms,
        timing_fn,
        allow_discrete,
    })
}

#[cfg(test)]
mod transition_grammar_tests {
    use super::*;

    #[test]
    fn transition_property_identifiers_are_checked_and_normalized() {
        let values = parse_transition_property_list(r"ALL, \6f pacity, --MixedCase, future-property").unwrap();
        assert_eq!(values, ["all", "opacity", "--MixedCase", "future-property"]);
        assert_eq!(parse_transition_property_list(r"\6e one").unwrap(), ["none"]);
        for invalid in ["", "opacity,", ",opacity", "none, opacity", "opacity, NONE", "\"opacity\"", "'all'", "inherit, opacity", "revert-layer", "default", "opacity width", "-1"] {
            assert!(parse_transition_property_list(invalid).is_none(), "{invalid}");
            assert!(!super::super::supports::declaration_value(properties::PropertyId::TransitionProperty, invalid), "{invalid}");
        }
        assert!(super::super::supports::declaration_value(properties::PropertyId::TransitionProperty, r"\61ll, --MixedCase"));
    }

    #[test]
    fn transition_shorthand_checks_whole_declaration_and_component_counts() {
        for invalid in ["", "opacity 1s,", "opacity 1s, none 2s", "none, all", "opacity -1s", "opacity 1s 2s 3s", "opacity ease linear", "opacity normal allow-discrete", "opacity width 1s", "\"opacity\" 1s", "inherit 1s", "opacity cubic-bezier(2,0,0,1)", "opacity 1s, width garbage 2s"] {
            assert!(parse_transition_checked(invalid).is_none(), "{invalid}");
            assert!(parse_transition_computed_lists(invalid).is_empty(), "{invalid}");
            assert!(!super::super::supports::declaration_value(properties::PropertyId::Transition, invalid), "{invalid}");
        }
        let transitions = parse_transition_checked(r"\6f pacity 2S -250MS EASE-IN allow-discrete, --MixedCase calc(2s * 2) cubic-bezier(.4,0,.2,1)").unwrap();
        assert_eq!(transitions.len(), 2);
        assert_eq!(transitions[0].property, "opacity");
        assert_eq!(transitions[0].duration_ms, 2000.0);
        assert_eq!(transitions[0].delay_ms, -250.0);
        assert!(transitions[0].allow_discrete);
        assert_eq!(transitions[1].property, "--MixedCase");
        assert_eq!(transitions[1].duration_ms, 4000.0);
        assert!(super::super::supports::declaration_value(properties::PropertyId::Transition, "future-property 1s steps(2, jump-none) normal"));
        assert_eq!(parse_transition_computed_lists("NONE 1s")[0].property, "none");
        assert!(parse_transition_shorthand("NONE 1s").is_empty());
        assert_eq!(parse_transition_checked("1s").unwrap()[0].property, "all");
        assert_eq!(parse_transition_checked("opacity 1e99s").unwrap()[0].duration_ms, f32::MAX);
        assert_eq!(parse_transition_checked("opacity calc(-1s)").unwrap()[0].duration_ms, 0.0);
        assert_eq!(parse_transition_checked(r"opacity 1\6d s").unwrap()[0].duration_ms, 1.0);
    }

    #[test]
    fn invalid_transition_declarations_preserve_prior_longhands() {
        let mut style = ComputedStyle::default();
        super::super::apply_property(&mut style, "transition", "opacity 2s ease 250ms");
        for (property, value) in [
            ("transition-property", "none, width"),
            ("transition-property", "\"opacity\""),
            ("transition", "width 1s, none 2s"),
            ("transition", "width 1s 2s 3s"),
        ] {
            super::super::apply_property(&mut style, property, value);
            assert_eq!(style.rare().transitions.len(), 1, "{property}: {value}");
            let transition = &style.rare().transitions[0];
            assert_eq!(transition.property, "opacity", "{property}: {value}");
            assert_eq!(transition.duration_ms, 2000.0);
            assert_eq!(transition.delay_ms, 250.0);
        }
    }
}

pub fn parse_time_ms(s: &str) -> Option<f32> {
    if let Some(value) = super::calc::parse_math_time_ms(s) {
        return Some(if value.is_nan() || value == 0.0 { 0.0 }
            else { value.clamp(f32::MIN, f32::MAX) });
    }
    let (leading, _) = super::syntax::trivia_prefix(s);
    let source = &s[leading..];
    let (number, unit, end) = super::syntax::numeric_token(source)?;
    let tail = &source[end..];
    let (trailing, _) = super::syntax::trivia_prefix(tail);
    if trailing != tail.len() { return None; }
    let value = if unit.eq_ignore_ascii_case("ms") { number }
        else if unit.eq_ignore_ascii_case("s") { number * 1000.0 }
        else { return None; };
    Some(value.clamp(f32::MIN, f32::MAX))
}

fn nonnegative_time(source: &str, time: f32) -> Option<f32> {
    if super::calc::is_math_function(source) { Some(time.max(0.0)) }
    else { (time >= 0.0).then_some(time) }
}

pub(crate) fn parse_time_list(value: &str, nonnegative: bool) -> Option<Vec<f32>> {
    super::value_parse::split_top_level_commas(value).into_iter().map(|part| {
        let part = part.trim();
        let time = parse_time_ms(part)?;
        if nonnegative { nonnegative_time(part, time) } else { Some(time) }
    }).collect()
}

#[cfg(test)]
mod time_token_tests {
    use super::*;

    #[test]
    fn streamed_timing_lists_preserve_valid_cascade_values() {
        let mut frame = crate::frame::EngineFrame::empty(700.0, 500.0);
        frame.start_streaming("https://example.test/");
        frame.feed_html_chunk(br#"<style>#target {
            transition: opacity 2s, width 3s;
            animation: pulse 2s, glow 3s;
        }</style><div id=target>Timing</div>"#);
        frame.update_frame();
        let id = frame.doc.get_element_by_id("target").unwrap();
        let read = |frame: &crate::frame::EngineFrame| {
            let style = &frame.doc.get_box_by_id(id).unwrap().style;
            let rare = style.rare();
            (
                rare.transitions.iter().map(|v| (v.duration_ms, v.delay_ms)).collect::<Vec<_>>(),
                rare.animations.iter().map(|v| (v.duration_ms, v.delay_ms)).collect::<Vec<_>>(),
            )
        };
        assert_eq!(read(&frame).0, [(2000.0, 0.0), (3000.0, 0.0)]);
        frame.feed_html_chunk(br#"<style>#target {
            --time: 1\6d s;
            transition-duration: var(--time), 2S;
            animation-duration: var(--time), 2S;
            transition-delay: -5MS, calc(1s / 2);
            animation-delay: -5MS, calc(1s / 2);
        }</style>"#);
        frame.update_frame();
        let expected = vec![(1.0, -5.0), (2000.0, 500.0)];
        assert_eq!(read(&frame), (expected.clone(), expected.clone()));
        frame.feed_html_chunk(br#"<style>#target {
            transition-duration: 1ms, garbage;
            animation-duration: 1ms,;
            transition-delay: 1 s;
            animation-delay: NaNms;
        }</style>"#);
        frame.update_frame();
        assert_eq!(read(&frame), (expected.clone(), expected));
    }

    #[test]
    fn literal_time_units_share_css_numeric_tokens() {
        for (source, expected) in [("1S", 1000.0), ("2MS", 2.0), (r"1\6d s", 1.0),
            (r".5\73", 500.0), ("-1e-2s", -10.0), ("/*lead*/2ms/*tail*/", 2.0),
            ("calc(1s / 2)", 500.0), ("calc(0s / 0)", 0.0),
            ("calc(infinity * 1s)", f32::MAX)] {
            assert_eq!(parse_time_ms(source), Some(expected), "{source}");
        }
        for source in ["0", "1 s", "1.ms", "1/**/ms", "1ms 2ms", "NaNms",
            "infms", "1px", r"1\25", "1ms garbage", "calc(1px)"] {
            assert_eq!(parse_time_ms(source), None, "{source}");
        }
        assert_eq!(parse_time_ms("1e999s"), Some(f32::MAX));
        assert_eq!(parse_time_ms("-1e999ms"), Some(f32::MIN));
    }

    #[test]
    fn timing_longhands_validate_lists_before_mutating_style() {
        for property in ["transition-duration", "transition-delay", "animation-duration", "animation-delay"] {
            let animation = property.starts_with("animation");
            let duration = property.ends_with("duration");
            let read = |style: &ComputedStyle| -> Vec<f32> {
                if animation {
                    style.rare().animations.iter().map(|value|
                        if duration { value.duration_ms } else { value.delay_ms }).collect()
                } else {
                    style.rare().transitions.iter().map(|value|
                        if duration { value.duration_ms } else { value.delay_ms }).collect()
                }
            };
            let mut style = ComputedStyle::default();
            super::super::apply_property(&mut style,
                if animation { "animation" } else { "transition" },
                if animation { "pulse 2s, glow 3s" } else { "opacity 2s, width 3s" });
            let id = super::super::properties::resolve(property);
            let valid = r"1\6d s, 2S";
            assert!(super::super::supports::declaration_value(id, valid));
            super::super::apply_property(&mut style, property, valid);
            assert_eq!(read(&style), [1.0, 2000.0], "{property}");
            for invalid in ["", "0", "1 s", "1.ms", "NaNms", "1ms, garbage",
                "1ms,", "1ms,,2s", "calc(1px)"] {
                assert!(!super::super::supports::declaration_value(id, invalid), "{property}: {invalid}");
                super::super::apply_property(&mut style, property, invalid);
                assert_eq!(read(&style), [1.0, 2000.0], "{property}: {invalid}");
            }
            super::super::apply_property(&mut style, property, "-5ms, 2s");
            assert_eq!(read(&style), if duration { vec![1.0, 2000.0] } else { vec![-5.0, 2000.0] });
            assert!(super::super::supports::declaration_value(id, "calc(-1s), 2s"));
            super::super::apply_property(&mut style, property, "calc(-1s), 2s");
            assert_eq!(read(&style), if duration { vec![0.0, 2000.0] } else { vec![-1000.0, 2000.0] });
        }
    }
}

/// The control points of a `linear()` easing — css-easing-2 §2.1.
///
/// Each entry is `<number> <percentage>{0,2}`: the output progress, then zero,
/// one or two explicit input positions (two is shorthand for repeating the
/// output at both). Points with no position are spread evenly between the
/// positions that have one, and the list is made non-decreasing in input.
fn parse_linear_points(inner: &str) -> Option<Vec<LinearEasingPoint>> {
    let mut pts: Vec<(f32, Option<f32>, bool)> = Vec::new();
    for entry in super::value_parse::split_top_level_commas(inner) {
        let mut output = None;
        let mut positions = Vec::new();
        for component in super::syntax::split_component_values(entry) {
            if let Some(percentage) = super::calc::parse_css_percentage(component) {
                if positions.len() == 2 { return None; }
                positions.push(percentage / 100.0);
            } else {
                if output.is_some() { return None; }
                output = Some(easing_number(component)?);
            }
        }
        let output = output?;
        if positions.is_empty() { pts.push((output, None, false)); }
        else { pts.extend(positions.into_iter().map(|position| (output, Some(position), true))); }
    }
    if pts.is_empty() {
        return None;
    }
    // The first and last points anchor the curve when they carry no position.
    if pts[0].1.is_none() {
        pts[0].1 = Some(0.0);
    }
    let last = pts.len() - 1;
    if pts[last].1.is_none() {
        pts[last].1 = Some(1.0);
    }
    // Positions must not decrease.
    let mut running = f32::NEG_INFINITY;
    for p in pts.iter_mut() {
        if let Some(v) = p.1 {
            running = running.max(v);
            p.1 = Some(running);
        }
    }
    // Spread each unpositioned run evenly between its positioned neighbours.
    let mut i = 0;
    while i < pts.len() {
        if pts[i].1.is_some() {
            i += 1;
            continue;
        }
        let start = i - 1; // always positioned: index 0 is
        let mut end = i; // anchored above
        while pts[end].1.is_none() {
            end += 1;
        }
        let (a, b) = (pts[start].1.unwrap(), pts[end].1.unwrap());
        let n = (end - start) as f32;
        for (k, j) in (start + 1..end).enumerate() {
            pts[j].1 = Some(a + (b - a) * (k as f32 + 1.0) / n);
        }
        i = end;
    }
    Some(
        pts.into_iter()
            .map(|(output, input, input_specified)| LinearEasingPoint {
                input: input.unwrap_or(0.0), output, input_specified,
            })
            .collect(),
    )
}

/// Extract unconditional root custom properties for stylesheet-level consumers.
/// Selector-qualified properties remain in the cascade and apply only when matched.
pub(crate) fn extract_root_variables_cleaned(css: &str, vars: &mut crate::types::var_map::VarMap) {
    extract_root_variables_inner(css, vars);
}

fn extract_root_variables_inner(css: &str, vars: &mut crate::types::var_map::VarMap) {
    extract_root_variables_vp(css, vars, 0.0, 0.0);
}

pub(crate) fn extract_root_variables_vp(
    css: &str,
    vars: &mut crate::types::var_map::VarMap,
    vw: f32,
    vh: f32,
) {
    let mut s = css;
    while !s.is_empty() {
        s = s.trim_start();
        if s.is_empty() {
            break;
        }
        if s.starts_with('@') {
            // Statement-form at-rules such as `@layer a, b;` have no block.
            // Their following rule must not be consumed as the at-rule body.
            let mut quote = None;
            let mut depth = 0usize;
            let mut terminator = None;
            let mut escaped = false;
            for (idx, byte) in s.bytes().enumerate() {
                if let Some(q) = quote {
                    if escaped {
                        escaped = false;
                    } else if byte == b'\\' {
                        escaped = true;
                    } else if byte == q {
                        quote = None;
                    }
                    continue;
                }
                match byte {
                    b'\'' | b'"' => quote = Some(byte),
                    b'(' | b'[' => depth += 1,
                    b')' | b']' => depth = depth.saturating_sub(1),
                    b';' | b'{' if depth == 0 => {
                        terminator = Some((idx, byte));
                        break;
                    }
                    _ => {}
                }
            }
            if let Some((idx, b';')) = terminator {
                s = &s[idx + 1..];
                continue;
            }
            let prefix = &s[..s.len().min(30)];
            let lower: String = prefix.to_ascii_lowercase();
            if lower.starts_with("@media") {
                if let Some(brace) = s.find('{') {
                    // Only extract variables from matching media queries
                    // (when viewport is known, i.e. vw > 0).
                    let condition = s[6..brace].trim();
                    let matches = vw == 0.0 || evaluate_media(condition, vw, vh);
                    let (block, rest) = consume_block(&s[brace..]);
                    if matches {
                        extract_root_variables_vp(&block, vars, vw, vh);
                    }
                    s = rest;
                } else {
                    break;
                }
                continue;
            }
            // @layer always contributes; @supports contributes only when its
            // condition matches. Recursing into both @supports arms polluted
            // custom-property maps with mutually exclusive light/dark fallbacks.
            if lower.starts_with("@layer") || lower.starts_with("@supports") {
                if let Some(brace) = s.find('{') {
                    let (block, rest) = consume_block(&s[brace..]);
                    let include = if lower.starts_with("@supports") {
                        let condition = s[9..brace].trim();
                        crate::css::parser::supports_condition_matches(condition)
                    } else {
                        true
                    };
                    if include {
                        extract_root_variables_vp(&block, vars, vw, vh);
                    }
                    s = rest;
                } else {
                    break;
                }
                continue;
            }
            // Other @-rules (@keyframes, @font-face, etc.): skip
            if let Some(brace) = s.find('{') {
                let (_, rest) = consume_block(&s[brace..]);
                s = rest;
            } else {
                break;
            }
            continue;
        }
        // Skip stray closing braces (from minified CSS where blocks run together)
        if s.starts_with('}') {
            s = &s[1..];
            continue;
        }
        if let Some(brace) = s.find('{') {
            let selector = s[..brace].trim();
            let (block, rest) = consume_block(&s[brace..]);
            // Only unconditional root selectors are global. Selector-specific
            // variables are handled by the per-element cascade.
            let sel_lower = selector.to_ascii_lowercase();
            let is_root = sel_lower
                .split(',')
                .any(|s| matches!(s.trim(), ":root" | "html" | "*"));
            if is_root && block.contains("--") {
                for decl in block.split(';') {
                    let decl = decl.trim();
                    if let Some(colon) = decl.find(':') {
                        let prop = decl[..colon].trim();
                        if prop.starts_with("--") {
                            let val = decl[colon + 1..].trim().to_string();
                            vars.insert(prop.to_string(), val);
                        }
                    }
                }
            }
            s = rest;
        } else {
            break;
        }
    }
}

pub(super) fn substitute_custom_value_with_lookup(
    raw: &str,
    lookup: &mut impl FnMut(&str) -> Option<String>,
    depth: usize,
) -> Option<String> {
    if depth >= 128 {
        return None;
    }
    let mut out = super::syntax::ComponentWriter::default();
    let mut rest = raw;
    while let Some((start, body_start, end)) = super::apply::find_var_function(rest) {
        out.push(&rest[..start]);
        let args = &rest[body_start..end - 1];
        let (name, fallback) = super::apply::split_top_level_comma(args)
            .map_or((args, None), |(name, fallback)| (name, Some(fallback)));
        let resolved_name = substitute_custom_value_with_lookup(name, lookup, depth + 1);
        let value = resolved_name
            .as_deref()
            .and_then(super::apply::variable_name)
            .and_then(|name| lookup(name.as_ref()))
            .or_else(|| {
                fallback.and_then(|fallback| {
                    substitute_custom_value_with_lookup(fallback, lookup, depth + 1)
                })
            })?;
        rest = &rest[end..];
        out.push(&value);
    }
    out.push(rest);
    Some(out.finish())
}

/// Extract @font-face declarations from a CSS string.
pub fn extract_font_faces(css: &str, faces: &mut Vec<FontFaceDecl>) {
    let cleaned = strip_css_comments(css);
    extract_font_faces_cleaned(&cleaned, faces);
}

pub(crate) fn extract_font_faces_cleaned(css: &str, faces: &mut Vec<FontFaceDecl>) {
    for rule in super::parser::global_rule_blocks(css) {
        append_global_font_face(&rule, faces);
    }
}

pub(crate) fn append_global_font_face(rule: &super::parser::RuleBlock<'_>, faces: &mut Vec<FontFaceDecl>) {
    if !rule.name.as_ref().is_some_and(|name| name.eq_ignore_ascii_case("font-face"))
        || !rule.prelude.is_empty()
    { return; }
    if let Some(face) = super::font_face::parse_font_face_body(rule.body) { faces.push(face); }
}
