use std::sync::Arc;

use cosmic_text::{FeatureTag, FontFeatures};

use crate::types::ComputedStyle;

#[cfg(test)]
#[path = "../tests/test_font_kerning.rs"]
mod font_kerning_tests;

#[derive(Clone, Copy)]
enum Feature {
    Liga, Clig, Dlig, Hlig, Calt,
    Lnum, Onum, Pnum, Tnum, Frac, Afrc, Ordn, Zero,
    Jp78, Jp83, Jp90, Jp04, Smpl, Trad, Fwid, Pwid, Ruby,
    Smcp, C2sc, Pcap, C2pc, Unic, Titl, Subs, Sups, Kern, Vkrn,
}

impl Feature {
    fn tag(self) -> &'static [u8; 4] {
        match self {
            Self::Liga => b"liga", Self::Clig => b"clig", Self::Dlig => b"dlig",
            Self::Hlig => b"hlig", Self::Calt => b"calt", Self::Lnum => b"lnum",
            Self::Onum => b"onum", Self::Pnum => b"pnum", Self::Tnum => b"tnum",
            Self::Frac => b"frac", Self::Afrc => b"afrc", Self::Ordn => b"ordn",
            Self::Zero => b"zero", Self::Jp78 => b"jp78", Self::Jp83 => b"jp83",
            Self::Jp90 => b"jp90", Self::Jp04 => b"jp04", Self::Smpl => b"smpl",
            Self::Trad => b"trad", Self::Fwid => b"fwid", Self::Pwid => b"pwid",
            Self::Ruby => b"ruby",
            Self::Smcp => b"smcp", Self::C2sc => b"c2sc", Self::Pcap => b"pcap",
            Self::C2pc => b"c2pc", Self::Unic => b"unic", Self::Titl => b"titl",
            Self::Subs => b"subs", Self::Sups => b"sups",
            Self::Kern => b"kern", Self::Vkrn => b"vkrn",
        }
    }
}

const ALL_FEATURES: &[Feature] = &[
    Feature::Liga, Feature::Clig, Feature::Dlig, Feature::Hlig, Feature::Calt,
    Feature::Lnum, Feature::Onum, Feature::Pnum, Feature::Tnum, Feature::Frac,
    Feature::Afrc, Feature::Ordn, Feature::Zero, Feature::Jp78, Feature::Jp83,
    Feature::Jp90, Feature::Jp04, Feature::Smpl, Feature::Trad, Feature::Fwid,
    Feature::Pwid, Feature::Ruby,
    Feature::Smcp, Feature::C2sc, Feature::Pcap, Feature::C2pc, Feature::Unic,
    Feature::Titl, Feature::Subs, Feature::Sups, Feature::Kern, Feature::Vkrn,
];

const _: () = assert!(ALL_FEATURES.len() <= u32::BITS as usize);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct VariantFeatureKey {
    enabled: u32,
    disabled: u32,
}

impl VariantFeatureKey {
    fn set(&mut self, feature: Feature, enabled: bool) {
        let bit = 1 << feature as u32;
        if enabled {
            self.enabled |= bit;
            self.disabled &= !bit;
        } else {
            self.disabled |= bit;
            self.enabled &= !bit;
        }
    }

    pub(crate) fn is_empty(self) -> bool {
        self.enabled == 0 && self.disabled == 0
    }
}

pub(crate) fn variant_feature_key(style: &ComputedStyle) -> VariantFeatureKey {
    let mut key = VariantFeatureKey::default();
    if style.font_kerning != webcanvas::canvas::FontKerning::Auto {
        let enabled = style.font_kerning == webcanvas::canvas::FontKerning::Normal;
        // The shaper selects the axis feature; both permissions travel intact.
        key.set(Feature::Kern, enabled);
        key.set(Feature::Vkrn, enabled);
    }
    if style.font_variant_ligatures != "normal" {
        for keyword in style.font_variant_ligatures.split_whitespace() {
            match keyword {
                "none" => for feature in [Feature::Liga, Feature::Clig, Feature::Dlig, Feature::Hlig, Feature::Calt] {
                    key.set(feature, false);
                },
                "common-ligatures" | "no-common-ligatures" => {
                    let enabled = keyword == "common-ligatures";
                    key.set(Feature::Liga, enabled);
                    key.set(Feature::Clig, enabled);
                }
                "discretionary-ligatures" => key.set(Feature::Dlig, true),
                "no-discretionary-ligatures" => key.set(Feature::Dlig, false),
                "historical-ligatures" => key.set(Feature::Hlig, true),
                "no-historical-ligatures" => key.set(Feature::Hlig, false),
                "contextual" => key.set(Feature::Calt, true),
                "no-contextual" => key.set(Feature::Calt, false),
                _ => {}
            }
        }
    }
    if style.font_variant_numeric != "normal" {
        for keyword in style.font_variant_numeric.split_whitespace() {
            let feature = match keyword {
                "lining-nums" => Feature::Lnum,
                "oldstyle-nums" => Feature::Onum,
                "proportional-nums" => Feature::Pnum,
                "tabular-nums" => Feature::Tnum,
                "diagonal-fractions" => Feature::Frac,
                "stacked-fractions" => Feature::Afrc,
                "ordinal" => Feature::Ordn,
                "slashed-zero" => Feature::Zero,
                _ => continue,
            };
            key.set(feature, true);
        }
    }
    if style.font_variant_east_asian != "normal" {
        for keyword in style.font_variant_east_asian.split_whitespace() {
            let feature = match keyword {
                "jis78" => Feature::Jp78,
                "jis83" => Feature::Jp83,
                "jis90" => Feature::Jp90,
                "jis04" => Feature::Jp04,
                "simplified" => Feature::Smpl,
                "traditional" => Feature::Trad,
                "full-width" => Feature::Fwid,
                "proportional-width" => Feature::Pwid,
                "ruby" => Feature::Ruby,
                _ => continue,
            };
            key.set(feature, true);
        }
    }
    match style.font_variant_caps.as_str() {
        "small-caps" => key.set(Feature::Smcp, true),
        "all-small-caps" => {
            key.set(Feature::Smcp, true);
            key.set(Feature::C2sc, true);
        }
        "petite-caps" => key.set(Feature::Pcap, true),
        "all-petite-caps" => {
            key.set(Feature::Pcap, true);
            key.set(Feature::C2pc, true);
        }
        "unicase" => key.set(Feature::Unic, true),
        "titling-caps" => key.set(Feature::Titl, true),
        _ => {}
    }
    match style.font_variant_position.as_str() {
        "sub" => key.set(Feature::Subs, true),
        "super" => key.set(Feature::Sups, true),
        _ => {}
    }
    key
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CompiledVariantFeatures {
    pub key: VariantFeatureKey,
    pub explicit: Option<Arc<FontFeatures>>,
    pub features: Arc<FontFeatures>,
}

pub(crate) fn compile_variant_features(
    key: VariantFeatureKey,
    explicit: Option<Arc<FontFeatures>>,
) -> CompiledVariantFeatures {
    let mut features = FontFeatures::new();
    for &feature in ALL_FEATURES {
        let bit = 1 << feature as u32;
        if (key.enabled | key.disabled) & bit != 0 {
            features.set(FeatureTag::new(feature.tag()), u32::from(key.enabled & bit != 0));
        }
    }
    // CSS Fonts feature precedence: variant properties override face defaults,
    // then explicit low-level settings override the variant request.
    if let Some(explicit) = explicit.as_ref() {
        features.features.extend_from_slice(&explicit.features);
    }
    // As with computed CSS settings, stable sorting after reversal keeps the
    // last value without a quadratic scan of an expanding feature list.
    features.features.reverse();
    features.features.sort_by(|a, b| a.tag.as_bytes().cmp(b.tag.as_bytes()));
    features.features.dedup_by(|a, b| a.tag == b.tag);
    CompiledVariantFeatures { key, explicit, features: Arc::new(features) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(style: &ComputedStyle) -> Vec<(String, u32)> {
        let mut tags: Vec<_> = style.shaping_font_features().into_iter()
            .flat_map(|features| features.features.clone())
            .map(|feature| (String::from_utf8_lossy(feature.tag.as_bytes()).into_owned(), feature.value))
            .collect();
        tags.sort();
        tags
    }

    #[test]
    fn variant_feature_catalogue_matches_css_fonts_keywords() {
        for (property, value, expected) in [
            ("font-variant-ligatures", "common-ligatures", "clig=1,liga=1"),
            ("font-variant-ligatures", "no-common-ligatures", "clig=0,liga=0"),
            ("font-variant-ligatures", "discretionary-ligatures", "dlig=1"),
            ("font-variant-ligatures", "no-discretionary-ligatures", "dlig=0"),
            ("font-variant-ligatures", "historical-ligatures", "hlig=1"),
            ("font-variant-ligatures", "no-historical-ligatures", "hlig=0"),
            ("font-variant-ligatures", "contextual", "calt=1"),
            ("font-variant-ligatures", "no-contextual", "calt=0"),
            ("font-variant-ligatures", "none", "calt=0,clig=0,dlig=0,hlig=0,liga=0"),
            ("font-variant-numeric", "lining-nums", "lnum=1"),
            ("font-variant-numeric", "oldstyle-nums", "onum=1"),
            ("font-variant-numeric", "proportional-nums", "pnum=1"),
            ("font-variant-numeric", "tabular-nums", "tnum=1"),
            ("font-variant-numeric", "diagonal-fractions", "frac=1"),
            ("font-variant-numeric", "stacked-fractions", "afrc=1"),
            ("font-variant-numeric", "ordinal", "ordn=1"),
            ("font-variant-numeric", "slashed-zero", "zero=1"),
            ("font-variant-east-asian", "jis78", "jp78=1"),
            ("font-variant-east-asian", "jis83", "jp83=1"),
            ("font-variant-east-asian", "jis90", "jp90=1"),
            ("font-variant-east-asian", "jis04", "jp04=1"),
            ("font-variant-east-asian", "simplified", "smpl=1"),
            ("font-variant-east-asian", "traditional", "trad=1"),
            ("font-variant-east-asian", "full-width", "fwid=1"),
            ("font-variant-east-asian", "proportional-width", "pwid=1"),
            ("font-variant-east-asian", "ruby", "ruby=1"),
            ("font-variant-caps", "small-caps", "smcp=1"),
            ("font-variant-caps", "all-small-caps", "c2sc=1,smcp=1"),
            ("font-variant-caps", "petite-caps", "pcap=1"),
            ("font-variant-caps", "all-petite-caps", "c2pc=1,pcap=1"),
            ("font-variant-caps", "unicase", "unic=1"),
            ("font-variant-caps", "titling-caps", "titl=1"),
            ("font-variant-position", "sub", "subs=1"),
            ("font-variant-position", "super", "sups=1"),
        ] {
            let mut style = ComputedStyle::default();
            crate::css::apply_property(&mut style, property, value);
            style.prepare_shaping_font_features();
            let actual = tags(&style).into_iter().map(|(tag, value)| format!("{tag}={value}"))
                .collect::<Vec<_>>().join(",");
            assert_eq!(actual, expected, "{property}:{value}");
        }
    }

    #[test]
    fn caps_and_position_features_share_cached_requests_and_obey_resets() {
        let mut parent = ComputedStyle::default();
        crate::css::apply_property(&mut parent, "font-variant", "all-small-caps super");
        crate::css::apply_property(&mut parent, "font-feature-settings", "'smcp' 0,'sups' 0");
        parent.prepare_shaping_font_features();
        assert_eq!(tags(&parent), vec![("c2sc".into(), 1), ("smcp".into(), 0), ("sups".into(), 0)]);
        let first = parent.shaping_font_features().unwrap();
        let mut child = ComputedStyle::default();
        child.inherit_from(&parent);
        assert!(Arc::ptr_eq(&first, &child.shaping_font_features().unwrap()));
        child.font_variant_position = "sub".into();
        assert!(tags(&child).contains(&("subs".into(), 1)));
        crate::css::apply_property(&mut child, "font-feature-settings", "normal");
        crate::css::apply_property(&mut child, "font-variant", "normal");
        child.prepare_shaping_font_features();
        assert!(child.shaping_font_features().is_none());
        assert!(child.rare().compiled_variant_features.is_none());
    }

    #[test]
    fn variant_features_compile_once_share_inheritance_and_obey_explicit_precedence() {
        let mut style = ComputedStyle::default();
        style.prepare_shaping_font_features();
        assert!(style.rare.is_none());
        crate::css::apply_property(&mut style, "font-variant", "no-common-ligatures oldstyle-nums tabular-nums jis04 ruby");
        crate::css::apply_property(&mut style, "font-feature-settings", "'liga' 1,'tnum' 0,'cv01' 3");
        style.prepare_shaping_font_features();
        assert_eq!(tags(&style), vec![("clig".into(), 0), ("cv01".into(), 3), ("jp04".into(), 1),
            ("liga".into(), 1), ("onum".into(), 1), ("ruby".into(), 1), ("tnum".into(), 0)]);
        let first = style.shaping_font_features().unwrap();
        style.prepare_shaping_font_features();
        assert!(Arc::ptr_eq(&first, &style.shaping_font_features().unwrap()));
        let mut child = ComputedStyle::default();
        child.inherit_from(&style);
        assert!(Arc::ptr_eq(&first, &child.shaping_font_features().unwrap()));
        assert_eq!(child.rare(), style.rare());
        child.font_variant_ligatures = "discretionary-ligatures".into();
        assert!(!Arc::ptr_eq(&first, &child.shaping_font_features().unwrap()));
        assert!(tags(&child).contains(&("dlig".into(), 1)));
        crate::css::apply_property(&mut child, "font", "20px serif");
        child.prepare_shaping_font_features();
        assert!(child.shaping_font_features().is_none());
        assert!(child.rare().compiled_variant_features.is_none());
    }

    #[test]
    fn large_variant_requests_keep_last_values_in_canonical_unique_order() {
        const CUSTOM_TAG_COUNT: usize = 1024;
        let mut style = ComputedStyle::default();
        style.font_variant_ligatures = "none".into();
        let mut explicit: Vec<_> = (0..CUSTOM_TAG_COUNT)
            .map(|index| (format!("{index:04x}"), index as u32)).collect();
        explicit.extend([("liga".into(), 0), ("liga".into(), 1)]);
        style.rare_mut().font_feature_settings = explicit;
        style.prepare_shaping_font_features();
        let features = style.shaping_font_features().unwrap();
        assert_eq!(features.features.len(), CUSTOM_TAG_COUNT + 5);
        assert!(features.features.windows(2).all(|pair| pair[0].tag.as_bytes() < pair[1].tag.as_bytes()));
        assert_eq!(features.features.iter().find(|feature| feature.tag.as_bytes() == b"liga").unwrap().value, 1);
        let first = features;
        style.prepare_shaping_font_features();
        assert!(Arc::ptr_eq(&first, &style.shaping_font_features().unwrap()));
    }
}
