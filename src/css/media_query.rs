//! Media query evaluation.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorSchemePreference {
    Light,
    Dark,
}

static COLOR_SCHEME_PREFERENCE: AtomicU8 = AtomicU8::new(0);

pub fn set_color_scheme_preference(pref: ColorSchemePreference) {
    COLOR_SCHEME_PREFERENCE.store(
        match pref {
            ColorSchemePreference::Light => 0,
            ColorSchemePreference::Dark => 1,
        },
        Ordering::Relaxed,
    );
}

pub fn color_scheme_preference() -> ColorSchemePreference {
    match COLOR_SCHEME_PREFERENCE.load(Ordering::Relaxed) {
        1 => ColorSchemePreference::Dark,
        _ => ColorSchemePreference::Light,
    }
}

// ─── Media Query Evaluator ───────────────────────────────────────────────────

/// A conjunction of media query lists. Each list retains its own comma/OR
/// semantics; nested `@media`, link media, and imports add another constraint.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum MediaConditions {
    #[default]
    Any,
    Query(String),
    All(Box<[String]>),
}

impl MediaConditions {
    pub(crate) fn with_query(&self, query: &str) -> Self {
        let query = query.trim();
        if query.is_empty() || query.eq_ignore_ascii_case("all") {
            return self.clone();
        }
        match self {
            Self::Any => Self::Query(query.to_string()),
            Self::Query(previous) => Self::All(vec![previous.clone(), query.to_string()].into()),
            Self::All(previous) => {
                let mut queries = previous.to_vec();
                queries.push(query.to_string());
                Self::All(queries.into_boxed_slice())
            }
        }
    }

    pub(crate) fn and(&self, other: &Self) -> Self {
        match other {
            Self::Any => self.clone(),
            Self::Query(query) => self.with_query(query),
            Self::All(queries) => queries.iter().fold(self.clone(), |conditions, query| {
                conditions.with_query(query)
            }),
        }
    }

    pub fn matches(&self, vw: f32, vh: f32) -> bool {
        self.matches_for_device_pixel_ratio(vw, vh, 1.0)
    }

    pub fn matches_for_device_pixel_ratio(&self, vw: f32, vh: f32, dpr: f32) -> bool {
        match self {
            Self::Any => true,
            Self::Query(query) => evaluate_media_for_device_pixel_ratio(query, vw, vh, dpr),
            Self::All(queries) => queries.iter().all(|query| evaluate_media_for_device_pixel_ratio(query, vw, vh, dpr)),
        }
    }

    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Any)
    }

    pub fn contains(&self, text: &str) -> bool {
        match self {
            Self::Any => false,
            Self::Query(query) => query.contains(text),
            Self::All(queries) => queries.iter().any(|query| query.contains(text)),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Any => String::new(),
            Self::Query(query) => query.clone(),
            Self::All(queries) => queries.join(" AND "),
        }
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        match self {
            Self::Any => 0,
            Self::Query(query) => query.capacity(),
            Self::All(queries) => queries
                .iter()
                .map(|query| std::mem::size_of::<String>() + query.capacity())
                .sum(),
        }
    }
}

/// Evaluate a CSS @media condition string.
/// Returns true if the condition matches the given viewport dimensions.
/// `condition` is the full text after "@media" (trimmed).
pub fn evaluate_media(condition: &str, vw: f32, vh: f32) -> bool {
    evaluate_media_for_device_pixel_ratio(condition, vw, vh, 1.0)
}

/// Evaluate against the output device's pixel density, without global state.
pub fn evaluate_media_for_device_pixel_ratio(condition: &str, vw: f32, vh: f32, dpr: f32) -> bool {
    if !dpr.is_finite() || dpr <= 0.0 {
        return false;
    }
    evaluate_media_value(condition, vw, vh, dpr).unwrap_or(false)
}

// `None` is the Media Queries "unknown" value. It is not ordinary false:
// negating an unknown feature must not make an unsupported query match.
pub(crate) fn normalize_feature_colon(value: &str) -> String {
    let lower = value.trim().to_ascii_lowercase();
    if let Some((name, rest)) = lower.split_once(':')
        && !name.contains('(')
        && name.trim_end().len() != name.len()
    {
        return format!("{}:{rest}", name.trim_end());
    }
    lower
}

fn evaluate_media_value(condition: &str, vw: f32, vh: f32, dpr: f32) -> Option<bool> {
    let normalized = super::syntax::normalize_input(condition);
    let cond = normalized.trim();
    if cond.is_empty() {
        return Some(true);
    }

    // Query-list recovery applies independently to each comma-separated query.
    if let Some(pos) = super::syntax::top_level_delimiters(cond, b',').next() {
        let left = cond[..pos].trim();
        let right = cond[pos + 1..].trim();
        return Some(
            (!left.is_empty() && evaluate_media_for_device_pixel_ratio(left, vw, vh, dpr))
                || (!right.is_empty() && evaluate_media_for_device_pixel_ratio(right, vw, vh, dpr)),
        );
    }

    let prefix = super::syntax::name_token(cond).filter(|(_, _, function)| !function);
    let cond = if let Some((name, end, _)) = &prefix
        && name.eq_ignore_ascii_case("only")
    {
        let rest = &cond[*end..];
        let rest = &rest[super::syntax::trivia_prefix(rest).0..];
        let (name, _, function) = super::syntax::name_token(rest)?;
        if function || reserved_media_type(&name) || find_keyword_outside_parens(rest, "or").is_some() {
            return None;
        }
        rest
    } else {
        cond
    };

    // A media-type modifier negates the whole query. A media-condition `not`
    // takes exactly one parenthesized term; combining it requires grouping.
    if let Some((name, end, false)) = super::syntax::name_token(cond)
        && name.eq_ignore_ascii_case("not")
    {
        let rest = &cond[end..];
        let rest = rest[super::syntax::trivia_prefix(rest).0..].trim_end();
        if rest.is_empty() {
            return None;
        }
        if rest.starts_with('(') {
            if find_keyword_outside_parens(rest, "and").is_some()
                || find_keyword_outside_parens(rest, "or").is_some()
            {
                return None;
            }
        } else {
            let (name, _, function) = super::syntax::name_token(rest)?;
            if function || reserved_media_type(&name) || find_keyword_outside_parens(rest, "or").is_some() {
                return None;
            }
        }
        return evaluate_media_value(rest, vw, vh, dpr).map(|value| !value);
    }

    let and = find_keyword_outside_parens(cond, "and");
    let or = find_keyword_outside_parens(cond, "or");
    if and.is_some() && or.is_some() {
        return None;
    }

    // A media type may lead an `and` chain; later terms must be parenthesized.
    if let Some((start, end)) = and {
        let left = &cond[..start];
        let right = &cond[end..];
        if left.trim().is_empty() || !right.trim().starts_with('(') {
            return None;
        }
        let left = evaluate_media_value(left.trim(), vw, vh, dpr);
        if left == Some(false) {
            return Some(false);
        }
        return match (left, evaluate_media_value(right.trim(), vw, vh, dpr)) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        };
    }

    // `or` joins media conditions, never bare media types.
    if let Some((start, end)) = or {
        let left = &cond[..start];
        let right = &cond[end..];
        if !left.trim().starts_with('(') || !right.trim().starts_with('(') {
            return None;
        }
        let left = evaluate_media_value(left.trim(), vw, vh, dpr);
        if left == Some(true) {
            return Some(true);
        }
        return match (left, evaluate_media_value(right.trim(), vw, vh, dpr)) {
            (Some(true), _) | (_, Some(true)) => Some(true),
            (Some(false), Some(false)) => Some(false),
            _ => None,
        };
    }

    // Named media types (no parens)
    if !cond.starts_with('(') {
        let name = super::syntax::keyword_token(cond)?;
        if reserved_media_type(&name) {
            return None;
        }
        return Some(match name.to_ascii_lowercase().as_str() {
            "screen" | "all" => true,
            // Everything that is not a screen. The deprecated types are listed
            // because they must not match either — a `<link media="handheld">`
            // sheet applying to a desktop render is the same failure as the
            // print one.
            "print" | "speech" | "aural" | "braille" | "embossed" | "handheld" | "projection"
            | "tty" | "tv" => false,
            // Media Queries 4: an unknown media type never matches.
            _ => false,
        });
    }

    if cond.starts_with('(') && cond.ends_with(')') {
        let inner = cond[1..cond.len() - 1].trim();
        let is_parenthesized_logical = inner.starts_with('(')
            || super::syntax::name_token(inner).is_some_and(|(name, _, function)| !function && name.eq_ignore_ascii_case("not"))
            || find_keyword_outside_parens(inner, "and").is_some()
            || find_keyword_outside_parens(inner, "or").is_some();
        if is_parenthesized_logical {
            return evaluate_media_value(inner, vw, vh, dpr);
        }
    }

    // Strip outer parens for feature queries
    let inner = if cond.starts_with('(') && cond.ends_with(')') {
        &cond[1..cond.len() - 1]
    } else {
        cond
    };
    let lower = normalize_feature_colon(inner);
    let lower = lower.trim();

    let media_query_px = |value: &str| -> Option<f32> {
        let value = value.trim();
        if value.parse::<f32>().is_ok_and(|number| number != 0.0) {
            return None;
        }
        let length = if super::calc::is_math_function(value) {
            super::calc::parse_math_length_without_percentage(value)?
        } else {
            parse_length_checked(value)?
        };
        if length.has_percentage() || matches!(
            length,
            CssLength::Auto
                | CssLength::None
                | CssLength::Content
                | CssLength::MinContent
                | CssLength::MaxContent
                | CssLength::FitContent
                | CssLength::FitContentArg(_)
                | CssLength::Stretch
        ) {
            return None;
        }
        let initial_font = ComputedStyle::INITIAL_FONT_SIZE_PX;
        let resolved = length.resolve_vp(initial_font, 0.0, initial_font, vw, vh);
        resolved.is_finite().then_some(resolved)
    };

    fn media_dimension(feature: &str, width: f32, height: f32) -> Option<f32> {
        match feature {
            "width" | "inline-size" => Some(width),
            "height" | "block-size" => Some(height),
            _ => None,
        }
    }

    if let Some(rest) = lower.strip_prefix("min-width:") {
        return media_query_px(rest).map(|value| vw >= value);
    }
    if let Some(rest) = lower.strip_prefix("max-width:") {
        return media_query_px(rest).map(|value| vw <= value);
    }
    if let Some(rest) = lower.strip_prefix("min-height:") {
        return media_query_px(rest).map(|value| vh >= value);
    }
    if let Some(rest) = lower.strip_prefix("max-height:") {
        return media_query_px(rest).map(|value| vh <= value);
    }
    if let Some(rest) = lower.strip_prefix("orientation:") {
        return match rest.trim() {
            "landscape" => Some(vw > vh),
            "portrait" => Some(vh >= vw),
            _ => None,
        };
    }
    if let Some(rest) = lower.strip_prefix("prefers-color-scheme:") {
        return match rest.trim() {
            "light" => Some(color_scheme_preference() == ColorSchemePreference::Light),
            "dark" => Some(color_scheme_preference() == ColorSchemePreference::Dark),
            _ => None,
        };
    }
    if let Some(rest) = lower.strip_prefix("hover:") {
        return match rest.trim() {
            "hover" => Some(true),
            "none" => Some(false),
            _ => None,
        };
    }
    if let Some(rest) = lower.strip_prefix("pointer:") {
        return match rest.trim() {
            "fine" => Some(true),
            "coarse" | "none" => Some(false),
            _ => None,
        };
    }
    // ⛔ ANSWER THE PREFERENCE FEATURES. Falling through to the fail-open
    // default made a feature match BOTH of its mutually exclusive values, so
    // `(prefers-reduced-motion: reduce)` and `(no-preference)` both applied and
    // source order decided. This engine has no OS preference channel, so it
    // reports the defaults of an ordinary desktop UA — which is a real answer,
    // not a guess, and stops the self-contradiction.
    for (feature, matching, allowed) in [
        (
            "prefers-reduced-motion:",
            "no-preference",
            &["no-preference", "reduce"][..],
        ),
        (
            "prefers-contrast:",
            "no-preference",
            &["no-preference", "more", "less", "custom"],
        ),
        (
            "prefers-reduced-transparency:",
            "no-preference",
            &["no-preference", "reduce"],
        ),
        (
            "prefers-reduced-data:",
            "no-preference",
            &["no-preference", "reduce"],
        ),
        ("forced-colors:", "none", &["none", "active"]),
        ("inverted-colors:", "none", &["none", "inverted"]),
        ("any-hover:", "hover", &["none", "hover"]),
        ("any-pointer:", "fine", &["none", "coarse", "fine"]),
        ("scripting:", "none", &["none", "initial-only", "enabled"]),
        ("update:", "fast", &["none", "slow", "fast"]),
    ] {
        if let Some(rest) = lower.strip_prefix(feature) {
            let value = rest.trim();
            return allowed.contains(&value).then_some(value == matching);
        }
    }

    // Resolution uses the same typed math/unit parser as property values.
    // Negative values are valid queries, not unknown; output density is positive.
    fn media_resolution(value: &str) -> Option<f32> {
        if value.trim().eq_ignore_ascii_case("infinite") {
            return Some(f32::INFINITY);
        }
        super::calc::parse_css_resolution_dppx(value)
    }
    fn compare_media_value(left: f32, right: f32, operator: &str) -> bool {
        match operator {
            "<" => left < right,
            "<=" => left <= right,
            ">" => left > right,
            ">=" => left >= right,
            "=" => left == right,
            _ => false,
        }
    }
    if let Some(rest) = lower.strip_prefix("min-resolution:") {
        return media_resolution(rest).map(|value| dpr >= value);
    }
    if let Some(rest) = lower.strip_prefix("max-resolution:") {
        return media_resolution(rest).map(|value| dpr <= value);
    }
    if let Some(rest) = lower.strip_prefix("resolution:") {
        return media_resolution(rest).map(|value| dpr == value);
    }
    if lower == "resolution" {
        return Some(true);
    }

    if let Some(range) = split_range_comparisons(lower) {
        if !range.valid {
            return None;
        }
        let operands = range.operands();
        let operators = range.operators();
        if operands.contains(&"resolution") {
            if operands.len() == 2 {
                if operands[0] == "resolution" {
                    return media_resolution(operands[1])
                        .map(|value| compare_media_value(dpr, value, operators[0]));
                }
                if operands[1] == "resolution" {
                    return media_resolution(operands[0])
                        .map(|value| compare_media_value(value, dpr, operators[0]));
                }
            } else if operands.len() == 3 && operands[1] == "resolution" {
                let ordered = (operators[0].starts_with('<') && operators[1].starts_with('<'))
                    || (operators[0].starts_with('>') && operators[1].starts_with('>'));
                if !ordered { return None; }
                return media_resolution(operands[0]).zip(media_resolution(operands[2]))
                    .map(|(left, right)| compare_media_value(left, dpr, operators[0])
                        && compare_media_value(dpr, right, operators[1]));
            }
            return None;
        }
        if operands.len() == 2 {
            if let Some(dim) = media_dimension(operands[0], vw, vh) {
                return media_query_px(operands[1])
                    .map(|value| compare_media_value(dim, value, operators[0]));
            }
            if let Some(dim) = media_dimension(operands[1], vw, vh) {
                return media_query_px(operands[0])
                    .map(|value| compare_media_value(value, dim, operators[0]));
            }
        } else if operands.len() == 3 {
            if let Some(dim) = media_dimension(operands[1], vw, vh) {
                let ordered = (operators[0].starts_with('<') && operators[1].starts_with('<'))
                    || (operators[0].starts_with('>') && operators[1].starts_with('>'));
                return media_query_px(operands[0])
                    .zip(media_query_px(operands[2]))
                    .map(|(left, right)| {
                        ordered
                            && compare_media_value(left, dim, operators[0])
                            && compare_media_value(dim, right, operators[1])
                    });
            }
        }
        return None;
    }
    for (feature, dim) in [
        ("width", vw),
        ("height", vh),
        ("inline-size", vw),
        ("block-size", vh),
    ] {
        if let Some(value) = lower
            .strip_prefix(feature)
            .and_then(|rest| rest.strip_prefix(':'))
        {
            return media_query_px(value).map(|value| compare_media_value(dim, value, "="));
        }
    }

    // Unknown features stay unknown through negation and logical combinations.
    None
}

/// Find an `and`/`or` token outside parentheses. Parentheses delimit tokens
/// even without intervening whitespace, as in `(width: 1px)and (height: 1px)`.
fn reserved_media_type(name: &str) -> bool {
    ["only", "not", "and", "or", "layer"].iter().any(|keyword| name.eq_ignore_ascii_case(keyword))
}

pub(crate) fn find_keyword_outside_parens(s: &str, keyword: &str) -> Option<(usize, usize)> {
    let mut found = None;
    super::syntax::visit_top_level_idents(s, |start, end, name| {
        if found.is_none() && name.eq_ignore_ascii_case(keyword) {
            found = Some((start, end));
        }
    })?;
    found
}

/// A length in a media query, in px.
///
/// ⛔ This was a THIRD private unit table — `px`, `em`, and a bare `parse()`
/// for everything else. A bare parse of `"40rem"` FAILS, giving 0, and
/// `(min-width: 40rem)` with a threshold of 0 matches every viewport. Every
/// rem-based breakpoint — which is what Bootstrap and Tailwind emit — was
/// therefore always on. Measured: `(min-width: 4000rem)` (64000px) matched a
/// 1200px viewport; Chrome correctly does not.
///
/// `parse_length` is the single unit definition. Relative units in a media
/// query resolve against the INITIAL font size, not any element's — Media
/// Queries 4 §1.3.
pub(crate) fn parse_media_px(s: &str) -> f32 {
    let s = s.trim();
    if s.is_empty() {
        return 0.0;
    }
    let initial_font = ComputedStyle::INITIAL_FONT_SIZE_PX;
    crate::css::value_parse::parse_length(s).resolve_vp(initial_font, 0.0, initial_font, viewport().0, viewport().1)
}

thread_local! {
    /// The viewport the media query is being evaluated against, so `vw`/`vh`
    /// inside one mean what they say.
    static MQ_VIEWPORT: std::cell::Cell<(f32, f32)> = std::cell::Cell::new((0.0, 0.0));
}

fn viewport() -> (f32, f32) {
    MQ_VIEWPORT.with(|v| v.get())
}

/// Record the viewport for the duration of a media-query evaluation.
pub(crate) fn set_media_viewport(w: f32, h: f32) {
    MQ_VIEWPORT.with(|v| v.set((w, h)));
}

#[cfg(test)]
mod media_length_conformance_tests {
    use super::*;

    #[test]
    fn media_length_equality_is_exact_after_unit_resolution() {
        for (feature, horizontal) in [("width", true), ("inline-size", true),
            ("height", false), ("block-size", false)]
        {
            for query in [format!("({feature}: 1440px)"),
                format!("({feature} = 1440px)"), format!("(1440px = {feature})")]
            {
                for (value, expected) in [(1440.0, true), (1439.75, false), (1440.25, false)] {
                    let (width, height) = if horizontal { (value, 600.0) } else { (600.0, value) };
                    assert_eq!(evaluate_media(&query, width, height), expected, "{query}: {value}");
                }
            }
        }
        for query in ["(width: 1in)", "(width = 96px)", "(width: calc(48px + 48px))"] {
            assert!(evaluate_media(query, 96.0, 600.0), "{query}");
            assert!(!evaluate_media(query, 96.25, 600.0), "{query}");
        }
        assert!(evaluate_media("(width: 1440.125px)", 1440.125, 600.0));
        assert!(!evaluate_media("(width: 1440.125px)", 1440.0, 600.0));
    }

    #[test]
    fn media_equality_does_not_absorb_adjacent_f32_values_or_change_ranges() {
        let below = f32::from_bits(1.0f32.to_bits() - 1);
        let above = f32::from_bits(1.0f32.to_bits() + 1);
        for query in ["(width: 1px)", "(width = 1px)", "(1px = width)"] {
            assert!(evaluate_media(query, 1.0, 600.0), "{query}");
            for width in [below, above] {
                assert!(!evaluate_media(query, width, 600.0), "{query}: {width}");
            }
        }
        assert!(evaluate_media("(min-width: 1px)", above, 600.0));
        assert!(!evaluate_media("(min-width: 1px)", below, 600.0));
        assert!(evaluate_media("(max-width: 1px)", below, 600.0));
        assert!(!evaluate_media("(max-width: 1px)", above, 600.0));
        assert!(evaluate_media("(1px < width <= 2px)", above, 600.0));
        assert!(!evaluate_media("(1px < width <= 2px)", 1.0, 600.0));
        for query in ["(resolution: 192dpi)", "(resolution = 2dppx)", "(2dppx = resolution)"] {
            assert!(evaluate_media_for_device_pixel_ratio(query, 800.0, 600.0, 2.0));
            for dpr in [f32::from_bits(2.0f32.to_bits() - 1), f32::from_bits(2.0f32.to_bits() + 1)] {
                assert!(!evaluate_media_for_device_pixel_ratio(query, 800.0, 600.0, dpr),
                    "{query}: {dpr}");
            }
        }
    }

    #[test]
    fn media_length_math_rejects_percentage_dependencies_including_zero() {
        for value in ["10%", "0%", "-10%", "-0%",
            "calc(100px + 10%)", "calc(100px + 0%)", "calc(100px - 10%)",
            "calc(100px + (10% - 10%))", "calc(100px + (-1 * 0%))",
            "min(100px, 10%)", "clamp(0px, 10%, 100px)",
            "calc(env(--unknown-inset, calc(100px + 10%)))",
            "calc(env(--unknown-inset, 0%))", "calc(env(--unknown-inset, -10%))"]
        {
            for feature in ["width", "height", "min-width", "max-width", "min-height", "max-height"] {
                let query = format!("({feature}: {value})");
                assert!(!evaluate_media(&query, 800.0, 600.0), "{query}");
                assert!(!evaluate_media(&format!("not {query}"), 800.0, 600.0), "not {query}");
                assert!(!evaluate_media(&format!("not screen and {query}"), 800.0, 600.0));
                assert!(evaluate_media(&format!("{query}, (width: 800px)"), 800.0, 600.0));
            }
            for query in [format!("(width >= {value})"), format!("({value} <= width)"),
                format!("(0px <= width <= {value})")]
            {
                assert!(!evaluate_media(&query, 800.0, 600.0), "{query}");
                assert!(!evaluate_media(&format!("not {query}"), 800.0, 600.0), "not {query}");
            }
        }
    }

    #[test]
    fn media_length_math_keeps_initial_fonts_and_changed_query_viewports() {
        set_media_viewport(17.0, 29.0);
        for (width, height) in [(800.0, 600.0), (320.0, 900.0),
            (1440.25, 600.5), (800.0, 600.0)]
        {
            for query in ["(width: 100vw)", "(height: 100vh)",
                "(width: calc(50vw + 50vw))", "(height: min(100vh, 200vh))",
                "(height: max(50vh, 100vh))", "(width: calc(env(--unknown-inset, 100vw)))"]
            {
                assert!(evaluate_media(query, width, height), "{query}: {width}/{height}");
            }
        }
        for query in ["(min-width: 64rem)", "(min-width: calc(2em + 62rem))"] {
            assert!(evaluate_media(query, 1024.0, 600.0), "{query}");
            assert!(!evaluate_media(query, 1023.75, 600.0), "{query}");
        }
        assert!(evaluate_media("(width: 0)", 0.0, 600.0));
        assert!(evaluate_media("(min-width: -1px)", 800.0, 600.0));
    }
}

#[cfg(test)]
mod resolution_context_tests {
    use super::*;

    #[test]
    fn conditional_keywords_use_shared_identifier_tokens() {
        assert_eq!(find_keyword_outside_parens(r"(width: 800px) \61 nd (height: 600px)", "and"), Some((15, 21)));
        for input in [
            "(width: 800px)and(height: 600px)",
            "(width: 800px) /* and ( */ (height: 600px)",
            "\"and\"", "url(and)", "[and]", "{and}",
        ] {
            assert_eq!(find_keyword_outside_parens(input, "and"), None, "{input}");
        }
        let query = r"(min-width: 700px) \61 nd (max-width: 900px)";
        assert!(evaluate_media(query, 800.0, 600.0));
        assert!(!evaluate_media(query, 1000.0, 600.0));
        assert!(evaluate_container(query, 800.0, 600.0));
        assert!(!evaluate_container(query, 1000.0, 600.0));
    }

    #[test]
    fn media_modifiers_decode_identifiers_and_require_a_media_type() {
        for query in ["only\tscreen", "only\nscreen", r"o\6e ly screen", r"\73 creen", r"n\6f t print", "not\tprint", "only/**/screen"] {
            assert!(evaluate_media(query, 800.0, 600.0), "{query}");
        }
        for query in ["only", "only (width:800px)", "only not print", "not only print", "not layer", "not and", "only screen or (width:800px)", "(width:800px)and(height:600px)"] {
            assert!(!evaluate_media(query, 800.0, 600.0), "{query}");
        }
    }

    #[test]
    fn media_lengths_use_the_querys_own_viewport_without_thread_local_setup() {
        set_media_viewport(17.0, 29.0);
        for (width, height) in [(800.0, 600.0), (320.0, 900.0)] {
            for query in ["(width: 100vw)", "(height: 100vh)",
                "(min-width: calc(50vw + 1px))", "(max-height: calc(100vh + 1px))"]
            {
                assert!(evaluate_media_for_device_pixel_ratio(query, width, height, 2.0), "{query}");
            }
        }
    }

    #[test]
    fn media_resolution_uses_each_devices_density_and_shared_units() {
        for query in ["(resolution: 2dppx)", "(resolution: 192dpi)",
            "(resolution: 2x)", "(resolution: calc(1dppx + 96dpi))",
            r"(resolution: 2d\70px)"]
        {
            assert!(evaluate_media_for_device_pixel_ratio(query, 800.0, 600.0, 2.0), "{query}");
            assert!(!evaluate_media_for_device_pixel_ratio(query, 800.0, 600.0, 1.0), "{query}");
        }
        assert!(evaluate_media_for_device_pixel_ratio("(min-resolution: 50dpcm)", 800.0, 600.0, 2.0));
        assert!(!evaluate_media_for_device_pixel_ratio("(min-resolution: 50dpcm)", 800.0, 600.0, 1.0));
        assert!(evaluate_media("(resolution: 1dppx)", 800.0, 600.0));
        assert!(!evaluate_media_for_device_pixel_ratio("all", 800.0, 600.0, f32::NAN));
    }

    #[test]
    fn media_resolution_ranges_keep_context_through_logical_groups() {
        for query in ["(1dppx < resolution <= 2dppx)", "(2dppx >= resolution > 1dppx)",
            "(resolution >= 192dpi)", "(192dpi <= resolution)",
            "screen and ((min-resolution: 2dppx) or (width: 1px))",
            "print, (resolution: 2dppx)", "not (max-resolution: 1dppx)"]
        {
            assert!(evaluate_media_for_device_pixel_ratio(query, 800.0, 600.0, 2.0), "{query}");
            assert!(!evaluate_media_for_device_pixel_ratio(query, 800.0, 600.0, 1.0), "{query}");
        }
        for query in ["(1dppx < resolution > 3dppx)", "(resolution: 2px)",
            "not (resolution: 2px)", "(resolution: 2 dppx)"]
        {
            assert!(!evaluate_media_for_device_pixel_ratio(query, 800.0, 600.0, 2.0), "{query}");
        }
        let conditions = MediaConditions::All(vec!["(width >= 700px)".into(), "(resolution: 2dppx)".into()].into());
        assert!(conditions.matches_for_device_pixel_ratio(800.0, 600.0, 2.0));
        assert!(!conditions.matches_for_device_pixel_ratio(800.0, 600.0, 1.0));
    }

    #[test]
    fn media_resolution_negative_and_infinite_values_are_known() {
        for query in ["(resolution)", "not (resolution: -300dpi)",
            "(resolution > -1dppx)", "(max-resolution: infinite)",
            "(resolution < infinite)"]
        {
            assert!(evaluate_media_for_device_pixel_ratio(query, 800.0, 600.0, 2.0), "{query}");
        }
        for query in ["(resolution: infinite)", "(min-resolution: infinite)",
            "(resolution <= -1dppx)"]
        {
            assert!(!evaluate_media_for_device_pixel_ratio(query, 800.0, 600.0, 2.0), "{query}");
        }
    }
}
