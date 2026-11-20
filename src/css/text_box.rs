//! css-inline-3 §4 `text-box-trim`, `text-box-edge` and the `text-box`
//! shorthand.
//!
//! `text-box-trim` (not inherited) names the sides of a box whose half-
//! leading is trimmed: a block container's first formatted line (start) and
//! last formatted line (end), or an inline box's content area.
//! `text-box-edge` (inherited) names the font metrics trimmed to. Both are
//! stored on `RareStyle`, so styles without them pay nothing; layout reads
//! them in `layout::text_box_trim`.
//!
//! Grammar and serialization follow WPT `css-inline/text-box-trim/parsing`
//! (`values.js`): a single `cap`/`ex` means `<kw> text`, a single
//! `alphabetic` means `text alphabetic`, and a pair serializes to the single
//! keyword that expands back to it.

use super::syntax::keyword_eq;
use crate::types::ComputedStyle;

/// `text-box-trim` flags.
pub(crate) const TRIM_START: u8 = 1;
pub(crate) const TRIM_END: u8 = 2;

/// One `<text-edge>` keyword.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextEdge {
    #[default]
    Text,
    Cap,
    Ex,
    Ideographic,
    IdeographicInk,
    Alphabetic,
}

impl TextEdge {
    fn parse(token: &str) -> Option<Self> {
        [("text", Self::Text), ("cap", Self::Cap), ("ex", Self::Ex), ("ideographic", Self::Ideographic),
            ("ideographic-ink", Self::IdeographicInk), ("alphabetic", Self::Alphabetic)]
            .into_iter().find_map(|(name, edge)| keyword_eq(token, name).then_some(edge))
    }

    fn as_css_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Cap => "cap",
            Self::Ex => "ex",
            Self::Ideographic => "ideographic",
            Self::IdeographicInk => "ideographic-ink",
            Self::Alphabetic => "alphabetic",
        }
    }

    fn valid_over(self) -> bool { !matches!(self, Self::Alphabetic) }
    fn valid_under(self) -> bool { !matches!(self, Self::Cap | Self::Ex) }
}

/// `text-box-edge: auto | <text-edge>`; `None` is `auto`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct TextBoxEdge(pub Option<(TextEdge, TextEdge)>);

impl TextBoxEdge {
    pub const AUTO: Self = Self(None);

    /// The (over, under) edges layout trims to. `auto` takes the root inline
    /// box's `line-fit-edge`, whose initial `leading` means `text`.
    pub(crate) fn used(self) -> (TextEdge, TextEdge) {
        self.0.unwrap_or((TextEdge::Text, TextEdge::Text))
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        let tokens = super::syntax::split_component_tokens(value.trim());
        Self::from_tokens(&tokens)
    }

    fn from_tokens(tokens: &[&str]) -> Option<Self> {
        match tokens {
            [single] if keyword_eq(single, "auto") => Some(Self::AUTO),
            [single] => {
                let edge = TextEdge::parse(single)?;
                Some(Self(Some(match edge {
                    TextEdge::Cap | TextEdge::Ex => (edge, TextEdge::Text),
                    TextEdge::Alphabetic => (TextEdge::Text, edge),
                    _ => (edge, edge),
                })))
            }
            [over, under] => {
                let (over, under) = (TextEdge::parse(over)?, TextEdge::parse(under)?);
                (over.valid_over() && under.valid_under()).then_some(Self(Some((over, under))))
            }
            _ => None,
        }
    }

    pub(crate) fn as_css(self) -> String {
        let Some((over, under)) = self.0 else { return "auto".to_owned(); };
        let single = match (over, under) {
            (TextEdge::Cap | TextEdge::Ex, TextEdge::Text) => Some(over),
            (TextEdge::Text, TextEdge::Alphabetic) => Some(under),
            _ if over == under => Some(over),
            _ => None,
        };
        match single {
            Some(edge) => edge.as_css_str().to_owned(),
            None => format!("{} {}", over.as_css_str(), under.as_css_str()),
        }
    }
}

/// `text-box-trim: none | trim-start | trim-end | trim-both` as flags.
pub(crate) fn parse_trim(value: &str) -> Option<u8> {
    let value = value.trim();
    [("none", 0), ("trim-start", TRIM_START), ("trim-end", TRIM_END), ("trim-both", TRIM_START | TRIM_END)]
        .into_iter().find_map(|(name, flags)| keyword_eq(value, name).then_some(flags))
}

pub(crate) fn trim_css(flags: u8) -> &'static str {
    match flags & (TRIM_START | TRIM_END) {
        0 => "none",
        TRIM_START => "trim-start",
        TRIM_END => "trim-end",
        _ => "trim-both",
    }
}

/// `text-box: normal | <'text-box-trim'> || <'text-box-edge'>`: an omitted
/// trim is `trim-both` when an edge is given, an omitted edge is `auto`.
pub(crate) fn parse_shorthand(value: &str) -> Option<(u8, TextBoxEdge)> {
    let tokens = super::syntax::split_component_tokens(value.trim());
    match tokens.as_slice() {
        [] => None,
        [single] if keyword_eq(single, "normal") => Some((0, TextBoxEdge::AUTO)),
        _ => {
            if let Some((first, rest)) = tokens.split_first()
                && let Some(trim) = parse_trim(first)
            {
                if rest.is_empty() { return Some((trim, TextBoxEdge::AUTO)); }
                return TextBoxEdge::from_tokens(rest).map(|edge| (trim, edge));
            }
            if let Some((last, rest)) = tokens.split_last()
                && let Some(trim) = parse_trim(last)
            {
                return TextBoxEdge::from_tokens(rest).map(|edge| (trim, edge));
            }
            TextBoxEdge::from_tokens(&tokens).map(|edge| (TRIM_START | TRIM_END, edge))
        }
    }
}

/// The shortest `text-box` that expands to these longhands.
pub(crate) fn shorthand_css_from(trim: u8, edge: TextBoxEdge) -> String {
    let both = trim & (TRIM_START | TRIM_END) == TRIM_START | TRIM_END;
    match (trim, edge.0) {
        (0, None) => "normal".to_owned(),
        (_, None) => trim_css(trim).to_owned(),
        _ if both => edge.as_css(),
        _ => format!("{} {}", trim_css(trim), edge.as_css()),
    }
}

/// The longhands of `text-box`, in canonical order.
pub(crate) const LONGHANDS: &[&str] = &["text-box-trim", "text-box-edge"];

/// Serialize the shorthand from longhand source values (`LONGHANDS` order);
/// empty when they are not representable.
pub(crate) fn shorthand_css(values: &[String]) -> String {
    let [trim, edge] = values else { return String::new(); };
    match (parse_trim(trim), TextBoxEdge::parse(edge)) {
        (Some(trim), Some(edge)) => shorthand_css_from(trim, edge),
        _ => String::new(),
    }
}

/// CSSOM expansion of `text-box` into its two longhands.
pub(crate) fn inline_expansion(value: &str) -> Option<Vec<(&'static str, String)>> {
    if let Some(keyword) = super::css_wide_keyword(value) {
        return Some(LONGHANDS.iter().map(|name| (*name, keyword.to_owned())).collect());
    }
    let (trim, edge) = parse_shorthand(value)?;
    Some(vec![("text-box-trim", trim_css(trim).to_owned()), ("text-box-edge", edge.as_css())])
}

pub(crate) fn apply_trim(s: &mut ComputedStyle, v: &str) {
    if let Some(flags) = parse_trim(v) && s.rare().text_box_trim != flags {
        s.rare_mut().text_box_trim = flags;
    }
}

pub(crate) fn copy_trim(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().text_box_trim != s.rare().text_box_trim {
        d.rare_mut().text_box_trim = s.rare().text_box_trim;
    }
}

pub(crate) fn apply_edge(s: &mut ComputedStyle, v: &str) {
    if let Some(edge) = TextBoxEdge::parse(v) && s.rare().text_box_edge != edge {
        s.rare_mut().text_box_edge = edge;
    }
}

pub(crate) fn copy_edge(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().text_box_edge != s.rare().text_box_edge {
        d.rare_mut().text_box_edge = s.rare().text_box_edge;
    }
}

pub(crate) fn apply_shorthand(s: &mut ComputedStyle, v: &str) {
    if let Some((trim, edge)) = parse_shorthand(v) {
        if s.rare().text_box_trim != trim { s.rare_mut().text_box_trim = trim; }
        if s.rare().text_box_edge != edge { s.rare_mut().text_box_edge = edge; }
    }
}
