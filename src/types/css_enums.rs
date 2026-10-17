//! The CSS keyword enums — display, position, float, fonts, text.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

// ─── CSS Enums ───────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Display {
    None,
    Block,
    Inline,
    InlineBlock,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    Table,
    TableRow,
    TableCell,
    TableHeaderCell,
    TableRowGroup,
    TableHeaderGroup,
    TableFooterGroup,
    TableColumnGroup,
    TableColumn,
    TableCaption,
    ListItem,
    Ruby,
    RubyText,
    FlowRoot,
    Contents,
}

impl Default for Display {
    fn default() -> Self {
        Self::Inline
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
    Sticky,
}

impl Default for Position {
    fn default() -> Self {
        Self::Static
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Float {
    None,
    Left,
    Right,
    InlineStart,
    InlineEnd,
}

impl Default for Float {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Clear {
    None,
    Left,
    Right,
    Both,
    InlineStart,
    InlineEnd,
}

impl Default for Clear {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Direction {
    LTR,
    RTL,
}

impl Default for Direction {
    fn default() -> Self {
        Self::LTR
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BoxDecorationBreak {
    #[default]
    Slice,
    Clone,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SvgMaskType {
    #[default]
    Luminance,
    Alpha,
}

impl SvgMaskType {
    pub fn parse(value: &str) -> Option<Self> {
        [Self::Luminance, Self::Alpha].into_iter()
            .find(|mode| crate::css::syntax::keyword_eq(value, mode.as_css_str()))
    }

    pub const fn as_css_str(self) -> &'static str {
        match self { Self::Luminance => "luminance", Self::Alpha => "alpha" }
    }
}

impl BoxDecorationBreak {
    pub fn parse(value: &str) -> Option<Self> {
        [Self::Slice, Self::Clone].into_iter()
            .find(|mode| crate::css::syntax::keyword_eq(value, mode.as_css_str()))
    }

    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Slice => "slice",
            Self::Clone => "clone",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageRendering {
    #[default]
    Auto,
    Smooth,
    HighQuality,
    CrispEdges,
    Pixelated,
    WebkitOptimizeContrast,
    OptimizeSpeed,
    OptimizeQuality,
}

impl ImageRendering {
    pub fn parse(value: &str) -> Option<Self> {
        [Self::Auto, Self::Smooth, Self::HighQuality, Self::CrispEdges,
            Self::Pixelated, Self::WebkitOptimizeContrast, Self::OptimizeSpeed,
            Self::OptimizeQuality].into_iter()
            .find(|mode| crate::css::syntax::keyword_eq(value, mode.as_css_str()))
    }

    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Smooth => "smooth",
            Self::HighQuality => "high-quality",
            Self::CrispEdges => "crisp-edges",
            Self::Pixelated => "pixelated",
            Self::WebkitOptimizeContrast => "-webkit-optimize-contrast",
            Self::OptimizeSpeed => "optimizeSpeed",
            Self::OptimizeQuality => "optimizeQuality",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BorderStyle {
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

impl Default for BorderStyle {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Overflow {
    Visible,
    Hidden,
    Clip,
    Scroll,
    Auto,
}
impl Overflow {
    pub(crate) fn allows_programmatic_scroll(self) -> bool {
        matches!(self, Self::Hidden | Self::Scroll | Self::Auto)
    }
}

impl Default for Overflow {
    fn default() -> Self {
        Self::Visible
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WhiteSpace {
    Normal,
    Nowrap,
    Pre,
    PreWrap,
    BreakSpaces,
    PreLine,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TabSize {
    Number(f32),
    Length(CssLength),
}

impl TabSize {
    pub const INITIAL: Self = Self::Number(8.0);
}

impl Default for TabSize {
    fn default() -> Self {
        Self::INITIAL
    }
}

impl Default for WhiteSpace {
    fn default() -> Self {
        Self::Normal
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WordBreak {
    Normal,
    BreakAll,
    KeepAll,
    BreakWord,
}

impl Default for WordBreak {
    fn default() -> Self {
        Self::Normal
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OverflowWrap {
    Normal,
    BreakWord,
    Anywhere,
}

impl Default for OverflowWrap {
    fn default() -> Self {
        Self::Normal
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FontWeight {
    Normal,
    Bold,
    Value(u16),
}

impl Default for FontWeight {
    fn default() -> Self {
        Self::Normal
    }
}

impl FontWeight {
    pub(crate) fn with_weight_axis(self, settings: &[(String, f32)]) -> Self {
        settings.iter().rev().find(|(tag, _)| tag == "wght")
            .map_or(self, |(_, value)| Self::Value(*value as u16))
    }

    pub fn value(&self) -> u16 {
        match self {
            FontWeight::Normal => 400,
            FontWeight::Bold => 700,
            FontWeight::Value(v) => *v,
        }
    }
    pub fn is_bold(&self) -> bool {
        self.value() >= 600
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FontStyle {
    Normal,
    Italic,
    Oblique,
}

impl Default for FontStyle {
    fn default() -> Self {
        Self::Normal
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TextAlign {
    Left,
    Right,
    Center,
    Justify,
    Start,
    End,
}

impl Default for TextAlign {
    fn default() -> Self {
        Self::Left
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum VerticalAlign {
    Baseline,
    Top,
    Middle,
    Bottom,
    TextTop,
    TextBottom,
    Sub,
    Super,
    Length(CssLength),
}

impl Default for VerticalAlign {
    fn default() -> Self {
        Self::Baseline
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TextTransform {
    None,
    Uppercase,
    Lowercase,
    Capitalize,
    FullWidth,
    FullSizeKana,
    MathAuto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextUnderlinePosition {
    Auto,
    FromFont,
    Under,
    Left,
    Right,
    FromFontLeft,
    FromFontRight,
    UnderLeft,
    UnderRight,
}

impl Default for TextUnderlinePosition {
    fn default() -> Self {
        Self::Auto
    }
}

impl Default for TextTransform {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct TextDecoration {
    /// Retained for computed serialization; UAs need not animate blinking.
    pub blink: bool,
    pub underline: bool,
    pub overline: bool,
    pub strikethrough: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ListStyleType {
    None,
    String,
    Disc,
    Circle,
    Square,
    Decimal,
    DecimalLeadingZero,
    Numeric(&'static str),
    LowerAlpha,
    UpperAlpha,
    LowerLatin,
    UpperLatin,
    LowerRoman,
    UpperRoman,
    LowerGreek,
    Armenian,
    UpperArmenian,
    LowerArmenian,
    Georgian,
    Hebrew,
    Hiragana,
    Katakana,
    HiraganaIroha,
    KatakanaIroha,
    CjkDecimal,
    DisclosureOpen,
    DisclosureClosed,
}

impl ListStyleType {
    pub(crate) fn css_keyword(self) -> Option<&'static str> {
        Some(match self {
            Self::String => return None,
            Self::None => "none",
            Self::Disc => "disc",
            Self::Circle => "circle",
            Self::Square => "square",
            Self::Decimal => "decimal",
            Self::DecimalLeadingZero => "decimal-leading-zero",
            Self::Numeric(name) => name,
            Self::LowerAlpha => "lower-alpha",
            Self::UpperAlpha => "upper-alpha",
            Self::LowerLatin => "lower-latin",
            Self::UpperLatin => "upper-latin",
            Self::LowerRoman => "lower-roman",
            Self::UpperRoman => "upper-roman",
            Self::LowerGreek => "lower-greek",
            Self::Armenian => "armenian",
            Self::UpperArmenian => "upper-armenian",
            Self::LowerArmenian => "lower-armenian",
            Self::Georgian => "georgian",
            Self::Hebrew => "hebrew",
            Self::Hiragana => "hiragana",
            Self::Katakana => "katakana",
            Self::HiraganaIroha => "hiragana-iroha",
            Self::KatakanaIroha => "katakana-iroha",
            Self::CjkDecimal => "cjk-decimal",
            Self::DisclosureOpen => "disclosure-open",
            Self::DisclosureClosed => "disclosure-closed",
        })
    }
}

impl Default for ListStyleType {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ListStylePosition {
    Outside,
    Inside,
}

impl Default for ListStylePosition {
    fn default() -> Self {
        Self::Outside
    }
}
