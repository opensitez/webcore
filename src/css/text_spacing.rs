//! css-text-4 §8 `text-spacing-trim` and §9 `text-autospace`: grammar and
//! canonical serialization (WPT `css-text/parsing/text-autospace-*.html`,
//! `text-spacing-trim-*.html`). Both are inherited keyword properties
//! whose initial value is `normal`.

/// `normal | <autospace> | auto`, where `<autospace>` is `no-autospace |
/// [ ideograph-alpha || ideograph-numeric || punctuation ] || [ insert |
/// replace ]`. Returns the canonical value: keywords lowercased, in the
/// grammar's order (`insert punctuation ideograph-alpha` reads back as
/// `ideograph-alpha punctuation insert`).
pub(crate) fn parse_text_autospace(value: &str) -> Option<String> {
    let parts = super::syntax::split_component_values(value);
    let lower: Vec<String> = parts.iter().map(|part| part.to_ascii_lowercase()).collect();
    match lower.as_slice() {
        [] => return None,
        [one] if matches!(one.as_str(), "normal" | "auto" | "no-autospace") => return Some(one.clone()),
        _ => {}
    }
    const ORDER: [&str; 5] = ["ideograph-alpha", "ideograph-numeric", "punctuation", "insert", "replace"];
    let mut seen = [false; 5];
    for keyword in &lower {
        let index = ORDER.iter().position(|name| *name == keyword.as_str())?;
        if seen[index] { return None; }
        seen[index] = true;
    }
    if seen[3] && seen[4] { return None; }
    Some(ORDER.iter().zip(seen).filter(|(_, on)| *on).map(|(name, _)| *name).collect::<Vec<_>>().join(" "))
}

/// `<spacing-trim> | auto`: one of `space-all | normal | space-first |
/// trim-start | trim-both | trim-all | auto`, lowercased.
pub(crate) fn parse_text_spacing_trim(value: &str) -> Option<String> {
    let keyword = super::syntax::keyword_token(value)?;
    const KEYWORDS: [&str; 7] = ["space-all", "normal", "space-first", "trim-start", "trim-both", "trim-all", "auto"];
    KEYWORDS.iter().find(|name| keyword.eq_ignore_ascii_case(name)).map(|name| (*name).to_string())
}

/// The spacing pairs `text-autospace` enables (css-text-4 §9.2). `normal`
/// and `auto` mean `ideograph-alpha ideograph-numeric`; `punctuation` and
/// `insert`/`replace` are parsed but not yet applied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Autospace {
    pub ideograph_alpha: bool,
    pub ideograph_numeric: bool,
    /// `text-spacing-trim` other than `space-all`: trim adjacent
    /// fullwidth punctuation (carried here so text tokenization takes one
    /// text-spacing request).
    pub trim_adjacent: bool,
    /// `text-spacing-trim`'s line-start trimming of fullwidth opening
    /// punctuation (css-text-4 §8.1).
    pub trim_start: LineStartTrim,
    /// `text-spacing-trim`'s line-end trimming of fullwidth closing
    /// punctuation.
    pub trim_end: LineEndTrim,
    /// Upright text in a vertical writing mode takes no autospace on
    /// either side (WPT `text-autospace-vertical-upright-001`).
    pub upright: bool,
    /// css-text-3 §8.2 `hanging-punctuation` flags (`HANG_FIRST`, …).
    pub hang: u8,
    /// css-text-4 §2.3 `word-space-transform` flags (`WORD_SPACE_*`).
    pub word_space: u8,
    pub language_key: u32,
    /// The content language, which classifies fullwidth colons and dots
    /// for `text-spacing-trim` (css-text-4 §8.5.3).
    pub locale: crate::types::CjkLocale,
    /// `text-transform: full-width`: spacing and trimming classify the
    /// fullwidth forms the text is drawn with (css-text-3 §2.1).
    pub full_width: bool,
}

impl Autospace {
    pub(crate) fn from_values(autospace: &str, spacing_trim: &str) -> Self {
        let (trim_start, trim_end) = line_edge_trims(spacing_trim);
        Self { trim_adjacent: trims_adjacent(spacing_trim), trim_start, trim_end, ..Self::from_value(autospace) }
    }

    pub(crate) fn for_style(style: &crate::types::ComputedStyle) -> Self {
        let mut spacing = Self::from_values(&style.text.text_autospace, &style.text.text_spacing_trim);
        spacing.hang = style.text.hanging_punctuation;
        spacing.word_space = style.text.word_space_transform;
        spacing.language_key = style.font.content_hyphenation;
        spacing.locale = style.font.content_locale;
        spacing.full_width = crate::css::case_mapping::TextTransformSpec::of(style).full_width;
        // Only vertical typographic modes stand text upright: `sideways-*`
        // ignore `text-orientation` (css-writing-modes-4 §5.1; WPT
        // `text-orientation-upright-srl-018` keeps the ideograph/Latin gap).
        // Combined text (`text-combine-upright: all`) is one upright glyph
        // too: no ideograph/alpha gap inside or around it from its side.
        if crate::layout::inline_layout::is_all_upright(style)
            || crate::layout::inline_layout::is_combined_upright(style)
        {
            spacing.ideograph_alpha = false;
            spacing.ideograph_numeric = false;
            spacing.upright = true;
        }
        spacing
    }

    pub(crate) fn from_value(value: &str) -> Self {
        match value {
            "normal" | "auto" => Self { ideograph_alpha: true, ideograph_numeric: true, ..Self::default() },
            "no-autospace" => Self::default(),
            list => Self {
                ideograph_alpha: list.split(' ').any(|word| word == "ideograph-alpha"),
                ideograph_numeric: list.split(' ').any(|word| word == "ideograph-numeric"),
                ..Self::default()
            },
        }
    }

    pub(crate) fn any(self) -> bool { self.ideograph_alpha || self.ideograph_numeric }

    /// Classify punctuation and autospace using the forms drawn on the line.
    /// Whitespace continues to use its source classification.
    pub(crate) fn spacing_char(self, ch: char) -> char {
        if self.full_width && !ch.is_whitespace() { crate::css::case_mapping::full_width_char(ch) }
        else { ch }
    }

    /// Whether 1/8ic of space goes between a character of class `before`
    /// and the following one of class `after`.
    pub(crate) fn spaces(self, before: SpacingClass, after: SpacingClass) -> bool {
        use SpacingClass::*;
        match (before, after) {
            (Ideograph, Letter) | (Letter, Ideograph) => self.ideograph_alpha,
            (Ideograph, Numeral) | (Numeral, Ideograph) => self.ideograph_numeric,
            _ => false,
        }
    }
}

/// css-text-4 §8.4.1 text-autospace character classes: Han-script
/// characters, kana (U+3041..30FF minus punctuation), CJK strokes and the
/// Katakana extension are ideographs; letters, marks and decimal digits
/// that are not East Asian Wide or Fullwidth are letters or numerals;
/// everything else is other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpacingClass {
    Ideograph,
    Letter,
    Numeral,
    Other,
    /// Combining marks, variation selectors and joiners take the class of
    /// the character they attach to.
    Transparent,
}

pub(crate) fn spacing_class(ch: char) -> SpacingClass {
    use unicode_script::{Script, UnicodeScript};
    let code = ch as u32;
    if (0x3041..=0x30FF).contains(&code) {
        return if matches!(code, 0x30A0 | 0x30FB) { SpacingClass::Other } else { SpacingClass::Ideograph };
    }
    if (0x31C0..=0x31FF).contains(&code) { return SpacingClass::Ideograph; }
    if ch.is_ascii() {
        return if ch.is_ascii_alphabetic() { SpacingClass::Letter }
            else if ch.is_ascii_digit() { SpacingClass::Numeral } else { SpacingClass::Other };
    }
    let script = ch.script();
    if script == Script::Han { return SpacingClass::Ideograph; }
    // css-text-4 §8.4.1: letters and numerals that UAX #11 calls Wide or
    // Fullwidth are neither ideographs nor non-ideographic letters, so they
    // never take autospace: fullwidth forms (`国ＡＢ`), U+3000, and the Wide
    // non-Han scripts (Hangul, Bopomofo, Yi, Tangut, Nushu, the kana
    // supplements). Chrome 155 spaces `한A` and `ㄅA`; this follows the spec.
    // Halfwidth forms (U+FF61..FFDC, East Asian Width H) stay letters, so
    // `ナｶ` is spaced per spec where Chrome 155 is not.
    if script == Script::Inherited || matches!(code, 0xFE00..=0xFE0F | 0xE0100..=0xE01EF | 0x200C | 0x200D) {
        return SpacingClass::Transparent;
    }
    if east_asian_wide_or_fullwidth_letter(code) { return SpacingClass::Other; }
    if ch.is_numeric() { return SpacingClass::Numeral; }
    if ch.is_alphabetic() { return SpacingClass::Letter; }
    SpacingClass::Other
}

/// Letters, marks and digits outside Han and the kana block whose UAX #11
/// East Asian Width is W or F.
pub(crate) fn east_asian_wide_or_fullwidth_letter(code: u32) -> bool {
    matches!(code, 0x1100..=0x115F | 0x2E80..=0x303E | 0x3100..=0x31BF
        | 0xA000..=0xA4CF | 0xA960..=0xA97F | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF
        | 0xFF01..=0xFF60 | 0xFFE0..=0xFFE6 | 0x16FE0..=0x16FFF | 0x17000..=0x18CFF
        | 0x18D00..=0x18D7F | 0x1AFF0..=0x1B2FF)
}

/// Byte offsets in `text` before which `autospace` inserts space, given
/// the class of the character before `text` (`previous`). Returns the
/// boundaries and the class of the text's last non-transparent character.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn autospace_boundaries(text: &str, previous: SpacingClass, autospace: Autospace)
    -> (Vec<usize>, SpacingClass)
{
    let mut boundaries = Vec::new();
    let mut previous = previous;
    for (offset, ch) in text.char_indices() {
        let class = spacing_class(ch);
        if class == SpacingClass::Transparent { continue; }
        if autospace.spaces(previous, class) { boundaries.push(offset); }
        previous = class;
    }
    (boundaries, previous)
}

/// css-text-4 §8.1 fullwidth punctuation classes for `text-spacing-trim`
/// (Blink's `HanKerning` character types, without the language-dependent
/// colon/semicolon handling).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PunctuationClass {
    Open,
    Close,
    /// U+30FB KATAKANA MIDDLE DOT, U+00B7 MIDDLE DOT, U+2027 HYPHENATION
    /// POINT and U+3000 IDEOGRAPHIC SPACE.
    Middle,
    /// Opening (Ps) and closing (Pe) punctuation that is not fullwidth, such
    /// as ASCII brackets: never trimmed itself, but css-text-4 §8.5.2 trims a
    /// fullwidth opening bracket after any Ps and a fullwidth closing one
    /// before any Pe (WPT `text-spacing-trim-narrow-001`: `国）)国` and
    /// `国(（国` trim, `国）(国` and `国)（国` do not).
    NarrowOpen,
    NarrowClose,
    Other,
}

pub(crate) fn punctuation_class(ch: char) -> PunctuationClass {
    punctuation_class_in(ch, crate::types::CjkLocale::None)
}

/// css-text-4 §8.5.3: fullwidth colons (U+FF1A, FF1B) are middle dots in
/// Japanese, Korean and Traditional Chinese and closing punctuation in
/// Simplified Chinese; fullwidth dots (`、。，．`) are closing punctuation
/// except in Traditional Chinese, where they are middle dots (WPT
/// `text-spacing-trim-colon-001`, `-dot-001`). Without a CJK language a
/// colon is neither.
pub(crate) fn punctuation_class_in(ch: char, locale: crate::types::CjkLocale) -> PunctuationClass {
    use crate::types::CjkLocale;
    match ch {
        '\u{FF1A}' | '\u{FF1B}' => return match locale {
            CjkLocale::SimplifiedChinese => PunctuationClass::Close,
            CjkLocale::None => PunctuationClass::Other,
            _ => PunctuationClass::Middle,
        },
        '、' | '。' | '，' | '．' if locale == CjkLocale::TraditionalChinese => return PunctuationClass::Middle,
        _ => {}
    }
    match ch {
        '（' | '［' | '｛' | '「' | '『' | '【' | '〔' | '〖' | '〘' | '〚' | '〈' | '《' | '｟' | '〝'
            | '\u{2018}' | '\u{201C}' => PunctuationClass::Open,
        '）' | '］' | '｝' | '」' | '』' | '】' | '〕' | '〗' | '〙' | '〛' | '〉' | '》' | '｠' | '〞' | '〟'
            | '\u{2019}' | '\u{201D}' | '、' | '。' | '，' | '．' => PunctuationClass::Close,
        '・' | '\u{3000}' | '\u{B7}' | '\u{2027}' => PunctuationClass::Middle,
        '(' | '[' | '{' | '\u{201A}' | '\u{201E}' | '\u{2045}' | '\u{207D}' | '\u{208D}' | '\u{FF62}' => PunctuationClass::NarrowOpen,
        ')' | ']' | '}' | '\u{2046}' | '\u{207E}' | '\u{208E}' | '\u{FF63}' => PunctuationClass::NarrowClose,
        // Dingbat, mathematical and small-form bracket pairs alternate Ps/Pe.
        '\u{2768}'..='\u{2775}' | '\u{27E6}'..='\u{27EF}' =>
            if (ch as u32) % 2 == 0 { PunctuationClass::NarrowOpen } else { PunctuationClass::NarrowClose },
        '\u{2983}'..='\u{2998}' | '\u{FE59}'..='\u{FE5E}' =>
            if (ch as u32) % 2 == 1 { PunctuationClass::NarrowOpen } else { PunctuationClass::NarrowClose },
        _ => PunctuationClass::Other,
    }
}

/// `text-spacing-trim`'s trim-adjacent rule (every value but `space-all`):
/// between `before` and `after`, which side, if either, sets half-width.
/// An opening bracket after opening, closing or middle punctuation loses its
/// leading half; otherwise closing punctuation before closing or middle
/// punctuation loses its trailing half. Chrome 155 with Hiragino Sans:
/// `国（（国` 70px, `国）（国` 70px (the `（` trims), `国））国` 70px (the first
/// `）` trims), `国（）国` and `国・）国` 80px.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AdjacentTrim { None, After, Before }

pub(crate) fn adjacent_trim(before: PunctuationClass, after: PunctuationClass) -> AdjacentTrim {
    use PunctuationClass::*;
    match (before, after) {
        (Open | Close | Middle | NarrowOpen, Open) => AdjacentTrim::After,
        (Close, Close | Middle | NarrowClose) => AdjacentTrim::Before,
        _ => AdjacentTrim::None,
    }
}

pub(crate) fn trims_adjacent(value: &str) -> bool { value != "space-all" }

/// Whether fullwidth opening punctuation at a line start sets half-width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LineStartTrim {
    /// `space-all`, `normal`, `auto`: full width at every line start.
    #[default]
    None,
    /// `space-first`: full width on the first line of the block and after a
    /// forced break, half width on every other line start.
    NotFirst,
    /// `trim-start`, `trim-both`, `trim-all`: half width at every line start.
    All,
}

/// Whether fullwidth closing punctuation at a line end sets half-width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LineEndTrim {
    /// `space-all`: full width.
    #[default]
    None,
    /// `allow-end` (`normal`, `auto`, `space-first`, `trim-start`): half
    /// width only when the full-width glyph does not otherwise fit.
    Allow,
    /// `trim-end` (`trim-both`, `trim-all`): always half width.
    Always,
}

/// css-text-4 §8.1: the line-start and line-end parts of a
/// `text-spacing-trim` value. Chrome 155 (which accepts only `normal |
/// space-all | space-first | trim-start`) matches for those four: `normal`
/// keeps every opening bracket full width, `space-first` trims on soft-wrapped
/// lines only, `trim-start` on every line, and all three halve a closing
/// bracket that would otherwise overflow.
pub(crate) fn line_edge_trims(value: &str) -> (LineStartTrim, LineEndTrim) {
    match value {
        "space-all" => (LineStartTrim::None, LineEndTrim::None),
        "space-first" => (LineStartTrim::NotFirst, LineEndTrim::Allow),
        "trim-start" => (LineStartTrim::All, LineEndTrim::Allow),
        "trim-both" | "trim-all" => (LineStartTrim::All, LineEndTrim::Always),
        _ => (LineStartTrim::None, LineEndTrim::Allow),
    }
}

/// css-text-3 §8.2 `hanging-punctuation: none | [ first || [ force-end |
/// allow-end ] || last ]`, as flags; `0` is `none`.
pub(crate) const HANG_FIRST: u8 = 1;
pub(crate) const HANG_FORCE_END: u8 = 2;
pub(crate) const HANG_ALLOW_END: u8 = 4;
pub(crate) const HANG_LAST: u8 = 8;

pub(crate) fn parse_hanging_punctuation(value: &str) -> Option<u8> {
    let parts = super::syntax::split_component_values(value);
    let lower: Vec<String> = parts.iter().map(|part| part.to_ascii_lowercase()).collect();
    match lower.as_slice() {
        [] => return None,
        [one] if one == "none" => return Some(0),
        _ => {}
    }
    let mut flags = 0u8;
    for keyword in &lower {
        let flag = match keyword.as_str() {
            "first" => HANG_FIRST,
            "force-end" => HANG_FORCE_END,
            "allow-end" => HANG_ALLOW_END,
            "last" => HANG_LAST,
            _ => return None,
        };
        if flags & flag != 0 { return None; }
        flags |= flag;
    }
    if flags & HANG_FORCE_END != 0 && flags & HANG_ALLOW_END != 0 { return None; }
    Some(flags)
}

/// The canonical serialization, in grammar order (`last first` reads back
/// as `first last`).
pub(crate) fn serialize_hanging_punctuation(flags: u8) -> String {
    if flags == 0 { return "none".to_string(); }
    [(HANG_FIRST, "first"), (HANG_FORCE_END, "force-end"), (HANG_ALLOW_END, "allow-end"), (HANG_LAST, "last")]
        .iter().filter(|(flag, _)| flags & flag != 0).map(|(_, name)| *name).collect::<Vec<_>>().join(" ")
}

/// css-text-5 §3 `text-fit: [ none | grow | shrink ] [ consistent |
/// per-line | per-line-all ]? <percentage>?`, packed in a `u32`: bits 0-1
/// the mode, bits 2-3 the method (0: `consistent` implied, 1: written),
/// bit 4 a limit, bits 16-31 the limit in tenths of a percent (saturating
/// at 6553.5%; a negative limit is no limit for either mode, stored as 0%).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextFit(pub(crate) u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextFitMode { None, Grow, Shrink }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextFitMethod { Consistent, PerLine, PerLineAll }

impl TextFit {
    pub(crate) fn mode(self) -> TextFitMode {
        match self.0 & 3 { 1 => TextFitMode::Grow, 2 => TextFitMode::Shrink, _ => TextFitMode::None }
    }
    pub(crate) fn method(self) -> TextFitMethod {
        match (self.0 >> 2) & 3 { 2 => TextFitMethod::PerLine, 3 => TextFitMethod::PerLineAll, _ => TextFitMethod::Consistent }
    }
    /// The limit as a factor (`1.5` for `150%`).
    pub(crate) fn limit(self) -> Option<f32> {
        (self.0 & 16 != 0).then(|| (self.0 >> 16) as f32 / 1000.0)
    }
    pub(crate) fn is_none(self) -> bool { self.mode() == TextFitMode::None }
    /// Clamps a line scaling factor: `grow` never shrinks and stops at a
    /// limit of 100% or more, `shrink` never grows and stops at a limit
    /// within 0%..100% (other limits are no limit).
    pub(crate) fn clamp(self, factor: f32) -> f32 {
        if !factor.is_finite() || factor <= 0.0 { return 1.0; }
        match self.mode() {
            TextFitMode::None => 1.0,
            TextFitMode::Grow => {
                let factor = factor.max(1.0);
                self.limit().filter(|&limit| limit >= 1.0).map_or(factor, |limit| factor.min(limit))
            }
            TextFitMode::Shrink => {
                let factor = factor.min(1.0);
                self.limit().filter(|&limit| limit <= 1.0).map_or(factor, |limit| factor.max(limit))
            }
        }
    }
}

pub(crate) fn parse_text_fit(value: &str) -> Option<TextFit> {
    let parts = super::syntax::split_component_values(value);
    let mut parts = parts.iter().copied().peekable();
    let mode = match parts.next()?.to_ascii_lowercase().as_str() {
        "none" => 0, "grow" => 1, "shrink" => 2, _ => return None,
    };
    let mut bits = mode;
    if let Some(next) = parts.peek() {
        let method = match next.to_ascii_lowercase().as_str() {
            "consistent" => Some(1), "per-line" => Some(2), "per-line-all" => Some(3), _ => None,
        };
        if let Some(method) = method { bits |= method << 2; parts.next(); }
    }
    if let Some(limit) = parts.next() {
        let percent = super::calc::parse_css_percentage(limit)?;
        bits |= 16 | (((percent.max(0.0) * 10.0).round().min(65535.0)) as u32) << 16;
    }
    parts.next().is_none().then_some(TextFit(bits))
}

/// The specified value, with every component as written.
pub(crate) fn serialize_text_fit(fit: TextFit, computed: bool) -> String {
    let mut out = match fit.mode() { TextFitMode::None => "none", TextFitMode::Grow => "grow",
        TextFitMode::Shrink => "shrink" }.to_string();
    let method = match (fit.0 >> 2) & 3 {
        1 if !computed => " consistent", 2 => " per-line", 3 => " per-line-all", _ => "",
    };
    out.push_str(method);
    if fit.0 & 16 != 0 {
        let tenths = fit.0 >> 16;
        if tenths % 10 == 0 { out.push_str(&format!(" {}%", tenths / 10)); }
        else { out.push_str(&format!(" {}%", tenths as f32 / 10.0)); }
    }
    out
}

/// css-text-4 §2.3 `word-space-transform: none | [ space |
/// ideographic-space ] && auto-phrase?`, as flags; `0` is `none`.
pub(crate) const WORD_SPACE_SPACE: u8 = 1;
pub(crate) const WORD_SPACE_IDEOGRAPHIC: u8 = 2;
/// `auto-phrase` enables additional separators at detected phrase boundaries.
pub(crate) const WORD_SPACE_AUTO_PHRASE: u8 = 4;

pub(crate) fn parse_word_space_transform(value: &str) -> Option<u8> {
    let parts = super::syntax::split_component_values(value);
    let lower: Vec<String> = parts.iter().map(|part| part.to_ascii_lowercase()).collect();
    if let [one] = lower.as_slice() { if one == "none" { return Some(0); } }
    let mut flags = 0u8;
    for keyword in &lower {
        let flag = match keyword.as_str() {
            "space" => WORD_SPACE_SPACE,
            "ideographic-space" => WORD_SPACE_IDEOGRAPHIC,
            "auto-phrase" => WORD_SPACE_AUTO_PHRASE,
            _ => return None,
        };
        if flags & flag != 0 { return None; }
        flags |= flag;
    }
    let kinds = flags & (WORD_SPACE_SPACE | WORD_SPACE_IDEOGRAPHIC);
    (kinds == WORD_SPACE_SPACE || kinds == WORD_SPACE_IDEOGRAPHIC).then_some(flags)
}

pub(crate) fn serialize_word_space_transform(flags: u8) -> String {
    let kind = if flags & WORD_SPACE_SPACE != 0 { "space" }
        else if flags & WORD_SPACE_IDEOGRAPHIC != 0 { "ideographic-space" }
        else { return "none".to_string(); };
    if flags & WORD_SPACE_AUTO_PHRASE != 0 { format!("{kind} auto-phrase") } else { kind.to_string() }
}

/// The separator `word-space-transform` replaces an expandable separator
/// (U+200B, `<wbr>`) with, if any.
pub(crate) fn word_space_separator(flags: u8) -> Option<&'static str> {
    if flags & WORD_SPACE_SPACE != 0 { Some(" ") }
    else if flags & WORD_SPACE_IDEOGRAPHIC != 0 { Some("\u{3000}") }
    else { None }
}

/// Initial and final quotation marks (Unicode Pi and Pf), which hang at
/// either edge.
fn is_initial_or_final_quote(ch: char) -> bool {
    matches!(ch, '\u{ab}' | '\u{bb}' | '\u{2018}' | '\u{2019}' | '\u{201b}' | '\u{201c}' | '\u{201d}'
        | '\u{201f}' | '\u{2039}' | '\u{203a}' | '\u{2e02}'..='\u{2e05}' | '\u{2e09}' | '\u{2e0a}'
        | '\u{2e0c}' | '\u{2e0d}' | '\u{2e1c}' | '\u{2e1d}' | '\u{2e20}' | '\u{2e21}')
}

/// `first`: opening brackets and quotes (Unicode Ps, Pi, Pf, plus the
/// ASCII `"` and `'`) may hang at the start of the first line, and so may
/// a leading U+3000 IDEOGRAPHIC SPACE (WPT `hanging-punctuation-first-002`).
pub(crate) fn hangs_first(ch: char) -> bool {
    let code = ch as u32;
    matches!(ch, '"' | '\'' | '\u{3000}' | '(' | '[' | '{' | '\u{f3a}' | '\u{f3c}' | '\u{169b}' | '\u{201a}' | '\u{201e}'
        | '\u{2045}' | '\u{207d}' | '\u{208d}' | '\u{2308}' | '\u{230a}' | '\u{2329}' | '\u{27c5}'
        | '\u{29d8}' | '\u{29da}' | '\u{29fc}' | '\u{3008}' | '\u{300a}' | '\u{300c}' | '\u{300e}'
        | '\u{3010}' | '\u{3014}' | '\u{3016}' | '\u{3018}' | '\u{301a}' | '\u{301d}' | '\u{fe17}'
        | '\u{fe59}' | '\u{fe5b}' | '\u{fe5d}' | '\u{ff08}' | '\u{ff3b}' | '\u{ff5b}' | '\u{ff5f}' | '\u{ff62}')
        || is_initial_or_final_quote(ch)
        || (0x2768..=0x2775).contains(&code) && code % 2 == 0
        || (0x27e6..=0x27ef).contains(&code) && code % 2 == 0
        || (0x2983..=0x2998).contains(&code) && code % 2 == 1
        || (0x2e22..=0x2e29).contains(&code) && code % 2 == 0
        || (0xfe35..=0xfe44).contains(&code) && code % 2 == 1
}

/// `last`: closing brackets and quotes (Unicode Pe, Pi, Pf, plus `"` and
/// `'`) may hang at the end of the last line.
pub(crate) fn hangs_last(ch: char) -> bool {
    let code = ch as u32;
    matches!(ch, '"' | '\'' | ')' | ']' | '}' | '\u{f3b}' | '\u{f3d}' | '\u{169c}' | '\u{2046}' | '\u{207e}'
        | '\u{208e}' | '\u{2309}' | '\u{230b}' | '\u{232a}' | '\u{29d9}' | '\u{29db}' | '\u{29fd}'
        | '\u{3009}' | '\u{300b}' | '\u{300d}' | '\u{300f}' | '\u{3011}' | '\u{3015}' | '\u{3017}'
        | '\u{3019}' | '\u{301b}' | '\u{301e}' | '\u{301f}' | '\u{fe18}' | '\u{fe5a}' | '\u{fe5c}'
        | '\u{fe5e}' | '\u{ff09}' | '\u{ff3d}' | '\u{ff5d}' | '\u{ff60}' | '\u{ff63}')
        || is_initial_or_final_quote(ch)
        || (0x2768..=0x2775).contains(&code) && code % 2 == 1
        || (0x27e6..=0x27ef).contains(&code) && code % 2 == 1
        || (0x2983..=0x2998).contains(&code) && code % 2 == 0
        || (0x2e22..=0x2e29).contains(&code) && code % 2 == 1
        || (0xfe35..=0xfe44).contains(&code) && code % 2 == 0
}

/// `force-end` / `allow-end`: the stops and commas css-text-3 §8.2 lists.
pub(crate) fn hangs_at_end(ch: char) -> bool {
    matches!(ch, ',' | '.' | '\u{60c}' | '\u{6d4}' | '\u{3001}' | '\u{3002}' | '\u{ff0c}' | '\u{ff0e}'
        | '\u{fe50}' | '\u{fe51}' | '\u{fe52}' | '\u{ff61}' | '\u{ff64}')
}

/// Offsets inside `text` where layout may adjust spacing (autospace or a
/// trimmed punctuation pair): paint splits its glyph runs there so each side
/// starts at its own caret.
///
/// `before` is the text painted before `text` on the line: its last
/// non-transparent character seeds the classes, so marks that open `text`
/// still join a base in an earlier element (`a<span>&#x301;</span>&#x302;永`,
/// WPT `text-autospace-elements-007`).
pub(crate) fn spacing_split_points(text: &str, before: &str, autospace: Autospace, before_full_width: bool) -> Vec<usize> {
    let mut points = Vec::new();
    let before_spacing = Autospace { full_width: before_full_width, ..autospace };
    let seed = before.chars().rev().map(|ch| before_spacing.spacing_char(ch))
        .find(|&ch| spacing_class(ch) != SpacingClass::Transparent);
    let mut previous = seed.map_or(SpacingClass::Other, spacing_class);
    let mut previous_punctuation = seed.map_or(PunctuationClass::Other, |ch| punctuation_class_in(ch, autospace.locale));
    for (offset, ch) in text.char_indices() {
        // A removed segment break (`カナ\nｶﾅ`) joins its neighbours, as in
        // layout (`apply_text_spacing`).
        if ch.is_ascii_whitespace() && crate::layout::inline_layout::removed_white_space_at(text, offset, autospace.locale) { continue; }
        let ch = autospace.spacing_char(ch);
        let class = spacing_class(ch);
        let punctuation = punctuation_class_in(ch, autospace.locale);
        if class != SpacingClass::Transparent {
            if autospace.spaces(previous, class)
                || autospace.trim_adjacent && adjacent_trim(previous_punctuation, punctuation) != AdjacentTrim::None
            {
                // A boundary at the very start is the chunk's own start.
                if offset > 0 { points.push(offset); }
            }
            previous = class;
            previous_punctuation = punctuation;
        }
    }
    points
}

#[cfg(test)]
mod tests {
    #[test]
    fn word_space_transform_parses_like_wpt() {
        use super::{parse_word_space_transform as parse, serialize_word_space_transform as text};
        for bad in ["auto", "normal", "spaces", "space ideographic-space", "auto-phrase", "none auto-phrase", ""] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        for (value, canonical) in [("none", "none"), ("space", "space"), ("ideographic-space", "ideographic-space"),
            ("space auto-phrase", "space auto-phrase"), ("auto-phrase space", "space auto-phrase"),
            ("auto-phrase ideographic-space", "ideographic-space auto-phrase")] {
            assert_eq!(parse(value).map(text).as_deref(), Some(canonical), "{value}");
        }
    }

    #[test]
    fn hanging_punctuation_parses_and_serializes_in_grammar_order() {
        use super::{parse_hanging_punctuation as parse, serialize_hanging_punctuation as text};
        for (input, expected) in [("none", "none"), ("first", "first"), ("last first", "first last"),
            ("allow-end first", "first allow-end"), ("LAST force-end FIRST", "first force-end last"),
            ("force-end", "force-end")] {
            assert_eq!(parse(input).map(text).as_deref(), Some(expected), "{input}");
        }
        for invalid in ["", "none first", "first first", "force-end allow-end", "auto", "first, last"] {
            assert_eq!(parse(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn hanging_punctuation_character_classes() {
        use super::{hangs_at_end, hangs_first, hangs_last};
        for ch in ['(', '"', '\'', '「', '（', '“', '«'] { assert!(hangs_first(ch), "{ch}"); }
        for ch in [')', '"', '」', '）', '”', '»'] { assert!(hangs_last(ch), "{ch}"); }
        for ch in [',', '.', '、', '。', '，', '．', '｡', '､'] { assert!(hangs_at_end(ch), "{ch}"); }
        assert!(!hangs_first(')') && !hangs_last('(') && !hangs_at_end(';') && !hangs_first('a'));
    }

    use super::*;

    #[test]
    fn autospace_boundaries_follow_blink_character_classes() {
        let normal = Autospace::from_value("normal");
        let at = |text: &str| autospace_boundaries(text, SpacingClass::Other, normal).0;
        assert_eq!(at("漢字abc123漢字"), vec![6, 12]);
        // Kana, Han extension B and digits; punctuation and fullwidth
        // letters take no space; marks attach to their base.
        assert_eq!(at("かA"), vec![3]);
        assert_eq!(at("\u{20000}A"), vec![4]);
        assert_eq!(at("国。XX国"), vec![8], "only XX|国");
        assert_eq!(at("国ＡＢ"), Vec::<usize>::new());
        assert_eq!(at("a\u{301}永"), vec![3]);
        assert_eq!(at("国\u{FE00}A"), vec![6]);
        assert_eq!(at("国 A"), Vec::<usize>::new());
        assert_eq!(at("ｶA"), Vec::<usize>::new());
        // Halfwidth katakana are non-ideographic letters (East Asian Width
        // H), Hangul and Bopomofo are Wide letters and take no autospace
        // (css-text-4 §8.4.1).
        assert_eq!(at("ナｶﾅ"), vec![3]);
        assert_eq!(at("한A"), Vec::<usize>::new());
        assert_eq!(at("A안녕"), Vec::<usize>::new());
        assert_eq!(at("ㄅA"), Vec::<usize>::new());
        assert_eq!(at("ꀀ1"), Vec::<usize>::new());
        assert_eq!(at("国１"), Vec::<usize>::new());
        assert_eq!(at("国\u{5d0}"), vec![3]);
        assert_eq!(autospace_boundaries("A", SpacingClass::Ideograph, normal), (vec![0], SpacingClass::Letter));
        let numeric = Autospace::from_value("ideograph-numeric");
        assert_eq!(autospace_boundaries("4水a水", SpacingClass::Other, numeric).0, vec![1]);
        assert!(!Autospace::from_value("no-autospace").any());
        assert!(!Autospace::from_value("punctuation").any());
    }

    #[test]
    fn text_autospace_follows_the_wpt_valid_and_invalid_lists() {
        for (source, expected) in [
            ("normal", "normal"), ("no-autospace", "no-autospace"), ("auto", "auto"),
            ("ideograph-alpha", "ideograph-alpha"), ("ideograph-numeric", "ideograph-numeric"),
            ("ideograph-alpha ideograph-numeric", "ideograph-alpha ideograph-numeric"),
            ("punctuation", "punctuation"),
            ("punctuation ideograph-alpha", "ideograph-alpha punctuation"),
            ("punctuation ideograph-alpha ideograph-numeric", "ideograph-alpha ideograph-numeric punctuation"),
            ("ideograph-alpha insert", "ideograph-alpha insert"),
            ("insert punctuation ideograph-alpha ideograph-numeric", "ideograph-alpha ideograph-numeric punctuation insert"),
            ("replace punctuation", "punctuation replace"),
            ("replace ideograph-alpha ideograph-numeric", "ideograph-alpha ideograph-numeric replace"),
            ("IDEOGRAPH-ALPHA", "ideograph-alpha"),
        ] {
            assert_eq!(parse_text_autospace(source).as_deref(), Some(expected), "{source}");
        }
        for source in [
            "punctuation normal", "punctuation normal insert", "insert punctuation normal",
            "punctuation normal replace", "replace punctuation normal", "normal ideograph-alpha",
            "normal ideograph-alpha ideograph-numeric", "normal punctuation", "auto ideograph-alpha",
            "auto ideograph-alpha ideograph-numeric", "auto punctuation", "normal insert", "normal replace",
            "auto insert", "auto replace", "insert replace", "punctuation punctuation", "no-autospace insert",
            "", "bogus",
        ] {
            assert_eq!(parse_text_autospace(source), None, "{source}");
        }
    }

    #[test]
    fn text_spacing_trim_takes_one_keyword() {
        for source in ["normal", "auto", "space-all", "trim-both", "trim-all", "trim-start", "space-first"] {
            assert_eq!(parse_text_spacing_trim(source).as_deref(), Some(source));
        }
        assert_eq!(parse_text_spacing_trim("Trim-Start").as_deref(), Some("trim-start"));
        for source in ["none", "normal space-all", "normal space-first", "auto space-all", "auto space-first",
            "allow-end", "trim-auto", "allow-end space-first", "space-first allow-end", ""] {
            assert_eq!(parse_text_spacing_trim(source), None, "{source}");
        }
    }

    #[test]
    fn narrow_brackets_trim_their_fullwidth_neighbours() {
        let trim = |a: char, b: char| adjacent_trim(punctuation_class(a), punctuation_class(b));
        // css-text-4 §8.5.2: a fullwidth opening bracket after any Ps, a
        // fullwidth closing one before any Pe; the narrow one keeps its width.
        assert_eq!(trim('）', ')'), AdjacentTrim::Before);
        assert_eq!(trim('(', '（'), AdjacentTrim::After);
        assert_eq!(trim('）', '('), AdjacentTrim::None);
        assert_eq!(trim(')', '（'), AdjacentTrim::None);
        assert_eq!(trim('(', '('), AdjacentTrim::None);
        assert_eq!(trim('\u{2983}', '（'), AdjacentTrim::After);
        assert_eq!(trim('）', '\u{2769}'), AdjacentTrim::Before);
        assert_eq!(trim('\u{B7}', '（'), AdjacentTrim::After);
    }

    #[test]
    fn fullwidth_colons_and_dots_follow_the_content_language() {
        use crate::types::CjkLocale::{Japanese, SimplifiedChinese, TraditionalChinese};
        let trim = |a: char, b: char, locale| adjacent_trim(punctuation_class_in(a, locale), punctuation_class_in(b, locale));
        // Japanese: a colon is a middle dot, a full stop closes.
        assert_eq!(trim('：', '）', Japanese), AdjacentTrim::None);
        assert_eq!(trim('）', '：', Japanese), AdjacentTrim::Before);
        assert_eq!(trim('：', '（', Japanese), AdjacentTrim::After);
        assert_eq!(trim('。', '）', Japanese), AdjacentTrim::Before);
        // Simplified Chinese: both close.
        assert_eq!(trim('：', '）', SimplifiedChinese), AdjacentTrim::Before);
        assert_eq!(trim('；', '\u{3000}', SimplifiedChinese), AdjacentTrim::Before);
        // Traditional Chinese: both are middle dots.
        assert_eq!(trim('。', '）', TraditionalChinese), AdjacentTrim::None);
        assert_eq!(trim('）', '。', TraditionalChinese), AdjacentTrim::Before);
        assert_eq!(trim('：', '）', crate::types::CjkLocale::None), AdjacentTrim::None);
    }

    #[test]
    fn split_points_let_leading_marks_join_an_earlier_base() {
        let normal = Autospace::from_value("normal");
        assert_eq!(spacing_split_points("\u{302}永", "", normal, false), Vec::<usize>::new());
        assert_eq!(spacing_split_points("\u{302}永", "a\u{301}", normal, false), vec![2]);
        assert_eq!(spacing_split_points("永", "a", normal, false), Vec::<usize>::new());
    }

    #[test]
    fn full_width_spacing_splits_at_authored_utf8_offsets() {
        let original = Autospace::from_values("no-autospace", "normal");
        let full_width = Autospace { full_width: true, ..original };
        assert_eq!(spacing_split_points("｡｢｣", "", full_width, false), vec![3]);
        assert_eq!(spacing_split_points("｡｢｣", "", original, false), Vec::<usize>::new());
        assert_eq!(spacing_split_points(")(", "", full_width, false), vec![1]);
    }
}
