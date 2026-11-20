//! Checked shadow declarations, retained until computed-value resolution.

use crate::types::{BoxShadow, Color, ComputedStyle, CssLength, TextShadow};

#[derive(Clone, Debug, PartialEq)]
pub struct ShadowValue {
    lengths: [CssLength; 4],
    color: Option<Color>,
    inset: bool,
}

impl ShadowValue {
    pub(super) fn resolve(
        &self,
        current_color: Color,
        length: &impl Fn(&CssLength) -> f32,
    ) -> BoxShadow {
        BoxShadow {
            offset_x: length(&self.lengths[0]),
            offset_y: length(&self.lengths[1]),
            blur: length(&self.lengths[2]).max(0.0),
            spread: length(&self.lengths[3]),
            color: self.color.unwrap_or(current_color),
            inset: self.inset,
            current_color: self.color.is_none(),
        }
    }
}

fn keyword(value: &str, expected: &str) -> bool {
    super::syntax::name_token(value).is_some_and(|(name, end, function)| {
        !function && end == value.len() && name.eq_ignore_ascii_case(expected)
    })
}

pub(crate) fn parse_box_shadows(value: &str) -> Option<Vec<ShadowValue>> {
    parse_shadows(value, true)
}

pub(crate) fn parse_text_shadows(value: &str) -> Option<Vec<ShadowValue>> {
    parse_shadows(value, false)
}

fn parse_shadows(value: &str, box_shadow: bool) -> Option<Vec<ShadowValue>> {
    let value = value.trim();
    if keyword(value, "none") {
        return Some(Vec::new());
    }
    super::split_top_level_commas(value)
        .into_iter()
        .map(|layer| {
            let mut lengths = std::array::from_fn(|_| CssLength::Zero);
            let mut length_count = 0;
            let mut color = None;
            let mut has_color = false;
            let mut inset = false;
            let mut lengths_finished = false;
            for part in super::syntax::split_component_values(layer) {
                let component_color = if keyword(part, "currentcolor") {
                    Some(None)
                } else {
                    super::parse_color(part).map(Some)
                };
                if keyword(part, "inset") {
                    if !box_shadow || inset {
                        return None;
                    }
                    inset = true;
                    lengths_finished |= length_count != 0;
                } else if let Some(component_color) = component_color {
                    if has_color {
                        return None;
                    }
                    has_color = true;
                    color = component_color;
                    lengths_finished |= length_count != 0;
                } else {
                    if lengths_finished || length_count == if box_shadow { 4 } else { 3 } {
                        return None;
                    }
                    let grammar = if length_count == 2 {
                        super::value_parse::BoxLengthGrammar::Padding
                    } else {
                        super::value_parse::BoxLengthGrammar::Offset
                    };
                    let length = if super::is_math_function(part) {
                        super::parse_math_length_without_percentage(part)?
                    } else {
                        super::value_parse::parse_box_length(part, grammar)?
                    };
                    if length.has_percentage() || length.is_auto() {
                        return None;
                    }
                    lengths[length_count] = length;
                    length_count += 1;
                }
            }
            if length_count < 2 {
                return None;
            }
            Some(ShadowValue {
                lengths,
                color,
                inset,
            })
        })
        .collect()
}

const SHADOW_ENDPOINT_CACHE_ENTRIES: usize = 64;
const SHADOW_ENDPOINT_CACHE_SOURCE_BYTES: usize = 512;

thread_local! {
    static SHADOW_ENDPOINTS: std::cell::RefCell<[
        std::collections::HashMap<String, std::sync::Arc<[ShadowValue]>>; 2
    ]> = std::cell::RefCell::new(std::array::from_fn(|_| std::collections::HashMap::new()));
}

fn animation_shadows(value: &str, box_shadow: bool) -> Option<std::sync::Arc<[ShadowValue]>> {
    SHADOW_ENDPOINTS.with(|cache| {
        let mut cache = cache.borrow_mut();
        let entries = &mut cache[usize::from(box_shadow)];
        if let Some(values) = entries.get(value) {
            return Some(values.clone());
        }
        let values: std::sync::Arc<[ShadowValue]> = parse_shadows(value, box_shadow)?.into();
        if value.len() <= SHADOW_ENDPOINT_CACHE_SOURCE_BYTES {
            if entries.len() >= SHADOW_ENDPOINT_CACHE_ENTRIES {
                entries.clear();
            }
            entries.insert(value.to_owned(), values.clone());
        }
        Some(values)
    })
}

fn compatible(from: &[ShadowValue], to: &[ShadowValue]) -> bool {
    from.iter().zip(to).all(|(from, to)| from.inset == to.inset)
}

pub(crate) fn shadow_lists_interpolate(from: &str, to: &str, box_shadow: bool) -> bool {
    match (
        animation_shadows(from, box_shadow),
        animation_shadows(to, box_shadow),
    ) {
        (Some(from), Some(to)) => compatible(&from, &to),
        _ => false,
    }
}

fn shadow_css(shadow: BoxShadow, box_shadow: bool) -> String {
    use crate::types::animation_helpers::format_css_number;
    let color = shadow.color;
    let mut value = format!(
        "{}px {}px {}px",
        format_css_number(shadow.offset_x),
        format_css_number(shadow.offset_y),
        format_css_number(shadow.blur)
    );
    if box_shadow {
        value.push_str(&format!(" {}px", format_css_number(shadow.spread)));
    }
    value.push_str(&format!(
        " rgba({},{},{},{})",
        color.r,
        color.g,
        color.b,
        format_css_number(color.a as f32 / 255.0)
    ));
    if shadow.inset {
        value.push_str(" inset");
    }
    value
}

pub(crate) fn resolve_shadow_css(
    value: &str,
    box_shadow: bool,
    color: Color,
    length: &impl Fn(&CssLength) -> f32,
) -> Option<String> {
    let values = animation_shadows(value, box_shadow)?;
    if values.is_empty() {
        return Some("none".into());
    }
    Some(
        values
            .iter()
            .map(|value| shadow_css(value.resolve(color, length), box_shadow))
            .collect::<Vec<_>>()
            .join(", "),
    )
}

/// CSS Backgrounds 3: accumulation adds paired shadows component-wise,
/// padding the shorter list with transparent zero shadows. Lists whose paired
/// `inset` keywords differ are not additive.
pub(crate) fn accumulate_shadow_css(base: &str, effect: &str, box_shadow: bool) -> Option<String> {
    let base = animation_shadows(base, box_shadow)?;
    let effect = animation_shadows(effect, box_shadow)?;
    if !compatible(&base, &effect) {
        return None;
    }
    if base.is_empty() && effect.is_empty() {
        return Some("none".into());
    }
    let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
    let length = |value: &CssLength| value.resolve_vp(initial, 0.0, initial, 0.0, 0.0);
    let resolve = |list: &[ShadowValue], index: usize, inset: bool| list.get(index).map_or(
        BoxShadow { offset_x: 0.0, offset_y: 0.0, blur: 0.0, spread: 0.0, color: Color::TRANSPARENT, inset,
            current_color: false },
        |value| value.resolve(Color::BLACK, &length));
    let shadows = (0..base.len().max(effect.len())).map(|index| {
        let inset = base.get(index).or_else(|| effect.get(index)).unwrap().inset;
        let (a, b) = (resolve(&base, index, inset), resolve(&effect, index, inset));
        shadow_css(BoxShadow {
            offset_x: a.offset_x + b.offset_x,
            offset_y: a.offset_y + b.offset_y,
            blur: (a.blur + b.blur).max(0.0),
            spread: a.spread + b.spread,
            inset,
            color: crate::types::animation_composition::add_srgb_colors(a.color, b.color),
            current_color: false,
        }, box_shadow)
    });
    Some(shadows.collect::<Vec<_>>().join(", "))
}

pub(crate) fn interpolate_shadow_css(
    from: &str,
    to: &str,
    box_shadow: bool,
    progress: f32,
) -> Option<String> {
    let from = animation_shadows(from, box_shadow)?;
    let to = animation_shadows(to, box_shadow)?;
    if !compatible(&from, &to) {
        return None;
    }
    if from.is_empty() && to.is_empty() {
        return Some("none".into());
    }
    let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
    let length = |value: &CssLength| value.resolve_vp(initial, 0.0, initial, 0.0, 0.0);
    let mix = |a: f32, b: f32| a + (b - a) * progress;
    let mut result = Vec::with_capacity(from.len().max(to.len()));
    for index in 0..from.len().max(to.len()) {
        let inset = from.get(index).or_else(|| to.get(index)).unwrap().inset;
        let blank = BoxShadow {
            offset_x: 0.0,
            offset_y: 0.0,
            blur: 0.0,
            spread: 0.0,
            color: Color::rgba(0, 0, 0, 0),
            inset,
            current_color: false,
        };
        let a = from.get(index).map_or_else(
            || blank.clone(),
            |value| value.resolve(Color::BLACK, &length),
        );
        let b = to
            .get(index)
            .map_or(blank, |value| value.resolve(Color::BLACK, &length));
        result.push(shadow_css(
            BoxShadow {
                offset_x: mix(a.offset_x, b.offset_x),
                offset_y: mix(a.offset_y, b.offset_y),
                blur: mix(a.blur, b.blur).max(0.0),
                spread: mix(a.spread, b.spread),
                inset,
                color: crate::types::animation_helpers::interpolate_srgb_color(
                    a.color, b.color, progress,
                ),
                current_color: false,
            },
            box_shadow,
        ));
    }
    Some(result.join(", "))
}

pub(crate) fn apply_text_shadows(style: &mut ComputedStyle, value: &str) {
    let Some(values) = parse_text_shadows(value) else {
        return;
    };
    apply_text_shadow_values(style, values.into());
}

pub(crate) fn apply_text_shadow_values(
    style: &mut ComputedStyle,
    values: std::sync::Arc<[ShadowValue]>,
) {
    let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
    let font = style.font_size_px(initial, initial);
    style.text_shadow = if values.is_empty() {
        crate::types::empty_text_shadows()
    } else {
        values
            .iter()
            .map(|value| {
                let shadow = value.resolve(style.text.color, &|length| {
                    length.resolve_vp(font, 0.0, initial, 0.0, 0.0)
                });
                TextShadow {
                    offset_x: shadow.offset_x,
                    offset_y: shadow.offset_y,
                    blur: shadow.blur,
                    color: shadow.color,
                    current_color: shadow.current_color,
                }
            })
            .collect::<Vec<_>>()
            .into()
    };
    if !values.is_empty() || style.rare.is_some() {
        style.rare_mut().text_shadow_values = (!values.is_empty()).then_some(values);
    }
}

pub(crate) fn finalize_text_shadows(
    style: &mut ComputedStyle,
    length: &impl Fn(&CssLength) -> f32,
) {
    let Some(values) = style
        .rare
        .as_mut()
        .and_then(|rare| rare.text_shadow_values.take())
    else {
        return;
    };
    for (computed, value) in std::sync::Arc::make_mut(&mut style.text_shadow)
        .iter_mut()
        .zip(values.iter())
    {
        let shadow = value.resolve(style.text.color, length);
        *computed = TextShadow {
            offset_x: shadow.offset_x,
            offset_y: shadow.offset_y,
            blur: shadow.blur,
            color: shadow.color,
            current_color: shadow.current_color,
        };
    }
}

pub(crate) fn apply_box_shadows(style: &mut ComputedStyle, value: &str) {
    let Some(values) = parse_box_shadows(value) else {
        return;
    };
    apply_box_shadow_values(style, values.into());
}

pub(crate) fn apply_box_shadow_values(
    style: &mut ComputedStyle,
    values: std::sync::Arc<[ShadowValue]>,
) {
    let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
    let font = style.font_size_px(initial, initial);
    let color = style.text.color;
    style.effects.box_shadow.clear();
    style.effects.box_shadow.extend(values.iter().map(|shadow| {
        shadow.resolve(color, &|length| {
            length.resolve_vp(font, 0.0, initial, 0.0, 0.0)
        })
    }));
    if !values.is_empty() || style.rare.is_some() {
        style.rare_mut().box_shadow_values = (!values.is_empty()).then_some(values);
    }
}

pub(crate) fn finalize_box_shadows(style: &mut ComputedStyle, length: &impl Fn(&CssLength) -> f32) {
    let Some(values) = style
        .rare
        .as_mut()
        .and_then(|rare| rare.box_shadow_values.take())
    else {
        // Inherited (already computed) shadows: `currentcolor` resolves
        // against this element's color (WPT `box-shadow-currentcolor`).
        let color = style.text.color;
        if style.effects.box_shadow.iter().any(|shadow| shadow.current_color && shadow.color != color) {
            for shadow in style.effects.box_shadow.iter_mut().filter(|shadow| shadow.current_color) {
                shadow.color = color;
            }
        }
        return;
    };
    for (shadow, value) in style.effects.box_shadow.iter_mut().zip(values.iter()) {
        *shadow = value.resolve(style.text.color, length);
    }
}

#[test]
fn animated_shadow_endpoints_reuse_bounded_parsed_storage() {
    let first = animation_shadows("1px 2px red", true).unwrap();
    let second = animation_shadows("1px 2px red", true).unwrap();
    assert!(std::sync::Arc::ptr_eq(&first, &second));
    for offset in 0..SHADOW_ENDPOINT_CACHE_ENTRIES * 2 {
        animation_shadows(&format!("{offset}px 0 blue"), true).unwrap();
    }
    SHADOW_ENDPOINTS
        .with(|cache| assert!(cache.borrow()[1].len() <= SHADOW_ENDPOINT_CACHE_ENTRIES));
    let oversized = format!(
        "1px 2px red{}",
        " ".repeat(SHADOW_ENDPOINT_CACHE_SOURCE_BYTES)
    );
    let first = animation_shadows(&oversized, true).unwrap();
    let second = animation_shadows(&oversized, true).unwrap();
    assert!(!std::sync::Arc::ptr_eq(&first, &second));
}
