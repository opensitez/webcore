//! css-fonts-4 §4.9 `font-display` block periods.
//!
//! While a web font face is loading inside its block period, text whose
//! first family is that face paints with an invisible fallback: layout keeps
//! the fallback metrics, and paint drops the glyphs. Layout publishes the
//! blocked families per font system after each font schedule/poll, and the
//! poll reports a change when a period ends so the page repaints.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// `auto` and `block`: css-fonts-4 recommends a 3s block period (Chrome 154
/// uses 3s for both).
pub(crate) const BLOCK_PERIOD: Duration = Duration::from_secs(3);
/// `fallback` and `optional`: an "extremely small" block period; the spec
/// recommends 100ms or less, as Chrome uses.
pub(crate) const SHORT_BLOCK_PERIOD: Duration = Duration::from_millis(100);

/// The block period of a face with this `font-display` value (`swap` has none).
pub(crate) fn block_period(display: Option<&str>) -> Duration {
    match display {
        Some("swap") => Duration::ZERO,
        Some("fallback" | "optional") => SHORT_BLOCK_PERIOD,
        _ => BLOCK_PERIOD,
    }
}

/// One `@font-face` of a family that has a face in its block period.
/// css-fonts-4 §4.9 blocks text only where that face is the one font
/// matching (§5.2) would use, so paint needs the family's other started faces
/// too: their descriptors and unicode-range decide per character.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PublishedFace {
    /// The raw `font-weight` descriptor (a single value or a range).
    pub weight: Option<String>,
    pub style: fontdb::Style,
    pub stretch: fontdb::Stretch,
    /// The parsed `unicode-range`; `None` covers every character.
    pub ranges: Option<Vec<(u32, u32)>>,
    /// The end of the block period while the face is loading; `None` once it
    /// has loaded (or failed), when it no longer hides text.
    pub until: Option<Instant>,
}

impl PublishedFace {
    fn covers(&self, ch: char) -> bool {
        self.ranges.as_ref().is_none_or(|ranges|
            ranges.iter().any(|&(start, end)| (start..=end).contains(&(ch as u32))))
    }
}

/// Families (lower-cased) with a face in its block period, per font system.
static BLOCKED: Mutex<Option<HashMap<usize, Vec<(String, Vec<PublishedFace>)>>>> = Mutex::new(None);
/// Fast path for paint: no font system has a blocked family.
static ANY_BLOCKED: AtomicBool = AtomicBool::new(false);

fn blocking(entries: &[(String, Vec<PublishedFace>)]) -> Vec<(String, Instant)> {
    entries.iter().flat_map(|(family, faces)| faces.iter()
        .filter_map(|face| face.until.map(|until| (family.clone(), until)))).collect()
}

/// Replaces the published families of font system `key`. Returns whether a
/// blocking face left the set, so its fallback text must repaint. A period
/// that starts needs no extra frame: the text is hidden from its next paint.
pub(crate) fn publish(key: usize, mut families: Vec<(String, Vec<PublishedFace>)>) -> bool {
    families.retain(|(_, faces)| faces.iter().any(|face| face.until.is_some()));
    families.sort_by(|a, b| a.0.cmp(&b.0));
    let mut blocked = BLOCKED.lock().unwrap_or_else(|poison| poison.into_inner());
    let map = blocked.get_or_insert_with(HashMap::new);
    let before = map.get(&key).map(|entries| blocking(entries)).unwrap_or_default();
    let after = blocking(&families);
    let changed = before.iter().any(|entry| !after.contains(entry));
    if families.is_empty() { map.remove(&key); } else { map.insert(key, families); }
    ANY_BLOCKED.store(!map.is_empty(), Ordering::Relaxed);
    changed
}

/// A hash of font system `key`'s blocking faces (0 when none), for caches of
/// painted text, such as SVG rasters, that must refresh when a period ends.
pub(crate) fn blocking_signature(key: usize) -> u64 {
    if !ANY_BLOCKED.load(Ordering::Relaxed) { return 0; }
    let blocked = BLOCKED.lock().unwrap_or_else(|poison| poison.into_inner());
    let Some(entries) = blocked.as_ref().and_then(|map| map.get(&key)) else { return 0 };
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    blocking(entries).hash(&mut hasher);
    hasher.finish() | 1
}

/// The earliest block-period end of font system `key`.
pub(crate) fn next_deadline(key: usize) -> Option<Instant> {
    if !ANY_BLOCKED.load(Ordering::Relaxed) { return None; }
    let blocked = BLOCKED.lock().unwrap_or_else(|poison| poison.into_inner());
    blocked.as_ref()?.get(&key).map(|entries| blocking(entries))?.into_iter().map(|(_, until)| until).min()
}

/// The first family of a `font-family` list, unquoted and lower-cased.
fn first_family(list: &str) -> String {
    let list = crate::types::CjkLocale::split_family(list).1;
    let mut quote = None;
    let mut end = list.len();
    for (index, ch) in list.char_indices() {
        match (quote, ch) {
            (None, '"' | '\'') => quote = Some(ch),
            (Some(open), _) if ch == open => quote = None,
            (None, ',') => { end = index; break; }
            _ => {}
        }
    }
    let name = list[..end].trim();
    let name = name.strip_prefix(['"', '\'']).and_then(|name| name.strip_suffix(['"', '\''])).unwrap_or(name);
    name.trim().to_ascii_lowercase()
}

/// The face text with this weight/style/stretch request would use among
/// `faces` (css-fonts-4 §5.2: stretch, then style, then weight, with a weight
/// range clamping the request). Ties keep the later declaration, as the
/// cascade-ordered face list does.
fn best_match<'a>(faces: &[&'a PublishedFace], weight: u16, style: fontdb::Style,
    stretch: fontdb::Stretch) -> Option<&'a PublishedFace> {
    let mut db = fontdb::Database::new();
    let empty = std::sync::Arc::new(Vec::<u8>::new());
    let ids: Vec<_> = faces.iter().rev().map(|face| {
        let range: Vec<f32> = face.weight.as_deref().unwrap_or("normal").split_whitespace()
            .filter_map(|value| match value.to_ascii_lowercase().as_str() {
                "normal" | "auto" => Some(400.0), "bold" => Some(700.0), value => value.parse().ok(),
            }).collect();
        let used = match range.as_slice() {
            [min, max] => (weight as f32).clamp(min.min(*max), max.max(*min)),
            [value] => *value,
            _ => 400.0,
        };
        db.push_face_info(fontdb::FaceInfo {
            id: fontdb::ID::dummy(), source: fontdb::Source::Binary(empty.clone()), index: 0,
            families: vec![("m".into(), fontdb::Language::English_UnitedStates)],
            post_script_name: String::new(), style: face.style,
            weight: fontdb::Weight(used.round() as u16), stretch: face.stretch, monospaced: false,
        })
    }).collect();
    let best = db.query(&fontdb::Query {
        families: &[fontdb::Family::Name("m")], weight: fontdb::Weight(weight), stretch, style,
    })?;
    ids.iter().position(|id| *id == best).map(|index| faces[faces.len() - 1 - index])
}

/// Text in `font_family` with this request paints invisibly: for one of its
/// characters, the first family's matching face (§5.2, unicode-range
/// included) is still in its block period (§4.9). `text: None` asks about the
/// family as a whole. Characters outside every published face's range fall
/// through to later families and are never blocked by this one; an
/// installed or loaded first family is never published.
pub(crate) fn hides_text_for(font_system: Option<*mut cosmic_text::FontSystem>, font_family: &str,
    weight: u16, style: fontdb::Style, stretch: fontdb::Stretch, text: Option<&str>) -> bool {
    hidden_text(font_system, font_family, weight, style, stretch, text, None)
}

/// [`hides_text_for`]; with `ranges`, collects every hidden character's
/// byte range of `text` instead of stopping at the first.
fn hidden_text(font_system: Option<*mut cosmic_text::FontSystem>, font_family: &str,
    weight: u16, style: fontdb::Style, stretch: fontdb::Stretch, text: Option<&str>,
    ranges: Option<&mut Vec<std::ops::Range<usize>>>) -> bool {
    if !ANY_BLOCKED.load(Ordering::Relaxed) { return false; }
    let Some(key) = font_system.map(|fonts| fonts as usize) else { return false };
    let now = now();
    let blocked = BLOCKED.lock().unwrap_or_else(|poison| poison.into_inner());
    let Some(entries) = blocked.as_ref().and_then(|map| map.get(&key)) else { return false };
    let hidden = |candidates: Vec<&PublishedFace>| best_match(&candidates, weight, style, stretch)
        .and_then(|face| face.until).is_some_and(|until| now < until);
    let Some(text) = text else {
        let family = first_family(font_family);
        return entries.iter().find(|(name, _)| *name == family)
            .is_some_and(|(_, faces)| hidden(faces.iter().collect()));
    };
    // The family list in order: published (web) families by their faces'
    // ranges; a generic family is taken to cover every character; any other
    // family the font system has covers the characters its faces' `cmap`s
    // map (§5.2 per-character fallback), and a missing family is skipped.
    let list = crate::css::font::font_families_for_render(font_family);
    let published: Vec<_> = list.iter().map(|family| {
        let name = family.name.to_ascii_lowercase();
        entries.iter().find(|(entry, _)| *entry == name).map(|(_, faces)| faces)
    }).collect();
    if published.iter().all(Option::is_none) { return false; }
    let fonts = font_system.map(|fonts| unsafe { &*fonts });
    enum Family<'a> { Published(&'a Vec<PublishedFace>), Generic, Installed(Vec<fontdb::ID>) }
    let families: Vec<Family<'_>> = list.iter().zip(published).map(|(family, published)| {
        if let Some(faces) = published { return Family::Published(faces); }
        if !family.quoted && crate::layout::inline_layout::is_generic_family_keyword(&family.name) {
            return Family::Generic;
        }
        Family::Installed(fonts.map(|fonts| fonts.db().faces()
            .filter(|face| face.families.iter().any(|(face_family, _)| face_family.eq_ignore_ascii_case(&family.name)))
            .map(|face| face.id).collect()).unwrap_or_default())
    }).collect();
    let maps = |id: fontdb::ID, ch: char| fonts.and_then(|fonts| fonts.db().with_face_data(id, |data, index|
        swash::FontRef::from_index(data, index as usize).is_some_and(|font| font.charmap().map(ch) != 0)))
        .unwrap_or(false);
    let mut seen: Vec<(char, bool)> = Vec::new();
    let mut blocked = |ch: char| {
        if let Some(&(_, known)) = seen.iter().find(|(known, _)| *known == ch) { return known; }
        let verdict = 'families: {
            for family in &families {
                match family {
                    Family::Published(faces) => {
                        let candidates: Vec<_> = faces.iter().filter(|face| face.covers(ch)).collect();
                        if !candidates.is_empty() { break 'families hidden(candidates); }
                    }
                    Family::Generic => break 'families false,
                    Family::Installed(ids) => if ids.iter().any(|&id| maps(id, ch)) { break 'families false; },
                }
            }
            false
        };
        seen.push((ch, verdict));
        verdict
    };
    if let Some(ranges) = ranges {
        for (at, ch) in text.char_indices().filter(|(_, ch)| !ch.is_whitespace()) {
            if !blocked(ch) { continue; }
            match ranges.last_mut() {
                Some(last) if last.end == at => last.end = at + ch.len_utf8(),
                _ => ranges.push(at..at + ch.len_utf8()),
            }
        }
        return !ranges.is_empty();
    }
    text.chars().filter(|ch| !ch.is_whitespace()).any(blocked)
}

/// The byte ranges of `text` whose characters [`hides_text_for`] hides
/// (whitespace between hidden characters is not included).
pub(crate) fn hidden_style_ranges(font_system: Option<*mut cosmic_text::FontSystem>,
    style: &crate::types::ComputedStyle, text: &str) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    if !ANY_BLOCKED.load(Ordering::Relaxed) { return ranges; }
    let (weight, font_style, stretch) = style_request(style);
    hidden_text(font_system, &style.font.font_family, weight, font_style, stretch, Some(text), Some(&mut ranges));
    ranges
}

/// [`hides_text_for`] for a regular (400, normal) request about the whole family.
pub(crate) fn hides_text(font_system: Option<*mut cosmic_text::FontSystem>, font_family: &str) -> bool {
    hides_text_for(font_system, font_family, 400, fontdb::Style::Normal, fontdb::Stretch::Normal, None)
}

/// [`hides_text_for`] for a computed style's font and a run of its text.
pub(crate) fn hides_style_text(font_system: Option<*mut cosmic_text::FontSystem>,
    style: &crate::types::ComputedStyle, text: &str) -> bool {
    if !ANY_BLOCKED.load(Ordering::Relaxed) { return false; }
    let (weight, font_style, stretch) = style_request(style);
    hides_text_for(font_system, &style.font.font_family, weight, font_style, stretch, Some(text))
}

/// `visible` (all of `text` when `None`) less the `hidden` byte ranges
/// (sorted, disjoint); `None` when nothing stays visible.
pub(crate) fn visibility_without(text: &str, visible: Option<&crate::renderer::display_list::TextVisibility>,
    hidden: &[std::ops::Range<usize>]) -> Option<crate::renderer::display_list::TextVisibility> {
    use crate::renderer::display_list::{TextVisibility, TextVisibleRange};
    let base: Vec<TextVisibleRange> = visible.map_or_else(
        || vec![TextVisibleRange { range: 0..text.len(), allow_partial_cluster: false }],
        |visible| visible.ranges().to_vec());
    let mut out = Vec::new();
    for item in base {
        let mut start = item.range.start;
        for cut in hidden.iter().filter(|cut| cut.end > item.range.start && cut.start < item.range.end) {
            if cut.start > start {
                out.push(TextVisibleRange { range: start..cut.start, allow_partial_cluster: item.allow_partial_cluster });
            }
            start = start.max(cut.end);
        }
        if start < item.range.end {
            out.push(TextVisibleRange { range: start..item.range.end, allow_partial_cluster: item.allow_partial_cluster });
        }
    }
    if out.is_empty() { return None; }
    TextVisibility::new(text, out)
}

fn style_request(style: &crate::types::ComputedStyle) -> (u16, fontdb::Style, fontdb::Stretch) {
    let font_style = match style.font.font_style {
        crate::types::FontStyle::Normal => fontdb::Style::Normal,
        crate::types::FontStyle::Italic => fontdb::Style::Italic,
        crate::types::FontStyle::Oblique => fontdb::Style::Oblique,
    };
    (style.used_font_weight().value(), font_style,
        crate::layout::inline_layout::stretch_from_percent(style.font.font_stretch))
}

fn now() -> Instant {
    #[cfg(any(test, feature = "replay"))]
    if let Some(now) = crate::frame::inset_animation_work_tests::now() { return now; }
    Instant::now()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_family_unquotes_and_lowercases() {
        assert_eq!(first_family("\"My Font\", sans-serif"), "my font");
        assert_eq!(first_family("'A,B', serif"), "a,b");
        assert_eq!(first_family("Webby"), "webby");
    }

    #[test]
    fn block_periods_follow_font_display() {
        assert_eq!(block_period(None), BLOCK_PERIOD);
        assert_eq!(block_period(Some("auto")), BLOCK_PERIOD);
        assert_eq!(block_period(Some("block")), BLOCK_PERIOD);
        assert_eq!(block_period(Some("swap")), Duration::ZERO);
        assert_eq!(block_period(Some("fallback")), SHORT_BLOCK_PERIOD);
        assert_eq!(block_period(Some("optional")), SHORT_BLOCK_PERIOD);
    }

    #[test]
    fn published_families_hide_text_until_their_deadline() {
        // Only the address keys the set; this test owns a unique one.
        let mut slot = 0u64;
        let key = &mut slot as *mut u64 as *mut cosmic_text::FontSystem;
        let later = Instant::now() + Duration::from_secs(60);
        let face = |until| vec![("webby".to_string(), vec![PublishedFace { weight: None,
            style: fontdb::Style::Normal, stretch: fontdb::Stretch::Normal, ranges: None, until }])];
        assert!(!publish(key as usize, face(Some(later))), "a period starting is not a repaint");
        assert!(hides_text(Some(key), "\"Webby\", sans-serif"));
        assert!(!hides_text(Some(key), "sans-serif, Webby"));
        assert!(!hides_text(None, "Webby"));
        assert!(!publish(key as usize, face(Some(later))), "same families");
        assert!(publish(key as usize, face(None)), "a face that loads leaves the blocking set");
        assert!(!hides_text(Some(key), "Webby"), "a loaded face no longer hides text");
        assert!(!publish(key as usize, face(Some(Instant::now() - Duration::from_millis(1)))));
        assert!(!hides_text(Some(key), "Webby"), "an ended period no longer hides text");
        assert!(publish(key as usize, Vec::new()));
        assert_eq!(next_deadline(key as usize), None);
    }

    /// §4.9 + §5.2: a character is blocked only when the face matching would
    /// pick for it is loading: per weight/style face and per unicode-range.
    #[test]
    fn blocking_follows_per_character_face_matching() {
        let mut slot = 0u64;
        let key = &mut slot as *mut u64 as *mut cosmic_text::FontSystem;
        let later = Some(Instant::now() + Duration::from_secs(60));
        let face = |weight: &str, style, ranges: Option<Vec<(u32, u32)>>, until| PublishedFace {
            weight: Some(weight.into()), style, stretch: fontdb::Stretch::Normal, ranges, until };
        let latin = Some(vec![(0x20, 0x7f)]);
        let cjk = Some(vec![(0x4e00, 0x9fff)]);
        publish(key as usize, vec![("webby".into(), vec![
            face("400", fontdb::Style::Normal, latin.clone(), None),
            face("700", fontdb::Style::Normal, latin.clone(), later),
            face("100 900", fontdb::Style::Normal, cjk, later),
            face("400", fontdb::Style::Italic, latin, None),
        ])]);
        let hides = |weight, style, text| hides_text_for(Some(key), "Webby", weight, style,
            fontdb::Stretch::Normal, Some(text));
        assert!(!hides(400, fontdb::Style::Normal, "Latin"), "the loaded regular face is used");
        assert!(hides(700, fontdb::Style::Normal, "Latin"), "the loading bold face is used");
        assert!(hides(400, fontdb::Style::Normal, "漢"), "the loading CJK subset covers it");
        assert!(hides(400, fontdb::Style::Normal, "A 漢"), "a run with a blocked character");
        assert!(!hides(400, fontdb::Style::Normal, "ä€"), "outside every range: a later family");
        assert!(!hides(700, fontdb::Style::Italic, "Latin"), "italic matches the loaded italic face");
        publish(key as usize, Vec::new());
    }

    /// Only the blocked characters of a run hide (§4.9 per face): the
    /// ranges of a mixed run and the visibility mask left for paint.
    #[test]
    fn mixed_runs_hide_only_their_blocked_characters() {
        let mut slot = 0u64;
        let key = &mut slot as *mut u64 as *mut cosmic_text::FontSystem;
        let later = Some(Instant::now() + Duration::from_secs(60));
        let face = |ranges, until| PublishedFace { weight: None, style: fontdb::Style::Normal,
            stretch: fontdb::Stretch::Normal, ranges, until };
        publish(key as usize, vec![("webby".into(), vec![
            face(Some(vec![(0x41, 0x5a)]), None), face(Some(vec![(0x4e00, 0x9fff)]), later)])]);
        let mut ranges = Vec::new();
        let text = "AB 漢字 C漢";
        assert!(hidden_text(Some(key), "Webby", 400, fontdb::Style::Normal, fontdb::Stretch::Normal,
            Some(text), Some(&mut ranges)));
        assert_eq!(ranges, vec![3..9, 11..14]);
        let visible = visibility_without(text, None, &ranges).unwrap();
        let spans: Vec<_> = visible.ranges().iter().map(|item| item.range.clone()).collect();
        assert_eq!(spans, vec![0..3, 9..11]);
        assert!(visibility_without("漢", None, &[0..3]).is_none(), "nothing left visible");
        publish(key as usize, Vec::new());
    }

    /// Characters a family does not cover fall to the next family in the
    /// list (§5.2), which may itself be a loading web font.
    #[test]
    fn blocking_follows_the_family_list() {
        let mut fonts = cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), fontdb::Database::new());
        let key = &mut fonts as *mut cosmic_text::FontSystem;
        let later = Some(Instant::now() + Duration::from_secs(60));
        let face = |ranges, until| PublishedFace { weight: None, style: fontdb::Style::Normal,
            stretch: fontdb::Stretch::Normal, ranges, until };
        publish(key as usize, vec![
            ("latin".into(), vec![face(Some(vec![(0x20, 0x7e)]), None)]),
            ("cjk".into(), vec![face(Some(vec![(0x4e00, 0x9fff)]), later)]),
        ]);
        let hides = |family: &str, text| hides_text_for(Some(key), family, 400, fontdb::Style::Normal,
            fontdb::Stretch::Normal, Some(text));
        assert!(!hides("Latin, Cjk", "abc"), "the loaded Latin face covers it");
        assert!(hides("Latin, Cjk", "漢"), "the loading CJK family covers it");
        assert!(hides("'Not Installed', Cjk", "漢"), "a missing family is skipped");
        assert!(!hides("Latin, serif, Cjk", "漢"), "a generic family covers it first");
        assert!(!hides("Cjk", "abc"), "outside every range");
        publish(key as usize, Vec::new());
    }

    /// An installed family covers only the characters its `cmap` maps; the
    /// rest fall through to a later, possibly loading, web family.
    #[test]
    fn installed_families_cover_only_their_cmap() {
        let mut database = fontdb::Database::new();
        database.load_font_data(include_bytes!("../tests/fixtures/fonts/VeraMono.ttf").to_vec());
        let name = database.faces().next().unwrap().families[0].0.clone();
        let mut fonts = cosmic_text::FontSystem::new_with_locale_and_db("en-US".into(), database);
        let key = &mut fonts as *mut cosmic_text::FontSystem;
        let later = Some(Instant::now() + Duration::from_secs(60));
        publish(key as usize, vec![("cjk".into(), vec![PublishedFace { weight: None,
            style: fontdb::Style::Normal, stretch: fontdb::Stretch::Normal, ranges: None, until: later }])]);
        let hides = |text| hides_text_for(Some(key), &format!("'{name}', Cjk"), 400, fontdb::Style::Normal,
            fontdb::Stretch::Normal, Some(text));
        assert!(!hides("abc"), "the installed face maps Latin");
        assert!(hides("漢"), "the installed face lacks it: the loading web family is next");
        publish(key as usize, Vec::new());
    }
}
