//! Presentational attributes (`width`, `bgcolor`, `align`) as styles.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::types::*;

// ─── Apply presentational attributes ───────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum HtmlDimension {
    Length(f32),
    Percentage(f32),
}

impl HtmlDimension {
    pub(crate) fn css_length(self) -> CssLength {
        match self {
            Self::Length(value) => CssLength::Px(value),
            Self::Percentage(value) => CssLength::Percent(value),
        }
    }
}

/// HTML's dimension-value algorithm differs from CSS numbers: digit prefix,
/// optional fraction, then an immediately adjacent percent sign.
pub(crate) fn parse_html_dimension(value: &str) -> Option<HtmlDimension> {
    let bytes = value.as_bytes();
    let mut index = 0;
    while bytes.get(index).is_some_and(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 12)) {
        index += 1;
    }
    if !bytes.get(index).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let mut number = 0.0f64;
    while let Some(byte) = bytes.get(index).filter(|byte| byte.is_ascii_digit()) {
        number = number * 10.0 + (byte - b'0') as f64;
        index += 1;
    }
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let mut divisor = 10.0f64;
        while let Some(byte) = bytes.get(index).filter(|byte| byte.is_ascii_digit()) {
            number += (byte - b'0') as f64 / divisor;
            divisor *= 10.0;
            index += 1;
        }
    }
    let number = number.min(f32::MAX as f64) as f32;
    Some(if bytes.get(index) == Some(&b'%') {
        HtmlDimension::Percentage(number)
    } else {
        HtmlDimension::Length(number)
    })
}

pub(crate) fn uses_replaced_dimension_hints(node: &WebCore) -> bool {
    matches!(node.tag.as_str(), "img" | "video" | "embed" | "iframe" | "object")
        || node.tag == "input" && node.attributes.get("type")
            .is_some_and(|kind| kind.eq_ignore_ascii_case("image"))
}

#[derive(Default)]
struct ReplacedDimensionHints {
    width: Option<CssLength>,
    height: Option<CssLength>,
    ratio: Option<(f32, f32)>,
}

impl ReplacedDimensionHints {
    fn apply(self, style: &mut ComputedStyle) {
        if let Some(width) = self.width { style.box_.width = width; }
        if let Some(height) = self.height { style.box_.height = height; }
        if let Some(ratio) = self.ratio {
            crate::css::property_defs::set_aspect_ratio(style, true, Some(ratio));
        }
    }
}

fn replaced_dimension_hints(node: &WebCore) -> ReplacedDimensionHints {
    if node.tag == "canvas" {
        if let Some((width, height)) = node.attributes.get("width")
            .and_then(|value| crate::html::forms::parse_non_negative_integer(value))
            .zip(node.attributes.get("height")
                .and_then(|value| crate::html::forms::parse_non_negative_integer(value)))
        {
            return ReplacedDimensionHints { ratio: Some((width as f32, height as f32)), ..Default::default() };
        }
        return ReplacedDimensionHints::default();
    }
    if !uses_replaced_dimension_hints(node) {
        return ReplacedDimensionHints::default();
    }
    let (width, height) = if node.tag == "img" && let Some(source) = &node.selected_source_dimensions {
        (source.width.clone(), source.height.clone())
    } else {
        let dimension = |name| node.attributes.get(name)
            .and_then(|value| parse_html_dimension(value)).map(HtmlDimension::css_length);
        (dimension("width"), dimension("height"))
    };
    let mut hints = ReplacedDimensionHints { width, height, ratio: None };
    if (matches!(node.tag.as_str(), "img" | "video") || node.tag == "input")
        && let (Some(CssLength::Px(width)), Some(CssLength::Px(height))) = (&hints.width, &hints.height)
    {
        hints.ratio = Some((*width, *height));
    }
    hints
}

pub(crate) fn apply_replaced_dimension_hints(style: &mut ComputedStyle, node: &WebCore) {
    replaced_dimension_hints(node).apply(style);
}

/// HTML rendering §15.3.3 (The page): the body element's margins. Each
/// side takes the first present source: `marginheight` (top and bottom) or
/// `marginwidth` (left and right), then `topmargin`/`bottommargin`/
/// `leftmargin`/`rightmargin`, then the container frame's `marginheight`/
/// `marginwidth` (`frame`, `[width, height]`), each mapped to pixels by the
/// rules for parsing non-negative integers.
pub(crate) fn apply_body_margin_hints(style: &mut ComputedStyle, body: &WebCore, frame: Option<[Option<u32>; 2]>) {
    for (property, shared, own, axis) in [("margin-top", "marginheight", "topmargin", 1),
        ("margin-right", "marginwidth", "rightmargin", 0), ("margin-bottom", "marginheight", "bottommargin", 1),
        ("margin-left", "marginwidth", "leftmargin", 0)] {
        let value = match body.attributes.get(shared).or_else(|| body.attributes.get(own)) {
            Some(value) => crate::html::forms::parse_non_negative_integer(value),
            None => frame.and_then(|frame| frame[axis]),
        };
        if let Some(pixels) = value { apply_property(style, property, &format!("{pixels}px")); }
    }
}

/// A frame element's `[marginwidth, marginheight]` for its child document
/// ([`apply_body_margin_hints`]); `None` when it has neither.
pub(crate) fn container_frame_margins(frame: &WebCore) -> Option<[Option<u32>; 2]> {
    let parse = |name| frame.attributes.get(name).and_then(|value| crate::html::forms::parse_non_negative_integer(value));
    (frame.attributes.contains_key("marginwidth") || frame.attributes.contains_key("marginheight"))
        .then(|| [parse("marginwidth"), parse("marginheight")])
}

pub(crate) fn apply_replaced_dimension_attributes(node: &mut WebCore) {
    let hints = replaced_dimension_hints(node);
    if hints.width.is_some() || hints.height.is_some() || hints.ratio.is_some() {
        hints.apply(std::sync::Arc::make_mut(&mut node.style));
    }
}

/// SVG 2 §8.2/§6.6: an `<svg>`'s `width`/`height` attributes are presentation
/// attributes for the CSS properties, so any non-negative CSS
/// `<length-percentage>` applies (`1em`, `5vw`, `calc(1em + 4px)`), a bare
/// number as px. The HTML integer rules read `1em` as 1 (or nothing), and
/// the em-sized icons of react.dev filled the whole line (Chrome 157: 16px).
/// Validated by the `width` property's own parser (`parse_sizing_length`):
/// `auto`, sizing keywords, negatives and garbage give `None`, and the
/// attribute is ignored, as in Chrome. Only the `<svg>` element reaches
/// here, whose box is a CSS box (an `svg` in HTML / the outer `svg`); inner
/// SVG geometry stays with the SVG renderer.
pub(crate) fn svg_dimension_hint(tag: &str, clean: &str) -> Option<String> {
    if !tag.eq_ignore_ascii_case("svg") { return None; }
    svg_dimension_value(clean)
}

pub(crate) fn svg_dimension_value(clean: &str) -> Option<String> {
    use crate::types::CssLength as L;
    let number = clean.strip_suffix("px").unwrap_or(clean).trim();
    let value = match number.parse::<f32>() {
        Ok(n) if n.is_finite() => format!("{n}px"),
        _ => clean.to_owned(),
    };
    match crate::css::value_parse::parse_sizing_length(crate::css::properties::PropertyId::Width, &value)? {
        L::Auto | L::None | L::Content | L::MinContent | L::MaxContent | L::FitContent | L::Stretch
            | L::FitContentArg(_) | L::Anchor(_) | L::CalcSize(_) => None,
        _ => Some(value),
    }
}

/// HTML §15.4.3: canvas `width`/`height` set its natural size and ratio
/// (above), not the dimension properties.
pub(crate) fn supports_dimension_presentational_hint(tag: &str, attr: &str) -> bool {
    let tag = tag.to_ascii_lowercase();
    let attr = attr.to_ascii_lowercase();
    match attr.as_str() {
        "width" => matches!(
            tag.as_str(),
            "embed"
                | "iframe"
                | "img"
                | "object"
                | "svg"
                | "table"
                | "td"
                | "th"
                | "col"
                | "colgroup"
                | "video"
        ),
        "height" => matches!(
            tag.as_str(),
            "embed"
                | "iframe"
                | "img"
                | "object"
                | "svg"
                | "table"
                | "td"
                | "th"
                | "tr"
                | "video"
        ),
        _ => false,
    }
}

pub(crate) fn presentational_align_property(node: &WebCore, value: &str) -> Option<(&'static str, &'static str)> {
    let value = value.trim().to_ascii_lowercase();
    if node.tag == "input" && !node.attributes.get("type").is_some_and(|kind| kind.eq_ignore_ascii_case("image")) {
        return None;
    }
    if matches!(node.tag.as_str(), "img" | "input" | "embed" | "object" | "iframe") {
        return match value.as_str() {
            "left" => Some(("float", "left")),
            "right" => Some(("float", "right")),
            "top" => Some(("vertical-align", "top")),
            "middle" | "center" => Some(("vertical-align", "middle")),
            "bottom" => Some(("vertical-align", "bottom")),
            "baseline" => Some(("vertical-align", "baseline")),
            "texttop" => Some(("vertical-align", "text-top")),
            "absmiddle" | "abscenter" => Some(("vertical-align", "middle")),
            _ => None,
        };
    }
    if node.tag == "table" {
        // HTML rendering §15.3.3: a table's `align` places the box rather
        // than aligning its text (Chrome 154 agrees).
        return match value.as_str() {
            "left" => Some(("float", "left")),
            "right" => Some(("float", "right")),
            "center" => Some(("margin-inline", "auto")),
            _ => None,
        };
    }
    // HTML §15.3.3: on div, caption, thead/tbody/tfoot, tr, td and th the
    // attribute also aligns block-level descendants ("align descendants"),
    // expressed as the legacy `-webkit-*` keywords that layout::block reads
    // (Chrome maps them the same way); elsewhere it only aligns text.
    let descendants = matches!(node.tag.as_str(),
        "div" | "caption" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th");
    match (value.as_str(), descendants) {
        ("left", true) => Some(("text-align", "-webkit-left")),
        ("right", true) => Some(("text-align", "-webkit-right")),
        ("center" | "middle", true) => Some(("text-align", "-webkit-center")),
        ("left", false) => Some(("text-align", "left")),
        ("right", false) => Some(("text-align", "right")),
        ("center", false) => Some(("text-align", "center")),
        ("justify", _) => Some(("text-align", "justify")),
        _ => None,
    }
}

pub(crate) fn apply_presentational_attrs(node: &mut WebCore) {
    let attrs = node.attributes.clone();
    let tag = node.tag.clone();
    apply_replaced_dimension_attributes(node);

    // Translate body `text` attribute to `color` attribute so the cascade picks it up
    if tag == "body" {
        if let Some(text_color) = attrs.get("text") {
            let text_color = text_color.clone();
            if !node.attributes.contains_key("color") {
                node.attributes.insert("color", text_color);
            }
        }
    }

    // Sorted, because `attrs` is a HashMap and two presentational attributes on
    // one element can map to the SAME property — `bgcolor` and
    // `background-color` both set the background, `size` and `width` both size
    // an `<input>`. Applied in hash order, which element won was decided by the
    // process's hash seed, the same way declaration blocks were before
    // `css::Declarations`. Sorting is not the spec's order, but it is an order:
    // the same document renders the same way twice.
    let mut ordered_attrs: Vec<(&String, &String)> = attrs.iter().collect();
    ordered_attrs.sort_by(|a, b| a.0.cmp(b.0));
    for (attr, val) in ordered_attrs {
        match attr.as_str() {
            "align" => {
                if let Some((property, value)) = presentational_align_property(node, val) {
                    apply_property(std::sync::Arc::make_mut(&mut node.style), property, value);
                }
            }
            "valign" => match val.as_str() {
                "top" => apply_property(
                    std::sync::Arc::make_mut(&mut node.style),
                    "vertical-align",
                    "top",
                ),
                "middle" => apply_property(
                    std::sync::Arc::make_mut(&mut node.style),
                    "vertical-align",
                    "middle",
                ),
                "bottom" => apply_property(
                    std::sync::Arc::make_mut(&mut node.style),
                    "vertical-align",
                    "bottom",
                ),
                _ => {}
            },
            "bgcolor" | "background-color" => {
                apply_property(
                    std::sync::Arc::make_mut(&mut node.style),
                    "background-color",
                    val,
                );
            }
            "color" => {
                apply_property(std::sync::Arc::make_mut(&mut node.style), "color", val);
            }
            "text" if tag == "body" => {
                // handled above by translating to `color` attribute
            }
            "width" if supports_dimension_presentational_hint(&tag, "width") && !uses_replaced_dimension_hints(node) => {
                let clean = val.trim().trim_end_matches(';').trim();
                if let Some(value) = svg_dimension_hint(&tag, clean) {
                    apply_property(std::sync::Arc::make_mut(&mut node.style), "width", &value);
                } else if clean.ends_with('%') {
                    apply_property(std::sync::Arc::make_mut(&mut node.style), "width", clean);
                } else {
                    let num = clean.strip_suffix("px").unwrap_or(clean).trim();
                    if let Some(n) = crate::html::forms::parse_non_negative_integer(num) {
                        apply_property(
                            std::sync::Arc::make_mut(&mut node.style),
                            "width",
                            &format!("{}px", n),
                        );
                    }
                }
            }
            "height" if supports_dimension_presentational_hint(&tag, "height") && !uses_replaced_dimension_hints(node) => {
                let clean = val.trim().trim_end_matches(';').trim();
                if let Some(value) = svg_dimension_hint(&tag, clean) {
                    apply_property(std::sync::Arc::make_mut(&mut node.style), "height", &value);
                } else if clean.ends_with('%') {
                    apply_property(std::sync::Arc::make_mut(&mut node.style), "height", clean);
                } else {
                    let num = clean.strip_suffix("px").unwrap_or(clean).trim();
                    if let Some(n) = crate::html::forms::parse_non_negative_integer(num) {
                        apply_property(
                            std::sync::Arc::make_mut(&mut node.style),
                            "height",
                            &format!("{}px", n),
                        );
                    }
                }
            }
            "border" if tag == "table" => {
                if val == "0" {
                    apply_property(
                        std::sync::Arc::make_mut(&mut node.style),
                        "border",
                        "0px solid transparent",
                    );
                } else if let Ok(n) = val.parse::<f32>() {
                    if n > 0.0 {
                        apply_property(
                            std::sync::Arc::make_mut(&mut node.style),
                            "border",
                            &format!("{}px outset", n),
                        );
                    }
                }
            }
            // FONT legacy attributes
            "face" if tag == "font" => {
                apply_property(
                    std::sync::Arc::make_mut(&mut node.style),
                    "font-family",
                    val,
                );
            }
            "size" if tag == "input" => {}
            "rows" | "cols" if tag == "textarea" => {}
            "size" if tag == "font" => {
                // HTML font size 1-7 → approximate px sizes
                let px: f32 = match val.trim() {
                    "1" => 10.0,
                    "2" => 13.0,
                    "3" => 16.0,
                    "4" => 18.0,
                    "5" => 24.0,
                    "6" => 32.0,
                    "7" => 48.0,
                    _ => 16.0,
                };
                apply_property(
                    std::sync::Arc::make_mut(&mut node.style),
                    "font-size",
                    &format!("{}px", px),
                );
            }
            // TABLE legacy attributes
            "cellpadding" if tag == "table" => {
                apply_property(
                    std::sync::Arc::make_mut(&mut node.style),
                    "cellpadding",
                    val,
                );
            }
            "cellspacing" if tag == "table" => {
                apply_property(
                    std::sync::Arc::make_mut(&mut node.style),
                    "cellspacing",
                    val,
                );
            }
            // COL attributes
            "span" if tag == "col" => {
                // Stored in attributes; layout reads it directly
            }
            _ => {}
        }
    }

    // Inline style
    if let Some(style_val) = attrs.get("style") {
        let style_val = style_val.clone();
        apply_inline_style(node, &style_val);
    }

    // dir attribute
    if let Some(dir) = attrs.get("dir") {
        match dir.to_ascii_lowercase().as_str() {
            "rtl" => apply_property(
                std::sync::Arc::make_mut(&mut node.style),
                "direction",
                "rtl",
            ),
            "ltr" => apply_property(
                std::sync::Arc::make_mut(&mut node.style),
                "direction",
                "ltr",
            ),
            "auto" => {
                match crate::layout::text::html_auto_direction(node) {
                    Direction::RTL => apply_property(
                        std::sync::Arc::make_mut(&mut node.style),
                        "direction",
                        "rtl",
                    ),
                    Direction::LTR => apply_property(
                        std::sync::Arc::make_mut(&mut node.style),
                        "direction",
                        "ltr",
                    ),
                }
            }
            _ => {}
        }
    }
    if tag == "bdi" && !attrs.get("dir").is_some_and(|dir| {
        dir.eq_ignore_ascii_case("ltr") || dir.eq_ignore_ascii_case("rtl") || dir.eq_ignore_ascii_case("auto")
    }) {
        let dir = crate::layout::text::html_auto_direction(node);
        apply_property(
            std::sync::Arc::make_mut(&mut node.style),
            "direction",
            if dir == Direction::RTL { "rtl" } else { "ltr" },
        );
    }
    if crate::css::matching::default_ltr_telephone(&tag, &attrs) {
        apply_property(std::sync::Arc::make_mut(&mut node.style), "direction", "ltr");
    }
}


fn apply_inline_style(node: &mut WebCore, css: &str) {
    for decl in css.split(';') {
        let decl = decl.trim();
        if decl.is_empty() {
            continue;
        }
        if let Some(colon) = decl.find(':') {
            let prop = decl[..colon].trim();
            let val = decl[colon + 1..].trim();
            if !prop.is_empty() && !val.is_empty() {
                let normalized = normalize_css_value(val);
                apply_property(std::sync::Arc::make_mut(&mut node.style), prop, &normalized);
            }
        }
    }
}

/// Convert pt units to px (1pt = 4/3 px at 96dpi), since the CSS parser
/// doesn't handle `pt` directly.
fn normalize_css_value(v: &str) -> String {
    if v.ends_with("pt") {
        if let Ok(n) = v[..v.len() - 2].trim().parse::<f32>() {
            return format!("{}px", n * 4.0 / 3.0);
        }
    }
    v.to_string()
}

/// Normalize a CSS text block, converting pt to px so the CSS parser handles it.
pub(crate) fn normalize_css_text(css: &str) -> String {
    if !css.contains("pt") {
        return css.to_string();
    }
    let mut out = String::with_capacity(css.len());
    let mut last_copied = 0;
    let bytes = css.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit()
            || (bytes[i] == b'.' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit())
        {
            let start = i;
            if bytes[i] == b'.' {
                i += 1;
            }
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if i + 1 < bytes.len() && bytes[i] == b'p' && bytes[i + 1] == b't' {
                let after = i + 2;
                let boundary = after >= bytes.len()
                    || (!bytes[after].is_ascii_alphanumeric() && bytes[after] != b'_');
                if boundary {
                    if let Ok(n) = css[start..i].parse::<f32>() {
                        out.push_str(&css[last_copied..start]);
                        let px = n * 4.0 / 3.0;
                        out.push_str(&format!("{:.4}px", px));
                        i += 2; // skip "pt"
                        last_copied = i;
                        continue;
                    }
                }
            }
        } else {
            i += 1;
        }
    }
    out.push_str(&css[last_copied..]);
    out
}
