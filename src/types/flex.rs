//! Flex container and item enums.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

// ─── Flex / Grid ─────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FlexDirection {
    Row,
    RowReverse,
    Column,
    ColumnReverse,
}

impl Default for FlexDirection {
    fn default() -> Self {
        Self::Row
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FlexWrap {
    Nowrap,
    Wrap,
    WrapReverse,
    /// `balance` / `wrap balance` (css-flexbox-2 §5.2): multi-line, with the
    /// line breaks chosen to make the lines as equal as possible.
    Balance,
    /// `wrap-reverse balance`.
    BalanceReverse,
}

impl FlexWrap {
    /// Lines stack from cross-end to cross-start (`wrap-reverse`).
    pub fn is_reverse(self) -> bool {
        matches!(self, Self::WrapReverse | Self::BalanceReverse)
    }

    /// A balanced flex container (css-flexbox-2 §9.7).
    pub fn is_balance(self) -> bool {
        matches!(self, Self::Balance | Self::BalanceReverse)
    }

    /// `nowrap | [ wrap | wrap-reverse ] || balance`, ASCII case-insensitive.
    pub fn parse(value: &str) -> Option<Self> {
        let mut words = value.split_ascii_whitespace();
        let (first, second) = (words.next()?, words.next());
        if words.next().is_some() { return None; }
        let word = |w: &str| match w.to_ascii_lowercase().as_str() {
            "nowrap" => Some(0u8),
            "wrap" => Some(1),
            "wrap-reverse" => Some(2),
            "balance" => Some(3),
            _ => None,
        };
        let a = word(first)?;
        let Some(second) = second else {
            return Some([Self::Nowrap, Self::Wrap, Self::WrapReverse, Self::Balance][a as usize]);
        };
        let b = word(second)?;
        match (a.min(b), a.max(b)) {
            (1, 3) => Some(Self::Balance),
            (2, 3) => Some(Self::BalanceReverse),
            _ => None,
        }
    }

    /// The computed value in canonical (grammar) order.
    pub fn as_css(self) -> &'static str {
        match self {
            Self::Nowrap => "nowrap",
            Self::Wrap => "wrap",
            Self::WrapReverse => "wrap-reverse",
            Self::Balance => "balance",
            Self::BalanceReverse => "wrap-reverse balance",
        }
    }
}

impl Default for FlexWrap {
    fn default() -> Self {
        Self::Nowrap
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AlignItems {
    Stretch,
    FlexStart,
    FlexEnd,
    Center,
    Baseline,
    /// `last baseline` — aligns the items' LAST baselines and packs the group
    /// against the cross-END edge (Box Alignment §4.1).
    LastBaseline,
}

impl Default for AlignItems {
    fn default() -> Self {
        Self::Stretch
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AlignSelf {
    Auto,
    Stretch,
    FlexStart,
    FlexEnd,
    Center,
    Baseline,
    /// `last baseline` — see `AlignItems::LastBaseline`.
    LastBaseline,
}

impl Default for AlignSelf {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum JustifyContent {
    Normal,
    FlexStart,
    FlexEnd,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
    /// `left` / `right` are PHYSICAL (Box Alignment §5). They do not swap with
    /// `row-reverse` the way `flex-start` / `flex-end` do, so they need their
    /// own variants rather than mapping onto the flex-relative pair.
    Left,
    Right,
}

impl Default for JustifyContent {
    fn default() -> Self {
        Self::Normal
    }
}
