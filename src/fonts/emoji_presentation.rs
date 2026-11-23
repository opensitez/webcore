//! Emoji presentation for font fallback (css-fonts-4 §6.12 `font-variant-emoji`,
//! UTS #51 §4). Only emoji presentation participating code points take a
//! presentation. An explicit request (a U+FE0E/U+FE0F selector in the cluster,
//! which wins over the property, or `text`/`emoji`/`unicode`) is strict:
//! listed faces of the other kind are skipped; `unicode` asks for the Unicode
//! default presentation. Under `normal` any listed face that covers the
//! cluster is used, and only fallback follows the Unicode default (Chrome
//! 155). With no suitable face, ordinary fallback still renders the cluster.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Presentation {
    /// Not participating, or defaulting to text: any face covering it will do.
    Any,
    /// Defaults to emoji: any listed face, then color fallback.
    PreferEmoji,
    Emoji,
    Text,
}

impl Presentation {
    /// Whether the color fallback pass should present this cluster.
    pub(crate) fn wants_color_fallback(self) -> bool {
        matches!(self, Self::PreferEmoji | Self::Emoji)
    }

    /// Whether a face whose color capability is `color` suits this cluster.
    pub(crate) fn accepts(self, color: bool) -> bool {
        match self {
            Self::Any | Self::PreferEmoji => true,
            Self::Emoji => color,
            Self::Text => !color,
        }
    }
}

/// Outline faces tried for text-presentation clusters no listed family can
/// present, before ordinary fallback (which prefers color emoji faces). Chrome
/// on macOS renders U+231A text presentation in Apple Symbols.
pub(crate) const TEXT_PRESENTATION_FAMILIES: &[&str] = &[
    "Apple Symbols", "Segoe UI Symbol", "Noto Sans Symbols 2", "Noto Sans Symbols", "DejaVu Sans",
];

/// `font-variant-emoji` as carried by the feature marker.
pub(crate) const EMOJI_MARKER: cosmic_text::FeatureTag = cosmic_text::FeatureTag::new(b"Wemo");
pub(crate) const EMOJI_TEXT: u32 = 1;
pub(crate) const EMOJI_EMOJI: u32 = 2;
/// `unicode`: the Unicode default presentation, strictly.
pub(crate) const EMOJI_UNICODE: u32 = 3;

pub(crate) fn emoji_style(features: &cosmic_text::FontFeatures) -> u32 {
    features.features.iter().find(|feature| feature.tag == EMOJI_MARKER).map_or(0, |feature| feature.value)
}

pub(crate) fn cluster_presentation(cluster: &str, style: u32) -> Presentation {
    let Some(first) = cluster.chars().next() else { return Presentation::Any; };
    let Some(default_emoji) = participating(first) else { return Presentation::Any; };
    if cluster.contains('\u{fe0f}') { return Presentation::Emoji; }
    if cluster.contains('\u{fe0e}') { return Presentation::Text; }
    match style {
        EMOJI_TEXT => Presentation::Text,
        EMOJI_EMOJI => Presentation::Emoji,
        // css-fonts-4 §6.12: `unicode` asks for the default presentation;
        // `normal` leaves listed faces free (WPT `font-variant-emoji-003`).
        EMOJI_UNICODE if default_emoji => Presentation::Emoji,
        EMOJI_UNICODE => Presentation::Text,
        _ if default_emoji => Presentation::PreferEmoji,
        _ => Presentation::Any,
    }
}

/// Whether `c` can stand before a ZWJ inside an emoji ZWJ sequence
/// (UTS #51 §1.4.9: an emoji, a modifier, VS16 or a tag character).
pub(crate) fn joins_emoji_sequence(c: char) -> bool {
    participating(c).is_some() || matches!(c as u32, 0xFE0F | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F)
}

pub(crate) fn has_default_emoji_presentation(c: char) -> bool {
    participating(c) == Some(true)
}

fn participating(c: char) -> Option<bool> {
    let c = c as u32;
    let index = PARTICIPATING.partition_point(|(_, end, _)| *end < c);
    PARTICIPATING.get(index).filter(|(start, _, _)| *start <= c).map(|(_, _, emoji)| *emoji)
}

thread_local! {
    /// Face id → (PostScript name, color). Ids are slot indices of one font
    /// database, so another database (a new document's font system) can hand
    /// the same id to a different face; the name check rejects such hits.
    static COLOR_FACES: std::cell::RefCell<std::collections::HashMap<cosmic_text::fontdb::ID, (String, bool)>> =
        std::cell::RefCell::default();
}

/// Whether a face draws color glyphs (`sbix`, `COLR`, `CBDT` or `SVG `).
pub(crate) fn is_color_face(fonts: &cosmic_text::FontSystem, id: cosmic_text::fontdb::ID) -> bool {
    let name = fonts.db().face(id).map(|face| face.post_script_name.as_str()).unwrap_or("");
    if let Some(color) = COLOR_FACES.with(|faces| faces.borrow().get(&id)
        .filter(|(cached, _)| cached == name).map(|(_, color)| *color)) { return color; }
    let color = fonts.db().with_face_data(id, |data, index| {
        swash::FontRef::from_index(data, index as usize).is_some_and(|font|
            [b"sbix", b"COLR", b"CBDT", b"SVG "].iter().any(|tag| font.table(swash::tag_from_bytes(tag)).is_some()))
    }).unwrap_or(false);
    COLOR_FACES.with(|faces| faces.borrow_mut().insert(id, (name.to_string(), color)));
    color
}

/// Emoji presentation participating code points and whether each defaults to
/// emoji presentation (`Emoji_Presentation=Yes`): every `Emoji=Yes` code
/// point that is not an emoji component (Unicode 17.0 `emoji-data.txt`), plus
/// the components with variation sequences (`#`, `*`, digits;
/// `emoji-variation-sequences.txt`). WPT `font-variant-emoji-003` expects
/// U+1FAE8, which has no variation sequence, to follow the property.
const PARTICIPATING: &[(u32, u32, bool)] = &[
    (0x23, 0x23, false), (0x2A, 0x2A, false), (0x30, 0x39, false), (0xA9, 0xA9, false),
    (0xAE, 0xAE, false), (0x203C, 0x203C, false), (0x2049, 0x2049, false), (0x2122, 0x2122, false),
    (0x2139, 0x2139, false), (0x2194, 0x2199, false), (0x21A9, 0x21AA, false),
    (0x231A, 0x231B, true), (0x2328, 0x2328, false), (0x23CF, 0x23CF, false),
    (0x23E9, 0x23EC, true), (0x23ED, 0x23EF, false), (0x23F0, 0x23F0, true),
    (0x23F1, 0x23F2, false), (0x23F3, 0x23F3, true), (0x23F8, 0x23FA, false),
    (0x24C2, 0x24C2, false), (0x25AA, 0x25AB, false), (0x25B6, 0x25B6, false),
    (0x25C0, 0x25C0, false), (0x25FB, 0x25FC, false), (0x25FD, 0x25FE, true),
    (0x2600, 0x2604, false), (0x260E, 0x260E, false), (0x2611, 0x2611, false),
    (0x2614, 0x2615, true), (0x2618, 0x2618, false), (0x261D, 0x261D, false),
    (0x2620, 0x2620, false), (0x2622, 0x2623, false), (0x2626, 0x2626, false),
    (0x262A, 0x262A, false), (0x262E, 0x262F, false), (0x2638, 0x263A, false),
    (0x2640, 0x2640, false), (0x2642, 0x2642, false), (0x2648, 0x2653, true),
    (0x265F, 0x2660, false), (0x2663, 0x2663, false), (0x2665, 0x2666, false),
    (0x2668, 0x2668, false), (0x267B, 0x267B, false), (0x267E, 0x267E, false),
    (0x267F, 0x267F, true), (0x2692, 0x2692, false), (0x2693, 0x2693, true),
    (0x2694, 0x2697, false), (0x2699, 0x2699, false), (0x269B, 0x269C, false),
    (0x26A0, 0x26A0, false), (0x26A1, 0x26A1, true), (0x26A7, 0x26A7, false),
    (0x26AA, 0x26AB, true), (0x26B0, 0x26B1, false), (0x26BD, 0x26BE, true), (0x26C4, 0x26C5, true),
    (0x26C8, 0x26C8, false), (0x26CE, 0x26CE, true), (0x26CF, 0x26CF, false),
    (0x26D1, 0x26D1, false), (0x26D3, 0x26D3, false), (0x26D4, 0x26D4, true),
    (0x26E9, 0x26E9, false), (0x26EA, 0x26EA, true), (0x26F0, 0x26F1, false),
    (0x26F2, 0x26F3, true), (0x26F4, 0x26F4, false), (0x26F5, 0x26F5, true),
    (0x26F7, 0x26F9, false), (0x26FA, 0x26FA, true), (0x26FD, 0x26FD, true),
    (0x2702, 0x2702, false), (0x2705, 0x2705, true), (0x2708, 0x2709, false),
    (0x270A, 0x270B, true), (0x270C, 0x270D, false), (0x270F, 0x270F, false),
    (0x2712, 0x2712, false), (0x2714, 0x2714, false), (0x2716, 0x2716, false),
    (0x271D, 0x271D, false), (0x2721, 0x2721, false), (0x2728, 0x2728, true),
    (0x2733, 0x2734, false), (0x2744, 0x2744, false), (0x2747, 0x2747, false),
    (0x274C, 0x274C, true), (0x274E, 0x274E, true), (0x2753, 0x2755, true), (0x2757, 0x2757, true),
    (0x2763, 0x2764, false), (0x2795, 0x2797, true), (0x27A1, 0x27A1, false),
    (0x27B0, 0x27B0, true), (0x27BF, 0x27BF, true), (0x2934, 0x2935, false),
    (0x2B05, 0x2B07, false), (0x2B1B, 0x2B1C, true), (0x2B50, 0x2B50, true), (0x2B55, 0x2B55, true),
    (0x3030, 0x3030, false), (0x303D, 0x303D, false), (0x3297, 0x3297, false),
    (0x3299, 0x3299, false), (0x1F004, 0x1F004, true), (0x1F0CF, 0x1F0CF, true),
    (0x1F170, 0x1F171, false), (0x1F17E, 0x1F17F, false), (0x1F18E, 0x1F18E, true),
    (0x1F191, 0x1F19A, true), (0x1F201, 0x1F201, true), (0x1F202, 0x1F202, false),
    (0x1F21A, 0x1F21A, true), (0x1F22F, 0x1F22F, true), (0x1F232, 0x1F236, true),
    (0x1F237, 0x1F237, false), (0x1F238, 0x1F23A, true), (0x1F250, 0x1F251, true),
    (0x1F300, 0x1F320, true), (0x1F321, 0x1F321, false), (0x1F324, 0x1F32C, false),
    (0x1F32D, 0x1F335, true), (0x1F336, 0x1F336, false), (0x1F337, 0x1F37C, true),
    (0x1F37D, 0x1F37D, false), (0x1F37E, 0x1F393, true), (0x1F396, 0x1F397, false),
    (0x1F399, 0x1F39B, false), (0x1F39E, 0x1F39F, false), (0x1F3A0, 0x1F3C7, true),
    (0x1F3C9, 0x1F3CA, true), (0x1F3CB, 0x1F3CE, false), (0x1F3CF, 0x1F3D3, true),
    (0x1F3D4, 0x1F3DF, false), (0x1F3E0, 0x1F3F0, true), (0x1F3F3, 0x1F3F3, false),
    (0x1F3F4, 0x1F3F4, true), (0x1F3F5, 0x1F3F5, false), (0x1F3F7, 0x1F3F7, false),
    (0x1F3F8, 0x1F3FA, true), (0x1F400, 0x1F43E, true), (0x1F43F, 0x1F43F, false),
    (0x1F440, 0x1F440, true), (0x1F441, 0x1F441, false), (0x1F442, 0x1F46B, true),
    (0x1F46E, 0x1F4FC, true), (0x1F4FD, 0x1F4FD, false), (0x1F4FF, 0x1F53D, true),
    (0x1F549, 0x1F54A, false), (0x1F54B, 0x1F54E, true), (0x1F550, 0x1F567, true),
    (0x1F56F, 0x1F570, false), (0x1F573, 0x1F579, false), (0x1F57A, 0x1F57A, true),
    (0x1F587, 0x1F587, false), (0x1F58A, 0x1F58D, false), (0x1F590, 0x1F590, false),
    (0x1F595, 0x1F596, true), (0x1F5A4, 0x1F5A4, true), (0x1F5A5, 0x1F5A5, false),
    (0x1F5A8, 0x1F5A8, false), (0x1F5B1, 0x1F5B2, false), (0x1F5BC, 0x1F5BC, false),
    (0x1F5C2, 0x1F5C4, false), (0x1F5D1, 0x1F5D3, false), (0x1F5DC, 0x1F5DE, false),
    (0x1F5E1, 0x1F5E1, false), (0x1F5E3, 0x1F5E3, false), (0x1F5E8, 0x1F5E8, false),
    (0x1F5EF, 0x1F5EF, false), (0x1F5F3, 0x1F5F3, false), (0x1F5FA, 0x1F5FA, false),
    (0x1F5FB, 0x1F64F, true), (0x1F680, 0x1F6A3, true), (0x1F6A6, 0x1F6B5, true),
    (0x1F6B7, 0x1F6C5, true), (0x1F6CB, 0x1F6CB, false), (0x1F6CC, 0x1F6CC, true),
    (0x1F6CD, 0x1F6CF, false), (0x1F6D0, 0x1F6D2, true), (0x1F6D5, 0x1F6D8, true),
    (0x1F6DC, 0x1F6DF, true), (0x1F6E0, 0x1F6E5, false), (0x1F6E9, 0x1F6E9, false),
    (0x1F6F0, 0x1F6F0, false), (0x1F6F3, 0x1F6F3, false), (0x1F6F4, 0x1F6FC, true),
    (0x1F7E0, 0x1F7EB, true), (0x1F7F0, 0x1F7F0, true), (0x1F90C, 0x1F930, true),
    (0x1F933, 0x1F93A, true), (0x1F93C, 0x1F93E, true), (0x1F940, 0x1F945, true),
    (0x1F947, 0x1F977, true), (0x1F979, 0x1F9AF, true), (0x1F9B4, 0x1F9FF, true),
    (0x1FA70, 0x1FA7C, true), (0x1FA80, 0x1FA8A, true), (0x1FA8E, 0x1FAC6, true),
    (0x1FAC8, 0x1FAC8, true), (0x1FACD, 0x1FADC, true), (0x1FADF, 0x1FAEA, true),
    (0x1FAEF, 0x1FAF8, true),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_follows_selectors_then_style_then_unicode_defaults() {
        // U+263A defaults to text, U+231A and U+1F600 to emoji.
        assert_eq!(cluster_presentation("\u{263a}", 0), Presentation::Any);
        assert_eq!(cluster_presentation("\u{231a}", 0), Presentation::PreferEmoji);
        assert_eq!(cluster_presentation("\u{263a}", EMOJI_EMOJI), Presentation::Emoji);
        assert_eq!(cluster_presentation("\u{231a}", EMOJI_TEXT), Presentation::Text);
        assert_eq!(cluster_presentation("\u{263a}\u{fe0f}", EMOJI_TEXT), Presentation::Emoji);
        assert_eq!(cluster_presentation("\u{231a}\u{fe0e}", EMOJI_EMOJI), Presentation::Text);
        assert_eq!(cluster_presentation("#", EMOJI_EMOJI), Presentation::Emoji);
        assert_eq!(cluster_presentation("\u{1f600}", EMOJI_TEXT), Presentation::Text);
        assert_eq!(cluster_presentation("\u{1fae8}", 0), Presentation::PreferEmoji);
        assert_eq!(cluster_presentation("\u{1fae8}", EMOJI_UNICODE), Presentation::Emoji);
        assert_eq!(cluster_presentation("\u{2139}", EMOJI_UNICODE), Presentation::Text);
        assert_eq!(cluster_presentation("\u{2139}", 0), Presentation::Any);
        // Skin-tone modifiers and regional indicators are components.
        assert_eq!(cluster_presentation("\u{1f3fb}", EMOJI_TEXT), Presentation::Any);
        assert_eq!(cluster_presentation("A", EMOJI_EMOJI), Presentation::Any);
        assert_eq!(PARTICIPATING.iter().map(|(start, end, _)| end - start + 1).sum::<u32>(), 1391);
    }
}
