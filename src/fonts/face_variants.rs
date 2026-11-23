//! Shaping inputs cosmic-text 0.19 cannot take per run: the OpenType
//! language system (css-fonts-4 §6.2 `font-language-override`, the content
//! language of HTML `lang`) and variation axes other than `wght`
//! (css-fonts-4 §7.1 `font-variation-settings`, §7.2 `font-optical-sizing`).
//!
//! cosmic-text shapes with harfrust using no language (its buffer only
//! guesses the script) and builds the shaper instance from `wght` alone.
//! Instead of patching the crate, a span that needs either is bound to a
//! *face variant*: an internal font face whose bytes are the matched face's,
//! rebuilt as a standalone sfnt with
//! - every GSUB/GPOS script's default LangSys pointing at the requested
//!   language's LangSys, so language-less shaping uses that language system
//!   (`locl`, a Turkish `liga` without `fi`, …);
//! - an `avar` whose segment map for each baked axis is the single entry
//!   `0 → n` (n the axis's normalized location, `avar` 1 or 2 applied via
//!   skrifa). read-fonts applies a one-entry map as a shift (HarfBuzz's
//!   robustness rule), so the default coordinate both the shaper and the
//!   rasterizer use for an unset axis becomes the target; `wght` is shifted
//!   the same way when an `avar` 2 store couples it to a requested axis.
//!   `slnt` and `wdth` stay with their own paths;
//! - GSUB/GPOS `FeatureVariations` resolved at that location, because the
//!   shaper instance only ever sees the `wght` coordinate.
//!
//! Layout and paint shape through the same binding (`caps_shaping`), so
//! measurement and glyphs agree. Variants are registered once per font
//! system under a deterministic internal family name that starts with the
//! physical face's internal-alias prefix, so synthesis resolution recovers
//! the original face.

use std::borrow::Cow;
use std::sync::{Arc, Mutex};

use cosmic_text::{AttrsOwned, FeatureTag, FontFeatures, FontSystem};

pub(crate) use super::family_selection::any_css_face;

/// Private marker: the OpenType language system tag (big-endian u32).
pub(crate) const LANGUAGE_MARKER: FeatureTag = FeatureTag::new(b"Wlng");
/// Private marker: an interned `font-variation-settings` list (see [`intern_variations`]).
pub(crate) const VARIATIONS_MARKER: FeatureTag = FeatureTag::new(b"Wvar");
/// Private marker: `font-optical-sizing: none`.
pub(crate) const NO_OPTICAL_SIZING_MARKER: FeatureTag = FeatureTag::new(b"Wnos");

/// Faces larger than this are not copied for an axis variant (each optical
/// size would be a full copy); language variants allow more (CJK faces).
const MAX_AXIS_VARIANT_BYTES: usize = 4 << 20;
const MAX_LANGUAGE_VARIANT_BYTES: usize = 24 << 20;

type Settings = Arc<[([u8; 4], f32)]>;

static VARIATIONS: Mutex<Vec<Settings>> = Mutex::new(Vec::new());

/// Interns a settings list; the id is never 0.
pub(crate) fn intern_variations(settings: &[([u8; 4], f32)]) -> u32 {
    let mut values = VARIATIONS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(index) = values.iter().position(|known| known.len() == settings.len()
        && known.iter().zip(settings).all(|(a, b)| a.0 == b.0 && a.1.to_bits() == b.1.to_bits())) {
        return index as u32 + 1;
    }
    values.push(settings.into());
    values.len() as u32
}

fn interned_variations(id: u32) -> Option<Settings> {
    let values = VARIATIONS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    values.get(id.checked_sub(1)? as usize).cloned()
}

/// The first available face's underline offset and thickness in ems at the
/// face's used variation instance (css-text-decor-4 §2.4 `from-font`,
/// §2.6 `text-underline-position: from-font`): a variable font's MVAR
/// `undo`/`unds` deltas apply at the axes its glyphs use, the settings
/// [`bind_variant`] bakes (`font-variation-settings`, the `@font-face`
/// descriptor, a `wdth` from `font-stretch`, and `opsz` at `used_px` CSS
/// pixels under `font-optical-sizing: auto`), plus the used `wght` (WPT
/// `text-decoration-thickness-from-font-variable`). `None` when no axis
/// moves off the default instance, so other text keeps the default-instance
/// lookup. The offset is OpenType's y-up `post` value.
pub(crate) fn variable_underline_metrics(
    fonts: &mut FontSystem,
    attrs: &cosmic_text::Attrs<'_>,
    features: Option<&FontFeatures>,
    used_px: f32,
) -> Option<(f32, f32)> {
    type Key = (usize, cosmic_text::fontdb::ID, u16, u16, [u32; 4]);
    thread_local! {
        static UNDERLINES: std::cell::RefCell<std::collections::HashMap<Key, Option<(f32, f32)>>> =
            Default::default();
    }
    let empty = FontFeatures::new();
    let features = features.unwrap_or(&empty);
    let id = fonts.db().query(&cosmic_text::fontdb::Query {
        families: &[attrs.family], weight: attrs.weight, stretch: attrs.stretch, style: attrs.style,
    })?;
    // Face ids are per database and interned variation lists immutable; the
    // rest are every input of the face's used settings.
    let key = (fonts.db() as *const _ as usize, id, attrs.weight.0, attrs.stretch.to_number(),
        [marker(features, VARIATIONS_MARKER), marker(features, NO_OPTICAL_SIZING_MARKER),
            marker(features, super::feature_selection::STRETCH_MARKER), used_px.to_bits()]);
    if let Some(hit) = UNDERLINES.with(|cache| cache.borrow().get(&key).copied()) { return hit; }
    let owned = AttrsOwned::new(&attrs.clone().font_features(features.clone()));
    let settings = span_settings(fonts, id, &owned, used_px);
    let value = underline_metrics_at(fonts, id, attrs.weight, &settings);
    UNDERLINES.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= 1024 { cache.clear(); }
        cache.insert(key, value);
    });
    value
}

/// [`variable_underline_metrics`] for a computed style: the first available
/// face of `family` at the style's variation instance (layout resolves a
/// `from-font` thickness before paint). `None` without baked axes or a web
/// face (only an `@font-face` face takes an automatic `opsz`); a
/// `wght`-only instance is the cached `font_underline_thickness_ratio`'s.
#[allow(clippy::too_many_arguments)]
pub(crate) fn variable_underline_thickness_for_settings(
    fonts: &mut FontSystem, family: &str, weight: cosmic_text::Weight, style: cosmic_text::Style,
    stretch: cosmic_text::Stretch, settings: &[(String, f32)], optical_sizing_none: bool, used_px: f32,
) -> Option<f32> {
    let baked = baked_settings(settings);
    if baked.is_empty() && !super::family_selection::any_css_face() { return None; }
    let mut features = FontFeatures::new();
    if !baked.is_empty() { features.set(VARIATIONS_MARKER, intern_variations(&baked)); }
    if optical_sizing_none { features.set(NO_OPTICAL_SIZING_MARKER, 1); }
    let resolved = crate::layout::inline_layout::resolve_css_family(fonts, family);
    let attrs = cosmic_text::Attrs::new().family(resolved.as_family()).weight(weight).style(style).stretch(stretch);
    variable_underline_metrics(fonts, &attrs, Some(&features), used_px).map(|(_, thickness)| thickness)
        .filter(|thickness| *thickness > 0.0)
}

/// Whether a run's features carry baked `font-variation-settings` axes.
pub(crate) fn has_baked_variations(features: Option<&FontFeatures>) -> bool {
    features.is_some_and(|features| marker(features, VARIATIONS_MARKER) != 0)
}

/// Underline offset and thickness in ems of face `id` at `weight` plus the
/// baked `settings`, through skrifa (MVAR applied); `None` for a static face,
/// or with no settings when `weight` is the `wght` axis default (or the face
/// has none), where the default-instance lookup stands.
pub(crate) fn underline_metrics_at(fonts: &mut FontSystem, id: cosmic_text::fontdb::ID, weight: cosmic_text::Weight,
    settings: &[([u8; 4], f32)]) -> Option<(f32, f32)> {
    use cosmic_text::skrifa::{MetadataProvider, Tag, instance::Size};
    // skrifa applies MVAR (swash 0.2's `undo` delta lookup leaves the
    // offset at the default instance for `UnderlineTest-VF`).
    fonts.db().with_face_data(id, |data, index| {
        let font = cosmic_text::skrifa::FontRef::from_index(data, index).ok()?;
        if font.axes().len() == 0 { return None; }
        // With no baked axes only a used weight off the `wght` axis's
        // default moves the instance (a `wght`-only MVAR, css-fonts-4
        // §7.1); otherwise the default-instance lookup stands.
        if settings.is_empty() && !font.axes().iter().any(|axis| axis.tag() == Tag::new(b"wght")
            && (axis.default_value() - f32::from(weight.0)).abs() > 0.5) {
            return None;
        }
        let location = variation_location(&font, settings, f32::from(weight.0));
        let metrics = font.metrics(Size::unscaled(), &location);
        let units = f32::from(metrics.units_per_em);
        let underline = metrics.underline?;
        (units > 0.0 && underline.offset.is_finite() && underline.thickness.is_finite())
            .then(|| (underline.offset / units, underline.thickness / units))
    }).flatten()
}

fn marker(features: &FontFeatures, tag: FeatureTag) -> u32 {
    features.features.iter().rev().find(|feature| feature.tag == tag).map_or(0, |feature| feature.value)
}

/// The `font-variation-settings` axes this module bakes: every axis but
/// `wght` (the weight path) and `slnt` (the slant markers). Later entries
/// win, as for the property.
pub(crate) fn baked_settings(settings: &[(String, f32)]) -> Vec<([u8; 4], f32)> {
    let mut out: Vec<([u8; 4], f32)> = Vec::new();
    for (tag, value) in settings {
        let Ok(tag) = <[u8; 4]>::try_from(tag.as_bytes()) else { continue };
        if &tag == b"wght" || &tag == b"slnt" || !value.is_finite() { continue; }
        out.retain(|(known, _)| *known != tag);
        out.push((tag, *value));
    }
    out.sort_by_key(|(tag, _)| *tag);
    out
}

/// The OpenType language system tag for a BCP 47 language tag, as a
/// big-endian u32; 0 when unknown or when the default language system is
/// meant (English, whose `ENG ` system fonts do not distinguish).
pub(crate) fn opentype_language(language: &str) -> u32 {
    let lower = language.trim().to_ascii_lowercase().replace('_', "-");
    let mut parts = lower.split('-');
    let primary = parts.next().unwrap_or("");
    let rest: Vec<&str> = parts.collect();
    let tag: &[u8; 4] = match primary {
        "zh" => {
            if rest.iter().any(|part| *part == "hk") { b"ZHH " }
            else if rest.iter().any(|part| matches!(*part, "hant" | "tw" | "mo")) { b"ZHT " }
            else { b"ZHS " }
        }
        "ja" => b"JAN ", "ko" => b"KOR ", "tr" => b"TRK ", "az" => b"AZE ", "crh" => b"CRT ",
        "tt" => b"TAT ", "ba" => b"BSH ", "kk" => b"KAZ ", "ro" => b"ROM ", "mo" => b"MOL ",
        "ca" => b"CAT ", "nl" => b"NLD ", "pl" => b"PLK ", "sr" => b"SRB ", "mk" => b"MKD ",
        "bg" => b"BGR ", "ru" => b"RUS ", "uk" => b"UKR ", "be" => b"BEL ", "el" => b"ELL ",
        "vi" => b"VIT ", "de" => b"DEU ", "fr" => b"FRA ", "es" => b"ESP ", "it" => b"ITA ",
        "pt" => b"PTG ", "sv" => b"SVE ", "fi" => b"FIN ", "da" => b"DAN ", "no" | "nb" => b"NOR ",
        "nn" => b"NYN ", "is" => b"ISL ", "hu" => b"HUN ", "cs" => b"CSY ", "sk" => b"SKY ",
        "sl" => b"SLV ", "hr" => b"HRV ", "lt" => b"LTH ", "lv" => b"LVI ", "et" => b"ETI ",
        "mt" => b"MLT ", "ga" => b"IRI ", "cy" => b"WEL ", "eu" => b"EUQ ", "gl" => b"GAL ",
        "sq" => b"SQI ", "ar" => b"ARA ", "fa" => b"FAR ", "ur" => b"URD ", "he" => b"IWR ",
        "hi" => b"HIN ", "mr" => b"MAR ", "ne" => b"NEP ", "sa" => b"SAN ", "bn" => b"BEN ",
        "ta" => b"TAM ", "te" => b"TEL ", "kn" => b"KAN ", "ml" => b"MAL ", "gu" => b"GUJ ",
        "pa" => b"PAN ", "si" => b"SNH ", "th" => b"THA ", "lo" => b"LAO ", "km" => b"KHM ",
        "my" => b"BRM ", "ka" => b"KAT ", "hy" => b"HYE ", "am" => b"AMH ", "ku" => b"KUR ",
        "ps" => b"PAS ", "sd" => b"SND ", "ug" => b"UYG ", "mn" => b"MNG ", "bo" => b"TIB ",
        "dz" => b"DZN ", "yi" => b"JII ", "ky" => b"KIR ", "uz" => b"UZB ", "tk" => b"TKM ",
        "tg" => b"TAJ ", "ms" => b"MLY ", "id" => b"IND ", "tl" | "fil" => b"PIL ", "sw" => b"SWK ",
        _ => return 0,
    };
    u32::from_be_bytes(*tag)
}

/// A `font-language-override` string as a tag (space padded); 0 if invalid.
pub(crate) fn override_language(tag: &str) -> u32 {
    let bytes = tag.as_bytes();
    if bytes.is_empty() || bytes.len() > 4 || !tag.is_ascii() { return 0; }
    let mut out = *b"    ";
    out[..bytes.len()].copy_from_slice(bytes);
    u32::from_be_bytes(out)
}

fn be16(data: &[u8], at: usize) -> Option<u16> {
    data.get(at..at.checked_add(2)?).map(|b| u16::from_be_bytes([b[0], b[1]]))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    data.get(at..at.checked_add(4)?).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

/// The sfnt version and tables of face `index` in `data` (a font or a collection).
fn face_tables(data: &[u8], index: u32) -> Option<(u32, Vec<([u8; 4], &[u8])>)> {
    let base = if data.get(0..4)? == b"ttcf" {
        if index >= be32(data, 8)? { return None; }
        be32(data, 12 + 4 * index as usize)? as usize
    } else if index == 0 { 0 } else { return None };
    let version = be32(data, base)?;
    let count = be16(data, base + 4)? as usize;
    let mut tables = Vec::with_capacity(count);
    for i in 0..count {
        let record = base + 12 + 16 * i;
        let tag: [u8; 4] = data.get(record..record + 4)?.try_into().ok()?;
        let offset = be32(data, record + 8)? as usize;
        let length = be32(data, record + 12)? as usize;
        tables.push((tag, data.get(offset..offset.checked_add(length)?)?));
    }
    Some((version, tables))
}

fn table_checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0u32, |sum, chunk| {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}

/// A standalone sfnt from `tables` (any order).
fn build_sfnt(version: u32, mut tables: Vec<([u8; 4], Cow<'_, [u8]>)>) -> Vec<u8> {
    tables.sort_by_key(|(tag, _)| *tag);
    let count = tables.len();
    let mut selector = 0u16;
    while (1usize << (selector + 1)) <= count { selector += 1; }
    let range = (1u16 << selector) * 16;
    let total: usize = 12 + 16 * count + tables.iter().map(|(_, data)| (data.len() + 3) & !3).sum::<usize>();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&version.to_be_bytes());
    out.extend_from_slice(&(count as u16).to_be_bytes());
    out.extend_from_slice(&range.to_be_bytes());
    out.extend_from_slice(&selector.to_be_bytes());
    out.extend_from_slice(&((count as u16) * 16 - range).to_be_bytes());
    let mut offset = 12 + 16 * count;
    for (tag, data) in &tables {
        out.extend_from_slice(tag);
        out.extend_from_slice(&table_checksum(data).to_be_bytes());
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        offset += (data.len() + 3) & !3;
    }
    for (_, data) in &tables {
        out.extend_from_slice(data);
        out.resize((out.len() + 3) & !3, 0);
    }
    out
}

/// The offset of `language`'s LangSys in each script of a GSUB/GPOS table
/// that lists it: `(script table offset, LangSys offset)`.
fn language_systems(table: &[u8], language: [u8; 4]) -> Vec<(usize, u16)> {
    let mut found = Vec::new();
    let Some(list) = be16(table, 4).map(usize::from).filter(|list| *list != 0) else { return found };
    let Some(count) = be16(table, list) else { return found };
    for i in 0..count as usize {
        let Some(script) = be16(table, list + 2 + 6 * i + 4).map(|offset| list + offset as usize) else { break };
        let Some(systems) = be16(table, script + 2) else { continue };
        for j in 0..systems as usize {
            let record = script + 4 + 6 * j;
            if table.get(record..record + 4) == Some(&language[..]) {
                if let Some(offset) = be16(table, record + 4) { found.push((script, offset)); }
                break;
            }
        }
    }
    found
}

/// A copy of a GSUB/GPOS table whose scripts default to `language`'s
/// LangSys; `None` when no script lists it with another default.
fn select_language(table: &[u8], language: [u8; 4]) -> Option<Vec<u8>> {
    let systems = language_systems(table, language);
    if systems.iter().all(|&(script, offset)| be16(table, script) == Some(offset)) { return None; }
    let mut out = table.to_vec();
    for (script, offset) in systems {
        out[script..script + 2].copy_from_slice(&offset.to_be_bytes());
    }
    Some(out)
}

#[derive(Clone, Copy, Debug)]
struct Axis { tag: [u8; 4], min: f32, default: f32, max: f32 }

fn fixed(value: u32) -> f32 { value as i32 as f32 / 65536.0 }

fn fvar_axes(fvar: &[u8]) -> Option<Vec<Axis>> {
    let axes = be16(fvar, 4)? as usize;
    let count = be16(fvar, 8)? as usize;
    let size = be16(fvar, 10)? as usize;
    (0..count).map(|i| {
        let at = axes + i * size;
        Some(Axis { tag: fvar.get(at..at + 4)?.try_into().ok()?, min: fixed(be32(fvar, at + 4)?),
            default: fixed(be32(fvar, at + 8)?), max: fixed(be32(fvar, at + 12)?) })
    }).collect()
}

/// An `avar` table's segment maps, `(from, to)` per axis (version 2 keeps
/// version 1's maps ahead of its variation store).
fn segment_maps(avar: &[u8], axes: usize) -> Option<Vec<Vec<(f32, f32)>>> {
    if !matches!(be16(avar, 0)?, 1 | 2) { return None; }
    let count = be16(avar, 6)? as usize;
    let mut at = 8;
    let mut maps = Vec::with_capacity(axes);
    for _ in 0..count.min(axes) {
        let pairs = be16(avar, at)? as usize;
        let map = (0..pairs).map(|i| Some((
            be16(avar, at + 2 + 4 * i)? as i16 as f32 / 16384.0,
            be16(avar, at + 4 + 4 * i)? as i16 as f32 / 16384.0))).collect::<Option<Vec<_>>>()?;
        maps.push(map);
        at += 2 + 4 * pairs;
    }
    maps.resize(axes, Vec::new());
    Some(maps)
}

/// A segment map applied as read-fonts does (piecewise linear; an empty map
/// is the identity, a single entry shifts).
#[cfg(test)]
fn apply_map(map: &[(f32, f32)], value: f32) -> f32 {
    match map {
        [] => value,
        [(from, to)] => value - from + to,
        _ => {
            if value <= map[0].0 { return value - map[0].0 + map[0].1; }
            let last = map[map.len() - 1];
            if value >= last.0 { return value - last.0 + last.1; }
            for pair in map.windows(2) {
                let ((a, b), (c, d)) = (pair[0], pair[1]);
                if value >= a && value <= c {
                    return if c > a { b + (d - b) * (value - a) / (c - a) } else { b };
                }
            }
            value
        }
    }
}

fn normalize(axis: Axis, value: f32) -> f32 {
    let value = value.clamp(axis.min.min(axis.max), axis.max.max(axis.min));
    if value < axis.default && axis.default > axis.min {
        (value - axis.default) / (axis.default - axis.min)
    } else if value > axis.default && axis.max > axis.default {
        (value - axis.default) / (axis.max - axis.default)
    } else { 0.0 }
}

fn f2dot14(value: f32) -> [u8; 2] {
    ((value * 16384.0).round().clamp(-32768.0, 32767.0) as i16).to_be_bytes()
}

/// A version 1 `avar` with these segment maps.
fn avar_v1(maps: &[Vec<(f32, f32)>]) -> Vec<u8> {
    let mut out = vec![0, 1, 0, 0, 0, 0];
    out.extend_from_slice(&(maps.len() as u16).to_be_bytes());
    for map in maps {
        out.extend_from_slice(&(map.len() as u16).to_be_bytes());
        for &(from, to) in map {
            out.extend_from_slice(&f2dot14(from));
            out.extend_from_slice(&f2dot14(to));
        }
    }
    out
}

/// Every axis's normalized coordinate at `settings` plus `wght` at
/// `weight`, after the face's `avar` (versions 1 and 2, through skrifa).
fn normalized_location(data: &[u8], index: u32, settings: &[([u8; 4], f32)], weight: f32) -> Option<Vec<f32>> {
    let font = cosmic_text::skrifa::FontRef::from_index(data, index).ok()?;
    let location = variation_location(&font, settings, weight);
    Some(location.coords().iter().map(|coord| coord.to_f32()).collect())
}

/// The one axis resolver for a face's used variation instance: `wght` at
/// `weight`, then the baked `settings` (later entries win), normalized
/// through the face's `avar` by skrifa. The face variants' bake
/// ([`normalized_location`]), their advances ([`located_hmtx`]) and the
/// `from-font` decoration metrics (MVAR, [`underline_metrics_at`]) all
/// resolve here, so glyphs and metrics share one instance.
fn variation_location(font: &cosmic_text::skrifa::FontRef<'_>, settings: &[([u8; 4], f32)], weight: f32)
    -> cosmic_text::skrifa::instance::Location {
    use cosmic_text::skrifa::{MetadataProvider, Tag};
    let list = std::iter::once((Tag::new(b"wght"), weight))
        .chain(settings.iter().map(|(tag, value)| (Tag::new(tag), *value)));
    let mut location = font.axes().location(list);
    apply_avar2_without_index_map(font, location.coords_mut());
    location
}

/// `avar` 2 whose `axisIndexMap` is present but empty (`mapCount` 0, as in
/// WPT `variable-gpos-avar2`'s font): no axis has an entry, so axis `i`
/// takes delta set `(0, i)`, as with no map at all (HarfBuzz maps an empty
/// `DeltaSetIndexMap` as the identity; read-fonts 0.37 fails the lookup and
/// skips every axis, leaving `CKRN` without its coupled `XKRN`/`YKRN`).
/// `coords` hold the `avar` 1 normalized location that skrifa returns then.
fn apply_avar2_without_index_map(font: &cosmic_text::skrifa::FontRef<'_>,
    coords: &mut [cosmic_text::skrifa::instance::NormalizedCoord]) {
    use cosmic_text::skrifa::raw::{TableProvider, tables::variations::{DeltaSetIndex, FloatItemDeltaTarget},
        types::F2Dot14};
    let Ok(avar) = font.avar() else { return };
    if avar.version().major < 2 { return; }
    let Some(Ok(map)) = avar.axis_index_map() else { return };
    if map.get(0).is_ok() { return; }
    let Some(Ok(store)) = avar.var_store() else { return };
    let input = coords.to_vec();
    for (inner, coord) in coords.iter_mut().enumerate() {
        let Ok(inner) = u16::try_from(inner) else { break };
        if let Ok(delta) = store.compute_float_delta(DeltaSetIndex { outer: 0, inner }, &input) {
            *coord = F2Dot14::from_f32(input[inner as usize].apply_float_delta(delta)).clamp(F2Dot14::MIN, F2Dot14::MAX);
        }
    }
}

/// The face's `hmtx` with each advance moved to the requested location.
/// The shaper takes advances (and `HVAR` deltas) at its `wght`-only
/// coordinates, so the difference between the requested location and the
/// `wght`-only one is written into the table. `None` when no advance moves.
fn located_hmtx(data: &[u8], index: u32, hhea: &[u8], hmtx: &[u8], settings: &[([u8; 4], f32)], weight: f32)
    -> Option<Vec<u8>> {
    use cosmic_text::skrifa::prelude::{GlyphId, MetadataProvider, Size};
    let count = be16(hhea, 34)? as usize;
    if hmtx.len() < count * 4 { return None; }
    let font = cosmic_text::skrifa::FontRef::from_index(data, index).ok()?;
    let shaped = variation_location(&font, &[], weight);
    let located = variation_location(&font, settings, weight);
    let shaped = font.glyph_metrics(Size::unscaled(), &shaped);
    let located = font.glyph_metrics(Size::unscaled(), &located);
    let mut out = hmtx.to_vec();
    let mut moved = false;
    for glyph in 0..count {
        let id = GlyphId::new(glyph as u32);
        let (Some(to), Some(from)) = (located.advance_width(id), shaped.advance_width(id)) else { continue };
        if (to - from).abs() < 0.5 { continue; }
        let at = glyph * 4;
        let advance = f32::from(be16(hmtx, at)?) + to - from;
        out[at..at + 2].copy_from_slice(&(advance.round().clamp(0.0, 65535.0) as u16).to_be_bytes());
        moved = true;
    }
    moved.then_some(out)
}

/// The variant's `avar`: each requested axis maps every coordinate to the
/// requested location (its `fvar` record is renamed `wght` with a 0..0
/// range, see [`requested_axes_as_weight`]), and `wght` maps the span
/// weight's normalized value to its location when the request moved it (an
/// `avar` 2 store couples axes; one-entry maps shift, as in read-fonts and
/// HarfBuzz). Other axes keep their segment maps for the slant and stretch
/// paths. `None` when the request does not move this face.
fn located_avar(axes: &[Axis], maps: &[Vec<(f32, f32)>], settings: &[([u8; 4], f32)], base: &[f32],
    located: &[f32], weight: f32) -> Option<Vec<u8>> {
    let moved = |index: usize| axis_moved(base, located, index);
    let requested = |index: usize| settings.iter().any(|(tag, _)| *tag == axes[index].tag);
    if !(0..axes.len()).any(|index| moved(index) && (requested(index) || axes[index].tag == *b"wght")) {
        return None;
    }
    let pinned = pinned_axes(axes, settings, base, located);
    let out: Vec<Vec<(f32, f32)>> = axes.iter().enumerate().map(|(index, axis)| {
        let to = located.get(index).copied().unwrap_or(0.0);
        if pinned[index] || requested(index) { vec![(-1.0, to), (0.0, to), (1.0, to)] }
        else if axis.tag == *b"wght" && moved(index) { vec![(normalize(*axis, weight), to)] }
        else { maps[index].clone() }
    }).collect();
    Some(avar_v1(&out))
}

fn axis_moved(base: &[f32], located: &[f32], index: usize) -> bool {
    (located.get(index).copied().unwrap_or(0.0) - base.get(index).copied().unwrap_or(0.0)).abs() > 1.0 / 16384.0
}

/// The non-`wght` axes a variant pins at its location: the requested ones,
/// and those the request moves through an `avar` 2 store (WPT
/// `variable-gpos-avar2`: `CKRN` drives `XKRN`/`YKRN`, whose GPOS kerning
/// deltas the shaper must see; the variant's `avar` is version 1, so the
/// coupling is baked here).
fn pinned_axes(axes: &[Axis], settings: &[([u8; 4], f32)], base: &[f32], located: &[f32]) -> Vec<bool> {
    axes.iter().enumerate().map(|(index, axis)| axis.tag != *b"wght"
        && (settings.iter().any(|(tag, _)| *tag == axis.tag) || axis_moved(base, located, index))).collect()
}

/// A copy of `fvar` whose requested axes are tagged `wght` with a 0..0
/// range. cosmic-text builds the shaper instance and the face metrics from
/// `wght` alone, and read-fonts 0.37 applies `avar` only to the axes a
/// location names, so a requested non-`wght` axis stayed at the default for
/// the shaper: its GPOS anchor and value deltas, `HVAR` advances and `MVAR`
/// metrics never applied (WPT `variable-gpos-m2b`: the `VM2B` mark anchor).
/// Tagged `wght`, the axis is named by every location the shaper, the
/// metrics and the rasterizer (which sets each `wght` axis to the glyph's
/// weight) build, normalizes to 0 within its 0..0 range, and the variant's
/// constant `avar` map puts it at the requested coordinate. Glyph data
/// indexes axes by position, so nothing else reads the tag.
fn requested_axes_as_weight(fvar: &[u8], pinned: &[bool]) -> Option<Vec<u8>> {
    let first = be16(fvar, 4)? as usize;
    let size = be16(fvar, 10)? as usize;
    let mut out = fvar.to_vec();
    let mut renamed = false;
    for (index, _) in pinned.iter().enumerate().filter(|(_, pinned)| **pinned) {
        let at = first + index * size;
        out.get_mut(at..at + 16)?.copy_from_slice(&[b'w', b'g', b'h', b't', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        renamed = true;
    }
    renamed.then_some(out)
}

fn f2dot14_bits(value: f32) -> i16 {
    (value * 16384.0).round().clamp(-32768.0, 32767.0) as i16
}

/// A copy of a GSUB/GPOS table with its `FeatureVariations` resolved at
/// `coords` (normalized, per `fvar` axis): the first matching record's
/// alternate feature tables replace the default ones and the variations
/// offset is cleared. cosmic-text hands the shaper only a `wght` location,
/// so the shaper never evaluates conditions on other axes itself (OpenType
/// 1.9 "FeatureVariations table"). `None` when the table has none or a
/// rewritten offset would not fit.
fn flatten_feature_variations(table: &[u8], coords: &[f32]) -> Option<Vec<u8>> {
    if be16(table, 0)? != 1 || be16(table, 2)? < 1 { return None; }
    let variations = be32(table, 10)? as usize;
    if variations == 0 { return None; }
    let feature_list = be16(table, 6)? as usize;
    let feature_count = be16(table, feature_list)? as usize;
    let coord = |axis: usize| f2dot14_bits(coords.get(axis).copied().unwrap_or(0.0));
    let matches = |set: usize| -> Option<bool> {
        if set == 0 { return Some(true); }
        let set = variations + set;
        for k in 0..be16(table, set)? as usize {
            let condition = set + be32(table, set + 2 + 4 * k)? as usize;
            // Unknown condition formats fail their set.
            if be16(table, condition)? != 1 { return Some(false); }
            let axis = be16(table, condition + 2)? as usize;
            let min = be16(table, condition + 4)? as i16;
            let max = be16(table, condition + 6)? as i16;
            if !(min..=max).contains(&coord(axis)) { return Some(false); }
        }
        Some(true)
    };
    let mut out = table.to_vec();
    out[10..14].copy_from_slice(&0u32.to_be_bytes());
    for r in 0..be32(table, variations + 4)? as usize {
        let record = variations + 8 + 8 * r;
        if !matches(be32(table, record)? as usize)? { continue; }
        let substitution = be32(table, record + 4)? as usize;
        if substitution == 0 { break; }
        let substitution = variations + substitution;
        for s in 0..be16(table, substitution + 4)? as usize {
            let entry = substitution + 6 + 6 * s;
            let feature = be16(table, entry)? as usize;
            if feature >= feature_count { continue; }
            let alternate = substitution + be32(table, entry + 2)? as usize;
            let lookups = be16(table, alternate + 2)? as usize;
            let body = table.get(alternate + 2..alternate + 4 + 2 * lookups)?;
            if out.len() % 2 == 1 { out.push(0); }
            let offset = u16::try_from(out.len().checked_sub(feature_list)?).ok()?;
            // Feature parameters are dropped with the alternate's offset base.
            out.extend_from_slice(&[0, 0]);
            out.extend_from_slice(body);
            let at = feature_list + 2 + 6 * feature + 4;
            out[at..at + 2].copy_from_slice(&offset.to_be_bytes());
        }
        break;
    }
    Some(out)
}

/// The face bytes for a variant, or `None` when neither the language nor
/// any axis changes this face.
fn variant_bytes(data: &[u8], index: u32, language: u32, settings: &[([u8; 4], f32)], weight: f32)
    -> Option<Vec<u8>> {
    let (version, tables) = face_tables(data, index)?;
    let size: usize = tables.iter().map(|(_, table)| table.len()).sum();
    let mut changed: Vec<([u8; 4], Cow<'_, [u8]>)> = Vec::new();
    if language != 0 && size <= MAX_LANGUAGE_VARIANT_BYTES {
        for tag in [*b"GSUB", *b"GPOS"] {
            if let Some(table) = tables.iter().find(|(found, _)| *found == tag)
                .and_then(|(_, table)| select_language(table, language.to_be_bytes())) {
                changed.push((tag, Cow::Owned(table)));
            }
        }
    }
    if !settings.is_empty() && size <= MAX_AXIS_VARIANT_BYTES {
        let fvar = tables.iter().find(|(tag, _)| tag == b"fvar").map(|(_, table)| *table);
        let avar = tables.iter().find(|(tag, _)| tag == b"avar").map(|(_, table)| *table);
        let maps = fvar.and_then(fvar_axes).and_then(|axes| {
            let maps = match avar { Some(avar) => segment_maps(avar, axes.len())?, None => vec![Vec::new(); axes.len()] };
            Some((axes, maps))
        });
        let base = normalized_location(data, index, &[], weight);
        let located = normalized_location(data, index, settings, weight);
        if let (Some((axes, maps)), Some(base), Some(located)) = (maps, base, located)
            && let Some(table) = located_avar(&axes, &maps, settings, &base, &located, weight) {
            changed.push((*b"avar", Cow::Owned(table)));
            // With the requested axes renamed, the shaper's location reaches
            // them, so its `HVAR` advances are already located; otherwise
            // the advances are moved in `hmtx`.
            let pinned = pinned_axes(&axes, settings, &base, &located);
            match fvar.and_then(|fvar| requested_axes_as_weight(fvar, &pinned)) {
                Some(renamed) => changed.push((*b"fvar", Cow::Owned(renamed))),
                None => {
                    let table = |wanted: &[u8; 4]| tables.iter().find(|(tag, _)| tag == wanted).map(|(_, table)| *table);
                    if let (Some(hhea), Some(hmtx)) = (table(b"hhea"), table(b"hmtx"))
                        && let Some(advances) = located_hmtx(data, index, hhea, hmtx, settings, weight) {
                        changed.push((*b"hmtx", Cow::Owned(advances)));
                    }
                }
            }
            for tag in [*b"GSUB", *b"GPOS"] {
                let current = changed.iter().position(|(found, _)| *found == tag);
                let source: &[u8] = match current {
                    Some(at) => &changed[at].1,
                    None => match tables.iter().find(|(found, _)| *found == tag) {
                        Some((_, table)) => table,
                        None => continue,
                    },
                };
                if let Some(flat) = flatten_feature_variations(source, &located) {
                    match current {
                        Some(at) => changed[at].1 = Cow::Owned(flat),
                        None => changed.push((tag, Cow::Owned(flat))),
                    }
                }
            }
        }
    }
    if changed.is_empty() { return None; }
    let mut out: Vec<([u8; 4], Cow<'_, [u8]>)> = tables.iter()
        .filter(|(tag, _)| !changed.iter().any(|(replaced, _)| replaced == tag))
        .map(|(tag, table)| (*tag, Cow::Borrowed(*table))).collect();
    out.extend(changed);
    Some(build_sfnt(version, out))
}

/// Whether face data has a variation axis `tag`.
fn has_axis(data: &[u8], index: u32, tag: [u8; 4]) -> bool {
    face_tables(data, index).and_then(|(_, tables)| tables.iter().find(|(found, _)| found == b"fvar")
        .and_then(|(_, fvar)| fvar_axes(fvar))).is_some_and(|axes| axes.iter().any(|axis| axis.tag == tag))
}

/// Built variant bytes shared across font systems, keyed by the source
/// bytes' address, length and a sample hash plus the request.
struct BytesEntry { key: (usize, usize, u64, u32, u32, String), bytes: Option<Arc<Vec<u8>>> }
static BYTES: Mutex<Vec<BytesEntry>> = Mutex::new(Vec::new());

fn sample_hash(data: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    data[..data.len().min(256)].hash(&mut hasher);
    data[data.len().saturating_sub(256)..].hash(&mut hasher);
    hasher.finish()
}

fn cached_variant_bytes(data: &[u8], index: u32, language: u32, settings: &[([u8; 4], f32)], weight: f32,
    name: &str) -> Option<Arc<Vec<u8>>> {
    let key = (data.as_ptr() as usize, data.len(), sample_hash(data), index, language,
        format!("{name}@{weight}"));
    let mut cache = BYTES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(entry) = cache.iter().find(|entry| entry.key == key) { return entry.bytes.clone(); }
    let bytes = variant_bytes(data, index, language, settings, weight).map(Arc::new);
    if cache.len() >= 64 { cache.remove(0); }
    cache.push(BytesEntry { key, bytes: bytes.clone() });
    bytes
}

/// The settings a span's face bakes: the explicit list, plus `opsz` at the
/// used size under `font-optical-sizing: auto` (css-fonts-4 §7.2) for a web
/// face that has the axis. Installed faces keep their default optical size.
fn span_settings(fonts: &FontSystem, physical: fontdb::ID, attrs: &AttrsOwned, used_px: f32)
    -> Vec<([u8; 4], f32)> {
    let features = &attrs.font_features;
    // css-fonts-4 §7.1 order: the `font-stretch` width, then the
    // `@font-face` descriptor's settings, then the property's; later
    // entries win. A face whose width instances keep their advances takes
    // `font-stretch` on the raster path instead (`width_axis`).
    let stretch = super::family_selection::requested_stretch(&attrs.as_attrs());
    let width = super::family_selection::variant_width(fonts, physical, stretch);
    let mut settings: Vec<([u8; 4], f32)> = width.map(|width| (*b"wdth", width)).into_iter().collect();
    settings.extend(baked_settings(&super::family_selection::css_face_variation_settings(physical)));
    settings.extend(interned_variations(marker(features, VARIATIONS_MARKER))
        .map(|list| list.to_vec()).unwrap_or_default());
    if width.is_none() && super::feature_selection::axis_request(features).stretch.is_some() {
        settings.retain(|(tag, _)| tag != b"wdth");
    }
    if marker(features, NO_OPTICAL_SIZING_MARKER) == 0 && !settings.iter().any(|(tag, _)| tag == b"opsz")
        && used_px.is_finite() && used_px > 0.0 && super::family_selection::is_css_face(physical)
        && fonts.db().with_face_data(physical, |data, index| has_axis(data, index, *b"opsz")).unwrap_or(false) {
        settings.push((*b"opsz", (used_px * 100.0).round() / 100.0));
    }
    settings
}

/// Binds `attrs` (shaped by face `physical`, at `used_px` CSS pixels) to its
/// face variant when the span requests a language system or axes the face
/// has. Returns the variant's face id.
pub(crate) fn bind_variant(fonts: &mut FontSystem, physical: fontdb::ID, attrs: &AttrsOwned, used_px: f32)
    -> Option<(fontdb::ID, String)> {
    let language = marker(&attrs.font_features, LANGUAGE_MARKER);
    let settings = span_settings(fonts, physical, attrs, used_px);
    if language == 0 && settings.is_empty() { return None; }
    let mut name = format!("{}{physical:?}:x:{language:08x}", super::family_selection::INTERNAL_FAMILY);
    for (tag, value) in &settings {
        name.push_str(&format!(":{}={value}", String::from_utf8_lossy(tag)));
    }
    let weight = attrs.weight;
    let existing = fonts.db().faces().find(|face| face.weight == weight
        && face.families.first().is_some_and(|(family, _)| *family == name)).map(|face| face.id);
    let id = match existing {
        Some(id) => id,
        None => {
            let bytes = fonts.db().with_face_data(physical, |data, index|
                cached_variant_bytes(data, index, language, &settings, weight.0 as f32, &name)).flatten()?;
            let mut info = fonts.db().face(physical)?.clone();
            info.id = fontdb::ID::dummy();
            info.source = fontdb::Source::Binary(bytes);
            info.index = 0;
            info.families = vec![(name.clone(), fontdb::Language::English_UnitedStates)];
            info.weight = weight;
            fonts.db_mut().push_face_info(info)
        }
    };
    Some((id, name))
}

/// The physical face a variant was made from, if `id` is one.
pub(crate) fn variant_origin(fonts: &FontSystem, id: fontdb::ID) -> Option<String> {
    let face = fonts.db().face(id)?;
    let (name, _) = face.families.first()?;
    let rest = name.strip_prefix(super::family_selection::INTERNAL_FAMILY)?;
    let (origin, _) = rest.split_once(":x:")?;
    Some(origin.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WPT `text-decoration-thickness-from-font-variable` and
    /// `text-underline-position-from-font-variable`: the MVAR `unds`/`undo`
    /// deltas of `UnderlineTest-VF` apply at the run's `UNDS`/`UNDO` axes.
    #[test]
    fn variable_underline_metrics_apply_mvar_deltas_at_the_used_axes() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data/wpt/wpt/css/css-text-decor/resources/UnderlineTest-VF.ttf");
        let Ok(data) = std::fs::read(path) else { return };
        let mut database = cosmic_text::fontdb::Database::new();
        database.load_font_data(data);
        let family = database.faces().next().unwrap().families[0].0.clone();
        let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), database);
        let attrs = cosmic_text::Attrs::new().family(cosmic_text::Family::Name(&family));
        let at = |fonts: &mut FontSystem, tag: &[u8; 4], value: f32| {
            let mut features = FontFeatures::new();
            features.set(VARIATIONS_MARKER, intern_variations(&[(*tag, value)]));
            variable_underline_metrics(fonts, &attrs, Some(&features), 16.0).unwrap()
        };
        let (_, thin) = at(&mut fonts, b"UNDS", 1.0);
        let (_, thick) = at(&mut fonts, b"UNDS", 1000.0);
        assert!(thick > thin * 2.0, "unds grows the thickness: {thin} -> {thick}");
        let (close, _) = at(&mut fonts, b"UNDO", 1.0);
        let (far, _) = at(&mut fonts, b"UNDO", 1000.0);
        assert!(far.abs() > close.abs(), "undo moves the underline away from the baseline: {close} -> {far}");
        assert!(variable_underline_metrics(&mut fonts, &attrs, Some(&FontFeatures::new()), 16.0).is_none(),
            "no baked axes: the default-instance path");
        assert!(variable_underline_metrics(&mut fonts, &attrs, None, 16.0).is_none());
    }

    /// A variable font whose MVAR `unds` varies with `wght` alone: the used
    /// weight moves the `from-font` thickness with no
    /// `font-variation-settings` (SF Armenian Rounded has only a `wght`
    /// axis, default 400, with `unds`/`undo` deltas). At the default weight
    /// the default-instance lookup stands (`None`).
    #[test]
    fn variable_underline_metrics_follow_a_wght_only_mvar() {
        let Ok(data) = std::fs::read("/System/Library/Fonts/SFArmenianRounded.ttf") else {
            eprintln!("skipped: SF Armenian Rounded (a wght-only MVAR face) is not installed");
            return;
        };
        let mut database = cosmic_text::fontdb::Database::new();
        database.load_font_data(data);
        let Some(family) = database.faces().next().map(|face| face.families[0].0.clone()) else {
            eprintln!("skipped: SF Armenian Rounded did not load");
            return;
        };
        let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), database);
        let at = |fonts: &mut FontSystem, weight: u16| {
            let attrs = cosmic_text::Attrs::new().family(cosmic_text::Family::Name(&family))
                .weight(cosmic_text::Weight(weight));
            variable_underline_metrics(fonts, &attrs, Some(&FontFeatures::new()), 16.0)
        };
        assert!(at(&mut fonts, 400).is_none(), "the default instance keeps the old lookup");
        let (Some((_, light)), Some((_, heavy))) = (at(&mut fonts, 100), at(&mut fonts, 900)) else {
            eprintln!("skipped: this SF Armenian Rounded has no wght axis off 400");
            return;
        };
        if heavy == light {
            eprintln!("skipped: this SF Armenian Rounded's MVAR does not vary unds with wght");
            return;
        }
        assert!(heavy > light, "unds follows wght: {light} -> {heavy}");
        // `font_underline_thickness_ratio` (the path an `auto`/`from-font`
        // thickness takes without baked axes) reads the queried face through
        // `underline_metrics_at` with no settings: the same MVAR values.
        let id = fonts.db().faces().next().unwrap().id;
        let direct = |fonts: &mut FontSystem, weight: u16|
            underline_metrics_at(fonts, id, cosmic_text::Weight(weight), &[]).map(|(_, t)| t);
        assert_eq!(direct(&mut fonts, 400), None, "the default instance keeps swash's lookup");
        assert_eq!(direct(&mut fonts, 100), Some(light));
        assert_eq!(direct(&mut fonts, 900), Some(heavy));
        let mut fonts_b = fonts;
        let attrs = cosmic_text::Attrs::new().family(cosmic_text::Family::Name(&family))
            .weight(cosmic_text::Weight(900));
        assert_eq!(variable_underline_metrics(&mut fonts_b, &attrs, None, 16.0).map(|(_, t)| t), Some(heavy),
            "no feature list at all takes the same path");
    }

    #[test]
    fn bcp47_maps_to_opentype_language_systems() {
        let tag = |value: &str| opentype_language(value).to_be_bytes();
        assert_eq!(&tag("tr"), b"TRK ");
        assert_eq!(&tag("TR-cy"), b"TRK ");
        assert_eq!(&tag("zh-Hans"), b"ZHS ");
        assert_eq!(&tag("zh-Hant-TW"), b"ZHT ");
        assert_eq!(&tag("zh-HK"), b"ZHH ");
        assert_eq!(&tag("ja"), b"JAN ");
        assert_eq!(opentype_language("en"), 0);
        assert_eq!(opentype_language("x-unknown"), 0);
        assert_eq!(&override_language("TRK").to_be_bytes(), b"TRK ");
        assert_eq!(override_language("TOOLONG"), 0);
    }

    #[test]
    fn segment_maps_apply_like_read_fonts() {
        assert_eq!(apply_map(&[], 0.25), 0.25);
        assert_eq!(apply_map(&[(0.0, 0.5)], 0.0), 0.5);
        let map = [(-1.0, -1.0), (0.0, 0.0), (0.5, 0.75), (1.0, 1.0)];
        assert!((apply_map(&map, 0.25) - 0.375).abs() < 1e-6);
        let axis = Axis { tag: *b"opsz", min: 6.0, default: 12.0, max: 128.0 };
        assert_eq!(normalize(axis, 12.0), 0.0);
        assert_eq!(normalize(axis, 6.0), -1.0);
        assert_eq!(normalize(axis, 500.0), 1.0);
    }

    /// A GSUB with a `latn` script whose default LangSys differs from TRK's.
    fn gsub_with_languages() -> Vec<u8> {
        let mut table = vec![0, 1, 0, 0, 0, 10, 0, 0, 0, 0];
        // ScriptList at 10: one record `latn` → script at +8.
        table.extend_from_slice(&[0, 1]);
        table.extend_from_slice(b"latn");
        table.extend_from_slice(&[0, 8]);
        // Script at 18: default at +16, two LangSys records.
        table.extend_from_slice(&[0, 16, 0, 2]);
        table.extend_from_slice(b"DEU ");
        table.extend_from_slice(&[0, 22]);
        table.extend_from_slice(b"TRK ");
        table.extend_from_slice(&[0, 28]);
        // Three LangSys (6 bytes each, no features).
        for _ in 0..3 { table.extend_from_slice(&[0, 0, 0xff, 0xff, 0, 0]); }
        table
    }

    #[test]
    fn language_selection_points_the_default_langsys_at_the_language() {
        let table = gsub_with_languages();
        let selected = select_language(&table, *b"TRK ").unwrap();
        assert_eq!(be16(&selected, 18), Some(28));
        assert_eq!(be16(&table, 18), Some(16), "the source table is unchanged");
        assert!(select_language(&table, *b"JAN ").is_none(), "an unlisted language keeps the face");
        assert!(select_language(&selected, *b"TRK ").is_none(), "already the default");
    }

    #[test]
    fn rebuilt_sfnt_keeps_every_table() {
        let tables = vec![(*b"head", Cow::Borrowed(&[1u8, 2, 3][..])), (*b"GSUB", Cow::Owned(gsub_with_languages()))];
        let font = build_sfnt(0x0001_0000, tables);
        let (version, parsed) = face_tables(&font, 0).unwrap();
        assert_eq!(version, 0x0001_0000);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].0, *b"GSUB");
        assert_eq!(parsed[1], (*b"head", &[1u8, 2, 3][..]));
        let avar = avar_v1(&[vec![(0.0, 0.5)], vec![(-1.0, -1.0), (0.0, 0.0), (1.0, 1.0)]]);
        assert_eq!(segment_maps(&avar, 2).unwrap(), vec![vec![(0.0, 0.5)], vec![(-1.0, -1.0), (0.0, 0.0), (1.0, 1.0)]]);
    }

    /// A variant baked from a face with a real `wght` axis has duplicate
    /// `wght` records once its requested axes are renamed. The location the
    /// shaper builds from `wght` alone (read-fonts normalizes every record
    /// with that tag) must equal the requested one on every axis: the real
    /// `wght` at the span weight, the renamed `wdth`/`opsz` at theirs
    /// (`requested_axes_as_weight`; RobotoExtremo has wght, wdth and opsz).
    #[test]
    fn renamed_axes_put_the_wght_only_location_at_the_request() {
        use cosmic_text::skrifa::{MetadataProvider, Tag};
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data/wpt/wpt/css/css-fonts/support/fonts/RobotoExtremo-VF.subset.ttf");
        let data = std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let settings = [(*b"wdth", 125.0), (*b"opsz", 144.0)];
        for weight in [400.0, 700.0] {
            let bytes = variant_bytes(&data, 0, 0, &settings, weight).expect("the request moves the face");
            let variant = cosmic_text::skrifa::FontRef::from_index(&bytes, 0).unwrap();
            let tags: Vec<_> = variant.axes().iter().map(|axis| axis.tag()).collect();
            assert!(tags.iter().filter(|tag| **tag == Tag::new(b"wght")).count() >= 3, "{tags:?}");
            let shaped = variant.axes().location([(Tag::new(b"wght"), weight)]);
            let original = cosmic_text::skrifa::FontRef::from_index(&data, 0).unwrap();
            let wanted = variation_location(&original, &settings, weight);
            for (got, want) in shaped.coords().iter().zip(wanted.coords()) {
                assert!((got.to_f32() - want.to_f32()).abs() < 2.0 / 16384.0,
                    "weight {weight}: {:?} vs {:?}", shaped.coords(), wanted.coords());
            }
        }
    }

    /// The shaper sees an `avar` 2 coupled axis of a baked variant: in WPT
    /// `variable-gpos-avar2`'s font, `CKRN` drives `XKRN`/`YKRN`, and GPOS
    /// kerning moves the second cross by them. Shaped through cosmic-text
    /// (whose instance is built from `wght` alone), the variant for `CKRN`
    /// 1 places the second glyph as the variant for `XKRN`/`YKRN` 1 does,
    /// and not as the default instance does.
    #[test]
    fn a_baked_avar2_axis_moves_gpos_kerning_in_the_shaper() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data/wpt/wpt/css/css-fonts/resources/avar2_kern_test.ttf");
        let data = std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let shaped = |bytes: Vec<u8>| {
            let mut database = cosmic_text::fontdb::Database::new();
            database.load_font_data(bytes);
            let family = database.faces().next().unwrap().families[0].0.clone();
            let mut fonts = FontSystem::new_with_locale_and_db("en-US".into(), database);
            let mut buffer = cosmic_text::Buffer::new(&mut fonts, cosmic_text::Metrics::new(50.0, 100.0));
            buffer.set_text("\u{2316}\u{2316}", &cosmic_text::Attrs::new().family(cosmic_text::Family::Name(&family)),
                cosmic_text::Shaping::Advanced, None);
            buffer.shape_until_scroll(&mut fonts, false);
            let run = buffer.layout_runs().next().unwrap();
            let glyph = &run.glyphs[1];
            (glyph.x + glyph.x_offset * 50.0, glyph.y + glyph.y_offset * 50.0)
        };
        let plain = shaped(data.clone());
        let coupled = shaped(variant_bytes(&data, 0, 0, &[(*b"CKRN", 1.0)], 400.0).expect("CKRN moves the face"));
        let explicit = shaped(variant_bytes(&data, 0, 0, &[(*b"XKRN", 1.0), (*b"YKRN", 1.0)], 400.0).expect("moves"));
        eprintln!("plain {plain:?} coupled {coupled:?} explicit {explicit:?}");
        assert_ne!(explicit, plain, "XKRN/YKRN kern");
        assert_eq!(coupled, explicit, "CKRN kerns through avar 2 as XKRN/YKRN");
    }
}
