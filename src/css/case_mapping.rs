//! `text-transform` mappings (css-text-3 §2.1, css-text-4 §2.1).
//!
//! Case mappings follow Unicode's full mappings (`SpecialCasing.txt`) and are
//! tailored by the content language: Turkish and Azeri dotted/dotless i,
//! Lithuanian retained dots, Greek uppercase without accents (as ICU's
//! `GreekUpper`), and the Dutch `IJ` digraph under `capitalize`. `capitalize`
//! titlecases the first letter of each word, with word boundaries close to
//! UAX #29. `full-width` and `full-size-kana` may combine with a case keyword.
//! Every mapping is produced per source character (`transform_pieces`), so
//! layout's caret offsets and paint see the same text.

use crate::types::TextTransform;

/// The content language as far as case mapping is concerned (HTML `lang`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CaseLanguage {
    #[default]
    None,
    /// Turkish and Azeri (`tr`, `az`).
    Turkic,
    Lithuanian,
    Greek,
    Dutch,
}

impl CaseLanguage {
    /// From a BCP 47 tag; language tags compare case-insensitively.
    pub fn from_language(tag: &str) -> Self {
        let tag = tag.trim().to_ascii_lowercase();
        let mut subtags = tag.split(['-', '_']);
        let primary = subtags.next().unwrap_or("");
        // A script subtag names the writing system: Turkish in Cyrillic
        // takes no dotted-i tailoring (css-text-3 §2.1, WPT
        // `writing-system-text-transform-001`: `lang=tr-Cyrl`).
        let script = subtags.find(|subtag| subtag.len() == 4 && subtag.bytes().all(|b| b.is_ascii_alphabetic()));
        let language = match primary {
            "tr" | "tur" | "az" | "aze" => Self::Turkic,
            "lt" | "lit" => Self::Lithuanian,
            "el" | "ell" | "gre" => Self::Greek,
            "nl" | "nld" | "dut" => Self::Dutch,
            _ => Self::None,
        };
        let native = if language == Self::Greek { "grek" } else { "latn" };
        if script.is_some_and(|script| script != native) { Self::None } else { language }
    }
}

/// `TextGroup::text_transform_extra` bits: keywords that combine with the
/// one stored in `text_transform` (`uppercase full-width`).
pub const EXTRA_FULL_WIDTH: u8 = 1;
pub const EXTRA_FULL_SIZE_KANA: u8 = 2;

/// Everything that decides how an element's text is transformed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextTransformSpec {
    /// `none`, `uppercase`, `lowercase`, `capitalize` or `math-auto`.
    pub case: TextTransform,
    pub full_width: bool,
    pub full_size_kana: bool,
    pub language: CaseLanguage,
    full_width_spaces: bool,
}

impl Default for TextTransformSpec {
    fn default() -> Self {
        Self { case: TextTransform::None, full_width: false, full_size_kana: false,
            language: CaseLanguage::None, full_width_spaces: true }
    }
}

impl From<TextTransform> for TextTransformSpec {
    fn from(transform: TextTransform) -> Self {
        Self::from_parts(transform, 0, CaseLanguage::None)
    }
}

impl TextTransformSpec {
    pub fn from_parts(transform: TextTransform, extra: u8, language: CaseLanguage) -> Self {
        let mut spec = Self { case: transform, full_width: extra & EXTRA_FULL_WIDTH != 0,
            full_size_kana: extra & EXTRA_FULL_SIZE_KANA != 0, language, full_width_spaces: true };
        match transform {
            TextTransform::FullWidth => { spec.case = TextTransform::None; spec.full_width = true; }
            TextTransform::FullSizeKana => { spec.case = TextTransform::None; spec.full_size_kana = true; }
            _ => {}
        }
        spec
    }

    pub fn of(style: &crate::types::ComputedStyle) -> Self {
        let mut spec = Self::from_parts(style.text.text_transform, style.text.text_transform_extra, style.font.content_case);
        spec.full_width_spaces = style.text.white_space.preserves_spaces();
        spec
    }

    /// CSS Text 3 §2.1 transforms U+0020 only within preserved whitespace.
    pub(crate) fn width_char(self, ch: char) -> char {
        if self.full_width && (ch != ' ' || self.full_width_spaces) { full_width_char(ch) }
        else { ch }
    }

    pub fn is_none(&self) -> bool {
        self.case == TextTransform::None && !self.full_width && !self.full_size_kana
    }
}

/// Parses `none | [capitalize | uppercase | lowercase] || full-width ||
/// full-size-kana | math-auto` into the stored keyword and extra bits.
pub fn parse_text_transform(value: &str) -> Option<(TextTransform, u8)> {
    let mut case = None;
    let mut full_width = false;
    let mut kana = false;
    let words: Vec<&str> = value.split_ascii_whitespace().collect();
    if words.is_empty() { return None; }
    for word in &words {
        let word = word.to_ascii_lowercase();
        match word.as_str() {
            "none" | "math-auto" if words.len() == 1 =>
                return Some((if word == "none" { TextTransform::None } else { TextTransform::MathAuto }, 0)),
            "uppercase" | "lowercase" | "capitalize" if case.is_none() => case = Some(match word.as_str() {
                "uppercase" => TextTransform::Uppercase,
                "lowercase" => TextTransform::Lowercase,
                _ => TextTransform::Capitalize,
            }),
            "full-width" if !full_width => full_width = true,
            "full-size-kana" if !kana => kana = true,
            _ => return None,
        }
    }
    Some(match case {
        Some(case) => (case, (if full_width { EXTRA_FULL_WIDTH } else { 0 }) | (if kana { EXTRA_FULL_SIZE_KANA } else { 0 })),
        None if full_width => (TextTransform::FullWidth, if kana { EXTRA_FULL_SIZE_KANA } else { 0 }),
        None => (TextTransform::FullSizeKana, 0),
    })
}

/// The canonical serialization (css-text-3 grammar order).
pub fn serialize_text_transform(transform: TextTransform, extra: u8) -> String {
    let spec = TextTransformSpec::from_parts(transform, extra, CaseLanguage::None);
    let mut parts = Vec::new();
    match spec.case {
        TextTransform::None if !spec.full_width && !spec.full_size_kana => return "none".to_owned(),
        TextTransform::MathAuto => return "math-auto".to_owned(),
        TextTransform::Uppercase => parts.push("uppercase"),
        TextTransform::Lowercase => parts.push("lowercase"),
        TextTransform::Capitalize => parts.push("capitalize"),
        _ => {}
    }
    if spec.full_width { parts.push("full-width"); }
    if spec.full_size_kana { parts.push("full-size-kana"); }
    parts.join(" ")
}

/// The transformed text. `previous` is the character before `text` in the
/// same inline formatting context (a word may continue across elements).
pub fn transform_text(text: &str, spec: impl Into<TextTransformSpec>, previous: Option<char>) -> String {
    let spec = spec.into();
    match (spec.case, spec.language, spec.full_width, spec.full_size_kana) {
        (TextTransform::None, _, false, false) => return text.to_owned(),
        (TextTransform::MathAuto, ..) => return crate::renderer::display_list_builder::to_math_auto(text),
        (TextTransform::Uppercase, CaseLanguage::None | CaseLanguage::Dutch, false, false) => return text.to_uppercase(),
        (TextTransform::Lowercase, CaseLanguage::None | CaseLanguage::Dutch | CaseLanguage::Greek, false, false) =>
            return text.to_lowercase(),
        _ => {}
    }
    let mut out = String::with_capacity(text.len() + 4);
    transform_pieces(text, spec, previous, |_, piece| out.push_str(piece));
    out
}

/// Calls `emit(byte offset, output)` for every source character of `text`,
/// in order. A character consumed by its neighbour (a Greek accent dropped
/// with its letter) emits an empty string.
pub fn transform_pieces(text: &str, spec: TextTransformSpec, previous: Option<char>,
    mut emit: impl FnMut(usize, &str)) {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut piece = String::new();
    let mut greek = GreekUpper::default();
    if spec.case == TextTransform::Uppercase && spec.language == CaseLanguage::Greek {
        if let Some(previous) = previous { greek.prime(previous); }
    }
    let mut word = WordState::new(previous);
    let mut capitalize_next_j = false;
    for (index, &(offset, ch)) in chars.iter().enumerate() {
        piece.clear();
        let next = chars.get(index + 1).map(|&(_, c)| c);
        let before = if index == 0 { previous } else { Some(chars[index - 1].1) };
        match spec.case {
            TextTransform::Uppercase => match spec.language {
                CaseLanguage::Greek => greek.map(&chars, index, &mut piece),
                CaseLanguage::Turkic if ch == 'i' => piece.push('\u{130}'),
                CaseLanguage::Lithuanian if ch == '\u{307}' && before.is_some_and(soft_dotted) => {}
                _ => piece.extend(ch.to_uppercase()),
            },
            TextTransform::Lowercase => lowercase_into(&chars, index, previous, spec.language, &mut piece),
            TextTransform::Capitalize => {
                let starts = word.starts_word(ch, next);
                if capitalize_next_j && matches!(ch, 'j' | 'J') {
                    piece.push('J');
                } else if starts && capitalizable(ch) {
                    match (spec.language, ch) {
                        (CaseLanguage::Turkic, 'i') => piece.push('\u{130}'),
                        (CaseLanguage::Dutch, 'i' | 'I') if matches!(next, Some('j' | 'J')) => piece.push('I'),
                        _ => titlecase_into(ch, &mut piece),
                    }
                } else {
                    piece.push(ch);
                }
                capitalize_next_j = starts && spec.language == CaseLanguage::Dutch
                    && matches!(ch, 'i' | 'I') && matches!(next, Some('j' | 'J'));
            }
            // Only a lone character takes its italic form (`to_math_auto`).
            TextTransform::MathAuto if chars.len() == 1 =>
                piece.push_str(&crate::renderer::display_list_builder::to_math_auto(text)),
            _ => piece.push(ch),
        }
        if spec.full_width || spec.full_size_kana {
            let mapped: String = piece.chars().map(|c| {
                let c = spec.width_char(c);
                if spec.full_size_kana { crate::renderer::display_list_builder::to_full_size_kana(c) } else { c }
            }).collect();
            piece = mapped;
        }
        emit(offset, &piece);
    }
}

/// css-text-3 §2.1.1 `full-width`: the fullwidth form of a character that
/// has one (the inverse of the `<wide>` and `<narrow>` compatibility
/// decompositions; WPT `text-transform-fullwidth-010`).
pub fn full_width_char(ch: char) -> char {
    let code = ch as u32;
    let mapped = match code {
        0x20 => 0x3000,
        0x21..=0x7E => code - 0x21 + 0xFF01,
        0xA2 => 0xFFE0,
        0xA3 => 0xFFE1,
        0xA5 => 0xFFE5,
        0xA6 => 0xFFE4,
        0xAC => 0xFFE2,
        0xAF => 0xFFE3,
        0x20A9 => 0xFFE6,
        0x2985 => 0xFF5F,
        0x2986 => 0xFF60,
        0xFF61..=0xFF9F => HALFWIDTH_KATAKANA[(code - 0xFF61) as usize] as u32,
        0xFFA0 => 0x3164,
        0xFFA1..=0xFFBE => code - 0xFFA1 + 0x3131,
        0xFFC2..=0xFFC7 => code - 0xFFC2 + 0x314F,
        0xFFCA..=0xFFCF => code - 0xFFCA + 0x3155,
        0xFFD2..=0xFFD7 => code - 0xFFD2 + 0x315B,
        0xFFDA..=0xFFDC => code - 0xFFDA + 0x3161,
        0xFFE8 => 0x2502,
        0xFFE9..=0xFFEC => code - 0xFFE9 + 0x2190,
        0xFFED => 0x25A0,
        0xFFEE => 0x25CB,
        _ => code,
    };
    char::from_u32(mapped).unwrap_or(ch)
}

/// The non-full-width form of a fullwidth character: the `<wide>`
/// compatibility decompositions, `full_width_char` reversed for the
/// characters it maps to fullwidth forms (U+FF01..U+FF5E, U+FF5F/U+FF60,
/// U+FFE0..U+FFE6 and the ideographic space). css-writing-modes-4 §9.1.3:
/// a composition of several characters takes these before width variants
/// or compression (WPT `text-combine-upright-compression-006`/`-006a`).
pub fn half_width_char(ch: char) -> char {
    let code = ch as u32;
    let mapped = match code {
        0x3000 => 0x20,
        0xFF01..=0xFF5E => code - 0xFF01 + 0x21,
        0xFF5F => 0x2985,
        0xFF60 => 0x2986,
        0xFFE0 => 0xA2,
        0xFFE1 => 0xA3,
        0xFFE2 => 0xAC,
        0xFFE3 => 0xAF,
        0xFFE4 => 0xA6,
        0xFFE5 => 0xA5,
        0xFFE6 => 0x20A9,
        _ => code,
    };
    char::from_u32(mapped).unwrap_or(ch)
}

/// U+FF61..U+FF9F to their fullwidth forms.
const HALFWIDTH_KATAKANA: [u16; 63] = [
    0x3002, 0x300C, 0x300D, 0x3001, 0x30FB, 0x30F2, 0x30A1, 0x30A3, 0x30A5, 0x30A7, 0x30A9, 0x30E3,
    0x30E5, 0x30E7, 0x30C3, 0x30FC, 0x30A2, 0x30A4, 0x30A6, 0x30A8, 0x30AA, 0x30AB, 0x30AD, 0x30AF,
    0x30B1, 0x30B3, 0x30B5, 0x30B7, 0x30B9, 0x30BB, 0x30BD, 0x30BF, 0x30C1, 0x30C4, 0x30C6, 0x30C8,
    0x30CA, 0x30CB, 0x30CC, 0x30CD, 0x30CE, 0x30CF, 0x30D2, 0x30D5, 0x30D8, 0x30DB, 0x30DE, 0x30DF,
    0x30E0, 0x30E1, 0x30E2, 0x30E4, 0x30E6, 0x30E8, 0x30E9, 0x30EA, 0x30EB, 0x30EC, 0x30ED, 0x30EF,
    0x30F3, 0x3099, 0x309A,
];

/// Word starts for `capitalize`, close to UAX #29: letters, digits, marks
/// and connector punctuation continue a word, and an apostrophe, full stop,
/// colon or middle dot between two of them does too (`don't`, `e.g`).
/// Other punctuation and symbols end it, so `({[-"«transform` and
/// `jean-pierre` capitalize the letter after them.
struct WordState {
    in_word: bool,
    /// A mid-word punctuation character just followed a word character.
    after_mid: bool,
}

impl WordState {
    fn new(previous: Option<char>) -> Self {
        Self { in_word: previous.is_some_and(word_char), after_mid: false }
    }

    fn starts_word(&mut self, ch: char, next: Option<char>) -> bool {
        if word_char(ch) {
            let starts = !self.in_word && !self.after_mid;
            self.in_word = true;
            self.after_mid = false;
            starts
        } else {
            self.after_mid = self.in_word && mid_word(ch) && next.is_some_and(word_char);
            self.in_word = false;
            false
        }
    }
}

fn word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || combining_mark(ch)
        || matches!(ch, '\u{200C}' | '\u{200D}')
}

fn mid_word(ch: char) -> bool {
    matches!(ch, '\'' | '.' | ':' | '\u{B7}' | '\u{387}' | '\u{5F4}' | '\u{2018}' | '\u{2019}'
        | '\u{2024}' | '\u{2027}' | '\u{FE13}' | '\u{FE52}' | '\u{FE55}' | '\u{FF07}' | '\u{FF0E}'
        | '\u{FF1A}')
}

/// Letters that `capitalize` may titlecase: cased alphabetic characters,
/// but not the circled letters (Unicode So, WPT `text-transform-capitalize-026`).
fn capitalizable(ch: char) -> bool {
    ch.is_alphabetic() && !matches!(ch as u32, 0x24B6..=0x24E9 | 0x1F130..=0x1F189) && !combining_mark(ch)
}

/// Common nonspacing marks (Mn/Me), enough for case contexts and words.
pub(crate) fn combining_mark(ch: char) -> bool {
    matches!(ch as u32, 0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x05BF | 0x05C1..=0x05C2
        | 0x05C4..=0x05C5 | 0x05C7 | 0x0610..=0x061A | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06DC
        | 0x06DF..=0x06E4 | 0x06E7..=0x06E8 | 0x06EA..=0x06ED | 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E
        | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0x302A..=0x302F | 0x3099..=0x309A
        | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F | 0xE0100..=0xE01EF)
}

/// Unicode Case_Ignorable, approximated: marks, format characters,
/// modifier letters and symbols, and mid-word punctuation.
fn case_ignorable(ch: char) -> bool {
    combining_mark(ch) || mid_word(ch) || matches!(ch as u32, 0x00AD | 0x02B0..=0x02FF | 0x0374..=0x0375
        | 0x037A | 0x0384..=0x0385 | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0xFEFF
        | 0x1D2C..=0x1D6A | 0x2C7C..=0x2C7D)
}

fn cased(ch: char) -> bool {
    ch.is_lowercase() || ch.is_uppercase() || titlecase_letter(ch)
}

fn titlecase_letter(ch: char) -> bool {
    matches!(ch as u32, 0x01C5 | 0x01C8 | 0x01CB | 0x01F2 | 0x1F88..=0x1F8F | 0x1F98..=0x1F9F
        | 0x1FA8..=0x1FAF | 0x1FBC | 0x1FCC | 0x1FFC)
}

/// Canonical combining class 230 (above), for Lithuanian `More_Above`.
fn combining_above(ch: char) -> bool {
    matches!(ch as u32, 0x0300..=0x0314 | 0x033D..=0x0344 | 0x0346 | 0x034A..=0x034C | 0x0350..=0x0352
        | 0x0357 | 0x035B | 0x0363..=0x036F | 0x0483..=0x0487 | 0x1DC0..=0x1DC1 | 0x1DC3..=0x1DC9
        | 0x20D0..=0x20D1 | 0x20D4..=0x20D7 | 0x20DB..=0x20DC | 0x20E1 | 0xFE20..=0xFE26)
}

/// Unicode Soft_Dotted, for Lithuanian `After_Soft_Dotted`.
fn soft_dotted(ch: char) -> bool {
    matches!(ch as u32, 0x69 | 0x6A | 0x12F | 0x249 | 0x268 | 0x29D | 0x2B2 | 0x3F3 | 0x456 | 0x458
        | 0x1D62 | 0x1D96 | 0x1DA4 | 0x1DA8 | 0x1E2D | 0x1ECB | 0x2071 | 0x2148..=0x2149 | 0x2C7C
        | 0x1D422..=0x1D423)
}

fn lowercase_into(chars: &[(usize, char)], index: usize, previous: Option<char>, language: CaseLanguage, out: &mut String) {
    let ch = chars[index].1;
    let next = chars.get(index + 1).map(|&(_, c)| c);
    let before = if index == 0 { previous } else { Some(chars[index - 1].1) };
    match (language, ch) {
        (CaseLanguage::Turkic, '\u{130}') => out.push('i'),
        // `I` + U+0307 is a dotted capital: the pair lowers to `i`.
        (CaseLanguage::Turkic, 'I') if next == Some('\u{307}') => out.push('i'),
        (CaseLanguage::Turkic, 'I') => out.push('\u{131}'),
        (CaseLanguage::Turkic, '\u{307}') if before == Some('I') => {}
        (CaseLanguage::Lithuanian, 'I' | 'J' | '\u{12E}') if next.is_some_and(combining_above) => {
            out.push(match ch { 'I' => 'i', 'J' => 'j', _ => '\u{12F}' });
            out.push('\u{307}');
        }
        (CaseLanguage::Lithuanian, '\u{CC}') => out.push_str("i\u{307}\u{300}"),
        (CaseLanguage::Lithuanian, '\u{CD}') => out.push_str("i\u{307}\u{301}"),
        (CaseLanguage::Lithuanian, '\u{128}') => out.push_str("i\u{307}\u{303}"),
        (_, '\u{3A3}') => {
            // Final_Sigma: preceded by a cased letter and not followed by one,
            // skipping case-ignorable characters.
            let mut back = chars[..index].iter().rev().map(|&(_, c)| c).chain(previous);
            let preceded = back.find(|&c| !case_ignorable(c)).is_some_and(cased);
            let followed = chars[index + 1..].iter().map(|&(_, c)| c).find(|&c| !case_ignorable(c)).is_some_and(cased);
            out.push(if preceded && !followed { '\u{3C2}' } else { '\u{3C3}' });
        }
        _ => out.extend(ch.to_lowercase()),
    }
}

/// The titlecase mapping, which differs from uppercase for digraphs,
/// ligatures and Greek letters with iota subscript (`SpecialCasing.txt`).
fn titlecase_into(ch: char, out: &mut String) {
    let mapped: &str = match ch as u32 {
        0x01C4..=0x01C6 => "\u{1C5}",
        0x01C7..=0x01C9 => "\u{1C8}",
        0x01CA..=0x01CC => "\u{1CB}",
        0x01F1..=0x01F3 => "\u{1F2}",
        0x00DF => "Ss",
        0xFB00 => "Ff",
        0xFB01 => "Fi",
        0xFB02 => "Fl",
        0xFB03 => "Ffi",
        0xFB04 => "Ffl",
        0xFB05 | 0xFB06 => "St",
        0x0587 => "\u{535}\u{582}",
        0xFB13 => "\u{544}\u{576}",
        0xFB14 => "\u{544}\u{565}",
        0xFB15 => "\u{544}\u{56B}",
        0xFB16 => "\u{54E}\u{576}",
        0xFB17 => "\u{544}\u{56D}",
        0x1FB2 => "\u{1FBA}\u{345}",
        0x1FB4 => "\u{386}\u{345}",
        0x1FC2 => "\u{1FCA}\u{345}",
        0x1FC4 => "\u{389}\u{345}",
        0x1FF2 => "\u{1FFA}\u{345}",
        0x1FF4 => "\u{38F}\u{345}",
        0x1FB7 => "\u{391}\u{342}\u{345}",
        0x1FC7 => "\u{397}\u{342}\u{345}",
        0x1FF7 => "\u{3A9}\u{342}\u{345}",
        code @ (0x1F80..=0x1F87 | 0x1F90..=0x1F97 | 0x1FA0..=0x1FA7) => {
            out.push(char::from_u32(code + 8).unwrap_or(ch));
            return;
        }
        0x1FB3 => "\u{1FBC}",
        0x1FC3 => "\u{1FCC}",
        0x1FF3 => "\u{1FFC}",
        // Titlecase letters and Georgian Mkhedruli map to themselves.
        0x1F88..=0x1F8F | 0x1F98..=0x1F9F | 0x1FA8..=0x1FAF | 0x1FBC | 0x1FCC | 0x1FFC
        | 0x10D0..=0x10FA | 0x10FD..=0x10FF => {
            out.push(ch);
            return;
        }
        _ => {
            out.extend(ch.to_uppercase());
            return;
        }
    };
    out.push_str(mapped);
}

const GREEK_VOWEL: u32 = 0x1000;
const GREEK_ACCENT: u32 = 0x2000;
const GREEK_DIALYTIKA: u32 = 0x4000;
const GREEK_COMBINING_DIALYTIKA: u32 = 0x8000;
const GREEK_YPOGEGRAMMENI: u32 = 0x10000;
const GREEK_OTHER_DIACRITIC: u32 = 0x20000;
const GREEK_UPPER_MASK: u32 = 0x3FF;

const AFTER_CASED: u8 = 1;
const AFTER_VOWEL_WITH_PRECOMPOSED_ACCENT: u8 = 2;
const AFTER_VOWEL_WITH_COMBINING_ACCENT: u8 = 4;

/// Greek uppercasing (`lang=el`): accents and breathings are dropped, a
/// dialytika is kept or added where the accent kept two vowels apart, iota
/// subscripts become a capital iota, and the disjunctive `ή` keeps its tonos
/// (ICU `GreekUpper`, css-text-3 §2.1.2; WPT `text-transform-tailoring-002`..`-005`).
#[derive(Default)]
struct GreekUpper {
    state: u8,
    /// Source indices up to this one were consumed by an earlier letter.
    skip_until: usize,
}

impl GreekUpper {
    fn prime(&mut self, previous: char) {
        if cased(previous) { self.state = AFTER_CASED; }
    }

    fn map(&mut self, chars: &[(usize, char)], index: usize, out: &mut String) {
        if index < self.skip_until { return; }
        let ch = chars[index].1;
        let mut next_state = 0;
        if case_ignorable(ch) {
            next_state |= self.state & AFTER_CASED;
        } else if cased(ch) {
            next_state |= AFTER_CASED;
        }
        let mut data = greek_letter_data(ch);
        if data == 0 {
            out.extend(ch.to_uppercase());
            self.state = next_state;
            return;
        }
        let mut upper = data & GREEK_UPPER_MASK | 0x300;
        if data & GREEK_VOWEL != 0 && (upper == 0x399 || upper == 0x3A5) {
            if self.state & AFTER_VOWEL_WITH_PRECOMPOSED_ACCENT != 0 {
                data |= GREEK_DIALYTIKA;
            } else if self.state & AFTER_VOWEL_WITH_COMBINING_ACCENT != 0 {
                data |= GREEK_COMBINING_DIALYTIKA;
            }
        }
        let mut ypogegrammeni = usize::from(data & GREEK_YPOGEGRAMMENI != 0);
        let precomposed_accent = data & GREEK_ACCENT != 0;
        let mut next = index + 1;
        while let Some(&(_, mark)) = chars.get(next) {
            let mark_data = greek_diacritic_data(mark);
            if mark_data == 0 { break; }
            data |= mark_data;
            if mark_data & GREEK_YPOGEGRAMMENI != 0 { ypogegrammeni += 1; }
            next += 1;
        }
        self.skip_until = next;
        if data & (GREEK_VOWEL | GREEK_ACCENT | GREEK_DIALYTIKA | GREEK_COMBINING_DIALYTIKA)
            == GREEK_VOWEL | GREEK_ACCENT {
            next_state |= if precomposed_accent { AFTER_VOWEL_WITH_PRECOMPOSED_ACCENT }
                else { AFTER_VOWEL_WITH_COMBINING_ACCENT };
        }
        let mut add_tonos = false;
        if upper == 0x397 && data & GREEK_ACCENT != 0 && ypogegrammeni == 0 && self.state & AFTER_CASED == 0
            && !chars[next..].iter().map(|&(_, c)| c).find(|&c| !case_ignorable(c)).is_some_and(cased) {
            if precomposed_accent { upper = 0x389; } else { add_tonos = true; }
        } else if data & GREEK_DIALYTIKA != 0 {
            if upper == 0x399 { upper = 0x3AA; data &= !(GREEK_DIALYTIKA | GREEK_COMBINING_DIALYTIKA); }
            else if upper == 0x3A5 { upper = 0x3AB; data &= !(GREEK_DIALYTIKA | GREEK_COMBINING_DIALYTIKA); }
        }
        out.push(char::from_u32(upper).unwrap_or(ch));
        if data & (GREEK_DIALYTIKA | GREEK_COMBINING_DIALYTIKA) != 0 { out.push('\u{308}'); }
        if add_tonos { out.push('\u{301}'); }
        for _ in 0..ypogegrammeni { out.push('\u{399}'); }
        self.state = next_state;
    }
}

fn greek_diacritic_data(ch: char) -> u32 {
    match ch as u32 {
        0x0300 | 0x0301 | 0x0342 | 0x0302 | 0x0303 | 0x0311 => GREEK_ACCENT,
        0x0308 => GREEK_COMBINING_DIALYTIKA,
        0x0344 => GREEK_COMBINING_DIALYTIKA | GREEK_ACCENT,
        0x0345 => GREEK_YPOGEGRAMMENI,
        0x0304 | 0x0306 | 0x0313 | 0x0314 | 0x0343 => GREEK_OTHER_DIACRITIC,
        _ => 0,
    }
}

/// The capital base letter (low 10 bits, offset from U+0300) and flags of a
/// Greek letter; 0 for anything else.
fn greek_letter_data(ch: char) -> u32 {
    const A: u32 = 0x91; const E: u32 = 0x95; const H: u32 = 0x97; const I: u32 = 0x99;
    const O: u32 = 0x9F; const Y: u32 = 0xA5; const W: u32 = 0xA9; const R: u32 = 0xA1;
    let v = GREEK_VOWEL;
    let va = GREEK_VOWEL | GREEK_ACCENT;
    let vd = GREEK_VOWEL | GREEK_DIALYTIKA;
    let vad = GREEK_VOWEL | GREEK_ACCENT | GREEK_DIALYTIKA;
    let y = GREEK_YPOGEGRAMMENI;
    let code = ch as u32;
    match code {
        0x0386 => A | va, 0x0388 => E | va, 0x0389 => H | va, 0x038A => I | va,
        0x038C => O | va, 0x038E => Y | va, 0x038F => W | va,
        0x0390 => I | vad, 0x03B0 => Y | vad,
        0x03AA => I | vd, 0x03AB => Y | vd, 0x03CA => I | vd, 0x03CB => Y | vd,
        0x03AC => A | va, 0x03AD => E | va, 0x03AE => H | va, 0x03AF => I | va,
        0x03CC => O | va, 0x03CD => Y | va, 0x03CE => W | va,
        0x0391 | 0x03B1 => A | v, 0x0395 | 0x03B5 => E | v, 0x0397 | 0x03B7 => H | v,
        0x0399 | 0x03B9 => I | v, 0x039F | 0x03BF => O | v, 0x03A5 | 0x03C5 => Y | v,
        0x03A9 | 0x03C9 => W | v,
        0x03D2 => Y | v, 0x03D3 => Y | va, 0x03D4 => Y | vd,
        0x1F00..=0x1F0F => A | va,
        0x1F10..=0x1F15 | 0x1F18..=0x1F1D => E | va,
        0x1F20..=0x1F2F => H | va,
        0x1F30..=0x1F3F => I | va,
        0x1F40..=0x1F45 | 0x1F48..=0x1F4D => O | va,
        0x1F50..=0x1F57 | 0x1F59 | 0x1F5B | 0x1F5D | 0x1F5F => Y | va,
        0x1F60..=0x1F6F => W | va,
        0x1F70 | 0x1F71 => A | va, 0x1F72 | 0x1F73 => E | va, 0x1F74 | 0x1F75 => H | va,
        0x1F76 | 0x1F77 => I | va, 0x1F78 | 0x1F79 => O | va, 0x1F7A | 0x1F7B => Y | va,
        0x1F7C | 0x1F7D => W | va,
        0x1F80..=0x1F8F => A | va | y,
        0x1F90..=0x1F9F => H | va | y,
        0x1FA0..=0x1FAF => W | va | y,
        0x1FB0 | 0x1FB1 | 0x1FB8 | 0x1FB9 => A | v,
        0x1FB2 | 0x1FB4 | 0x1FB7 => A | va | y,
        0x1FB3 | 0x1FBC => A | v | y,
        0x1FB6 | 0x1FBA | 0x1FBB => A | va,
        0x1FC2 | 0x1FC4 | 0x1FC7 => H | va | y,
        0x1FC3 | 0x1FCC => H | v | y,
        0x1FC6 | 0x1FCA | 0x1FCB => H | va,
        0x1FC8 | 0x1FC9 => E | va,
        0x1FD0 | 0x1FD1 | 0x1FD8 | 0x1FD9 => I | v,
        0x1FD2 | 0x1FD3 | 0x1FD7 => I | vad,
        0x1FD6 | 0x1FDA | 0x1FDB => I | va,
        0x1FE0 | 0x1FE1 | 0x1FE8 | 0x1FE9 => Y | v,
        0x1FE2 | 0x1FE3 | 0x1FE7 => Y | vad,
        0x1FE4 | 0x1FE5 | 0x1FEC => R,
        0x1FE6 | 0x1FEA | 0x1FEB => Y | va,
        0x1FF2 | 0x1FF4 | 0x1FF7 => W | va | y,
        0x1FF3 | 0x1FFC => W | v | y,
        0x1FF6 | 0x1FFA | 0x1FFB => W | va,
        0x1FF8 | 0x1FF9 => O | va,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(text: &str, case: TextTransform, language: CaseLanguage) -> String {
        transform_text(text, TextTransformSpec { case, language, ..Default::default() }, None)
    }

    #[test]
    fn greek_uppercase_drops_accents_and_keeps_disjunctive_eta() {
        let up = |s| with(s, TextTransform::Uppercase, CaseLanguage::Greek);
        assert_eq!(up("καλημέρα αύριο"), "ΚΑΛΗΜΕΡΑ ΑΥΡΙΟ");
        assert_eq!(up("θεϊκό"), "ΘΕΪΚΟ");
        assert_eq!(up("ευφυΐα Νεράιδα"), "ΕΥΦΥΪΑ ΝΕΡΑΪΔΑ");
        assert_eq!(up("ήσουν ή εγώ ή εσύ"), "ΗΣΟΥΝ Ή ΕΓΩ Ή ΕΣΥ");
        assert_eq!(up("ᾳ"), "ΑΙ");
        // Without a language, accents stay (Unicode's default mapping).
        assert_eq!(with("ά", TextTransform::Uppercase, CaseLanguage::None), "Ά");
    }

    #[test]
    fn turkic_and_lithuanian_tailorings() {
        assert_eq!(with("i İ ı I", TextTransform::Uppercase, CaseLanguage::Turkic), "İ İ I I");
        assert_eq!(with("İ I\u{307} I", TextTransform::Lowercase, CaseLanguage::Turkic), "i i ı");
        assert_eq!(with("i", TextTransform::Uppercase, CaseLanguage::None), "I");
        assert_eq!(CaseLanguage::from_language("TR"), CaseLanguage::Turkic);
        assert_eq!(CaseLanguage::from_language("az-Latn-AZ"), CaseLanguage::Turkic);
        assert_eq!(CaseLanguage::from_language("tr-Cyrl"), CaseLanguage::None);
        assert_eq!(CaseLanguage::from_language("el-Grek"), CaseLanguage::Greek);
        let lower = |s| with(s, TextTransform::Lowercase, CaseLanguage::Lithuanian);
        assert_eq!(lower("\u{CC} I\u{300} J\u{301} \u{12E}\u{303} I"),
            "i\u{307}\u{300} i\u{307}\u{300} j\u{307}\u{301} \u{12F}\u{307}\u{303} i");
        let upper = |s| with(s, TextTransform::Uppercase, CaseLanguage::Lithuanian);
        assert_eq!(upper("i\u{307}\u{300} j\u{307} x\u{307}"), "I\u{300} J X\u{307}");
    }

    #[test]
    fn capitalize_titlecases_word_starts() {
        let cap = |s| with(s, TextTransform::Capitalize, CaseLanguage::None);
        assert_eq!(cap("({[-–\"«'.<?!transform"), "({[-–\"«'.<?!Transform");
        assert_eq!(cap("don't jean-pierre 3rd e.g"), "Don't Jean-Pierre 3rd E.g");
        assert_eq!(cap("ǆemal ǳ ﬂying ß"), "ǅemal ǲ Flying Ss");
        assert_eq!(cap("ⓐⓐ ᾀ"), "ⓐⓐ ᾈ");
        assert_eq!(with("ijsland", TextTransform::Capitalize, CaseLanguage::Dutch), "IJsland");
        assert_eq!(with("ijsland", TextTransform::Capitalize, CaseLanguage::None), "Ijsland");
        assert_eq!(transform_text("bc def", TextTransform::Capitalize, Some('a')), "bc Def");
    }

    #[test]
    fn combined_keywords_parse_serialize_and_apply() {
        let (case, extra) = parse_text_transform("full-width  uppercase").unwrap();
        assert_eq!((case, extra), (TextTransform::Uppercase, EXTRA_FULL_WIDTH));
        assert_eq!(serialize_text_transform(case, extra), "uppercase full-width");
        assert_eq!(parse_text_transform("full-size-kana full-width"), Some((TextTransform::FullWidth, EXTRA_FULL_SIZE_KANA)));
        for invalid in ["uppercase lowercase", "none uppercase", "math-auto full-width", "full-width full-width", ""] {
            assert_eq!(parse_text_transform(invalid), None, "{invalid}");
        }
        let spec = TextTransformSpec::from_parts(case, extra, CaseLanguage::None);
        assert_eq!(transform_text("Hi you", spec, None), "ＨＩ　ＹＯＵ");
        let spec = TextTransformSpec::from_parts(TextTransform::Lowercase, EXTRA_FULL_WIDTH | EXTRA_FULL_SIZE_KANA, CaseLanguage::None);
        assert_eq!(transform_text("Ab: ぁ", spec, None), "ａｂ：　あ");
        assert_eq!(transform_text("ｶﾞ￨", TextTransform::FullWidth, None), "カ\u{3099}│");
        let mut pieces = Vec::new();
        transform_pieces("ά\u{301}ß", TextTransformSpec { case: TextTransform::Uppercase, language: CaseLanguage::Greek,
            ..Default::default() }, None, |offset, piece| pieces.push((offset, piece.to_owned())));
        assert_eq!(pieces, [(0, "Α".to_owned()), (2, String::new()), (4, "SS".to_owned())]);
    }
}
