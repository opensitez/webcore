//! Reset-only font longhands: `font-size-adjust` (CSS Fonts 5 §3.3),
//! `font-optical-sizing` and `font-language-override` (CSS Fonts 4).
//! All live in `RareStyle`; their initial values never allocate it.

use crate::types::{ComputedStyle, FontRelativeRatios};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontSizeAdjustMetric { ExHeight, CapHeight, ChWidth, IcWidth, IcHeight }

impl FontSizeAdjustMetric {
    fn parse(keyword: &str) -> Option<Self> {
        Some(match keyword {
            "ex-height" => Self::ExHeight, "cap-height" => Self::CapHeight, "ch-width" => Self::ChWidth,
            "ic-width" => Self::IcWidth, "ic-height" => Self::IcHeight, _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ExHeight => "ex-height", Self::CapHeight => "cap-height", Self::ChWidth => "ch-width",
            Self::IcWidth => "ic-width", Self::IcHeight => "ic-height",
        }
    }

    /// The metric of a first available font, as a fraction of its used size.
    /// The caller selects the physical advance for ic-width or ic-height.
    /// A face without 水 measures `ic` as 1em (css-values-4 §6.1.1 `ic`; WPT
    /// `font-size-adjust-011`), as the `ic` unit does; with no face at all
    /// (every metric unavailable) nothing is adjusted.
    fn of(self, ratios: FontRelativeRatios) -> Option<f32> {
        let has_face = ratios.ex.is_some() || ratios.ch.is_some() || ratios.cap.is_some();
        match self {
            Self::ExHeight => ratios.ex, Self::CapHeight => ratios.cap, Self::ChWidth => ratios.ch,
            Self::IcWidth | Self::IcHeight => ratios.ic.or(has_face.then_some(1.0)),
        }.filter(|value| value.is_finite() && *value > 0.0)
    }
}

impl From<FontSizeAdjustMetric> for webcanvas::fonts::SizeAdjustMetric {
    fn from(metric: FontSizeAdjustMetric) -> Self {
        match metric {
            FontSizeAdjustMetric::ExHeight => Self::ExHeight, FontSizeAdjustMetric::CapHeight => Self::CapHeight,
            FontSizeAdjustMetric::ChWidth => Self::ChWidth, FontSizeAdjustMetric::IcWidth => Self::IcWidth,
            FontSizeAdjustMetric::IcHeight => Self::IcHeight,
        }
    }
}

/// The run's `font-size-adjust` metric for shaping and measurement inputs
/// (`FontSynthesis::size_adjust`), `None` without the property.
pub(crate) fn size_adjust_of(style: &ComputedStyle) -> Option<webcanvas::fonts::SizeAdjustMetric> {
    style.rare().font_size_adjust.as_ref().map(|adjust| adjust.metric.into())
}

#[derive(Clone, Debug, PartialEq)]
pub enum FontSizeAdjustValue {
    Number(f32),
    /// `from-font` computes to the declaring element's first-available-font
    /// metric; inheritance captures its face selection so descendants keep the
    /// declaring font's aspect.
    FromFont(FromFontSource),
}

/// The face whose metric `from-font` resolves against: none on the declaring
/// element itself (its own first available font), the captured selection once
/// inherited. Opaque outside the crate.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FromFontSource(pub(crate) Option<Arc<crate::layout::inline_layout::FontRelativeSelection>>);

#[derive(Clone, Debug, PartialEq)]
pub struct FontSizeAdjust {
    pub metric: FontSizeAdjustMetric,
    pub value: FontSizeAdjustValue,
}

/// `Some(None)` is `none`; `None` is invalid.
pub(crate) fn parse_font_size_adjust(value: &str) -> Option<Option<FontSizeAdjust>> {
    let tokens = super::syntax::split_component_tokens(value);
    let keyword = |token: &str| super::font::font_keyword(token);
    let (metric, last) = match tokens.as_slice() {
        [only] => (FontSizeAdjustMetric::ExHeight, *only),
        [metric, last] => (FontSizeAdjustMetric::parse(&keyword(metric)?)?, *last),
        _ => return None,
    };
    let value = match keyword(last).as_deref() {
        Some("none") if tokens.len() == 1 => return Some(None),
        Some("from-font") => FontSizeAdjustValue::FromFont(FromFontSource(None)),
        Some(_) => return None,
        None => FontSizeAdjustValue::Number(super::calc::parse_nonnegative_number(last)?),
    };
    Some(Some(FontSizeAdjust { metric, value }))
}

/// Computed serialization; the default ex-height basis is omitted.
pub(crate) fn serialize_font_size_adjust(value: Option<&FontSizeAdjust>) -> String {
    let Some(adjust) = value else { return "none".into(); };
    let value = match &adjust.value {
        FontSizeAdjustValue::Number(number) => super::calc::serialize_math_literal(*number, ""),
        // ⛔ Computed readback has no font system; Chrome answers the number.
        FontSizeAdjustValue::FromFont(_) => "from-font".into(),
    };
    if adjust.metric == FontSizeAdjustMetric::ExHeight { value }
    else { format!("{} {value}", adjust.metric.as_str()) }
}

pub(crate) fn computed_css(style: &ComputedStyle, property: &str) -> Option<String> {
    let rare = style.rare();
    Some(match property {
        "font-size-adjust" => serialize_font_size_adjust(rare.font_size_adjust.as_ref()),
        "font-optical-sizing" => if rare.font_optical_sizing_none { "none" } else { "auto" }.into(),
        "font-language-override" => serialize_font_language_override(rare.font_language_override.as_deref()),
        _ => return None,
    })
}

/// Same-metric numbers interpolate by computed value; anything else is discrete.
pub(crate) fn interpolate_css(from: &str, to: &str, t: f32) -> Option<String> {
    let (Some(Some(from)), Some(Some(to))) = (parse_font_size_adjust(from), parse_font_size_adjust(to)) else { return None; };
    let (FontSizeAdjustValue::Number(a), FontSizeAdjustValue::Number(b)) = (&from.value, &to.value) else { return None; };
    (from.metric == to.metric).then(|| serialize_font_size_adjust(Some(&FontSizeAdjust {
        metric: from.metric, value: FontSizeAdjustValue::Number((a + (b - a) * t).max(0.0)) })))
}

pub(crate) fn parse_font_optical_sizing(value: &str) -> Option<bool> {
    match super::font::font_keyword(value)?.as_str() { "auto" => Some(true), "none" => Some(false), _ => None }
}

/// One to four ASCII characters; trailing padding is the computed shortest form.
/// `Some(None)` is `normal`.
pub(crate) fn parse_font_language_override(value: &str) -> Option<Option<Box<str>>> {
    let [token] = super::syntax::split_component_tokens(value)[..] else { return None; };
    if super::font::font_keyword(token).as_deref() == Some("normal") { return Some(None); }
    let (tag, rest) = super::apply::consume_css_string(token)?;
    (rest.trim().is_empty() && (1..=4).contains(&tag.len()) && tag.is_ascii())
        .then(|| Some(tag.trim_end_matches(' ').into()))
}

pub(crate) fn serialize_font_language_override(value: Option<&str>) -> String {
    value.map_or_else(|| "normal".into(),
        |tag| format!("\"{}\"", crate::dom::computed_style::serialize_css_string(tag)))
}

/// Used/computed font-size ratio: u = (m / m′) s (CSS Fonts 5 §3.3). A font
/// without the chosen metric, or no reachable font system, is not adjusted.
pub(crate) fn font_size_adjust_factor(fonts: Option<&mut cosmic_text::FontSystem>, style: &ComputedStyle) -> f32 {
    let Some(adjust) = style.rare().font_size_adjust.as_ref() else { return 1.0; };
    let (Some(fonts), FontSizeAdjustValue::Number(_) | FontSizeAdjustValue::FromFont(FromFontSource(Some(_)))) =
        (fonts, &adjust.value) else { return 1.0; };
    let Some(actual) = adjust.metric.of(crate::layout::inline_layout::font_face_ratios_for_size_adjust(fonts, style, adjust.metric))
        else { return 1.0; };
    let target = match &adjust.value {
        FontSizeAdjustValue::Number(number) => *number,
        FontSizeAdjustValue::FromFont(FromFontSource(source)) => {
            let Some(target) = source.as_ref().and_then(|source| adjust.metric.of(source.measure_for_size_adjust(fonts, adjust.metric)))
                else { return 1.0; };
            target
        }
    };
    target / actual
}

pub(crate) fn apply_font_size_adjust(style: &mut ComputedStyle, value: &str) {
    if let Some(adjust) = parse_font_size_adjust(value) { set_font_size_adjust(style, adjust); }
}

pub(crate) fn set_font_size_adjust(style: &mut ComputedStyle, value: Option<FontSizeAdjust>) {
    if style.rare().font_size_adjust != value { style.rare_mut().font_size_adjust = value; }
}

/// Inheritance freezes an uncaptured `from-font` against the source's own face.
pub(crate) fn copy_font_size_adjust(style: &mut ComputedStyle, source: &ComputedStyle) {
    let value = source.rare().font_size_adjust.as_ref().map(|adjust| match adjust.value {
        FontSizeAdjustValue::FromFont(FromFontSource(None)) => FontSizeAdjust { metric: adjust.metric,
            value: FontSizeAdjustValue::FromFont(FromFontSource(Some(Arc::new(
                crate::layout::inline_layout::FontRelativeSelection::capture(source))))) },
        _ => adjust.clone(),
    });
    set_font_size_adjust(style, value);
}

pub(crate) fn apply_font_optical_sizing(style: &mut ComputedStyle, value: &str) {
    if let Some(auto) = parse_font_optical_sizing(value) { set_font_optical_sizing(style, auto); }
}

pub(crate) fn set_font_optical_sizing(style: &mut ComputedStyle, auto: bool) {
    if style.rare().font_optical_sizing_none == auto { style.rare_mut().font_optical_sizing_none = !auto; }
}

pub(crate) fn copy_font_optical_sizing(style: &mut ComputedStyle, source: &ComputedStyle) {
    set_font_optical_sizing(style, !source.rare().font_optical_sizing_none);
}

pub(crate) fn apply_font_language_override(style: &mut ComputedStyle, value: &str) {
    if let Some(tag) = parse_font_language_override(value) { set_font_language_override(style, tag); }
}

pub(crate) fn set_font_language_override(style: &mut ComputedStyle, tag: Option<Box<str>>) {
    if style.rare().font_language_override != tag { style.rare_mut().font_language_override = tag; }
}

pub(crate) fn copy_font_language_override(style: &mut ComputedStyle, source: &ComputedStyle) {
    set_font_language_override(style, source.rare().font_language_override.clone());
}

/// The `font` shorthand resets all three to their initial values.
pub(crate) fn reset(style: &mut ComputedStyle) {
    if let Some(rare) = style.rare.as_deref_mut() {
        rare.font_size_adjust = None;
        rare.font_optical_sizing_none = false;
        rare.font_language_override = None;
    }
}

#[cfg(test)]
#[path = "../tests/test_font_adjust.rs"]
mod tests;
