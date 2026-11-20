//! Color lists and repeaters for row and column gap rules (CSS Gaps 1).

use crate::types::Color;

#[derive(Clone, Debug, PartialEq)]
enum RuleColor {
    Value(Color),
    Modern(Color, Box<str>),
    System(Color, usize),
    Current,
    Function(Box<str>),
}

impl RuleColor {
    fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        if super::syntax::keyword_eq(value, "currentcolor") {
            Some(Self::Current)
        } else if let Some(color) = super::value_parse::parse_color(value) {
            if let Some(system) = super::value_parse::system_color_index(value) {
                return Some(Self::System(color, system));
            }
            let modern = super::value_parse::computed_modern_color_components(value);
            Some(match modern {
                Some((components, relative)) => Self::Modern(color, modern_color_css(components, relative).into()),
                None => Self::Value(color),
            })
        } else if super::value_parse::is_current_color_function(value) {
            Some(Self::Function(value.into()))
        } else {
            None
        }
    }

    fn resolve(&self, current: Color) -> Color {
        match self {
            Self::Value(value) | Self::Modern(value, _) | Self::System(value, _) => *value,
            Self::Current => current,
            Self::Function(value) => super::value_parse::parse_color_with_current_color(value, current)
                .unwrap_or(Color::TRANSPARENT),
        }
    }

    fn css_text(&self) -> String {
        match self {
            Self::Value(value) | Self::System(value, _) => crate::dom::computed_style::serialize_color(*value),
            Self::Modern(_, css) => css.to_string(),
            Self::Current => "currentcolor".into(),
            Self::Function(value) => value.to_string(),
        }
    }

    fn force(&mut self, fallback: Color, dark: bool) {
        match self {
            Self::Current => {}
            Self::System(value, index) => {
                *value = super::value_parse::forced_system_color(super::value_parse::SYSTEM_COLOR_NAMES[*index], dark);
            }
            Self::Value(_) | Self::Modern(_, _) | Self::Function(_) => *self = Self::Value(fallback),
        }
    }
}

fn modern_color_css(color: super::color_interpolation::AuthoredColor, relative: bool) -> String {
    use super::color_interpolation::ColorInterpolationSpace as Space;
    let number = |value: f64| {
        let text = format!("{value:.6}");
        let trimmed = text.trim_end_matches('0').trim_end_matches('.');
        if trimmed == "-0" { "0".to_owned() } else { trimmed.to_owned() }
    };
    let component = |index: usize, value: f64, percentage: bool| {
        if color.missing[index] { return "none".to_owned(); }
        if percentage { format!("{}%", number(value * 100.0)) } else { number(value) }
    };
    let [a, b, c] = color.slots;
    let name = color.space.name();
    let mut css = match color.space {
        Space::Hsl | Space::Hwb if relative && !color.missing.iter().any(|&missing| missing) => {
            let [r, g, b] = if color.space == Space::Hsl { super::color_spaces::hsl_to_srgb(c, a, b) }
                else { super::color_spaces::PolarSpace::Hwb.to_srgb([a, b], c) };
            format!("color(srgb {} {} {}", number(r), number(g), number(b))
        }
        Space::Hsl | Space::Hwb => format!("{name}({} {} {}",
            component(2, c.rem_euclid(360.0), false), component(0, a, true), component(1, b, true)),
        Space::Lab | Space::Lch | Space::Oklab | Space::Oklch => format!("{name}({} {} {}",
            component(0, a, false), component(1, b, false), component(2, c, false)),
        _ => {
            let scale = if color.space == Space::Srgb { 255.0 } else { 1.0 };
            format!("color({name} {} {} {}", component(0, a / scale, false),
                component(1, b / scale, false), component(2, c / scale, false))
        }
    };
    let alpha = color.alpha.unwrap_or(255.0);
    if color.missing[3] || alpha != 255.0 {
        css.push_str(" / ");
        css.push_str(&component(3, alpha / 255.0, false));
    }
    css.push(')');
    css
}

#[derive(Clone, Debug, PartialEq)]
enum ColorTerm {
    Value(RuleColor),
    Repeat { times: Option<usize>, palette: Box<[RuleColor]> },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GapRuleColorList {
    terms: Box<[ColorTerm]>,
    fixed_length: usize,
    has_auto_repeat: bool,
}

impl GapRuleColorList {
    /// Parse a list or a modern scalar with precise CSSOM serialization.
    pub(crate) fn parse(value: &str) -> Option<Self> {
        let mut terms = Vec::new();
        let mut fixed_length = 0usize;
        let mut has_auto_repeat = false;
        for component in super::value_parse::split_top_level_commas(value) {
            let component = component.trim();
            let token = super::syntax::name_token(component);
            if let Some((name, start, true)) = token
                && name.eq_ignore_ascii_case("repeat")
            {
                let (body, end) = super::syntax::function_body(component, start)?;
                if end != component.len() { return None; }
                let parts = super::value_parse::split_top_level_commas(body);
                let (count, palette) = parts.split_first()?;
                if palette.is_empty() { return None; }
                let times = if super::syntax::keyword_eq(count.trim(), "auto") {
                    if has_auto_repeat { return None; }
                    has_auto_repeat = true;
                    None
                } else {
                    Some(super::calc::parse_positive_integer(count)? as usize)
                };
                let palette = palette.iter().map(|value| RuleColor::parse(value))
                    .collect::<Option<Box<[_]>>>()?;
                if let Some(times) = times {
                    fixed_length = fixed_length.saturating_add(times.saturating_mul(palette.len()));
                }
                terms.push(ColorTerm::Repeat { times, palette });
            } else {
                terms.push(ColorTerm::Value(RuleColor::parse(component)?));
                fixed_length = fixed_length.saturating_add(1);
            }
        }
        if terms.is_empty() || matches!(terms.as_slice(), [ColorTerm::Value(color)]
            if !matches!(color, RuleColor::Modern(_, _) | RuleColor::System(_, _)))
        {
            return None;
        }
        Some(Self { terms: terms.into_boxed_slice(), fixed_length, has_auto_repeat })
    }

    /// An auto repeater fills the remainder after the fixed prefix and suffix.
    /// Keep fixed repeaters compressed, even when they exceed the number of gaps.
    pub(crate) fn color_at(&self, index: usize, gaps: usize, current: Color) -> Color {
        let mut index = if self.has_auto_repeat { index } else { index % self.fixed_length };
        for term in &self.terms {
            match term {
                ColorTerm::Value(color) if index == 0 => return color.resolve(current),
                ColorTerm::Value(_) => index -= 1,
                ColorTerm::Repeat { times, palette } => {
                    let count = times.map_or_else(|| gaps.saturating_sub(self.fixed_length),
                        |n| n.saturating_mul(palette.len()));
                    if index < count {
                        return palette[index % palette.len()].resolve(current);
                    }
                    index -= count;
                }
            }
        }
        current
    }

    pub(crate) fn css_text(&self) -> String {
        self.terms.iter().map(|term| match term {
            ColorTerm::Value(color) => color.css_text(),
            ColorTerm::Repeat { times, palette } => {
                let count = times.map_or_else(|| "auto".into(), |n| n.to_string());
                let colors = palette.iter().map(RuleColor::css_text).collect::<Vec<_>>().join(", ");
                format!("repeat({count}, {colors})")
            }
        }).collect::<Vec<_>>().join(", ")
    }

    pub(super) fn force(&mut self, fallback: Color, dark: bool) {
        for term in self.terms.iter_mut() {
            match term {
                ColorTerm::Value(color) => color.force(fallback, dark),
                ColorTerm::Repeat { palette, .. } => {
                    for color in palette.iter_mut() { color.force(fallback, dark); }
                }
            }
        }
    }
}

pub(super) fn valid(value: &str) -> bool {
    super::value_parse::is_color_component(value) || GapRuleColorList::parse(value).is_some()
}
