use cosmic_text::{Attrs, AttrsOwned, Font, FontMatchKey, FontSystem, Weight};
use std::sync::{Arc, Weak};
use webcanvas::fonts::{FontSynthesis, GlyphRasterOptions};

pub(super) const INTERNAL_FAMILY: &str = "\0webcore-face:";

/// The request before CSS face binding changes the backend weight/style.
/// Numeric precision remains that of the current font matching API.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FontRequest {
    pub weight: Weight,
    pub style: cosmic_text::Style,
    pub synthesis: FontSynthesis,
    /// The `slnt` axis request, in hundredths: from the `oblique <angle>`
    /// (clamped to the face's descriptor range) and from an explicit
    /// `font-variation-settings` `slnt` (axis-clamped only), css-fonts-4 §7.1.
    pub axes: super::feature_selection::AxisRequest,
}

impl FontRequest {
    pub(crate) fn from_attrs(attrs: &Attrs<'_>, synthesis: FontSynthesis) -> Self {
        let mut axes = super::feature_selection::axis_request(&attrs.font_features);
        if axes.stretch.is_none() && attrs.stretch != fontdb::Stretch::Normal {
            axes.stretch = Some((stretch_percent(attrs.stretch) * 100.0).round() as u16);
        }
        Self { weight: attrs.weight, style: attrs.style, synthesis, axes }
    }

    /// The requested `font-stretch` percentage.
    fn stretch(self) -> f32 {
        self.axes.stretch.map_or(100.0, |value| f32::from(value) / 100.0)
    }
}

/// The `font-stretch` percentage a span requests (its stretch marker, else
/// its `Stretch` keyword).
pub(crate) fn requested_stretch(attrs: &Attrs<'_>) -> f32 {
    FontRequest::from_attrs(attrs, FontSynthesis::default()).stretch()
}

/// A `Stretch` keyword's CSS percentage.
fn stretch_percent(stretch: fontdb::Stretch) -> f32 {
    use fontdb::Stretch::*;
    match stretch {
        UltraCondensed => 50.0, ExtraCondensed => 62.5, Condensed => 75.0, SemiCondensed => 87.5,
        Normal => 100.0, SemiExpanded => 112.5, Expanded => 125.0, ExtraExpanded => 150.0,
        UltraExpanded => 200.0,
    }
}

/// A face's axis range as `(min, max)`, if it has the axis.
fn font_axis(font: &swash::FontRef<'_>, tag: &[u8; 4]) -> Option<(f32, f32)> {
    font.variations().find_by_tag(swash::Tag::from_be_bytes(*tag))
        .map(|axis| (axis.min_value(), axis.max_value()))
}

/// A face's `slnt` axis range as `(min, max)`, if it has one.
fn slant_axis(font: &swash::FontRef<'_>) -> Option<(f32, f32)> {
    font_axis(font, b"slnt")
}

/// The face's `wdth` axis, when moving along it leaves the advances of
/// common glyphs unchanged. cosmic-text shapes with the `wght` axis only, so
/// a width instance that changes advances would overlap or gap its glyphs;
/// such faces keep their default width.
fn width_axis(font: &swash::FontRef<'_>) -> Option<(f32, f32)> {
    let (min, max) = font_axis(font, b"wdth")?;
    // The first glyphs of the font (a subset keeps only a few), up to 64.
    let glyphs: Vec<u16> = (1..font.metrics(&[]).glyph_count.min(65)).collect();
    let plain = font.glyph_metrics(&[]);
    let invariant = [min, max].iter().all(|&value| {
        let coords: Vec<_> = font.variations()
            .normalized_coords([(swash::Tag::from_be_bytes(*b"wdth"), value)]).collect();
        let varied = font.glyph_metrics(&coords);
        glyphs.iter().all(|&glyph| (varied.advance_width(glyph) - plain.advance_width(glyph)).abs() < 0.01)
    });
    invariant.then_some((min, max))
}

/// A `font-stretch` descriptor as a sorted percentage range (`auto` or none:
/// the `wdth` axis, else the file's own width).
fn descriptor_stretch_range(raw: Option<&str>, axis: Option<(f32, f32)>, file: fontdb::Stretch) -> [f32; 2] {
    let values: Vec<f32> = raw.unwrap_or("auto").split_whitespace().filter_map(|token| {
        if let Some(percent) = token.strip_suffix('%') { return percent.parse().ok(); }
        Some(match token.to_ascii_lowercase().as_str() {
            "ultra-condensed" => 50.0, "extra-condensed" => 62.5, "condensed" => 75.0,
            "semi-condensed" => 87.5, "normal" => 100.0, "semi-expanded" => 112.5,
            "expanded" => 125.0, "extra-expanded" => 150.0, "ultra-expanded" => 200.0,
            _ => return None,
        })
    }).collect();
    match values.as_slice() {
        [value] => [*value, *value],
        [a, b, ..] => [a.min(*b), a.max(*b)],
        _ => axis.map_or_else(|| { let own = stretch_percent(file); [own, own] }, |(min, max)| [min, max]),
    }
}

/// A face's style for §5.2 matching: italic, or a range of oblique angles
/// (`normal` is `oblique 0deg`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum StyleRange {
    Italic,
    Oblique([f32; 2]),
}

/// A `font-style` descriptor's [`StyleRange`] (`auto` or none: the `slnt`
/// axis as angles, else the file's style).
fn descriptor_style_range(raw: Option<&str>, slant: Option<(f32, f32)>, file: cosmic_text::Style) -> StyleRange {
    let normalized = raw.and_then(|value| crate::css::font_face::normalize_font_style(value, true));
    let mut parts = normalized.as_deref().unwrap_or("auto").split_whitespace();
    match parts.next() {
        Some("italic") => StyleRange::Italic,
        Some("normal") => StyleRange::Oblique([0.0, 0.0]),
        Some("oblique") => {
            let angles: Vec<f32> = parts.filter_map(crate::css::calc::parse_css_angle_deg).collect();
            StyleRange::Oblique(match angles.as_slice() {
                [] => [14.0, 14.0],
                [angle] => [*angle, *angle],
                [a, b, ..] => [a.min(*b), a.max(*b)],
            })
        }
        _ => match (slant, file) {
            (Some((min, max)), _) => StyleRange::Oblique([-max, -min]),
            (None, cosmic_text::Style::Italic) => StyleRange::Italic,
            (None, cosmic_text::Style::Oblique) => StyleRange::Oblique([14.0, 14.0]),
            (None, cosmic_text::Style::Normal) => StyleRange::Oblique([0.0, 0.0]),
        },
    }
}

/// css-fonts-4 §5.2 step 4a: the rank of a face's stretch range for the
/// desired percentage (lower is better): inside the range, then narrower
/// widths for a desired value at or below 100% (wider ones above it), each
/// nearest first, then the other direction.
fn stretch_rank(desired: f32, [low, high]: [f32; 2]) -> (u8, f32) {
    let value = desired.clamp(low, high);
    if value == desired { return (0, 0.0); }
    let preferred = if desired <= 100.0 { value < desired } else { value > desired };
    (if preferred { 1 } else { 2 }, (value - desired).abs())
}

/// css-fonts-4 §5.2 step 4b: the rank of a face's style for an italic
/// request (`None`) or an oblique angle (normal is `oblique 0deg`).
fn style_rank(desired: Option<f32>, face: StyleRange) -> (u8, f32) {
    let Some(angle) = desired else {
        // Italic faces first, then the order of `oblique 14deg`.
        return match face {
            StyleRange::Italic => (0, 0.0),
            oblique => { let (tier, distance) = style_rank(Some(14.0), oblique); (tier + 1, distance) }
        };
    };
    // csswg-drafts#9389: an oblique request does not fall back to an italic
    // face before every oblique or normal one (WPT `italic-oblique-fallback`).
    let StyleRange::Oblique([low, high]) = face else { return (5, 0.0); };
    let value = angle.clamp(low, high);
    if value == angle { return (0, 0.0); }
    let distance = (value - angle).abs();
    if angle >= 11.0 {
        // At or above the angle ascending, then smaller positive angles
        // descending; italic; then zero or negative angles descending.
        if value > angle { (1, distance) } else if value > 0.0 { (2, distance) } else { (4, -value) }
    } else if angle >= 0.0 {
        // Smaller positive angles descending, then larger ones ascending.
        if value > 0.0 && value < angle { (1, distance) } else if value > angle { (2, distance) } else { (4, -value) }
    } else if angle <= -11.0 {
        if value < angle { (1, distance) } else if value < 0.0 { (2, distance) } else { (4, value) }
    } else if value < 0.0 && value > angle { (1, distance) } else if value < angle { (2, distance) } else { (4, value) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FaceCapabilitySource {
    Installed,
    CssDescriptor,
}

/// Declared CSS capabilities are independent of the physical font instance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FaceCapabilities {
    pub source: FaceCapabilitySource,
    pub weight_range: [f32; 2],
    pub style: cosmic_text::Style,
    pub weight_axis: Option<[f32; 2]>,
    pub auto_weight: bool,
    /// The `slnt` values an oblique request may use: the face's axis range
    /// intersected with its `font-style` descriptor (`oblique A B` allows
    /// -B..-A, `normal` only 0, `auto` or none the whole axis). `None`
    /// without a `slnt` axis or for a `normal`/`italic` descriptor.
    pub slant_range: Option<[f32; 2]>,
    /// The face's whole `slnt` axis, for explicit `font-variation-settings`.
    pub slant_axis: Option<[f32; 2]>,
    /// The `wdth` values (percent) a `font-stretch` request may use: the
    /// axis within the `font-stretch` descriptor range, for web faces only.
    pub width_range: Option<[f32; 2]>,
    /// The `slnt` value (hundredths) of the face's `font-variation-settings`
    /// descriptor; the property's own `slnt` overrides it (css-fonts-4 §7.1
    /// steps 6 and 10).
    pub descriptor_slant: Option<i16>,
}

impl FaceCapabilities {
    /// `file_weight` is the face's own (OS/2) weight, which a web face
    /// without a `font-weight` descriptor (or with `auto`) keeps for bold
    /// synthesis: Lato-Bold under `font-weight: bold` is not emboldened again
    /// (css-fonts-4 §4.4 `auto`; WPT `font-synthesis-weight-webfont-bold`).
    fn from_face(face: &fontdb::FaceInfo, declaration: Option<&crate::css::FontFaceDecl>,
        weight_axis: Option<(f32, f32)>, file_weight: Option<f32>, slant_axis: Option<(f32, f32)>,
        width_axis: Option<(f32, f32)>) -> Self {
        let weight_axis = weight_axis.map(|(min, max)| [min, max]);
        let Some(declaration) = declaration else {
            let weight = f32::from(face.weight.0);
            return Self { source: FaceCapabilitySource::Installed,
                weight_range: weight_axis.unwrap_or([weight, weight]), style: face.style,
                weight_axis, auto_weight: false, slant_range: slant_axis.map(|(min, max)| [min, max]),
                slant_axis: slant_axis.map(|(min, max)| [min, max]), width_range: None,
                descriptor_slant: None };
        };
        let normal = f32::from(Weight::NORMAL.0);
        let raw = declaration.weight.as_deref();
        let auto_weight = raw.is_some_and(|value| crate::css::syntax::keyword_eq(value, "auto"));
        // FontFaceDecl stores checked, normalized descriptor components.
        let values: Option<Vec<_>> = raw.into_iter().flat_map(str::split_whitespace)
            .map(crate::css::font::parse_absolute_font_weight_number).collect();
        let weight_range = match values.as_deref() {
            Some([value]) => [*value, *value],
            Some([min, max]) => [min.min(*max), min.max(*max)],
            _ if raw.is_none() || auto_weight => {
                let own = file_weight.unwrap_or(normal);
                weight_axis.unwrap_or([own, own])
            }
            _ => [normal, normal],
        };
        let normalized = declaration.style.as_deref()
            .and_then(|value| crate::css::font_face::normalize_font_style(value, true));
        let style = normalized.as_deref()
            .map_or(cosmic_text::Style::Normal, |value| match value.split_whitespace().next() {
                Some("italic") => cosmic_text::Style::Italic,
                Some("oblique") => cosmic_text::Style::Oblique,
                _ => cosmic_text::Style::Normal,
            });
        // css-fonts-4 §4.2: the descriptor's oblique angles bound the axis
        // (a slnt value is the negated angle); `auto` or none leaves it free.
        let slant_range = slant_axis.and_then(|(min, max)| {
            let mut parts = normalized.as_deref().unwrap_or("auto").split_whitespace();
            let [low, high] = match parts.next() {
                Some("italic" | "normal") => return None,
                Some("oblique") => {
                    let angles: Vec<f32> = parts.filter_map(crate::css::calc::parse_css_angle_deg).collect();
                    match angles.as_slice() {
                        [] => [-14.0, -14.0],
                        [angle] => [-angle, -angle],
                        [a, b, ..] => [-a.max(*b), -a.min(*b)],
                    }
                }
                _ => [min, max],
            };
            let (low, high) = (low.max(min), high.min(max));
            (low <= high).then_some([low, high])
        });
        let width_range = width_axis.and_then(|(min, max)| {
            let [low, high] = descriptor_stretch_range(declaration.stretch.as_deref(), Some((min, max)),
                face.stretch);
            let (low, high) = (low.max(min), high.min(max));
            (low <= high).then_some([low, high])
        });
        let descriptor_slant = declaration.variation_settings.as_deref()
            .and_then(crate::css::font::parse_variation_settings_checked)
            .and_then(|settings| settings.into_iter().rev().find(|(tag, _)| tag == "slnt"))
            .map(|(_, value)| (value * 100.0).round().clamp(-9000.0, 9000.0) as i16);
        Self { source: FaceCapabilitySource::CssDescriptor, weight_range, style,
            weight_axis, auto_weight, slant_range, slant_axis: slant_axis.map(|(min, max)| [min, max]),
            width_range, descriptor_slant }
    }

    /// The `wdth` axis value this face uses for `request`, in hundredths.
    fn width_axis_value(self, request: FontRequest) -> Option<u16> {
        let [low, high] = self.width_range?;
        let value = request.stretch().clamp(low, high);
        (value != 100.0).then(|| (value * 100.0).round() as u16)
    }

    /// The `slnt` axis value this face uses for `request`, in hundredths.
    fn slant_axis_value(self, request: FontRequest) -> Option<i16> {
        let axis = self.slant_axis?;
        let explicit = request.axes.explicit.or(self.descriptor_slant)
            .map(|value| (f32::from(value) / 100.0).clamp(axis[0], axis[1]));
        let value = explicit.or_else(|| self.style_slant(request))?;
        (explicit.is_some() || value != 0.0).then(|| (value * 100.0).round() as i16)
    }

    /// The `slnt` value an oblique request takes from this face's descriptor range.
    /// A normal request is `oblique 0deg`, so an oblique-range face clamps 0
    /// into its range; an italic request uses an oblique face at 14deg.
    fn style_slant(self, request: FontRequest) -> Option<f32> {
        let range = self.slant_range?;
        let wanted = match request.style {
            cosmic_text::Style::Oblique => f32::from(request.axes.style?) / 100.0,
            cosmic_text::Style::Normal => 0.0,
            cosmic_text::Style::Italic if self.style == cosmic_text::Style::Oblique => -14.0,
            cosmic_text::Style::Italic => return None,
        };
        Some(wanted.clamp(range[0], range[1]))
    }

    fn missing_bold(self, requested: Weight) -> bool {
        let bold = f32::from(Weight::SEMIBOLD.0);
        if f32::from(requested.0) < bold || self.weight_range[1] >= bold { return false; }
        // csswg-drafts #7999 (WPT `synthetic-bold-out-of-capabilities-range`,
        // Chrome): where a variable face's `wght` axis is its weight
        // capability (no descriptor, or `auto`), a weight beyond the axis
        // clamps to it instead of synthesizing bold. A descriptor range
        // narrower than the axis still synthesizes.
        !self.weight_axis.is_some_and(|axis| axis == self.weight_range)
    }

    /// Whether the face lacks the requested slope; an oblique request a
    /// `slnt` axis supplies is not missing (and is not synthesized).
    fn missing_style(self, request: FontRequest) -> bool {
        let axis_supplies_style = request.style == cosmic_text::Style::Oblique
            && self.style_slant(request).is_some();
        request.style != cosmic_text::Style::Normal && self.style == cosmic_text::Style::Normal
            && !axis_supplies_style
    }

    fn raster_options(self, request: FontRequest) -> GlyphRasterOptions {
        let slant_axis = self.slant_axis_value(request);
        let mut options = request.synthesis.resolve(self.missing_bold(request.weight),
            self.missing_style(request), request.style);
        options.slant_axis = slant_axis;
        options.width_axis = self.width_axis_value(request);
        // A synthesized `oblique <angle>` slants by that angle (WPT
        // `test-synthetic-italic-*`, Firefox); italic and bare `oblique` keep 14deg.
        options.synthetic_angle = request.axes.style.filter(|_| options.synthetic_italic
            && request.style == cosmic_text::Style::Oblique).map(|slant| slant.saturating_neg());
        options
    }
}

#[derive(Clone)]
pub(crate) struct ResolvedFace {
    pub physical_face_id: fontdb::ID,
    pub shaping_face_id: fontdb::ID,
    pub physical_weight: Weight,
    pub physical_style: cosmic_text::Style,
    pub bound_attrs: AttrsOwned,
    pub request: FontRequest,
    pub capabilities: FaceCapabilities,
    pub missing_bold: bool,
    pub missing_style: bool,
    pub raster_options: GlyphRasterOptions,
}

/// Resolve once per shaped face, not per painted glyph. Selected bindings retain
/// descriptor provenance even when the backend uses an internal alias ID.
pub(crate) fn resolve_glyph_face<'a>(
    fonts: &mut FontSystem,
    id: fontdb::ID,
    request: FontRequest,
    selected: impl IntoIterator<Item = &'a ResolvedFace>,
) -> Option<GlyphRasterOptions> {
    // css-fonts-4 §7.1: the property's `font-variation-settings` `wght`
    // sets a variable face's axis and leaves `font-weight` alone, so the
    // computed `font-weight` decides synthesis. Paint's request carries the
    // used weight with that axis applied, which made a static fallback face
    // synthetically bold (WPT `font-variation-settings-descriptor-04`: the
    // reference's `F i l r T`, missing from the subset web font, drew
    // Helvetica in synthetic bold).
    let selected: Vec<&ResolvedFace> = selected.into_iter().collect();
    let request = match selected.iter().find_map(|face|
        super::feature_selection::property_weight_axis(&face.bound_attrs.font_features)) {
        Some((font_weight, _)) => FontRequest { weight: Weight(font_weight), ..request },
        None => request,
    };
    // A face variant (`face_variants`) stands for the face it was made from.
    let origin = super::face_variants::variant_origin(fonts, id);
    let made_from = |candidate: fontdb::ID| origin.as_deref() == Some(format!("{candidate:?}").as_str());
    // `font-palette` rides on the element's features, which every bound face
    // of the run shares; fallback faces take it too.
    let mut palette_features = None;
    for face in selected {
        if palette_features.is_none() && super::feature_selection::palette_value(&face.bound_attrs.font_features).is_some() {
            palette_features = Some(face.bound_attrs.font_features.clone());
        }
        if id == face.physical_face_id || id == face.shaping_face_id
            || made_from(face.physical_face_id) || made_from(face.shaping_face_id) {
            // The binding was made for its own request, which carries the
            // slant; a caller's request rebuilt from weight/style does not.
            let axes = if request.axes == Default::default() { face.request.axes } else { request.axes };
            let mut options = face.capabilities.raster_options(FontRequest { axes, ..request });
            options.palette = face_palette(fonts, face.physical_face_id, &face.bound_attrs.font_features);
            return Some(options);
        }
    }
    let mut face = fonts.db().face(id)?.clone();
    // Internal aliases encode only matching identity, never synthesis policy.
    // Recover the original registration for an alias used as a true fallback.
    if let Some((name, _)) = face.families.first().filter(|(name, _)| name.starts_with(INTERNAL_FAMILY)) {
        if let Some(original) = fonts.db().faces().find(|candidate|
            name.starts_with(&format!("{INTERNAL_FAMILY}{:?}:", candidate.id))) {
            face = original.clone();
        }
    }
    let metadata = declaration(fonts, face.id, face.weight);
    let (axis, file_weight, slant, width) = fonts.db().with_face_data(face.id, |data, index|
        swash::FontRef::from_index(data, index as usize).map(|font| (
            font.variations().find_by_tag(swash::Tag::from_be_bytes(*b"wght"))
                .map(|axis| (axis.min_value(), axis.max_value())),
            Some(f32::from(font.attributes().weight().0)), slant_axis(&font), width_axis(&font))))
        .flatten().unwrap_or((None, None, None, None));
    let mut options = FaceCapabilities::from_face(&face,
        metadata.as_ref().map(|(declaration, _, _)| declaration), axis, file_weight, slant, width)
        .raster_options(request);
    if let Some(features) = palette_features {
        options.palette = face_palette(fonts, face.id, &features);
    }
    Some(options)
}

/// CoreText's cascade for a fixed-pitch primary face, the faces it tries
/// before the ordinary Helvetica/Lucida Grande/Geeza Pro list
/// (`CTFontCopyDefaultCascadeListForLanguages` on macOS 26 for Menlo, Monaco,
/// Courier, Courier New, PT Mono and Andale Mono: Menlo, Monaco,
/// .AppleSymbolsFB, Courier New, …, with Ayuthaya where the ordinary list has
/// Thonburi). Chrome takes its fallback from this list, so `monospace` Arabic
/// and Hebrew draw with Courier New, 0.6em per letter (13px `روزی روزگاری`
/// 93.64px, Geeza Pro 65.77px; WPT css-overflow `block-ellipsis-bidi-002…004`),
/// and Thai with Ayuthaya. The flag is true for the face that is used only for
/// Thai clusters, which the faces before it lack and the ordinary list gives
/// Thonburi. `.AppleSymbolsFB` is hidden from the font database.
#[cfg(target_os = "macos")]
pub(crate) const FIXED_PITCH_FALLBACK: &[(&str, bool)] =
    &[("Menlo", false), ("Monaco", false), ("Courier New", false), ("Ayuthaya", true)];
#[cfg(not(target_os = "macos"))]
pub(crate) const FIXED_PITCH_FALLBACK: &[(&str, bool)] = &[];

/// Whether CoreText gives `id` its fixed-pitch cascade: its MonoSpace trait,
/// which follows the `post` table's `isFixedPitch` plus Apple's legacy
/// Monaco and Courier, whose tables do not set it. Ahem (`isFixedPitch` 0,
/// even though every advance is 1em) and the hidden system mono `.SF NS Mono`
/// keep the ordinary cascade (Chrome 157: Hebrew in Ahem takes Lucida
/// Grande's letters; `ui-monospace` Arabic is 64.97px at 13px).
pub(crate) fn uses_fixed_pitch_cascade(fonts: &FontSystem, id: fontdb::ID) -> bool {
    if FIXED_PITCH_FALLBACK.is_empty() { return false; }
    let Some(face) = fonts.db().face(id) else { return false; };
    let Some((name, _)) = face.families.first() else { return false; };
    !name.starts_with('.') && (face.monospaced || matches!(name.as_str(), "Monaco" | "Courier"))
}

/// Whether a cluster may take a fixed-pitch cascade entry flagged Thai-only.
pub(crate) fn fixed_pitch_fallback_admits(thai_only: bool, cluster: &str) -> bool {
    !thai_only || cluster.chars().any(|ch| matches!(ch, '\u{0e00}'..='\u{0e7f}'))
}

/// Installed-family policies, separate from CSS grammar. Incomplete generics
/// can have no match; callers must then continue the authored family stack.
pub(crate) fn generic_family_candidates(
    family: &crate::css::font::ParsedFontFamily,
) -> Option<&'static [&'static str]> {
    use crate::css::font::ScriptGenericFamily::*;
    if family.quoted { return None; }
    if let Some(generic) = family.script_generic {
        return Some(match generic {
            Fangsong => &["FangSong", "STFangsong", "FangSong_GB2312"],
            Kai => &["KaiTi", "Kaiti SC", "Kaiti TC", "STKaiti", "DFKai-SB"],
            KhmerMul => &["Khmer OS Moul", "Khmer OS Muol Light"],
            Nastaliq => &["Noto Nastaliq Urdu", "Urdu Typesetting", "Jameel Noori Nastaleeq"],
            Language(locale, serif) => locale.generic_faces(serif),
        });
    }
    match family.name.to_ascii_lowercase().as_str() {
        "fangsong" => Some(&["FangSong", "STFangsong", "FangSong_GB2312"]),
        // css-fonts-4 §2.1.1: `system-ui` is the platform's UI font cascade,
        // not one face. macOS draws Arabic-script, Hebrew, Armenian and
        // Georgian UI text with the SF script faces, so clusters the main
        // system face lacks take them before the next authored family (WPT
        // `system-ui-ar`/`-ur`, whose next family is a size-adjusted Naskh).
        #[cfg(target_os = "macos")]
        "system-ui" | "-apple-system" | "blinkmacsystemfont" => Some(&["System Font",
            ".AppleSystemUIFont", ".SF Arabic", ".SF Hebrew", ".SF Armenian", ".SF Georgian"]),
        "emoji" => Some(&["Apple Color Emoji", "Segoe UI Emoji", "Noto Color Emoji", "Twemoji Mozilla"]),
        "math" => Some(&["Cambria Math", "STIX Two Math", "Latin Modern Math",
            "TeX Gyre Termes Math", "TeX Gyre Pagella Math", "STIX Math"]),
        #[cfg(target_os = "macos")]
        "ui-serif" => Some(&["New York", "NewYork"]),
        #[cfg(target_os = "macos")]
        "ui-sans-serif" => Some(&["System Font", ".AppleSystemUIFont", "SF Pro Text"]),
        #[cfg(target_os = "macos")]
        "ui-monospace" => Some(&["SF Mono", "SFMono"]),
        #[cfg(target_os = "macos")]
        "ui-rounded" => Some(&["SF Pro Rounded", "SF Rounded", ".SFNSRounded"]),
        #[cfg(target_os = "windows")]
        "ui-sans-serif" => Some(&["Segoe UI", "Segoe UI Variable"]),
        // No available OS-specific mapping is preferable to an unrelated face.
        name if ["ui-serif", "ui-sans-serif", "ui-monospace", "ui-rounded"].contains(&name) => Some(&[]),
        _ => None,
    }
}

#[derive(Clone)]
struct CssFace {
    font: Weak<Font>,
    id: fontdb::ID,
    weight: Weight,
    declaration: crate::css::FontFaceDecl,
    features: Option<Arc<cosmic_text::FontFeatures>>,
    order: usize,
    revision: u64,
}

#[derive(Clone)]
pub(crate) struct FamilyFace {
    pub id: fontdb::ID,
    shaping_face_id: fontdb::ID,
    pub attrs: AttrsOwned,
    pub ranges: Vec<(u32, u32)>,
    features: Option<Arc<cosmic_text::FontFeatures>>,
    request: FontRequest,
    physical_weight: Weight,
    physical_style: cosmic_text::Style,
    capabilities: FaceCapabilities,
}

impl FamilyFace {
    /// Resolve permission against the original request, never bound attrs.
    /// Resolve permission afresh instead of caching policy-dependent options.
    #[cfg(test)]
    pub(crate) fn resolve_synthesis(&self, synthesis: FontSynthesis) -> ResolvedFace {
        self.resolve_synthesis_with_attrs(synthesis, self.attrs.clone())
    }

    pub(crate) fn resolve_synthesis_with_attrs(
        &self, synthesis: FontSynthesis, bound_attrs: AttrsOwned,
    ) -> ResolvedFace {
        #[cfg(test)]
        if prepared_binding_tests::reference_enabled() {
            return prepared_binding_tests::reference_resolve(self, synthesis, bound_attrs);
        }
        let request = FontRequest { synthesis, ..self.request };
        let missing_bold = self.capabilities.missing_bold(request.weight);
        let missing_style = self.capabilities.missing_style(request);
        ResolvedFace {
            physical_face_id: self.id, shaping_face_id: self.shaping_face_id,
            physical_weight: self.physical_weight,
            physical_style: self.physical_style, bound_attrs,
            request, capabilities: self.capabilities, missing_bold, missing_style,
            raster_options: self.capabilities.raster_options(request),
        }
    }

    pub(crate) fn apply_feature_defaults(&self, attrs: &mut Attrs<'_>) {
        let Some(defaults) = &self.features else { return; };
        let mut features = (**defaults).clone();
        for requested in &attrs.font_features.features {
            if let Some(feature) = features.features.iter_mut().find(|feature| feature.tag == requested.tag) {
                feature.value = requested.value;
            } else {
                features.features.push(*requested);
            }
        }
        features.features.sort_unstable_by_key(|feature| *feature.tag.as_bytes());
        attrs.font_features = features;
    }
}

#[cfg(test)]
#[path = "../tests/test_prepared_face_binding.rs"]
mod prepared_binding_tests;

fn descriptor_features(declaration: &crate::css::FontFaceDecl) -> Option<Arc<cosmic_text::FontFeatures>> {
    let settings = crate::css::font::parse_feature_settings_checked(declaration.feature_settings.as_deref()?)?;
    if settings.is_empty() { return None; }
    let settings = crate::css::font::computed_font_settings(settings);
    let mut features = cosmic_text::FontFeatures::new();
    for (tag, value) in settings {
        let tag: [u8; 4] = tag.as_bytes().try_into().ok()?;
        features.set(cosmic_text::FeatureTag::new(&tag), value);
    }
    Some(Arc::new(features))
}

struct CachedFamily {
    matches: Weak<Vec<FontMatchKey>>,
    revision: u64,
    /// The matching inputs cosmic-text's match key leaves out: the private
    /// oblique-only and axis markers carried in the font features.
    request: FamilyCacheRequest,
    faces: Vec<FamilyFace>,
}

/// The [`CachedFamily::request`] of `attrs`.
/// The parts of a request, beyond cosmic-text's match key, that change the
/// matched faces: the italic policy, the axis requests and the property's
/// `wght` (which rematches for the computed `font-weight`).
type FamilyCacheRequest = (bool, super::feature_selection::AxisRequest, Option<(u16, u16)>);

fn family_cache_request(attrs: &Attrs<'_>) -> FamilyCacheRequest {
    (super::feature_selection::italic_without_oblique_fallback(&attrs.font_features),
        super::feature_selection::axis_request(&attrs.font_features),
        super::feature_selection::property_weight_axis(&attrs.font_features))
}

#[derive(Clone, PartialEq)]
struct TransferredCssFace {
    id: fontdb::ID,
    weight: Weight,
    declaration: crate::css::FontFaceDecl,
    features: Option<Arc<cosmic_text::FontFeatures>>,
    order: usize,
}

/// Owner-independent registration data. Weak font tokens are rebound locally.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct CssFaceEnvironment {
    revision: u64,
    faces: Vec<TransferredCssFace>,
    feature_values: Option<Arc<crate::css::font_feature_values::FeatureValueTable>>,
    palette_values: Option<Arc<crate::css::font_palette::FontPaletteTable>>,
}

pub(crate) fn capture_css_face_environment(fonts: &mut FontSystem) -> CssFaceEnvironment {
    let records = CSS_FACES.with(|records| records.borrow().clone());
    let mut revision = 0;
    let faces = records
        .into_iter()
        .filter_map(|record| {
            let face = fonts.db().face(record.id)?;
            if face.weight != record.weight {
                return None;
            }
            let font = fonts.get_font(record.id, record.weight)?;
            if !record.font.ptr_eq(&Arc::downgrade(&font)) {
                return None;
            }
            revision = revision.max(record.revision);
            Some(TransferredCssFace {
                id: record.id,
                weight: record.weight,
                declaration: record.declaration,
                features: record.features,
                order: record.order,
            })
        })
        .collect();
    CssFaceEnvironment {
        revision,
        faces,
        feature_values: FEATURE_VALUES.with(|table| table.borrow().clone()),
        palette_values: PALETTE_VALUES.with(|table| table.borrow().clone()),
    }
}

pub(crate) struct CssFaceEnvironmentScope {
    previous: Vec<CssFace>,
    previous_feature_values: Option<Arc<crate::css::font_feature_values::FeatureValueTable>>,
    previous_palette_values: Option<Arc<crate::css::font_palette::FontPaletteTable>>,
    revision: u64,
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}

impl CssFaceEnvironment {
    pub(crate) fn install(&self, fonts: &mut FontSystem) -> Option<CssFaceEnvironmentScope> {
        let mut rebound = Vec::with_capacity(self.faces.len());
        for face in &self.faces {
            if fonts.db().face(face.id)?.weight != face.weight {
                return None;
            }
            let font = fonts.get_font(face.id, face.weight)?;
            rebound.push(CssFace {
                font: Arc::downgrade(&font),
                id: face.id,
                weight: face.weight,
                declaration: face.declaration.clone(),
                features: face.features.clone(),
                order: face.order,
                revision: self.revision,
            });
        }
        let previous = CSS_FACES.with(|records| records.replace(rebound));
        let previous_feature_values = FEATURE_VALUES.with(|table| table.replace(self.feature_values.clone()));
        let previous_palette_values = PALETTE_VALUES.with(|table| table.replace(self.palette_values.clone()));
        let revision =
            CSS_REVISION.with(|revision| revision.replace(revision.get().wrapping_add(1)));
        FAMILY_MATCHES.with(|cache| cache.borrow_mut().clear());
        Some(CssFaceEnvironmentScope {
            previous,
            previous_feature_values,
            previous_palette_values,
            revision,
            _thread: std::marker::PhantomData,
        })
    }
}

pub(crate) fn install_css_face_environment(
    fonts: &mut FontSystem,
    environment: &CssFaceEnvironment,
) -> Option<CssFaceEnvironmentScope> {
    environment.install(fonts)
}

impl Drop for CssFaceEnvironmentScope {
    fn drop(&mut self) {
        CSS_FACES.with(|records| records.replace(std::mem::take(&mut self.previous)));
        FEATURE_VALUES.with(|table| table.replace(self.previous_feature_values.take()));
        PALETTE_VALUES.with(|table| table.replace(self.previous_palette_values.take()));
        CSS_REVISION.with(|revision| revision.set(self.revision));
        FAMILY_MATCHES.with(|cache| cache.borrow_mut().clear());
    }
}

thread_local! {
    static CSS_FACES: std::cell::RefCell<Vec<CssFace>> = const { std::cell::RefCell::new(Vec::new()) };
    static CSS_REVISION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static FEATURE_VALUES: std::cell::RefCell<Option<Arc<crate::css::font_feature_values::FeatureValueTable>>> =
        const { std::cell::RefCell::new(None) };
    static PALETTE_VALUES: std::cell::RefCell<Option<Arc<crate::css::font_palette::FontPaletteTable>>> =
        const { std::cell::RefCell::new(None) };
    static FAMILY_MATCHES: std::cell::RefCell<std::collections::VecDeque<CachedFamily>> = const {
        std::cell::RefCell::new(std::collections::VecDeque::new())
    };
}

/// Install the document's `@font-feature-values` definitions. A change bumps
/// the face revision so shaped text that used the old values is reshaped.
pub(crate) fn sync_font_feature_values(rules: &[crate::css::font_feature_values::FontFeatureValuesRule]) {
    let table = crate::css::font_feature_values::FeatureValueTable::from_rules(rules);
    let changed = FEATURE_VALUES.with(|current| {
        if *current.borrow() == table { return false; }
        current.replace(table);
        true
    });
    if changed {
        CSS_REVISION.with(|revision| revision.set(revision.get().wrapping_add(1)));
    }
}

/// Install the document's `@font-palette-values` definitions. A change bumps
/// the face revision so cached text that resolved the old palettes is redone.
pub(crate) fn sync_font_palette_values(rules: &[crate::css::font_palette::FontPaletteValuesRule]) {
    let table = crate::css::font_palette::FontPaletteTable::from_rules(rules);
    let changed = PALETTE_VALUES.with(|current| {
        if *current.borrow() == table { return false; }
        current.replace(table);
        true
    });
    if changed {
        CSS_REVISION.with(|revision| revision.set(revision.get().wrapping_add(1)));
    }
}

/// The glyph palette (`GlyphRasterOptions::palette`) that a `font-palette`
/// value carried in `features` gives face `id` (css-fonts-4 §9.1): 0 for the
/// font's default palette 0, else an interned, resolved CPAL palette.
/// `light`/`dark` take the first palette the font marks usable on that
/// background (CPAL v1 palette types), else palette 0; a `<dashed-ident>`
/// takes the `@font-palette-values` rule of that name for the face's family
/// (its `@font-face` family, else its font family): `base-palette` past the
/// font's palettes uses palette 0, and `override-colors` entries past the
/// palette are ignored. No rule for the family behaves as `normal`.
pub(crate) fn face_palette(fonts: &mut FontSystem, id: fontdb::ID, features: &cosmic_text::FontFeatures) -> u32 {
    use crate::css::font_palette::BasePalette;
    let Some(value) = super::feature_selection::palette_value(features) else { return 0; };
    let (base, overrides) = match &*value {
        "light" => (BasePalette::Light, None),
        "dark" => (BasePalette::Dark, None),
        name if name.starts_with("--") => {
            let Some(table) = PALETTE_VALUES.with(|table| table.borrow().clone()) else { return 0; };
            let Some(face) = fonts.db().face(id) else { return 0; };
            let weight = face.weight;
            // The face's own registration names its `@font-face` family, then
            // the declaration's. One file under two `@font-face` families is
            // one face, so both families get the first matching palette (WPT
            // `font-palette-31` stays open: it needs a face per registration).
            let mut families: Vec<String> = face.families.iter().map(|(name, _)| name.clone())
                .filter(|name| !name.starts_with(INTERNAL_FAMILY)).collect();
            if let Some((declaration, _, _)) = declaration(fonts, id, weight) {
                families.push(declaration.family.clone());
            }
            let Some(definition) = families.iter().find_map(|family| table.lookup(name, family)).cloned()
                else { return 0; };
            (definition.base.unwrap_or(BasePalette::Index(0)), Some(definition))
        }
        _ => return 0,
    };
    let palettes = fonts.db().with_face_data(id, |data, index| {
        let font = swash::FontRef::from_index(data, index as usize)?;
        Some(font.color_palettes().map(|palette| (palette.usability(),
            (0..palette.len()).map(|entry| palette.get(entry)).collect::<Vec<_>>())).collect::<Vec<_>>())
    }).flatten().unwrap_or_default();
    if palettes.is_empty() { return 0; }
    use swash::Usability;
    let index = match base {
        BasePalette::Index(index) => usize::try_from(index).ok().filter(|&index| index < palettes.len()).unwrap_or(0),
        BasePalette::Light => palettes.iter().position(|(usability, _)|
            matches!(usability, Some(Usability::Light | Usability::Both))).unwrap_or(0),
        BasePalette::Dark => palettes.iter().position(|(usability, _)|
            matches!(usability, Some(Usability::Dark | Usability::Both))).unwrap_or(0),
    };
    let mut colors = palettes[index].1.clone();
    let mut overridden = false;
    for &(entry, color) in overrides.iter().flat_map(|definition| definition.overrides.iter()) {
        if let Some(slot) = usize::try_from(entry).ok().and_then(|entry| colors.get_mut(entry)) {
            *slot = color;
            overridden = true;
        }
    }
    if index == 0 && !overridden { return 0; }
    webcanvas::fonts::intern_glyph_palette(&colors)
}

/// Add the OpenType settings that `attrs`' font-specific alternates name for
/// the used named `family`. Explicit `font-feature-settings` already in the
/// list keep precedence.
pub(crate) fn apply_font_feature_values(attrs: &mut Attrs<'_>, family: &str) {
    let Some(marker) = attrs.font_features.features.iter()
        .find(|feature| feature.tag == super::feature_selection::ALTERNATES_MARKER) else { return; };
    let Some(value) = super::feature_selection::interned_alternates(marker.value) else { return; };
    let features = FEATURE_VALUES.with(|table| table.borrow().as_ref()
        .map(|table| table.features(family, &value)).unwrap_or_default());
    if features.is_empty() { return; }
    for (tag, value) in features {
        if !attrs.font_features.features.iter().any(|feature| feature.tag.as_bytes() == &tag) {
            attrs.font_features.set(cosmic_text::FeatureTag::new(&tag), value);
        }
    }
    attrs.font_features.features.sort_by_key(|feature| *feature.tag.as_bytes());
}

pub(crate) fn css_face_revision() -> u64 {
    CSS_REVISION.with(|revision| revision.get())
}

fn next_face_revision(records: &[CssFace]) -> u64 {
    // Transferred records may have a newer owner clock than this worker's
    // cache clock. Subsequent local changes must remain newer than both.
    records.iter().map(|record| record.revision)
        .fold(css_face_revision(), u64::max).wrapping_add(1)
}

pub(crate) fn record_css_face(
    fonts: &mut FontSystem,
    id: fontdb::ID,
    declaration: &crate::css::FontFaceDecl,
) {
    let Some(weight) = fonts.db().face(id).map(|face| face.weight) else {
        return;
    };
    let Some(font) = fonts.get_font(id, weight) else {
        return;
    };
    let features = descriptor_features(declaration);
    CSS_FACES.with(|records| {
        let mut records = records.borrow_mut();
        records.retain(|record| record.font.strong_count() != 0);
        let revision = next_face_revision(&records);
        let order = records
            .iter()
            .map(|record| record.order)
            .max()
            .map_or(0, |order| order + 1);
        records.push(CssFace {
            font: Arc::downgrade(&font),
            id,
            weight,
            declaration: declaration.clone(),
            features,
            order,
            revision,
        });
    });
    CSS_REVISION.with(|revision| revision.set(revision.get().wrapping_add(1)));
}

// Downloads may finish out of order. Restore cascade declaration order from
// the document rather than using arrival order for overlapping subsets.
pub(crate) fn sync_css_face_order(
    fonts: &mut FontSystem,
    declarations: &[crate::css::FontFaceDecl],
) {
    let changed = CSS_FACES.with(|records| {
        let mut records = records.borrow_mut();
        records.retain(|record| record.font.strong_count() != 0);
        let revision = next_face_revision(&records);
        let mut changed = false;
        for record in records.iter_mut() {
            let Some(face) = fonts.db().face(record.id) else {
                continue;
            };
            if face.weight != record.weight
                || !face
                    .families
                    .iter()
                    .any(|(name, _)| name == &record.declaration.family)
            {
                continue;
            }
            let Some(font) = fonts.get_font(record.id, record.weight) else {
                continue;
            };
            if !record.font.ptr_eq(&Arc::downgrade(&font)) {
                continue;
            }
            if let Some(order) = declarations
                .iter()
                .rposition(|face| face == &record.declaration)
            {
                if record.order != order {
                    changed = true;
                    record.order = order;
                    record.revision = revision;
                }
            }
        }
        changed
    });
    if changed {
        CSS_REVISION.with(|revision| revision.set(revision.get().wrapping_add(1)));
    }
}

/// Drop the faces an `@font-face` rule registered once the rule has left
/// the document's style sheets (css-fonts-4 §4.1: the rule's font face is
/// removed from the document's font source, so its family stops matching),
/// with the internal aliases and face variants made from them. Returns
/// whether any face went away.
pub(crate) fn retire_css_face(fonts: &mut FontSystem, declaration: &crate::css::FontFaceDecl) -> bool {
    let ids: Vec<fontdb::ID> = CSS_FACES.with(|records| {
        let mut records = records.borrow_mut();
        let ids = records.iter().filter(|record| record.declaration == *declaration)
            .map(|record| record.id).collect();
        records.retain(|record| record.declaration != *declaration);
        ids
    });
    if ids.is_empty() { return false; }
    let prefixes: Vec<String> = ids.iter().map(|id| format!("{INTERNAL_FAMILY}{id:?}:")).collect();
    let derived: Vec<fontdb::ID> = fonts.db().faces().filter(|face| face.families.first()
        .is_some_and(|(name, _)| prefixes.iter().any(|prefix| name.starts_with(prefix.as_str()))))
        .map(|face| face.id).collect();
    let db = fonts.db_mut();
    for id in ids.iter().chain(&derived) {
        db.remove_face(*id);
    }
    CSS_REVISION.with(|revision| revision.set(revision.get().wrapping_add(1)));
    FAMILY_MATCHES.with(|cache| cache.borrow_mut().clear());
    true
}

/// The `font-variation-settings` descriptor of the `@font-face` registered
/// as face `id` (css-fonts-4 §4.7), in order.
pub(crate) fn css_face_variation_settings(id: fontdb::ID) -> Vec<(String, f32)> {
    CSS_FACES.with(|records| records.borrow().iter().rev().find(|record| record.id == id && record.font.strong_count() != 0)
        .and_then(|record| record.declaration.variation_settings.as_deref()
            .and_then(crate::css::font::parse_variation_settings_checked))
        .unwrap_or_default())
}

/// The `wdth` value a face variant bakes for `stretch` (a `font-stretch`
/// percentage) on a web face whose width instances change glyph advances,
/// which the raster-only width path (`width_axis`) leaves at the default
/// width: the request clamped to the descriptor range and the axis
/// (css-fonts-4 §7.1 step 2). `None` for other faces or the default width.
pub(crate) fn variant_width(fonts: &FontSystem, id: fontdb::ID, stretch: f32) -> Option<f32> {
    let declaration = CSS_FACES.with(|records| records.borrow().iter().rev()
        .find(|record| record.id == id && record.font.strong_count() != 0).map(|record| record.declaration.clone()))?;
    let face = fonts.db().face(id)?;
    let file_stretch = face.stretch;
    thread_local! {
        /// Per face: its `wdth` axis when width instances move advances.
        /// Keyed by the CSS face revision too: a later document's font
        /// database can reuse a dropped one's address and face slots (the
        /// WPT probe gives each page a fresh renderer), and a static face
        /// registered there under the same id must not keep the verdict
        /// (`font-face-stretch-auto-static` before `-auto-variable`).
        static AXES: std::cell::RefCell<std::collections::HashMap<(usize, fontdb::ID, u64), Option<(f32, f32)>>> =
            std::cell::RefCell::new(std::collections::HashMap::new());
    }
    let key = (fonts.db() as *const fontdb::Database as usize, id, css_face_revision());
    let cached = AXES.with(|axes| axes.borrow().get(&key).copied());
    let axis = cached.unwrap_or_else(|| {
        let axis = fonts.db().with_face_data(id, |data, index| {
            let font = swash::FontRef::from_index(data, index as usize)?;
            if width_axis(&font).is_some() { return None; }
            font_axis(&font, b"wdth")
        }).flatten();
        AXES.with(|axes| {
            let mut axes = axes.borrow_mut();
            if axes.len() >= 512 { axes.clear(); }
            axes.insert(key, axis);
        });
        axis
    });
    let (min, max) = axis?;
    let [low, high] = descriptor_stretch_range(declaration.stretch.as_deref(), Some((min, max)), file_stretch);
    let (low, high) = (low.max(min), high.min(max));
    if low > high { return None; }
    let value = stretch.clamp(low, high);
    (value != 100.0).then_some(value)
}

/// Whether face `id` was registered by an `@font-face` rule.
/// Whether any live `@font-face` face is registered on this thread.
pub(crate) fn any_css_face() -> bool {
    CSS_FACES.with(|records| records.borrow().iter().any(|record| record.font.strong_count() != 0))
}

pub(crate) fn is_css_face(id: fontdb::ID) -> bool {
    CSS_FACES.with(|records| records.borrow().iter().any(|record| record.id == id && record.font.strong_count() != 0))
}

/// The `size-adjust` of the `@font-face` registered as face `id`.
pub(crate) fn css_face_size_adjust(id: fontdb::ID) -> Option<f32> {
    CSS_FACES.with(|records| records.borrow().iter().rev().find(|record| record.id == id && record.font.strong_count() != 0)
        .and_then(|record| record.declaration.size_adjust.as_deref()
            .and_then(|value| value.trim().strip_suffix('%')?.trim().parse::<f32>().ok())
            .filter(|value| value.is_finite() && *value >= 0.0).map(|value| value / 100.0)))
}

/// The `size-adjust` (1 when absent) of the `@font-face` that §5.2 matching
/// selects first in `family` for this request, for the first available
/// font's metrics; `None` for a family without web faces, or when no face
/// has a `size-adjust`. A family's faces may differ (WPT
/// `italic-oblique-fallback`: a 50% oblique face beside a 100% normal one).
pub(crate) fn matched_face_size_adjust(fonts: &mut FontSystem, family: &str, weight: Weight,
    style: cosmic_text::Style, stretch: cosmic_text::Stretch) -> Option<f32> {
    if !css_faces_have_size_adjust() { return None; }
    let attrs = Attrs::new().family(cosmic_text::Family::Name(family)).weight(weight).style(style).stretch(stretch);
    let id = matching_family_faces(fonts, &attrs).first()?.id;
    CSS_FACES.with(|records| records.borrow().iter().any(|record| record.id == id && record.font.strong_count() != 0))
        .then(|| css_face_size_adjust(id).unwrap_or(1.0))
}

/// Whether any registered `@font-face` has a `size-adjust`.
pub(crate) fn css_faces_have_size_adjust() -> bool {
    CSS_FACES.with(|records| records.borrow().iter().any(|record| record.declaration.size_adjust.as_deref()
        .is_some_and(|value| !value.trim().eq_ignore_ascii_case("normal"))))
}

/// Whether the first family of `family_list` is skipped as the first
/// available font ([`css_family_excludes_space`]).
pub(crate) fn leading_family_excludes_space(family_list: &str) -> bool {
    crate::css::font::font_families_for_render(family_list).first()
        .is_some_and(|family| css_family_excludes_space(&family.name))
}

/// Under `line-height: normal` the fonts that render a text item contribute
/// their ascent and descent (CSS 2 §10.8.1, css-inline-3 §4: the inline box
/// is the union of baseline-aligned boxes, one per used font). For each
/// non-space character of `text`, the face that draws it is the first face of
/// the listed families, in order, whose `unicode-range` and cmap cover it.
/// Returns those faces' (ascent, descent, line gap) em ratios, `size-adjust`
/// applied. The caller splits each face's own line gap as half-leading.
/// Covered cases: families before the first available font (WPT
/// `font-face-unicode-range-2`: `swoosh, base` with a U+26 swoosh) and listed
/// families after it whose faces take characters the first one's
/// `unicode-range` leaves out (CSS2 `line-height-205`: `high-a-only,
/// deep-b-only`, Chrome 157 145px for `ab` at 100px, Blink
/// `AccumulateUsedFonts`), including the face a generic family resolves to
/// (WPT `size-adjust.tentative`: `custom-font, sans-serif`, the `x`s are
/// Helvetica's). The walk ends with the first generic family; system
/// fallback past it is `fallback_line_extents`'.
pub(crate) struct UsedFaceExtents {
    /// The face's own (ascent, descent, line gap) em ratios, before
    /// `size-adjust` and the `@font-face` metric overrides.
    pub ratios: (f32, f32, f32),
    /// The face's `size-adjust`.
    pub size_adjust: f32,
    /// The listed family it was matched by (empty for a generic family),
    /// whose `ascent-override`/`descent-override`/`line-gap-override` apply.
    pub family: String,
    /// One of the macOS legacy faces Blink pads (`legacy_leading_face`).
    pub legacy: bool,
}

pub(crate) fn range_family_extents(fonts: &mut FontSystem, family_list: &str, text: &str,
    weight: Weight, style: cosmic_text::Style, stretch: fontdb::Stretch) -> Vec<UsedFaceExtents> {
    let mut remaining: Vec<char> = text.chars().filter(|ch| !ch.is_whitespace()).collect();
    let mut extents = Vec::new();
    for family in crate::css::font::font_families_for_render(family_list).iter() {
        if remaining.is_empty() || generic_family_candidates(family).is_some() { break; }
        let generic = !family.quoted && matches!(family.name.to_ascii_lowercase().as_str(),
            "serif" | "sans-serif" | "monospace" | "cursive" | "fantasy");
        let resolved = generic.then(|| crate::layout::inline_layout::resolve_css_family(fonts, &family.name));
        let name = match &resolved {
            Some(resolved) => resolved.as_family(),
            None => fontdb::Family::Name(&family.name),
        };
        let attrs = Attrs::new().family(name).weight(weight).style(style).stretch(stretch);
        let faces = matching_family_faces(fonts, &attrs);
        for face in faces {
            let Some(font) = fonts.get_font(face.id, weight) else { continue };
            let charmap = font.as_swash().charmap();
            let used = |ch: &char| face.ranges.iter().any(|&(start, end)| (start..=end).contains(&(*ch as u32)))
                && charmap.map(*ch) != 0;
            if !remaining.iter().any(used) { continue; }
            remaining.retain(|ch| !used(ch));
            let Some(ratios) = super::em_line_metrics(font.metrics()) else { continue };
            let legacy = cfg!(target_os = "macos") && fonts.db().face(face.id)
                .and_then(|info| info.families.first())
                .is_some_and(|(name, _)| matches!(name.as_str(), "Times" | "Helvetica" | "Courier"));
            extents.push(UsedFaceExtents { ratios, size_adjust: css_face_size_adjust(face.id).unwrap_or(1.0),
                family: if generic { String::new() } else { family.name.clone() }, legacy });
        }
        if generic { break; }
    }
    extents
}

/// Whether a listed family ahead of the first generic one has a live
/// `@font-face` with a `unicode-range` (so a later listed face may draw some
/// characters, `range_family_extents`). Cached per CSS face revision.
pub(crate) fn listed_family_has_ranged_face(family_list: &str) -> bool {
    thread_local! {
        static RANGED: std::cell::RefCell<(u64, std::collections::HashMap<String, bool>)> =
            std::cell::RefCell::new((u64::MAX, std::collections::HashMap::new()));
    }
    let revision = CSS_REVISION.with(|revision| revision.get());
    if let Some(hit) = RANGED.with(|cache| {
        let cache = cache.borrow();
        (cache.0 == revision).then(|| cache.1.get(family_list).copied()).flatten()
    }) { return hit; }
    let ranged = CSS_FACES.with(|records| {
        let records = records.borrow();
        records.iter().any(|record| record.declaration.unicode_range.is_some()) && crate::css::font::font_families_for_render(family_list)
            .iter().take_while(|family| generic_family_candidates(family).is_none())
            .any(|family| records.iter().any(|record| record.font.strong_count() != 0
                && record.declaration.family.eq_ignore_ascii_case(&family.name)
                && record.declaration.unicode_range.is_some()))
    });
    RANGED.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.0 != revision || cache.1.len() >= 1024 { *cache = (revision, std::collections::HashMap::new()); }
        cache.1.insert(family_list.to_owned(), ranged);
    });
    ranged
}

/// css-fonts-4 §5.2 ("first available font"): a family whose loaded
/// `@font-face` faces all have a `unicode-range` without U+0020 is skipped
/// for font metrics (`ex`, `ch`, `line-height: normal`, the strut). Families
/// without CSS faces are unaffected.
pub(crate) fn css_family_excludes_space(family: &str) -> bool {
    CSS_FACES.with(|records| {
        let records = records.borrow();
        let mut faces = records.iter().filter(|record| record.font.strong_count() != 0
            && record.declaration.family.eq_ignore_ascii_case(family)).peekable();
        faces.peek().is_some() && faces.all(|record| record.declaration.unicode_range.as_deref()
            .and_then(crate::css::font_face::parse_unicode_ranges_checked)
            .is_some_and(|ranges| !ranges.iter().any(|&(start, end)| (start..=end).contains(&0x20))))
    })
}

/// css-fonts-4 §5.2 steps 4a/4b over `@font-face` descriptor ranges: keep
/// the faces with the best stretch, then the best style (oblique angles
/// included), for the weight step. Returns false, changing nothing, when no
/// candidate has a CSS declaration (installed families keep the metadata
/// query). Declarations are found by face id, without loading fonts.
fn narrow_by_descriptor_ranges(fonts: &FontSystem, faces: &mut Vec<fontdb::FaceInfo>, attrs: &Attrs<'_>) -> bool {
    if faces.len() < 2 { return false; }
    let declared: Vec<Option<(Option<String>, Option<String>)>> = CSS_FACES.with(|records| {
        let records = records.borrow();
        faces.iter().map(|face| records.iter().rev().find(|record| record.id == face.id)
            .map(|record| (record.declaration.stretch.clone(), record.declaration.style.clone()))).collect()
    });
    if declared.iter().all(Option::is_none) { return false; }
    let request = FontRequest::from_attrs(attrs, FontSynthesis::default());
    let desired_style = match attrs.style {
        cosmic_text::Style::Italic => None,
        cosmic_text::Style::Normal => Some(0.0),
        cosmic_text::Style::Oblique => Some(request.axes.style.map_or(14.0, |value| -f32::from(value) / 100.0)),
    };
    let ranks: Vec<((u8, f32), (u8, f32))> = faces.iter().zip(&declared).map(|(face, declared)| {
        let (stretch, style) = declared.clone().unwrap_or((Some("auto".into()), Some("auto".into())));
        let needs_axes = declared.is_some() && (stretch.is_none() || style.is_none()
            || stretch.as_deref().is_some_and(|value| value.eq_ignore_ascii_case("auto"))
            || style.as_deref().is_some_and(|value| value.eq_ignore_ascii_case("auto")));
        let (slant, width) = if needs_axes {
            fonts.db().with_face_data(face.id, |data, index| swash::FontRef::from_index(data, index as usize)
                .map(|font| (slant_axis(&font), font_axis(&font, b"wdth")))).flatten().unwrap_or((None, None))
        } else { (None, None) };
        let (slant, width) = if declared.is_some() { (slant, width) } else { (None, None) };
        let stretch_range = descriptor_stretch_range(stretch.as_deref(), width, face.stretch);
        let style_range = descriptor_style_range(style.as_deref(), slant, face.style);
        (stretch_rank(request.stretch(), stretch_range), style_rank(desired_style, style_range))
    }).collect();
    let best = |ranks: &mut dyn Iterator<Item = (u8, f32)>| ranks
        .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let Some(best_stretch) = best(&mut ranks.iter().map(|rank| rank.0)) else { return false; };
    let Some(best_style) = best(&mut ranks.iter().filter(|rank| rank.0 == best_stretch).map(|rank| rank.1))
        else { return false; };
    let mut keep = ranks.iter().map(|rank| rank.0 == best_stretch && rank.1 == best_style);
    faces.retain(|_| keep.next().unwrap_or(false));
    true
}

fn declaration(
    fonts: &mut FontSystem,
    id: fontdb::ID,
    weight: Weight,
) -> Option<(crate::css::FontFaceDecl, usize, Option<Arc<cosmic_text::FontFeatures>>)> {
    let _profile = crate::profile::span(crate::profile::Phase::FontFamilyDeclaration);
    // No registration can match an empty environment. In particular, ordinary
    // system-family selection must not load every candidate just to prove this.
    if !legacy_family_resolution() && CSS_FACES.with(|records| records.borrow().is_empty()) {
        return None;
    }
    #[cfg(test)]
    FAMILY_RESOLUTION_WORK.with(|work| { let mut counts = work.get(); counts[0] += 1; work.set(counts); });
    let font = fonts.get_font(id, weight)?;
    let token = Arc::downgrade(&font);
    CSS_FACES.with(|records| {
        records
            .borrow()
            .iter()
            .rev()
            .find(|record| record.font.ptr_eq(&token))
            .map(|record| (record.declaration.clone(), record.order, record.features.clone()))
    })
}

fn legacy_family_resolution() -> bool {
    #[cfg(test)]
    { LEGACY_FAMILY_RESOLUTION.with(|legacy| legacy.get()) }
    #[cfg(not(test))]
    { false }
}

#[cfg(test)]
thread_local! {
    static LEGACY_FAMILY_RESOLUTION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static ORIGINAL_MATCH_LOOKUPS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    // Actual get_font_matches calls and family-cache misses, independently counted.
    static MATCH_LOOKUP_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
    // Candidate get_font calls and variation-table inspections.
    static FAMILY_RESOLUTION_WORK: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
}

#[cfg(test)]
pub(super) fn test_match_lookup_sequence<T>(original: bool, run: impl FnOnce() -> T) -> T {
    struct Restore(bool, [usize; 2]);
    impl Drop for Restore {
        fn drop(&mut self) {
            ORIGINAL_MATCH_LOOKUPS.with(|mode| mode.set(self.0));
            MATCH_LOOKUP_WORK.with(|work| work.set(self.1));
        }
    }
    let _restore = Restore(ORIGINAL_MATCH_LOOKUPS.with(|mode| mode.replace(original)),
        MATCH_LOOKUP_WORK.with(|work| work.replace([0; 2])));
    FAMILY_MATCHES.with(|cache| cache.borrow_mut().clear());
    run()
}

#[cfg(test)]
pub(super) fn take_match_lookup_work() -> [usize; 2] {
    MATCH_LOOKUP_WORK.with(|work| work.replace([0; 2]))
}

#[cfg(test)]
pub(super) fn test_unregistered_declaration(fonts: &mut FontSystem, id: fontdb::ID, weight: Weight) {
    assert!(CSS_FACES.with(|records| !records.borrow().is_empty()),
        "the promotion probe must not take the empty-environment shortcut");
    assert!(declaration(fonts, id, weight).is_none(),
        "only the unrelated binary face should have a CSS registration");
}

#[inline]
fn family_font_matches(fonts: &mut FontSystem, attrs: &Attrs<'_>) -> Arc<Vec<FontMatchKey>> {
    #[cfg(test)]
    MATCH_LOOKUP_WORK.with(|work| {
        let mut counts = work.get(); counts[0] += 1; work.set(counts);
    });
    fonts.get_font_matches(attrs)
}

#[cfg(test)]
pub(super) fn test_family_resolution(
    fonts: &mut FontSystem, attrs: &Attrs<'_>, legacy: bool,
) -> (Vec<FamilyFace>, [usize; 2]) {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) { LEGACY_FAMILY_RESOLUTION.with(|mode| mode.set(self.0)); }
    }
    let _restore = Restore(LEGACY_FAMILY_RESOLUTION.with(|mode| mode.replace(legacy)));
    FAMILY_MATCHES.with(|cache| cache.borrow_mut().clear());
    FAMILY_RESOLUTION_WORK.with(|work| work.set([0; 2]));
    let faces = matching_family_faces(fonts, attrs);
    (faces, FAMILY_RESOLUTION_WORK.with(|work| work.get()))
}

fn descriptor_weight(raw: Option<&str>, requested: Weight, fallback: Weight) -> Weight {
    let Some(raw) = raw else {
        return Weight::NORMAL;
    };
    let values: Vec<_> = raw
        .split_whitespace()
        .filter_map(|value| match value {
            "normal" | "auto" => Some(400.0),
            "bold" => Some(700.0),
            _ => value.parse::<f32>().ok(),
        })
        .collect();
    match values.as_slice() {
        [value] => Weight(value.round() as u16),
        [min, max] => Weight((requested.0 as f32).clamp(*min, *max).round() as u16),
        _ => fallback,
    }
}

/// Whether a face's `cmap` has a Windows symbol subtable (platform 3,
/// encoding 0): dingbat and ornament faces rather than text faces.
fn has_symbol_cmap(font: &swash::FontRef<'_>) -> bool {
    let Some(table) = font.table(swash::tag_from_bytes(b"cmap")) else { return false; };
    let read = |at: usize| table.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let count = read(2).unwrap_or(0) as usize;
    (0..count).any(|k| read(4 + k * 8) == Some(3) && read(6 + k * 8) == Some(0))
}

pub(crate) fn matching_family_faces(fonts: &mut FontSystem, attrs: &Attrs<'_>) -> Vec<FamilyFace> {
    let faces = matching_family_faces_untraced(fonts, attrs);
    // Debug aid: `WEBCORE_PROFILE_FAMILY_FACES=1` prints each binding.
    static TRACE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(||
        std::env::var("WEBCORE_PROFILE_FAMILY_FACES").is_ok_and(|value| value == "1"));
    if *TRACE {
        eprintln!("[family-faces] {:?} -> {:?}", attrs.family, faces.iter().map(|face|
            (face.id, face.shaping_face_id, face.attrs.family_owned.clone(), face.ranges.clone())).collect::<Vec<_>>());
    }
    faces
}

fn matching_family_faces_untraced(fonts: &mut FontSystem, attrs: &Attrs<'_>) -> Vec<FamilyFace> {
    let matches = family_font_matches(fonts, attrs);
    let token = Arc::downgrade(&matches);
    let revision = CSS_REVISION.with(|revision| revision.get());
    if let Some(faces) = FAMILY_MATCHES.with(|cache| {
        cache
            .borrow()
            .iter()
            .find(|entry| entry.revision == revision && entry.matches.ptr_eq(&token)
                && entry.request == family_cache_request(attrs))
            .map(|entry| entry.faces.clone())
    }).filter(|_| !legacy_family_resolution()) {
        return faces;
    }
    #[cfg(test)]
    MATCH_LOOKUP_WORK.with(|work| {
        let mut counts = work.get(); counts[1] += 1; work.set(counts);
    });
    let _profile = crate::profile::span(crate::profile::Phase::FontFamilyResolve);
    // css-fonts-4 §7.1: the property's `wght` is the axis value of a variable
    // face; faces are matched for the computed `font-weight` (WPT
    // `font-variation-settings-descriptor-04`: `'wght' 600.7` leaves the
    // fallback face regular).
    let property_axis = super::feature_selection::property_weight_axis(&attrs.font_features);
    let axis_weight = property_axis.map_or(attrs.weight, |(_, wght)| Weight(wght));
    let selection = property_axis.map(|(font_weight, _)| attrs.clone().weight(Weight(font_weight)));
    let attrs = selection.as_ref().unwrap_or(attrs);
    let name = fonts.db().family_name(&attrs.family).to_string();
    let mut faces: Vec<_> = fonts
        .db()
        .faces()
        .filter(|face| {
            !face
                .families
                .first()
                .is_some_and(|(name, _)| name.starts_with(INTERNAL_FAMILY))
                && face
                    .families
                    .iter()
                    .any(|family| family.0.eq_ignore_ascii_case(&name))
                // css-fonts-4 §5: a face whose glyphs cannot be drawn is not
                // available; matching moves on to the next family.
                && super::drawable::face_is_drawable(fonts.db(), face.id)
        })
        .cloned()
        .collect();
    // `font-synthesis-style: oblique-only` (css-fonts-4 §2.8, csswg-drafts
    // #9390): an italic request does not fall back to an oblique face, so
    // italic then normal faces are searched before any oblique one.
    if attrs.style == cosmic_text::Style::Italic
        && super::feature_selection::italic_without_oblique_fallback(&attrs.font_features)
        && faces.iter().any(|face| face.style != cosmic_text::Style::Oblique)
    {
        faces.retain(|face| face.style != cosmic_text::Style::Oblique);
    }
    let narrowed = !legacy_family_resolution() && narrow_by_descriptor_ranges(fonts, &mut faces, attrs);
    // CSS matching selects stretch, then style, before weight. Query the same
    // candidate metadata first; variable weight axes cannot change those two
    // dimensions. Keep every face in the winning group for weight/range/order.
    let group = if legacy_family_resolution() || narrowed { None } else {
        let mut groups = fontdb::Database::new();
        for face in &faces {
            let mut candidate = face.clone();
            candidate.id = fontdb::ID::dummy();
            candidate.families = vec![(name.clone(), fontdb::Language::English_UnitedStates)];
            groups.push_face_info(candidate);
        }
        groups.query(&fontdb::Query {
            families: &[fontdb::Family::Name(&name)],
            weight: attrs.weight, stretch: attrs.stretch, style: attrs.style,
        }).and_then(|id| groups.face(id)).map(|face| (face.stretch, face.style))
    };
    let mut matching = fontdb::Database::new();
    let mut originals = Vec::new();
    for face in faces {
        if group.is_some_and(|(stretch, style)| face.stretch != stretch || face.style != style) {
            continue;
        }
        let metadata = declaration(fonts, face.id, face.weight);
        let (variable, symbol, file_weight, slant, width) = {
            let _profile = crate::profile::span(crate::profile::Phase::FontFamilyAxisInspect);
            #[cfg(test)]
            FAMILY_RESOLUTION_WORK.with(|work| { let mut counts = work.get(); counts[1] += 1; work.set(counts); });
            fonts
            .db()
            .with_face_data(face.id, |data, index| {
                swash::FontRef::from_index(data, index as usize).map_or((None, false, None, None, None), |font| {
                    let variable = font.variations()
                        .find_by_tag(swash::Tag::from_be_bytes(*b"wght"))
                        .map(|axis| (axis.min_value(), axis.max_value()));
                    (variable, has_symbol_cmap(&font), Some(f32::from(font.attributes().weight().0)),
                        slant_axis(&font), width_axis(&font))
                })
            })
            .unwrap_or((None, false, None, None, None))
        };
        let mut candidate = face.clone();
        candidate.id = fontdb::ID::dummy();
        candidate.families = vec![(name.clone(), fontdb::Language::English_UnitedStates)];
        if narrowed {
            // Stretch and style were decided on descriptor ranges; weight
            // alone separates the survivors.
            candidate.stretch = attrs.stretch;
            candidate.style = attrs.style;
        }
        // css-fonts-4 §7.1: a variable face's `wght` is the property's
        // setting, else the `@font-face` descriptor's, else `font-weight`
        // clamped to the descriptor range; the alias carries it, so the
        // instance is shaped and rasterized at that weight.
        let axis_override = if property_axis.is_some() { Some(axis_weight) } else {
            css_face_variation_settings(face.id).iter().rev().find(|(tag, _)| tag == "wght")
                .map(|(_, wght)| Weight(*wght as u16))
        }.filter(|_| variable.is_some());
        candidate.weight = if let Some(weight) = axis_override {
            weight
        } else if let Some((declaration, _, _)) = &metadata {
            descriptor_weight(declaration.weight.as_deref(), attrs.weight, face.weight)
        } else if let Some((min, max)) = variable {
            Weight((attrs.weight.0 as f32).clamp(min, max).round() as u16)
        } else {
            face.weight
        };
        let matched = matching.push_face_info(candidate);
        let capabilities = FaceCapabilities::from_face(&face,
            metadata.as_ref().map(|(declaration, _, _)| declaration), variable, file_weight, slant, width);
        originals.push((matched, face, metadata, variable.is_some(), capabilities, symbol, axis_override));
    }
    // Faces with equal descriptors keep database order, except that a
    // symbol-encoded face (Windows cmap 3,0) follows the text faces. Then its
    // glyphs only fill gaps (Chrome: `font-family:'Hoefler Text'` uses the
    // Regular face, not the same-family 400/normal "Ornaments" face).
    originals.sort_by_key(|(_, _, _, _, _, symbol, _)| *symbol);
    let best = matching.query(&fontdb::Query {
        families: &[fontdb::Family::Name(&name)],
        weight: attrs.weight,
        stretch: attrs.stretch,
        style: attrs.style,
    });
    let mut selected = Vec::new();
    let mut aliases_created = false;
    if let Some(best) = best.and_then(|id| matching.face(id)) {
        let eligible_count = originals
            .iter()
            .filter(|(id, _, _, _, _, _, _)| {
                let candidate = matching.face(*id).unwrap();
                candidate.weight == best.weight
                    && candidate.style == best.style
                    && candidate.stretch == best.stretch
            })
            .count();
        for (matched, face, metadata, variable, capabilities, _, axis_override) in originals {
            let candidate = matching.face(matched).unwrap();
            if candidate.weight != best.weight
                || candidate.style != best.style
                || candidate.stretch != best.stretch
            {
                continue;
            }
            let order = metadata.as_ref().map_or(0, |(_, order, _)| *order);
            let ranges = metadata
                .as_ref()
                .and_then(|(declaration, _, _)| declaration.unicode_range.as_deref())
                .and_then(crate::css::font_face::parse_unicode_ranges_checked)
                .unwrap_or_else(|| vec![(0, 0x10ffff)]);
            // css-fonts-4 §7.1 step 4: a variable face applies the used
            // weight clamped to its `font-weight` descriptor range (one value
            // pins the axis); `auto` or no descriptor leaves the axis free.
            let descriptor_range = metadata.as_ref().is_some_and(|(declaration, _, _)| {
                declaration.weight.as_deref().is_some_and(|raw|
                    !crate::css::syntax::keyword_eq(raw, "auto"))
            });
            let weight = if !variable { face.weight }
                else if let Some(weight) = axis_override { weight }
                else if descriptor_range { candidate.weight }
                else { attrs.weight };
            let internal = || format!("{INTERNAL_FAMILY}{:?}:{}", face.id, weight.0);
            let query = |fonts: &FontSystem, family: &str| fonts.db().query(&fontdb::Query {
                families: &[fontdb::Family::Name(family)],
                weight,
                stretch: face.stretch,
                style: face.style,
            });
            let mut family = if !variable && eligible_count == 1 { name.clone() } else { internal() };
            let mut existing = query(&*fonts, &family);
            // Binding by the requested name only works when a face of exactly
            // that name and weight exists: cosmic-text takes a named family
            // only at its exact weight. An `@font-face` alias without a
            // `font-weight` descriptor is weight 400 while the file's own face
            // (`Lato`, 500) answers the case-insensitive name, so a 300/400
            // request bound to `Lato` 400 fell through to a system font.
            // Shaping re-queries the name with the requested style and
            // stretch, so the name binds only when that query finds this
            // face too: an italic `oblique-only` request matched to a normal
            // face, or a descriptor-range winner, would otherwise shape with
            // the family's other face (WPT `font-synthesis-style-oblique-only`).
            let requested = fonts.db().query(&fontdb::Query {
                families: &[fontdb::Family::Name(&family)],
                weight, stretch: attrs.stretch, style: attrs.style,
            });
            // Two faces answering the name with equal metadata (descriptor
            // ranges told them apart) leave the name query ambiguous.
            let twins = || fonts.db().faces().filter(|found| found.weight == weight && found.style == face.style
                && found.stretch == face.stretch && found.families.iter().any(|(found, _)| *found == name)).count();
            if family == name && (requested != existing || twins() > 1 || !existing.and_then(|id| fonts.db().face(id)).is_some_and(|found|
                found.weight == weight && found.style == face.style && found.stretch == face.stretch
                    && found.families.iter().any(|(found, _)| *found == name)))
            {
                family = internal();
                existing = query(&*fonts, &family);
            }
            let shaping_face_id = if let Some(id) = existing {
                id
            } else {
                let mut alias = face.clone();
                alias.id = fontdb::ID::dummy();
                alias
                    .families
                    .insert(0, (family.clone(), fontdb::Language::English_UnitedStates));
                alias.weight = weight;
                // The only db_mut call here; temporary selection databases cannot invalidate matches.
                aliases_created = true;
                fonts.db_mut().push_face_info(alias)
            };
            let bound = attrs
                .clone()
                .family(fontdb::Family::Name(&family))
                .weight(weight);
            selected.push((
                order,
                FamilyFace {
                    id: face.id,
                    shaping_face_id,
                    attrs: AttrsOwned::new(&bound),
                    ranges,
                    features: metadata.as_ref().and_then(|(_, _, features)| features.clone()),
                    request: FontRequest::from_attrs(attrs, FontSynthesis::default()),
                    physical_weight: face.weight,
                    physical_style: face.style,
                    capabilities,
                },
            ));
        }
    }
    selected.sort_by(|left, right| right.0.cmp(&left.0));
    let faces: Vec<_> = selected.into_iter().map(|(_, face)| face).collect();
    // Only alias insertion invalidates the initial match list's generation.
    #[cfg(test)]
    let aliases_created = aliases_created || ORIGINAL_MATCH_LOOKUPS.with(|mode| mode.get());
    let matches = if aliases_created { family_font_matches(fonts, attrs) } else { matches };
    FAMILY_MATCHES.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.retain(|entry| entry.matches.strong_count() != 0);
        if cache.len() >= 256 {
            cache.pop_front();
        }
        cache.push_back(CachedFamily {
            matches: Arc::downgrade(&matches),
            revision,
            request: family_cache_request(attrs),
            faces: faces.clone(),
        });
    });
    faces
}

#[cfg(test)]
mod environment_tests {
    use super::*;

    #[test]
    fn descriptor_feature_defaults_are_sparse_checked_and_request_independent() {
        let mut declaration = crate::css::FontFaceDecl::default();
        assert!(descriptor_features(&declaration).is_none());
        for value in ["normal", "'bad' on", "'kern' 1, invalid"] {
            declaration.feature_settings = Some(value.into());
            assert!(descriptor_features(&declaration).is_none(), "{value}");
        }
        declaration.feature_settings = Some(r"'\6c iga' 0, 'kern' off, 'kern' on".into());
        let defaults = descriptor_features(&declaration).unwrap();
        let kern = cosmic_text::FeatureTag::new(b"kern");
        let liga = cosmic_text::FeatureTag::new(b"liga");
        assert_eq!(defaults.features, [cosmic_text::Feature { tag: kern, value: 1 },
            cosmic_text::Feature { tag: liga, value: 0 }]);
        let face = FamilyFace { id: fontdb::ID::dummy(), shaping_face_id: fontdb::ID::dummy(),
            attrs: AttrsOwned::new(&Attrs::new()),
            ranges: Vec::new(), features: Some(defaults.clone()),
            request: FontRequest::from_attrs(&Attrs::new(), FontSynthesis::default()),
            physical_weight: Weight::NORMAL, physical_style: cosmic_text::Style::Normal,
            capabilities: FaceCapabilities { source: FaceCapabilitySource::Installed,
                slant_range: None, slant_axis: None, width_range: None, descriptor_slant: None,
                weight_range: [f32::from(Weight::NORMAL.0); 2], style: cosmic_text::Style::Normal,
                weight_axis: None, auto_weight: false } };
        let mut requested = cosmic_text::FontFeatures::new();
        requested.set(liga, 1).set(liga, 2);
        let mut attrs = Attrs::new().font_features(requested);
        face.apply_feature_defaults(&mut attrs);
        assert_eq!(attrs.font_features.features, [cosmic_text::Feature { tag: kern, value: 1 },
            cosmic_text::Feature { tag: liga, value: 2 }]);
        assert_eq!(defaults.features[1].value, 0, "requests must not change cached defaults");
    }

    #[test]
    fn feature_descriptors_survive_worker_transfer_and_cached_family_selection() {
        let mut source = crate::layout::inline_layout::cache_test_font_system(false);
        let id = source.db().faces().next().unwrap().id;
        let declaration = crate::css::FontFaceDecl { family: "Rune Cache Fixture".into(),
            feature_settings: Some("'liga' off".into()), ..Default::default() };
        record_css_face(&mut source, id, &declaration);
        let environment = capture_css_face_environment(&mut source);
        let defaults = environment.faces[0].features.clone().unwrap();
        let database = source.db().clone();
        std::thread::spawn(move || {
            let mut worker = FontSystem::new_with_locale_and_db("en-US".into(), database);
            let _scope = environment.install(&mut worker).unwrap();
            let attrs = Attrs::new().family(fontdb::Family::Name("Rune Cache Fixture"));
            let first = matching_family_faces(&mut worker, &attrs);
            let second = matching_family_faces(&mut worker, &attrs);
            assert_eq!(first.len(), 1);
            assert!(Arc::ptr_eq(&defaults, first[0].features.as_ref().unwrap()),
                "worker/family matching must share the producer's compiled features");
            assert!(Arc::ptr_eq(first[0].features.as_ref().unwrap(), second[0].features.as_ref().unwrap()));
            let mut request = attrs.clone();
            first[0].apply_feature_defaults(&mut request);
            assert_eq!(request.font_features.features, [cosmic_text::Feature {
                tag: cosmic_text::FeatureTag::STANDARD_LIGATURES, value: 0 }]);
        }).join().unwrap();
    }

    fn registered_faces(name: &str) -> (FontSystem, [crate::css::FontFaceDecl; 2]) {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let base = fonts.db().faces().next().unwrap().clone();
        let declarations = ["U+41-5A", "U+41-7A"].map(|range| crate::css::FontFaceDecl {
            family: name.into(), unicode_range: Some(range.into()),
            weight: Some("400".into()), ..Default::default()
        });
        for declaration in &declarations {
            let mut alias = base.clone();
            alias.id = fontdb::ID::dummy();
            alias.families = vec![(name.into(), fontdb::Language::English_UnitedStates)];
            let id = fonts.db_mut().push_face_info(alias);
            record_css_face(&mut fonts, id, declaration);
        }
        sync_css_face_order(&mut fonts, &declarations);
        (fonts, declarations)
    }

    #[test]
    fn css_face_environment_scoped_revision_ignores_unrelated_font_system_changes() {
        let mut empty = crate::layout::inline_layout::cache_test_font_system(false);
        let empty_before = capture_css_face_environment(&mut empty);
        assert!(empty_before.faces.is_empty());
        assert_eq!(empty_before.revision, 0);
        let (mut source, _) = registered_faces("Scoped Source");
        let before = capture_css_face_environment(&mut source);
        assert_eq!(before.faces.len(), 2);
        let global = css_face_revision();
        let (mut other, declarations) = registered_faces("Scoped Other");
        assert!(css_face_revision() > global);
        let source_face = &before.faces[0];
        let source_font = source.get_font(source_face.id, source_face.weight).unwrap();
        let other_environment = capture_css_face_environment(&mut other);
        let other_face = &other_environment.faces[0];
        let other_font = other.get_font(other_face.id, other_face.weight).unwrap();
        assert!(!Arc::ptr_eq(&source_font, &other_font), "distinct FontSystem tokens");
        assert!(capture_css_face_environment(&mut source) == before);
        assert!(capture_css_face_environment(&mut empty) == empty_before);
        let global = css_face_revision();
        sync_css_face_order(&mut other, &[declarations[1].clone(), declarations[0].clone()]);
        assert_eq!(css_face_revision(), global.wrapping_add(1), "global family-cache clock unchanged");
        assert!(capture_css_face_environment(&mut source) == before);
        sync_css_face_order(&mut other, &declarations);
        assert!(capture_css_face_environment(&mut source) == before);
        assert!(capture_css_face_environment(&mut empty) == empty_before);
    }

    #[test]
    fn css_face_environment_scoped_revision_preserves_own_change_return_history() {
        let (mut source, declarations) = registered_faces("Scoped History");
        let before = capture_css_face_environment(&mut source);
        sync_css_face_order(&mut source, &[declarations[1].clone(), declarations[0].clone()]);
        let changed = capture_css_face_environment(&mut source);
        assert!(changed != before);
        assert!(changed.revision > before.revision);
        sync_css_face_order(&mut source, &declarations);
        let returned = capture_css_face_environment(&mut source);
        assert!(returned.faces == before.faces, "canonical declarations/order restored");
        assert!(returned != before, "own change-and-return must reject captured proof");
        assert!(returned.revision > changed.revision);
        sync_css_face_order(&mut source, &declarations);
        assert!(capture_css_face_environment(&mut source) == returned, "unchanged order is not a mutation");
        record_css_face(&mut source, before.faces[0].id, &declarations[0]);
        assert!(capture_css_face_environment(&mut source) != returned, "own registration remains invalidating");
    }

    #[test]
    fn css_face_environment_scoped_revision_worker_install_drop_preserves_proof() {
        let (mut source, declarations) = registered_faces("Scoped Worker");
        let environment = capture_css_face_environment(&mut source);
        let owner_environment = environment.clone();
        let database = source.db().clone();
        std::thread::spawn(move || {
            let mut worker = FontSystem::new_with_locale_and_db("en-US".into(), database);
            let (mut other, _) = registered_faces("Scoped Worker Other");
            let previous = capture_css_face_environment(&mut other);
            let global = css_face_revision();
            {
                let _scope = environment.install(&mut worker).unwrap();
                assert_eq!(css_face_revision(), global.wrapping_add(1));
                assert!(capture_css_face_environment(&mut worker) == environment);
                sync_css_face_order(&mut worker, &[declarations[1].clone(), declarations[0].clone()]);
                sync_css_face_order(&mut worker, &declarations);
                let returned = capture_css_face_environment(&mut worker);
                assert!(returned.faces == environment.faces);
                assert!(returned.revision > environment.revision);
                assert!(returned != environment, "worker's own history remains authenticated");
            }
            assert_eq!(css_face_revision(), global);
            assert!(capture_css_face_environment(&mut other) == previous);
            assert!(capture_css_face_environment(&mut worker).faces.is_empty());
        }).join().unwrap();
        assert!(capture_css_face_environment(&mut source) == owner_environment);
    }

    #[test]
    fn css_face_transfer_rebinds_aliases_and_preserves_unicode_overlap_order() {
        let mut fonts = crate::layout::inline_layout::cache_test_font_system(false);
        let base = fonts.db().faces().next().unwrap().clone();
        let mut ids = Vec::new();
        for _ in 0..2 {
            let mut alias = base.clone();
            alias.id = fontdb::ID::dummy();
            alias.families = vec![(
                "Transfer Probe".into(),
                fontdb::Language::English_UnitedStates,
            )];
            ids.push(fonts.db_mut().push_face_info(alias));
        }
        let declarations = ["U+41-5A", "U+41-7A"].map(|range| crate::css::FontFaceDecl {
            family: "Transfer Probe".into(),
            unicode_range: Some(range.into()),
            weight: Some("400".into()),
            ..Default::default()
        });
        record_css_face(&mut fonts, ids[1], &declarations[1]);
        record_css_face(&mut fonts, ids[0], &declarations[0]);
        sync_css_face_order(&mut fonts, &declarations);
        let attrs = Attrs::new().family(fontdb::Family::Name("Transfer Probe"));
        let expected: Vec<_> = matching_family_faces(&mut fonts, &attrs)
            .into_iter()
            .map(|face| (face.id, face.ranges, face.attrs.as_attrs().weight))
            .collect();
        assert_eq!(expected.len(), 2);
        assert_eq!(expected[0].0, ids[1]);
        let environment = capture_css_face_environment(&mut fonts);
        assert_eq!(environment.faces.len(), 2);
        let database = fonts.db().clone();
        std::thread::spawn(move || {
            let mut worker = FontSystem::new_with_locale_and_db("en-US".into(), database);
            let previous = capture_css_face_environment(&mut worker);
            {
                let _scope = environment.install(&mut worker).unwrap();
                let actual: Vec<_> = matching_family_faces(
                    &mut worker,
                    &Attrs::new().family(fontdb::Family::Name("Transfer Probe")),
                )
                .into_iter()
                .map(|face| (face.id, face.ranges, face.attrs.as_attrs().weight))
                .collect();
                assert_eq!(actual, expected);
            }
            assert!(capture_css_face_environment(&mut worker) == previous);
        })
        .join()
        .unwrap();
    }
}
