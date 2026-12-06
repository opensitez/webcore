use super::{CanvasSyntax, Color, CssFilters, FilterOp, Font, FontStyle, FontWeight};

pub(super) fn parse_canvas_color(css: &str) -> Option<Color> {
    crate::css::parse_color(css).map(|c| Color::rgba(c.r, c.g, c.b, c.a))
}

fn parse_canvas_font(css: &str) -> Option<Font> {
    let value = css.trim();
    if value.is_empty() {
        return None;
    }
    let mut style = crate::types::ComputedStyle::default();
    let before = style.font.font_size.clone();
    crate::css::apply_font_shorthand(&mut style, value);
    if style.font.font_family.is_empty() || style.font.font_size == before {
        return None;
    }
    Some(Font {
        family: style.font.font_family.clone(),
        size: style.font.font_size.resolve(16.0, 16.0, 16.0),
        weight: match style.font.font_weight {
            crate::types::FontWeight::Bold => FontWeight::Bold,
            _ => FontWeight::Normal,
        },
        style: match style.font.font_style {
            crate::types::FontStyle::Italic => FontStyle::Italic,
            _ => FontStyle::Normal,
        },
    })
}

fn parse_canvas_filter(css: &str) -> CssFilters {
    use crate::types::FilterOp as BrowserOp;
    let parsed = crate::css::parse_css_filter(css);
    // Canvas filters cannot reference SVG `<filter>` elements here; a chain
    // with a `url()` stays unapplied as a whole.
    if parsed.ops.iter().any(|op| matches!(op, BrowserOp::Url(_))) {
        return CssFilters { ops: Vec::new() };
    }
    CssFilters {
        ops: parsed
            .ops
            .into_iter()
            .filter_map(|op| Some(match op {
                BrowserOp::Blur(v) => FilterOp::Blur(v),
                BrowserOp::Brightness(v) => FilterOp::Brightness(v),
                BrowserOp::Contrast(v) => FilterOp::Contrast(v),
                BrowserOp::Grayscale(v) => FilterOp::Grayscale(v),
                BrowserOp::HueRotate(v) => FilterOp::HueRotate(v),
                BrowserOp::Invert(v) => FilterOp::Invert(v),
                BrowserOp::Opacity(v) => FilterOp::Opacity(v),
                BrowserOp::Saturate(v) => FilterOp::Saturate(v),
                BrowserOp::Sepia(v) => FilterOp::Sepia(v),
                BrowserOp::DropShadow {
                    dx,
                    dy,
                    blur,
                    color,
                } => FilterOp::DropShadow {
                    dx,
                    dy,
                    blur,
                    color: Color::rgba(color.r, color.g, color.b, color.a),
                },
                BrowserOp::Url(_) => return None,
            }))
            .collect(),
    }
}

/// `new CanvasFilter(filters)` (HTML canvas, tentative `CanvasFilter`
/// interface; WPT css-paint-api `paint2d-canvasFilter.tentative`) as the
/// CSS `<filter-value-list>` the context's `filter` takes. Each primitive
/// is its dictionary members as `(name, value)` strings (a sequence joined
/// by commas). Only primitives with an exact CSS filter-function
/// equivalent translate: `gaussianBlur` (an isotropic `stdDeviation` is
/// `blur()`'s radius) and `colorMatrix` of type `hueRotate`/`saturate`
/// (Filter Effects 1 §13.1 defines `hue-rotate()`/`saturate()` as those
/// matrices). Any other primitive or member gives `None`, so a caller
/// reports it unsupported instead of drawing unfiltered.
pub fn canvas_filter_css(primitives: &[Vec<(String, String)>]) -> Option<String> {
    let number = |value: &str| -> Option<f32> {
        let mut parts = value.split(',').map(|part| part.trim().parse::<f32>().ok().filter(|n| n.is_finite()));
        let first = parts.next()??;
        for part in parts { if part? != first { return None; } }
        Some(first)
    };
    let mut out = Vec::with_capacity(primitives.len());
    for members in primitives {
        let get = |key: &str| members.iter().find(|(name, _)| name == key).map(|(_, value)| value.as_str());
        if members.iter().any(|(name, _)| !matches!(name.as_str(), "filter" | "stdDeviation" | "type" | "values")) {
            return None;
        }
        out.push(match (get("filter")?, get("type")) {
            ("gaussianBlur", None) => format!("blur({}px)", number(get("stdDeviation").unwrap_or("0"))?.max(0.0)),
            ("colorMatrix", Some("hueRotate")) => format!("hue-rotate({}deg)", number(get("values").unwrap_or("0"))?),
            ("colorMatrix", Some("saturate")) => format!("saturate({})", number(get("values").unwrap_or("1"))?.max(0.0)),
            _ => return None,
        });
    }
    Some(if out.is_empty() { "none".into() } else { out.join(" ") })
}

#[cfg(test)]
mod canvas_filter_tests {
    fn primitive(members: &[(&str, &str)]) -> Vec<(String, String)> {
        members.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect()
    }

    #[test]
    fn canvas_filter_primitives_translate_to_css_filters() {
        let wpt = [primitive(&[("filter", "gaussianBlur"), ("stdDeviation", "10")]),
            primitive(&[("filter", "colorMatrix"), ("type", "hueRotate"), ("values", "90")])];
        assert_eq!(super::canvas_filter_css(&wpt).as_deref(), Some("blur(10px) hue-rotate(90deg)"));
        let parsed = super::parse_canvas_filter("blur(10px) hue-rotate(90deg)");
        assert_eq!(parsed.ops.len(), 2);
        assert_eq!(super::canvas_filter_css(&[primitive(&[("filter", "gaussianBlur"), ("stdDeviation", "3,3")])]).as_deref(),
            Some("blur(3px)"));
        assert_eq!(super::canvas_filter_css(&[]).as_deref(), Some("none"));
        for unsupported in [primitive(&[("filter", "gaussianBlur"), ("stdDeviation", "3,4")]),
            primitive(&[("filter", "colorMatrix"), ("type", "matrix"), ("values", "1,0,0")]),
            primitive(&[("filter", "turbulence")]),
            primitive(&[("filter", "gaussianBlur"), ("stdDeviation", "2"), ("edgeMode", "wrap")])] {
            assert_eq!(super::canvas_filter_css(&[unsupported.clone()]), None, "{unsupported:?}");
        }
    }
}

pub(crate) fn browser_canvas_syntax() -> CanvasSyntax {
    CanvasSyntax {
        parse_color: parse_canvas_color,
        parse_font: parse_canvas_font,
        parse_filter: parse_canvas_filter,
    }
}
