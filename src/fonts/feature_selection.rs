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
    Smcp, C2sc, Pcap, C2pc, Unic, Titl, Subs, Sups, Kern, Vkrn, Hist, Vert,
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
            Self::Kern => b"kern", Self::Vkrn => b"vkrn", Self::Hist => b"hist",
            Self::Vert => b"vert",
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
    Feature::Hist, Feature::Vert,
];

const _: () = assert!(ALL_FEATURES.len() <= u64::BITS as usize);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct VariantFeatureKey {
    enabled: u64,
    disabled: u64,
    /// Interned font-specific `font-variant-alternates` value (0: none),
    /// resolved per used family against `@font-feature-values` at shaping.
    alternates: u32,
    /// `font-variant-emoji`: 0 normal/unicode, 1 text, 2 emoji.
    emoji: u8,
    /// `font-synthesis-small-caps: none` with a caps request. Text measurement
    /// shapes without the element's synthesis policy, so the request carries it.
    no_caps_synthesis: bool,
    /// `font-synthesis-position: none` with a position request, likewise.
    no_position_synthesis: bool,
    /// `font-style: italic` under `font-synthesis-style: oblique-only`: font
    /// matching must not take an oblique face for the italic request
    /// (css-fonts-4 §5.2 as resolved in csswg-drafts#9390).
    no_italic_oblique_fallback: bool,
    /// The `slnt` request in hundredths of the axis value, see [`AxisRequest`].
    slant: AxisRequest,
    /// The OpenType language system (`font-language-override`, else the
    /// content language), 0 for the default one (`face_variants`).
    language: u32,
    /// Interned `font-variation-settings` axes other than `wght`/`slnt`.
    variations: u32,
    /// `font-optical-sizing: none`.
    no_optical_sizing: bool,
    /// The property's `font-variation-settings` names `wght` (css-fonts-4
    /// §7.1): the computed `font-weight` in the high half and the axis value
    /// in the low half, 0 when it does not.
    property_weight_axis: u32,
    /// Interned non-`normal` `font-palette` value (0: `normal`), resolved per
    /// used face at glyph rasterization (`family_selection::face_palette`).
    palette: u32,
}

/// The variation-axis requests of an element: `style` is the `slnt` value
/// (hundredths) from `font-style: oblique <angle>` (the negated angle, 14deg
/// by default), `explicit` a `font-variation-settings` `slnt` entry, which
/// wins, and `stretch` the exact `font-stretch` percentage (hundredths) when
/// it is not 100% (cosmic-text's `Stretch` keeps only the nine keywords).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct AxisRequest {
    pub style: Option<i16>,
    pub explicit: Option<i16>,
    pub stretch: Option<u16>,
}

impl VariantFeatureKey {
    fn set(&mut self, feature: Feature, enabled: bool) {
        let bit = 1u64 << feature as u32;
        if enabled {
            self.enabled |= bit;
            self.disabled &= !bit;
        } else {
            self.disabled |= bit;
            self.enabled &= !bit;
        }
    }

    pub(crate) fn is_empty(self) -> bool {
        self.enabled == 0 && self.disabled == 0 && self.alternates == 0 && self.emoji == 0
            && !self.no_italic_oblique_fallback && self.slant == AxisRequest::default()
            && self.language == 0 && self.variations == 0
            && !self.no_optical_sizing && self.property_weight_axis == 0 && self.palette == 0
    }
}

pub(crate) fn variant_feature_key(style: &ComputedStyle) -> VariantFeatureKey {
    let mut key = VariantFeatureKey::default();
    if style.font.font_kerning != webcanvas::canvas::FontKerning::Auto {
        let enabled = style.font.font_kerning == webcanvas::canvas::FontKerning::Normal;
        // css-fonts-4 §6.3: `kern` for horizontal text, `vkrn` for vertical.
        // The shaper applies every listed feature whatever the direction, so
        // horizontal text carries only `kern` (WPT `font-kerning-02`:
        // FontWithFancyFeatures' `vkrn` would change the `kern` result).
        // Upright vertical text is shaped horizontally too, so it carries
        // both: `vkrn` for the font's vertical pairs and `kern` so that
        // `none` also stops the shaper's default kerning (`font-kerning-05`).
        let vertical = matches!(style.text.writing_mode, crate::types::WritingMode::VerticalRL | crate::types::WritingMode::VerticalLR)
            && style.text.text_orientation != crate::types::TextOrientation::Sideways;
        // `kern` is a horizontal feature: upright vertical `normal` keeps it
        // off and takes `vkrn` alone (WPT `font-kerning-03`: with both on,
        // FontWithFancyFeatures' `kern` pair undid its `vkrn` pair).
        key.set(Feature::Kern, enabled && !vertical);
        if vertical { key.set(Feature::Vkrn, enabled); }
    }
    // css-fonts-4 §6.4 / OpenType: upright text in a vertical flow takes the
    // vertical alternates (`vert`), as HarfBuzz enables for a vertical
    // direction; the engine shapes upright runs horizontally, so the feature
    // is requested (WPT `font-default-04`; `font-feature-settings` still
    // overrides it). Mixed orientation needs a per-run decision (not done).
    if matches!(style.text.writing_mode, crate::types::WritingMode::VerticalRL | crate::types::WritingMode::VerticalLR)
        && style.text.text_orientation == crate::types::TextOrientation::Upright
    {
        key.set(Feature::Vert, true);
        // HarfBuzz's vertical-direction defaults: `vkrn` is the default
        // kerning feature there and `kern` is not applied at all. The
        // engine shapes upright runs horizontally, where the shaper would
        // apply `kern` by default, so `font-kerning: auto` requests the
        // vertical pair explicitly (WPT `font-kerning-03`: with the default
        // `kern` on, FontWithFancyFeatures' `kern` pair undid its `vkrn`
        // pair under `font-feature-settings: "vkrn" on`).
        if style.font.font_kerning == webcanvas::canvas::FontKerning::Auto {
            key.set(Feature::Kern, false);
            key.set(Feature::Vkrn, true);
        }
    }
    if style.font.font_variant_ligatures != "normal" {
        for keyword in style.font.font_variant_ligatures.split_whitespace() {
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
    if style.font.font_variant_numeric != "normal" {
        for keyword in style.font.font_variant_numeric.split_whitespace() {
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
    if style.font.font_variant_east_asian != "normal" {
        for keyword in style.font.font_variant_east_asian.split_whitespace() {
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
    match style.font.font_variant_caps.as_str() {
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
    match style.font.font_variant_position.as_str() {
        "sub" => key.set(Feature::Subs, true),
        "super" => key.set(Feature::Sups, true),
        _ => {}
    }
    if style.font.font_variant_alternates != "normal" {
        if style.font.font_variant_alternates.split_whitespace().any(|token| token == "historical-forms") {
            key.set(Feature::Hist, true);
        }
        if style.font.font_variant_alternates.contains('(') {
            key.alternates = intern_alternates(&style.font.font_variant_alternates);
        }
    }
    key.emoji = match style.font.font_variant_emoji.as_str() {
        "text" => super::emoji_presentation::EMOJI_TEXT as u8,
        "emoji" => super::emoji_presentation::EMOJI_EMOJI as u8,
        "unicode" => super::emoji_presentation::EMOJI_UNICODE as u8,
        _ => 0,
    };
    // css-text-3 §8.2: where letter-spacing or inter-character
    // justification spaces characters apart, optional ligatures are not
    // used (WPT `letter-spacing-ligatures-001`/`-002`). Like Chrome 155,
    // this holds even under `font-variant-ligatures: common-ligatures`,
    // which the spec allows either way. Discretionary and historical
    // ligatures are optional too, so letter-spacing also beats
    // `font-variant-ligatures: discretionary-ligatures` and an `@font-face`
    // `'dlig' on`; only `font-feature-settings` beats letter-spacing
    // (css-fonts-4 §7.2 order; WPT `font-feature-resolution-002`). Chrome
    // 157 lets letter-spacing beat the variant but not an `@font-face`
    // `'dlig' on` (it fails that test's `ff-1` rows); spec and WPT win.
    if spaces_characters_apart(style) {
        key.set(Feature::Liga, false);
        key.set(Feature::Clig, false);
        key.set(Feature::Dlig, false);
        key.set(Feature::Hlig, false);
    }
    key.no_caps_synthesis = !style.font.font_synthesis_small_caps && caps_marker_value(key) != 0;
    key.no_position_synthesis = !style.font.font_synthesis_position
        && style.font.font_variant_position != "normal";
    key.no_italic_oblique_fallback = style.font.font_style == crate::types::FontStyle::Italic
        && style.font.font_synthesis_style == webcanvas::fonts::FontSynthesisStyle::ObliqueOnly;
    let hundredths = |value: f32| (value * 100.0).round().clamp(-9000.0, 9000.0) as i16;
    key.slant.style = (style.font.font_style == crate::types::FontStyle::Oblique)
        .then(|| hundredths(-style.font.font_style_oblique_angle.unwrap_or(14.0)));
    key.slant.explicit = style.rare().font_variation_settings.iter().rev()
        .find(|(tag, _)| tag == "slnt").map(|(_, value)| hundredths(*value));
    key.slant.stretch = (style.font.font_stretch != 100.0)
        .then(|| (style.font.font_stretch * 100.0).round().clamp(0.0, 65535.0) as u16);
    // css-fonts-4 §6.2: `font-language-override` names the language system;
    // `normal` uses the content language.
    key.language = style.rare().font_language_override.as_deref()
        .map_or(style.font.content_ot_language, super::face_variants::override_language);
    let baked = super::face_variants::baked_settings(&style.rare().font_variation_settings);
    if !baked.is_empty() {
        key.variations = super::face_variants::intern_variations(&baked);
    }
    key.no_optical_sizing = style.rare().font_optical_sizing_none;
    key.property_weight_axis = style.rare().font_variation_settings.iter().rev().find(|(tag, _)| tag == "wght")
        .map_or(0, |(_, wght)| (u32::from(style.font.font_weight.value()) << 16) | u32::from(*wght as u16));
    if style.font.font_palette != "normal" {
        key.palette = intern_palette_value(&style.font.font_palette);
    }
    key
}

/// Whether non-zero `letter-spacing`, or `text-justify: inter-character` on
/// justified text, puts space between the characters of a word.
fn spaces_characters_apart(style: &ComputedStyle) -> bool {
    use crate::types::{CssLength, TextAlign};
    let letter_spacing = !matches!(style.font.letter_spacing, CssLength::Zero | CssLength::Auto)
        && !matches!(style.font.letter_spacing, CssLength::Px(value) | CssLength::Em(value) | CssLength::Rem(value)
            | CssLength::Percent(value) if value == 0.0);
    letter_spacing || style.text.text_justify == "inter-character"
        && (style.text.text_align == TextAlign::Justify || style.rare().text_align_last == Some(TextAlign::Justify))
}

/// Private marker for an italic request that must not match an oblique face
/// (`font-synthesis-style: oblique-only`); read by family matching.
pub(crate) const ITALIC_ONLY_MARKER: FeatureTag = FeatureTag::new(b"Wita");

/// Whether `features` carry [`ITALIC_ONLY_MARKER`].
pub(crate) fn italic_without_oblique_fallback(features: &FontFeatures) -> bool {
    features.features.iter().any(|feature| feature.tag == ITALIC_ONLY_MARKER && feature.value != 0)
}

/// Private markers carrying [`AxisRequest`] to family matching and raster
/// resolution (an `i16` in the low bits).
pub(crate) const SLANT_STYLE_MARKER: FeatureTag = FeatureTag::new(b"Wsls");
pub(crate) const SLANT_SETTING_MARKER: FeatureTag = FeatureTag::new(b"Wslv");
pub(crate) const STRETCH_MARKER: FeatureTag = FeatureTag::new(b"Wwdt");
/// Private marker: the property's `font-variation-settings` sets `wght`
/// (the computed `font-weight` in the high half, the axis value in the low).
pub(crate) const PROPERTY_WEIGHT_AXIS_MARKER: FeatureTag = FeatureTag::new(b"Wpwg");

/// The element's `font-variation-settings` `wght` as `(font-weight, wght)`
/// (css-fonts-4 §7.1): the axis value of a variable face, which beats the
/// `@font-face` descriptor's `wght`; `font-weight` still matches faces and
/// decides synthesis, so a fallback face is not made bold by it.
pub(crate) fn property_weight_axis(features: &FontFeatures) -> Option<(u16, u16)> {
    features.features.iter().rev().find(|feature| feature.tag == PROPERTY_WEIGHT_AXIS_MARKER && feature.value != 0)
        .map(|feature| ((feature.value >> 16) as u16, feature.value as u16))
}

/// The slant request `features` carry.
pub(crate) fn axis_request(features: &FontFeatures) -> AxisRequest {
    let read = |tag: FeatureTag| features.features.iter().rev().find(|feature| feature.tag == tag)
        .map(|feature| feature.value as u16);
    AxisRequest { style: read(SLANT_STYLE_MARKER).map(|value| value as i16),
        explicit: read(SLANT_SETTING_MARKER).map(|value| value as i16), stretch: read(STRETCH_MARKER) }
}

/// Private marker carrying a key's interned `font-palette` value to glyph
/// rasterization (it does not change shaping).
pub(crate) const PALETTE_MARKER: FeatureTag = FeatureTag::new(b"Wpal");

static PALETTE_VALUES: std::sync::Mutex<Vec<Arc<str>>> = std::sync::Mutex::new(Vec::new());

/// Computed values are few and long-lived, so ids are never reclaimed.
fn intern_palette_value(value: &str) -> u32 {
    let mut values = PALETTE_VALUES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(index) = values.iter().position(|known| &**known == value) {
        return index as u32 + 1;
    }
    values.push(value.into());
    values.len() as u32
}

/// The `font-palette` value `features` carry, if not `normal`.
pub(crate) fn palette_value(features: &FontFeatures) -> Option<Arc<str>> {
    let id = features.features.iter().rev().find(|feature| feature.tag == PALETTE_MARKER)?.value;
    let values = PALETTE_VALUES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    values.get(id.checked_sub(1)? as usize).cloned()
}

/// Private marker carrying a key's interned alternates value to shaping.
pub(crate) const ALTERNATES_MARKER: FeatureTag = FeatureTag::new(b"Walt");

static ALTERNATES: std::sync::Mutex<Vec<Arc<str>>> = std::sync::Mutex::new(Vec::new());

/// Computed values are few and long-lived, so ids are never reclaimed.
fn intern_alternates(value: &str) -> u32 {
    let mut values = ALTERNATES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(index) = values.iter().position(|known| &**known == value) {
        return index as u32 + 1;
    }
    values.push(value.into());
    values.len() as u32
}

/// The alternates value a marker refers to.
pub(crate) fn interned_alternates(id: u32) -> Option<Arc<str>> {
    let values = ALTERNATES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    values.get(id.checked_sub(1)? as usize).cloned()
}

/// The marker value for a key's caps request: the request, plus 8 when
/// synthesis is disabled; 0 for no request.
fn caps_marker_value(key: VariantFeatureKey) -> u32 {
    let has = |feature: Feature| key.enabled & (1u64 << feature as u32) != 0;
    let request = if has(Feature::Smcp) && has(Feature::C2sc) { 2 }
        else if has(Feature::Smcp) { 1 }
        else if has(Feature::Pcap) && has(Feature::C2pc) { 4 }
        else if has(Feature::Pcap) { 3 }
        else if has(Feature::Unic) { 5 }
        else { 0 };
    if request != 0 && key.no_caps_synthesis { request + 8 } else { request }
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
        let bit = 1u64 << feature as u32;
        if (key.enabled | key.disabled) & bit != 0 {
            features.set(FeatureTag::new(feature.tag()), u32::from(key.enabled & bit != 0));
        }
    }
    // The variant caps request itself, for the per-face native/synthesis
    // decision at shaping (`caps_synthesis`). Explicit settings never set it.
    let marker = caps_marker_value(key);
    if marker != 0 {
        features.set(super::caps_synthesis::CAPS_MARKER, marker);
    }
    if key.alternates != 0 {
        features.set(ALTERNATES_MARKER, key.alternates);
    }
    // The variant position request, for synthesis when a face lacks it.
    let has = |feature: Feature| key.enabled & (1u64 << feature as u32) != 0;
    if has(Feature::Subs) || has(Feature::Sups) {
        features.set(super::caps_synthesis::POSITION_MARKER,
            if has(Feature::Sups) { 2 } else { 1 } + if key.no_position_synthesis { 4 } else { 0 });
    }
    if key.no_italic_oblique_fallback {
        features.set(ITALIC_ONLY_MARKER, 1);
    }
    if let Some(value) = key.slant.style {
        features.set(SLANT_STYLE_MARKER, u32::from(value as u16));
    }
    if let Some(value) = key.slant.explicit {
        features.set(SLANT_SETTING_MARKER, u32::from(value as u16));
    }
    if let Some(value) = key.slant.stretch {
        features.set(STRETCH_MARKER, u32::from(value));
    }
    if key.emoji != 0 {
        features.set(super::emoji_presentation::EMOJI_MARKER, u32::from(key.emoji));
    }
    if key.language != 0 {
        features.set(super::face_variants::LANGUAGE_MARKER, key.language);
    }
    if key.property_weight_axis != 0 {
        features.set(PROPERTY_WEIGHT_AXIS_MARKER, key.property_weight_axis);
    }
    if key.variations != 0 {
        features.set(super::face_variants::VARIATIONS_MARKER, key.variations);
    }
    if key.no_optical_sizing {
        features.set(super::face_variants::NO_OPTICAL_SIZING_MARKER, 1);
    }
    if key.palette != 0 {
        features.set(PALETTE_MARKER, key.palette);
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
    // An explicit `'subs' 0`/`'sups' 0` turns the request off: nothing to
    // synthesize either.
    let requested: &[u8; 4] = if has(Feature::Sups) { b"sups" } else { b"subs" };
    let position_off = features.features.iter().any(|feature| feature.value == 0
        && feature.tag.as_bytes() == requested);
    if position_off {
        features.features.retain(|feature| feature.tag != super::caps_synthesis::POSITION_MARKER);
    }
    CompiledVariantFeatures { key, explicit, features: Arc::new(features) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(style: &ComputedStyle) -> Vec<(String, u32)> {
        let mut tags: Vec<_> = style.shaping_font_features().into_iter()
            .flat_map(|features| features.features.clone())
            .filter(|feature| feature.tag != super::super::caps_synthesis::CAPS_MARKER
                && feature.tag != super::super::caps_synthesis::POSITION_MARKER)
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
        child.font.font_variant_position = "sub".into();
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
        child.font.font_variant_ligatures = "discretionary-ligatures".into();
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
        style.font.font_variant_ligatures = "none".into();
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
