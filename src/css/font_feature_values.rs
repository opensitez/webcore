//! `@font-feature-values` (css-fonts-4 §6.9) and the font-specific
//! `font-variant-alternates` functions that look names up in it (§6.8).
//!
//! A rule maps (family, block type, name) tuples to integer lists. Families
//! match ASCII case-insensitively and names are case-sensitive. The last
//! definition of a tuple wins, and rules for the same family merge. The
//! lookup happens per used font family at shaping, so names defined for a
//! family do not apply to its fallback faces.

use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FeatureValueType {
    Stylistic,
    HistoricalForms,
    Styleset,
    CharacterVariant,
    Swash,
    Ornaments,
    Annotation,
}

impl FeatureValueType {
    fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "stylistic" => Self::Stylistic,
            "historical-forms" => Self::HistoricalForms,
            "styleset" => Self::Styleset,
            "character-variant" => Self::CharacterVariant,
            "swash" => Self::Swash,
            "ornaments" => Self::Ornaments,
            "annotation" => Self::Annotation,
            _ => return None,
        })
    }

    pub fn css_name(self) -> &'static str {
        match self {
            Self::Stylistic => "stylistic",
            Self::HistoricalForms => "historical-forms",
            Self::Styleset => "styleset",
            Self::CharacterVariant => "character-variant",
            Self::Swash => "swash",
            Self::Ornaments => "ornaments",
            Self::Annotation => "annotation",
        }
    }

    /// Whether `values` matches this block's declaration grammar.
    pub(crate) fn accepts(self, values: &[u32]) -> bool {
        match self {
            Self::Styleset => !values.is_empty(),
            // The 99 limit applies when the value is used (WPT
            // test_font_feature_values_parsing: `blah: 111 13` is valid).
            Self::CharacterVariant => matches!(values.len(), 1 | 2),
            _ => values.len() == 1,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FontFeatureValuesRule {
    /// Family names as declared, unquoted.
    pub families: Vec<String>,
    /// Valid declarations in source order.
    pub values: Vec<(FeatureValueType, String, Vec<u32>)>,
    /// The cascade layer the rule sits in (`""` when unlayered): rules merge
    /// in layer order, then source order (WPT `font-variant-alternates-layers`).
    pub layer: String,
    /// The `@media` blocks and link/import media around the rule: it takes
    /// part only while they match the current viewport (css-conditional-3 §2).
    pub media_condition: super::media_query::MediaConditions,
}

/// Parse a rule from its prelude and block contents. An invalid family list
/// invalidates the rule; invalid blocks and declarations are dropped alone.
pub(crate) fn parse_font_feature_values(prelude: &str, body: &str) -> Option<FontFeatureValuesRule> {
    let families = super::font::parse_font_families(prelude)?;
    if families.iter().any(|family| family.is_generic() || family.script_generic.is_some()) {
        return None;
    }
    let mut rule = FontFeatureValuesRule {
        families: families.into_iter().map(|family| family.name).collect(),
        values: Vec::new(),
        layer: String::new(),
        media_condition: super::media_query::MediaConditions::default(),
    };
    let mut rest = body;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() { break; }
        let Some((end, delimiter)) = super::syntax::rule_prelude_end(rest) else { break; };
        if delimiter == b';' {
            // A descriptor (`font-display`) or a stray declaration.
            rest = &rest[end + 1..];
            continue;
        }
        let header = rest[..end].trim();
        let (block, after) = super::parser::consume_block(&rest[end..]);
        rest = after;
        let Some((name, consumed)) = super::syntax::at_keyword(header) else { continue; };
        if !header[consumed..].trim().is_empty() { continue; }
        let Some(kind) = FeatureValueType::parse(&name) else { continue; };
        for declaration in super::parser::split_declarations(block) {
            let Some((name, value)) = declaration.split_once(':') else { continue; };
            let Some(name) = super::syntax::keyword_token(name) else { continue; };
            let Some(values) = parse_indices(value) else { continue; };
            if kind.accepts(&values) {
                rule.values.push((kind, name.into_owned(), values));
            }
        }
    }
    Some(rule)
}

fn parse_indices(value: &str) -> Option<Vec<u32>> {
    let tokens = super::syntax::split_component_tokens(value);
    if tokens.is_empty() { return None; }
    tokens.into_iter().map(|token| {
        let digits = token.strip_prefix('+').unwrap_or(token);
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) { return None; }
        Some(digits.parse::<u64>().map_or(u32::MAX, |value| value.min(u64::from(u32::MAX)) as u32))
    }).collect()
}

/// The document's definitions, keyed by lowercased family name.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FeatureValueTable {
    families: Vec<(String, Vec<(FeatureValueType, String, Vec<u32>)>)>,
}

impl FeatureValueTable {
    pub(crate) fn from_rules(rules: &[FontFeatureValuesRule]) -> Option<Arc<Self>> {
        let mut table = Self::default();
        for rule in rules {
            for family in &rule.families {
                let key = family.to_ascii_lowercase();
                let index = table.families.iter().position(|(name, _)| *name == key).unwrap_or_else(|| {
                    table.families.push((key, Vec::new()));
                    table.families.len() - 1
                });
                table.families[index].1.extend(rule.values.iter().cloned());
            }
        }
        (!table.families.is_empty()).then(|| Arc::new(table))
    }

    fn lookup(&self, family: &str, kind: FeatureValueType, name: &str) -> Option<&[u32]> {
        let (_, values) = self.families.iter().find(|(key, _)| key.eq_ignore_ascii_case(family))?;
        values.iter().rev().find(|(value_kind, value_name, _)| *value_kind == kind && value_name == name)
            .map(|(_, _, values)| values.as_slice())
    }

    /// OpenType settings for a computed `font-variant-alternates` value when
    /// `family` is the used font family. Undefined names enable nothing.
    pub(crate) fn features(&self, family: &str, alternates: &str) -> Vec<([u8; 4], u32)> {
        let mut out: Vec<([u8; 4], u32)> = Vec::new();
        let mut set = |tag: [u8; 4], value: u32| {
            if let Some(entry) = out.iter_mut().find(|(existing, _)| *existing == tag) { entry.1 = value; }
            else { out.push((tag, value)); }
        };
        for token in super::syntax::split_component_tokens(alternates) {
            let Some((function, body_start, true)) = super::syntax::name_token(token) else { continue; };
            let Some(kind) = FeatureValueType::parse(&function) else { continue; };
            let Some((body, _)) = super::syntax::function_body(token, body_start) else { continue; };
            for argument in super::value_parse::split_top_level_commas(body) {
                let Some(name) = super::syntax::keyword_token(argument) else { continue; };
                let Some(values) = self.lookup(family, kind, &name) else { continue; };
                let numbered = |prefix: &[u8; 2], index: u32| (1..=99).contains(&index).then(|| {
                    [prefix[0], prefix[1], b'0' + (index / 10) as u8, b'0' + (index % 10) as u8]
                });
                match kind {
                    FeatureValueType::Stylistic => set(*b"salt", values[0]),
                    FeatureValueType::Swash => { set(*b"swsh", values[0]); set(*b"cswh", values[0]); }
                    FeatureValueType::Ornaments => set(*b"ornm", values[0]),
                    FeatureValueType::Annotation => set(*b"nalt", values[0]),
                    FeatureValueType::Styleset => for &index in values {
                        if let Some(tag) = numbered(b"ss", index) { set(tag, 1); }
                    },
                    FeatureValueType::CharacterVariant => if let Some(tag) = numbered(b"cv", values[0]) {
                        set(tag, values.get(1).copied().unwrap_or(1));
                    },
                    FeatureValueType::HistoricalForms => {}
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(css: &str) -> Arc<FeatureValueTable> {
        let rules: Vec<_> = super::super::parser::rule_blocks(css)
            .filter_map(|rule| parse_font_feature_values(rule.prelude, rule.body)).collect();
        FeatureValueTable::from_rules(&rules).unwrap()
    }

    #[test]
    fn invalid_declarations_and_blocks_are_dropped_alone() {
        // css-fonts-4 example "ex-invalid-ignored".
        let rule = parse_font_feature_values("Bongo", "
            @swash { ornate: 1; }
            annotation { boxed: 4; }
            @swash { double-loops: 1; flowing: -1; }
            @ornaments ;
            @styleset { double-W: 14; sharp-terminals: 16 1 }
            redrum").unwrap();
        let names: Vec<_> = rule.values.iter().map(|(kind, name, values)| (*kind, name.as_str(), values.clone())).collect();
        assert_eq!(names, vec![
            (FeatureValueType::Swash, "ornate", vec![1]),
            (FeatureValueType::Swash, "double-loops", vec![1]),
            (FeatureValueType::Styleset, "double-W", vec![14]),
            (FeatureValueType::Styleset, "sharp-terminals", vec![16, 1]),
        ]);
        assert!(parse_font_feature_values("serif", "@swash { a: 1 }").is_none());
        assert!(parse_font_feature_values("Foo, monospace", "@swash { a: 1 }").is_none());
        assert!(parse_font_feature_values("Foo,", "@swash { a: 1 }").is_none());
        let multi = parse_font_feature_values("\"A B\", C D", "@swash { swishy: 3 5; ok: 2 }").unwrap();
        assert_eq!(multi.families, ["A B", "C D"]);
        assert_eq!(multi.values.len(), 1);
    }

    /// WPT `font-variant-alternates-layers`: definitions merge in cascade
    /// layer order (later layers win, unlayered last), not source order.
    #[test]
    fn definitions_merge_in_cascade_layer_order() {
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add("@layer one, two, three;
            @layer three { @font-feature-values fwf { @styleset { foo: 1; bar: 1; } } }
            @layer one { @font-feature-values fwf { @styleset { foo: 2; bar: 2; baz: 2; } } }
            @layer two { @font-feature-values fwf { @styleset { baz: 3; } } }");
        assert_eq!(sheet.font_feature_values.iter().map(|rule| rule.layer.as_str()).collect::<Vec<_>>(),
            ["three", "one", "two"]);
        let ordered = sheet.font_feature_values_in_cascade_order();
        let table = FeatureValueTable::from_rules(&ordered).unwrap();
        assert_eq!(table.features("fwf", "styleset(foo, bar, baz)"), [(*b"ss01", 1), (*b"ss03", 1)]);
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add("@font-feature-values fwf { @styleset { foo: 4; } }
            @layer a { @font-feature-values fwf { @styleset { foo: 5; } } }");
        let table = FeatureValueTable::from_rules(&sheet.font_feature_values_in_cascade_order()).unwrap();
        assert_eq!(table.features("fwf", "styleset(foo)"), [(*b"ss04", 1)]);
    }

    /// css-conditional-3 §2: `@font-feature-values` inside `@media` (or a
    /// sheet with link media) applies only while the condition matches the
    /// current viewport; `@supports` is decided at parse time.
    #[test]
    fn media_conditions_around_font_feature_values_follow_the_viewport() {
        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add("@font-feature-values fwf { @styleset { foo: 1; } }
            @media (min-width: 500px) { @layer x { @font-feature-values fwf { @styleset { foo: 2; } } } }
            @media (max-width: 499px) { @media print { @font-feature-values fwf { @styleset { foo: 3; } } } }
            @supports (unknown-property: 1) { @font-feature-values fwf { @styleset { foo: 4; } } }");
        assert_eq!(sheet.font_feature_values.len(), 3, "@supports false drops its rule");
        let features = |sheet: &crate::css::Stylesheet| FeatureValueTable::from_rules(
            &sheet.font_feature_values_in_cascade_order()).unwrap().features("fwf", "styleset(foo)");
        sheet.set_layer_viewport(400.0, 300.0);
        assert_eq!(features(&sheet), [(*b"ss01", 1)], "narrow: only the unconditional rule");
        sheet.set_layer_viewport(600.0, 300.0);
        // The layered rule sorts before the unlayered one, which still wins.
        assert_eq!(sheet.font_feature_values_in_cascade_order().len(), 2);
        assert!(sheet.media_outcomes_changed((400.0, 300.0), (600.0, 300.0)));

        let mut sheet = crate::css::Stylesheet::default();
        sheet.parse_and_add_streamed_group("@font-feature-values fwf { @styleset { foo: 7; } }", "",
            &crate::css::media_query::MediaConditions::default().with_query("(min-width: 500px)"), &[]);
        sheet.set_layer_viewport(400.0, 300.0);
        assert!(sheet.font_feature_values_in_cascade_order().is_empty(), "link media does not match");
        sheet.set_layer_viewport(600.0, 300.0);
        assert_eq!(features(&sheet), [(*b"ss07", 1)]);
    }

    #[test]
    fn alternates_resolve_per_family_with_the_spec_feature_mapping() {
        let table = table("
            @font-feature-values Mars Serif { @styleset { alt-g: 1; curly-quotes: 3; code: 4 5; dumb: 125 } }
            @font-feature-values mars serif { @swash { swishy: 2 } @character-variant { zeta: 20 3; zeta-2: 20 2; gamma: 12 } }
            @font-feature-values Other { @stylistic { s: 2 } @ornaments { o: 1 } @annotation { n: 3 } }
            @font-feature-values Mars Serif { @styleset { code: 6 } }");
        let features = |family: &str, value: &str| table.features(family, value);
        assert_eq!(features("Mars Serif", "styleset(curly-quotes, code)"), [(*b"ss03", 1), (*b"ss06", 1)]);
        assert_eq!(features("MARS SERIF", "styleset(dumb, alt-g)"), [(*b"ss01", 1)]);
        assert_eq!(features("Mars Serif", "swash(swishy)"), [(*b"swsh", 2), (*b"cswh", 2)]);
        assert_eq!(features("Mars Serif", "character-variant(zeta, zeta-2)"), [(*b"cv20", 2)]);
        assert_eq!(features("Mars Serif", "character-variant(zeta-2, zeta, gamma)"), [(*b"cv20", 3), (*b"cv12", 1)]);
        assert_eq!(features("Other", "stylistic(s) ornaments(o) annotation(n)"),
            [(*b"salt", 2), (*b"ornm", 1), (*b"nalt", 3)]);
        // Names are case-sensitive and per family; undefined names do nothing.
        assert!(features("Mars Serif", "styleset(ALT-G)").is_empty());
        assert!(features("Other", "styleset(alt-g)").is_empty());
        assert!(features("Mars Serif", "historical-forms").is_empty());
    }
}
