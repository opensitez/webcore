//! Checked CSS Box Alignment components and place-* shorthands.

use super::properties::PropertyId;
use crate::types::{AlignContent, AlignItems, AlignSelf, ComputedStyle, JustifyContent};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignmentProperty {
    AlignContent, JustifyContent, AlignItems, JustifyItems, AlignSelf, JustifySelf,
}

pub(crate) const LONGHANDS: &[&str] = &[
    "align-content", "justify-content", "align-items", "justify-items", "align-self", "justify-self",
];

impl AlignmentProperty {
    pub(crate) fn from_id(id: PropertyId) -> Option<Self> {
        Some(match id {
            PropertyId::AlignContent => Self::AlignContent,
            PropertyId::JustifyContent => Self::JustifyContent,
            PropertyId::AlignItems => Self::AlignItems,
            PropertyId::JustifyItems => Self::JustifyItems,
            PropertyId::AlignSelf => Self::AlignSelf,
            PropertyId::JustifySelf => Self::JustifySelf,
            _ => return None,
        })
    }

    pub(crate) fn index(self) -> usize { self as usize }
    pub(crate) fn name(self) -> &'static str { LONGHANDS[self.index()] }
    fn content(self) -> bool { matches!(self, Self::AlignContent | Self::JustifyContent) }
    fn inline(self) -> bool { matches!(self, Self::JustifyContent | Self::JustifyItems | Self::JustifySelf) }
    fn self_alignment(self) -> bool { matches!(self, Self::AlignSelf | Self::JustifySelf) }
    pub(crate) fn safety_bit(self) -> u8 {
        use super::property_defs::*;
        match self {
            Self::AlignContent => SAFETY_ALIGN_CONTENT, Self::JustifyContent => SAFETY_JUSTIFY_CONTENT,
            Self::AlignItems => SAFETY_ALIGN_ITEMS, Self::JustifyItems => SAFETY_JUSTIFY_ITEMS,
            Self::AlignSelf => SAFETY_ALIGN_SELF, Self::JustifySelf => SAFETY_JUSTIFY_SELF,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignmentKeyword {
    Normal, Auto, Stretch, Start, End, SelfStart, SelfEnd, FlexStart, FlexEnd, Center,
    Left, Right, Baseline, LastBaseline, SpaceBetween, SpaceAround, SpaceEvenly, Legacy,
    /// css-anchor-position-1 §4.4; `center` for boxes without a default anchor.
    AnchorCenter,
}

impl AlignmentKeyword {
    fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "normal" => Self::Normal, "auto" => Self::Auto, "stretch" => Self::Stretch,
            "start" => Self::Start, "end" => Self::End, "self-start" => Self::SelfStart,
            "self-end" => Self::SelfEnd, "flex-start" => Self::FlexStart, "flex-end" => Self::FlexEnd,
            "center" => Self::Center, "left" => Self::Left, "right" => Self::Right,
            "baseline" => Self::Baseline, "space-between" => Self::SpaceBetween,
            "space-around" => Self::SpaceAround, "space-evenly" => Self::SpaceEvenly,
            "legacy" => Self::Legacy, "anchor-center" => Self::AnchorCenter, _ => return None,
        })
    }

    fn css(self) -> &'static str {
        match self {
            Self::Normal => "normal", Self::Auto => "auto", Self::Stretch => "stretch",
            Self::Start => "start", Self::End => "end", Self::SelfStart => "self-start",
            Self::SelfEnd => "self-end", Self::FlexStart => "flex-start", Self::FlexEnd => "flex-end",
            Self::Center => "center", Self::Left => "left", Self::Right => "right",
            Self::Baseline => "baseline", Self::LastBaseline => "last baseline",
            Self::SpaceBetween => "space-between", Self::SpaceAround => "space-around",
            Self::SpaceEvenly => "space-evenly", Self::Legacy => "legacy",
            Self::AnchorCenter => "anchor-center",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlignmentSafety { #[default] Unspecified, Safe, Unsafe }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlignmentValue {
    pub keyword: AlignmentKeyword,
    pub safety: AlignmentSafety,
    pub legacy: bool,
    pub(crate) implicit_legacy: bool,
}

impl AlignmentValue {
    fn plain(keyword: AlignmentKeyword) -> Self {
        Self { keyword, safety: AlignmentSafety::Unspecified, legacy: false, implicit_legacy: false }
    }
    fn initial(property: AlignmentProperty) -> Self {
        Self::plain(if property.self_alignment() { AlignmentKeyword::Auto }
            else if property == AlignmentProperty::JustifyItems { AlignmentKeyword::Legacy }
            else { AlignmentKeyword::Normal })
    }
    pub(crate) fn serialize(self) -> String {
        let prefix = if self.legacy { "legacy " } else { match self.safety {
            AlignmentSafety::Unspecified => "", AlignmentSafety::Safe => "safe ", AlignmentSafety::Unsafe => "unsafe ",
        }};
        format!("{prefix}{}", self.keyword.css())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlignmentDeclaration {
    pub first: AlignmentProperty,
    pub value: AlignmentValue,
    pub second: Option<(AlignmentProperty, AlignmentValue)>,
}

pub(crate) fn shorthand_longhands(id: PropertyId) -> Option<&'static [&'static str]> {
    Some(match id {
        PropertyId::PlaceContent => &LONGHANDS[..2],
        PropertyId::PlaceItems => &LONGHANDS[2..4],
        PropertyId::PlaceSelf => &LONGHANDS[4..],
        _ => return None,
    })
}

pub(crate) fn is_property(id: PropertyId) -> bool {
    AlignmentProperty::from_id(id).is_some() || shorthand_longhands(id).is_some()
}

fn positional(property: AlignmentProperty, keyword: AlignmentKeyword) -> bool {
    use AlignmentKeyword::*;
    matches!(keyword, Start | End | Center | FlexStart | FlexEnd)
        || !property.content() && matches!(keyword, SelfStart | SelfEnd)
        || property.inline() && matches!(keyword, Left | Right)
        || property.self_alignment() && matches!(keyword, Normal | AnchorCenter)
}

/// Whether `property` (a self-alignment property) is `anchor-center`.
pub(crate) fn is_anchor_center(style: &ComputedStyle, property: AlignmentProperty) -> bool {
    style.rare().box_alignment.as_ref().and_then(|values| values[property.index()])
        .is_some_and(|value| value.keyword == AlignmentKeyword::AnchorCenter)
}

fn component(property: AlignmentProperty, words: &[&str]) -> Option<AlignmentValue> {
    use AlignmentKeyword::*;
    if let [word] = words {
        let keyword = AlignmentKeyword::parse(word)?;
        let valid = keyword == Normal || keyword == Stretch || positional(property, keyword)
            || keyword == Auto && property.self_alignment()
            || keyword == Baseline && property != AlignmentProperty::JustifyContent
            || matches!(keyword, SpaceBetween | SpaceAround | SpaceEvenly) && property.content()
            || keyword == Legacy && property == AlignmentProperty::JustifyItems;
        return valid.then_some(AlignmentValue::plain(keyword));
    }
    let [first, second] = words else { return None; };
    if *second == "baseline" && matches!(*first, "first" | "last")
        && property != AlignmentProperty::JustifyContent
    {
        return Some(AlignmentValue::plain(if *first == "last" { LastBaseline } else { Baseline }));
    }
    if property == AlignmentProperty::JustifyItems {
        let other = if *first == "legacy" { *second } else if *second == "legacy" { *first } else { "" };
        if matches!(other, "left" | "right" | "center") {
            return Some(AlignmentValue { legacy: true, ..AlignmentValue::plain(AlignmentKeyword::parse(other)?) });
        }
    }
    let safety = match *first { "safe" => AlignmentSafety::Safe, "unsafe" => AlignmentSafety::Unsafe, _ => return None };
    let keyword = AlignmentKeyword::parse(second)?;
    positional(property, keyword).then_some(AlignmentValue { safety, ..AlignmentValue::plain(keyword) })
}

pub(crate) fn parse(id: PropertyId, source: &str) -> Option<AlignmentDeclaration> {
    let words = super::syntax::split_component_tokens(source).into_iter()
        .map(super::syntax::keyword_token).collect::<Option<Vec<_>>>()?;
    if words.is_empty() || words.len() > 4 { return None; }
    let lower = words.iter().map(|word| word.to_ascii_lowercase()).collect::<Vec<_>>();
    let words = lower.iter().map(String::as_str).collect::<Vec<_>>();
    if let Some(property) = AlignmentProperty::from_id(id) {
        return Some(AlignmentDeclaration { first: property, value: component(property, &words)?, second: None });
    }
    let names = shorthand_longhands(id)?;
    let first = AlignmentProperty::from_id(super::properties::resolve(names[0]))?;
    let second = AlignmentProperty::from_id(super::properties::resolve(names[1]))?;
    for split in 1..words.len() {
        if let (Some(value), Some(other)) = (component(first, &words[..split]), component(second, &words[split..])) {
            return Some(AlignmentDeclaration { first, value, second: Some((second, other)) });
        }
    }
    let value = component(first, &words)?;
    let other = if id == PropertyId::PlaceContent
        && matches!(value.keyword, AlignmentKeyword::Baseline | AlignmentKeyword::LastBaseline)
    { AlignmentValue::plain(AlignmentKeyword::Start) } else {
        // Copy the complete first component, not its first lexical token.
        component(second, &words)?
    };
    Some(AlignmentDeclaration { first, value, second: Some((second, other)) })
}

pub(crate) fn inline_expansion(id: PropertyId, source: &str) -> Option<Vec<(&'static str, String)>> {
    let names = shorthand_longhands(id)?;
    if let Some(keyword) = super::rule::css_wide_keyword(source) {
        return Some(names.iter().map(|name| (*name, keyword.into())).collect());
    }
    let parsed = parse(id, source)?;
    let (second, value) = parsed.second?;
    Some(vec![(parsed.first.name(), parsed.value.serialize()), (second.name(), value.serialize())])
}

pub(crate) fn shorthand_css(id: PropertyId, values: &[String]) -> String {
    if shorthand_longhands(id).is_none() || values.len() != 2 || values.iter().any(String::is_empty) {
        return String::new();
    }
    if let Some(keyword) = super::rule::css_wide_keyword(&values[0]) {
        return if super::rule::css_wide_keyword(&values[1]) == Some(keyword) { keyword.into() } else { String::new() };
    }
    if super::rule::css_wide_keyword(&values[1]).is_some() { return String::new(); }
    let baseline_default = id == PropertyId::PlaceContent && values[1] == "start"
        && matches!(values[0].as_str(), "baseline" | "first baseline" | "last baseline");
    let source = if values[0] == values[1] || baseline_default { values[0].clone() }
        else { format!("{} {}", values[0], values[1]) };
    parse(id, &source).map(|_| source).unwrap_or_default()
}

pub(crate) fn apply(style: &mut ComputedStyle, declaration: AlignmentDeclaration) {
    apply_value(style, declaration.first, declaration.value);
    if let Some((property, value)) = declaration.second { apply_value(style, property, value); }
}

/// Whether `property` holds a writing-mode-relative `start`/`end`
/// (`self-start`/`self-end`), which the enum stores as `flex-start`/`flex-end`.
/// Flex layout must not flip those with a reversed axis (css-align-3 §5.1).
pub(crate) fn writing_mode_edge(style: &ComputedStyle, property: AlignmentProperty) -> bool {
    style.rare().box_alignment.as_ref().and_then(|values| values[property.index()])
        .is_some_and(|value| matches!(value.keyword, AlignmentKeyword::Start | AlignmentKeyword::End
            | AlignmentKeyword::SelfStart | AlignmentKeyword::SelfEnd))
}

/// Whether `property` holds the physical `left`/`right`, which the enum
/// stores as `flex-start`/`flex-end` and a right-to-left axis must not flip.
pub(crate) fn is_left_or_right(style: &ComputedStyle, property: AlignmentProperty) -> bool {
    style.rare().box_alignment.as_ref().and_then(|values| values[property.index()])
        .is_some_and(|value| matches!(value.keyword, AlignmentKeyword::Left | AlignmentKeyword::Right))
}

/// Whether `property` holds `self-start` or `self-end`.
pub(crate) fn is_self_edge(style: &ComputedStyle, property: AlignmentProperty) -> bool {
    style.rare().box_alignment.as_ref().and_then(|values| values[property.index()])
        .is_some_and(|value| matches!(value.keyword, AlignmentKeyword::SelfStart | AlignmentKeyword::SelfEnd))
}

/// css-align-3 §5.1: resolve a `self-start`/`self-end` self-alignment of a
/// grid item (its own `align-self`/`justify-self`, or the container's
/// `align-items`/`justify-items` when that is `auto`) to the container's
/// `start`/`end`, or to the opposite edge with `flip` (the item's start side
/// in that axis is the container's end side). Returns whether `style` changed.
pub(crate) fn resolve_self_edge(style: &mut ComputedStyle, container: &ComputedStyle,
    property: AlignmentProperty, flip: bool) -> bool {
    let items = match property {
        AlignmentProperty::AlignSelf => AlignmentProperty::AlignItems,
        AlignmentProperty::JustifySelf => AlignmentProperty::JustifyItems,
        _ => return false,
    };
    let stored = |style: &ComputedStyle, property: AlignmentProperty| style.rare().box_alignment.as_ref()
        .and_then(|values| values[property.index()])
        .filter(|value| matches!(value.keyword, AlignmentKeyword::SelfStart | AlignmentKeyword::SelfEnd));
    let auto = match property {
        AlignmentProperty::AlignSelf => style.layout.align_self == crate::types::AlignSelf::Auto,
        _ => style.layout.justify_self == crate::types::AlignSelf::Auto,
    };
    let Some(value) = stored(style, property).or_else(|| auto.then(|| stored(container, items)).flatten())
        else { return false };
    let end = (value.keyword == AlignmentKeyword::SelfEnd) != flip;
    let keyword = if end { AlignmentKeyword::End } else { AlignmentKeyword::Start };
    apply_value(style, property, AlignmentValue { keyword, legacy: false, implicit_legacy: false, ..value });
    true
}

/// `property`'s computed value with its exact keyword (`start`, `self-end`,
/// `left`, ... which the layout enums fold into `flex-start`/`flex-end`).
pub(crate) fn value_of(style: &ComputedStyle, property: AlignmentProperty) -> AlignmentValue {
    style.rare().box_alignment.as_ref().and_then(|values| values[property.index()])
        .unwrap_or_else(|| canonical_value(style, property))
}

/// Whether `property` computes to `normal` (or a bare `legacy`, which
/// behaves as `normal` outside block containers).
pub(crate) fn is_normal(style: &ComputedStyle, property: AlignmentProperty) -> bool {
    let value = style.rare().box_alignment.as_ref().and_then(|values| values[property.index()])
        .unwrap_or_else(|| canonical_value(style, property));
    matches!(value.keyword, AlignmentKeyword::Normal | AlignmentKeyword::Legacy)
}

pub(crate) fn copy_metadata(destination: &mut ComputedStyle, source: &ComputedStyle, property: AlignmentProperty) {
    let bit = property.safety_bit();
    destination.layout.align_safety = (destination.layout.align_safety & !bit) | (source.layout.align_safety & bit);
    set_metadata(destination, property, source.rare().box_alignment.as_ref().and_then(|values| values[property.index()]));
}

fn set_metadata(style: &mut ComputedStyle, property: AlignmentProperty, value: Option<AlignmentValue>) {
    let current = style.rare().box_alignment.as_ref().and_then(|values| values[property.index()]);
    if current == value { return; }
    if property.self_alignment() {
        let anchor_center = |value: Option<AlignmentValue>| value.is_some_and(|value| value.keyword == AlignmentKeyword::AnchorCenter);
        let other = if property == AlignmentProperty::AlignSelf { AlignmentProperty::JustifySelf } else { AlignmentProperty::AlignSelf };
        let marked = anchor_center(value) || is_anchor_center(style, other);
        // A counted marker keeps the anchor-positioning walks enabled.
        if marked != !style.rare().anchor_center.is_none() {
            style.rare_mut().anchor_center = if marked { crate::types::AnchorText::new("anchor-center".to_owned()) }
                else { crate::types::AnchorText::NONE };
        }
    }
    if let Some(value) = value {
        style.rare_mut().box_alignment.get_or_insert_with(|| Box::new([None; 6]))[property.index()] = Some(value);
    } else {
        let rare = style.rare_mut();
        if let Some(values) = rare.box_alignment.as_mut() {
            values[property.index()] = None;
            if values.iter().all(Option::is_none) { rare.box_alignment = None; }
        }
    }
}

/// Compute the initial legacy value against the actual computed parent.
/// Explicit normal/combinations remain independent of this implicit lookup.
pub(crate) fn finalize(style: &mut ComputedStyle, parent: Option<&ComputedStyle>) {
    let property = AlignmentProperty::JustifyItems;
    let value = style.rare().box_alignment.as_ref().and_then(|values| values[property.index()]);
    if value.is_some_and(|value| value.keyword != AlignmentKeyword::Legacy && !value.implicit_legacy) { return; }
    let inherited = parent.and_then(|parent| parent.rare().box_alignment.as_ref())
        .and_then(|values| values[property.index()]).filter(|value| value.legacy);
    if let Some(value) = inherited {
        apply_value(style, property, AlignmentValue { implicit_legacy: true, ..value });
    } else {
        crate::set_if_changed!(style.layout.justify_items, AlignItems::Stretch);
        crate::set_if_changed!(style.layout.align_safety, style.layout.align_safety & !property.safety_bit());
        set_metadata(style, property, None);
    }
}

pub(crate) fn retained_heap_bytes(style: &ComputedStyle) -> usize {
    style.rare().box_alignment.as_ref().map_or(0, |values| std::mem::size_of_val(values.as_ref()))
}

pub(crate) fn clear_metadata(style: &mut ComputedStyle, property: AlignmentProperty) {
    style.layout.align_safety &= !property.safety_bit();
    set_metadata(style, property, None);
}

pub(crate) fn computed_value(style: &ComputedStyle, id: PropertyId) -> Option<String> {
    if let Some(names) = shorthand_longhands(id) {
        let values = names.iter().map(|name| computed_value(style, super::properties::resolve(name)).unwrap())
            .collect::<Vec<_>>();
        return Some(shorthand_css(id, &values));
    }
    let property = AlignmentProperty::from_id(id)?;
    if let Some(value) = style.rare().box_alignment.as_ref().and_then(|values| values[property.index()]) {
        if property == AlignmentProperty::JustifyItems && value.keyword == AlignmentKeyword::Legacy {
            return Some("normal".into());
        }
        return Some(value.serialize());
    }
    Some(canonical_value(style, property).serialize())
}

// Recover exactly the identity represented by the existing enum and safe bit.
fn canonical_value(style: &ComputedStyle, property: AlignmentProperty) -> AlignmentValue {
    use AlignmentKeyword::*;
    let items = |value| match value { AlignItems::Stretch => Normal, AlignItems::FlexStart => FlexStart,
        AlignItems::FlexEnd => FlexEnd, AlignItems::Center => Center,
        AlignItems::Baseline => Baseline, AlignItems::LastBaseline => LastBaseline };
    let self_value = |value| match value { AlignSelf::Auto => Auto, AlignSelf::Stretch => Stretch,
        AlignSelf::FlexStart => FlexStart, AlignSelf::FlexEnd => FlexEnd,
        AlignSelf::Center => Center, AlignSelf::Baseline => Baseline, AlignSelf::LastBaseline => LastBaseline };
    let keyword = match property {
        AlignmentProperty::AlignItems => items(style.layout.align_items),
        AlignmentProperty::JustifyItems => items(style.layout.justify_items),
        AlignmentProperty::AlignSelf => self_value(style.layout.align_self),
        AlignmentProperty::JustifySelf => self_value(style.layout.justify_self),
        AlignmentProperty::AlignContent => match style.layout.align_content {
            AlignContent::Stretch => Normal, AlignContent::FlexStart => FlexStart,
            AlignContent::FlexEnd => FlexEnd, AlignContent::Center => Center,
            AlignContent::SpaceBetween => SpaceBetween, AlignContent::SpaceAround => SpaceAround,
            AlignContent::SpaceEvenly => SpaceEvenly,
        },
        AlignmentProperty::JustifyContent => match style.layout.justify_content {
            JustifyContent::Normal => Normal, JustifyContent::FlexStart => FlexStart,
            JustifyContent::FlexEnd => FlexEnd, JustifyContent::Center => Center,
            JustifyContent::SpaceBetween => SpaceBetween, JustifyContent::SpaceAround => SpaceAround,
            JustifyContent::SpaceEvenly => SpaceEvenly, JustifyContent::Left => Left, JustifyContent::Right => Right,
        },
    };
    AlignmentValue { safety: if style.layout.align_safety & property.safety_bit() != 0 { AlignmentSafety::Safe }
        else { AlignmentSafety::Unspecified }, ..AlignmentValue::plain(keyword) }
}

/// Swap the inline-axis (`justify-*`) and block-axis (`align-*`)
/// alignment of `style`, for grid layout of a vertical container as its
/// transposed physical grid (`layout::grid`). `left`/`right` become
/// `start`/`end`, or `end`/`start` with `left_is_end` (the grid lays out a
/// bottom-to-top line top to bottom and mirrors it).
///
/// `container` swaps the `*-content` and `*-items` pairs, `self_pair` the
/// `*-self` pair: a grid item's self alignment follows its parent's axes,
/// its own content and items alignment its own.
pub(crate) fn transpose_axes_of(style: &mut ComputedStyle, left_is_end: bool, container: bool, self_pair: bool) {
    use AlignmentProperty::*;
    let (left, right) = if left_is_end { (AlignmentKeyword::End, AlignmentKeyword::Start) }
        else { (AlignmentKeyword::Start, AlignmentKeyword::End) };
    let current = |style: &ComputedStyle, property: AlignmentProperty| {
        let value = style.rare().box_alignment.as_ref().and_then(|values| values[property.index()])
            .unwrap_or_else(|| canonical_value(style, property));
        let keyword = match value.keyword {
            AlignmentKeyword::Left => left,
            AlignmentKeyword::Right => right,
            AlignmentKeyword::Legacy => AlignmentKeyword::Normal,
            keyword => keyword,
        };
        AlignmentValue { keyword, legacy: false, implicit_legacy: false, ..value }
    };
    let pairs = [(AlignContent, JustifyContent), (AlignItems, JustifyItems), (AlignSelf, JustifySelf)];
    let values = pairs.map(|(block, inline)| (current(style, block), current(style, inline)));
    for ((block, inline), (block_value, inline_value)) in pairs.into_iter().zip(values) {
        let wanted = if block == AlignSelf { self_pair } else { container };
        if !wanted { continue; }
        apply_value(style, block, inline_value);
        apply_value(style, inline, block_value);
    }
}

pub(crate) fn apply_value(style: &mut ComputedStyle, property: AlignmentProperty, value: AlignmentValue) {
    use AlignmentKeyword::*;
    let items = match value.keyword {
        Start | SelfStart | FlexStart | Left => AlignItems::FlexStart,
        End | SelfEnd | FlexEnd | Right => AlignItems::FlexEnd,
        Center | AnchorCenter => AlignItems::Center, Baseline => AlignItems::Baseline,
        LastBaseline => AlignItems::LastBaseline, _ => AlignItems::Stretch,
    };
    let self_value = match value.keyword {
        Auto => AlignSelf::Auto, Start | SelfStart | FlexStart | Left => AlignSelf::FlexStart,
        End | SelfEnd | FlexEnd | Right => AlignSelf::FlexEnd,
        Center | AnchorCenter => AlignSelf::Center, Baseline => AlignSelf::Baseline,
        LastBaseline => AlignSelf::LastBaseline, _ => AlignSelf::Stretch,
    };
    match property {
        AlignmentProperty::AlignItems => style.layout.align_items = items,
        AlignmentProperty::JustifyItems => style.layout.justify_items = items,
        AlignmentProperty::AlignSelf => style.layout.align_self = self_value,
        AlignmentProperty::JustifySelf => style.layout.justify_self = self_value,
        AlignmentProperty::AlignContent => style.layout.align_content = match value.keyword {
            Start | FlexStart | Baseline | LastBaseline => AlignContent::FlexStart,
            End | FlexEnd => AlignContent::FlexEnd, Center => AlignContent::Center,
            SpaceBetween => AlignContent::SpaceBetween, SpaceAround => AlignContent::SpaceAround,
            SpaceEvenly => AlignContent::SpaceEvenly, _ => AlignContent::Stretch,
        },
        AlignmentProperty::JustifyContent => style.layout.justify_content = match value.keyword {
            Start | FlexStart => JustifyContent::FlexStart, End | FlexEnd => JustifyContent::FlexEnd,
            Center => JustifyContent::Center, Left => JustifyContent::Left, Right => JustifyContent::Right,
            SpaceBetween => JustifyContent::SpaceBetween, SpaceAround => JustifyContent::SpaceAround,
            SpaceEvenly => JustifyContent::SpaceEvenly, _ => JustifyContent::Normal,
        },
    }
    let bit = property.safety_bit();
    style.layout.align_safety = (style.layout.align_safety & !bit)
        | if value.safety == AlignmentSafety::Safe { bit } else { 0 };
    let recoverable = value == AlignmentValue::initial(property)
        || property != AlignmentProperty::JustifyItems && value == canonical_value(style, property);
    set_metadata(style, property, (!recoverable).then_some(value));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_alignment_checked_property_specific_grammar_and_queries() {
        let valid = [
            (PropertyId::AlignItems, "safe center"), (PropertyId::AlignItems, "last baseline"),
            (PropertyId::AlignSelf, "unsafe normal"), (PropertyId::JustifySelf, "safe left"),
            (PropertyId::JustifyItems, "center legacy"), (PropertyId::AlignContent, "space-evenly"),
            (PropertyId::JustifyContent, "stretch"), (PropertyId::PlaceItems, "safe center"),
            (PropertyId::PlaceSelf, "first baseline unsafe right"),
            (PropertyId::PlaceContent, "last baseline"),
            (PropertyId::PlaceContent, "safe center unsafe end"),
            (PropertyId::PlaceItems, r"s\61 fe/**/CENTER"),
        ];
        for (id, source) in valid {
            assert!(parse(id, source).is_some(), "{id:?}: {source}");
            assert!(super::super::supports::declaration_value(id, source), "{id:?}: {source}");
        }
        for (id, source) in [
            (PropertyId::AlignItems, "auto"), (PropertyId::AlignItems, "left"),
            (PropertyId::JustifyContent, "baseline"), (PropertyId::JustifyContent, "self-start"),
            (PropertyId::AlignSelf, "safe auto"), (PropertyId::AlignItems, "safe stretch"),
            (PropertyId::AlignContent, "unsafe space-between"), (PropertyId::AlignItems, "center center"),
            (PropertyId::JustifySelf, "legacy left"), (PropertyId::JustifyItems, "legacy stretch"),
            (PropertyId::PlaceItems, "safe"), (PropertyId::PlaceItems, "center center center"),
            (PropertyId::PlaceContent, "center baseline"), (PropertyId::AlignItems, "last-baseline"),
        ] {
            assert!(parse(id, source).is_none(), "{id:?}: {source}");
            assert!(!super::super::supports::declaration_value(id, source), "{id:?}: {source}");
        }
    }

    #[test]
    fn box_alignment_place_complete_components_and_baseline_default() {
        let pair = parse(PropertyId::PlaceItems, "safe center").unwrap();
        assert_eq!(pair.value, pair.second.unwrap().1);
        assert_eq!(pair.value.serialize(), "safe center");
        let pair = parse(PropertyId::PlaceItems, "last baseline unsafe center").unwrap();
        assert_eq!(pair.value.serialize(), "last baseline");
        assert_eq!(pair.second.unwrap().1.serialize(), "unsafe center");
        let pair = parse(PropertyId::PlaceContent, "first baseline").unwrap();
        assert_eq!(pair.value.keyword, AlignmentKeyword::Baseline);
        assert_eq!(pair.second.unwrap().1.keyword, AlignmentKeyword::Start);
    }

    #[test]
    fn box_alignment_raw_compiled_replacement_and_invalid_values_are_atomic() {
        for (name, id, bit) in [
            ("align-items", PropertyId::AlignItems, super::super::property_defs::SAFETY_ALIGN_ITEMS),
            ("align-self", PropertyId::AlignSelf, super::super::property_defs::SAFETY_ALIGN_SELF),
            ("align-content", PropertyId::AlignContent, super::super::property_defs::SAFETY_ALIGN_CONTENT),
            ("justify-content", PropertyId::JustifyContent, super::super::property_defs::SAFETY_JUSTIFY_CONTENT),
            ("justify-items", PropertyId::JustifyItems, super::super::property_defs::SAFETY_JUSTIFY_ITEMS),
            ("justify-self", PropertyId::JustifySelf, super::super::property_defs::SAFETY_JUSTIFY_SELF),
        ] {
            let mut raw = ComputedStyle::default();
            let mut compiled = ComputedStyle::default();
            for source in ["safe center", "center", "unsafe end", "safe end"] {
                super::super::apply_property(&mut raw, name, source);
                let value = super::super::rule::pre_parse_value(id, source);
                assert!(matches!(value, crate::types::CssValue::BoxAlignment(_)));
                super::super::apply_css_value(&mut compiled, id, &value);
                assert_eq!(raw, compiled, "{name}: {source}");
                assert_eq!(raw.layout.align_safety & bit != 0, source.starts_with("safe "));
            }
            let before = raw.clone();
            super::super::apply_property(&mut raw, name, "safe stretch");
            assert_eq!(raw, before, "{name}: invalid value must preserve enum and safety");
        }
        let mut style = ComputedStyle::default();
        super::super::apply_property(&mut style, "place-items", "safe center");
        let before = style.clone();
        super::super::apply_property(&mut style, "place-items", "center safe stretch");
        assert_eq!(style, before);
        assert_eq!((style.layout.align_items, style.layout.justify_items), (AlignItems::Center, AlignItems::Center));
    }

    #[test]
    fn box_alignment_computed_keyword_identity_and_sparse_defaults() {
        let mut style = ComputedStyle::default();
        for &name in LONGHANDS {
            let id = super::super::properties::resolve(name);
            let initial = if name.ends_with("self") { "auto" }
                else if name == "justify-items" { "legacy" } else { "normal" };
            assert_eq!(computed_value(&style, id).as_deref(), Some(if initial == "legacy" { "normal" } else { initial }));
            super::super::apply_property(&mut style, name, initial);
            assert!(style.rare.is_none(), "{name}: initial alignment must not allocate");
        }
        for source in ["unsafe center", "safe center", "start", "end", "self-start", "self-end",
            "flex-start", "flex-end", "left", "right", "normal", "stretch", "legacy", "legacy center"] {
            super::super::apply_property(&mut style, "justify-items", source);
            let expected = if source == "legacy" { "normal" } else { source };
            assert_eq!(computed_value(&style, PropertyId::JustifyItems).as_deref(), Some(expected));
            let context = crate::dom::computed_style::ComputedPropertyContext {
                font_px: 16.0, root_font_px: 16.0, viewport_w: 800.0, viewport_h: 600.0, base_url: None,
            };
            assert_eq!(crate::dom::computed_style::computed_property_value(&style, "justify-items", context).as_deref(),
                Some(expected));
        }
    }

    #[test]
    fn box_alignment_legacy_computation_preserves_explicit_normal_and_parent_combinations() {
        let mut parent = ComputedStyle::default();
        super::super::apply_property(&mut parent, "justify-items", "legacy center");
        finalize(&mut parent, None);
        for source in [None, Some("legacy"), Some("initial"), Some("inherit")] {
            let mut child = ComputedStyle::default();
            if source == Some("inherit") {
                super::super::inherit::copy_property_from_parent(&mut child, &parent, "justify-items");
            } else if let Some(source) = source {
                super::super::apply_property(&mut child, "justify-items", source);
            }
            finalize(&mut child, Some(&parent));
            assert_eq!(computed_value(&child, PropertyId::JustifyItems).as_deref(), Some("legacy center"), "{source:?}");
        }
        let mut explicit = ComputedStyle::default();
        super::super::apply_property(&mut explicit, "justify-items", "normal");
        finalize(&mut explicit, Some(&parent));
        assert_eq!(computed_value(&explicit, PropertyId::JustifyItems).as_deref(), Some("normal"));
        assert!(explicit.rare().box_alignment.as_ref().unwrap()[AlignmentProperty::JustifyItems.index()].is_some());
        let mut own = ComputedStyle::default();
        super::super::apply_property(&mut own, "justify-items", "legacy right");
        finalize(&mut own, Some(&parent));
        assert_eq!(computed_value(&own, PropertyId::JustifyItems).as_deref(), Some("legacy right"));
        let mut root = ComputedStyle::default();
        super::super::apply_property(&mut root, "justify-items", "legacy");
        finalize(&mut root, None);
        assert_eq!(computed_value(&root, PropertyId::JustifyItems).as_deref(), Some("normal"));
        assert!(root.rare.is_none());
    }

    #[test]
    fn box_alignment_legacy_rebinding_and_empty_payload_release() {
        let mut parent = ComputedStyle::default();
        super::super::apply_property(&mut parent, "justify-items", "legacy center");
        let mut child = ComputedStyle::default();
        finalize(&mut child, Some(&parent));
        super::super::apply_property(&mut parent, "justify-items", "legacy left");
        finalize(&mut child, Some(&parent));
        assert_eq!(computed_value(&child, PropertyId::JustifyItems).as_deref(), Some("legacy left"));
        super::super::apply_property(&mut parent, "justify-items", "normal");
        finalize(&mut child, Some(&parent));
        assert_eq!(computed_value(&child, PropertyId::JustifyItems).as_deref(), Some("normal"));
        assert!(child.rare().box_alignment.is_none());
        super::super::apply_property(&mut child, "align-items", "unsafe self-start");
        assert!(retained_heap_bytes(&child) > 0);
        super::super::apply_property(&mut child, "align-items", "initial");
        assert!(child.rare().box_alignment.is_none());
        assert_eq!(retained_heap_bytes(&child), 0);
    }

    #[test]
    fn box_alignment_lossless_enum_values_do_not_allocate_metadata() {
        for (name, source) in [
            ("align-items", "center"), ("align-items", "flex-start"),
            ("align-items", "safe center"), ("align-self", "flex-end"),
            ("align-self", "stretch"), ("justify-self", "safe center"),
            ("align-content", "space-between"), ("align-content", "space-evenly"),
            ("justify-content", "space-around"), ("justify-content", "left"),
        ] {
            let mut style = ComputedStyle::default();
            super::super::apply_property(&mut style, name, source);
            assert!(style.rare.is_none(), "{name}: {source}");
            assert_eq!(computed_value(&style, super::super::properties::resolve(name)).as_deref(), Some(source));
        }
        for (name, source) in [
            ("align-items", "stretch"), ("align-items", "unsafe center"),
            ("align-items", "self-start"), ("align-content", "last baseline"),
            ("justify-content", "stretch"), ("justify-items", "normal"),
            ("justify-items", "center"),
        ] {
            let mut style = ComputedStyle::default();
            super::super::apply_property(&mut style, name, source);
            assert!(retained_heap_bytes(&style) > 0, "{name}: {source}");
            assert_eq!(computed_value(&style, super::super::properties::resolve(name)).as_deref(), Some(source));
        }
        let mut style = ComputedStyle::default();
        super::super::apply_property(&mut style, "align-items", "unsafe center");
        super::super::apply_property(&mut style, "align-items", "center");
        assert!(style.rare().box_alignment.is_none());
    }

    #[test]
    fn box_alignment_cssom_complete_pairs_priority_invalid_set_and_removal() {
        let mut doc = crate::parse_html("<div id=g></div>");
        let id = doc.get_element_by_id("g").unwrap();
        doc.set_style_property(id, "place-items", "safe center !important");
        for name in ["align-items", "justify-items", "place-items"] {
            assert_eq!(doc.get_style_property(id, name).as_deref(), Some("safe center"));
            assert_eq!(doc.get_style_property_priority(id, name).as_deref(), Some("important"));
        }
        let before = doc.get_attribute(id, "style");
        doc.set_style_property(id, "place-items", "safe stretch");
        assert_eq!(doc.get_attribute(id, "style"), before);
        doc.set_style_property(id, "place-content", "last baseline");
        assert_eq!(doc.get_style_property(id, "align-content").as_deref(), Some("last baseline"));
        assert_eq!(doc.get_style_property(id, "justify-content").as_deref(), Some("start"));
        assert_eq!(doc.get_style_property(id, "place-content").as_deref(), Some("last baseline"));
        assert_eq!(doc.remove_style_property(id, "place-items").as_deref(), Some("safe center"));
        assert!(doc.get_style_property(id, "align-items").is_none());
        assert!(doc.get_style_property(id, "justify-items").is_none());
        doc.set_style_property(id, "place-self", "inherit");
        assert_eq!(doc.get_style_property(id, "align-self").as_deref(), Some("inherit"));
        doc.set_style_property(id, "place-self", "var(--position)");
        assert_eq!(doc.get_style_property(id, "place-self").as_deref(), Some("var(--position)"));
        assert_eq!(doc.get_style_property(id, "align-self").as_deref(), Some(""));
    }

    #[test]
    fn box_alignment_html_cascade_legacy_children_and_generated_before() {
        let doc = crate::tests::harness::parse_and_layout(r#"
            <style>
                #parent { justify-items: legacy center }
                #normal { justify-items: normal }
                #initial { justify-items: initial }
                #inherit { justify-items: inherit }
                #parent::before { content: "marker"; display: block }
            </style>
            <div id=parent><div id=implicit></div><div id=normal></div>
                <div id=initial></div><div id=inherit></div></div>
        "#, 300.0);
        for (id, expected) in [
            ("parent", "legacy center"), ("implicit", "legacy center"),
            ("normal", "normal"), ("initial", "legacy center"),
            ("inherit", "legacy center"),
        ] {
            let style = doc.get_computed_style(doc.get_element_by_id(id).unwrap()).unwrap();
            assert_eq!(computed_value(style, PropertyId::JustifyItems).as_deref(), Some(expected), "{id}");
        }
        let owner = doc.get_computed_style(doc.get_element_by_id("parent").unwrap()).unwrap();
        let before = owner.before_style.as_ref().expect("computed before style");
        assert_eq!(computed_value(before, PropertyId::JustifyItems).as_deref(), Some("legacy center"));
        let generated = crate::tests::harness::find_box(&doc.root, &|node| node.tag == "::before")
            .expect("generated before box must survive layout");
        assert_eq!(generated.text_content(), "marker");
        assert_eq!(computed_value(&generated.style, PropertyId::JustifyItems).as_deref(), Some("legacy center"));
    }

    #[test]
    fn box_alignment_cascade_variables_inherit_and_initial_copy_complete_state() {
        let mut doc = crate::parse_html("<style>#parent{--position:unsafe self-end;place-items:var(--position)}\
            #child{place-items:inherit}#reset{place-items:safe center;place-items:initial}</style>\
            <div id=parent><div id=child></div><div id=reset></div></div>");
        crate::layout::LayoutEngine::new().layout(&mut doc, 300.0);
        for id in ["parent", "child"] {
            let style = doc.get_computed_style(doc.get_element_by_id(id).unwrap()).unwrap();
            for property in [PropertyId::AlignItems, PropertyId::JustifyItems] {
                assert_eq!(computed_value(style, property).as_deref(), Some("unsafe self-end"), "{id}");
            }
        }
        let style = doc.get_computed_style(doc.get_element_by_id("reset").unwrap()).unwrap();
        assert_eq!(computed_value(style, PropertyId::AlignItems).as_deref(), Some("normal"));
        assert_eq!(computed_value(style, PropertyId::JustifyItems).as_deref(), Some("normal"));
        assert_eq!(style.layout.align_safety & (AlignmentProperty::AlignItems.safety_bit()
            | AlignmentProperty::JustifyItems.safety_bit()), 0);
    }
}
