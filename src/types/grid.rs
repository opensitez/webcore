//! Box sizing, align-content and grid track types.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

// ─── New types for BoxSizing, AlignContent, Grid ─────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BoxSizing {
    ContentBox,
    BorderBox,
}
impl Default for BoxSizing {
    fn default() -> Self {
        Self::ContentBox
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AlignContent {
    Stretch,
    FlexStart,
    FlexEnd,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}
impl Default for AlignContent {
    fn default() -> Self {
        Self::Stretch
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GridAutoFlow {
    Row,
    RowDense,
    Column,
    ColumnDense,
}
impl Default for GridAutoFlow {
    fn default() -> Self {
        Self::Row
    }
}

/// css-grid-3 §4.2 `flow-tolerance` (the draft's `fit-tolerance`):
/// `normal | <length-percentage [0,∞]> | infinite`.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum FlowTolerance {
    #[default]
    Normal,
    Infinite,
    Length(CssLength),
}

/// `grid-lanes-direction: normal | [ row | column ] [ fill-reverse || track-reverse ]?`
/// (WPT `css-grid/grid-lanes/tentative/parsing`). `axis`: 0 `normal`, 1
/// `row` (row lanes, items stack in the inline axis), 2 `column`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct GridLanesDirection {
    pub axis: u8,
    pub fill_reverse: bool,
    pub track_reverse: bool,
}

impl GridLanesDirection {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        let mut words = value.split_ascii_whitespace().map(str::to_ascii_lowercase);
        let first = words.next()?;
        let axis = match first.as_str() {
            "normal" => return words.next().is_none().then_some(Self::default()),
            "row" => 1,
            "column" => 2,
            _ => return None,
        };
        let mut direction = Self { axis, ..Self::default() };
        for word in words {
            let flag = match word.as_str() {
                "fill-reverse" => &mut direction.fill_reverse,
                "track-reverse" => &mut direction.track_reverse,
                _ => return None,
            };
            if *flag { return None; }
            *flag = true;
        }
        Some(direction)
    }

    pub(crate) fn css(self) -> String {
        let mut out = String::from(match self.axis { 1 => "row", 2 => "column", _ => return "normal".into() });
        if self.fill_reverse { out.push_str(" fill-reverse"); }
        if self.track_reverse { out.push_str(" track-reverse"); }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GridTrackKind {
    Fixed,
    Percent,
    Fractional,
    Auto,
    MinMax,
    MinContent,
    MaxContent,
    FitContent,
    Subgrid,
    Calc,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GridTrackSize {
    pub kind: GridTrackKind,
    pub value: f32,
    pub min_kind: GridTrackKind,
    pub min_value: f32,
    pub min_calc_length: Option<CssLength>,
    pub max_kind: GridTrackKind,
    pub max_value: f32,
    pub max_calc_length: Option<CssLength>,
    /// For `Calc` kind: the full CssLength for deferred resolution.
    pub calc_length: Option<CssLength>,
}

impl Default for GridTrackSize {
    fn default() -> Self {
        Self {
            kind: GridTrackKind::Auto,
            value: 0.0,
            min_kind: GridTrackKind::Auto,
            min_value: 0.0,
            min_calc_length: None,
            max_kind: GridTrackKind::Auto,
            max_value: 0.0,
            max_calc_length: None,
            calc_length: None,
        }
    }
}

impl GridTrackSize {
    pub fn fixed(px: f32) -> Self {
        Self {
            kind: GridTrackKind::Fixed,
            value: px,
            ..Default::default()
        }
    }
    pub fn percent(pct: f32) -> Self {
        Self {
            kind: GridTrackKind::Percent,
            value: pct,
            ..Default::default()
        }
    }
    pub fn fr(fr: f32) -> Self {
        Self {
            kind: GridTrackKind::Fractional,
            value: fr,
            ..Default::default()
        }
    }
    pub fn auto() -> Self {
        Self::default()
    }
    pub fn subgrid() -> Self {
        Self {
            kind: GridTrackKind::Subgrid,
            ..Default::default()
        }
    }
    pub fn is_auto(&self) -> bool {
        self.kind == GridTrackKind::Auto
    }
    pub fn is_none(&self) -> bool {
        self.kind == GridTrackKind::Auto && self.value == 0.0
    }
    pub fn is_subgrid(&self) -> bool {
        self.kind == GridTrackKind::Subgrid
    }
}
