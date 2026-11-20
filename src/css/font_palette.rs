//! `font-palette` and `@font-palette-values` (css-fonts-4 §9.1–§9.2).
//!
//! The property picks a CPAL palette for color (COLR) glyphs: `normal` is
//! the font's default palette 0, `light`/`dark` the first palette the font
//! marks usable on a light/dark background (else palette 0), and a
//! `<dashed-ident>` names an `@font-palette-values` rule. A rule applies to
//! the faces of the families it lists (ASCII case-insensitive); for one name
//! and family the last rule wins. Its `base-palette` selects the starting
//! palette (an index past the font's palettes uses palette 0) and
//! `override-colors` replaces entries (indices past the palette are ignored).
//! The choice travels to glyph rasterization as a private feature marker
//! (`fonts::feature_selection::PALETTE_MARKER`) and is resolved per used face
//! (`fonts::family_selection::face_palette`).

use std::sync::Arc;

/// The computed `font-palette`: `normal`, `light`, `dark` (lowercased) or the
/// `<dashed-ident>` as written. `None` when invalid.
pub(crate) fn parse_font_palette(value: &str) -> Option<String> {
    let [token] = super::syntax::split_component_tokens(value)[..] else { return None; };
    let lower = token.to_ascii_lowercase();
    if matches!(lower.as_str(), "normal" | "light" | "dark") { return Some(lower); }
    is_dashed_ident(token).then(|| token.to_string())
}

fn is_dashed_ident(token: &str) -> bool {
    token.starts_with("--") && !token.chars().any(char::is_whitespace)
        && (token.contains('\\') || !token.chars().any(|ch| "(),;{}\"':".contains(ch)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BasePalette {
    Light,
    Dark,
    Index(u32),
}

impl BasePalette {
    fn parse(value: &str) -> Option<Self> {
        let [token] = super::syntax::split_component_tokens(value)[..] else { return None; };
        match token.to_ascii_lowercase().as_str() {
            "light" => return Some(Self::Light),
            "dark" => return Some(Self::Dark),
            _ => {}
        }
        parse_index(token).map(Self::Index)
    }

    fn css_text(self) -> String {
        match self {
            Self::Light => "light".into(),
            Self::Dark => "dark".into(),
            Self::Index(index) => index.to_string(),
        }
    }
}

/// `<integer [0,∞]>`; large values saturate. `calc()` and other math
/// functions resolve as in other descriptors (font-relative units against
/// the initial font) and clamp into the range; a negative literal is invalid
/// (WPT `font-palette-23b`: `calc(2 + sign(100em - 1px))` is 3).
fn parse_index(token: &str) -> Option<u32> {
    if super::calc::is_math_function(token.trim()) {
        return super::calc::parse_descriptor_integer(token).map(|value| value.max(0) as u32);
    }
    let digits = token.strip_prefix('+').unwrap_or(token);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) { return None; }
    Some(digits.parse::<u64>().map_or(u32::MAX, |value| value.min(u64::from(u32::MAX)) as u32))
}

#[derive(Clone, Debug, PartialEq)]
pub struct FontPaletteValuesRule {
    /// The `<dashed-ident>` prelude, as written.
    pub name: String,
    /// Family names as declared, unquoted; empty when the descriptor is absent.
    pub families: Vec<String>,
    /// The `font-family` descriptor's value as declared, for serialization.
    family_text: String,
    pub base_palette: Option<BasePalette>,
    /// `(entry, RGBA)` in declaration order; a later entry for the same index wins.
    pub override_colors: Vec<(u32, [u8; 4])>,
    /// The cascade layer the rule sits in (`""` when unlayered).
    pub layer: String,
    /// The `@media` blocks and link media around the rule.
    pub media_condition: super::media_query::MediaConditions,
}

/// Parse a rule from its prelude and block contents. An invalid prelude
/// drops the rule; an invalid descriptor drops alone, and the last valid
/// declaration of each descriptor wins.
pub(crate) fn parse_font_palette_values(prelude: &str, body: &str) -> Option<FontPaletteValuesRule> {
    let [name] = super::syntax::split_component_tokens(prelude)[..] else { return None; };
    if !is_dashed_ident(name) { return None; }
    let mut rule = FontPaletteValuesRule {
        name: name.to_string(), families: Vec::new(), family_text: String::new(), base_palette: None,
        override_colors: Vec::new(), layer: String::new(),
        media_condition: super::media_query::MediaConditions::default(),
    };
    for declaration in super::parser::split_declarations(body) {
        let Some((descriptor, value)) = declaration.split_once(':') else { continue; };
        let value = value.trim();
        match descriptor.trim().to_ascii_lowercase().as_str() {
            "font-family" => {
                let Some(families) = super::font::parse_font_families(value) else { continue; };
                // An empty string is a family name (WPT `font-palette-values-invalid` #13).
                if families.is_empty() || families.iter().any(|family| family.is_generic()
                    || family.script_generic.is_some()) { continue; }
                rule.families = families.into_iter().map(|family| family.name).collect();
                rule.family_text = crate::dom::computed_style::serialize_font_family_list(value);
            }
            "base-palette" => if let Some(base) = BasePalette::parse(value) { rule.base_palette = Some(base); },
            "override-colors" => if let Some(colors) = parse_override_colors(value) { rule.override_colors = colors; },
            _ => {}
        }
    }
    Some(rule)
}

/// `[ <integer [0,∞]> <absolute-color-base> ]#`: no `currentcolor`, system
/// colors or `light-dark()`, which depend on the element.
fn parse_override_colors(value: &str) -> Option<Vec<(u32, [u8; 4])>> {
    let mut colors = Vec::new();
    for item in super::value_parse::split_top_level_commas(value) {
        let [index, color] = super::syntax::split_component_tokens(item.trim())[..] else { return None; };
        let index = parse_index(index)?;
        let lower = color.to_ascii_lowercase();
        if lower.contains("currentcolor") || lower.contains("light-dark(")
            || lower.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-'))
                .any(|word| super::value_parse::system_color_index(word).is_some()) {
            return None;
        }
        let color = super::value_parse::parse_color(color)?;
        colors.push((index, [color.r, color.g, color.b, color.a]));
    }
    (!colors.is_empty()).then_some(colors)
}

fn serialize_rgba([r, g, b, a]: [u8; 4]) -> String {
    if a == 255 { format!("rgb({r}, {g}, {b})") }
    else { format!("rgba({r}, {g}, {b}, {})", (f32::from(a) / 255.0 * 100.0).round() / 100.0) }
}

impl FontPaletteValuesRule {
    /// `CSSFontPaletteValuesRule.fontFamily`.
    pub fn font_family_text(&self) -> &str { &self.family_text }

    /// `CSSFontPaletteValuesRule.basePalette`.
    pub fn base_palette_text(&self) -> String {
        self.base_palette.map(BasePalette::css_text).unwrap_or_default()
    }

    /// `CSSFontPaletteValuesRule.overrideColors`.
    pub fn override_colors_text(&self) -> String {
        self.override_colors.iter().map(|&(index, color)| format!("{index} {}", serialize_rgba(color)))
            .collect::<Vec<_>>().join(", ")
    }

    pub fn css_text(&self) -> String {
        let mut text = format!("@font-palette-values {} {{ ", self.name);
        if !self.family_text.is_empty() { text += &format!("font-family: {}; ", self.family_text); }
        if self.base_palette.is_some() { text += &format!("base-palette: {}; ", self.base_palette_text()); }
        if !self.override_colors.is_empty() {
            text += &format!("override-colors: {}; ", self.override_colors_text());
        }
        text + "}"
    }
}

/// One resolved definition: a palette name for one (lowercased) family.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaletteDefinition {
    pub base: Option<BasePalette>,
    pub overrides: Vec<(u32, [u8; 4])>,
}

/// The document's palette definitions, keyed by name and lowercased family.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FontPaletteTable {
    entries: Vec<(String, String, Arc<PaletteDefinition>)>,
}

impl FontPaletteTable {
    /// Rules in cascade order (later wins); `None` when there are none.
    pub(crate) fn from_rules(rules: &[FontPaletteValuesRule]) -> Option<Arc<Self>> {
        let mut table = Self::default();
        for rule in rules {
            let definition = Arc::new(PaletteDefinition { base: rule.base_palette,
                overrides: rule.override_colors.clone() });
            for family in &rule.families {
                let family = family.to_ascii_lowercase();
                table.entries.retain(|(name, known, _)| !(*name == rule.name && *known == family));
                table.entries.push((rule.name.clone(), family, definition.clone()));
            }
        }
        (!table.entries.is_empty()).then(|| Arc::new(table))
    }

    /// The definition `name` gives `family`, if any.
    pub(crate) fn lookup(&self, name: &str, family: &str) -> Option<&Arc<PaletteDefinition>> {
        self.entries.iter().rev().find(|(known_name, known_family, _)|
            known_name == name && known_family.eq_ignore_ascii_case(family)).map(|(_, _, definition)| definition)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_palette_property_grammar() {
        for (value, expected) in [("normal", Some("normal")), ("LIGHT", Some("light")), ("dark", Some("dark")),
            ("--pitchfork", Some("--pitchfork")), ("--", Some("--")), ("none", None), ("A", None),
            ("normal none", None), ("none, light", None)] {
            assert_eq!(parse_font_palette(value).as_deref(), expected, "{value}");
        }
    }

    #[test]
    fn font_palette_values_descriptors_keep_the_last_valid_declaration() {
        let rule = parse_font_palette_values("--C", "font-family: foo; font-family: bar; base-palette: 1; \
            base-palette: \"baz\"; base-palette: 2; override-colors: \"a\" #123; override-colors: 3 #123; \
            override-colors: \"b\" #123;").unwrap();
        assert_eq!(rule.families, ["bar"]);
        assert_eq!(rule.base_palette_text(), "2");
        assert_eq!(rule.override_colors_text(), "3 rgb(17, 34, 51)");
        assert_eq!(rule.css_text(),
            "@font-palette-values --C { font-family: bar; base-palette: 2; override-colors: 3 rgb(17, 34, 51); }");
        let invalid = parse_font_palette_values("--A", "font-family: a, serif; base-palette: 1 2; \
            override-colors: 0 currentcolor; override-colors: 0 canvas;").unwrap();
        assert!(invalid.families.is_empty() && invalid.base_palette.is_none() && invalid.override_colors.is_empty());
        assert!(parse_font_palette_values("A", "").is_none());
        assert!(parse_font_palette_values("--A --B", "").is_none());
        let calc = parse_font_palette_values("--M", "override-colors: calc(99999) #FF0000, \
            calc(2 + sign(100em - 1px)) #FF00FF; base-palette: calc(1 + 1)").unwrap();
        assert_eq!(calc.override_colors, [(99999, [255, 0, 0, 255]), (3, [255, 0, 255, 255])]);
        assert_eq!(calc.base_palette, Some(BasePalette::Index(2)));
        let light = parse_font_palette_values("--L", "base-palette: light; override-colors: 0 green, 7 #00FF00").unwrap();
        assert_eq!(light.base_palette, Some(BasePalette::Light));
        assert_eq!(light.override_colors, [(0, [0, 128, 0, 255]), (7, [0, 255, 0, 255])]);
    }

    #[test]
    fn palette_table_matches_name_and_family_with_the_last_rule_winning() {
        let first = parse_font_palette_values("--P", "font-family: Foo, Bar; base-palette: 1").unwrap();
        let second = parse_font_palette_values("--P", "font-family: foo; base-palette: 2").unwrap();
        let table = FontPaletteTable::from_rules(&[first, second]).unwrap();
        assert_eq!(table.lookup("--P", "FOO").unwrap().base, Some(BasePalette::Index(2)));
        assert_eq!(table.lookup("--P", "bar").unwrap().base, Some(BasePalette::Index(1)));
        assert!(table.lookup("--p", "foo").is_none(), "names are case-sensitive");
        assert!(table.lookup("--P", "baz").is_none());
    }
}
