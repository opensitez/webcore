//! Font-family and font-settings helpers.

#![allow(unused_imports)]
use super::*;
use crate::types::*;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

// ─── Font utility helpers ──────────────────────────────────────────────────────

pub(crate) enum ShorthandWeight {
    Absolute(FontWeight),
    Bolder,
    Lighter,
}

pub(crate) fn computed_font_settings<T>(mut settings: Vec<(String, T)>) -> Vec<(String, T)> {
    // Stable sorting after reversal keeps the last authored value for each tag.
    settings.reverse();
    settings.sort_by(|a, b| a.0.cmp(&b.0));
    settings.dedup_by(|a, b| a.0 == b.0);
    settings
}

pub(crate) struct FontShorthand {
    pub style: FontStyle,
    pub oblique_angle: Option<f32>,
    pub small_caps: bool,
    pub weight: ShorthandWeight,
    pub stretch: Option<f32>,
    pub size: CssLength,
    pub line_height: CssLength,
    pub line_height_number: Option<f32>,
    pub family: String,
}

pub(crate) enum ParsedFontShorthand {
    /// A system font keyword, resolved to its explicit subproperties.
    System(FontShorthand),
    Explicit(FontShorthand),
}

/// CSS Fonts 4 §2.8 system fonts, resolved as Chrome does on macOS: the
/// system UI family at NSFont systemFontSize (13), smallSystemFontSize (11)
/// for small-caption and labelFontSize (10) for status-bar. Every other
/// subproperty is not a platform preference and takes its initial value.
pub(crate) fn system_font(keyword: &str) -> Option<FontShorthand> {
    let size = match keyword {
        "caption" | "icon" | "menu" | "message-box" => 13.0,
        "small-caption" => 11.0,
        "status-bar" => 10.0,
        _ => return None,
    };
    Some(FontShorthand {
        style: FontStyle::Normal, oblique_angle: None, small_caps: false,
        weight: ShorthandWeight::Absolute(FontWeight::Normal), stretch: None, size: CssLength::Px(size), line_height: CssLength::Auto, line_height_number: None,
        family: "system-ui".into(),
    })
}

pub(crate) fn parse_font_shorthand(value: &str) -> Option<ParsedFontShorthand> {
    let tokens = super::syntax::split_component_tokens(value);
    if let [token] = tokens[..] && let Some(system) = font_keyword(token).and_then(|name| system_font(&name)) {
        return Some(ParsedFontShorthand::System(system));
    }
    let mut style = None;
    let mut oblique_angle = None;
    let mut weight = None;
    let mut stretch = None;
    let mut small_caps = false;
    let mut normal_count = 0;
    let mut index = 0;
    let size = loop {
        let token = *tokens.get(index)?;
        if let Some(size) = super::value_parse::parse_font_size_checked(token) {
            index += 1;
            break size;
        }
        match font_keyword(token).as_deref() {
            Some("normal") => normal_count += 1,
            Some("italic" | "oblique") => {
                let keyword = font_keyword(token)?;
                if style.is_some() { return None; }
                style = Some(if keyword == "italic" { FontStyle::Italic } else { FontStyle::Oblique });
                if keyword == "oblique" && tokens.get(index + 1)
                    .is_some_and(|angle| super::calc::parse_css_angle_deg(angle).is_some()) {
                    let (parsed, angle) =
                        super::font_face::parse_font_style(&format!("{token} {}", tokens[index + 1]))?;
                    (style, oblique_angle) = (Some(parsed), angle);
                    index += 1;
                }
            }
            Some("small-caps") => {
                if small_caps { return None; }
                small_caps = true;
            }
            Some("bolder" | "lighter") => {
                let parsed = if font_keyword(token).as_deref() == Some("bolder") {
                    ShorthandWeight::Bolder
                } else { ShorthandWeight::Lighter };
                if weight.replace(parsed).is_some() { return None; }
            }
            Some("ultra-condensed" | "extra-condensed" | "condensed" | "semi-condensed"
                | "semi-expanded" | "expanded" | "extra-expanded" | "ultra-expanded") => {
                if stretch.replace(parse_font_width(token)?).is_some() { return None; }
            }
            _ => {
                if weight.replace(ShorthandWeight::Absolute(parse_absolute_font_weight(token)?)).is_some() {
                    return None;
                }
            }
        }
        index += 1;
    };
    let assigned = usize::from(style.is_some()) + usize::from(weight.is_some())
        + usize::from(stretch.is_some()) + usize::from(small_caps);
    if assigned + normal_count > 4 { return None; }
    let mut line_height_number = None;
    let line_height = if tokens.get(index) == Some(&"/") {
        index += 1;
        let value = *tokens.get(index)?;
        line_height_number = super::calc::parse_nonnegative_number(value);
        let height = if let Some(number) = line_height_number { CssLength::Em(number) }
            else { super::value_parse::parse_line_height_checked(value)? };
        index += 1;
        height
    } else { CssLength::Auto };
    // Component tokens borrow the original input; preserve the complete family
    // tail, including string contents and comments, rather than joining tokens.
    let offset = tokens.get(index)?.as_ptr() as usize - value.as_ptr() as usize;
    let family = normalize_font_families(value.get(offset..)?)?;
    Some(ParsedFontShorthand::Explicit(FontShorthand {
        style: style.unwrap_or(FontStyle::Normal), oblique_angle, small_caps,
        weight: weight.unwrap_or(ShorthandWeight::Absolute(FontWeight::Normal)),
        stretch, size, line_height, line_height_number, family,
    }))
}

pub(crate) struct FontVariantShorthand {
    pub ligatures: String,
    pub caps: String,
    pub alternates: String,
    pub numeric: String,
    pub east_asian: String,
    pub position: String,
    pub emoji: String,
}

pub(crate) fn parse_font_variant_keyword(value: &str, id: properties::PropertyId) -> Option<String> {
    use properties::PropertyId::*;
    let keyword = font_keyword(value)?;
    let accepted: &[&str] = match id {
        FontVariantCaps => &["normal", "small-caps", "all-small-caps", "petite-caps",
            "all-petite-caps", "unicase", "titling-caps"],
        FontVariantPosition => &["normal", "sub", "super"],
        FontVariantEmoji => &["normal", "text", "emoji", "unicode"],
        _ => return None,
    };
    accepted.contains(&keyword.as_str()).then_some(keyword)
}

pub(crate) fn parse_font_variant_alternates(value: &str) -> Option<String> {
    let tokens = super::syntax::split_component_tokens(value);
    if tokens.len() == 1 && font_keyword(tokens[0]).as_deref() == Some("normal") {
        return Some("normal".into());
    }
    let mut seen = [false; 7];
    let mut result = Vec::new();
    for token in tokens {
        let (name, body_start, function) = super::syntax::name_token(token)?;
        let name = name.to_ascii_lowercase();
        let (index, multiple) = match name.as_str() {
            "stylistic" if function => (0, false),
            "historical-forms" if !function => (1, false),
            "styleset" if function => (2, true),
            "character-variant" if function => (3, true),
            "swash" if function => (4, false),
            "ornaments" if function => (5, false),
            "annotation" if function => (6, false),
            _ => return None,
        };
        if std::mem::replace(&mut seen[index], true) { return None; }
        if function {
            let (body, end) = super::syntax::function_body(token, body_start)?;
            if end != token.len() { return None; }
            let arguments = super::value_parse::split_top_level_commas(body);
            if !multiple && arguments.len() != 1 { return None; }
            let mut serialized = String::with_capacity(token.len());
            serialized.push_str(&name);
            serialized.push('(');
            for (index, argument) in arguments.iter().enumerate() {
                let name = super::syntax::keyword_token(argument)?;
                if index != 0 { serialized.push_str(", "); }
                super::syntax::write_identifier(&mut serialized, &name);
            }
            serialized.push(')');
            result.push((index, serialized));
        } else {
            if body_start != token.len() { return None; }
            result.push((index, name));
        }
    }
    if result.is_empty() { return None; }
    result.sort_unstable_by_key(|(index, _)| *index);
    let capacity = result.iter().map(|(_, value)| value.len()).sum::<usize>() + result.len() - 1;
    let mut serialized = String::with_capacity(capacity);
    for (index, (_, value)) in result.into_iter().enumerate() {
        if index != 0 { serialized.push(' '); }
        serialized.push_str(&value);
    }
    Some(serialized)
}

pub(crate) fn parse_font_variant_shorthand(value: &str) -> Option<FontVariantShorthand> {
    use properties::PropertyId::*;
    let tokens = super::syntax::split_component_tokens(value);
    let mut groups: [Vec<&str>; 7] = Default::default();
    let standalone = if tokens.len() == 1 { font_keyword(tokens[0]) } else { None };
    if !matches!(standalone.as_deref(), Some("normal" | "none")) {
        for token in &tokens {
            let (name, _, function) = super::syntax::name_token(token)?;
            let name = name.to_ascii_lowercase();
            let index = match name.as_str() {
                "common-ligatures" | "no-common-ligatures" | "discretionary-ligatures"
                | "no-discretionary-ligatures" | "historical-ligatures" | "no-historical-ligatures"
                | "contextual" | "no-contextual" if !function => 0,
                "small-caps" | "all-small-caps" | "petite-caps" | "all-petite-caps"
                | "unicase" | "titling-caps" if !function => 1,
                "historical-forms" if !function => 2,
                "stylistic" | "styleset" | "character-variant" | "swash" | "ornaments"
                | "annotation" if function => 2,
                "lining-nums" | "oldstyle-nums" | "proportional-nums" | "tabular-nums"
                | "diagonal-fractions" | "stacked-fractions" | "ordinal" | "slashed-zero" if !function => 3,
                "jis78" | "jis83" | "jis90" | "jis04" | "simplified" | "traditional"
                | "full-width" | "proportional-width" | "ruby" if !function => 4,
                "sub" | "super" if !function => 5,
                "text" | "emoji" | "unicode" if !function => 6,
                _ => return None,
            };
            groups[index].push(token);
        }
        if tokens.is_empty() { return None; }
    }
    let single = |index: usize| -> Option<String> {
        match groups[index].as_slice() {
            [] => Some("normal".into()),
            [token] => font_keyword(token),
            _ => None,
        }
    };
    let group = |index: usize, id| -> Option<String> {
        if groups[index].is_empty() { Some("normal".into()) }
        else { parse_font_variant_groups(&groups[index].join(" "), id) }
    };
    Some(FontVariantShorthand {
        ligatures: if standalone.as_deref() == Some("none") { "none".into() }
            else { group(0, FontVariantLigatures)? },
        caps: single(1)?,
        alternates: if groups[2].is_empty() { "normal".into() }
            else { parse_font_variant_alternates(&groups[2].join(" "))? },
        numeric: group(3, FontVariantNumeric)?,
        east_asian: group(4, FontVariantEastAsian)?,
        position: single(5)?,
        emoji: single(6)?,
    })
}

pub(crate) fn parse_font_variant_groups(value: &str, id: properties::PropertyId) -> Option<String> {
    use properties::PropertyId::*;
    let groups: &[&[&str]] = match id {
        FontVariantNumeric => &[
            &["lining-nums", "oldstyle-nums"],
            &["proportional-nums", "tabular-nums"],
            &["diagonal-fractions", "stacked-fractions"],
            &["ordinal"],
            &["slashed-zero"],
        ],
        FontVariantLigatures => &[
            &["common-ligatures", "no-common-ligatures"],
            &["discretionary-ligatures", "no-discretionary-ligatures"],
            &["historical-ligatures", "no-historical-ligatures"],
            &["contextual", "no-contextual"],
        ],
        FontVariantEastAsian => &[
            &[
                "jis78",
                "jis83",
                "jis90",
                "jis04",
                "simplified",
                "traditional",
            ],
            &["full-width", "proportional-width"],
            &["ruby"],
        ],
        _ => return None,
    };
    let mut rest = value;
    let mut selected = [None; 5];
    let mut standalone = None;
    let mut count = 0;
    loop {
        let (trivia, _) = super::syntax::trivia_prefix(rest);
        rest = &rest[trivia..];
        if rest.is_empty() {
            break;
        }
        let (name, consumed, false) = super::syntax::name_token(rest)? else {
            return None;
        };
        rest = &rest[consumed..];
        count += 1;
        if name.eq_ignore_ascii_case("normal")
            || (id == FontVariantLigatures && name.eq_ignore_ascii_case("none"))
        {
            standalone = Some(if name.eq_ignore_ascii_case("none") {
                "none"
            } else {
                "normal"
            });
        } else {
            let (group, keyword) = groups.iter().enumerate().find_map(|(group, words)| {
                words
                    .iter()
                    .find(|word| name.eq_ignore_ascii_case(word))
                    .map(|word| (group, *word))
            })?;
            if selected[group].replace(keyword).is_some() {
                return None;
            }
        }
    }
    if let Some(keyword) = standalone {
        return (count == 1).then(|| keyword.to_owned());
    }
    (count > 0).then(|| selected.into_iter().flatten().collect::<Vec<_>>().join(" "))
}

pub(crate) struct ParsedFontFamily {
    pub name: String,
    pub quoted: bool,
    pub script_generic: Option<ScriptGenericFamily>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScriptGenericFamily {
    Fangsong, Kai, KhmerMul, Nastaliq,
    /// Not authored: `serif` (true) or `sans-serif` as resolved for a content
    /// language, inserted before that generic by `font_families_for_render`.
    Language(crate::types::CjkLocale, bool),
}

impl ScriptGenericFamily {
    fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "fangsong" => Some(Self::Fangsong),
            "kai" => Some(Self::Kai),
            "khmer-mul" => Some(Self::KhmerMul),
            "nastaliq" => Some(Self::Nastaliq),
            _ => None,
        }
    }

    fn css_name(self) -> &'static str {
        match self {
            Self::Fangsong => "generic(fangsong)",
            Self::Kai => "generic(kai)",
            Self::KhmerMul => "generic(khmer-mul)",
            Self::Nastaliq => "generic(nastaliq)",
            Self::Language(_, true) => "serif",
            Self::Language(_, false) => "sans-serif",
        }
    }

}

impl ParsedFontFamily {
    pub(crate) fn is_generic(&self) -> bool {
        !self.quoted && (self.script_generic.is_some() || family_keyword(&self.name))
    }
}

const MAX_PARSED_FAMILY_CACHE_ENTRIES: usize = 128;
const MAX_PARSED_FAMILY_CACHE_BYTES: usize = 128 * 1024;
const MAX_PARSED_FAMILY_FRONT_ENTRIES: usize = 16;
const MAX_PARSED_FAMILY_FRONT_KEY_BYTES: usize = 1024;

#[derive(Default)]
struct ParsedFamilyCache {
    lists: HashMap<String, std::sync::Arc<[ParsedFontFamily]>>,
    bytes: usize,
    front: Vec<(usize, Box<str>, std::sync::Arc<[ParsedFontFamily]>)>,
}

impl ParsedFamilyCache {
    fn remember(&mut self, raw: &str, families: &std::sync::Arc<[ParsedFontFamily]>) {
        if raw.len() > MAX_PARSED_FAMILY_FRONT_KEY_BYTES { return; }
        if self.front.len() >= MAX_PARSED_FAMILY_FRONT_ENTRIES { self.front.clear(); }
        self.front.push((raw.as_ptr() as usize, raw.into(), families.clone()));
    }
}

thread_local! {
    static PARSED_FAMILIES: std::cell::RefCell<ParsedFamilyCache> = Default::default();
}

pub(crate) fn font_families_for_render(raw: &str) -> std::sync::Arc<[ParsedFontFamily]> {
    if let Some(families) = PARSED_FAMILIES.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((_, _, families)) = cache.front.iter().find(|(ptr, source, _)|
            *ptr == raw.as_ptr() as usize && source.as_ref() == raw) {
            return Some(families.clone());
        }
        let families = cache.lists.get(raw)?.clone();
        cache.remember(raw, &families);
        Some(families)
    }) {
        return families;
    }
    let (locale, stack) = crate::types::CjkLocale::split_family(raw);
    let mut parsed = parse_font_families(stack).unwrap_or_default();
    if locale != crate::types::CjkLocale::None { parsed = with_language_generics(parsed, locale); }
    let families: std::sync::Arc<[ParsedFontFamily]> = parsed.into();
    let bytes = raw.len() + families.len() * std::mem::size_of::<ParsedFontFamily>()
        + families.iter().map(|family| family.name.len()).sum::<usize>();
    if bytes <= MAX_PARSED_FAMILY_CACHE_BYTES {
        PARSED_FAMILIES.with(|cache| {
            let mut cache = cache.borrow_mut();
            if cache.lists.len() >= MAX_PARSED_FAMILY_CACHE_ENTRIES
                || cache.bytes + bytes > MAX_PARSED_FAMILY_CACHE_BYTES {
                cache.lists.clear();
                cache.front.clear();
                cache.bytes = 0;
            }
            cache.lists.insert(raw.into(), families.clone());
            cache.bytes += bytes;
            cache.remember(raw, &families);
        });
    }
    families
}

/// A stack tagged with a content language (`FontGroup::sync_family_locale`)
/// tries the language's faces before each `serif`/`sans-serif`, and after a
/// stack with no generic, which would otherwise end on the default face.
fn with_language_generics(families: Vec<ParsedFontFamily>, locale: crate::types::CjkLocale) -> Vec<ParsedFontFamily> {
    let language = |serif: bool| ParsedFontFamily {
        name: if serif { "serif" } else { "sans-serif" }.into(), quoted: false,
        script_generic: Some(ScriptGenericFamily::Language(locale, serif)),
    };
    let mut out = Vec::with_capacity(families.len() + 1);
    let mut generic = false;
    for family in families {
        if !family.quoted && family.script_generic.is_none() && matches!(family.name.as_str(), "serif" | "sans-serif") {
            out.push(language(family.name == "serif"));
        }
        generic |= family.is_generic();
        // The system UI font's own fallback cascade follows the content
        // language (Chrome on macOS takes U+76F4 under `lang=ja` from
        // Hiragino Sans, under `lang=zh` from PingFang; WPT css-fonts
        // `system-ui-ja`, `system-ui-zh`, `system-ui-ja-vs-zh`), so the
        // language's sans faces follow `system-ui` before the next family.
        let system = !family.quoted && family.script_generic.is_none()
            && matches!(family.name.to_ascii_lowercase().as_str(), "system-ui" | "-apple-system" | "blinkmacsystemfont");
        out.push(family);
        if system { out.push(language(false)); }
    }
    if !generic { out.push(language(false)); }
    out
}

/// Whether the used face of a stack can be the generic `serif`/`sans-serif`
/// or the default face, which follow the content language, rather than
/// another generic that comes first.
pub(crate) fn generic_follows_language(families: &str) -> bool {
    for family in font_families_for_render(families).iter() {
        if family.quoted || family.script_generic.is_some() { continue; }
        match family.name.to_ascii_lowercase().as_str() {
            "serif" | "sans-serif" | "system-ui" | "-apple-system" | "blinkmacsystemfont" => return true,
            "monospace" | "cursive" | "fantasy" => return false,
            _ => {}
        }
    }
    true
}

fn family_keyword(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "serif" | "sans-serif" | "system-ui"
        | "cursive" | "fantasy" | "math" | "emoji" | "monospace" | "ui-serif"
        | "ui-sans-serif" | "ui-monospace" | "ui-rounded" | "fangsong")
}

fn reserved_family_identifier(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "initial" | "inherit" | "unset"
        | "revert" | "revert-layer" | "default") || family_keyword(name)
}

pub(crate) fn parse_font_families(raw: &str) -> Option<Vec<ParsedFontFamily>> {
    let mut families = Vec::new();
    let mut rest = crate::types::CjkLocale::split_family(raw).1;
    loop {
        rest = &rest[super::syntax::trivia_prefix(rest).0..];
        if rest.is_empty() { return None; }
        let mut script_generic = None;
        let (name, quoted) = if rest.starts_with(['\'', '"']) {
            let (name, consumed) = super::syntax::string_token(rest)?;
            rest = &rest[consumed..];
            (name.into_owned(), true)
        } else if let Some((name, consumed, true)) = super::syntax::name_token(rest) {
            if !name.eq_ignore_ascii_case("generic") { return None; }
            rest = &rest[consumed..];
            rest = &rest[super::syntax::trivia_prefix(rest).0..];
            let (argument, consumed, function) = super::syntax::name_token(rest)?;
            if function { return None; }
            let generic = ScriptGenericFamily::parse(&argument)?;
            rest = &rest[consumed..];
            rest = &rest[super::syntax::trivia_prefix(rest).0..];
            rest = rest.strip_prefix(')')?;
            script_generic = Some(generic);
            (generic.css_name().into(), false)
        } else {
            let mut names = Vec::new();
            loop {
                let (name, consumed, function) = super::syntax::name_token(rest)?;
                if function { return None; }
                names.push(name.into_owned());
                rest = &rest[consumed..];
                rest = &rest[super::syntax::trivia_prefix(rest).0..];
                if rest.is_empty() || rest.starts_with(',') { break; }
            }
            // A leading generic is a complete grammar alternative, but words
            // such as Serif may occur inside a named family (Droid Serif).
            if if names.len() == 1 {
                reserved_family_identifier(&names[0]) && !family_keyword(&names[0])
            } else { family_keyword(&names[0]) } { return None; }
            let name = names.join(" ");
            (if family_keyword(&name) { name.to_ascii_lowercase() } else { name }, false)
        };
        families.push(ParsedFontFamily { name, quoted, script_generic });
        rest = &rest[super::syntax::trivia_prefix(rest).0..];
        if rest.is_empty() { return Some(families); }
        rest = rest.strip_prefix(',')?;
    }
}

pub(crate) fn normalize_font_families(raw: &str) -> Option<String> {
    let families = parse_font_families(raw)?;
    let mut values = Vec::with_capacity(families.len());
    for family in families {
        // Keep names unquoted only when reparsing cannot change their identity.
        let bare = parse_font_families(&family.name).is_some_and(|names| names.len() == 1
            && names[0].name == family.name && !(family.quoted && (names[0].is_generic()
                || matches!(family.name.to_ascii_lowercase().as_str(), "-apple-system" | "blinkmacsystemfont"))));
        values.push(if bare { family.name } else {
            format!("\"{}\"", crate::dom::computed_style::serialize_css_string(&family.name))
        });
    }
    Some(values.join(", "))
}

/// Decode a checked CSS family list, preserving commas and escaped characters.
pub fn split_font_families(raw: &str) -> Vec<String> {
    parse_font_families(raw).unwrap_or_default().into_iter().map(|family| family.name).collect()
}

#[cfg(test)]
mod family_grammar_tests {
    #[test]
    fn font_family_multiword_keyword_components_keep_the_complete_stack() {
        for name in ["Droid Serif", "Roboto Slab", "Arial serif", "Droid serif sans-serif", "Droid initial",
            "initial Droid", "default Droid"] {
            let value = format!("-apple-system, BlinkMacSystemFont, {name}, system-ui, Arial, sans-serif");
            for property in ["font-family", "font"] {
                let source = if property == "font" { format!("18px {value}") } else { value.clone() };
                assert!(super::super::parser::supports_declaration_matches(property, &source), "{property}: {source}");
                let mut style = crate::types::ComputedStyle::default();
                super::super::apply_property(&mut style, property, &source);
                let names = super::split_font_families(&style.font.font_family);
                assert_eq!(names, ["-apple-system", "BlinkMacSystemFont", name, "system-ui", "Arial", "sans-serif"]);
            }
        }
        for value in ["serif serif", "cursive serif", "serif Droid", "Droid, inherit", "Droid, default"] {
            assert!(super::parse_font_families(value).is_none(), "{value}");
            assert!(!super::super::parser::supports_declaration_matches("font-family", value), "{value}");
        }
    }

    #[test]
    fn script_generic_families_parse_and_preserve_function_identity() {
        for (source, expected) in [
            ("generic(fangsong)", "generic(fangsong)"),
            (r"GENERIC(\6b ai)", "generic(kai)"),
            ("generic(/**/KHMER-MUL/**/)", "generic(khmer-mul)"),
            (r"\67 eneric(nastaliq)", "generic(nastaliq)"),
        ] {
            let parsed = super::parse_font_families(source).unwrap();
            assert_eq!(parsed.len(), 1);
            assert!(parsed[0].is_generic());
            assert!(parsed[0].script_generic.is_some());
            assert_eq!(super::normalize_font_families(source).as_deref(), Some(expected));
            for property in ["font-family", "font"] {
                let source = if property == "font" { format!("20px {source}, monospace") }
                    else { format!("{source}, monospace") };
                assert!(super::super::parser::supports_declaration_matches(property, &source));
                let mut style = crate::types::ComputedStyle::default();
                super::super::apply_property(&mut style, property, &source);
                assert_eq!(style.font.font_family, format!("{expected}, monospace"));
            }
        }
        let parsed = super::parse_font_families("\"generic(kai)\", generic(kai), serif").unwrap();
        assert!(!parsed[0].is_generic());
        assert!(parsed[0].script_generic.is_none());
        assert!(parsed[1].is_generic());
        assert_eq!(super::normalize_font_families("\"generic(kai)\", generic(kai), serif").unwrap(),
            "\"generic(kai)\", generic(kai), serif");
    }

    #[test]
    fn script_generic_invalid_arguments_do_not_replace_a_family_stack() {
        for source in ["generic()", "generic(serif)", "generic(unknown)",
            "generic('kai')", "generic(kai nastaliq)", "generic(kai,nastaliq)",
            "generic(kai) serif", "generic(kai", "generic(kai))", "generic (kai)",
            "generic(generic(kai))", "generic(kai),", "generic(kai)junk"] {
            assert!(super::parse_font_families(source).is_none(), "{source}");
            assert!(!super::super::parser::supports_declaration_matches("font-family", source), "{source}");
            let mut style = crate::types::ComputedStyle::default();
            super::super::apply_property(&mut style, "font-family", "monospace");
            super::super::apply_property(&mut style, "font-family", source);
            assert_eq!(style.font.font_family, "monospace", "{source}");
        }
    }

    #[test]
    fn font_shorthand_rejects_invalid_declarations_without_partial_resets() {
        for value in ["", "italic", "italic 16px", "garbage 16px serif",
            "italic italic 16px serif", "bold lighter 16px serif",
            "small-caps small-caps 16px serif", "condensed expanded 16px serif",
            "normal normal normal normal normal 16px serif", "16px/ serif",
            "16px/-1 serif", "16px/auto serif", "16px/NaN serif",
            "16px/1/2 serif", "16px serif,", "16px serif,,monospace",
            "90% 16px serif", "oblique 91deg 16px serif", "16px 'bad\nstring'"] {
            let mut style = crate::types::ComputedStyle::default();
            super::super::apply_property(&mut style, "font", "italic small-caps bold condensed 22px/2 monospace");
            super::super::apply_property(&mut style, "font-feature-settings", "'kern' off");
            let before = format!("{style:?}");
            super::super::apply_property(&mut style, "font", value);
            assert_eq!(format!("{style:?}"), before, "{value}");
            assert!(!super::super::parser::supports_declaration_matches("font", value), "{value}");
        }
    }

    #[test]
    fn font_shorthand_uses_component_tokens_and_checked_line_height() {
        for value in [
            r#"italic/**/small-caps 650 condensed calc(10px + 6px)/calc(1 + .5) "A,B", serif"#,
            r#"condensed 650 small-caps italic calc(10px + 6px) / calc(1 + .5) A\,B, serif"#,
        ] {
            let mut style = crate::types::ComputedStyle::default();
            super::super::apply_property(&mut style, "font", value);
            assert!(super::super::parser::supports_declaration_matches("font", value));
            assert_eq!(style.font.font_style, crate::types::FontStyle::Italic);
            assert!(style.font.small_caps);
            assert_eq!(style.font.font_weight, crate::types::FontWeight::Value(650));
            assert_eq!(style.font.font_stretch, 75.0);
            assert_eq!(style.font.font_size.resolve_vp(16.0, 100.0, 16.0, 100.0, 100.0), 16.0);
            assert_eq!(style.font.line_height, crate::types::CssLength::Em(1.5));
            assert_eq!(super::split_font_families(&style.font.font_family), ["A,B", "serif"]);
        }
        let mut style = crate::types::ComputedStyle::default();
        super::super::apply_property(&mut style, "line-height", "2");
        for value in ["-1", "-2px", "auto", "NaN", "infinity", "normal garbage"] {
            super::super::apply_property(&mut style, "line-height", value);
            assert_eq!(style.font.line_height, crate::types::CssLength::Em(2.0), "{value}");
            assert!(!super::super::parser::supports_declaration_matches("line-height", value));
        }
    }

    use super::*;

    #[test]
    fn rendering_family_lists_share_storage_with_bounded_cache_growth() {
        let first = font_families_for_render(r#""A,B", monospace"#);
        let second = font_families_for_render(r#""A,B", monospace"#);
        assert!(std::sync::Arc::ptr_eq(&first, &second));
        for i in 0..MAX_PARSED_FAMILY_CACHE_ENTRIES * 2 {
            font_families_for_render(&format!("Family{i}, serif"));
        }
        PARSED_FAMILIES.with(|cache| {
            let cache = cache.borrow();
            assert!(cache.lists.len() <= MAX_PARSED_FAMILY_CACHE_ENTRIES);
            assert!(cache.bytes <= MAX_PARSED_FAMILY_CACHE_BYTES);
            assert!(cache.front.len() <= MAX_PARSED_FAMILY_FRONT_ENTRIES);
        });
    }

    #[test]
    fn rendering_family_front_cache_rechecks_reused_string_storage() {
        let mut raw = String::from("serif     ");
        assert_eq!(font_families_for_render(&raw)[0].name, "serif");
        raw.replace_range(.., "monospace ");
        assert_eq!(font_families_for_render(&raw)[0].name, "monospace");
    }

    #[test]
    fn family_lists_decode_css_tokens_and_preserve_named_identity() {
        for (raw, expected) in [
            (r#""A,B", monospace"#, vec!["A,B", "monospace"]),
            (r#"A\,B, monospace"#, vec!["A,B", "monospace"]),
            ("Times/**/New Roman, serif", vec!["Times New Roman", "serif"]),
            (r#"'Quote\' Name', 'Back\\Slash'"#, vec!["Quote' Name", "Back\\Slash"]),
            (r#"\31 st Family, sans-serif"#, vec!["1st Family", "sans-serif"]),
            (r#""", serif"#, vec!["", "serif"]),
        ] {
            assert_eq!(split_font_families(raw), expected, "{raw}");
            let normalized = normalize_font_families(raw).unwrap();
            assert_eq!(split_font_families(&normalized), expected, "{normalized}");
            assert!(crate::css::parser::supports_declaration_matches("font-family", raw), "{raw}");
        }
        assert_eq!(normalize_font_families(r#""serif", monospace"#).unwrap(), r#""serif", monospace"#);
        assert_eq!(normalize_font_families("Times New Roman, serif").unwrap(), "Times New Roman, serif");
        let families = parse_font_families(r#""serif", serif"#).unwrap();
        assert!(!families[0].is_generic());
        assert!(families[1].is_generic());
    }

    #[test]
    fn invalid_family_lists_do_not_replace_the_previous_font() {
        let mut style = ComputedStyle::default();
        crate::css::apply_property(&mut style, "font-family", "monospace");
        for raw in ["", "Arial,", ",Arial", "Arial,,serif", "Arial !important",
            "Red/Black, serif", "\"Lucida\" Grande, serif", "Hawaii 5-0",
            "serif Arial", "initial, serif", "default", "Arial; serif", "'bad\nstring'"] {
            assert!(parse_font_families(raw).is_none(), "{raw}");
            assert!(!crate::css::parser::supports_declaration_matches("font-family", raw), "{raw}");
            crate::css::apply_property(&mut style, "font-family", raw);
            assert_eq!(style.font.font_family, "monospace", "{raw}");
        }
    }

    #[test]
    fn font_family_and_shorthand_recover_string_tokens_at_eof() {
        for (property, source, expected) in [
            ("font-family", "'unclosed", "unclosed"),
            ("font", "16px 'unterminated", "unterminated"),
        ] {
            assert!(crate::css::parser::supports_declaration_matches(property, source));
            let mut style = ComputedStyle::default();
            crate::css::apply_property(&mut style, property, source);
            assert_eq!(style.font.font_family, expected);
            if property == "font" { assert_eq!(style.font.font_size, crate::types::CssLength::Px(16.0)); }
        }
    }

    #[test]
    fn escaped_and_quoted_families_survive_compiled_inline_and_variable_cascade() {
        let mut renderer = crate::Renderer::new();
        let doc = renderer.load_html_vp(r#"<!doctype html><style>#compiled{font-family:"A,B",monospace}#variable{--family:A\,B,monospace;font-family:var(--family)}</style><p id='compiled'>Compiled</p><p id='inline' style='font-family:"A,B",monospace'>Inline</p><p id='variable'>Variable</p><p id='shorthand' style='font:20px "A,B",monospace'>Shorthand</p>"#, 400.0, 200.0);
        for id in ["compiled", "inline", "variable", "shorthand"] {
            let node = doc.get_element_by_id(id).unwrap();
            assert_eq!(split_font_families(&doc.get_computed_style(node).unwrap().font.font_family),
                ["A,B", "monospace"], "{id}");
        }
    }

    #[test]
    fn comma_named_font_demand_loads_the_face_and_preserves_cssom_identity() {
        use base64::Engine;
        let font = base64::engine::general_purpose::STANDARD.encode(
            include_bytes!("../tests/fixtures/fonts/bootstrap-icons-1.11.3.woff2"));
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html(&format!(r#"<!doctype html><style>
            @font-face{{font-family:"A,B";src:url(data:font/woff2;base64,{font});}}
            #q{{font-family:"A,B",monospace;font-size:32px}}
            #named{{font-family:"serif",monospace}}
            </style><div id='q'>&#xf101;&#xf102;&#xf103;</div><div id='named'>Named</div>"#), 400.0);
        crate::tests::harness::finish_pending_document_fonts(&mut renderer, &mut doc, 400.0);
        assert!(renderer.font_system.db().faces().any(|face|
            face.families.iter().any(|(name, _)| name == "A,B")),
            "a quoted comma name must enter the asynchronous font demand queue");
        let named = doc.get_element_by_id("named").unwrap();
        assert_eq!(doc.computed_style_property_current(named, "font-family"),
            r#""serif", monospace"#);
    }
}

/// Map CSS system-font keywords to a generic CSS family name.
/// Returns `None` for regular named fonts that should be kept as-is.
pub fn resolve_system_font_keyword(name: &str) -> Option<&'static str> {
    match name {
        "system-ui" | "-apple-system" | "BlinkMacSystemFont" | "ui-sans-serif" | "ui-rounded" => {
            Some("sans-serif")
        }
        "ui-serif" => Some("serif"),
        "ui-monospace" => Some("monospace"),
        _ => None,
    }
}

// CSS Fonts 4 absolute weight and slope ranges.
pub(crate) const MIN_FONT_WEIGHT: f32 = 1.0;
pub(crate) const MAX_FONT_WEIGHT: f32 = 1000.0;
pub(crate) const MAX_FONT_OBLIQUE_ANGLE_DEG: f32 = 90.0;

// CSS Fonts relative weights use the inherited computed value, not the
// matched face or a font-variation-settings override.
pub(crate) fn relative_bolder(base: FontWeight) -> FontWeight {
    match base.value() {
        0..=349 => FontWeight::Value(400),
        350..=549 => FontWeight::Value(700),
        550..=899 => FontWeight::Value(900),
        _ => base,
    }
}

pub(crate) fn relative_lighter(base: FontWeight) -> FontWeight {
    match base.value() {
        0..=99 => base,
        100..=549 => FontWeight::Value(100),
        550..=749 => FontWeight::Value(400),
        _ => FontWeight::Value(700),
    }
}

pub(crate) fn font_keyword(value: &str) -> Option<String> {
    super::syntax::keyword_token(value).map(|name| name.to_ascii_lowercase())
}

pub(crate) fn parse_absolute_font_weight_number(value: &str) -> Option<f32> {
    match font_keyword(value).as_deref() {
        Some("normal") => return Some(FontWeight::Normal.value() as f32),
        Some("bold") => return Some(FontWeight::Bold.value() as f32),
        _ => {}
    }
    let number = super::calc::parse_css_number(value)?;
    if super::calc::is_math_function(value.trim()) {
        Some(number.clamp(MIN_FONT_WEIGHT, MAX_FONT_WEIGHT))
    } else {
        (MIN_FONT_WEIGHT..=MAX_FONT_WEIGHT)
            .contains(&number)
            .then_some(number)
    }
}

pub(crate) fn parse_absolute_font_weight(value: &str) -> Option<FontWeight> {
    match font_keyword(value).as_deref() {
        Some("normal") => Some(FontWeight::Normal),
        Some("bold") => Some(FontWeight::Bold),
        _ => parse_absolute_font_weight_number(value)
            .map(|number| FontWeight::Value(number.round() as u16)),
    }
}

pub(crate) fn parse_font_width(value: &str) -> Option<f32> {
    // Keyword percentages are specified by CSS Fonts, not inferred from font data.
    let keyword = match font_keyword(value).as_deref() {
        Some("ultra-condensed") => Some(50.0),
        Some("extra-condensed") => Some(62.5),
        Some("condensed") => Some(75.0),
        Some("semi-condensed") => Some(87.5),
        Some("normal") => Some(100.0),
        Some("semi-expanded") => Some(112.5),
        Some("expanded") => Some(125.0),
        Some("extra-expanded") => Some(150.0),
        Some("ultra-expanded") => Some(200.0),
        _ => None,
    };
    keyword.or_else(|| parse_nonnegative_font_percentage(value))
}

pub(crate) fn parse_nonnegative_font_percentage(value: &str) -> Option<f32> {
    let number = super::calc::parse_css_percentage(value)?;
    if super::calc::is_math_function(value.trim()) {
        Some(number.max(0.0))
    } else {
        (number >= 0.0).then_some(number)
    }
}

/// Parse a CSS `font-variation-settings` value into a list of `(axis-tag, value)` pairs.
/// Accepts `normal` (returns empty) or `"wght" 700, "wdth" 75`.
pub fn parse_variation_settings(v: &str) -> Vec<(String, f32)> {
    parse_variation_settings_checked(v).unwrap_or_default()
}

/// Parse a CSS `font-feature-settings` value into `(feature-tag, value)` pairs.
/// Accepts `normal` (empty), `"kern"` (= 1), `"liga" on`, `"liga" off`, `"calt" 2`.
pub fn parse_feature_settings(v: &str) -> Vec<(String, u32)> {
    parse_feature_settings_checked(v).unwrap_or_default()
}

fn settings_keyword(value: &str, keyword: &str) -> bool {
    let value = value.trim();
    super::syntax::name_token(value).is_some_and(|(name, end, function)| {
        !function && end == value.len() && name.eq_ignore_ascii_case(keyword)
    })
}

fn settings_tag(entry: &str) -> Option<(String, &str)> {
    let (tag, rest) = super::apply::consume_css_string(entry.trim())?;
    (tag.len() == 4 && tag.bytes().all(|byte| (0x20..=0x7e).contains(&byte)))
        .then_some((tag, rest.trim()))
}

pub(crate) fn parse_variation_settings_checked(value: &str) -> Option<Vec<(String, f32)>> {
    if settings_keyword(value, "normal") {
        return Some(Vec::new());
    }
    super::value_parse::split_top_level_commas(value)
        .into_iter()
        .map(|entry| {
            let (tag, rest) = settings_tag(entry)?;
            Some((tag, super::calc::parse_css_number(rest)?))
        })
        .collect()
}

pub(crate) fn parse_feature_settings_checked(value: &str) -> Option<Vec<(String, u32)>> {
    if settings_keyword(value, "normal") {
        return Some(Vec::new());
    }
    super::value_parse::split_top_level_commas(value)
        .into_iter()
        .map(|entry| {
            let (tag, rest) = settings_tag(entry)?;
            let number = if rest.is_empty() || settings_keyword(rest, "on") {
                1
            } else if settings_keyword(rest, "off") {
                0
            } else if let Ok(integer) = rest.parse::<u32>() {
                integer
            } else {
                // Calculations clamp to the descriptor's nonnegative range.
                let integer = super::calc::parse_css_integer(rest)?;
                if rest.parse::<i32>().is_ok() {
                    return None;
                }
                integer.max(0) as u32
            };
            Some((tag, number))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_weight_and_width_share_checked_application_and_supports() {
        use super::super::properties::PropertyId;
        use crate::types::CssValue;
        let weight = super::super::rule::pre_parse_value(PropertyId::FontWeight, "calc(400 + 150)");
        assert!(matches!(
            weight,
            CssValue::FontWeight(FontWeight::Value(550))
        ));
        let width = super::super::rule::pre_parse_value(PropertyId::FontStretch, "calc(80% + 15%)");
        assert!(matches!(width, CssValue::Number(number) if number == 95.0));
        let mut style = ComputedStyle::default();
        super::super::apply_css_value(&mut style, PropertyId::FontWeight, &weight);
        super::super::apply_css_value(&mut style, PropertyId::FontStretch, &width);
        super::super::apply_property(&mut style, "font-weight", "1001");
        super::super::apply_property(&mut style, "font-width", "-10%");
        assert_eq!(style.font.font_weight.value(), 550);
        assert_eq!(style.font.font_stretch, 95.0);
        super::super::apply_property(&mut style, "font-style", "italic");
        super::super::apply_property(&mut style, "font-style", "oblique 100deg");
        assert_eq!(style.font.font_style, FontStyle::Italic);
        for condition in [
            "(font-width: calc(80% + 15%))",
            "(font-weight: calc(400 + 150))",
            r"(font-style: o\62 lique 20deg)",
        ] {
            assert!(
                super::super::parser::supports_condition_matches(condition),
                "{condition}"
            );
        }
        for condition in [
            "(font-width: -10%)",
            "(font-weight: 1001)",
            "(font-style: oblique 100deg)",
        ] {
            assert!(
                !super::super::parser::supports_condition_matches(condition),
                "{condition}"
            );
        }
    }

    #[test]
    fn invalid_font_settings_preserve_previous_property_and_descriptor_values() {
        let mut style = ComputedStyle::default();
        super::super::apply_property(&mut style, "font-feature-settings", r#""kern" 0"#);
        super::super::apply_property(&mut style, "font-feature-settings", r#""kern" garbage"#);
        assert_eq!(style.rare().font_feature_settings, vec![("kern".into(), 0)]);
        super::super::apply_property(&mut style, "font-variation-settings", r#""wdth" 80"#);
        super::super::apply_property(
            &mut style,
            "font-variation-settings",
            r#""wdth" 80, invalid"#,
        );
        assert_eq!(
            style.rare().font_variation_settings,
            vec![("wdth".into(), 80.0)]
        );

        let mut faces = Vec::new();
        super::super::extract_font_faces(
            r#"@font-face {
            font-family: Test; src: url(test.woff2);
            font-feature-settings: "kern" 0;
            font-feature-settings: "kern" invalid;
            font-variation-settings: "wdth" 80;
            font-variation-settings: "abc" 20;
        }"#,
            &mut faces,
        );
        assert_eq!(faces.len(), 1);
        assert_eq!(faces[0].feature_settings.as_deref(), Some(r#""kern" 0"#));
        assert_eq!(faces[0].variation_settings.as_deref(), Some(r#""wdth" 80"#));
    }

    #[test]
    fn font_settings_validate_complete_lists_and_decoded_tags() {
        assert_eq!(
            parse_feature_settings_checked(r#""\6b ern" OFF, "liga" calc(1 + 1)"#),
            Some(vec![("kern".into(), 0), ("liga".into(), 2)])
        );
        assert_eq!(
            parse_variation_settings_checked(r#""wght" calc(400 + 50), "wdth" min(80, 90)"#),
            Some(vec![("wght".into(), 450.0), ("wdth".into(), 80.0)])
        );
        assert_eq!(parse_feature_settings_checked(r"n\6f rmal"), Some(vec![]));
        for value in [
            r#""kern" nonsense"#,
            r#""kern" -1"#,
            r#""kern" 1.5"#,
            r#""abc" 1"#,
            r#""éabc" 1"#,
            r#""kern" 1,"#,
            r#""kern" 1, invalid"#,
        ] {
            assert!(parse_feature_settings_checked(value).is_none(), "{value}");
        }
        for value in [
            r#""wght" NaN"#,
            r#""wght" 1px"#,
            r#""wght" 1,"#,
            r#""abc" 1"#,
            r#""wght" 1, bad"#,
        ] {
            assert!(parse_variation_settings_checked(value).is_none(), "{value}");
        }
    }
}

/// Whether the family list is exactly the generic `monospace`: browsers then
/// use the fixed-pitch default size (`monospace, monospace` opts out).
pub(crate) fn is_bare_monospace(families: &str) -> bool {
    families.trim().eq_ignore_ascii_case("monospace")
}
