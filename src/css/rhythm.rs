//! css-rhythm-1 §2 block step sizing: `block-step-size`, `block-step-insert`,
//! `block-step-align`, `block-step-round` and the `block-step` shorthand.
//!
//! ED (2026-10-08) §2.1: "When the step unit is set to a positive <length>,
//! the box's outer height is rounded (see block-step-round) to the closest
//! multiple of the unit." "Values other than none cause the box to establish
//! an independent formatting context." "In situations where margins
//! collapse, only the box's own margin is considered in calculating its
//! outer size." All four longhands apply to block-level boxes and are not
//! inherited. The values live on `RareStyle` (`block_step_size`, and the
//! three keywords packed in `block_step`), so styles without them pay
//! nothing; layout applies them in `layout::block_step`.

use super::syntax::keyword_eq;
use crate::types::{ComputedStyle, CssLength};

/// `block-step-insert` (bits 0-1 of the packed byte).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Insert { MarginBox, PaddingBox, ContentBox }
/// `block-step-align` (bits 2-3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Align { Auto, Center, Start, End }
/// `block-step-round` (bits 4-5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Round { Up, Down, Nearest }

const INSERTS: [(&str, Insert); 3] =
    [("margin-box", Insert::MarginBox), ("padding-box", Insert::PaddingBox), ("content-box", Insert::ContentBox)];
const ALIGNS: [(&str, Align); 4] =
    [("auto", Align::Auto), ("center", Align::Center), ("start", Align::Start), ("end", Align::End)];
const ROUNDS: [(&str, Round); 3] = [("up", Round::Up), ("down", Round::Down), ("nearest", Round::Nearest)];

fn find<T: Copy>(table: &[(&'static str, T)], value: &str) -> Option<T> {
    let value = value.trim();
    table.iter().find_map(|(name, item)| keyword_eq(value, name).then_some(*item))
}

fn name_of<T: Copy + PartialEq>(table: &[(&'static str, T)], item: T) -> &'static str {
    table.iter().find_map(|(name, candidate)| (*candidate == item).then_some(*name)).unwrap_or("")
}

/// The three keyword longhands, packed in one byte (0 = all initial).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct BlockStepKeywords(pub u8);

impl BlockStepKeywords {
    pub(crate) fn insert(self) -> Insert { [Insert::MarginBox, Insert::PaddingBox, Insert::ContentBox][(self.0 & 3).min(2) as usize] }
    pub(crate) fn align(self) -> Align { [Align::Auto, Align::Center, Align::Start, Align::End][(self.0 >> 2 & 3) as usize] }
    pub(crate) fn round(self) -> Round { [Round::Up, Round::Down, Round::Nearest][(self.0 >> 4 & 3).min(2) as usize] }
    fn with_insert(self, insert: Insert) -> Self { Self(self.0 & !3 | insert as u8) }
    fn with_align(self, align: Align) -> Self { Self(self.0 & !(3 << 2) | (align as u8) << 2) }
    fn with_round(self, round: Round) -> Self { Self(self.0 & !(3 << 4) | (round as u8) << 4) }
}

/// `none | <length [0,∞]>`: `Some(None)` is `none`.
pub(crate) fn parse_size(value: &str) -> Option<Option<CssLength>> {
    let value = value.trim();
    if keyword_eq(value, "none") { return Some(None); }
    super::supports::length(value, false, false).then(|| Some(super::value_parse::parse_length(value)))
}

pub(crate) fn parse_insert(value: &str) -> Option<Insert> { find(&INSERTS, value) }
pub(crate) fn parse_align(value: &str) -> Option<Align> { find(&ALIGNS, value) }
pub(crate) fn parse_round(value: &str) -> Option<Round> { find(&ROUNDS, value) }
pub(crate) fn insert_css(insert: Insert) -> &'static str { name_of(&INSERTS, insert) }
pub(crate) fn align_css(align: Align) -> &'static str { name_of(&ALIGNS, align) }
pub(crate) fn round_css(round: Round) -> &'static str { name_of(&ROUNDS, round) }

/// `block-step: <'block-step-size'> || <'block-step-insert'> ||
/// <'block-step-align'> || <'block-step-round'>`; omitted longhands take
/// their initial values (§2.5). Each component at most once.
pub(crate) fn parse_shorthand(value: &str) -> Option<(Option<CssLength>, BlockStepKeywords)> {
    let tokens = super::syntax::split_component_tokens(value.trim());
    if tokens.is_empty() { return None; }
    let (mut size, mut insert, mut align, mut round) = (None, None, None, None);
    for token in tokens {
        if size.is_none() && let Some(parsed) = parse_size(token) { size = Some(parsed); continue; }
        if insert.is_none() && let Some(parsed) = parse_insert(token) { insert = Some(parsed); continue; }
        if align.is_none() && let Some(parsed) = parse_align(token) { align = Some(parsed); continue; }
        if round.is_none() && let Some(parsed) = parse_round(token) { round = Some(parsed); continue; }
        return None;
    }
    let keywords = BlockStepKeywords::default()
        .with_insert(insert.unwrap_or(Insert::MarginBox))
        .with_align(align.unwrap_or(Align::Auto))
        .with_round(round.unwrap_or(Round::Up));
    Some((size.flatten(), keywords))
}

/// The shortest `block-step` that expands back to these longhands: the
/// non-initial components in canonical (grammar) order, `none` when all are
/// initial (WPT css-rhythm `parsing/block-step-valid`).
pub(crate) fn shorthand_css_from(size: Option<String>, keywords: BlockStepKeywords) -> String {
    let mut parts = Vec::new();
    if let Some(size) = size { parts.push(size); }
    if keywords.insert() != Insert::MarginBox { parts.push(insert_css(keywords.insert()).to_owned()); }
    if keywords.align() != Align::Auto { parts.push(align_css(keywords.align()).to_owned()); }
    if keywords.round() != Round::Up { parts.push(round_css(keywords.round()).to_owned()); }
    if parts.is_empty() { "none".to_owned() } else { parts.join(" ") }
}

/// The longhands of `block-step`, in canonical order.
pub(crate) const LONGHANDS: &[&str] = &["block-step-size", "block-step-insert", "block-step-align", "block-step-round"];

/// Serialize the shorthand from longhand source values (`LONGHANDS` order);
/// empty when they are not representable.
pub(crate) fn shorthand_css(values: &[String]) -> String {
    let [size, insert, align, round] = values else { return String::new(); };
    match (parse_size(size), parse_insert(insert), parse_align(align), parse_round(round)) {
        (Some(parsed), Some(insert), Some(align), Some(round)) => shorthand_css_from(
            parsed.map(|_| size.trim().to_owned()),
            BlockStepKeywords::default().with_insert(insert).with_align(align).with_round(round)),
        _ => String::new(),
    }
}

/// CSSOM expansion of `block-step` into its four longhands.
pub(crate) fn inline_expansion(value: &str) -> Option<Vec<(&'static str, String)>> {
    if let Some(keyword) = super::css_wide_keyword(value) {
        return Some(LONGHANDS.iter().map(|name| (*name, keyword.to_owned())).collect());
    }
    let (size, keywords) = parse_shorthand(value)?;
    let size = match size {
        None => "none".to_owned(),
        Some(_) => super::syntax::split_component_tokens(value.trim()).into_iter()
            .find(|token| parse_size(token).is_some_and(|size| size.is_some()))?.to_owned(),
    };
    Some(vec![("block-step-size", size),
        ("block-step-insert", insert_css(keywords.insert()).to_owned()),
        ("block-step-align", align_css(keywords.align()).to_owned()),
        ("block-step-round", round_css(keywords.round()).to_owned())])
}

pub(crate) fn apply_size(s: &mut ComputedStyle, v: &str) {
    if let Some(size) = parse_size(v) && s.rare().block_step_size != size {
        s.rare_mut().block_step_size = size;
    }
}

pub(crate) fn copy_size(d: &mut ComputedStyle, s: &ComputedStyle) {
    if d.rare().block_step_size != s.rare().block_step_size {
        d.rare_mut().block_step_size = s.rare().block_step_size.clone();
    }
}

fn set_keywords(s: &mut ComputedStyle, keywords: BlockStepKeywords) {
    if s.rare().block_step != keywords { s.rare_mut().block_step = keywords; }
}

pub(crate) fn apply_insert(s: &mut ComputedStyle, v: &str) {
    if let Some(insert) = parse_insert(v) { set_keywords(s, s.rare().block_step.with_insert(insert)); }
}
pub(crate) fn apply_align(s: &mut ComputedStyle, v: &str) {
    if let Some(align) = parse_align(v) { set_keywords(s, s.rare().block_step.with_align(align)); }
}
pub(crate) fn apply_round(s: &mut ComputedStyle, v: &str) {
    if let Some(round) = parse_round(v) { set_keywords(s, s.rare().block_step.with_round(round)); }
}

pub(crate) fn copy_insert(d: &mut ComputedStyle, s: &ComputedStyle) {
    set_keywords(d, d.rare().block_step.with_insert(s.rare().block_step.insert()));
}
pub(crate) fn copy_align(d: &mut ComputedStyle, s: &ComputedStyle) {
    set_keywords(d, d.rare().block_step.with_align(s.rare().block_step.align()));
}
pub(crate) fn copy_round(d: &mut ComputedStyle, s: &ComputedStyle) {
    set_keywords(d, d.rare().block_step.with_round(s.rare().block_step.round()));
}

pub(crate) fn apply_shorthand(s: &mut ComputedStyle, v: &str) {
    if let Some((size, keywords)) = parse_shorthand(v) {
        if s.rare().block_step_size != size { s.rare_mut().block_step_size = size; }
        set_keywords(s, keywords);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_step_shorthand_parses_and_serializes_canonically() {
        let css = |value: &str| parse_shorthand(value)
            .map(|(size, keywords)| shorthand_css_from(size.map(|_| "100px".to_owned()), keywords));
        assert_eq!(css("none").as_deref(), Some("none"));
        assert_eq!(css("auto up margin-box").as_deref(), Some("none"));
        assert_eq!(css("100px center down padding-box").as_deref(), Some("100px padding-box center down"));
        assert_eq!(css("end nearest 100px").as_deref(), Some("100px end nearest"));
        for invalid in ["auto auto", "start end", "none none", "300px none", "300px start border-box padding-box"] {
            assert!(parse_shorthand(invalid).is_none(), "{invalid}");
        }
        for invalid in ["auto", "-1px", "min-content", "10%", "20"] {
            assert!(parse_size(invalid).is_none(), "{invalid}");
        }
        assert!(parse_size("calc(2em + 3ex)").is_some_and(|size| size.is_some()));
    }
}
