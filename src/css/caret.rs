//! css-ui-4 §6.2 insertion caret: `caret-color`, `caret-animation`,
//! `caret-shape` and the `caret` shorthand.
//!
//! All four are inherited. `caret-color: currentcolor` computes to the
//! keyword (css-color-4 §4.4), so a descendant with another `color` paints
//! its caret in its own colour; `TextGroup::caret_current_color` carries the
//! keyword through inheritance and `finalize_current_color` binds it.
//!
//! Chrome 155 implements the three longhands but rejects the shorthand and
//! the two-value `caret-color`; this engine follows the spec and WPT
//! (css-ui/parsing/caret-color-*.html) and accepts both. The second
//! `caret-color` value colours the character a block caret covers.

use super::syntax::keyword_eq;
use crate::types::ComputedStyle;

/// `caret-shape` (css-ui-4 §6.2.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaretShape {
    #[default]
    Auto,
    Bar,
    Block,
    Underscore,
}

impl CaretShape {
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        [("auto", Self::Auto), ("bar", Self::Bar), ("block", Self::Block), ("underscore", Self::Underscore)]
            .into_iter()
            .find_map(|(name, shape)| keyword_eq(value, name).then_some(shape))
    }

    pub fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Bar => "bar",
            Self::Block => "block",
            Self::Underscore => "underscore",
        }
    }
}

/// The longhands of `caret`, in the shorthand's canonical order.
pub(crate) const LONGHANDS: &[&str] = &["caret-color", "caret-animation", "caret-shape"];

/// `caret-animation: auto | manual` — `Some(true)` for `manual`.
pub(crate) fn parse_animation(value: &str) -> Option<bool> {
    let value = value.trim();
    if keyword_eq(value, "auto") { Some(false) } else if keyword_eq(value, "manual") { Some(true) } else { None }
}

/// One `caret-color` component: `auto | <color>`.
fn color_component_valid(value: &str) -> bool {
    let value = value.trim();
    keyword_eq(value, "auto") || keyword_eq(value, "currentcolor") || super::parse_color(value).is_some()
}

/// `caret-color: [auto | <color>] [auto | <color>]?` (css-ui-4 §6.2.1):
/// the caret colour, then the colour of the character a block caret
/// covers. Returns the two components' source text.
pub(crate) fn split_color(value: &str) -> Option<(&str, Option<&str>)> {
    let tokens = super::syntax::split_component_tokens(value.trim());
    match tokens.as_slice() {
        [first] if color_component_valid(first) => Some((first, None)),
        [first, second] if color_component_valid(first) && color_component_valid(second) => {
            Some((first, Some(second)))
        }
        _ => None,
    }
}

pub(crate) fn color_valid(value: &str) -> bool {
    split_color(value).is_some()
}

/// The canonical source text of a `caret-color` value: a trailing `auto`
/// second component is the default, so it is dropped (WPT
/// css-ui/parsing/caret-color-computed.html serializes `red auto` as `red`).
fn normalized_color(first: &str, second: Option<&str>) -> String {
    match second {
        Some(second) if !keyword_eq(second.trim(), "auto") => format!("{} {}", first.trim(), second.trim()),
        _ => first.trim().to_owned(),
    }
}

/// One parsed `caret` shorthand: each component as its longhand source text.
#[derive(Debug, PartialEq)]
pub(crate) struct CaretShorthand {
    pub color: String,
    pub animation: &'static str,
    pub shape: CaretShape,
}

/// `caret: <'caret-color'> || <'caret-animation'> || <'caret-shape'>`.
///
/// `auto` is valid for every component and `caret-color` takes one or two
/// adjacent tokens, so the tokens are matched by backtracking: any
/// assignment that consumes every token, each component at most once, is a
/// match (CSS Values 4 §2.2 `||`).
pub(crate) fn parse_shorthand(value: &str) -> Option<CaretShorthand> {
    let tokens = super::syntax::split_component_tokens(value.trim());
    if tokens.is_empty() || tokens.len() > 4 {
        return None;
    }
    #[derive(Clone, Copy, Default)]
    struct Parts<'a> {
        color: Option<(&'a str, Option<&'a str>)>,
        animation: Option<&'static str>,
        shape: Option<CaretShape>,
    }
    fn walk<'a>(tokens: &[&'a str], parts: Parts<'a>) -> Option<Parts<'a>> {
        let Some((&token, rest)) = tokens.split_first() else { return Some(parts); };
        if parts.color.is_none() && color_component_valid(token) {
            if let Some((&next, after)) = rest.split_first() {
                if color_component_valid(next) {
                    if let Some(done) = walk(after, Parts { color: Some((token, Some(next))), ..parts }) {
                        return Some(done);
                    }
                }
            }
            if let Some(done) = walk(rest, Parts { color: Some((token, None)), ..parts }) {
                return Some(done);
            }
        }
        if parts.animation.is_none() {
            if let Some(manual) = parse_animation(token) {
                let animation = if manual { "manual" } else { "auto" };
                if let Some(done) = walk(rest, Parts { animation: Some(animation), ..parts }) {
                    return Some(done);
                }
            }
        }
        if parts.shape.is_none() {
            if let Some(shape) = CaretShape::parse(token) {
                return walk(rest, Parts { shape: Some(shape), ..parts });
            }
        }
        None
    }
    let parts = walk(&tokens, Parts::default())?;
    Some(CaretShorthand {
        color: parts.color.map_or_else(|| "auto".to_owned(), |(first, second)| normalized_color(first, second)),
        animation: parts.animation.unwrap_or("auto"),
        shape: parts.shape.unwrap_or_default(),
    })
}

/// Serialize the shorthand from its longhand values (`LONGHANDS` order),
/// omitting components at their initial value.
pub(crate) fn shorthand_css(values: &[String]) -> String {
    let [color, animation, shape] = values else { return String::new(); };
    let color = split_color(color).map_or_else(|| color.trim().to_owned(), |(a, b)| normalized_color(a, b));
    let parts = [&color, animation, shape]
        .into_iter()
        .filter(|value| !keyword_eq(value.trim(), "auto"))
        .map(|value| value.trim().to_owned())
        .collect::<Vec<_>>();
    if parts.is_empty() { "auto".to_owned() } else { parts.join(" ") }
}

/// CSSOM expansion of `caret` into its three longhands.
pub(crate) fn inline_expansion(value: &str) -> Option<Vec<(&'static str, String)>> {
    if let Some(keyword) = super::css_wide_keyword(value) {
        return Some(LONGHANDS.iter().map(|name| (*name, keyword.to_owned())).collect());
    }
    let parsed = parse_shorthand(value)?;
    Some(vec![
        ("caret-color", parsed.color),
        ("caret-animation", parsed.animation.to_owned()),
        ("caret-shape", parsed.shape.as_css_str().to_owned()),
    ])
}

/// One computed `caret-color` component: `None` for `auto`, plus whether it
/// is `currentcolor` (bound to `color` by `finalize_current_color`).
fn computed_component(s: &ComputedStyle, v: &str) -> Option<(Option<crate::types::Color>, bool)> {
    let v = v.trim();
    if keyword_eq(v, "auto") {
        Some((None, false))
    } else if keyword_eq(v, "currentcolor") {
        Some((Some(s.text.color), true))
    } else {
        super::parse_color(v).map(|color| (Some(color), false))
    }
}

pub(crate) fn apply_color(s: &mut ComputedStyle, v: &str) {
    let Some((first, second)) = split_color(v) else { return; };
    let Some((color, current)) = computed_component(s, first) else { return; };
    let Some((glyph, glyph_current)) = second.map_or(Some((None, false)), |second| computed_component(s, second)) else {
        return;
    };
    if s.text.caret_color != color || s.text.caret_current_color != current
        || s.text.caret_text_color != glyph || s.text.caret_text_current_color != glyph_current
    {
        let text = &mut s.text;
        text.caret_color = color;
        text.caret_current_color = current;
        text.caret_text_color = glyph;
        text.caret_text_current_color = glyph_current;
    }
}

pub(crate) fn copy_color(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.text.caret_color != s.text.caret_color || d.text.caret_current_color != s.text.caret_current_color
        || d.text.caret_text_color != s.text.caret_text_color
        || d.text.caret_text_current_color != s.text.caret_text_current_color
    {
        let text = &mut d.text;
        text.caret_color = s.text.caret_color;
        text.caret_current_color = s.text.caret_current_color;
        text.caret_text_color = s.text.caret_text_color;
        text.caret_text_current_color = s.text.caret_text_current_color;
    }
}

pub(crate) fn apply_shape(s: &mut ComputedStyle, v: &str) {
    if let Some(shape) = CaretShape::parse(v) {
        crate::set_if_changed!(s.text.caret_shape, shape);
    }
}

pub(crate) fn copy_shape(d: &mut ComputedStyle, s: &ComputedStyle) {
    crate::set_if_changed!(d.text.caret_shape, s.text.caret_shape);
}

pub(crate) fn apply_animation(s: &mut ComputedStyle, v: &str) {
    if let Some(manual) = parse_animation(v) {
        crate::set_if_changed!(s.text.caret_animation_manual, manual);
    }
}

pub(crate) fn copy_animation(d: &mut ComputedStyle, s: &ComputedStyle) {
    crate::set_if_changed!(d.text.caret_animation_manual, s.text.caret_animation_manual);
}

pub(crate) fn apply_shorthand(s: &mut ComputedStyle, v: &str) {
    let Some(parsed) = parse_shorthand(v) else { return; };
    apply_color(s, &parsed.color);
    apply_animation(s, parsed.animation);
    crate::set_if_changed!(s.text.caret_shape, parsed.shape);
}

/// The caret paint a computed style asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CaretPaint {
    pub color: crate::types::Color,
    pub shape: CaretShape,
    /// `caret-color: auto`: a block caret is drawn translucent so the
    /// covered character stays legible (Chrome draws it at 50% alpha).
    pub auto_color: bool,
    /// The second `caret-color` value: the colour of the character a block
    /// caret covers (`None` keeps its own text colour).
    pub glyph_color: Option<crate::types::Color>,
}

pub(crate) fn caret_paint(style: &ComputedStyle) -> CaretPaint {
    CaretPaint {
        color: style.text.caret_color.unwrap_or(style.text.color),
        shape: style.text.caret_shape,
        // WPT css-ui/caret-color-block-shape-text-color-004: `auto <color>`
        // paints an opaque currentColor block under the second colour.
        auto_color: style.text.caret_color.is_none() && style.text.caret_text_color.is_none(),
        glyph_color: style.text.caret_text_color,
    }
}

impl crate::types::Document {
    /// css-ui-4 §6.2.2: `caret-animation: manual` turns off the UA's caret
    /// blinking for the caret's element (the text caret's layout owner, or
    /// the focused text control).
    pub fn caret_blinks(&self) -> bool {
        let owner = self.editor.caret_info()
            .and_then(|(id, local)| crate::layout::hit_test::caret_layout_owner(&self.root, id, local))
            .map(|(owner, _)| owner)
            .or_else(|| self.get_node(self.focused_box));
        !owner.is_some_and(|node| node.style.text.caret_animation_manual)
    }

    /// Advance the caret blink if it blinks, else keep it shown. Returns
    /// whether the caret's visibility changed.
    pub fn caret_blink_update(&mut self) -> bool {
        if self.caret_blinks() {
            return self.editor.blink_update();
        }
        self.editor.last_blink = std::time::Instant::now();
        !std::mem::replace(&mut self.editor.caret_visible, true)
    }
}

/// The byte offset just after the grapheme starting at `offset`, if any.
pub(crate) fn next_grapheme_end(text: &str, offset: usize) -> Option<usize> {
    use unicode_segmentation::UnicodeSegmentation;
    let rest = text.get(offset..)?;
    rest.graphemes(true).next().map(|grapheme| offset + grapheme.len())
}

/// `next_grapheme_end` in character indices.
pub(crate) fn next_grapheme_char_index(text: &str, char_index: usize) -> Option<usize> {
    let offset = text.char_indices().nth(char_index).map(|(offset, _)| offset)?;
    let end = next_grapheme_end(text, offset)?;
    Some(char_index + text[offset..end].chars().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret_shorthand_assigns_auto_to_the_remaining_components() {
        let parts = |v: &str| parse_shorthand(v).map(|p| (p.color, p.animation, p.shape));
        assert_eq!(parts("auto auto manual"), Some(("auto".into(), "manual", CaretShape::Auto)));
        assert_eq!(parts("BLOCK red"), Some(("red".into(), "auto", CaretShape::Block)));
        // `caret-color` takes one or two adjacent components.
        assert_eq!(parts("red blue"), Some(("red blue".into(), "auto", CaretShape::Auto)));
        assert_eq!(parts("red auto bar"), Some(("red".into(), "auto", CaretShape::Bar)));
        assert_eq!(parts("auto manual red"), Some(("red".into(), "manual", CaretShape::Auto)));
        assert!(parse_shorthand("auto auto auto").is_some());
        assert!(parse_shorthand("auto auto auto auto").is_some());
        assert!(parse_shorthand("auto auto auto auto auto").is_none());
        assert!(parse_shorthand("red bar blue").is_none(), "split colour components");
        assert!(parse_shorthand("red blue green").is_none());
        assert!(parse_shorthand("bar block").is_none());
        assert!(parse_shorthand("manual manual").is_none());
        assert!(parse_shorthand("red bar manual auto").is_none());
        assert!(parse_shorthand("").is_none());
        assert!(parse_shorthand("bogus").is_none());
    }

    #[test]
    fn caret_color_accepts_one_or_two_components() {
        // WPT css-ui/parsing/caret-color-valid.html and -invalid.html.
        for valid in ["auto", "transparent", "auto auto", "auto rgba(10, 20, 30, 0.4)",
            "rgba(10, 20, 30, 0.4) auto", "currentcolor currentcolor", "currentcolor auto"]
        {
            assert!(color_valid(valid), "{valid}");
        }
        for invalid in ["none", "invert", "50%", "red green blue", "red, green", "red none",
            "auto auto auto", "red /", "auto !"]
        {
            assert!(!color_valid(invalid), "{invalid}");
        }
    }

    #[test]
    fn next_grapheme_spans_combining_marks() {
        assert_eq!(next_grapheme_char_index("ae\u{301}b", 1), Some(3));
        assert_eq!(next_grapheme_char_index("ab", 2), None);
        assert_eq!(next_grapheme_end("e\u{301}x", 0), Some(3));
    }

    #[test]
    fn caret_shorthand_serializes_non_initial_components() {
        let values = |v: [&str; 3]| v.map(str::to_owned).to_vec();
        assert_eq!(shorthand_css(&values(["auto", "auto", "auto"])), "auto");
        assert_eq!(shorthand_css(&values(["red", "auto", "block"])), "red block");
        assert_eq!(shorthand_css(&values(["auto", "manual", "auto"])), "manual");
        assert_eq!(shorthand_css(&values(["auto auto", "auto", "auto"])), "auto");
        assert_eq!(shorthand_css(&values(["red blue", "auto", "auto"])), "red blue");
    }
}
