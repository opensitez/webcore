//! CSS Color 6 `color-layers()` and its source-over compositing.

use crate::types::{Color, MixBlendMode};

use super::value_parse::{parse_color, split_top_level_commas};

fn arguments(body: &str) -> Option<(Option<(&'static str, MixBlendMode)>, Vec<&str>)> {
    let mut parts = split_top_level_commas(body);
    let mode = super::syntax::keyword_token(parts[0]).and_then(|first| {
        super::property_defs::BLEND_MODES
            .iter()
            .copied()
            .find(|(name, _)| first.eq_ignore_ascii_case(name))
    });
    if mode.is_some_and(|(_, mode)| mode == MixBlendMode::PlusLighter) {
        return None;
    }
    if mode.is_some() {
        parts.remove(0);
    }
    if parts.is_empty() || parts.iter().any(|part| part.trim().is_empty()) {
        return None;
    }
    Some((mode, parts))
}

pub(super) fn resolve(body: &str) -> Option<Color> {
    let (mode, layers) = arguments(body)?;
    let mode = mode.map_or(MixBlendMode::Normal, |(_, mode)| mode);
    let mut premultiplied = [0.0; 3];
    let mut alpha = 0.0;
    // The first argument is the top layer. Every argument contributes to
    // validity, even when an opaque layer hides its color.
    for layer in layers.into_iter().rev() {
        let (leading, _) = super::syntax::trivia_prefix(layer);
        let color = parse_color(&layer[leading..])?;
        let source = [color.r, color.g, color.b].map(|channel| f64::from(channel) / 255.0);
        let source_alpha = f64::from(color.a) / 255.0;
        let source = if alpha != 0.0 && mode != MixBlendMode::Normal {
            let backdrop = premultiplied.map(|channel| channel / alpha);
            let blended = blend(mode, backdrop, source);
            std::array::from_fn(|index| (1.0 - alpha) * source[index] + alpha * blended[index])
        } else {
            source
        };
        for (backdrop, source) in premultiplied.iter_mut().zip(source) {
            *backdrop = source_alpha * source + (1.0 - source_alpha) * *backdrop;
        }
        alpha = source_alpha + (1.0 - source_alpha) * alpha;
    }
    if alpha == 0.0 {
        return Some(Color::TRANSPARENT);
    }
    let byte = |value: f64| (255.0 * value.clamp(0.0, 1.0)).round() as u8;
    let [r, g, b] = premultiplied.map(|channel| byte(channel / alpha));
    Some(Color::rgba(r, g, b, byte(alpha)))
}

/// Declared CSSOM form. The default blend mode has no serialized argument.
pub(crate) fn specified_value(value: &str) -> Option<String> {
    let value = value.trim();
    let bytes = value.as_bytes();
    if !bytes
        .get(..13)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"color-layers("))
        && !bytes.contains(&b'\\')
    {
        return None;
    }
    let (name, start, true) = super::syntax::name_token(value)? else {
        return None;
    };
    if !name.eq_ignore_ascii_case("color-layers") {
        return None;
    }
    let (body, end) = super::syntax::function_body(value, start)?;
    let (trailing, _) = super::syntax::trivia_prefix(&value[end..]);
    if end + trailing != value.len() {
        return None;
    }
    let (mode, layers) = arguments(body)?;
    let mut result = String::from("color-layers(");
    if let Some((keyword, mode)) = mode
        && mode != MixBlendMode::Normal
    {
        result.push_str(keyword);
        result.push_str(", ");
    }
    for (index, layer) in layers.into_iter().enumerate() {
        if index != 0 {
            result.push_str(", ");
        }
        let layer = layer.trim();
        if let Some(serialized) = specified_value(layer) {
            result.push_str(&serialized);
        } else {
            result.push_str(layer);
        }
    }
    result.push(')');
    Some(result)
}

/// Compositing 1 §10 uses straight channels in each blend formula.
fn blend(mode: MixBlendMode, backdrop: [f64; 3], source: [f64; 3]) -> [f64; 3] {
    use MixBlendMode::*;
    match mode {
        Hue => set_luminance(
            set_saturation(source, saturation(backdrop)),
            luminance(backdrop),
        ),
        Saturation => set_luminance(
            set_saturation(backdrop, saturation(source)),
            luminance(backdrop),
        ),
        Color => set_luminance(source, luminance(backdrop)),
        Luminosity => set_luminance(backdrop, luminance(source)),
        _ => std::array::from_fn(|index| {
            let (b, s) = (backdrop[index], source[index]);
            match mode {
                Normal => s,
                Multiply => b * s,
                Screen => b + s - b * s,
                Overlay => hard_light(s, b),
                Darken => b.min(s),
                Lighten => b.max(s),
                ColorDodge if b == 0.0 => 0.0,
                ColorDodge if s == 1.0 => 1.0,
                ColorDodge => (b / (1.0 - s)).min(1.0),
                ColorBurn if b == 1.0 => 1.0,
                ColorBurn if s == 0.0 => 0.0,
                ColorBurn => 1.0 - ((1.0 - b) / s).min(1.0),
                HardLight => hard_light(b, s),
                SoftLight if s <= 0.5 => b - (1.0 - 2.0 * s) * b * (1.0 - b),
                SoftLight => {
                    let curve = if b <= 0.25 {
                        ((16.0 * b - 12.0) * b + 4.0) * b
                    } else {
                        b.sqrt()
                    };
                    b + (2.0 * s - 1.0) * (curve - b)
                }
                Difference => (b - s).abs(),
                Exclusion => b + s - 2.0 * b * s,
                Hue | Saturation | Color | Luminosity | PlusLighter => unreachable!(),
            }
        }),
    }
}

fn hard_light(backdrop: f64, source: f64) -> f64 {
    if source <= 0.5 {
        2.0 * source * backdrop
    } else {
        1.0 - 2.0 * (1.0 - source) * (1.0 - backdrop)
    }
}

fn luminance([r, g, b]: [f64; 3]) -> f64 {
    0.3 * r + 0.59 * g + 0.11 * b
}

fn channel_bounds([r, g, b]: [f64; 3]) -> (f64, f64) {
    (r.min(g).min(b), r.max(g).max(b))
}

fn saturation(color: [f64; 3]) -> f64 {
    let (min, max) = channel_bounds(color);
    max - min
}

fn set_saturation(color: [f64; 3], target: f64) -> [f64; 3] {
    let (min, max) = channel_bounds(color);
    if min == max {
        [0.0; 3]
    } else {
        color.map(|channel| (channel - min) * target / (max - min))
    }
}

fn set_luminance(color: [f64; 3], target: f64) -> [f64; 3] {
    let delta = target - luminance(color);
    let mut color = color.map(|channel| channel + delta);
    let (min, max) = channel_bounds(color);
    if min < 0.0 {
        color = color.map(|channel| target + (channel - target) * target / (target - min));
    }
    if max > 1.0 {
        color = color.map(|channel| target + (channel - target) * (1.0 - target) / (max - target));
    }
    color
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_layers_composite_and_preserve_declared_arguments() {
        assert_eq!(
            parse_color("color-layers(red, blue)"),
            Some(Color::rgb(255, 0, 0))
        );
        assert_eq!(
            parse_color("color-layers(normal, rgb(255 0 0 / .5), blue)"),
            Some(Color::rgb(128, 0, 127))
        );
        assert_eq!(
            parse_color("color-layers(multiply, rgb(255 0 0 / .5), blue)"),
            Some(Color::rgb(0, 0, 127))
        );
        assert_eq!(
            parse_color("color-layers(screen, red, color-layers(blue))"),
            Some(Color::rgb(255, 0, 255))
        );
        assert_eq!(parse_color("color-layers(red, invalid)"), None);
        assert_eq!(parse_color("color-layers(plus-lighter, red, blue)"), None);
        let mut doc = crate::load_html("<p id=test style='color:green'>Layered</p>", 320.0);
        let id = doc.get_element_by_id("test").unwrap();
        doc.set_style_property(
            id,
            "background-color",
            "color-layers(normal, currentcolor, blue)",
        );
        assert_eq!(
            doc.get_style_property(id, "background-color").as_deref(),
            Some("color-layers(currentcolor, blue)")
        );
        crate::layout::LayoutEngine::new().layout(&mut doc, 320.0);
        assert_eq!(
            doc.get_node(id).unwrap().style.background.background_color,
            Color::rgb(0, 128, 0)
        );
    }
}
