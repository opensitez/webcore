//! `CssValue` — a pre-parsed declaration value.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

// ─── CSS Value (pre-parsed declaration value) ───────────────────────────────

/// Pre-parsed CSS declaration value. Produced during stylesheet compilation
/// so the cascade never re-parses strings. The `Raw` variant is the fallback
/// for values that haven't been converted to typed form yet, or for values
/// containing `var()` references that must be resolved at cascade time.
#[derive(Clone, Debug)]
pub enum CssValue {
    /// A pre-parsed length value (px, em, %, calc, min, max, clamp, auto, etc.)
    Length(CssLength),
    /// A pre-parsed color value.
    Color(Color),
    /// Shared parsed shadow layers; lengths and currentColor resolve per element.
    Shadows(std::sync::Arc<[crate::css::ShadowValue]>),
    /// Checked unprefixed paint declarations, shared across cascade targets.
    PreparedPaint(std::sync::Arc<crate::css::PreparedPaint>),
    /// Checked grid/template/area declarations, shared across cascade targets.
    PreparedGridTemplate(std::sync::Arc<crate::css::grid_parse::PreparedGridTemplate>),
    PreparedGridPlacement(std::sync::Arc<crate::css::grid_parse::PreparedGridPlacement>),
    PaintOrder(crate::types::PaintOrder),
    BoxAlignment(crate::css::box_alignment::AlignmentDeclaration),
    TextDecoration(std::sync::Arc<crate::css::value_parse::PreparedTextDecoration>),
    TextDecorationLine(TextDecoration),
    TextDecorationStyle(TextDecorationStyle),
    TextDecorationThicknessFromFont,
    /// Shared checked origin components, resolved against each element's box.
    TransformOrigin(std::sync::Arc<TransformOrigin>),
    Content(std::sync::Arc<CssContentValue>),
    LengthPair(std::sync::Arc<[CssLength; 2]>),
    /// Shared checked distance lists, including SVG dash patterns.
    LengthList(std::sync::Arc<[CssLength]>),
    /// A numeric value (opacity, flex-grow, flex-shrink, etc.)
    Number(f32),
    /// An integer value (z-index, order, column-count, etc.)
    Integer(i32),
    /// Number-typed calculation awaiting the element's computed length context.
    IntegerCalculation(std::sync::Arc<CalcNode>),
    /// Opacity calculation and whether its result has percentage type.
    OpacityCalculation(std::sync::Arc<CalcNode>, bool),
    /// Pre-parsed keyword enums — avoids string matching during cascade.
    Display(Display),
    Position(Position),
    Float(Float),
    Clear(Clear),
    BoxSizing(BoxSizing),
    Overflow(Overflow),
    /// visibility: true=visible, false=hidden
    Visible(bool),
    TextAlign(TextAlign),
    TextTransform(TextTransform),
    WhiteSpace(WhiteSpace),
    WhiteSpaceCollapse(WhiteSpaceCollapse),
    TextWrapMode(TextWrapMode),
    TextWrapStyle(TextWrapStyle),
    TextWrap(TextWrapMode, TextWrapStyle),
    FontWeight(FontWeight),
    FontStyle(FontStyle),
    FlexDirection(FlexDirection),
    FlexWrap(FlexWrap),
    AlignItems(AlignItems),
    AlignSelf(AlignSelf),
    AlignContent(AlignContent),
    JustifyContent(JustifyContent),
    ListStyleType(ListStyleType),
    ListStylePosition(ListStylePosition),
    WordBreak(WordBreak),
    OverflowWrap(OverflowWrap),
    Hyphens(Hyphens),
    BorderStyle(BorderStyleValue),
    VerticalAlign(VerticalAlign),
    CaptionSide(CaptionSide),
    /// Global CSS keyword.
    Inherit,
    Initial,
    Unset,
    Revert,
    RevertLayer,
    /// css-cascade-6 `revert-rule`: the declaration acts as absent.
    RevertRule,
    /// Unparsed string — fallback for complex values, var() references,
    /// and properties that haven't been converted to typed form yet.
    Raw(String),
}

/// Border-style single value (not the shorthand).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BorderStyleValue {
    None,
    Hidden,
    Solid,
    Dashed,
    Dotted,
    Double,
    Groove,
    Ridge,
    Inset,
    Outset,
}

impl CssValue {
    /// Extract the raw string for var() resolution and backward-compat paths.
    /// Returns the string for Raw values, empty string for typed values
    /// (typed values don't contain var() references).
    pub fn raw_str(&self) -> &str {
        match self {
            CssValue::Raw(s) => s.as_str(),
            CssValue::Content(value) => &value.source,
            _ => "",
        }
    }

    /// Check if this value contains a var() reference (only possible in Raw).
    pub fn has_var(&self) -> bool {
        match self {
            CssValue::Raw(s) => s.contains("var("),
            _ => false,
        }
    }
}
