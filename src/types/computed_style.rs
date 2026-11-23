//! `ComputedStyle` — the resolved property set for one element.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use super::style_group::StyleGroup;

/// Local ownership for inherited CSS properties. The second word currently
/// holds newly added inherited properties after the original 128 slots fill.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct InheritedPropertyMask {
    pub low: u128,
    pub high: u128,
}

impl InheritedPropertyMask {
    pub const EMPTY: Self = Self { low: 0, high: 0 };
    pub const fn bit(index: usize) -> Self {
        if index < 128 { Self { low: 1u128 << index, high: 0 } }
        else { Self { low: 0, high: 1u128 << (index - 128) } }
    }
    pub const fn is_empty(self) -> bool { self.low == 0 && self.high == 0 }
    pub const fn intersects(self, other: Self) -> bool { (self.low & other.low) != 0 || (self.high & other.high) != 0 }
}

impl std::ops::BitOr for InheritedPropertyMask {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self { Self { low: self.low | rhs.low, high: self.high | rhs.high } }
}
impl std::ops::BitOrAssign for InheritedPropertyMask {
    fn bitor_assign(&mut self, rhs: Self) { self.low |= rhs.low; self.high |= rhs.high; }
}
impl std::ops::BitAnd for InheritedPropertyMask {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self { Self { low: self.low & rhs.low, high: self.high & rhs.high } }
}
impl std::ops::BitAndAssign for InheritedPropertyMask {
    fn bitand_assign(&mut self, rhs: Self) { self.low &= rhs.low; self.high &= rhs.high; }
}
impl std::ops::BitAnd<&InheritedPropertyMask> for InheritedPropertyMask {
    type Output = Self;
    fn bitand(self, rhs: &InheritedPropertyMask) -> Self { self & *rhs }
}
impl std::ops::Not for InheritedPropertyMask {
    type Output = Self;
    fn not(self) -> Self { Self { low: !self.low, high: !self.high } }
}
impl PartialEq<u8> for InheritedPropertyMask {
    fn eq(&self, other: &u8) -> bool { *other == 0 && self.is_empty() }
}
impl PartialEq<InheritedPropertyMask> for u8 {
    fn eq(&self, other: &InheritedPropertyMask) -> bool { *self == 0 && other.is_empty() }
}
impl PartialEq<i32> for InheritedPropertyMask {
    fn eq(&self, other: &i32) -> bool { *other == 0 && self.is_empty() }
}
impl PartialEq<InheritedPropertyMask> for i32 {
    fn eq(&self, other: &InheritedPropertyMask) -> bool { *self == 0 && other.is_empty() }
}

#[cfg(test)]
#[path = "../tests/test_font_synthesis.rs"]
mod font_synthesis_tests;

#[derive(Clone, Debug, PartialEq)]
pub enum GeneratedContentPart {
    Text(String),
    Image(String),
    /// A `<gradient>` image, kept as its source text (css-content-3 `<image>`).
    Gradient(String),
    CounterImage(String),
    Quote { open: bool, emit: bool },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SvgFilterColorInterpolation {
    Auto,
    Srgb,
    #[default]
    LinearRgb,
}

impl SvgFilterColorInterpolation {
    pub fn parse(value: &str) -> Option<Self> {
        if crate::css::syntax::keyword_eq(value, "auto") { Some(Self::Auto) }
        else if crate::css::syntax::keyword_eq(value, "sRGB") { Some(Self::Srgb) }
        else if crate::css::syntax::keyword_eq(value, "linearRGB") { Some(Self::LinearRgb) }
        else { None }
    }

    pub fn as_css(self) -> &'static str {
        match self { Self::Auto => "auto", Self::Srgb => "srgb", Self::LinearRgb => "linearrgb" }
    }
}

// ─── Computed Style ───────────────────────────────────────────────────────────

pub(crate) struct OutlineGeometry {
    pub rect: Rect,
    pub width: f32,
    pub offset: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CounterReset {
    pub name: String,
    pub value: Option<i32>,
    pub reversed: bool,
    /// HTML's default reversed-list start counts owned items, not CSS counter operations.
    pub html_list_start: bool,
}

impl CounterReset {
    pub fn normal(name: impl Into<String>, value: i32) -> Self {
        Self {
            name: name.into(),
            value: Some(value),
            reversed: false,
            html_list_start: false,
        }
    }
}

/// The rarely-set half of a computed style, kept behind a `Box`.
///
/// Every field is `Vec` or `String`, so the empty value is `const` — which is
/// what lets `ComputedStyle::rare()` hand out a shared static instead of
/// allocating for the 99.3% of elements that set none of them.
pub const CURRENT_COLOR_BORDER_TOP: u16 = 1 << 0;
pub const CURRENT_COLOR_BORDER_RIGHT: u16 = 1 << 1;
pub const CURRENT_COLOR_BORDER_BOTTOM: u16 = 1 << 2;
pub const CURRENT_COLOR_BORDER_LEFT: u16 = 1 << 3;
pub const CURRENT_COLOR_OUTLINE: u16 = 1 << 4;
pub const CURRENT_COLOR_BACKGROUND: u16 = 1 << 5;
pub const CURRENT_COLOR_TEXT_DECOR: u16 = 1 << 6;
pub const CURRENT_COLOR_CARET: u16 = 1 << 7;
pub const CURRENT_COLOR_SVG_FILL: u16 = 1 << 8;
pub const CURRENT_COLOR_SVG_STROKE: u16 = 1 << 9;
pub const CURRENT_COLOR_SVG_FLOOD: u16 = 1 << 10;
pub const CURRENT_COLOR_COLUMN_RULE: u16 = 1 << 11;
pub const CURRENT_COLOR_SVG_STOP: u16 = 1 << 12;
pub const CURRENT_COLOR_SVG_LIGHTING: u16 = 1 << 13;
pub const CURRENT_COLOR_SCROLLBAR_THUMB: u16 = 1 << 14;
pub const CURRENT_COLOR_SCROLLBAR_TRACK: u16 = 1 << 15;
pub(crate) const INITIAL_BOX_CURRENT_COLOR: u16 = CURRENT_COLOR_BORDER_TOP
    | CURRENT_COLOR_BORDER_RIGHT | CURRENT_COLOR_BORDER_BOTTOM
    | CURRENT_COLOR_BORDER_LEFT | CURRENT_COLOR_COLUMN_RULE | CURRENT_COLOR_OUTLINE;
pub const SPECIFIED_SVG_FILL: u16 = 1 << 0;
pub const SPECIFIED_SVG_STROKE: u16 = 1 << 1;
pub const SPECIFIED_SVG_STROKE_WIDTH: u16 = 1 << 2;
pub const SPECIFIED_SVG_FLOOD_COLOR: u16 = 1 << 3;
pub const SPECIFIED_SVG_FLOOD_OPACITY: u16 = 1 << 4;
pub const SPECIFIED_SVG_DASHARRAY: u16 = 1 << 5;
pub const SPECIFIED_SVG_DASHOFFSET: u16 = 1 << 6;

/// The inherited font properties. Every inherited copy of them is a plain
/// field copy, so a child shares its parent's group until it sets one.
#[derive(Clone, Debug, PartialEq)]
pub struct FontGroup {
    pub font_family: String,
    pub font_size: CssLength,
    /// A keyword-derived size as a multiple of `medium` (initially 1), kept
    /// through inheritance and `em`/`%`, so a bare `monospace` family can use
    /// the 13px fixed-pitch default (Chrome/Firefox/Safari). `None` once an
    /// absolute or other relative size is set.
    pub font_size_keyword: Option<f32>,
    /// `font-size: math` is resolved during cascade finalization, then cleared.
    pub font_size_math: bool,
    /// Computed MathML script depth; a local operation is held until cascade
    /// finalization has both the inherited depth and inherited math-style.
    pub math_depth: i32,
    pub math_depth_specified: Option<MathDepthRule>,
    pub math_style: MathStyle,
    pub font_weight: FontWeight,
    pub font_style: FontStyle,
    /// The `oblique <angle>` in degrees; `None` for a bare `oblique`.
    pub font_style_oblique_angle: Option<f32>,
    pub line_height: CssLength,
    pub letter_spacing: CssLength,
    pub word_spacing: CssLength,
    pub small_caps: bool,
    pub font_variant_alternates: String,
    pub font_variant_caps: String,
    pub font_variant_east_asian: String,
    pub font_variant_emoji: String,
    /// `font-palette` (css-fonts-4 §9.1): `normal`, `light`, `dark` or a
    /// `<dashed-ident>` naming an `@font-palette-values` rule.
    pub font_palette: String,
    pub font_variant_ligatures: String,
    pub font_kerning: webcanvas::canvas::FontKerning,
    pub font_variant_numeric: String,
    pub font_variant_position: String,
    pub font_stretch: f32, // percentage 100.0 = normal
    pub font_synthesis_weight: bool,
    pub font_synthesis_style: webcanvas::fonts::FontSynthesisStyle,
    pub font_synthesis_small_caps: bool,
    pub font_synthesis_position: bool,
    /// The CJK content language (HTML `lang`/`xml:lang`, inherited), which
    /// picks the fallback face for shared CJK characters (`CjkLocale`).
    pub content_locale: CjkLocale,
    /// The content language is Dutch (`nl`, `nl-*`), whose `IJ`/`ij`
    /// digraph is one typographic letter unit for `::first-letter`
    /// (css-pseudo-4 §3.2; WPT `first-letter-digraph`).
    pub content_dutch: bool,
    /// The content language's case-mapping tailoring for `text-transform`
    /// (Turkic, Lithuanian, Greek, Dutch; css-text-3 §2.1).
    pub content_case: crate::css::case_mapping::CaseLanguage,
    /// The content language's OpenType language system tag (big-endian;
    /// 0 for the default system), for language-sensitive shaping
    /// (`fonts::face_variants`).
    pub content_ot_language: u32,
    /// The content language's primary subtag for `hyphens: auto`, packed
    /// by `layout::inline_layout::hyphenation::language_key` (0: unknown or none). Neither
    /// `content_locale` (CJK only) nor `content_ot_language` (no `en`) can
    /// name the hyphenation resource (css-text-3 §5.4).
    pub content_hyphenation: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MathStyle { #[default] Normal, Compact }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MathDepthRule { AutoAdd, Add(i32), Absolute(i32) }

/// The CJK locale of an element's content language (HTML §3.2.6.2). Chrome
/// picks fallback faces by it: under `lang=ja` CJK punctuation and Han take
/// the Japanese face that kana use (Hiragino), not the system locale's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CjkLocale {
    #[default]
    None,
    Japanese,
    SimplifiedChinese,
    TraditionalChinese,
    Korean,
}

impl CjkLocale {
    /// From a BCP 47 tag; an empty or non-CJK tag is `None`.
    pub fn from_language(tag: &str) -> Self {
        let tag = tag.trim().to_ascii_lowercase();
        let mut subtags = tag.split(['-', '_']).peekable();
        let language = subtags.next().unwrap_or("");
        if language.len() < 2 { return Self::None; }

        // BCP 47 permits up to three extended language subtags before the
        // script, as in `zh-yue-Latn`. Later extension payloads and private
        // use subtags are outside that position.
        if language.len() <= 3 {
            for _ in 0..3 {
                if subtags.next_if(|part| part.len() == 3 && part.bytes().all(|b| b.is_ascii_alphabetic())).is_none() {
                    break;
                }
            }
        }
        let script = subtags.next_if(|part| part.len() == 4 && part.bytes().all(|b| b.is_ascii_alphabetic()));
        // CSS Text 3 Appendix F uses the explicit writing system before the
        // primary language's implied system. Ainu in Katakana uses Japanese
        // conventions, and Japanese in Hangul uses Korean conventions.
        match (script, language) {
            (Some("jpan" | "hrkt" | "hira" | "kana"), _) | (None, "ja" | "jpn") => Self::Japanese,
            (Some("kore" | "hang" | "jamo"), _) | (None, "ko" | "kor") => Self::Korean,
            (Some("hant"), _) => Self::TraditionalChinese,
            (Some("hans"), _) => Self::SimplifiedChinese,
            (Some("hani" | "hanb" | "bopo"), _) | (None, "zh" | "zho" | "chi" | "cmn" | "yue") => {
                if matches!(subtags.peek().copied(), Some("tw" | "hk" | "mo")) {
                    Self::TraditionalChinese
                } else {
                    Self::SimplifiedChinese
                }
            }
            _ => Self::None,
        }
    }

    fn tag_letter(self) -> Option<char> {
        match self {
            Self::None => None,
            Self::Japanese => Some('j'),
            Self::SimplifiedChinese => Some('s'),
            Self::TraditionalChinese => Some('t'),
            Self::Korean => Some('k'),
        }
    }

    /// Splits the content-language tag off a computed `font-family` string
    /// (`FontGroup::sync_family_locale`). U+0000 never survives CSS
    /// tokenization, so an authored stack cannot start with the tag.
    pub fn split_family(raw: &str) -> (Self, &str) {
        let mut chars = raw.chars();
        if chars.next() != Some('\u{0}') { return (Self::None, raw); }
        let locale = match chars.next() {
            Some('j') => Self::Japanese,
            Some('s') => Self::SimplifiedChinese,
            Some('t') => Self::TraditionalChinese,
            Some('k') => Self::Korean,
            _ => return (Self::None, raw),
        };
        (locale, &raw[2..])
    }

    /// The faces a generic family takes under this content language, as
    /// Chrome 156 on macOS resolves them (css-fonts-4 §5 lets a UA pick
    /// generic faces per language): under `lang=ja` the default and
    /// `sans-serif` are Hiragino Kaku Gothic and `serif` Hiragino Mincho,
    /// also for Latin text. `monospace`, `cursive`, `fantasy` and
    /// `system-ui` keep their faces (Chrome maps `cursive` under `zh` to
    /// PingFang; not followed). Missing or undrawable faces fall through to
    /// the next one, then to the plain generic.
    pub fn generic_faces(self, serif: bool) -> &'static [&'static str] {
        match (self, serif) {
            (Self::None, _) => &[],
            (Self::Japanese, false) => &["Hiragino Kaku Gothic ProN", "Hiragino Sans", "Yu Gothic", "Meiryo", "Noto Sans CJK JP"],
            (Self::Japanese, true) => &["Hiragino Mincho ProN", "Yu Mincho", "MS PMincho", "Noto Serif CJK JP"],
            // macOS's own Chinese sans faces follow PingFang, which may be
            // absent or undrawable (`fonts::face_is_drawable`): Hiragino Sans
            // GB, then Heiti (STHeiti), as CoreText's cascade orders them.
            (Self::SimplifiedChinese, false) => &["PingFang SC", "Hiragino Sans GB", "Heiti SC",
                "Microsoft YaHei", "Noto Sans CJK SC"],
            (Self::SimplifiedChinese, true) => &["Songti SC", "SimSun", "Noto Serif CJK SC"],
            (Self::TraditionalChinese, false) => &["PingFang TC", "Hiragino Sans CNS", "Heiti TC",
                "Microsoft JhengHei", "Noto Sans CJK TC"],
            (Self::TraditionalChinese, true) => &["Songti TC", "PMingLiU", "Noto Serif CJK TC"],
            (Self::Korean, false) => &["Apple SD Gothic Neo", "Malgun Gothic", "Noto Sans CJK KR"],
            (Self::Korean, true) => &["AppleMyungjo", "Batang", "Noto Serif CJK KR"],
        }
    }
}

impl FontGroup {
    /// Tags `font_family` with `content_locale` when a generic `serif` or
    /// `sans-serif` (or the default face, for a stack with no generic) can
    /// be the used face, so every consumer of the family string resolves the
    /// generic per language (`css::font::font_families_for_render` inserts the
    /// language's faces before the generic). The computed value and its
    /// serialization are unchanged (`CjkLocale::split_family`). A stack that
    /// reaches another generic first (`monospace`) is left untagged.
    pub fn sync_family_locale(&mut self) {
        let (tagged, rest) = CjkLocale::split_family(&self.font_family);
        let wanted = if self.content_locale != CjkLocale::None && !rest.is_empty()
            && crate::css::font::generic_follows_language(rest) { self.content_locale } else { CjkLocale::None };
        if tagged == wanted { return; }
        let rest = rest.to_owned();
        self.font_family = match wanted.tag_letter() {
            Some(letter) => format!("\u{0}{letter}{rest}"),
            None => rest,
        };
    }

    /// `font_family` without its content-language tag.
    pub fn computed_family(&self) -> &str {
        CjkLocale::split_family(&self.font_family).1
    }
}

impl FontGroup {
    /// The properties whose inherited copy is exactly this group.
    pub const INHERITED_IDS: &[crate::css::properties::PropertyId] = {
        use crate::css::properties::PropertyId::*;
        &[FontSize, MathDepth, MathStyle, FontFamily, FontWeight, FontStyle, LineHeight, LetterSpacing, WordSpacing,
            FontVariant, FontVariantAlternates, FontVariantCaps, FontVariantEastAsian, FontVariantEmoji, FontPalette,
            FontVariantLigatures, FontKerning, FontVariantNumeric, FontVariantPosition, FontStretch,
            FontSynthesisWeight, FontSynthesisStyle, FontSynthesisSmallCaps, FontSynthesisPosition]
    };

    /// The initial group every style starts from.
    pub fn initial() -> StyleGroup<Self> {
        static INITIAL: std::sync::LazyLock<StyleGroup<FontGroup>> = std::sync::LazyLock::new(|| {
            StyleGroup::new(FontGroup {
                font_family: String::from("sans-serif"),
                font_size: CssLength::Px(ComputedStyle::INITIAL_FONT_SIZE_PX),
                font_size_keyword: Some(1.0),
                font_size_math: false,
                math_depth: 0,
                math_depth_specified: None,
                math_style: MathStyle::Normal,
                font_weight: FontWeight::Normal,
                font_style: FontStyle::Normal,
                font_style_oblique_angle: None,
                line_height: CssLength::Auto,
                letter_spacing: CssLength::Zero,
                word_spacing: CssLength::Zero,
                small_caps: false,
                font_variant_alternates: String::from("normal"),
                font_variant_caps: String::from("normal"),
                font_variant_east_asian: String::from("normal"),
                font_variant_emoji: String::from("normal"),
                font_palette: String::from("normal"),
                font_variant_ligatures: String::from("normal"),
                font_kerning: webcanvas::canvas::FontKerning::Auto,
                font_variant_numeric: String::from("normal"),
                font_variant_position: String::from("normal"),
                font_stretch: ComputedStyle::INITIAL_FONT_STRETCH_PERCENT,
                font_synthesis_weight: true,
                font_synthesis_style: webcanvas::fonts::FontSynthesisStyle::Auto,
                font_synthesis_small_caps: true,
                font_synthesis_position: true,
                content_locale: CjkLocale::None,
                content_dutch: false,
                content_case: crate::css::case_mapping::CaseLanguage::None,
                content_ot_language: 0,
                content_hyphenation: 0,
            })
        });
        INITIAL.clone()
    }
}

/// Inherited text, list, table and UI properties whose inherited copy is a
/// plain field copy, so a child shares its parent's group until it sets one.
#[derive(Clone, Debug, PartialEq)]
pub struct TextGroup {
    pub color: Color,
    pub text_align: TextAlign,
    /// `text_align` came from a legacy `-webkit-left|right|center` keyword
    /// (the UA `<center>` rule, `align` on div/table parts): besides aligning
    /// inline content it aligns block-level children with non-auto inline
    /// margins (HTML §15.3.3 "align descendants"; layout::block). Inherits
    /// with `text_align`; any other keyword clears it. Sits in padding after
    /// the one-byte `text_align`.
    pub text_align_legacy: bool,
    pub text_transform: TextTransform,
    /// `text-transform` keywords combined with `text_transform`
    /// (`case_mapping::EXTRA_FULL_WIDTH`, `EXTRA_FULL_SIZE_KANA`).
    pub text_transform_extra: u8,
    pub text_indent: CssLength,
    /// `text-indent` keywords (`css::property_defs::TEXT_INDENT_HANGING`,
    /// `TEXT_INDENT_EACH_LINE`), css-text-3 §7.1.
    pub text_indent_flags: u8,
    pub white_space: WhiteSpace,
    pub text_wrap_style: TextWrapStyle,
    pub direction: Direction,
    pub visibility: bool, // true = visible
    /// `visibility: collapse` (also `!visibility`); table tracks drop out.
    pub visibility_collapse: bool,
    pub cursor: CSSCursor,
    pub list_style_type: ListStyleType,
    /// Custom counter-style name, or decoded literal when the type is `String`.
    pub custom_list_style_type: String,
    /// How many tree scopes out from the element's own tree the declaration
    /// naming `custom_list_style_type` came from: 0 for its own tree, 1 for a
    /// `::part()` rule in the host's tree (css-scoping-1 §3.5: the name
    /// resolves in the declaration's scope, then outward).
    pub counter_style_scope: u8,
    pub list_style_position: ListStylePosition,
    pub border_collapse: bool,
    pub caption_side: CaptionSide,
    pub empty_cells_hide: bool,
    pub word_break: WordBreak,
    pub overflow_wrap: OverflowWrap,
    pub writing_mode: WritingMode,
    pub text_orientation: TextOrientation,
    pub text_combine_upright: String,
    pub hyphens: Hyphens,
    pub orphans: i32,
    pub widows: i32,
    pub pointer_events: PointerEvents,
    pub caret_color: Option<Color>,
    /// `caret-color: currentcolor` computes to the keyword and inherits as
    /// one (css-color-4 §4.4); `finalize_current_color` binds it per element.
    pub caret_current_color: bool,
    /// The second `caret-color` component (css-ui-4 §6.2.1): the colour of
    /// the character under a block caret; `None` is `auto`.
    pub caret_text_color: Option<Color>,
    /// The second component is `currentcolor`, inherited as the keyword.
    pub caret_text_current_color: bool,
    /// css-ui-4 §6.2.3 `caret-shape`.
    pub caret_shape: crate::css::caret::CaretShape,
    /// css-ui-4 §6.2.2 `caret-animation: manual` (no UA blinking).
    pub caret_animation_manual: bool,
    pub text_underline_offset: CssLength,
    pub text_underline_position: TextUnderlinePosition,
    pub text_decoration_skip_ink: String,
    pub text_emphasis_style: String,
    pub text_emphasis_color: Option<Color>,
    pub text_emphasis_position: String,
    /// css-ruby-1 `ruby-position`, normalised (`alternate` stands for
    /// `alternate over`).
    pub ruby_position: String,
    /// css-ruby-1 §5.1 `ruby-align`: `space-around` (initial),
    /// `space-between`, `center` or `start`.
    pub ruby_align: String,
    /// css-ruby-1 §4.4 `ruby-overhang`: `auto` (initial), `none` or `spaces`.
    pub ruby_overhang: String,
    /// css-text-3 §7.4 `text-justify`: `auto` (initial), `none`,
    /// `inter-word` or `inter-character` (`distribute` computes to it).
    pub text_justify: String,
    /// css-text-3 §5.3 `line-break`.
    pub line_break: LineBreak,
    /// SVG 2 `text-rendering` (stored and exposed; text paint ignores it).
    pub text_rendering: TextRendering,
    /// css-text-4 §9 `text-autospace`, canonical (`normal` initial).
    pub text_autospace: String,
    /// css-text-4 §8 `text-spacing-trim`, one keyword (`normal` initial).
    pub text_spacing_trim: String,
    /// css-text-4 §6.1 `hyphenate-character`; `None` is `auto`.
    pub hyphenate_character: Option<String>,
    /// css-text-3 §8.2 `hanging-punctuation` flags
    /// (`css::text_spacing::HANG_*`); `0` is `none` (initial).
    pub hanging_punctuation: u8,
    /// css-text-4 §2.3 `word-space-transform` flags
    /// (`css::text_spacing::WORD_SPACE_*`); `0` is `none` (initial).
    pub word_space_transform: u8,
    pub interpolate_size: String,
    pub color_scheme: String,
    pub forced_color_adjust: String,
    /// css-color-adjust-1 §3.1: in forced colors mode, the `color` this
    /// element had before forcing (forcing happens at computed-value time
    /// here). Inherited, so a `forced-color-adjust: none` descendant can
    /// inherit its parent's unforced color. `None` outside forced colors.
    pub unforced_color: Option<Color>,
    pub list_style_image: String,
    /// css-ui-4 §6.1 `interactivity: inert` (inherited); `auto` is false.
    pub interactivity_inert: bool,
    pub tab_size: TabSize,
    /// css-viewport-1 §5: the effective zoom, the product of `zoom` over the
    /// element and its ancestors (1 at the root). Not a property of its own:
    /// it rides in this inherited group, so descendants share it for free and
    /// `ComputedStyle` does not grow. The style's lengths are stored
    /// multiplied by it (`css::zoom`).
    pub effective_zoom: f32,
}

impl TextGroup {
    /// The properties whose inherited copy is exactly this group.
    pub const INHERITED_IDS: &[crate::css::properties::PropertyId] = {
        use crate::css::properties::PropertyId::*;
        &[Color, TextAlign, TextTransform, TextIndent, WhiteSpaceCollapse, TextWrapMode, TextWrapStyle, Direction, Visibility, Cursor, ListStyleType, ListStylePosition, BorderCollapse, CaptionSide, EmptyCells, WordBreak, OverflowWrap, WritingMode, TextOrientation, TextCombineUpright, Hyphens, Orphans, Widows, PointerEvents, CaretColor, CaretShape, CaretAnimation, TextUnderlineOffset, TextUnderlinePosition, TextDecorationSkipInk, TextEmphasisStyle, TextEmphasisColor, TextEmphasisPosition, RubyPosition, RubyAlign, RubyOverhang, TextJustify, LineBreak, TextRendering, TextAutospace, TextSpacingTrim, HyphenateCharacter, HangingPunctuation, WordSpaceTransform, InterpolateSize, ColorScheme, ForcedColorAdjust, ListStyleImage, Interactivity, TabSize]
    };

    /// The initial group every style starts from.
    pub fn initial() -> StyleGroup<Self> {
        static INITIAL: std::sync::LazyLock<StyleGroup<TextGroup>> = std::sync::LazyLock::new(|| {
            StyleGroup::new(TextGroup {
                color: Color::BLACK,
                text_align: TextAlign::Start,
                text_align_legacy: false,
                text_transform: TextTransform::None,
                text_transform_extra: 0,
                text_indent: CssLength::Zero,
                text_indent_flags: 0,
                white_space: WhiteSpace::Normal,
                text_wrap_style: TextWrapStyle::Auto,
                direction: Direction::LTR,
                visibility: true,
                visibility_collapse: false,
                cursor: CSSCursor::Auto,
                list_style_type: ListStyleType::Disc,
                custom_list_style_type: String::new(),
                counter_style_scope: 0,
                list_style_position: ListStylePosition::Outside,
                border_collapse: false,
                caption_side: CaptionSide::Top,
                empty_cells_hide: false,
                word_break: WordBreak::Normal,
                overflow_wrap: OverflowWrap::Normal,
                writing_mode: WritingMode::HorizontalTB,
                text_orientation: TextOrientation::Mixed,
                text_combine_upright: String::from("none"),
                hyphens: Hyphens::Manual,
                orphans: 2,
                widows: 2,
                pointer_events: PointerEvents::Auto,
                caret_color: None,
                caret_current_color: false,
                caret_text_color: None,
                caret_text_current_color: false,
                caret_shape: crate::css::caret::CaretShape::Auto,
                caret_animation_manual: false,
                text_underline_offset: CssLength::Auto,
                text_underline_position: TextUnderlinePosition::Auto,
                text_decoration_skip_ink: String::from("auto"),
                text_emphasis_style: String::from("none"),
                text_emphasis_color: None,
                text_emphasis_position: String::from("auto"),
                ruby_position: String::from("alternate"),
                ruby_align: String::from("space-around"),
                ruby_overhang: String::from("auto"),
                text_justify: String::from("auto"),
                line_break: LineBreak::Auto,
                text_rendering: TextRendering::Auto,
                text_autospace: String::from("normal"),
                text_spacing_trim: String::from("normal"),
                hyphenate_character: None,
                hanging_punctuation: 0,
                word_space_transform: 0,
                interpolate_size: String::from("numeric-only"),
                color_scheme: "normal".to_string(),
                forced_color_adjust: String::from("auto"),
                unforced_color: None,
                list_style_image: String::new(),
                interactivity_inert: false,
                tab_size: TabSize::INITIAL,
                effective_zoom: 1.0,
            })
        });
        INITIAL.clone()
    }
}

/// css-ruby-1 §2.1: the internal ruby display types that lay out as inline
/// boxes (`ruby-text` has its own `Display` variant).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RubyPart {
    #[default]
    None,
    Base,
    BaseContainer,
    TextContainer,
}

/// Box generation, positioning, sizing, overflow and containment: reset
/// properties, shared with the initial group until a declaration sets one.
#[derive(Clone, Debug, PartialEq)]
pub struct BoxGroup {
    pub display: Display,
    /// Display before context-dependent blockification/inline boxification.
    /// Also supplies the hypothetical in-flow display for static positioning.
    pub(crate) normal_flow_display: Option<Display>,
    /// The `list-item` keyword on a non-block principal box (`inline
    /// list-item` is `Inline`, `flow-root list-item` `FlowRoot`, `inline
    /// flow-root list-item` `InlineBlock`); `Display::ListItem` is the
    /// block form. See `ComputedStyle::is_list_item`.
    pub(crate) list_item: bool,
    /// `display: block ruby` is `Display::Block` with this set.
    pub(crate) block_ruby: bool,
    /// css-grid-3 `display: grid-lanes` / `inline-grid-lanes` is
    /// `Display::Grid` / `InlineGrid` with this set (`layout::grid::grid_lanes`).
    pub(crate) grid_lanes: bool,
    /// css-ruby-1 §2.1 internal ruby boxes other than `ruby-text`:
    /// `ruby-base`, `ruby-base-container` and `ruby-text-container` are
    /// `Display::Inline` with this set (see `ComputedStyle::ruby_part`).
    pub(crate) ruby_part: RubyPart,
    /// The specified `display` was `-webkit-box`/`-webkit-inline-box`
    /// (computed as `Block`/`InlineBlock`); `-webkit-legacy` clamps need it.
    pub(crate) webkit_box: bool,
    /// `-webkit-box-orient: vertical | block-axis` (initial `horizontal`).
    pub(crate) webkit_box_orient_vertical: bool,
    /// Compat `-webkit-box-align` (initial `stretch`), `-webkit-box-pack`
    /// (initial `start`), `-webkit-box-direction: reverse` and
    /// `-webkit-box-flex` (initial 0): a horizontal `-webkit-box` computes to
    /// a single-line row flexbox driven by these (`finalize_box_display`).
    pub(crate) webkit_box_align: crate::types::AlignItems,
    pub(crate) webkit_box_pack: crate::types::JustifyContent,
    pub(crate) webkit_box_reverse: bool,
    pub(crate) webkit_box_flex: f32,
    /// Set at computed-value time: a `-webkit-legacy` clamp applies to this
    /// vertical `-webkit-box`, which therefore computes to `flow-root` (or
    /// `inline-block`).
    pub(crate) webkit_legacy_clamp: bool,
    pub position: Position,
    pub float: Float,
    pub clear: Clear,
    /// The `float`/`clear` keywords before `inline-start`/`inline-end` map
    /// to a physical side, for the computed value (css-logical-1 §2.2).
    pub(crate) specified_float: Float,
    pub(crate) specified_clear: Clear,
    pub z_index: i32,
    pub z_index_is_auto: bool,
    pub overflow_x: Overflow,
    pub overflow_y: Overflow,
    pub box_sizing: BoxSizing,
    pub width: CssLength,
    pub height: CssLength,
    pub min_width: CssLength,
    pub max_width: CssLength,
    pub min_height: CssLength,
    pub max_height: CssLength,
    pub top: CssLength,
    pub right: CssLength,
    pub bottom: CssLength,
    pub left: CssLength,
    pub vertical_align: VerticalAlign,
    pub aspect_ratio: Option<f32>,
    pub aspect_ratio_auto: bool,
    pub contain_layout: bool,
    pub contain_paint: bool,
    pub contain_size: bool,
    pub contain_inline_size: bool,
    pub contain_style: bool,
    /// Never set by the cascade: true only while a vertical grid container
    /// lays out as the transposed horizontal grid (`layout::grid::
    /// transpose_axes`). Its writing mode then reads `horizontal-tb`, but its
    /// inline axis is still the physical vertical one, so inline-size
    /// containment and `height: min-content` keep applying to the height.
    pub(crate) transposed_grid: bool,
    pub content_visibility: ContentVisibility,
    pub contain_intrinsic_width: CssLength,
    pub contain_intrinsic_height: CssLength,
    pub object_fit: ObjectFit,
    pub object_position_x: CssLength,
    pub object_position_y: CssLength,
    pub line_clamp: Option<u32>,
    pub unicode_bidi: UnicodeBidi,
    pub text_overflow: TextOverflow,
    pub text_decoration: TextDecoration,
    pub text_decoration_color: Option<Color>,
    pub text_decoration_style: TextDecorationStyle,
    pub text_decoration_thickness: CssLength,
    pub clip_rect: Option<[f32; 4]>,
}

/// The stroke width of the `outline-style: auto` focus ring.
pub(crate) const OUTLINE_AUTO_RING_PX: f32 = 2.0;

impl BoxGroup {
    /// The initial group every style starts from.
    pub fn initial() -> StyleGroup<Self> {
        static INITIAL: std::sync::LazyLock<StyleGroup<BoxGroup>> = std::sync::LazyLock::new(|| {
            StyleGroup::new(BoxGroup {
                display: Display::Inline,
                normal_flow_display: None,
                list_item: false,
                block_ruby: false,
                grid_lanes: false,
                ruby_part: RubyPart::None,
                webkit_box: false,
                webkit_box_orient_vertical: false,
                webkit_box_align: crate::types::AlignItems::Stretch,
                webkit_box_pack: crate::types::JustifyContent::FlexStart,
                webkit_box_reverse: false,
                webkit_box_flex: 0.0,
                webkit_legacy_clamp: false,
                position: Position::Static,
                float: Float::None,
                clear: Clear::None,
                specified_float: Float::None,
                specified_clear: Clear::None,
                z_index: 0,
                z_index_is_auto: true,
                overflow_x: Overflow::Visible,
                overflow_y: Overflow::Visible,
                box_sizing: BoxSizing::ContentBox,
                width: CssLength::Auto,
                height: CssLength::Auto,
                min_width: CssLength::Auto,
                max_width: CssLength::None,
                min_height: CssLength::Auto,
                max_height: CssLength::None,
                top: CssLength::Auto,
                right: CssLength::Auto,
                bottom: CssLength::Auto,
                left: CssLength::Auto,
                vertical_align: VerticalAlign::Baseline,
                aspect_ratio: None,
                aspect_ratio_auto: false,
                contain_layout: false,
                contain_paint: false,
                contain_size: false,
                contain_inline_size: false,
                contain_style: false,
                transposed_grid: false,
                content_visibility: ContentVisibility::Visible,
                contain_intrinsic_width: CssLength::None,
                contain_intrinsic_height: CssLength::None,
                object_fit: ObjectFit::Fill,
                object_position_x: CssLength::Percent(50.0),
                object_position_y: CssLength::Percent(50.0),
                line_clamp: None,
                unicode_bidi: UnicodeBidi::Normal,
                text_overflow: TextOverflow::Clip,
                text_decoration: TextDecoration::default(),
                text_decoration_color: None,
                text_decoration_style: TextDecorationStyle::Solid,
                text_decoration_thickness: CssLength::Auto,
                clip_rect: None,
            })
        });
        INITIAL.clone()
    }
}

/// Borders, corner radii, outline and border-image: reset properties.
#[derive(Clone, Debug, PartialEq)]
pub struct BorderGroup {
    pub border_top_width: CssLength,
    pub border_right_width: CssLength,
    pub border_bottom_width: CssLength,
    pub border_left_width: CssLength,
    pub border_top_style: BorderStyle,
    pub border_right_style: BorderStyle,
    pub border_bottom_style: BorderStyle,
    pub border_left_style: BorderStyle,
    pub border_top_color: Color,
    pub border_right_color: Color,
    pub border_bottom_color: Color,
    pub border_left_color: Color,
    /// Retained currentColor ownership, including implicit initial box colors.
    /// Common storage avoids allocating RareStyle for every unstyled element.
    pub(crate) box_current_color_props: u16,
    pub border_radius: CssLength,
    pub border_top_left_radius: CssLength,
    pub border_top_right_radius: CssLength,
    pub border_bottom_left_radius: CssLength,
    pub border_bottom_right_radius: CssLength,
    pub border_top_left_radius_y: CssLength,
    pub border_top_right_radius_y: CssLength,
    pub border_bottom_right_radius_y: CssLength,
    pub border_bottom_left_radius_y: CssLength,
    pub outline_width: CssLength,
    pub outline_style: BorderStyle,
    pub outline_color: Color,
    pub outline_offset: CssLength,
    /// `outline-style: auto` (css-ui-4 §3.3): `outline_style` holds
    /// `Solid` so every "has an outline" check sees one, and paint draws the
    /// focus-ring approximation.
    pub(crate) outline_auto: bool,
    /// `outline-color: auto` (the initial value, css-ui-4 §3.4): with
    /// `outline-style: auto` it uses `accent-color` when that is not `auto`,
    /// otherwise `currentcolor`. Retained, so `inherit` hands the keyword
    /// down. The `CURRENT_COLOR_OUTLINE` bit is set alongside it.
    pub(crate) outline_color_auto: bool,
    /// `outline-offset: inset` (css-ui-4 §3.5): the outline is drawn inside
    /// the border edge, as an offset of minus the used outline width.
    pub(crate) outline_offset_inset: bool,
    pub border_image_source: String,
    pub border_image_slice: String,
    pub border_image_width: String,
    pub border_image_outset: String,
    pub border_image_repeat: String,
}

impl BorderGroup {
    /// The initial group every style starts from.
    pub fn initial() -> StyleGroup<Self> {
        static INITIAL: std::sync::LazyLock<StyleGroup<BorderGroup>> = std::sync::LazyLock::new(|| {
            StyleGroup::new(BorderGroup {
                border_top_width: CssLength::Px(ComputedStyle::INITIAL_BORDER_WIDTH_PX),
                border_right_width: CssLength::Px(ComputedStyle::INITIAL_BORDER_WIDTH_PX),
                border_bottom_width: CssLength::Px(ComputedStyle::INITIAL_BORDER_WIDTH_PX),
                border_left_width: CssLength::Px(ComputedStyle::INITIAL_BORDER_WIDTH_PX),
                border_top_style: BorderStyle::None,
                border_right_style: BorderStyle::None,
                border_bottom_style: BorderStyle::None,
                border_left_style: BorderStyle::None,
                border_top_color: Color::BLACK,
                border_right_color: Color::BLACK,
                border_bottom_color: Color::BLACK,
                border_left_color: Color::BLACK,
                box_current_color_props: INITIAL_BOX_CURRENT_COLOR,
                border_radius: CssLength::Zero,
                border_top_left_radius: CssLength::Zero,
                border_top_right_radius: CssLength::Zero,
                border_bottom_left_radius: CssLength::Zero,
                border_bottom_right_radius: CssLength::Zero,
                border_top_left_radius_y: CssLength::Zero,
                border_top_right_radius_y: CssLength::Zero,
                border_bottom_right_radius_y: CssLength::Zero,
                border_bottom_left_radius_y: CssLength::Zero,
                outline_width: crate::css::apply::initial_border_width(),
                outline_style: BorderStyle::None,
                outline_color: Color::BLACK,
                outline_offset: CssLength::Zero,
                outline_auto: false,
                outline_color_auto: true,
                outline_offset_inset: false,
                border_image_source: String::from("none"),
                border_image_slice: String::from("100%"),
                border_image_width: String::from("1"),
                border_image_outset: String::from("0"),
                border_image_repeat: String::from("stretch"),
            })
        });
        INITIAL.clone()
    }
}

/// Background color, image, gradient geometry and layering: reset properties.
#[derive(Clone, Debug, PartialEq)]
pub struct BackgroundGroup {
    pub background_color: Color,
    pub gradient_type: GradientType,
    pub gradient_angle: f32,
    pub gradient_direction: GradientDirection,
    pub gradient_radial_shape: GradientRadialShape,
    pub gradient_radial_size: GradientRadialSize,
    pub gradient_radial_radius_x: CssLength,
    pub gradient_radial_radius_y: CssLength,
    pub gradient_radial_position_x: CssLength,
    pub gradient_radial_position_y: CssLength,
    pub background_size: BackgroundSize,
    pub background_size_w: CssLength,
    pub background_size_h: CssLength,
    pub background_position_x: CssLength,
    pub background_position_y: CssLength,
    pub background_repeat: BackgroundRepeat,
    pub background_image_url: String,
    pub background_clip: BackgroundClip,
    pub background_origin: BackgroundClip,
    pub background_attachment: BackgroundAttachment,
    pub background_blend_mode: String,
}

impl BackgroundGroup {
    /// The initial group every style starts from.
    pub fn initial() -> StyleGroup<Self> {
        static INITIAL: std::sync::LazyLock<StyleGroup<BackgroundGroup>> = std::sync::LazyLock::new(|| {
            StyleGroup::new(BackgroundGroup {
                background_color: Color::TRANSPARENT,
                gradient_type: GradientType::None,
                gradient_angle: 180.0,
                gradient_direction: GradientDirection::Angle(180.0),
                gradient_radial_shape: GradientRadialShape::Ellipse,
                gradient_radial_size: GradientRadialSize::FarthestCorner,
                gradient_radial_radius_x: CssLength::Auto,
                gradient_radial_radius_y: CssLength::Auto,
                gradient_radial_position_x: CssLength::Percent(50.0),
                gradient_radial_position_y: CssLength::Percent(50.0),
                background_size: BackgroundSize::Auto,
                background_size_w: CssLength::Auto,
                background_size_h: CssLength::Auto,
                background_position_x: CssLength::Percent(0.0),
                background_position_y: CssLength::Percent(0.0),
                background_repeat: BackgroundRepeat::Repeat,
                background_image_url: String::new(),
                background_clip: BackgroundClip::BorderBox,
                background_origin: BackgroundClip::PaddingBox,
                background_attachment: BackgroundAttachment::Scroll,
                background_blend_mode: String::from("normal"),
            })
        });
        INITIAL.clone()
    }
}

/// Flex, grid, box alignment and multi-column: reset properties.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutGroup {
    pub flex_direction: FlexDirection,
    pub flex_wrap: FlexWrap,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,
    pub align_self: AlignSelf,
    pub align_content: AlignContent,
    /// `safe` / `unsafe` overflow-position bits (Box Alignment §4.4).
    /// bit 0 `justify-content`, 1 `align-content`, 2 `align-items`,
    /// 3 `align-self`. `safe` makes an alignment fall back to start rather
    /// than overflow the container's start edge; the default is `unsafe`,
    /// which is what a bare `center` / `flex-end` means.
    pub align_safety: u8,
    /// `flex-line-count` (css-flexbox-2 §6.1), at least 1.
    pub flex_line_count: u32,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: CssLength,
    pub order: i32,
    pub gap: CssLength,
    pub row_gap: CssLength,
    pub column_gap: CssLength,
    pub grid_auto_columns: GridTrackSize,
    pub grid_auto_rows: GridTrackSize,
    /// Named grid column lines: name → list of 0-based line indices
    pub grid_col_line_names: std::collections::HashMap<String, Vec<usize>>,
    /// Named grid row lines: name → list of 0-based line indices
    pub grid_row_line_names: std::collections::HashMap<String, Vec<usize>>,
    pub subgrid_columns: bool,
    pub subgrid_rows: bool,
    pub grid_column_start: i32, // 0=auto, >0=line number (1-based), <0=span, <=-10000=span(encoded)
    pub grid_column_end: i32,
    pub grid_row_start: i32,
    pub grid_row_end: i32,
    pub grid_column_start_name: String, // Named line reference (e.g. "content-start")
    pub grid_column_end_name: String,
    pub grid_row_start_name: String,
    pub grid_row_end_name: String,
    pub grid_area: String,
    pub grid_auto_flow: GridAutoFlow,
    pub justify_items: AlignItems,
    pub justify_self: AlignSelf,
    pub column_count: Option<i32>,
    pub column_width: CssLength,
    pub column_rule_width: CssLength,
    pub column_rule_style: BorderStyle,
    pub column_rule_color: Color,
    pub row_rule_width: CssLength,
    pub row_rule_style: BorderStyle,
    pub row_rule_color: Option<Color>,
    pub row_rule_color_function: Option<Box<str>>,
    pub(crate) gap_rule_colors: [Option<Arc<crate::css::gap_rule_colors::GapRuleColorList>>; 2],
    pub column_fill: ColumnFill,
    /// css-multicol-2 `column-height`: `auto` or a non-negative length.
    pub column_height: CssLength,
    pub column_wrap: ColumnWrap,
    pub column_span_all: bool, // true = span all columns
}

impl LayoutGroup {
    pub(crate) fn resolved_row_rule_color(&self, current: Color) -> Color {
        self.row_rule_color_function.as_deref()
            .and_then(|value| crate::css::value_parse::parse_color_with_current_color(value, current))
            .or(self.row_rule_color).unwrap_or(current)
    }

    /// The initial group every style starts from.
    pub fn initial() -> StyleGroup<Self> {
        static INITIAL: std::sync::LazyLock<StyleGroup<LayoutGroup>> = std::sync::LazyLock::new(|| {
            StyleGroup::new(LayoutGroup {
                flex_direction: FlexDirection::Row,
                flex_wrap: FlexWrap::Nowrap,
                justify_content: JustifyContent::Normal,
                align_items: AlignItems::Stretch,
                align_self: AlignSelf::Auto,
                align_content: AlignContent::Stretch,
                align_safety: 0,
                flex_line_count: 1,
                flex_grow: 0.0,
                flex_shrink: 1.0,
                flex_basis: CssLength::Auto,
                order: 0,
                gap: CssLength::Zero,
                row_gap: CssLength::Auto,
                column_gap: CssLength::Auto,
                grid_auto_columns: GridTrackSize::default(),
                grid_auto_rows: GridTrackSize::default(),
                grid_col_line_names: std::collections::HashMap::new(),
                grid_row_line_names: std::collections::HashMap::new(),
                subgrid_columns: false,
                subgrid_rows: false,
                grid_column_start: 0,
                grid_column_end: 0,
                grid_row_start: 0,
                grid_row_end: 0,
                grid_column_start_name: String::new(),
                grid_column_end_name: String::new(),
                grid_row_start_name: String::new(),
                grid_row_end_name: String::new(),
                grid_area: String::new(),
                grid_auto_flow: GridAutoFlow::Row,
                justify_items: AlignItems::Stretch,
                justify_self: AlignSelf::Auto,
                column_count: None,
                column_width: CssLength::Auto,
                column_rule_width: crate::css::apply::initial_border_width(),
                column_rule_style: BorderStyle::None,
                row_rule_width: crate::css::apply::initial_border_width(),
                row_rule_style: BorderStyle::None,
                row_rule_color: None,
                row_rule_color_function: None,
                gap_rule_colors: [None, None],
                column_rule_color: Color::BLACK,
                column_fill: ColumnFill::Balance,
                column_height: CssLength::Auto,
                column_wrap: ColumnWrap::Auto,
                column_span_all: false,
            })
        });
        INITIAL.clone()
    }
}

/// Opacity, shadows, transforms, filters, clipping and blending: reset properties.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectsGroup {
    pub opacity: f32,
    pub box_shadow: Vec<BoxShadow>,
    pub transform: String,
    pub css_translate: CssTransform,
    pub css_rotate: CssTransform,
    pub css_scale: CssTransform,
    pub css_transform: CssTransform,
    pub transform_box: String,
    pub perspective: String,
    pub backface_visibility: String,
    pub css_filter: CssFilters,
    pub clip_path: ClipPath,
    pub mix_blend_mode: MixBlendMode,
    pub isolation: bool, // true = isolate stacking context
    pub will_change: String,
    pub will_change_transform: bool,
    /// The cascaded `transform` is an explicit `none` (not just unset), so it
    /// overrides an SVG `transform` presentation attribute.
    pub transform_none: bool,
    /// css-position-4 §3.4 `overlay`, as sampled by a running transition:
    /// `Some(true)` = `auto`, `Some(false)` = `none`. `None` = no sample;
    /// the value is then the UA's (`auto` exactly while the element is in
    /// the top layer and not pending removal; authors cannot set it).
    /// Only `apply_animation_property` writes it (`WebCore::overlay_auto`).
    pub overlay_sample: Option<bool>,
    /// 1-based position in the document's top layer (0 = not in it),
    /// stamped after each style update by `Document::process_top_layer_removals`
    /// so paint can stack top-layer boxes in insertion order.
    pub top_layer_order: u16,
}

impl EffectsGroup {
    /// The initial group every style starts from.
    pub fn initial() -> StyleGroup<Self> {
        static INITIAL: std::sync::LazyLock<StyleGroup<EffectsGroup>> = std::sync::LazyLock::new(|| {
            StyleGroup::new(EffectsGroup {
                opacity: 1.0,
                box_shadow: Vec::new(),
                transform: String::new(),
                css_translate: CssTransform::default(),
                css_rotate: CssTransform::default(),
                css_scale: CssTransform::default(),
                css_transform: CssTransform::default(),
                // css-transforms-1: the initial value is `view-box`, which HTML boxes use as
                // their border box and SVG elements as their nearest viewport.
                transform_box: String::from("view-box"),
                perspective: String::from("none"),
                backface_visibility: String::from("visible"),
                css_filter: CssFilters::default(),
                clip_path: ClipPath::default(),
                mix_blend_mode: MixBlendMode::Normal,
                isolation: false,
                will_change: String::new(),
                will_change_transform: false,
                transform_none: false,
                overlay_sample: None,
                top_layer_order: 0,
            })
        });
        INITIAL.clone()
    }
}

/// Margins and paddings: reset properties most elements leave at zero.
#[derive(Clone, Debug, PartialEq)]
pub struct SpacingStyle {
    pub margin_top: CssLength,
    pub margin_right: CssLength,
    pub margin_bottom: CssLength,
    pub margin_left: CssLength,

    pub padding_top: CssLength,
    pub padding_right: CssLength,
    pub padding_bottom: CssLength,
    pub padding_left: CssLength,
}

impl SpacingStyle {
    /// The initial group every style starts from.
    pub fn initial() -> StyleGroup<Self> {
        static INITIAL: std::sync::LazyLock<StyleGroup<SpacingStyle>> = std::sync::LazyLock::new(|| {
            StyleGroup::new(SpacingStyle {
                margin_top: CssLength::Zero,
                margin_right: CssLength::Zero,
                margin_bottom: CssLength::Zero,
                margin_left: CssLength::Zero,
                padding_top: CssLength::Zero,
                padding_right: CssLength::Zero,
                padding_bottom: CssLength::Zero,
                padding_left: CssLength::Zero,
            })
        });
        INITIAL.clone()
    }
}

/// One decorating box's contribution to a run's text decorations
/// (`RareStyle::decoration_origins`). `thickness` is the paint-resolved
/// thickness (a length, or `auto`).
#[derive(Clone, Debug, PartialEq)]
pub struct DecorationOrigin {
    pub lines: TextDecoration,
    pub color: Color,
    pub style: TextDecorationStyle,
    pub thickness: CssLength,
    pub from_font: bool,
    /// The box stands outside an inline that shifts the text's baseline
    /// (`vertical-align: super`, a length, ...): its lines stay on its own
    /// baseline, so paint undoes the run's shift (css-text-decor-3 §2.1;
    /// WPT `text-decoration-subelements-*`).
    pub outside_shift: bool,
    /// css-text-decor-4 `text-decoration-inset` of the decorating box, and
    /// whether it insets every box fragment (`box-decoration-break: clone`)
    /// or only the box's start and end (`slice`).
    pub inset: Option<Arc<TextDecorationInset>>,
    pub inset_clone: bool,
    /// The decorating box's `text-underline-offset`: its underline keeps
    /// it in descendants that set their own (css-text-decor-4 §3.3).
    pub underline_offset: CssLength,
    /// fill-stroke-3 `text-decoration-stroke` of the decorating box
    /// (`ComputedStyle::used_text_decoration_stroke`).
    pub stroke: Option<(Color, f32, bool)>,
}

/// css-text-4 §7.3 `text-group-align` (`RareStyle::text_group_align`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub enum TextGroupAlign {
    #[default]
    None,
    Start,
    End,
    Left,
    Right,
    Center,
}

impl TextGroupAlign {
    pub fn parse(v: &str) -> Option<Self> {
        Some(match v.to_ascii_lowercase().as_str() {
            "none" => Self::None,
            "start" => Self::Start,
            "end" => Self::End,
            "left" => Self::Left,
            "right" => Self::Right,
            "center" => Self::Center,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Start => "start",
            Self::End => "end",
            Self::Left => "left",
            Self::Right => "right",
            Self::Center => "center",
        }
    }
}

/// css-text-4 §7.3 `text-group-align`: the group's offset from the line-left
/// edge of `avail` when its longest line is `group` wide (`avail - group`
/// free). `rtl` is the block's inline direction.
pub fn text_group_offset(align: TextGroupAlign, free: f32, rtl: bool) -> f32 {
    let free = free.max(0.0);
    match align {
        TextGroupAlign::None | TextGroupAlign::Left => 0.0,
        TextGroupAlign::Right => free,
        TextGroupAlign::Start => if rtl { free } else { 0.0 },
        TextGroupAlign::End => if rtl { 0.0 } else { free },
        // Floored like a block's auto margins (`block.rs`), which the WPT
        // references centre their group with.
        TextGroupAlign::Center => (free / 2.0).floor(),
    }
}

/// `text-decoration-skip-spaces` flags (`RareStyle::text_decoration_skip_spaces`).
pub const SKIP_SPACES_START: u8 = 1;
pub const SKIP_SPACES_END: u8 = 2;
pub const SKIP_SPACES_ALL: u8 = 4;

/// css-text-decor-4 §2.9.1 `text-decoration-inset`, computed: `auto`, or
/// the start and end insets as absolute lengths or length-percentages
/// (percentages of the decorating box's inline size). The initial `0` is
/// stored as no value.
#[derive(Clone, Debug, PartialEq)]
pub enum TextDecorationInset {
    Auto,
    Lengths(CssLength, CssLength),
}

impl TextDecorationInset {
    /// Whether this is the initial `0`.
    pub(crate) fn is_zero(&self) -> bool {
        let zero = |length: &CssLength| matches!(length, CssLength::Zero)
            || matches!(length, CssLength::Px(value) if *value == 0.0);
        matches!(self, Self::Lengths(start, end) if zero(start) && zero(end))
    }
}

impl ComputedStyle {
    /// The colour a decorating box paints its lines in: its
    /// `text-decoration-color`, or for `currentcolor` the colour its text
    /// shows (css-text-decor-4 §2.3 reads `currentcolor` as `color`; Chrome
    /// 156 and WPT `text-decoration-color` take a `-webkit-text-stroke`'s
    /// colour when the stroke is set and opaque, else the
    /// `-webkit-text-fill-color`, which default to `color`).
    pub(crate) fn used_text_decoration_color(&self) -> Color {
        if let Some(fill) = self.text_decoration_fill_override() { return fill; }
        let rare = self.rare();
        // `currentcolor` is resolved to `color` at cascade time and flagged
        // (`text_decoration_current_color`); a run inside the decorating box
        // carries the box's resolved colour, which its own `color` need not
        // match (WPT `text-decoration-decorating-box-001`).
        if let Some(color) = self.box_.text_decoration_color
            .filter(|color| !rare.text_decoration_current_color || *color != self.text.color) {
            return color;
        }
        let stroked = !matches!(rare.text_stroke_width, CssLength::Zero | CssLength::Px(0.0));
        if stroked && let Some(stroke) = rare.text_stroke_color && stroke.a != 0 { return stroke; }
        rare.text_fill_color.unwrap_or(self.text.color)
    }
}

impl ComputedStyle {
    /// fill-stroke-3 §5 `text-decoration-fill` when it names its own paint:
    /// `None` for the initial `match-text` (the line takes the text's fill,
    /// which for HTML text is `text-decoration-color`'s resolution above).
    /// `none`, `context-fill`/`context-stroke` (no SVG context element
    /// outside SVG, SVG 2 §13.3.6) and a `url()` paint server without a
    /// fallback colour (no HTML paint servers here) paint no fill.
    pub(crate) fn text_decoration_fill_override(&self) -> Option<Color> {
        decoration_paint_color(&self.rare().text_decoration_fill, self.text.color)
    }

    /// fill-stroke-3 §5 `text-decoration-stroke`: the colour and width (CSS
    /// px) the decoration lines are outlined with, or `None`. The initial
    /// `match-text` takes the text's stroke, and HTML text is not stroked by
    /// `stroke` (only `-webkit-text-stroke`, which Chrome does not apply to
    /// decorations), so it strokes nothing. The width is the element's
    /// `stroke-width` (initial 1px); `text-decoration-stroke-width` is not
    /// parsed. The flag is `paint-order` putting the stroke below the fill
    /// (fill-stroke-3 §4).
    pub(crate) fn used_text_decoration_stroke(&self) -> Option<(Color, f32, bool)> {
        if matches!(self.rare().text_decoration_stroke, DecorationPaint::MatchText) { return None; }
        let color = decoration_paint_color(&self.rare().text_decoration_stroke, self.text.color)?;
        if color.a == 0 { return None; }
        let font_px = self.font.font_size.resolve_vp(16.0, 16.0, 16.0, 0.0, 0.0);
        let width = self.rare().svg_stroke_width.as_ref()
            .map_or(1.0, |width| width.resolve_vp(font_px, font_px, font_px, 0.0, 0.0));
        (width > 0.0 && width.is_finite()).then_some((color, width, self.paint_order().stroke_before_fill()))
    }
}

/// The colour a `text-decoration-fill`/`-stroke` paint resolves to; `None`
/// for `match-text`, transparent for paints that draw nothing.
fn decoration_paint_color(paint: &DecorationPaint, current: Color) -> Option<Color> {
    match paint {
        DecorationPaint::MatchText => None,
        DecorationPaint::Color(color) => Some(*color),
        DecorationPaint::CurrentColor => Some(current),
        DecorationPaint::Url(_, Some(fallback)) => decoration_paint_color(fallback, current),
        _ => Some(Color::TRANSPARENT),
    }
}

impl DecorationOrigin {
    /// Carries a decorating box's `text-decoration-stroke` to a text run it
    /// decorates (the property is not inherited, and runs reset it), with
    /// `currentcolor` resolved against the box. A run that names its own
    /// stroke keeps it.
    pub(crate) fn propagate_stroke(run: &mut ComputedStyle, parent: &ComputedStyle) {
        if !matches!(run.rare().text_decoration_stroke, DecorationPaint::MatchText) { return; }
        let paint = match &parent.rare().text_decoration_stroke {
            DecorationPaint::MatchText => return,
            DecorationPaint::CurrentColor => DecorationPaint::Color(parent.text.color),
            paint => paint.clone(),
        };
        run.rare_mut().text_decoration_stroke = paint;
        if run.rare().svg_stroke_width != parent.rare().svg_stroke_width {
            run.rare_mut().svg_stroke_width = parent.rare().svg_stroke_width.clone();
        }
    }

    /// The box's own lines as a decoration source paints them.
    pub(crate) fn of(style: &ComputedStyle) -> Self {
        Self {
            lines: style.box_.text_decoration,
            color: style.used_text_decoration_color(),
            style: style.box_.text_decoration_style,
            thickness: style.box_.text_decoration_thickness.clone(),
            from_font: style.rare().text_decoration_from_font,
            outside_shift: false,
            inset: style.rare().text_decoration_inset.clone(),
            inset_clone: style.rare().text_decoration_inset.is_some()
                && style.rare().box_decoration_break == BoxDecorationBreak::Clone,
            underline_offset: style.text.text_underline_offset.clone(),
            stroke: style.used_text_decoration_stroke(),
        }
    }

    /// The decorating boxes whose lines `style` paints, outermost first.
    pub(crate) fn stack_of(style: &ComputedStyle) -> Vec<Self> {
        match style.rare().decoration_origins.as_deref() {
            Some(stack) => stack.to_vec(),
            None if style.box_.text_decoration.has_lines() => vec![Self::of(style)],
            None => Vec::new(),
        }
    }

    /// Records on `inner` that the lines of `outer` (a decorating ancestor)
    /// also reach it, below its own (css-text-decor-3 §2.1; CSS 2 Appendix E
    /// paints the outermost box's lines first). Repeated propagation of the
    /// same ancestor is idempotent: an origin already present is not added
    /// again. Call before merging `outer`'s lines into `inner`.
    pub(crate) fn stack_under(inner: &mut ComputedStyle, outer: &ComputedStyle) {
        let outer_stack = Self::stack_of(outer);
        if outer_stack.is_empty() { return; }
        let inner_stack = Self::stack_of(inner);
        let mut stack: Vec<Self> = Vec::with_capacity(outer_stack.len() + inner_stack.len());
        for origin in outer_stack.into_iter().chain(inner_stack) {
            if !stack.contains(&origin) { stack.push(origin); }
        }
        Self::set_stack(inner, stack);
    }

    /// Stores `stack` as `style`'s origins when it says more than the plain
    /// decoration fields do: several boxes, or a box beyond a baseline shift.
    pub(crate) fn set_stack(style: &mut ComputedStyle, stack: Vec<Self>) {
        let stack = (stack.len() > 1 || stack.iter().any(|origin| origin.outside_shift || origin.inset.is_some()))
            .then(|| Arc::<[Self]>::from(stack));
        if stack.as_deref() != style.rare().decoration_origins.as_deref() {
            style.rare_mut().decoration_origins = stack;
        }
    }

    /// An inline that shifts its text's baseline: the decorating boxes that
    /// reach it from outside (all but its own, when it decorates) keep their
    /// lines on their own baseline.
    pub(crate) fn mark_outside_shift(style: &mut ComputedStyle, own: bool) {
        let mut stack = Self::stack_of(style);
        let outer = stack.len() - usize::from(own && !stack.is_empty());
        for origin in &mut stack[..outer] { origin.outside_shift = true; }
        Self::set_stack(style, stack);
    }
}

/// fill-stroke-3 §text-decor `text-decoration-fill`/`text-decoration-stroke`:
/// `match-text | <paint>`, where `<paint>` is `none | <color> | <url> [none |
/// <color>]? | context-fill | context-stroke`. Not inherited; the computed
/// value is as specified.
#[derive(Clone, Debug, PartialEq)]
pub enum DecorationPaint {
    MatchText,
    None,
    ContextFill,
    ContextStroke,
    CurrentColor,
    Color(Color),
    /// A paint server with its optional fallback (`None`, `CurrentColor` or `Color`).
    Url(Arc<str>, Option<Box<DecorationPaint>>),
}

/// A `view-transition-class` list, as written (escapes kept).
#[derive(Clone, Debug, PartialEq)]
pub struct ViewTransitionClasses(pub Vec<String>);

/// The computed value of `view-transition-group`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum ViewTransitionGroupValue {
    #[default]
    Normal,
    Contain,
    Nearest,
    Named(String),
}

impl ViewTransitionGroupValue {
    pub(crate) fn css_text(&self) -> String {
        match self {
            Self::Normal => "normal".to_owned(),
            Self::Contain => "contain".to_owned(),
            Self::Nearest => "nearest".to_owned(),
            Self::Named(name) => crate::css::syntax::serialize_identifier(name),
        }
    }
}

/// Rare View Transition properties share one optional allocation.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ViewTransitionValues {
    pub(crate) classes: Option<ViewTransitionClasses>,
    pub(crate) scope_all: bool,
    pub(crate) group: ViewTransitionGroupValue,
    /// Declaring tree scope, encoded by `css::tree_scope`.
    pub(crate) group_raw_scope: u32,
}

/// Optional style values for SVG path painting.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SvgPathStyle {
    pub(crate) markers: [Option<Arc<str>>; 3],
    pub(crate) path_length: Option<CssLength>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RareStyle {
    /// Custom highlight styles (`::highlight(name)`), by interned name
    /// (`css::cascade::highlight::intern`), with highlight inheritance applied.
    pub highlight_styles: Option<Arc<[(u32, Arc<ComputedStyle>)]>>,
    /// On a highlight pseudo's style: no rule on it or its highlight
    /// ancestors gave `color` a value, so highlighted text keeps its own
    /// colour (`currentcolor`; css-pseudo-4 §3.6).
    pub highlight_keeps_text_color: bool,
    /// On a highlight pseudo's style: it paints the UA colour pair, which no
    /// rule on it or its highlight ancestors replaced.
    pub highlight_ua_pair: bool,
    /// On a highlight pseudo's style: a rule on it or its highlight ancestors
    /// declared `text-decoration(-line)`, so its lines are its own.
    pub highlight_declared_lines: bool,
    /// On a highlight pseudo's style: `background-color` is `currentcolor`,
    /// the highlight's used text colour, which may be the colour of the
    /// highlight below it (css-pseudo-4 §3.6; WPT
    /// `highlight-painting-currentcolor-002`).
    pub highlight_background_current: bool,
    /// On a `::selection` style shared between elements: its colours and
    /// highlight flags are every sharer's, its other values the builder's.
    pub highlight_shared: bool,
    /// Conservative authored viewport dependencies of eagerly computed values.
    /// Bit 0 is width, bit 1 height; the computed values themselves stay numeric.
    pub(crate) viewport_style_axes: u8,
    /// A non-inherited property takes its parent's value through `inherit`,
    /// so this style follows more of the parent than `inherit_from` copies.
    pub(crate) inherits_reset_property: bool,
    /// css-text-4 §6.5 `hyphenate-limit-chars` (inherited): word, before,
    /// after; 0 is `auto`, values saturate at 255.
    pub hyphenate_limit_chars: [u8; 3],
    /// css-anchor-position-1 §5.1: the `@position-try` properties this style
    /// takes from its parent through `inherit` (`css::anchor::try_inherit_bit`),
    /// so layout can hand it the parent's chosen fallback values
    /// (`layout::anchor_position::inherit_try_values`).
    pub(crate) position_try_inherits: u32,
    pub(crate) calculated_order: Option<Arc<CalcNode>>,
    pub(crate) calculated_z_index: Option<Arc<CalcNode>>,
    pub(crate) calculated_opacity: Option<(Arc<CalcNode>, bool)>,
    /// `order`/`z-index`/`opacity` math reading `ex`/`ch`/`ic`/`cap`/`lh`,
    /// finalized with fontless ratios; layout redoes it with measured
    /// metrics (`css::apply::refine_metric_scalars`).
    pub(crate) metric_scalars: Option<Arc<crate::css::apply::MetricScalars>>,
    pub slider_orientation: SliderOrientation,
    /// css-ui-4 `cursor` images: the `<cursor-image> [<x> <y>]?` items
    /// before the keyword, as written (`None` for a keyword alone);
    /// `property_defs::cursor_image_candidates` reads them.
    pub cursor_images: Option<Box<str>>,
    pub image_rendering: ImageRendering,
    /// css-images-5 `object-view-box` (`None` for `none`).
    pub object_view_box: Option<Box<ObjectViewBox>>,
    /// css-images-3 §5.3 `image-orientation: none` (otherwise `from-image`).
    pub image_orientation_none: bool,
    /// Pointer Events 3 `touch-action` (stored and exposed; there is no
    /// touch input to consult it).
    pub touch_action: TouchAction,
    /// css-grid-3 §4.2 `flow-tolerance` of a grid lanes container.
    pub flow_tolerance: FlowTolerance,
    /// css-rhythm-1 §2.1 `block-step-size` (`None` for `none`), zoomed by
    /// `css::zoom` like every length; layout reads it in `layout::block_step`.
    pub(crate) block_step_size: Option<CssLength>,
    /// css-rhythm-1 §2.2-2.4 `block-step-insert`/`-align`/`-round`, packed
    /// (`css::rhythm::BlockStepKeywords`; 0 = all initial).
    pub(crate) block_step: crate::css::rhythm::BlockStepKeywords,
    /// css-grid-3 `grid-lanes-direction`.
    pub grid_lanes_direction: GridLanesDirection,
    /// css-grid-3 `grid-lanes-pack: dense`.
    pub grid_lanes_pack_dense: bool,
    /// css-writing-modes-4 §8: the root element's own computed
    /// `writing-mode`/`direction` while its style holds the body's as used
    /// values (`css::root_writing`).
    pub(crate) root_own_writing: Option<(WritingMode, Direction)>,
    pub box_decoration_break: BoxDecorationBreak,
    pub svg_mask_type: SvgMaskType,
    /// SVG 2 `vector-effect: non-scaling-stroke`.
    pub svg_non_scaling_stroke: bool,
    /// css-masking-1 `clip-rule: evenodd` (inherited; `css::svg_props`).
    pub svg_clip_evenodd: bool,
    /// SVG 2 `text-anchor`, an index into `svg_props::TEXT_ANCHORS`.
    pub svg_text_anchor: u8,
    /// `dominant-baseline`, an index into `svg_props::DOMINANT_BASELINES`.
    pub svg_dominant_baseline: u8,
    /// Marker URLs and the author-provided SVG path length.
    pub svg_path: Option<Arc<SvgPathStyle>>,
    /// SVG 2 geometry properties from the cascade (`x`, `y`, `cx`, `cy`, `r`,
    /// `rx`, `ry`; `property_defs::SVG_GEOMETRY_NAMES` order), as authored.
    pub svg_geometry: [Option<Box<str>>; 7],
    /// CSS ratios retain both computed components, including degenerate ratios.
    pub aspect_ratio_components: Option<(f32, f32)>,
    /// Remaining entries after the common first implicit track size.
    pub grid_auto_columns_tail: Vec<GridTrackSize>,
    pub grid_auto_rows_tail: Vec<GridTrackSize>,
    pub(crate) grid_placement: Option<Box<[Option<Arc<crate::css::grid_parse::ParsedGridLine>>; 4]>>,
    /// Specified alignment components lost by the compact layout enums.
    pub(crate) box_alignment: Option<Box<[Option<crate::css::box_alignment::AlignmentValue>; 6]>>,
    /// None retains the UA's native-control accent (`auto`).
    pub accent_color: Option<Color>,
    /// Keep inherited currentColor symbolic; accent_color is its resolved paint value.
    pub accent_current_color: bool,
    /// css-conditional-5 `container-type: … scroll-state`.
    pub container_scroll_state: bool,
    /// css-anchor-position-2 `container-type: … anchored`.
    pub container_anchored: bool,
    /// Used value set by anchor placement on an `anchored` container: the
    /// `position-try-fallbacks` option it is placed with
    /// (`scroll_state::anchored_fallback_key`; 0 = none).
    pub anchored_fallback: u32,
    /// Used value set by anchor placement: the style of the
    /// `position-try-fallbacks` option the box is placed with, when one other
    /// than the base wins (css-anchor-position-1 §5.1 position-try origin).
    /// getComputedStyle reads the option's properties from it
    /// (`anchor_position::take_chosen_try_values`); a restyle drops it and the
    /// next placement sets it again.
    pub(crate) position_try_chosen: Option<Arc<ComputedStyle>>,
    /// Parsed stacking-only will-change hints; kept out of the common style.
    pub will_change_stacking: bool,
    /// Filter hints establish positioned containing blocks before the effect exists.
    pub will_change_filter_containing_block: bool,
    /// None is the inherited `text-align-last: auto` initial value.
    pub text_align_last: Option<TextAlign>,
    pub text_stroke_width: CssLength,
    /// None preserves currentColor through inheritance until text paint.
    pub text_stroke_color: Option<Color>,
    pub text_fill_color: Option<Color>,
    /// Typed unprefixed paint. Separate from compatibility text and legacy SVG.
    pub(crate) fill_stroke: Option<Arc<crate::css::fill_stroke::ComputedPaint>>,
    pub(crate) table_spacing_owner: Option<Arc<crate::css::table_spacing::TableSpacingOwner>>,
    pub(crate) decoration_thickness_owner: Option<Arc<crate::css::decoration_thickness::DecorationThicknessOwner>>,
    /// Effective source ownership: fill color/image, then stroke color/image.
    /// Unlike local inheritance bits, explicit inherited defaults remain set.
    pub(crate) fill_stroke_provenance: u8,
    pub paint_order: Option<PaintOrder>,
    pub text_decoration_from_font: bool,
    /// css-text-decor-3 §2.1 with several decorating boxes: every box whose
    /// lines reach this text, outermost first, each painted with its own
    /// colour, style and thickness. Set on paint styles of inline runs (and
    /// propagation sources) only when two or more boxes contribute; a single
    /// decorating box uses the plain `text_decoration*` fields.
    pub(crate) decoration_origins: Option<Arc<[DecorationOrigin]>>,
    /// css-text-decor-4 `text-decoration-inset` (not inherited); `None` is
    /// the initial `0`.
    pub(crate) text_decoration_inset: Option<Arc<TextDecorationInset>>,
    /// css-text-decor-4 §2.10.3 `text-decoration-skip-spaces` (inherited):
    /// `SKIP_SPACES_START | SKIP_SPACES_END` (initial), `SKIP_SPACES_ALL`,
    /// or 0 for `none`.
    pub(crate) text_decoration_skip_spaces: u8,
    /// css-inline-3 §4 `text-box-trim` (not inherited): `text_box::TRIM_*` flags.
    pub(crate) text_box_trim: u8,
    /// css-inline-3 §4 `text-box-edge` (inherited).
    pub(crate) text_box_edge: crate::css::text_box::TextBoxEdge,
    /// css-text-5 §3 `text-fit` (inherited; packed). `none` keeps a style
    /// without its rare group.
    pub(crate) text_fit: crate::css::text_spacing::TextFit,
    /// css-text-4 §7.3 `text-group-align` (not inherited): the block's lines
    /// are aligned as a group whose inline size is its longest line.
    pub(crate) text_group_align: TextGroupAlign,
    /// An inline box inside a ruby box (directly, or through other inline
    /// boxes): its block-level children are inlinified too (css-ruby-1
    /// §2.2.1 inlinifies recursively; WPT `ruby-inlinize-recursive-simple`).
    pub(crate) ruby_inline_context: bool,
    /// Preserve symbolic currentColor after its paint colour is finalized.
    pub text_decoration_current_color: bool,
    pub clip_path_data: Option<(Arc<tiny_skia::Path>, tiny_skia::FillRule)>,
    pub clip_path_inset_round: Option<([CssLength; 4], [CssLength; 4])>,
    /// Which colour properties were declared as `currentColor`, as a bitmask
    /// over `CURRENT_COLOR_*`.
    ///
    /// ⛔ RECORDED, NOT RESOLVED, at declaration time. `currentColor` computes
    /// to the element's own `color` (css-color-4 §6.2), and `color` may be
    /// declared *after* the property that references it — so resolving it as
    /// the declaration is applied reads a stale value. The cascade resolves the
    /// mask once, at the end, in `finalize_current_color`.
    pub current_color_props: u16,
    /// Colour properties whose value is a colour function holding
    /// `currentcolor` (`color-mix(in hsl, transparent 0%, currentColor 100%)`),
    /// as (`CURRENT_COLOR_*` bits, the function). css-color-5 keeps the
    /// keyword in the computed value, so `finalize_current_color` resolves
    /// it against the element's own `color` on every cascade and `inherit`
    /// hands the function down (WPT `color-mix-currentcolor-001`).
    pub(crate) current_color_functions: Vec<(u16, Box<str>)>,
    /// css-color-adjust-1 §3.1 provenance: per `forced_colors` slot, the
    /// system color keyword (index + 1 into `SYSTEM_COLOR_NAMES`, 0 = none)
    /// the winning declaration used. Forced colors mode leaves those alone.
    pub system_color_keywords: [u8; crate::css::forced_colors::SYSTEM_COLOR_SLOTS],
    /// Which SVG paint properties were specified on this element by the
    /// cascade, not merely inherited from an ancestor. The native SVG bridge
    /// needs this to avoid overwriting presentation attributes with inherited
    /// DOM computed paint.
    pub specified_svg_paint_props: u16,
    /// SVG paint-server references cannot be represented by `svg_fill`'s color.
    pub svg_fill_paint: Option<String>,
    pub svg_stroke_paint: Option<String>,
    /// fill-stroke-3 `text-decoration-fill`/`-stroke` (initial `match-text`).
    pub text_decoration_fill: DecorationPaint,
    pub text_decoration_stroke: DecorationPaint,
    pub svg_stroke_width: Option<CssLength>,
    pub svg_stroke_dasharray: Option<Arc<[CssLength]>>,
    pub svg_stroke_dashoffset: Option<CssLength>,
    pub svg_flood_color: Color,
    pub svg_flood_opacity: f32,
    /// SVG `stop-color`/`stop-opacity`/`lighting-color` (css-masking/filter-effects;
    /// SVG 2 §13.2): stored for CSSOM and transitions; gradient painting reads
    /// the SVG tree's own declarations.
    pub svg_stop_color: Color,
    pub svg_stop_opacity: f32,
    pub svg_lighting_color: Color,
    pub svg_filter_color_interpolation: SvgFilterColorInterpolation,
    /// SVG 2 §13.4.1 `color-interpolation` (gradients), initial sRGB.
    pub svg_color_interpolation: SvgFilterColorInterpolation,
    pub grid_template_columns: Vec<GridTrackSize>,
    pub grid_template_rows: Vec<GridTrackSize>,
    pub grid_template_areas: Vec<Vec<String>>,
    pub auto_repeat_columns: Vec<GridTrackSize>,
    pub auto_fit_columns: bool,
    /// `grid-template-rows` `auto-fill`/`auto-fit` pattern, as for columns.
    pub auto_repeat_rows: Vec<GridTrackSize>,
    pub auto_fit_rows: bool,
    /// Line names inside the auto-repeat patterns (columns, rows), by
    /// position in the pattern. `None` when neither pattern names a line.
    pub auto_repeat_line_names: Option<Box<[std::collections::HashMap<String, Vec<usize>>; 2]>>,
    /// `subgrid ... repeat(auto-fill, <line-names>+)` per axis (columns,
    /// rows): the line the pattern starts at, its number of name sets and
    /// the number of fixed name sets around it. The pattern's names are in
    /// `auto_repeat_line_names` (css-grid-2 §9).
    pub subgrid_auto_fill: [Option<(usize, usize, usize)>; 2],
    /// Layout-only: on the expanded style a grid lays out with, the
    /// `[start, end)` explicit tracks the `auto-fit` repetitions produced
    /// (columns, rows), which collapse when empty (css-grid-1 §7.2.3.2).
    pub auto_fit_ranges: [Option<(u32, u32)>; 2],
    pub gradient_stops: Vec<GradientStop>,
    pub gradient_interpolation: Option<crate::css::color_interpolation::ColorInterpolationMethod>,
    /// The whole `filter(<gradient>, <filters>)` source of the primary layer
    /// when its list runs over the rasterized gradient (`blur()`,
    /// `drop-shadow()` or `url()`); per-pixel lists are folded into the stops.
    pub gradient_filter: Option<String>,
    /// A pseudo-element's `content` text when it has a `filter(<url>, …)`
    /// image, kept after the cascade clears `content` (its parts live in
    /// `content_template`); `cascade::set_generated_image_filter` reads it.
    pub content_image_filters: Option<Box<str>>,
    /// css-link-params-1 `link-parameters` (not inherited; `None` is
    /// `none`): the parameters this element passes to the SVG images it
    /// references (`svg::resources::document_with_link_parameters`).
    pub(crate) link_parameters: Option<Arc<LinkParameters>>,
    /// On an SVG `<use>` element, during paint only: this frame's animation
    /// samples of its instance elements, by corresponding element id, each
    /// sampled against the instance's own underlying style
    /// (`Document::use_instance_samples`), and its styled shadow tree
    /// (SVG 2 §5.6.2; `svg::instance`), set and restored with the scoped
    /// animation overrides. A `<use>` inside an instance tree keeps its own.
    pub(crate) use_instance: Option<std::sync::Arc<crate::svg::instance::UseInstancePaint>>,
    pub animations: Vec<ParsedAnimation>,
    /// Longhands an `!important` declaration set on an animated element;
    /// CSS animations do not override them (css-cascade-5 §6.1).
    pub important_properties: Vec<crate::css::properties::PropertyId>,
    pub animation_longhands: Option<Box<AnimationLonghands>>,
    pub transitions: Vec<ParsedTransition>,
    pub transition_longhands: Option<Box<TransitionLonghands>>,
    pub font_variation_settings: Vec<(String, f32)>,
    /// None is the initial `none` (CSS Fonts 5 §3.3).
    pub font_size_adjust: Option<crate::css::font_adjust::FontSizeAdjust>,
    /// `font-optical-sizing: none`; false is the initial `auto`.
    pub font_optical_sizing_none: bool,
    /// None is `normal`; otherwise the 1-4 character tag without trailing padding.
    pub font_language_override: Option<Box<str>>,
    pub font_feature_settings: Vec<(String, u32)>,
    pub compiled_font_feature_settings: Option<std::sync::Arc<cosmic_text::FontFeatures>>,
    pub(crate) compiled_variant_features: Option<std::sync::Arc<crate::fonts::CompiledVariantFeatures>>,
    /// Specified quote system, independently of its used language binding.
    pub quotes: CssQuotes,
    pub content: String,
    pub content_value: Option<std::sync::Arc<CssContentValue>>,
    /// Parsed counter and quote operations retained for document-order updates.
    pub content_template: Vec<GeneratedContentPart>,
    /// Resolved mixed counter content, retained only when image symbols occur.
    pub resolved_counter_parts: Vec<GeneratedContentPart>,
    /// Canonical authored containment keywords; empty is the initial `none`.
    pub contain: String,
    pub contain_intrinsic_width_auto: bool,
    pub contain_intrinsic_height_auto: bool,
    pub filter: String,
    pub backdrop_filter: String,
    pub box_shadow_values: Option<Arc<[crate::css::ShadowValue]>>,
    pub text_shadow_values: Option<Arc<[crate::css::ShadowValue]>>,
    pub mask_image_url: String,
    pub mask_image_set_source: Option<String>,
    pub mask_gradient: Option<Arc<MaskGradient>>,
    pub border_image_gradient: Option<Arc<GradientImage>>,
    pub additional_mask_images: Vec<MaskImageSource>,
    pub mask_mode: String,
    pub mask_repeat: String,
    pub mask_position: String,
    pub mask_size: String,
    pub mask_clip: String,
    pub mask_origin: String,
    pub mask_composite: String,
    /// Authored first-layer image-set(), retained for DPR-aware resource selection.
    pub background_image_set_source: Option<String>,
    /// css-images-4 §2.1/§2.6: the first layer's `image(<color>)` or
    /// `cross-fade()` of colours, which paints as its two-stop gradient
    /// equivalent but reads back in its own form. Empty for `image(<color>)`
    /// (serialized from the first stop, so `currentcolor` stays live); the
    /// computed `cross-fade(…)` text otherwise.
    pub background_image_source: Option<Box<str>>,
    /// The first layer's `cross-fade()` over images, parsed once when the
    /// value is computed (its text is `background_image_source`).
    pub background_cross_fade: Option<std::sync::Arc<crate::css::property_defs::CrossFadeImage>>,
    /// css-page-3 §5.1 `page`: a page name, or `None` for `auto`.
    pub page_name: Option<String>,
    /// Flow-relative box properties as DECLARED, resolved to physical sides
    /// only once the cascade has finished — see `finalize_logical`.
    ///
    /// ⛔ Not mapped when applied. The mapping depends on the element's
    /// COMPUTED `direction` and `writing-mode` (css-logical-1 §4,
    /// css-writing-modes-4 §6.4), so mapping at declaration time makes the
    /// result depend on where in the block `direction` happened to be written
    /// — `{ inset-inline-start: 10px; direction: rtl }` and the same two
    /// declarations in the other order disagreed. Same class as
    /// `current_color_props`.
    pub logical_declarations: Vec<LogicalDeclaration>,
    /// css-borders-4 §3.9 `corner-*-shape` superellipse parameters (top-left,
    /// top-right, bottom-right, bottom-left); `round` is 1 (`css::corner_shape`).
    pub(crate) corner_shapes: [f32; 4],
    /// css-borders-4 §7 `border-shape`; `None` is `none`.
    pub(crate) border_shape: Option<Arc<crate::css::border_shape::BorderShape>>,
    /// Per-side `overflow-clip-margin-*` values (top, right, bottom, left;
    /// css-overflow-4 §3.2) once the sides differ. `None`: every side is
    /// `ComputedStyle::overflow_clip_margin`.
    pub(crate) overflow_clip_margin_sides: Option<Box<[String; 4]>>,
    /// An inline box's font-relative border widths (top, right, bottom,
    /// left) as specified, with the device pixel ratio they were snapped at.
    /// The computed widths are absolute (`apply::snap_line_widths`), but on
    /// the first line they resolve against the `::first-line` font size
    /// (css-pseudo-4 §3.1.1; `inline_layout::first_line_inline_box`).
    pub(crate) font_relative_border_widths: Option<Box<([CssLength; 4], f32)>>,
    /// The device pixel ratio to snap line widths at when a border,
    /// outline or column-rule width still needs font metrics (`ex`, `ch`,
    /// …) or a query container, so it resolves in layout
    /// (`apply::snap_line_widths`, `ComputedStyle::snap_layout_line_width`).
    pub(crate) layout_line_width_dpr: Option<f32>,
    /// `position-area` (css-anchor-position-1 §3.1).
    pub position_area: AnchorText,
    /// `position-try-fallbacks`, serialized canonically, and `position-try-order`.
    pub position_try_fallbacks: AnchorText,
    pub position_try_order: PositionTryOrder,
    /// The declaring tree scopes of `anchor-name`, `position-anchor`,
    /// `animation-name`, `view-transition-name` and `view-transition-class`
    /// (css-scoping-1 §3.5), in `css::tree_scope`'s raw encoding: 0 until
    /// stamped, read as the document. Not inherited.
    pub(crate) tree_scopes: [u32; 5],
    /// The specified class list and the capture discovery boundary.
    pub(crate) view_transition_values: Option<Box<ViewTransitionValues>>,
    /// `block-ellipsis` (inherited) and `continue` (css-overflow-4 §5).
    pub block_ellipsis: BlockEllipsis,
    pub overflow_continue: OverflowContinue,
    /// `line-clamp: <integer> auto`: the count clamp also clamps at the
    /// height limit when that comes first (WPT `line-clamp-041`).
    pub line_clamp_height_too: bool,
    /// Set while `justify-self` or `align-self` is `anchor-center`.
    pub anchor_center: AnchorText,
    /// `anchor-scope`: `all` or a dashed-ident list (none when unset).
    pub anchor_scope: AnchorText,
    /// `position-visibility` other than the initial `anchors-visible`.
    pub position_visibility: AnchorText,
    /// Layout hid this box for `position-visibility`; its cascaded
    /// `visibility` was `visible`.
    pub position_visibility_hidden: bool,
    /// The motion-path longhands (motion-1), while any is non-initial.
    pub motion: Option<Box<MotionStyle>>,
    /// `animation-range-start` and `-end` computed lists; `None` is `normal`.
    pub animation_range: Option<Box<(String, String)>>,
    /// The coordinated `view-timeline` list, serialized; `None` is `none`.
    pub view_timeline: Option<Box<str>>,
    /// `timeline-scope`; `None` is `none`.
    pub timeline_scope: Option<Box<str>>,
    /// `transform-origin`, as offsets from the reference box's top-left corner
    /// — a percentage is a fraction of the box, a length is absolute.
    ///
    /// Kept in rare storage so ordinary elements do not pay for three lengths.
    /// `None` represents the initial `50% 50% 0`.
    pub transform_origin: Option<Arc<TransformOrigin>>,
    /// Parsed perspective origin; absent means the initial centered position.
    pub perspective_origin: Option<Arc<[CssLength; 2]>>,
    /// Additional background layers (2nd, 3rd, etc.) for multi-layer backgrounds.
    pub additional_background_layers: Vec<BackgroundLayer>,
    /// Image-list length, independent of slots created by other background lists.
    pub background_image_count: usize,
    /// Authored list lengths for size, position-x/y, repeat, clip, origin,
    /// attachment, and blend mode. Needed when an image list grows later.
    pub background_list_lengths: [u16; 8],
    /// The computed `zoom` (css-viewport-1 §5) when it is not 1; `None` is 1,
    /// so the common `zoom: 1` allocates nothing.
    pub zoom: Option<f32>,
    /// css-layout-api-1 §3.1 `display: layout(<ident>)`: the interned name
    /// (`css::layout_function`); 0 for every other `display`.
    pub layout_name: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TransformOrigin {
    pub x: CssLength,
    pub y: CssLength,
    pub z: CssLength,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MaskImageSource {
    pub url: String,
    pub image_set_source: Option<String>,
    pub gradient: Option<Arc<MaskGradient>>,
}

/// A generated `<image>` value (css-images-4 §2): its canonical source
/// text and what it is. Image slots that hold more than a URL (mask layers,
/// `border-image-source`, `content`) carry one of these behind an `Arc`, so
/// a new kind of generated image costs no style field.
#[derive(Clone, Debug, PartialEq)]
pub struct GeneratedImage {
    pub source: String,
    pub kind: GeneratedKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum GeneratedKind {
    /// A `<gradient>` (and the generated functions that paint as one).
    Gradient(BackgroundLayer),
    /// css-paint-api-1 §5 `paint()`: `source` is its canonical text
    /// (`css::paint_function`), drawn from the document's paint worklets.
    Paint,
}

impl GeneratedImage {
    pub(crate) fn gradient_image(source: String, image: BackgroundLayer) -> Self {
        Self { source, kind: GeneratedKind::Gradient(image) }
    }

    pub(crate) fn paint(source: String) -> Self {
        Self { source, kind: GeneratedKind::Paint }
    }

    /// The gradient layer, or `None` for a `paint()` image.
    pub fn gradient(&self) -> Option<&BackgroundLayer> {
        match &self.kind { GeneratedKind::Gradient(layer) => Some(layer), GeneratedKind::Paint => None }
    }

    pub(crate) fn gradient_mut(&mut self) -> Option<&mut BackgroundLayer> {
        match &mut self.kind { GeneratedKind::Gradient(layer) => Some(layer), GeneratedKind::Paint => None }
    }

    pub fn is_paint(&self) -> bool { matches!(self.kind, GeneratedKind::Paint) }
}

pub type GradientImage = GeneratedImage;
pub type MaskGradient = GeneratedImage;

impl MaskImageSource {
    pub(crate) fn url_for_dpr(&self, dpr: f32) -> String {
        self.image_set_source
            .as_deref()
            .and_then(|source| {
                crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio(source, dpr)
            })
            .unwrap_or_else(|| self.url.clone())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BackgroundLayer {
    pub image_url: String,
    pub image_set_source: Option<String>,
    pub gradient_type: GradientType,
    pub gradient_angle: f32,
    pub gradient_direction: GradientDirection,
    pub gradient_radial_shape: GradientRadialShape,
    pub gradient_radial_size: GradientRadialSize,
    pub gradient_radial_radius_x: CssLength,
    pub gradient_radial_radius_y: CssLength,
    pub gradient_radial_position_x: CssLength,
    pub gradient_radial_position_y: CssLength,
    pub gradient_stops: Vec<GradientStop>,
    pub gradient_interpolation: Option<crate::css::color_interpolation::ColorInterpolationMethod>,
    /// As `RareStyle::gradient_filter`, for this layer.
    pub gradient_filter: Option<String>,
    /// As `RareStyle::background_image_source`, for this layer.
    pub image_source: Option<Box<str>>,
    /// As `RareStyle::background_cross_fade`, for this layer.
    pub cross_fade: Option<std::sync::Arc<crate::css::property_defs::CrossFadeImage>>,
    pub position_x: CssLength,
    pub position_y: CssLength,
    pub size: BackgroundSize,
    pub size_w: CssLength,
    pub size_h: CssLength,
    pub repeat: BackgroundRepeat,
    pub attachment: BackgroundAttachment,
    pub origin: BackgroundClip,
    pub clip: BackgroundClip,
    pub blend_mode: String,
}

impl BackgroundLayer {
    pub(crate) fn image_url_for_dpr(&self, dpr: f32) -> String {
        self.image_set_source
            .as_deref()
            .and_then(|source| {
                crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio(source, dpr)
            })
            .unwrap_or_else(|| self.image_url.clone())
    }
}

impl RareStyle {
    pub(crate) fn view_transition_class(&self) -> Option<&ViewTransitionClasses> {
        self.view_transition_values.as_deref()?.classes.as_ref()
    }

    pub(crate) fn view_transition_scope_all(&self) -> bool {
        self.view_transition_values.as_deref().is_some_and(|values| values.scope_all)
    }

    pub(crate) fn view_transition_group(&self) -> &ViewTransitionGroupValue {
        static NORMAL: ViewTransitionGroupValue = ViewTransitionGroupValue::Normal;
        self.view_transition_values.as_deref().map_or(&NORMAL, |values| &values.group)
    }

    pub const EMPTY: RareStyle = RareStyle {
        highlight_styles: None,
        highlight_keeps_text_color: false,
        highlight_ua_pair: false,
        highlight_declared_lines: false,
        highlight_background_current: false,
        highlight_shared: false,
        viewport_style_axes: 0,
        inherits_reset_property: false,
        hyphenate_limit_chars: [0; 3],
        position_try_inherits: 0,
        calculated_order: None,
        calculated_z_index: None,
        calculated_opacity: None,
        metric_scalars: None,
        slider_orientation: SliderOrientation::Auto,
        cursor_images: None,
        image_rendering: ImageRendering::Auto,
        object_view_box: None,
        image_orientation_none: false,
        touch_action: TouchAction::AUTO,
        flow_tolerance: FlowTolerance::Normal,
        block_step_size: None,
        block_step: crate::css::rhythm::BlockStepKeywords(0),
        grid_lanes_direction: GridLanesDirection { axis: 0, fill_reverse: false, track_reverse: false },
        grid_lanes_pack_dense: false,
        root_own_writing: None,
        box_decoration_break: BoxDecorationBreak::Slice,
        svg_mask_type: SvgMaskType::Luminance,
        svg_non_scaling_stroke: false,
        svg_clip_evenodd: false,
        svg_text_anchor: 0,
        svg_dominant_baseline: 0,
        svg_path: None,
        svg_geometry: [None, None, None, None, None, None, None],
        aspect_ratio_components: None,
        grid_auto_columns_tail: Vec::new(),
        grid_auto_rows_tail: Vec::new(),
        grid_placement: None,
        box_alignment: None,
        accent_color: None,
        accent_current_color: false,
        container_scroll_state: false,
        container_anchored: false,
        anchored_fallback: 0,
        position_try_chosen: None,
        will_change_stacking: false,
        will_change_filter_containing_block: false,
        text_align_last: None,
        text_stroke_width: CssLength::Zero,
        text_stroke_color: None,
        text_fill_color: None,
        fill_stroke: None,
        table_spacing_owner: None,
        decoration_thickness_owner: None,
        fill_stroke_provenance: 0,
        paint_order: None,
        text_decoration_from_font: false,
        decoration_origins: None,
        text_decoration_inset: None,
        text_decoration_skip_spaces: SKIP_SPACES_START | SKIP_SPACES_END,
        text_box_trim: 0,
        text_box_edge: crate::css::text_box::TextBoxEdge::AUTO,
        text_fit: crate::css::text_spacing::TextFit(0),
        text_group_align: TextGroupAlign::None,
        ruby_inline_context: false,
        text_decoration_current_color: true,
        clip_path_data: None,
        clip_path_inset_round: None,
        current_color_props: 0,
        current_color_functions: Vec::new(),
        system_color_keywords: [0; crate::css::forced_colors::SYSTEM_COLOR_SLOTS],
        specified_svg_paint_props: 0,
        svg_fill_paint: None,
        svg_stroke_paint: None,
        text_decoration_fill: DecorationPaint::MatchText,
        text_decoration_stroke: DecorationPaint::MatchText,
        svg_stroke_width: None,
        svg_stroke_dasharray: None,
        svg_stroke_dashoffset: None,
        svg_flood_color: Color::BLACK,
        svg_flood_opacity: 1.0,
        svg_stop_color: Color::BLACK,
        svg_stop_opacity: 1.0,
        svg_lighting_color: Color::WHITE,
        svg_filter_color_interpolation: SvgFilterColorInterpolation::LinearRgb,
        svg_color_interpolation: SvgFilterColorInterpolation::Srgb,
        logical_declarations: Vec::new(),
        corner_shapes: [1.0; 4],
        border_shape: None,
        overflow_clip_margin_sides: None,
        font_relative_border_widths: None,
        layout_line_width_dpr: None,
        position_area: AnchorText::NONE,
        position_try_fallbacks: AnchorText::NONE,
        position_try_order: PositionTryOrder::Normal,
        tree_scopes: [0; 5],
        view_transition_values: None,
        anchor_scope: AnchorText::NONE,
        anchor_center: AnchorText::NONE,
        block_ellipsis: BlockEllipsis::NoEllipsis,
        overflow_continue: OverflowContinue::Auto,
        line_clamp_height_too: false,
        position_visibility: AnchorText::NONE,
        position_visibility_hidden: false,
        motion: None,
        animation_range: None,
        view_timeline: None,
        timeline_scope: None,
        transform_origin: None,
        perspective_origin: None,
        additional_background_layers: Vec::new(),
        background_list_lengths: [1; 8],
        zoom: None,
        background_image_count: 1,
        grid_template_columns: Vec::new(),
        grid_template_rows: Vec::new(),
        grid_template_areas: Vec::new(),
        auto_repeat_columns: Vec::new(),
        auto_fit_columns: false,
        auto_repeat_rows: Vec::new(),
        auto_fit_rows: false,
        auto_repeat_line_names: None,
        subgrid_auto_fill: [None; 2],
        auto_fit_ranges: [None; 2],
        gradient_stops: Vec::new(),
        gradient_interpolation: None,
        gradient_filter: None,
        content_image_filters: None,
        link_parameters: None,
        use_instance: None,
        animations: Vec::new(),
        important_properties: Vec::new(),
        animation_longhands: None,
        transitions: Vec::new(),
        transition_longhands: None,
        font_variation_settings: Vec::new(),
        font_size_adjust: None,
        font_optical_sizing_none: false,
        font_language_override: None,
        font_feature_settings: Vec::new(),
        compiled_font_feature_settings: None,
        compiled_variant_features: None,
        quotes: CssQuotes::Auto,
        content: String::new(),
        content_value: None,
        content_template: Vec::new(),
        resolved_counter_parts: Vec::new(),
        contain: String::new(),
        contain_intrinsic_width_auto: false,
        contain_intrinsic_height_auto: false,
        filter: String::new(),
        backdrop_filter: String::new(),
        box_shadow_values: None,
        text_shadow_values: None,
        mask_image_url: String::new(),
        mask_image_set_source: None,
        mask_gradient: None,
        border_image_gradient: None,
        additional_mask_images: Vec::new(),
        mask_mode: String::new(),
        mask_repeat: String::new(),
        mask_position: String::new(),
        mask_size: String::new(),
        mask_clip: String::new(),
        mask_origin: String::new(),
        mask_composite: String::new(),
        background_image_set_source: None,
        background_image_source: None,
        background_cross_fade: None,
        page_name: None,
        layout_name: 0,
    };
}

impl Default for RareStyle {
    fn default() -> Self {
        Self {
            // Preserve the public storage defaults independently of CSS defaults.
            svg_flood_color: Color::default(),
            svg_flood_opacity: 0.0,
            background_list_lengths: [0; 8],
            background_image_count: 0,
            ..Self::EMPTY
        }
    }
}

impl ComputedStyle {
    /// The used appearance is primitive: `appearance: none`, or a widget that
    /// fell back because author CSS restyled it (css-ui-4 §7.2).
    pub fn primitive_appearance(&self) -> bool {
        self.appearance == "none" || self.appearance_devolved
    }

    /// Share every field group that equals `previous`'s, so the next
    /// comparison of the two styles stops at the group pointers.
    pub fn adopt_equal_groups(&mut self, previous: &ComputedStyle) {
        self.spacing.adopt_if_equal(&previous.spacing);
        self.effects.adopt_if_equal(&previous.effects);
        self.layout.adopt_if_equal(&previous.layout);
        self.background.adopt_if_equal(&previous.background);
        self.border.adopt_if_equal(&previous.border);
        self.box_.adopt_if_equal(&previous.box_);
        self.text.adopt_if_equal(&previous.text);
        self.font.adopt_if_equal(&previous.font);
    }

    pub fn font_synthesis(&self) -> webcanvas::fonts::FontSynthesis {
        webcanvas::fonts::FontSynthesis {
            weight: self.font.font_synthesis_weight,
            style: self.font.font_synthesis_style,
            small_caps: self.font.font_synthesis_small_caps,
            position: self.font.font_synthesis_position,
            upright_oblique: false,
            size_adjust: crate::css::font_adjust::size_adjust_of(self),
        }
    }

    pub(crate) fn shaping_font_features(&self) -> Option<std::sync::Arc<cosmic_text::FontFeatures>> {
        let explicit = self.explicit_font_features();
        let key = crate::fonts::variant_feature_key(self);
        if key.is_empty() {
            return explicit;
        }
        if let Some(compiled) = self.rare().compiled_variant_features.as_ref()
            && compiled.key == key && compiled.explicit == explicit
        {
            return Some(compiled.features.clone());
        }
        Some(crate::fonts::compile_variant_features(key, explicit).features)
    }

    pub(crate) fn prepare_shaping_font_features(&mut self) {
        let key = crate::fonts::variant_feature_key(self);
        if key.is_empty() {
            if self.rare().compiled_variant_features.is_some() {
                self.rare_mut().compiled_variant_features = None;
            }
            return;
        }
        let explicit = self.explicit_font_features();
        if self.rare().compiled_variant_features.as_ref()
            .is_some_and(|compiled| compiled.key == key && compiled.explicit == explicit)
        {
            return;
        }
        self.rare_mut().compiled_variant_features = Some(std::sync::Arc::new(crate::fonts::compile_variant_features(key, explicit)));
    }

    pub(crate) fn explicit_font_features(&self) -> Option<std::sync::Arc<cosmic_text::FontFeatures>> {
        let rare = self.rare();
        if rare.font_feature_settings.is_empty() {
            return None;
        }
        if let Some(features) = &rare.compiled_font_feature_settings
            && features.features.len() == rare.font_feature_settings.len()
            && features.features.iter().zip(&rare.font_feature_settings).all(|(feature, (tag, value))|
                feature.tag.as_bytes().as_slice() == tag.as_bytes() && feature.value == *value)
        {
            return Some(features.clone());
        }
        // Directly constructed styles remain valid without producer metadata.
        let mut features = cosmic_text::FontFeatures::new();
        for (tag, value) in &rare.font_feature_settings {
            if let Ok(bytes) = <&[u8; 4]>::try_from(tag.as_bytes()) {
                features.set(cosmic_text::FeatureTag::new(bytes), *value);
            }
        }
        Some(std::sync::Arc::new(features))
    }

    pub(crate) fn used_font_weight(&self) -> FontWeight {
        self.font.font_weight.with_weight_axis(&self.rare().font_variation_settings)
    }

    pub(crate) fn grid_auto_column_track(&self, offset: isize) -> &GridTrackSize {
        let tail = &self.rare().grid_auto_columns_tail;
        let index = offset.rem_euclid((tail.len() + 1) as isize) as usize;
        if index == 0 { &self.layout.grid_auto_columns } else { &tail[index - 1] }
    }

    pub(crate) fn grid_auto_row_track(&self, offset: isize) -> &GridTrackSize {
        let tail = &self.rare().grid_auto_rows_tail;
        let index = offset.rem_euclid((tail.len() + 1) as isize) as usize;
        if index == 0 { &self.layout.grid_auto_rows } else { &tail[index - 1] }
    }

    pub(crate) fn mask_source_key(&self, index: usize) -> Option<&str> {
        let rare = self.rare();
        if index == 0 {
            Some(
                rare.mask_image_set_source
                    .as_deref()
                    .unwrap_or(&rare.mask_image_url),
            )
        } else {
            let layer = rare.additional_mask_images.get(index - 1)?;
            Some(layer.image_set_source.as_deref().unwrap_or(&layer.url))
        }
    }

    pub(crate) fn mask_image_url_for_dpr(&self, dpr: f32) -> String {
        self.rare()
            .mask_image_set_source
            .as_deref()
            .and_then(|source| {
                crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio(source, dpr)
            })
            .unwrap_or_else(|| self.rare().mask_image_url.clone())
    }

    pub(crate) fn background_image_url_for_dpr(&self, dpr: f32) -> String {
        self.rare()
            .background_image_set_source
            .as_deref()
            .and_then(|source| {
                crate::css::property_defs::extract_image_set_url_for_device_pixel_ratio(source, dpr)
            })
            .unwrap_or_else(|| self.background.background_image_url.clone())
    }

    /// Conservative paint-only comparison. Unlisted properties, including
    /// typography and generated content, still require geometry/inline runs.
    pub(crate) fn reuses_geometry_from(&self, old: &Self) -> bool {
        self.reuses_geometry_impl(old, false)
    }

    /// The caller must preserve container style-query reevaluation before
    /// opting into inherited color-only reuse. Other callers stay conservative.
    pub(crate) fn reuses_geometry_from_with_paint_color(&self, old: &Self) -> bool {
        self.reuses_geometry_impl(old, true)
    }

    pub(crate) fn rounded_corners_affect_geometry(&self) -> bool {
        self.box_.float != Float::None && !self.shape_outside.trim().eq_ignore_ascii_case("none")
    }

    fn reuses_geometry_impl(&self, old: &Self, paint_color: bool) -> bool {
        if self == old {
            return true;
        }
        if self.rare.is_none() && old.rare.is_some() {
            // The comparison below already normalizes allocated defaults on
            // entry. Use that same path on exit, including paint-only background
            // bookkeeping, without allocating rare storage on either live style.
            let mut defaults = RareStyle::EMPTY;
            defaults.background_list_lengths = old.rare().background_list_lengths;
            defaults.background_image_count = old.rare().background_image_count;
            defaults.image_rendering = old.rare().image_rendering;
            defaults.svg_filter_color_interpolation = old.rare().svg_filter_color_interpolation;
            defaults.svg_color_interpolation = old.rare().svg_color_interpolation;
            defaults.slider_orientation = old.rare().slider_orientation;
            if old.rare() == &defaults {
                return old.reuses_geometry_impl(self, paint_color);
            }
        }
        let mut comparable = self.clone();
        let image_rendering = crate::css::property_defs::inherited_property_mask(
            crate::css::properties::PropertyId::ImageRendering);
        let paint_inheritance = image_rendering | crate::css::property_defs::inherited_property_mask(
            crate::css::properties::PropertyId::ColorInterpolationFilters)
            | crate::css::property_defs::inherited_property_mask(crate::css::properties::PropertyId::ColorInterpolation);
        comparable.local_inherited_properties =
            (comparable.local_inherited_properties & !paint_inheritance)
                | (old.local_inherited_properties & paint_inheritance);
        if paint_color {
            comparable.text.color = old.text.color;
            // Color ownership affects later inheritance, not measured geometry.
            // Preserve it on the live style; normalize only this comparison copy.
            let color = crate::css::property_defs::inherited_property_mask(
                crate::css::properties::PropertyId::Color);
            comparable.local_inherited_properties =
                (comparable.local_inherited_properties & !color)
                    | (old.local_inherited_properties & color);
            let current = self.rare().current_color_props & old.rare().current_color_props;
            if current & CURRENT_COLOR_SVG_FILL != 0
                && self.svg_fill == Some(self.text.color) && old.svg_fill == Some(old.text.color)
            { comparable.svg_fill = old.svg_fill; }
            if current & CURRENT_COLOR_SVG_STROKE != 0
                && self.svg_stroke == Some(self.text.color) && old.svg_stroke == Some(old.text.color)
            { comparable.svg_stroke = old.svg_stroke; }
            if current & CURRENT_COLOR_TEXT_DECOR != 0
                && self.box_.text_decoration_color == Some(self.text.color)
                && old.box_.text_decoration_color == Some(old.text.color)
            { comparable.box_.text_decoration_color = old.box_.text_decoration_color; }
            // A dormant decoration color cannot change measured runs. Active
            // decorations retain their cache-refresh policy in the caller.
            if [self, old].iter().all(|style| !style.box_.text_decoration.has_lines())
            {
                comparable.box_.text_decoration_color = old.box_.text_decoration_color;
            }
            if self.rare().accent_current_color && old.rare().accent_current_color
                && self.rare().accent_color == Some(self.text.color)
                && old.rare().accent_color == Some(old.text.color)
            { comparable.rare_mut().accent_color = old.rare().accent_color; }
            if self.text.caret_current_color && old.text.caret_current_color
                && self.text.caret_color == Some(self.text.color)
                && old.text.caret_color == Some(old.text.color)
            { comparable.text.caret_color = old.text.caret_color; }
            if self.text.caret_text_current_color && old.text.caret_text_current_color
                && self.text.caret_text_color == Some(self.text.color)
                && old.text.caret_text_color == Some(old.text.color)
            { comparable.text.caret_text_color = old.text.caret_text_color; }
            macro_rules! normalize_pseudo_paint {
                ($($field:ident),+ $(,)?) => {
                    $(if let (Some(new), Some(previous)) = (&self.$field, &old.$field) {
                        if new.reuses_geometry_impl(previous, true) {
                            comparable.$field = old.$field.clone();
                        }
                    })+
                };
            }
            normalize_pseudo_paint!(before_style, after_style, selection_style,
                placeholder_style, marker_style, backdrop_style, file_selector_button_style,
                details_content_style, spelling_error_style, grammar_error_style,
                first_line_style, first_letter_style);
        }
        comparable.background.background_color = old.background.background_color;
        comparable.border.box_current_color_props = old.border.box_current_color_props;
        comparable.layout.column_rule_color = old.layout.column_rule_color;
        comparable.layout.gap_rule_colors.clone_from(&old.layout.gap_rule_colors);
        comparable.effects.box_shadow = old.effects.box_shadow.clone();
        comparable.box_.z_index = old.box_.z_index;
        comparable.box_.z_index_is_auto = old.box_.z_index_is_auto;
        comparable.effects.opacity = old.effects.opacity;
        comparable.text.cursor = old.text.cursor;
        comparable.border.border_top_color = old.border.border_top_color;
        comparable.border.border_right_color = old.border.border_right_color;
        comparable.border.border_bottom_color = old.border.border_bottom_color;
        comparable.border.border_left_color = old.border.border_left_color;
        // Shape exclusions can use these corners to change adjacent line widths.
        if !self.rounded_corners_affect_geometry() && !old.rounded_corners_affect_geometry() {
            comparable.border.border_radius = old.border.border_radius.clone();
            comparable.border.border_top_left_radius = old.border.border_top_left_radius.clone();
            comparable.border.border_top_right_radius = old.border.border_top_right_radius.clone();
            comparable.border.border_bottom_left_radius = old.border.border_bottom_left_radius.clone();
            comparable.border.border_bottom_right_radius = old.border.border_bottom_right_radius.clone();
            comparable.border.border_top_left_radius_y = old.border.border_top_left_radius_y.clone();
            comparable.border.border_top_right_radius_y = old.border.border_top_right_radius_y.clone();
            comparable.border.border_bottom_left_radius_y = old.border.border_bottom_left_radius_y.clone();
            comparable.border.border_bottom_right_radius_y = old.border.border_bottom_right_radius_y.clone();
        }
        // Outlines contribute ink overflow, not box geometry (CSS UI).
        comparable.border.outline_width = old.border.outline_width.clone();
        comparable.border.outline_style = old.border.outline_style;
        comparable.border.outline_auto = old.border.outline_auto;
        comparable.border.outline_color = old.border.outline_color;
        comparable.border.outline_offset = old.border.outline_offset.clone();
        comparable.border.outline_offset_inset = old.border.outline_offset_inset;
        comparable.border.outline_color_auto = old.border.outline_color_auto;
        // Widget fallback changes paint only: no layout reads it.
        comparable.appearance_devolved = old.appearance_devolved;
        comparable.hover_style = old.hover_style.clone();
        comparable.active_style = old.active_style.clone();
        comparable.visited_style = old.visited_style.clone();
        if comparable.rare.is_some() || old.rare.is_some() {
            let rare = comparable.rare_mut();
            rare.background_list_lengths = old.rare().background_list_lengths;
            rare.background_image_count = old.rare().background_image_count;
            rare.image_rendering = old.rare().image_rendering;
            rare.svg_filter_color_interpolation = old.rare().svg_filter_color_interpolation;
            rare.svg_color_interpolation = old.rare().svg_color_interpolation;
            rare.slider_orientation = old.rare().slider_orientation;
            rare.box_shadow_values = old.rare().box_shadow_values.clone();
            // Layout compares the quotient and auto flag, not CSSOM pair spelling.
            rare.aspect_ratio_components = old.rare().aspect_ratio_components;
        }
        if comparable.rare.as_deref() == Some(&RareStyle::EMPTY) && old.rare.is_none() {
            comparable.rare = None;
        }
        comparable == *old
    }

    /// CSS UI: negative offsets shrink independently on each axis, while
    /// the outer shape remains at least twice the outline width.
    /// A border, outline or column-rule width `length` that layout resolved
    /// to `px`, snapped as a line width (css-values-4 §5.1.1) when the
    /// cascade could not: lengths needing font metrics or a query container.
    pub(crate) fn snap_layout_line_width(&self, length: &CssLength, px: f32) -> f32 {
        match (self.rare().layout_line_width_dpr, length) {
            (_, CssLength::Px(_) | CssLength::Zero) | (None, _) => px,
            (Some(dpr), _) => crate::css::apply::snap_as_line_width(px.max(0.0), dpr),
        }
    }

    pub(crate) fn outline_geometry(&self, border: Rect, context: TransformCtx) -> OutlineGeometry {
        let resolve = |value: &CssLength| value.resolve_vp(context.font_px, 0.0,
            context.root_font_px, context.viewport_w, context.viewport_h);
        let inset = self.border.outline_offset_inset;
        let (width, offset) = if self.border.outline_auto {
            // Chrome 155 draws `outline-style: auto` as a 2px ring centred on
            // the border edge pushed out by `outline-offset`, whatever the
            // outline width (screenshots of 1px, 3px and 6px widths agree).
            // `inset` puts the whole ring inside the border edge.
            (OUTLINE_AUTO_RING_PX, if inset { -OUTLINE_AUTO_RING_PX }
                else { resolve(&self.border.outline_offset) - OUTLINE_AUTO_RING_PX / 2.0 })
        } else {
            let width = self.snap_layout_line_width(&self.border.outline_width,
                resolve(&self.border.outline_width).max(0.0));
            (width, if inset { -width } else { resolve(&self.border.outline_offset) })
        };
        let x_extent = offset.max(-border.w / 2.0) + width;
        let y_extent = offset.max(-border.h / 2.0) + width;
        OutlineGeometry { width, offset, rect: Rect::new(border.x - x_extent, border.y - y_extent,
            border.w + 2.0 * x_extent, border.h + 2.0 * y_extent) }
    }

    pub fn has_transform(&self) -> bool {
        !self.effects.css_transform.ops.is_empty()
            || !self.effects.css_translate.ops.is_empty()
            || !self.effects.css_rotate.ops.is_empty()
            || !self.effects.css_scale.ops.is_empty()
            || self.has_offset_path()
    }

    /// Effective painting order; reading the default never allocates.
    pub fn paint_order(&self) -> PaintOrder { self.rare().paint_order.unwrap_or_default() }

    /// Whether effective unprefixed paint owns the glyph fill channel.
    pub fn uses_unprefixed_fill(&self) -> bool {
        crate::css::fill_stroke::channel_selected(self, crate::css::fill_stroke::Target::Fill)
    }

    /// Whether effective unprefixed paint owns the glyph stroke channel.
    pub fn uses_unprefixed_stroke(&self) -> bool {
        crate::css::fill_stroke::channel_selected(self, crate::css::fill_stroke::Target::Stroke)
    }

    /// Read the rare properties. Never allocates.
    /// The `max-lines` limit in force: `continue` must clamp (css-overflow-4
    /// §5.4). `-webkit-legacy` clamps like `collapse`, but only on a box whose
    /// specified `display` is `-webkit-box`/`-webkit-inline-box` with
    /// `-webkit-box-orient: vertical` (§5.5.1; WPT `webkit-line-clamp-001`,
    /// `-002`, `-016`), as Chrome does.
    pub fn clamp_lines(&self) -> Option<u32> {
        self.box_.line_clamp.filter(|_| match self.rare().overflow_continue {
            OverflowContinue::Auto => false,
            OverflowContinue::WebkitLegacy => self.is_legacy_line_clamp_box(),
            OverflowContinue::Collapse | OverflowContinue::Discard => true,
        })
    }

    /// A vertical `-webkit-box`/`-webkit-inline-box`: where `-webkit-legacy`
    /// line clamping applies.
    pub(crate) fn is_legacy_line_clamp_box(&self) -> bool {
        self.box_.webkit_box && self.box_.webkit_box_orient_vertical
    }

    /// css-overflow-4 §5.4: `continue: collapse`/`discard` without `max-lines`
    /// clamps where the lines overflow the box's height limit.
    pub fn clamps_by_height(&self) -> bool {
        self.box_.line_clamp.is_none()
            && matches!(self.rare().overflow_continue, OverflowContinue::Collapse | OverflowContinue::Discard)
    }

    /// css-overflow-4 §5.4.1: a box that clamps its lines, by count or by
    /// height, is a line-clamp container, an independent block formatting
    /// context (WPT `line-clamp-bfc`).
    /// Whether the box clamps at its height limit: `continue` clamping
    /// without `max-lines`, or `line-clamp: <integer> auto`.
    pub fn has_height_clamp(&self) -> bool {
        self.clamps_by_height() || (self.rare().line_clamp_height_too && self.clamp_lines().is_some())
    }

    pub fn is_line_clamp_container(&self) -> bool {
        self.clamp_lines().is_some() || self.clamps_by_height()
    }

    /// css-borders-4 corner shapes when any corner is not `round`; `None`
    /// keeps every consumer on its plain rounded-rectangle path.
    pub(crate) fn border_shape(&self) -> Option<&crate::css::border_shape::BorderShape> {
        self.rare.as_ref()?.border_shape.as_deref()
    }

    pub(crate) fn corner_shapes(&self) -> Option<[f32; 4]> {
        self.rare.as_ref().map(|rare| rare.corner_shapes).filter(|shapes| shapes.iter().any(|&k| k != 1.0))
    }

    pub fn rare(&self) -> &RareStyle {
        static EMPTY: RareStyle = RareStyle::EMPTY;
        self.rare.as_deref().unwrap_or(&EMPTY)
    }

    /// Write the rare properties, allocating the box on first use.
    pub fn rare_mut(&mut self) -> &mut RareStyle {
        self.rare
            .get_or_insert_with(|| Box::new(RareStyle::EMPTY.clone()))
    }

    pub(crate) fn edit_view_transition_values(&mut self, edit: impl FnOnce(&mut ViewTransitionValues)) {
        let current = self.rare().view_transition_values.as_deref();
        let mut values = current.cloned().unwrap_or_default();
        edit(&mut values);
        let populated = values.classes.is_some() || values.scope_all
            || values.group != ViewTransitionGroupValue::Normal;
        if current != populated.then_some(&values) {
            self.rare_mut().view_transition_values = populated.then(|| Box::new(values));
        }
    }

    pub fn scrollbar_width_px(&self) -> f32 {
        match self.scrollbar_width.as_str() {
            "none" => 0.0,
            "thin" => 6.0,
            _ => 10.0,
        }
    }

    /// Whether the vertical scrollbar (and its gutter) sits on the physical
    /// left. css-overflow-4 puts the scrollbar gutter at the inline-end edge's
    /// counterpart for the block-axis bar; Blink and WPT
    /// (`css-scrollbars/scrollbar-width-001`/`-003`: an `rtl` container's
    /// content starts right of its border edge) place it on the left for a
    /// horizontal `rtl` box. Vertical writing modes keep it on the right
    /// (`scrollbar-width-002`/`-004`).
    pub(crate) fn vertical_scrollbar_on_left(&self) -> bool {
        self.text.direction == Direction::RTL && self.text.writing_mode == WritingMode::HorizontalTB
    }

    /// Gutters occupied at the physical left and right edges. The classic
    /// vertical scrollbar is on the right, or the left for horizontal `rtl`.
    /// `scrollbar-gutter` controls the gutters at the inline-start and
    /// inline-end edges (css-overflow-3 §scrollbar-gutter), which are the
    /// left and right ones only in horizontal-tb; a vertical box's are its
    /// top and bottom (`inline_axis_stable_gutters`).
    pub(crate) fn scrollbar_gutter_edges(&self, show_vertical: bool) -> (bool, bool) {
        if self.scrollbar_width_px() <= 0.0 {
            return (false, false);
        }
        let stable = self.text.writing_mode == WritingMode::HorizontalTB
            && self.scrollbar_gutter.split_whitespace().any(|token| token == "stable");
        let primary = show_vertical
            || (stable
                && matches!(
                    self.box_.overflow_y,
                    Overflow::Hidden | Overflow::Scroll | Overflow::Auto
                ));
        let both = primary
            && stable
            && self
                .scrollbar_gutter
                .split_whitespace()
                .any(|token| token == "both-edges");
        if self.vertical_scrollbar_on_left() { (primary, both) } else { (both, primary) }
    }

    /// A vertical box's `scrollbar-gutter: stable` gutters at its physical
    /// top and bottom, its inline-start and inline-end edges (css-overflow-3
    /// §scrollbar-gutter): present for `overflow-x: hidden | scroll | auto`,
    /// whether or not the horizontal bar shows. The bar itself always sits
    /// at the bottom, so `stable` reserves the bottom gutter and
    /// `both-edges` the top one too. Horizontal-tb boxes have none.
    pub(crate) fn inline_axis_stable_gutters(&self) -> (bool, bool) {
        let mut tokens = self.scrollbar_gutter.split_whitespace();
        if self.text.writing_mode == WritingMode::HorizontalTB || self.scrollbar_width_px() <= 0.0
            || !matches!(self.box_.overflow_x, Overflow::Hidden | Overflow::Scroll | Overflow::Auto)
            || !tokens.clone().any(|token| token == "stable")
        {
            return (false, false);
        }
        (tokens.any(|token| token == "both-edges"), true)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComputedStyle {
    /// Inherited properties whose winning value is local, not inherited.
    pub local_inherited_properties: InheritedPropertyMask,
    /// The properties almost nothing sets — `arenaplan.md` item 2.
    ///
    /// ⛔ MEASURED before building: 8 of 1,132 elements on demo.html set any of
    /// them (0.7%), and they cost 312 B in every `ComputedStyle` regardless.
    /// Boxing them is about 10% of tree memory.
    pub rare: Option<Box<RareStyle>>,

    // Display & layout model
    pub box_: StyleGroup<BoxGroup>,
    /// Nearest ancestor box's mode; display:contents forwards this context.
    pub(crate) box_parent_writing_mode: WritingMode,
    /// In-flow flex/grid items use z-index even with position: static.
    pub(crate) is_flex_or_grid_item: bool,
    /// css-ui-4 §7.2 widget fallback: a devolvable widget whose author CSS
    /// sets an appearance-disabling property renders with primitive
    /// appearance, while computed `appearance` still reads `auto`.
    pub(crate) appearance_devolved: bool,

    // Box model

    pub spacing: StyleGroup<SpacingStyle>,

    pub border: StyleGroup<BorderGroup>,




    // Positioning

    // Typography
    pub text: StyleGroup<TextGroup>,
    pub background: StyleGroup<BackgroundGroup>,
    pub svg_fill: Option<Color>,
    pub svg_stroke: Option<Color>,
    pub font: StyleGroup<FontGroup>,
    pub relative_font_weight_base: Option<FontWeight>,

    // List
    pub list_index: i32,

    // Flexbox
    pub layout: StyleGroup<LayoutGroup>,


    // Visual
    pub effects: StyleGroup<EffectsGroup>,

    // Gradient background

    // Background image / position / repeat / size

    // Outline

    // Text effects
    pub text_shadow: Arc<[TextShadow]>,

    // Object fit for replaced elements

    // Pseudo-element content and style
    pub before_content: String,
    pub after_content: String,
    pub marker_content: String,
    /// Full computed style for ::before (inherits from element, has its own declarations applied).
    pub before_style: Option<Arc<ComputedStyle>>,
    /// Full computed style for ::after.
    pub after_style: Option<Arc<ComputedStyle>>,
    /// Style for ::selection (background-color / color for selected text).
    pub selection_style: Option<Arc<ComputedStyle>>,
    /// Style for ::placeholder.
    pub placeholder_style: Option<Arc<ComputedStyle>>,
    /// Style for ::marker (color / font / content for list markers).
    pub marker_style: Option<Arc<ComputedStyle>>,
    /// Style for ::backdrop (modal/top-layer backdrop paint).
    pub backdrop_style: Option<Arc<ComputedStyle>>,
    /// Style for the native button part of `<input type=file>`.
    pub file_selector_button_style: Option<Arc<ComputedStyle>>,
    /// Style for the anonymous contents box of `<details>`.
    pub details_content_style: Option<Arc<ComputedStyle>>,
    /// Style for spelling-error highlights.
    pub spelling_error_style: Option<Arc<ComputedStyle>>,
    /// Style for grammar-error highlights.
    pub grammar_error_style: Option<Arc<ComputedStyle>>,
    /// Style for the first formatted line pseudo-element.
    pub first_line_style: Option<Arc<ComputedStyle>>,
    /// Style for the first formatted letter pseudo-element.
    pub first_letter_style: Option<Arc<ComputedStyle>>,

    // Caret and scrollbar theming
    pub scrollbar_thumb_color: Option<Color>,
    pub scrollbar_track_color: Option<Color>,

    // Table extras
    pub border_spacing_h: CssLength,
    pub border_spacing_v: CssLength,
    pub table_layout_fixed: bool,
    pub cell_padding: CssLength,

    // Per-corner border radius

    // Background image URL

    // Bidi & writing

    // Cursor

    // Page breaks
    pub break_before: BreakValue,
    pub break_after: BreakValue,
    pub break_inside: BreakInside,

    // Text extras

    // Clip-path
    // Legacy clip: rect(top, right, bottom, left) — absolute offsets from the element's border box.
    // Stored as [top, right, bottom, left] in px. Only applies to position:absolute/fixed.

    // Pointer events

    // Container queries
    pub container_name: String,
    pub container_type: ContainerType,

    // State styles — full computed-style overlays applied at render time (not layout time).
    // None means the element has no rule for that state.
    pub hover_style: Option<Box<ComputedStyle>>,
    pub active_style: Option<Box<ComputedStyle>>,
    pub visited_style: Option<Box<ComputedStyle>>,

    // List style image

    // Object position (for replaced elements / images)

    // Aspect ratio (width / height)
    // `auto <ratio>` prefers a replaced element's natural ratio when available.

    // Text decoration extras
    pub overflow_anchor: String,
    pub overflow_clip_margin: String,
    pub anchor_name: String,
    pub position_anchor: String,
    pub view_transition_name: String,
    pub animation_timeline: String,
    pub scroll_timeline: String,
    pub offset_path: String,
    pub scrollbar_width: String,
    pub scrollbar_gutter: String,
    pub appearance: String,
    pub field_sizing: String,
    pub margin_trim: String,

    // Scroll snap
    pub scroll_snap_type: ScrollSnapType,
    pub scroll_snap_align: ScrollSnapAlign,
    pub scroll_snap_stop: String,

    // Overscroll chaining
    pub overscroll_behavior_x: OverscrollBehavior,
    pub overscroll_behavior_y: OverscrollBehavior,

    // Containment

    // Will-change hints

    // Scroll padding
    pub scroll_padding_top: CssLength,
    pub scroll_padding_right: CssLength,
    pub scroll_padding_bottom: CssLength,
    pub scroll_padding_left: CssLength,
    pub scroll_margin_top: CssLength,
    pub scroll_margin_right: CssLength,
    pub scroll_margin_bottom: CssLength,
    pub scroll_margin_left: CssLength,

    // User interaction
    pub user_select: UserSelect,
    pub resize: Resize,

    // Shapes
    pub shape_outside: String,
    pub shape_margin: CssLength,
    /// css-shapes-1 §6.1 `shape-image-threshold`: the alpha an image shape's
    /// pixels must exceed, clamped to 0–1 (initial 0).
    pub shape_image_threshold: f32,

    // Background extras

    // Multi-column layout

    // Transform / filter (stored raw; actual matrix math not implemented)

    // Parsed transform / filter (for rendering)
    pub transform_style_3d: String,

    // Text underline offset


    // Misc
    pub scroll_behavior: ScrollBehavior,

    // Counters
    pub counter_reset: Vec<CounterReset>,
    pub counter_increment: Vec<(String, i32)>,
    pub counter_set: Vec<(String, i32)>,

    // Font extras

    // Custom properties (CSS variables)
    pub custom_props: Arc<crate::types::var_map::VarMap>,

    /// Link URL (inherited from `<a>` tags)
    pub href: String,
}

/// A marker only, for std's `Arc`/`Rc` equality fast path: with `Eq`,
/// `Arc<ComputedStyle>` equality (the pseudo and highlight styles a style
/// holds) answers `Arc::ptr_eq` before comparing contents, so equal shared
/// styles cost one pointer check. The style holds `f32`s, so a NaN-carrying
/// style is not reflexive by value; two references to the same style
/// comparing equal by pointer is the intended (style cache) semantics.
impl Eq for ComputedStyle {}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ContentVisibility {
    Visible,
    Auto,
    Hidden,
}
impl Default for ContentVisibility {
    fn default() -> Self {
        Self::Visible
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BoxShadow {
    pub offset_x: f32,
    pub offset_y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Color,
    pub inset: bool,
    /// The color is `currentcolor` (explicit or omitted). css-color-4 keeps
    /// the keyword as the computed value, so an inherited shadow resolves
    /// it against the inheriting element's own `color`.
    pub current_color: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientType {
    None,
    Linear,
    Radial,
    RepeatingLinear,
    RepeatingRadial,
    Conic,
    RepeatingConic,
}
impl GradientType {
    pub(crate) fn is_conic(self) -> bool {
        matches!(self, Self::Conic | Self::RepeatingConic)
    }
    pub(crate) fn is_radial(self) -> bool {
        matches!(self, Self::Radial | Self::RepeatingRadial)
    }

    pub(crate) fn paint_kind(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Linear => 1,
            Self::Radial => 2,
            Self::RepeatingLinear => 3,
            Self::RepeatingRadial => 4,
            Self::Conic => 5,
            Self::RepeatingConic => 6,
        }
    }
}
impl Default for GradientType {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientDirection {
    Angle(f32),
    Corner { x: i8, y: i8 },
}
impl Default for GradientDirection {
    fn default() -> Self {
        Self::Angle(180.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientRadialShape {
    Circle,
    Ellipse,
}
impl Default for GradientRadialShape {
    fn default() -> Self {
        Self::Ellipse
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GradientRadialSize {
    ClosestSide,
    FarthestSide,
    ClosestCorner,
    FarthestCorner,
}
impl Default for GradientRadialSize {
    fn default() -> Self {
        Self::FarthestCorner
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum GradientStopPosition {
    LengthPercentage(CssLength),
    Angle(f32), // degrees
}

impl From<CssLength> for GradientStopPosition {
    fn from(value: CssLength) -> Self {
        Self::LengthPercentage(value)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GradientStop {
    pub color: Color,
    pub position: f32, // normalized; may lie outside the nominal gradient line
    pub authored_position: Option<GradientStopPosition>,
    pub current_color: bool,
    pub interpolation_hint: bool,
    /// The authored components, kept only when one is `none` so that it can
    /// carry into the interpolation space (css-color-4 §12.2).
    pub(crate) authored: Option<Box<crate::css::color_interpolation::AuthoredColor>>,
    /// Not a legacy color, so the default interpolation space is Oklab.
    pub modern: bool,
    /// The stop was `currentcolor`, already resolved into `color` by
    /// `finalize_current_color`; a box painted with another inherited
    /// `color` (an inline box on the `::first-line`) recolours it.
    pub(crate) resolved_current_color: bool,
    /// A color function naming `currentcolor` (`color-mix(currentColor, …)`,
    /// `rgb(from currentcolor …)`), re-evaluated with the element's `color`
    /// wherever a bare `currentcolor` stop is; `current_color` is set too.
    pub(crate) current_source: Option<Box<str>>,
}

impl GradientStop {
    /// This `currentcolor` stop's color for an element whose `color` is `current`.
    pub(crate) fn current_color_value(&self, current: Color) -> Color {
        self.current_source.as_deref()
            .and_then(|source| crate::css::value_parse::parse_color_with_current_color(source, current))
            .unwrap_or(current)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TextOverflow {
    Clip,
    Ellipsis,
    String(String),
    /// Two-value syntax names the physical left and right edges.
    Pair(Box<[TextOverflow; 2]>),
}
impl TextOverflow {
    /// The marker drawn at the physical left or right edge, as painted: a
    /// `<string>` has its forced line breaks turned into spaces
    /// (`marker_text`).
    pub(crate) fn marker_at_edge(&self, right: bool, direction: Direction)
        -> Option<std::borrow::Cow<'_, str>> {
        match self {
            Self::Pair(edges) => edges[usize::from(right)].marker(),
            _ if right == (direction == Direction::LTR) => self.marker(),
            _ => None,
        }
    }

    fn marker(&self) -> Option<std::borrow::Cow<'_, str>> {
        match self {
            Self::Ellipsis => Some(std::borrow::Cow::Borrowed("…")),
            Self::String(text) => Some(marker_text(text)),
            _ => None,
        }
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        match self {
            Self::String(text) => text.capacity(),
            Self::Pair(edges) => {
                std::mem::size_of_val(&**edges) + edges.iter().map(Self::heap_bytes).sum::<usize>()
            }
            _ => 0,
        }
    }
}
impl Default for TextOverflow {
    fn default() -> Self {
        Self::Clip
    }
}

/// A `text-overflow` `<string>` is drawn on one line, so a forced line break
/// in it cannot break. Each run of forced breaks (LF, VT, FF, CR, NEL, LS,
/// PS), with any spaces or tabs around it, becomes one space, or nothing
/// between two East Asian wide characters (css-text-3 §4.1.3 segment break
/// transformation). WPT `text-overflow-string-016`..`-026`; Chrome agrees.
/// The authored string is kept for CSSOM.
pub(crate) fn marker_text(text: &str) -> std::borrow::Cow<'_, str> {
    let forced = |ch: char| matches!(ch, '\n' | '\u{b}' | '\u{c}' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}');
    if !text.contains(forced) {
        return std::borrow::Cow::Borrowed(text);
    }
    let blank = |ch: char| ch == ' ' || ch == '\t' || forced(ch);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if !blank(ch) {
            out.push(ch);
            continue;
        }
        let mut end = start + ch.len_utf8();
        let mut has_break = forced(ch);
        while let Some(&(index, next)) = chars.peek() {
            if !blank(next) { break; }
            has_break |= forced(next);
            end = index + next.len_utf8();
            chars.next();
        }
        if !has_break {
            out.push_str(&text[start..end]);
        } else if !crate::layout::collapsed_segment_break_removed(
            text[..start].chars().next_back(), text[end..].chars().next()) {
            out.push(' ');
        }
    }
    std::borrow::Cow::Owned(out)
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextShadow {
    pub offset_x: f32,
    pub offset_y: f32,
    pub blur: f32,
    pub color: Color,
    /// The color was `currentcolor` (or omitted): it computes to that
    /// keyword and inherits as such (css-color-4 §4.4), so an inheriting
    /// element's shadow takes its own `color` (`TextShadow::used_color`).
    pub current_color: bool,
}

impl TextShadow {
    /// The shadow's color for text whose `color` is `text_color`.
    pub fn used_color(&self, text_color: Color) -> Color {
        if self.current_color { text_color } else { self.color }
    }
}

pub(crate) fn empty_text_shadows() -> Arc<[TextShadow]> {
    static EMPTY: std::sync::LazyLock<Arc<[TextShadow]>> =
        std::sync::LazyLock::new(|| Arc::from([]));
    EMPTY.clone()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackgroundSize {
    Auto,
    Cover,
    Contain,
    Explicit,
}
impl Default for BackgroundSize {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackgroundRepeat {
    Repeat,
    RepeatX,
    RepeatY,
    NoRepeat,
    Space,
    Round,
    TwoValue(BackgroundRepeatAxis, BackgroundRepeatAxis),
}
impl Default for BackgroundRepeat {
    fn default() -> Self {
        Self::Repeat
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackgroundRepeatAxis {
    Repeat,
    NoRepeat,
    Space,
    Round,
}

impl BackgroundRepeat {
    pub fn axis_modes(self) -> (u8, u8) {
        fn mode(axis: BackgroundRepeatAxis) -> u8 {
            match axis {
                BackgroundRepeatAxis::NoRepeat => 0,
                BackgroundRepeatAxis::Repeat => 1,
                BackgroundRepeatAxis::Space => 2,
                BackgroundRepeatAxis::Round => 3,
            }
        }
        match self {
            BackgroundRepeat::NoRepeat => (0, 0),
            BackgroundRepeat::Repeat => (1, 1),
            BackgroundRepeat::RepeatX => (1, 0),
            BackgroundRepeat::RepeatY => (0, 1),
            BackgroundRepeat::Space => (2, 2),
            BackgroundRepeat::Round => (3, 3),
            BackgroundRepeat::TwoValue(x, y) => (mode(x), mode(y)),
        }
    }
}

/// css-link-params-1 `link-parameters: <param()>#`: each
/// `param(<dashed-ident>, <declaration-value>?)` by name and value, in
/// specified order (a later duplicate wins when applied).
#[derive(Clone, Debug, PartialEq)]
pub struct LinkParameters {
    pub(crate) params: Vec<(String, String)>,
}

impl LinkParameters {
    /// The computed value, as specified: `param(--a, v), param(--b, )`.
    pub(crate) fn serialize(&self) -> String {
        self.params.iter().map(|(name, value)| format!("param({name}, {value})")).collect::<Vec<_>>().join(", ")
    }
}

/// css-images-5 `object-view-box: <basic-shape-rect>`, as the insets of the
/// view box from the element's natural edges (`rect()`/`xywh()` are stored
/// as their equivalent `inset()`), with the specified text for CSSOM.
#[derive(Clone, Debug, PartialEq)]
pub struct ObjectViewBox {
    pub text: Box<str>,
    /// Top, right, bottom, left; percentages of the natural height/width.
    pub insets: [CssLength; 4],
}

impl ObjectViewBox {
    /// The view box `(x, y, width, height)` over natural dimensions
    /// `natural_w`×`natural_h`, or `None` where it is empty or inverted (WPT
    /// css-images `object-view-box-empty-bounds`/`-negative-bounds`: such a
    /// view box is ignored).
    pub(crate) fn rect(&self, natural_w: f32, natural_h: f32, font_px: f32, root_font_px: f32)
        -> Option<(f32, f32, f32, f32)> {
        let [top, right, bottom, left] = &self.insets;
        let (top, bottom) = (top.resolve(font_px, natural_h, root_font_px), bottom.resolve(font_px, natural_h, root_font_px));
        let (left, right) = (left.resolve(font_px, natural_w, root_font_px), right.resolve(font_px, natural_w, root_font_px));
        let (width, height) = (natural_w - left - right, natural_h - top - bottom);
        (width > 0.0 && height > 0.0 && width.is_finite() && height.is_finite()).then_some((left, top, width, height))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ObjectFit {
    Fill,
    Contain,
    Cover,
    None,
    ScaleDown,
}
impl Default for ObjectFit {
    fn default() -> Self {
        Self::Fill
    }
}

#[cfg(test)]
mod rare_geometry_representation_tests {
    use super::*;

    #[test]
    fn lazy_rare_allocation_preserves_every_implicit_default() {
        let implicit = ComputedStyle::default();
        let defaults = implicit.rare().clone();
        let public_defaults = RareStyle::default();
        let mut allocated = implicit.clone();
        assert_eq!(&*allocated.rare_mut(), &defaults);
        assert!(implicit.rare.is_none());
        assert!(allocated.rare.is_some());
        assert_eq!(implicit.rare(), allocated.rare());
        assert_eq!(&*allocated.rare_mut(), &RareStyle::EMPTY);
        assert_eq!(RareStyle::default(), public_defaults);
        assert_eq!(public_defaults.svg_flood_opacity, 0.0);
        assert_eq!(defaults.svg_flood_opacity, 1.0);
        for paint_color in [false, true] {
            assert!(implicit.reuses_geometry_impl(&allocated, paint_color));
            assert!(allocated.reuses_geometry_impl(&implicit, paint_color));
        }
        allocated.rare_mut().content = "owned mutation".into();
        assert_eq!(implicit.rare(), &defaults);
        let mut expected = defaults;
        expected.content = "owned mutation".into();
        assert_eq!(allocated.rare(), &expected);
    }

    #[test]
    fn image_rendering_is_checked_and_paint_only_in_both_directions() {
        let plain = ComputedStyle::default();
        let mut styled = plain.clone();
        crate::css::apply_property(&mut styled, "image-rendering", "auto");
        assert!(styled.rare.is_none(), "default sampling does not allocate rare state");
        crate::css::apply_property(&mut styled, "image-rendering", "p\\69 xelated");
        assert_eq!(styled.rare().image_rendering, ImageRendering::Pixelated);
        crate::css::apply_property(&mut styled, "image-rendering", "smooth junk");
        assert_eq!(styled.rare().image_rendering, ImageRendering::Pixelated);
        for paint_color in [false, true] {
            assert!(styled.reuses_geometry_impl(&plain, paint_color));
            assert!(plain.reuses_geometry_impl(&styled, paint_color));
        }
        assert!(!crate::types::animation_runtime::animation_property_affects_layout("image-rendering"));
        for (value, expected) in [("optimizeSpeed", ImageRendering::OptimizeSpeed),
            ("OPTIMIZEQUALITY", ImageRendering::OptimizeQuality)] {
            crate::css::apply_property(&mut styled, "image-rendering", value);
            assert_eq!(styled.rare().image_rendering,expected);
            assert!(crate::css::parser::supports_condition_matches(&format!("(image-rendering:{value})")));
        }
    }

    #[test]
    fn slider_orientation_reuses_geometry_without_normalizing_live_storage() {
        let plain = ComputedStyle::default();
        for value in ["left-to-right", "right-to-left", "top-to-bottom", "bottom-to-top"] {
            let mut oriented = plain.clone();
            crate::css::apply_property(&mut oriented, "slider-orientation", value);
            let orientation = oriented.rare().slider_orientation;
            for paint_color in [false, true] {
                assert!(plain.reuses_geometry_impl(&oriented, paint_color));
                assert!(oriented.reuses_geometry_impl(&plain, paint_color));
            }
            assert!(plain.rare.is_none());
            assert_eq!(oriented.rare().slider_orientation, orientation);
            crate::css::apply_property(&mut oriented, "width", "120px");
            assert!(!oriented.reuses_geometry_from(&plain));
        }
        assert!(!crate::types::animation_runtime::animation_property_affects_layout("slider-orientation"));
    }

    #[test]
    fn empty_rare_geometry_comparison_is_symmetric() {
        let plain = ComputedStyle::default();
        let mut allocated = plain.clone();
        allocated.rare = Some(Box::new(RareStyle::EMPTY));
        for paint_color in [false, true] {
            assert!(plain.reuses_geometry_impl(&allocated, paint_color));
            assert!(allocated.reuses_geometry_impl(&plain, paint_color));
        }
        assert!(plain.rare.is_none());
        assert!(allocated.rare.is_some());
    }

    #[test]
    fn background_bookkeeping_does_not_reflow_on_hover_exit() {
        let plain = ComputedStyle::default();
        let mut hovered = plain.clone();
        crate::css::apply_property(&mut hovered, "background", "red");
        crate::css::apply_property(&mut hovered, "box-shadow", "0 1px 3px black");
        crate::css::apply_property(&mut hovered, "z-index", "2");
        assert!(hovered.rare.is_some());
        for paint_color in [false, true] {
            assert!(hovered.reuses_geometry_impl(&plain, paint_color), "hover entry");
            assert!(plain.reuses_geometry_impl(&hovered, paint_color), "hover exit");
        }
        assert!(plain.rare.is_none());
        let mut sized = hovered.clone();
        sized.box_.width = CssLength::Px(12.0);
        assert!(!plain.reuses_geometry_from(&sized));
        assert!(!sized.reuses_geometry_from(&plain));
    }

    #[test]
    fn nondefault_rare_mask_and_quote_fields_still_reject_reuse() {
        let plain = ComputedStyle::default();
        for quotes in [false, true] {
            let mut changed = plain.clone();
            if quotes {
                changed.rare_mut().quotes = CssQuotes::None;
            } else {
                changed.rare_mut().mask_image_url = "mask.png".into();
            }
            for paint_color in [false, true] {
                assert!(!plain.reuses_geometry_impl(&changed, paint_color));
                assert!(!changed.reuses_geometry_impl(&plain, paint_color));
            }
        }
    }
}
