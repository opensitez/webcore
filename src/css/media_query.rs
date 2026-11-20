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

thread_local! {
    static EMBEDDED_IMAGE_PREFERENCE: std::cell::Cell<Option<ColorSchemePreference>> =
        const { std::cell::Cell::new(None) };
}

/// Restores the previous embedded-image preference when dropped.
#[must_use]
pub(crate) struct EmbeddedImageColorScheme(Option<ColorSchemePreference>, std::marker::PhantomData<std::rc::Rc<()>>);

impl Drop for EmbeddedImageColorScheme {
    fn drop(&mut self) {
        EMBEDDED_IMAGE_PREFERENCE.with(|preference| preference.set(self.0));
    }
}

/// css-color-adjust-1 §2.3: an SVG image's preferred color scheme is the
/// used color scheme of the element embedding it. While the returned guard
/// lives, `color_scheme_preference()` on this thread reports `dark` or
/// `light` from the embedder's `color-scheme`, so the image's own
/// `color-scheme`, `light-dark()` and `prefers-color-scheme` follow it.
pub(crate) fn enter_embedded_image_color_scheme(embedder_scheme: &str) -> EmbeddedImageColorScheme {
    let dark = super::value_parse::used_dark_scheme(embedder_scheme, color_scheme_preference());
    let previous = EMBEDDED_IMAGE_PREFERENCE.with(|preference| preference.replace(Some(
        if dark { ColorSchemePreference::Dark } else { ColorSchemePreference::Light })));
    EmbeddedImageColorScheme(previous, std::marker::PhantomData)
}

pub fn color_scheme_preference() -> ColorSchemePreference {
    if let Some(preference) = EMBEDDED_IMAGE_PREFERENCE.with(std::cell::Cell::get) {
        return preference;
    }
    match COLOR_SCHEME_PREFERENCE.load(Ordering::Relaxed) {
        1 => ColorSchemePreference::Dark,
        _ => ColorSchemePreference::Light,
    }
}

static PRINT_MEDIA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Selects the media type media queries evaluate against: `print` when
/// `true` (a host laying a document out for printing or a PDF), otherwise
/// `screen`. Process-global, like `set_color_scheme_preference`; restyle
/// afterwards so `@media print` rules and `<link media=print>` sheets apply.
pub fn set_print_media(print: bool) {
    PRINT_MEDIA.store(print, Ordering::Relaxed);
}

/// Whether media queries evaluate as the `print` media type.
pub fn print_media() -> bool {
    PRINT_MEDIA.load(Ordering::Relaxed)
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
    #[cfg(test)]
    evaluation_counts::record();
    if !dpr.is_finite() || dpr <= 0.0 {
        return false;
    }
    evaluate_media_value(condition, vw, vh, dpr).unwrap_or(false)
}

/// Condition texts evaluated on this thread, for tests that bound how often
/// matching parses `@media` conditions.
#[cfg(test)]
pub(crate) mod evaluation_counts {
    use std::cell::Cell;
    thread_local! { static COUNT: Cell<usize> = const { Cell::new(0) }; }
    pub(crate) fn record() { COUNT.with(|count| count.set(count.get() + 1)); }
    pub(crate) fn take() -> usize { COUNT.with(|count| count.replace(0)) }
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
            "all" => true,
            "screen" => !print_media(),
            "print" => print_media(),
            // Everything that is neither screen nor print. The deprecated
            // types are listed because they must not match either — a
            // `<link media="handheld">` sheet applying to a desktop render
            // is the same failure as a print one on screen.
            "speech" | "aural" | "braille" | "embossed" | "handheld" | "projection"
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
                | CssLength::FitContentArg(_) | CssLength::CalcSize(_)
                | CssLength::Stretch
        ) {
            return None;
        }
        let initial_font = ComputedStyle::INITIAL_FONT_SIZE_PX;
        let resolved = length.resolve_vp(initial_font, 0.0, initial_font, vw, vh);
        resolved.is_finite().then_some(resolved)
    };

    evaluate_media_feature(lower, vw, vh, dpr, &media_query_px)
}

/// The value type of a "range" media feature (mediaqueries-5 §2.4.3).
#[derive(Clone, Copy, PartialEq)]
enum MediaRange {
    Length,
    Ratio,
    Resolution,
    Integer,
    Number,
}

/// A range feature's type and the output device's value for it. This UA
/// has no separate screen: the device dimensions are the viewport's.
fn media_range_feature(name: &str, vw: f32, vh: f32, dpr: f32) -> Option<(MediaRange, f64)> {
    Some(match name {
        "width" | "device-width" | "inline-size" => (MediaRange::Length, f64::from(vw)),
        "height" | "device-height" | "block-size" => (MediaRange::Length, f64::from(vh)),
        "aspect-ratio" | "device-aspect-ratio" => (MediaRange::Ratio, f64::from(vw) / f64::from(vh)),
        "resolution" => (MediaRange::Resolution, f64::from(dpr)),
        // 8 bits per color component; no color lookup table; not monochrome.
        "color" => (MediaRange::Integer, 8.0),
        "color-index" | "monochrome" => (MediaRange::Integer, 0.0),
        // One unfolded viewport segment on each axis.
        "horizontal-viewport-segments" | "vertical-viewport-segments" => (MediaRange::Integer, 1.0),
        // Compat §3.1: a <number> of device pixels per CSS pixel.
        "-webkit-device-pixel-ratio" => (MediaRange::Number, f64::from(dpr)),
        _ => return None,
    })
}

/// A discrete feature's allowed values, the device's current value, and the
/// value (if any) that evaluates false in a boolean context.
fn media_discrete_feature(name: &str, vw: f32, vh: f32) -> Option<(&'static [&'static str], &'static str, &'static str)> {
    let dark = color_scheme_preference() == ColorSchemePreference::Dark;
    let scheme = if dark { "dark" } else { "light" };
    Some(match name {
        "orientation" => (&["portrait", "landscape"], if vh >= vw { "portrait" } else { "landscape" }, ""),
        "prefers-color-scheme" | "ua-color-scheme" => (&["light", "dark"], scheme, ""),
        "forced-colors" => (&["none", "active"], if super::forced_colors() { "active" } else { "none" }, "none"),
        "hover" | "any-hover" => (&["none", "hover"], "hover", "none"),
        "pointer" | "any-pointer" => (&["none", "coarse", "fine"], "fine", "none"),
        // This engine has no OS preference channel: an ordinary desktop UA's
        // defaults, each `no-preference`/`none` false in a boolean context.
        "prefers-reduced-motion" | "prefers-reduced-transparency" | "prefers-reduced-data" =>
            (&["no-preference", "reduce"], "no-preference", "no-preference"),
        "prefers-contrast" => (&["no-preference", "more", "less", "custom"], "no-preference", "no-preference"),
        "inverted-colors" => (&["none", "inverted"], "none", "none"),
        "scripting" => (&["none", "initial-only", "enabled"], "none", "none"),
        "update" => (&["none", "slow", "fast"], "fast", "none"),
        "scan" => (&["interlace", "progressive"], "progressive", ""),
        "overflow-block" => (&["none", "scroll", "paged"], "scroll", "none"),
        "overflow-inline" => (&["none", "scroll"], "scroll", "none"),
        "dynamic-range" | "video-dynamic-range" => (&["standard", "high"], "standard", ""),
        "color-gamut" | "video-color-gamut" => (&["srgb", "p3", "rec2020"], "srgb", ""),
        "display-mode" => (&["fullscreen", "standalone", "minimal-ui", "browser", "picture-in-picture"], "browser", ""),
        "environment-blending" => (&["opaque", "additive", "subtractive"], "opaque", ""),
        "device-posture" => (&["continuous", "folded"], "continuous", ""),
        _ => return None,
    })
}

/// `<ratio> = <number [0,∞]> [ / <number [0,∞]> ]?`, compared by division
/// (css-values-4 §6.2), so a degenerate `0/0` compares false to everything.
fn media_ratio(value: &str) -> Option<f64> {
    let (first, second) = match super::syntax::top_level_delimiters(value, b'/').next() {
        Some(at) => (&value[..at], Some(&value[at + 1..])),
        None => (value, None),
    };
    let number = |part: &str| super::calc::parse_css_number(part.trim()).filter(|number| *number >= 0.0);
    let first = f64::from(number(first)?);
    let second = second.map_or(Some(1.0), |second| number(second).map(f64::from))?;
    Some(first / second)
}

/// mediaqueries-5 §2.4: one media feature in plain, prefixed, range or
/// boolean form. `None` is the "unknown" result of an unknown feature or value.
fn evaluate_media_feature(
    feature: &str,
    vw: f32,
    vh: f32,
    dpr: f32,
    media_query_px: &impl Fn(&str) -> Option<f32>,
) -> Option<bool> {
    let parse_range = |kind: MediaRange, value: &str| -> Option<f64> {
        let value = value.trim();
        match kind {
            MediaRange::Length => media_query_px(value).map(f64::from),
            MediaRange::Ratio => media_ratio(value),
            MediaRange::Resolution if value.eq_ignore_ascii_case("infinite") => Some(f64::INFINITY),
            MediaRange::Resolution => super::calc::parse_css_resolution_dppx(value).map(f64::from),
            MediaRange::Integer => super::calc::parse_css_integer(value).map(f64::from),
            MediaRange::Number => super::calc::parse_css_number(value).map(f64::from),
        }
    };
    fn compare(left: f64, right: f64, operator: &str) -> bool {
        match operator {
            "<" => left < right,
            "<=" => left <= right,
            ">" => left > right,
            ">=" => left >= right,
            "=" => left == right,
            _ => false,
        }
    }

    // Range context: `(width > 10px)`, `(10px < width <= 20px)`.
    if let Some(range) = split_range_comparisons(feature) {
        if !range.valid {
            return None;
        }
        let operands = range.operands();
        let operators = range.operators();
        if operators.iter().any(|operator| operator.is_empty()) || operands.iter().any(|operand| operand.is_empty()) {
            return None;
        }
        let feature_at = |index: usize| media_range_feature(operands[index], vw, vh, dpr);
        return match operands.len() {
            2 => {
                if let Some((kind, actual)) = feature_at(0) {
                    parse_range(kind, operands[1]).map(|value| compare(actual, value, operators[0]))
                } else {
                    let (kind, actual) = feature_at(1)?;
                    parse_range(kind, operands[0]).map(|value| compare(value, actual, operators[0]))
                }
            }
            3 => {
                let (kind, actual) = feature_at(1)?;
                // Both comparisons must point the same way, and `=` cannot chain.
                let ordered = (operators[0].starts_with('<') && operators[1].starts_with('<'))
                    || (operators[0].starts_with('>') && operators[1].starts_with('>'));
                if !ordered {
                    return None;
                }
                let left = parse_range(kind, operands[0])?;
                let right = parse_range(kind, operands[2])?;
                Some(compare(left, actual, operators[0]) && compare(actual, right, operators[1]))
            }
            _ => None,
        };
    }

    let (name, value) = match feature.split_once(':') {
        Some((name, value)) => (name.trim(), Some(value.trim())),
        None => (feature.trim(), None),
    };
    if value.is_some_and(str::is_empty) {
        return None;
    }
    // `min-`/`max-` prefixes apply to range features and need a value.
    let (prefix, name) = if let Some(base) = name.strip_prefix("-webkit-min-").or_else(|| name.strip_prefix("-webkit-max-")) {
        (Some(name.as_bytes()[9]), format!("-webkit-{base}"))
    } else if let Some(base) = name.strip_prefix("min-").or_else(|| name.strip_prefix("max-")) {
        (Some(name.as_bytes()[1]), base.to_string())
    } else {
        (None, name.to_string())
    };
    if let Some((kind, actual)) = media_range_feature(&name, vw, vh, dpr) {
        let Some(value) = value else {
            // Boolean context: true unless the value is zero.
            return prefix.is_none().then_some(actual != 0.0);
        };
        let value = parse_range(kind, value)?;
        return Some(match prefix {
            Some(b'i') => actual >= value,
            Some(_) => actual <= value,
            None => actual == value,
        });
    }
    if prefix.is_some() {
        return None;
    }
    if name == "grid" {
        // `<mq-boolean>`: this is not a grid device.
        return match value {
            None => Some(false),
            Some(value) => match super::calc::parse_css_integer(value)? {
                0 => Some(true),
                1 => Some(false),
                _ => None,
            },
        };
    }
    let (allowed, current, boolean_false) = media_discrete_feature(&name, vw, vh)?;
    match value {
        None => Some(current != boolean_false),
        Some(value) => allowed.contains(&value).then_some(value == current),
    }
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
    #[ignore = "mutates the process-global media type: run alone with --ignored --test-threads=1"]
    fn print_media_type_switches_screen_and_print_queries() {
        struct Restore(bool);
        impl Drop for Restore {
            fn drop(&mut self) { set_print_media(self.0); }
        }
        let _restore = Restore(print_media());
        set_print_media(true);
        for query in ["print", "all", "only print", "not screen", "print and (min-width: 100px)"] {
            assert!(evaluate_media(query, 800.0, 600.0), "{query}");
        }
        for query in ["screen", "not print", "only screen", "tv"] {
            assert!(!evaluate_media(query, 800.0, 600.0), "{query}");
        }
        let doc = crate::html::parse_html("<style>p { color: red } @media print { p { color: green } }</style><p id=p>x</p>");
        let id = doc.get_element_by_id("p").unwrap();
        assert_eq!(doc.get_box_by_id(id).unwrap().style.text.color, crate::types::Color::rgb(0, 128, 0));
        set_print_media(false);
        assert!(evaluate_media("screen", 800.0, 600.0));
        assert!(!evaluate_media("print", 800.0, 600.0));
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
