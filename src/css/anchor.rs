//! `anchor()` and `anchor-size()` (css-anchor-position-1 §3.2, §4.1).
//!
//! Both functions answer lengths measured from laid-out anchor boxes, so a
//! value that contains one is stored as source text (`CssLength::Anchor`)
//! and substituted when its positioned box is placed. Substitution replaces
//! each function with its resolved `px` value, or with its fallback when no
//! acceptable anchor answers, and reparses the result as an ordinary length.

use crate::types::CssLength;

/// The side keywords and percentage an `anchor()` measures to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum AnchorSide {
    Inside,
    Outside,
    Top,
    Left,
    Right,
    Bottom,
    Start,
    End,
    SelfStart,
    SelfEnd,
    /// `center` is `50%`.
    Percent(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum AnchorSize {
    Width,
    Height,
    Block,
    Inline,
    SelfBlock,
    SelfInline,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum AnchorQuery<'a> {
    /// `anchor(<name>? <side>)`.
    Side(Option<&'a str>, AnchorSide),
    /// `anchor-size(<name>? <size>?)`; an omitted size uses the property's axis.
    Size(Option<&'a str>, Option<AnchorSize>),
}

/// Which properties accept which functions (§3.2, §4.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnchorContext {
    /// Insets accept both functions.
    Inset,
    /// Sizing properties accept `anchor-size()` only.
    Size,
    /// So do margins, whose unresolved value is 0 rather than `auto`.
    Margin,
}

fn side(token: &str) -> Option<AnchorSide> {
    if let Some(keyword) = super::syntax::keyword_token(token) {
        return Some(match keyword.to_ascii_lowercase().as_str() {
            "inside" => AnchorSide::Inside,
            "outside" => AnchorSide::Outside,
            "top" => AnchorSide::Top,
            "left" => AnchorSide::Left,
            "right" => AnchorSide::Right,
            "bottom" => AnchorSide::Bottom,
            "start" => AnchorSide::Start,
            "end" => AnchorSide::End,
            "self-start" => AnchorSide::SelfStart,
            "self-end" => AnchorSide::SelfEnd,
            "center" => AnchorSide::Percent(50.0),
            _ => return None,
        });
    }
    match super::value_parse::parse_length_checked(token)? {
        CssLength::Percent(value) => Some(AnchorSide::Percent(value)),
        _ => None,
    }
}

fn size(token: &str) -> Option<AnchorSize> {
    let keyword = super::syntax::keyword_token(token)?;
    Some(match keyword.to_ascii_lowercase().as_str() {
        "width" => AnchorSize::Width,
        "height" => AnchorSize::Height,
        "block" => AnchorSize::Block,
        "inline" => AnchorSize::Inline,
        "self-block" => AnchorSize::SelfBlock,
        "self-inline" => AnchorSize::SelfInline,
        _ => return None,
    })
}

fn anchor_name(token: &str) -> Option<&str> {
    (token.starts_with("--") && token.len() > 2 && super::syntax::keyword_token(token).is_some())
        .then_some(token)
}

/// Parse a function body into its query and optional fallback text.
fn parse_body(size_function: bool, body: &str) -> Option<(AnchorQuery<'_>, Option<&str>)> {
    let (query, fallback) = match super::syntax::top_level_delimiters(body, b',').next() {
        Some(comma) => (&body[..comma], Some(body[comma + 1..].trim())),
        None => (body, None),
    };
    if fallback.is_some_and(|fallback| fallback.is_empty()
        || super::syntax::top_level_delimiters(fallback, b',').next().is_some()) {
        return None;
    }
    let tokens = super::syntax::split_component_tokens(query);
    let mut name = None;
    let mut rest = Vec::new();
    for token in tokens {
        match anchor_name(token) {
            Some(found) if name.is_none() => name = Some(found),
            Some(_) => return None,
            None => rest.push(token),
        }
    }
    let query = if size_function {
        match rest.as_slice() {
            [] => AnchorQuery::Size(name, None),
            [token] => AnchorQuery::Size(name, Some(size(token)?)),
            _ => return None,
        }
    } else {
        let [token] = rest.as_slice() else { return None; };
        AnchorQuery::Side(name, side(token)?)
    };
    Some((query, fallback))
}

/// The next `anchor(` or `anchor-size(` function: (start, body start, size?).
fn next_function(source: &str) -> Option<(usize, usize, bool)> {
    let side = super::syntax::find_function(source, "anchor").map(|(start, body)| (start, body, false));
    let size = super::syntax::find_function(source, "anchor-size").map(|(start, body)| (start, body, true));
    match (side, size) {
        (Some(a), Some(b)) => Some(if a.0 < b.0 { a } else { b }),
        (a, b) => a.or(b),
    }
}

/// Whether `value` uses either function at all.
pub(crate) fn mentions_anchor(value: &str) -> bool {
    next_function(value).is_some()
}

/// Replace every function in `value`. `resolve` answers a query in px, or
/// `None` when no acceptable anchor exists; the fallback is substituted then.
/// Answers `None` when a function has neither, or when the source is invalid.
pub(crate) fn substitute(value: &str, resolve: &mut dyn FnMut(&AnchorQuery<'_>) -> Option<f32>) -> Option<String> {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some((start, body_start, size_function)) = next_function(rest) {
        let (body, end) = super::syntax::function_body(rest, body_start)?;
        let (query, fallback) = parse_body(size_function, body)?;
        out.push_str(&rest[..start]);
        match resolve(&query) {
            Some(px) => { out.push_str(&format!("{px}px")); }
            None => {
                let fallback = substitute(fallback?, resolve)?;
                // The fallback is a <length-percentage>; keep it one component.
                // A unitless `0` is a length, but not inside `calc()`.
                if fallback.trim() == "0" {
                    out.push_str("0px");
                } else {
                    out.push_str("calc(");
                    out.push_str(&fallback);
                    out.push(')');
                }
            }
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    Some(out)
}

/// Declaration-time validity: each function is well formed and allowed in
/// `context`, and the value is a length-percentage once they are replaced.
pub(crate) fn valid(value: &str, context: AnchorContext) -> bool {
    let mut allowed = true;
    let Some(substituted) = substitute(value, &mut |query| {
        allowed &= context == AnchorContext::Inset || matches!(query, AnchorQuery::Size(..));
        Some(0.0)
    }) else { return false; };
    // Fallbacks are validated too: every fallback must itself be valid.
    let mut fallbacks_valid = true;
    let _ = substitute(value, &mut |_| None).map(|text| {
        fallbacks_valid = parse_resolved(&text).is_some();
    });
    allowed && fallbacks_valid && parse_resolved(&substituted).is_some()
}

/// Whether any anchor-dependent value is alive. Layout skips the anchor
/// placement walks entirely otherwise.
pub(crate) fn any_live() -> bool {
    crate::types::anchor_lengths_live()
}

/// The stored form of a valid value.
pub(crate) fn parse(value: &str, context: AnchorContext) -> Option<CssLength> {
    if !valid(value, context) { return None; }
    Some(CssLength::Anchor(Box::new(crate::types::AnchorLength::new(
        value.trim().to_owned(), context != AnchorContext::Margin))))
}

/// An inset value, which may use either function.
pub(crate) fn parse_inset(value: &str) -> CssLength {
    if mentions_anchor(value) {
        parse(value, AnchorContext::Inset).unwrap_or(CssLength::Auto)
    } else {
        super::value_parse::parse_length(value)
    }
}

/// Parse substituted text, which must be a length-percentage.
/// css-anchor-position-1 §3.2, §4.1: `anchor()` and `anchor-size()` are
/// valid only in an absolutely positioned box's insets (sizes, margins).
/// Elsewhere (a relative or sticky box's `top`) each function resolves to
/// its fallback, and one without a fallback makes the property invalid at
/// computed-value time: its initial value (WPT `sticky-anchor-position-invalid`:
/// a sticky `top: anchor(--invalid top, 42px)` sticks at 42px).
pub(crate) fn resolve_outside_absolute_positioning(style: &mut crate::types::ComputedStyle) {
    // Read-only first: the style groups are shared until written.
    if !crate::layout::anchor_position::uses_anchor_positioning(style) { return; }
    let box_ = &mut *style.box_;
    let lengths: [(&mut CssLength, CssLength); 10] = [(&mut box_.top, CssLength::Auto), (&mut box_.right, CssLength::Auto),
        (&mut box_.bottom, CssLength::Auto), (&mut box_.left, CssLength::Auto), (&mut box_.width, CssLength::Auto),
        (&mut box_.height, CssLength::Auto), (&mut box_.min_width, CssLength::Auto), (&mut box_.min_height, CssLength::Auto),
        (&mut box_.max_width, CssLength::None), (&mut box_.max_height, CssLength::None)];
    for (length, initial) in lengths {
        let CssLength::Anchor(anchor) = &*length else { continue };
        let value = substitute(anchor.source(), &mut |_| None).and_then(|text| parse_resolved(&text));
        *length = value.unwrap_or(initial);
    }
    let spacing = &mut *style.spacing;
    for length in [&mut spacing.margin_top, &mut spacing.margin_right, &mut spacing.margin_bottom, &mut spacing.margin_left] {
        let CssLength::Anchor(anchor) = &*length else { continue };
        let value = substitute(anchor.source(), &mut |_| None).and_then(|text| parse_resolved(&text));
        *length = value.unwrap_or(CssLength::Zero);
    }
}

pub(crate) fn parse_resolved(text: &str) -> Option<CssLength> {
    match super::value_parse::parse_length_checked(text)? {
        CssLength::Auto | CssLength::None | CssLength::Content | CssLength::MinContent
        | CssLength::MaxContent | CssLength::FitContent | CssLength::FitContentArg(_) | CssLength::CalcSize(_)
        | CssLength::Stretch | CssLength::Anchor(_) => None,
        length => Some(length),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn anchor_scope_grammar() {
        use super::parse_anchor_scope as parse;
        assert_eq!(parse("ALL").as_deref(), Some("all"));
        assert_eq!(parse("--a,--b").as_deref(), Some("--a, --b"));
        for invalid in ["", "all, --a", "auto", "normal", "--a,", "a"] { assert_eq!(parse(invalid), None, "{invalid}"); }
    }

    #[test]
    fn position_visibility_grammar() {
        use super::{parse_position_visibility as parse, ANCHORS_VISIBLE, NO_OVERFLOW};
        assert_eq!(parse("always"), Some(0));
        assert_eq!(parse("no-overflow anchors-visible"), Some(ANCHORS_VISIBLE | NO_OVERFLOW));
        assert_eq!(parse("NO-OVERFLOW"), Some(NO_OVERFLOW));
        for invalid in ["", "always no-overflow", "no-overflow always", "always always",
            "no-overflow no-overflow", "foo"] {
            assert_eq!(parse(invalid), None, "{invalid}");
        }
    }

    use super::*;

    #[test]
    fn grammar_matches_the_spec_and_property_contexts() {
        for value in ["anchor(--a bottom)", "anchor(bottom)", "anchor(top --a)", "anchor(--a 50%)",
            "anchor(--a center, 7px)", "calc(anchor(--a bottom) + 5px)", "anchor(--a start, anchor(--b end))",
            "anchor-size(--a width)", "anchor-size()", "anchor(--a outside, 10%)"] {
            assert!(valid(value, AnchorContext::Inset), "{value}");
        }
        for value in ["anchor(--a width)", "anchor(--a)", "anchor(a bottom)", "anchor(--a bottom,)",
            "anchor(--a --b top)", "anchor(--a top, auto)", "anchor(--a top) 5px", "anchor-size(--a top)"] {
            assert!(!valid(value, AnchorContext::Inset), "{value}");
        }
        assert!(valid("anchor-size(--a height)", AnchorContext::Size));
        assert!(!valid("anchor(--a bottom)", AnchorContext::Size));
    }

    #[test]
    fn declarations_store_anchor_values() {
        assert!(super::super::parser::declaration_is_valid("top", "anchor(--a bottom)"));
        let value = super::super::rule::pre_parse_value(super::super::properties::PropertyId::Top, "anchor(--a bottom)");
        assert!(matches!(value, crate::types::CssValue::Length(CssLength::Anchor(_))), "{value:?}");
        let mut style = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut style, "top", "anchor(--a bottom)");
        assert!(matches!(style.box_.top, CssLength::Anchor(_)), "{:?}", style.box_.top);
    }

    #[test]
    fn substitution_uses_answers_then_fallbacks() {
        let text = substitute("calc(anchor(--a bottom) + 5px)", &mut |query| {
            assert_eq!(*query, AnchorQuery::Side(Some("--a"), AnchorSide::Bottom));
            Some(70.0)
        }).unwrap();
        assert_eq!(parse_resolved(&text).map(|l| l.resolve(16.0, 0.0, 16.0)), Some(75.0));
        assert!(substitute("anchor(--missing top)", &mut |_| None).is_none());
        let fallback = substitute("anchor(--missing top, 7px)", &mut |_| None).unwrap();
        assert_eq!(parse_resolved(&fallback).map(|l| l.resolve(16.0, 0.0, 16.0)), Some(7.0));
    }
}

/// One `position-area` keyword (css-anchor-position-1 §3.1.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AreaKeyword {
    pub(crate) axis: AreaAxis,
    pub(crate) frame: AreaFrame,
    pub(crate) selection: AreaSelection,
}

/// The axis a keyword names. `Either` is `center`/`span-all`; `Ambiguous` is
/// the axis-less `start`/`end` family, whose first keyword is the block axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AreaAxis { X, Y, Block, Inline, Ambiguous, Either }

/// Whose writing mode decides `start`: physical keywords have none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AreaFrame { Physical, Containing, Own }

/// The tracks of the 3×3 grid a keyword selects, from its axis's start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AreaSelection { Start, Center, End, SpanStart, SpanEnd, SpanAll }

impl AreaSelection {
    /// Track range [first, last] counted from the start side.
    pub(crate) fn tracks(self) -> (u8, u8) {
        match self {
            Self::Start => (0, 0), Self::Center => (1, 1), Self::End => (2, 2),
            Self::SpanStart => (0, 1), Self::SpanEnd => (1, 2), Self::SpanAll => (0, 2),
        }
    }
}

fn area_keyword(token: &str) -> Option<AreaKeyword> {
    use AreaAxis::*;
    use AreaFrame::*;
    use AreaSelection::*;
    let keyword = super::syntax::keyword_token(token)?.to_ascii_lowercase();
    let either = |selection| AreaKeyword { axis: Either, frame: Physical, selection };
    match keyword.as_str() {
        "center" => return Some(either(Center)),
        "span-all" => return Some(either(SpanAll)),
        _ => {}
    }
    let (span, rest) = keyword.strip_prefix("span-").map_or((false, keyword.as_str()), |rest| (true, rest));
    let (own, rest) = rest.strip_prefix("self-").map_or((false, rest), |rest| (true, rest));
    let side = |start: bool| match (span, start) {
        (false, true) => Start, (false, false) => End, (true, true) => SpanStart, (true, false) => SpanEnd,
    };
    let frame = if own { Own } else { Containing };
    let (axis, frame, start) = match rest {
        "left" | "right" if !own => (X, Physical, rest == "left"),
        "top" | "bottom" if !own => (Y, Physical, rest == "top"),
        "x-start" | "x-end" => (X, frame, rest == "x-start"),
        "y-start" | "y-end" => (Y, frame, rest == "y-start"),
        "block-start" | "block-end" => (Block, frame, rest == "block-start"),
        "inline-start" | "inline-end" => (Inline, frame, rest == "inline-start"),
        "start" | "end" => (Ambiguous, frame, rest == "start"),
        _ => return None,
    };
    Some(AreaKeyword { axis, frame, selection: side(start) })
}

/// A valid `position-area` value other than `none`, as one or two keywords.
pub(crate) fn parse_position_area(value: &str) -> Option<Vec<AreaKeyword>> {
    let tokens = super::syntax::split_component_tokens(value);
    let keywords: Vec<_> = tokens.iter().map(|token| area_keyword(token)).collect::<Option<_>>()?;
    valid_area_keywords(keywords)
}

/// One or two keywords that form a valid `position-area` together.
fn valid_area_keywords(keywords: Vec<AreaKeyword>) -> Option<Vec<AreaKeyword>> {
    match keywords.as_slice() {
        [_] => Some(keywords),
        [a, b] => {
            use AreaAxis::*;
            // Physical/x-y keywords pair with each other, logical block with
            // inline, axis-less start/end with themselves, all within one frame.
            let group = |k: &AreaKeyword| match k.axis {
                X | Y => Some(0),
                Block | Inline => Some(1),
                Ambiguous => Some(2),
                Either => None,
            };
            let frame = |k: &AreaKeyword| (k.axis != Either && k.frame != AreaFrame::Physical).then_some(k.frame);
            let same_group = match (group(a), group(b)) {
                (Some(x), Some(y)) => x == y,
                _ => true,
            };
            let distinct_axes = a.axis == Either || b.axis == Either || a.axis == Ambiguous || a.axis != b.axis;
            // The x/y group mixes frames freely; the logical groups do not.
            let physical = group(a) == Some(0) || group(b) == Some(0);
            let frames_agree = physical || match (frame(a), frame(b)) {
                (Some(x), Some(y)) => x == y,
                _ => true,
            };
            (same_group && distinct_axes && frames_agree).then_some(keywords)
        }
        _ => None,
    }
}

fn area_name(keyword: AreaKeyword, axis: AreaAxis) -> String {
    use AreaSelection::*;
    match keyword.selection {
        Center => return "center".into(),
        SpanAll => return "span-all".into(),
        _ => {}
    }
    let start = matches!(keyword.selection, Start | SpanStart);
    let span = if matches!(keyword.selection, SpanStart | SpanEnd) { "span-" } else { "" };
    let own = if keyword.frame == AreaFrame::Own { "self-" } else { "" };
    let side = match (axis, keyword.frame, start) {
        (AreaAxis::X, AreaFrame::Physical, true) => "left".into(),
        (AreaAxis::X, AreaFrame::Physical, false) => "right".into(),
        (AreaAxis::Y, AreaFrame::Physical, true) => "top".into(),
        (AreaAxis::Y, AreaFrame::Physical, false) => "bottom".into(),
        (AreaAxis::X, _, start) => format!("x-{}", if start { "start" } else { "end" }),
        (AreaAxis::Y, _, start) => format!("y-{}", if start { "start" } else { "end" }),
        (_, _, start) => (if start { "start" } else { "end" }).to_string(),
    };
    format!("{span}{own}{side}")
}

/// The two axes of a parsed value: (x, y) for the physical group, otherwise
/// (block, inline). A single axis-specific keyword spans the other axis.
pub(crate) fn area_axes(keywords: &[AreaKeyword]) -> (bool, AreaKeyword, AreaKeyword) {
    let all = AreaKeyword { axis: AreaAxis::Either, frame: AreaFrame::Physical, selection: AreaSelection::SpanAll };
    // Two axis-less keywords (`center span-all`) are block then inline, like
    // `start`/`end` (§3.1; WPT `position-area-anchor-outside`: `center
    // span-all` is the center row across the whole inline axis).
    let physical = keywords.iter().any(|k| matches!(k.axis, AreaAxis::X | AreaAxis::Y))
        || (keywords.len() == 1 && keywords[0].axis == AreaAxis::Either);
    let first_axis = if physical { AreaAxis::X } else { AreaAxis::Block };
    let second_axis = if physical { AreaAxis::Y } else { AreaAxis::Inline };
    match *keywords {
        [k] => match k.axis {
            AreaAxis::Ambiguous | AreaAxis::Either => (physical, k, k),
            axis if axis == first_axis => (physical, k, all),
            AreaAxis::Y | AreaAxis::Inline => (physical, all, k),
            _ => (physical, k, all),
        },
        [a, b] => {
            // An axis-specific keyword claims its axis; `either` keywords and
            // the start/end family fill the rest in order.
            if a.axis == second_axis || b.axis == first_axis { (physical, b, a) } else { (physical, a, b) }
        }
        _ => (physical, all, all),
    }
}

/// Canonical serialization: x before y, block before inline in the
/// axis-less form, and a `span-all` partner or a repeat omitted.
pub(crate) fn serialize_position_area(keywords: &[AreaKeyword]) -> String {
    let (physical, first, second) = area_axes(keywords);
    let (first_axis, second_axis) = if physical { (AreaAxis::X, AreaAxis::Y) } else { (AreaAxis::Ambiguous, AreaAxis::Ambiguous) };
    let first_name = area_name(first, first_axis);
    let second_name = area_name(second, second_axis);
    let all = |k: AreaKeyword| k.selection == AreaSelection::SpanAll;
    if first_name == second_name { return first_name; }
    if physical && all(second) && first.axis != AreaAxis::Either { return first_name; }
    if physical && all(first) && second.axis != AreaAxis::Either { return second_name; }
    format!("{first_name} {second_name}")
}

/// A writing mode and direction, which resolve logical `position-area` keywords.
pub(crate) type AreaMode = (crate::types::WritingMode, crate::types::Direction);

/// Whether an axis's start side is its left/top side in `mode`.
fn area_start_is_min(x: bool, (mode, direction): AreaMode) -> bool {
    use crate::types::WritingMode;
    if x == (mode == WritingMode::HorizontalTB) {
        direction != crate::types::Direction::RTL
    } else {
        !matches!(mode, WritingMode::VerticalRL | WritingMode::SidewaysRL)
    }
}

/// The physical axis (0 = x, 1 = y) and tracks, counted from left/top, of
/// one keyword of a value placed in `slot` by `area_axes` (§3.1.1: logical
/// keywords resolve against the containing block's writing mode, `self-*`
/// ones against the box's own).
/// A `center`/`span-all` keyword takes its partner's frame, so a logical
/// pair such as `self-block-end center` maps both keywords onto distinct
/// axes of the box's own writing mode.
fn physical_slot(physical: bool, slot: usize, keyword: AreaKeyword, partner: Option<AreaKeyword>, own: AreaMode,
    containing: AreaMode) -> (usize, (u8, u8)) {
    let frame = match (keyword.axis, partner) {
        (AreaAxis::Either, Some(partner)) if partner.axis != AreaAxis::Either && partner.frame == AreaFrame::Own => AreaFrame::Own,
        (AreaAxis::Either, _) => AreaFrame::Containing,
        _ => keyword.frame,
    };
    let mode = if frame == AreaFrame::Own { own } else { containing };
    let horizontal = mode.0 == crate::types::WritingMode::HorizontalTB;
    // Physical values are x then y; logical ones block then inline.
    let x = if physical { slot == 0 } else { (slot == 0) != horizontal };
    let start_min = keyword.frame == AreaFrame::Physical || area_start_is_min(x, mode);
    let (first, last) = keyword.selection.tracks();
    (if x { 0 } else { 1 }, if start_min { (first, last) } else { (2 - last, 2 - first) })
}

/// The physical tracks `[x, y]` of the 3×3 grid a parsed value selects.
pub(crate) fn physical_area_tracks(keywords: &[AreaKeyword], own: AreaMode, containing: AreaMode) -> [(u8, u8); 2] {
    let (physical, first, second) = area_axes(keywords);
    let mut tracks = [(0, 2), (0, 2)];
    let slots = [first, second];
    for (slot, keyword) in slots.into_iter().enumerate() {
        let (axis, range) = physical_slot(physical, slot, keyword, Some(slots[1 - slot]), own, containing);
        tracks[axis] = range;
    }
    tracks
}

/// css-anchor-position-2 `<position-area-query>`: a `position-area` whose
/// keywords may each be `any`; a lone axis-specific keyword leaves the other
/// axis `any` (where `position-area` would span it).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AreaQuery {
    physical: bool,
    /// The keyword in each `area_axes` slot; `None` is `any`.
    slots: [Option<AreaKeyword>; 2],
}

pub(crate) fn parse_position_area_query(value: &str) -> Option<AreaQuery> {
    let tokens = super::syntax::split_component_tokens(value);
    let any: Vec<bool> = tokens.iter()
        .map(|token| super::syntax::keyword_token(token).is_some_and(|word| word.eq_ignore_ascii_case("any")))
        .collect();
    // `any` takes an axis the way `span-all` does, so it stands in for the
    // grammar and axis assignment and is marked afterwards.
    let all = AreaKeyword { axis: AreaAxis::Either, frame: AreaFrame::Physical, selection: AreaSelection::SpanAll };
    let keywords: Vec<_> = tokens.iter().zip(&any)
        .map(|(token, &any)| if any { Some(all) } else { area_keyword(token) })
        .collect::<Option<_>>()?;
    let keywords = valid_area_keywords(keywords)?;
    let (physical, first, second) = area_axes(&keywords);
    let any = match *keywords.as_slice() {
        [_] if any[0] => [true, true],
        [k] if matches!(k.axis, AreaAxis::Ambiguous | AreaAxis::Either) => [false, false],
        // The keyword's own slot is kept; area_axes filled the other.
        [k] => [first != k, second != k],
        [a, b] => if first == a && second == b { [any[0], any[1]] } else { [any[1], any[0]] },
        _ => return None,
    };
    Some(AreaQuery { physical, slots: [(!any[0]).then_some(first), (!any[1]).then_some(second)] })
}

impl AreaQuery {
    /// Whether it covers the same physical area as `tracks` (from
    /// `physical_area_tracks`), its logical keywords resolved in the same modes.
    pub(crate) fn matches(&self, tracks: [(u8, u8); 2], own: AreaMode, containing: AreaMode) -> bool {
        self.slots.iter().enumerate().all(|(slot, keyword)| keyword.is_none_or(|keyword| {
            let (axis, range) = physical_slot(self.physical, slot, keyword, self.slots[1 - slot], own, containing);
            tracks[axis] == range
        }))
    }
}

/// A `position-try-fallbacks` flip (§5.1.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TryTactic { FlipBlock, FlipInline, FlipStart, FlipX, FlipY }

impl TryTactic {
    fn parse(token: &str) -> Option<Self> {
        let keyword = super::syntax::keyword_token(token)?.to_ascii_lowercase();
        Some(match keyword.as_str() {
            "flip-block" => Self::FlipBlock, "flip-inline" => Self::FlipInline, "flip-start" => Self::FlipStart,
            "flip-x" => Self::FlipX, "flip-y" => Self::FlipY,
            _ => return None,
        })
    }
    fn as_css_str(self) -> &'static str {
        match self {
            Self::FlipBlock => "flip-block", Self::FlipInline => "flip-inline", Self::FlipStart => "flip-start",
            Self::FlipX => "flip-x", Self::FlipY => "flip-y",
        }
    }
}

/// One fallback: an `@position-try` name and/or flips, or a `position-area`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TryOption {
    Rule(Option<String>, Vec<TryTactic>),
    Area(Vec<AreaKeyword>),
}

pub(crate) fn parse_try_fallbacks(value: &str) -> Option<Vec<TryOption>> {
    super::value_parse::split_top_level_commas(value).into_iter().map(|item| {
        let tokens = super::syntax::split_component_tokens(item);
        if tokens.is_empty() { return None; }
        let mut name = None;
        let mut tactics = Vec::new();
        // `<dashed-ident> || <try-tactic>`: the tactic keywords form one
        // component, so a name cannot split them (WPT
        // `position-try-fallbacks-parsing`: `flip-inline --bar flip-block`).
        let rule = tokens.iter().all(|token| {
            if let Some(found) = anchor_name(token) {
                name.is_none() && { name = Some(found.to_owned()); true }
            } else if let Some(tactic) = TryTactic::parse(token) {
                !tactics.contains(&tactic) && !(name.is_some() && !tactics.is_empty()
                    && tokens.first().is_some_and(|first| TryTactic::parse(first).is_some()))
                    && { tactics.push(tactic); true }
            } else {
                false
            }
        });
        if rule { Some(TryOption::Rule(name, tactics)) } else { parse_position_area(item).map(TryOption::Area) }
    }).collect()
}

pub(crate) fn serialize_try_fallbacks(options: &[TryOption]) -> String {
    options.iter().map(|option| match option {
        TryOption::Rule(name, tactics) => name.iter().map(String::as_str)
            .chain(tactics.iter().map(|tactic| tactic.as_css_str())).collect::<Vec<_>>().join(" "),
        TryOption::Area(keywords) => serialize_position_area(keywords),
    }).collect::<Vec<_>>().join(", ")
}

/// Split the `position-try` shorthand into its order and fallbacks.
pub(crate) fn split_position_try(value: &str) -> Option<(crate::types::PositionTryOrder, &str)> {
    let value = value.trim();
    let (order, rest) = match super::syntax::split_component_tokens(value).first()
        .and_then(|first| crate::types::PositionTryOrder::parse(first).map(|order| (order, first.len()))) {
        Some((order, len)) => (order, value[len..].trim()),
        None => (crate::types::PositionTryOrder::Normal, value),
    };
    (super::syntax::keyword_eq(rest, "none") || parse_try_fallbacks(rest).is_some()).then_some((order, rest))
}

/// `@position-try <dashed-ident> { … }` (§5.3): the declarations a fallback
/// option applies, limited to the accepted properties.
#[derive(Clone, Debug, PartialEq)]
pub struct PositionTryRule {
    pub name: String,
    pub declarations: Vec<(String, String)>,
}

/// Properties an `@position-try` rule may set (§5.3).
pub(crate) fn position_try_accepts(property: &str) -> bool {
    matches!(property,
        "top" | "right" | "bottom" | "left" | "inset" | "inset-block" | "inset-inline"
        | "inset-block-start" | "inset-block-end" | "inset-inline-start" | "inset-inline-end"
        | "margin" | "margin-top" | "margin-right" | "margin-bottom" | "margin-left"
        | "margin-block" | "margin-inline" | "margin-block-start" | "margin-block-end"
        | "margin-inline-start" | "margin-inline-end"
        | "width" | "height" | "min-width" | "min-height" | "max-width" | "max-height"
        | "block-size" | "inline-size" | "min-block-size" | "min-inline-size"
        | "max-block-size" | "max-inline-size"
        | "align-self" | "justify-self" | "place-self" | "position-anchor" | "position-area")
}

/// The physical longhands an `@position-try` option can set, in the bit
/// order of `RareStyle::position_try_inherits`. Logical properties apply as
/// their physical ones, so an `inherit` reaches the cascade as one of these.
pub(crate) const TRY_INHERIT_PROPERTIES: [super::properties::PropertyId; 20] = {
    use super::properties::PropertyId::*;
    [Top, Right, Bottom, Left, MarginTop, MarginRight, MarginBottom, MarginLeft, Width, Height,
        MinWidth, MinHeight, MaxWidth, MaxHeight, AlignSelf, JustifySelf, PositionAnchor, PositionArea,
        InsetBlockStart, BlockSize]
};

/// The `RareStyle::position_try_inherits` bit of `id`, or 0 when no
/// `@position-try` option sets it.
pub(crate) fn try_inherit_bit(id: super::properties::PropertyId) -> u32 {
    TRY_INHERIT_PROPERTIES.iter().position(|candidate| *candidate == id).map_or(0, |index| 1 << index)
}

pub(crate) fn parse_position_try_rule(prelude: &str, body: &str) -> Option<PositionTryRule> {
    let name = anchor_name(prelude.trim())?.to_owned();
    let declarations = super::parser::split_declarations(body).into_iter().filter_map(|declaration| {
        let (property, value) = declaration.split_once(':')?;
        let property = property.trim().to_ascii_lowercase();
        let value = value.trim();
        // `!important` is invalid inside the rule.
        (position_try_accepts(&property) && !value.contains('!')
            && super::parser::declaration_is_valid(&property, value))
            .then(|| (property, value.to_owned()))
    }).collect();
    Some(PositionTryRule { name, declarations })
}

/// `anchor-scope: none | all | <dashed-ident>#` (§2.3), serialized.
pub(crate) fn parse_anchor_scope(value: &str) -> Option<String> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("none") { return Some("none".to_owned()); }
    if value.eq_ignore_ascii_case("all") { return Some("all".to_owned()); }
    let names: Option<Vec<&str>> = value.split(',').map(str::trim)
        .map(|name| (name.starts_with("--") && name.len() > 2 && super::syntax::keyword_token(name).is_some()).then_some(name))
        .collect();
    Some(names?.join(", "))
}

/// `position-visibility` flags (§6): hide when the default anchor is hidden
/// or clipped away, or when the box overflows its inset-modified containing
/// block.
pub(crate) const ANCHORS_VISIBLE: u8 = 1;
pub(crate) const NO_OVERFLOW: u8 = 2;
/// Hidden while an anchor function or the default anchor finds no
/// acceptable anchor (the ED's `anchors-valid`; WPT's tentative tests also
/// spell it `anchor-valid`).
pub(crate) const ANCHORS_VALID: u8 = 4;

/// `always | [ anchors-valid || anchors-visible || no-overflow ]`, as flags.
pub(crate) fn parse_position_visibility(value: &str) -> Option<u8> {
    let mut flags = 0;
    let mut words = 0;
    for word in value.split_ascii_whitespace() {
        words += 1;
        let flag = match word.to_ascii_lowercase().as_str() {
            "always" => { if words > 1 { return None; } 0 }
            "anchors-valid" | "anchor-valid" => ANCHORS_VALID,
            // `anchor-visible` is the draft's newer spelling, which Chrome
            // 156 accepts (and serializes); WPT's parsing tests keep the
            // plural, so it serializes plural here (WPT
            // `position-visibility-anchor-visible`).
            "anchors-visible" | "anchor-visible" => ANCHORS_VISIBLE,
            "no-overflow" => NO_OVERFLOW,
            _ => return None,
        };
        if flags & flag != 0 || (flag != 0 && value.split_ascii_whitespace().next()
            .is_some_and(|first| first.eq_ignore_ascii_case("always"))) { return None; }
        flags |= flag;
    }
    (words > 0).then_some(flags)
}

pub(crate) fn serialize_position_visibility(flags: u8) -> &'static str {
    const VALID: u8 = ANCHORS_VALID;
    const VISIBLE: u8 = ANCHORS_VISIBLE;
    const OVERFLOW: u8 = NO_OVERFLOW;
    const VALID_VISIBLE: u8 = VALID | VISIBLE;
    const VALID_OVERFLOW: u8 = VALID | OVERFLOW;
    const VISIBLE_OVERFLOW: u8 = VISIBLE | OVERFLOW;
    match flags & (VALID | VISIBLE | OVERFLOW) {
        0 => "always",
        VISIBLE => "anchors-visible",
        OVERFLOW => "no-overflow",
        VALID => "anchors-valid",
        VALID_VISIBLE => "anchors-valid anchors-visible",
        VALID_OVERFLOW => "anchors-valid no-overflow",
        VISIBLE_OVERFLOW => "anchors-visible no-overflow",
        _ => "anchors-valid anchors-visible no-overflow",
    }
}

#[cfg(test)]
mod position_area_tests {
    use super::*;

    #[test]
    fn try_fallback_grammar_matches_chrome() {
        for value in ["flip-block", "flip-block flip-inline", "--a, flip-inline", "top left", "--a flip-block",
            "flip-x", "left, --a", "span-all top, flip-start"] {
            assert!(parse_try_fallbacks(value).is_some(), "{value}");
        }
        for value in ["flip-block flip-block", "--a --b", "foo", "flip-block,", "top bottom"] {
            assert!(parse_try_fallbacks(value).is_none(), "{value}");
        }
        assert_eq!(serialize_try_fallbacks(&parse_try_fallbacks("flip-block,  flip-inline").unwrap()), "flip-block, flip-inline");
        assert_eq!(split_position_try("most-height left, bottom").map(|(o, r)| (o.as_css_str(), r)), Some(("most-height", "left, bottom")));
    }

    #[test]
    fn serialization_matches_chrome() {
        for (value, expected) in [("top left", "left top"), ("top", "top"), ("bottom center", "center bottom"),
            ("right span-bottom", "right span-bottom"), ("center", "center"), ("span-all", "span-all"),
            ("span-left top", "span-left top"), ("block-start inline-end", "start end"), ("start end", "start end"),
            ("x-end y-start", "x-end y-start"), ("center left", "left center"), ("bottom span-all", "bottom")] {
            assert_eq!(serialize_position_area(&parse_position_area(value).unwrap()), expected, "{value}");
        }
    }

    #[test]
    fn grammar_matches_chrome() {
        // Chrome 155 `CSS.supports('position-area', …)`.
        for value in ["top left", "left top", "span-all", "center center", "start end", "x-start y-end",
            "block-start", "inline-start block-end", "span-x-start", "self-start", "span-left top",
            "block-start inline-end", "x-end y-start", "bottom span-all", "span-self-block-end center",
            "self-x-start y-start"] {
            assert!(parse_position_area(value).is_some(), "{value}");
        }
        for value in ["top bottom", "left left", "foo", "left block-start", "start top", "self-left",
            "top left right", "block-start block-end", "self-block-start inline-end", ""] {
            assert!(parse_position_area(value).is_none(), "{value}");
        }
    }
}
