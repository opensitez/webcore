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
    InlineTable,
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WhiteSpaceCollapse {
    #[default]
    Collapse,
    Preserve,
    PreserveBreaks,
    PreserveSpaces,
    BreakSpaces,
}

impl WhiteSpaceCollapse {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Collapse => "collapse",
            Self::Preserve => "preserve",
            Self::PreserveBreaks => "preserve-breaks",
            Self::PreserveSpaces => "preserve-spaces",
            Self::BreakSpaces => "break-spaces",
        }
    }

    pub const fn preserves_spaces(self) -> bool {
        matches!(self, Self::Preserve | Self::PreserveSpaces | Self::BreakSpaces)
    }

    pub const fn preserves_breaks(self) -> bool {
        matches!(self, Self::Preserve | Self::PreserveBreaks | Self::BreakSpaces)
    }

    pub const fn preserves_tabs(self) -> bool {
        matches!(self, Self::Preserve | Self::BreakSpaces)
    }

    pub const fn is_break_spaces(self) -> bool {
        matches!(self, Self::BreakSpaces)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextWrapMode {
    #[default]
    Wrap,
    Nowrap,
}

impl TextWrapMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Wrap => "wrap",
            Self::Nowrap => "nowrap",
        }
    }

    pub const fn allows_wrap(self) -> bool {
        matches!(self, Self::Wrap)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextWrapStyle {
    #[default]
    Auto,
    Balance,
    Stable,
    Pretty,
}

impl TextWrapStyle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Balance => "balance",
            Self::Stable => "stable",
            Self::Pretty => "pretty",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct WhiteSpace {
    pub collapse: WhiteSpaceCollapse,
    pub wrap_mode: TextWrapMode,
}

impl WhiteSpace {
    // Preserve the legacy public keyword API while retaining independent axes.
    #[allow(non_upper_case_globals)]
    pub const Normal: Self = Self { collapse: WhiteSpaceCollapse::Collapse, wrap_mode: TextWrapMode::Wrap };
    #[allow(non_upper_case_globals)]
    pub const Nowrap: Self = Self { collapse: WhiteSpaceCollapse::Collapse, wrap_mode: TextWrapMode::Nowrap };
    #[allow(non_upper_case_globals)]
    pub const Pre: Self = Self { collapse: WhiteSpaceCollapse::Preserve, wrap_mode: TextWrapMode::Nowrap };
    #[allow(non_upper_case_globals)]
    pub const PreWrap: Self = Self { collapse: WhiteSpaceCollapse::Preserve, wrap_mode: TextWrapMode::Wrap };
    #[allow(non_upper_case_globals)]
    pub const PreLine: Self = Self { collapse: WhiteSpaceCollapse::PreserveBreaks, wrap_mode: TextWrapMode::Wrap };
    #[allow(non_upper_case_globals)]
    pub const BreakSpaces: Self = Self { collapse: WhiteSpaceCollapse::BreakSpaces, wrap_mode: TextWrapMode::Wrap };

    pub const fn preserves_spaces(self) -> bool {
        self.collapse.preserves_spaces()
    }

    pub const fn preserves_breaks(self) -> bool {
        self.collapse.preserves_breaks()
    }

    pub const fn preserves_tabs(self) -> bool {
        self.collapse.preserves_tabs()
    }

    pub const fn allows_wrap(self) -> bool {
        self.wrap_mode.allows_wrap()
    }

    pub const fn is_break_spaces(self) -> bool {
        self.collapse.is_break_spaces()
    }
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WordBreak {
    Normal,
    BreakAll,
    KeepAll,
    BreakWord,
    /// css-text-4 §5.2 `manual`: `normal` without lexical breaking (class
    /// SA resolves to AL).
    Manual,
    /// css-text-4 §5.2 `auto-phrase`: `normal`, kept together by phrase
    /// in Japanese (`layout::auto_phrase`).
    AutoPhrase,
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
    /// css-text-decor-4 `spelling-error` / `grammar-error`: UA-styled
    /// diagnostic lines that exclude every other line keyword.
    pub spelling_error: bool,
    pub grammar_error: bool,
}

impl TextDecoration {
    /// Whether any decoration line is drawn (`blink` draws nothing).
    pub fn has_lines(&self) -> bool {
        self.underline || self.overline || self.strikethrough || self.spelling_error || self.grammar_error
    }

    /// Adds the lines of a decorating ancestor (css-text-decor-3 §2.1).
    pub fn merge_lines_from(&mut self, parent: &Self) {
        self.underline |= parent.underline;
        self.overline |= parent.overline;
        self.strikethrough |= parent.strikethrough;
        self.spelling_error |= parent.spelling_error;
        self.grammar_error |= parent.grammar_error;
    }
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

/// `continue` (css-overflow-4 §5.4). `discard` and `collapse` both end the
/// box after its `max-lines` line here; there is no fragmentation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverflowContinue { #[default] Auto, Discard, Collapse, WebkitLegacy }

impl OverflowContinue {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        let keyword = crate::css::syntax::keyword_token(value.trim())?;
        [Self::Auto, Self::Discard, Self::Collapse, Self::WebkitLegacy].into_iter()
            .find(|candidate| keyword.eq_ignore_ascii_case(candidate.as_css_str()))
    }
    pub(crate) fn as_css_str(self) -> &'static str {
        match self {
            // css-overflow-4 renamed the initial `auto` to `normal` (WPT
            // `continue-valid`/`-invalid`).
            Self::Auto => "normal", Self::Discard => "discard", Self::Collapse => "collapse",
            Self::WebkitLegacy => "-webkit-legacy",
        }
    }
}

/// `block-ellipsis` (css-overflow-4 §5.3), inherited.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum BlockEllipsis { #[default] NoEllipsis, Auto, String(Box<str>) }

impl BlockEllipsis {
    /// The marker for the last line before a clamp, if any. An empty string
    /// is none: it displaces no content (WPT `block-ellipsis-024`).
    pub(crate) fn marker(&self) -> Option<&str> {
        match self {
            Self::NoEllipsis => None,
            Self::Auto => Some("…"),
            Self::String(text) => (!text.is_empty()).then_some(text),
        }
    }
}

/// css-text-3 §5.3 `line-break` (inherited): `auto | loose | normal | strict | anywhere`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineBreak {
    #[default]
    Auto,
    Loose,
    Normal,
    Strict,
    Anywhere,
}

impl LineBreak {
    pub fn parse(value: &str) -> Option<Self> {
        [Self::Auto, Self::Loose, Self::Normal, Self::Strict, Self::Anywhere].into_iter()
            .find(|mode| crate::css::syntax::keyword_eq(value.trim(), mode.as_css_str()))
    }

    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Loose => "loose",
            Self::Normal => "normal",
            Self::Strict => "strict",
            Self::Anywhere => "anywhere",
        }
    }
}

/// SVG 2 / css-inline `text-rendering` (inherited):
/// `auto | optimizeSpeed | optimizeLegibility | geometricPrecision`.
/// Serialized lowercase, as Chrome 155 does (keywords are ASCII
/// case-insensitive).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextRendering {
    #[default]
    Auto,
    OptimizeSpeed,
    OptimizeLegibility,
    GeometricPrecision,
}

impl TextRendering {
    pub fn parse(value: &str) -> Option<Self> {
        [Self::Auto, Self::OptimizeSpeed, Self::OptimizeLegibility, Self::GeometricPrecision].into_iter()
            .find(|mode| crate::css::syntax::keyword_eq(value.trim(), mode.as_css_str()))
    }

    pub const fn as_css_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::OptimizeSpeed => "optimizespeed",
            Self::OptimizeLegibility => "optimizelegibility",
            Self::GeometricPrecision => "geometricprecision",
        }
    }
}

/// Pointer Events 3 §9 `touch-action` (not inherited):
/// `auto | none | [ [pan-x | pan-left | pan-right] || [pan-y | pan-up | pan-down] || pinch-zoom ] | manipulation`.
/// Bits: x axis in 0..=1 (1 pan-x, 2 pan-left, 3 pan-right), y axis in 2..=3
/// (1 pan-y, 2 pan-up, 3 pan-down), bit 4 pinch-zoom, bit 5 none, bit 6
/// manipulation; all clear is `auto`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TouchAction(u8);

impl TouchAction {
    const PINCH: u8 = 1 << 4;
    const NONE: u8 = 1 << 5;
    const MANIPULATION: u8 = 1 << 6;
    pub const AUTO: Self = Self(0);

    pub fn parse(value: &str) -> Option<Self> {
        let words: Vec<String> = value.split_ascii_whitespace().map(|w| w.to_ascii_lowercase()).collect();
        match words.as_slice() {
            [] => return None,
            [one] if one == "auto" => return Some(Self::AUTO),
            [one] if one == "none" => return Some(Self(Self::NONE)),
            [one] if one == "manipulation" => return Some(Self(Self::MANIPULATION)),
            _ => {}
        }
        let (mut x, mut y, mut pinch) = (0u8, 0u8, false);
        for word in &words {
            let (slot, code) = match word.as_str() {
                "pan-x" => (&mut x, 1),
                "pan-left" => (&mut x, 2),
                "pan-right" => (&mut x, 3),
                "pan-y" => (&mut y, 1),
                "pan-up" => (&mut y, 2),
                "pan-down" => (&mut y, 3),
                "pinch-zoom" if !pinch => { pinch = true; continue; }
                _ => return None,
            };
            if *slot != 0 {
                return None;
            }
            *slot = code;
        }
        Some(Self(x | (y << 2) | if pinch { Self::PINCH } else { 0 }))
    }

    /// The canonical serialization (x keyword, y keyword, pinch-zoom). The
    /// computed value is as specified (Pointer Events 3); Chrome 155 instead
    /// computes `pan-x pan-y pinch-zoom` to `manipulation`.
    pub fn to_css(self) -> String {
        if self.0 == 0 {
            return "auto".into();
        }
        if self.0 & Self::NONE != 0 {
            return "none".into();
        }
        if self.0 & Self::MANIPULATION != 0 {
            return "manipulation".into();
        }
        let mut parts: Vec<&str> = Vec::new();
        match self.0 & 3 { 1 => parts.push("pan-x"), 2 => parts.push("pan-left"), 3 => parts.push("pan-right"), _ => {} }
        match (self.0 >> 2) & 3 { 1 => parts.push("pan-y"), 2 => parts.push("pan-up"), 3 => parts.push("pan-down"), _ => {} }
        if self.0 & Self::PINCH != 0 {
            parts.push("pinch-zoom");
        }
        parts.join(" ")
    }

    pub const fn is_none(self) -> bool {
        self.0 & Self::NONE != 0
    }
}
