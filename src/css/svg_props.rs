//! SVG 2 painting and text properties that the shared cascade computes for
//! projected inline SVG: `clip-rule` (css-masking-1 §6.1), `text-anchor`
//! (SVG 2 §11.10.1), `dominant-baseline` (css-inline-3 §4.1), and
//! `marker-start`/`-mid`/`-end` with the `marker` shorthand (SVG 2 §11.6.4).
//! SVG 2 path-length is non-inherited. The SVG painter reads all these values.

use super::properties::PropertyId;
use super::property_defs::PropertyDef;
use crate::types::{ComputedStyle, CssLength};
use std::sync::Arc;

/// `text-anchor` keywords, indexed by `RareStyle::svg_text_anchor`.
pub(crate) const TEXT_ANCHORS: [&str; 3] = ["start", "middle", "end"];
/// `dominant-baseline` keywords, indexed by `RareStyle::svg_dominant_baseline`.
pub(crate) const DOMINANT_BASELINES: [&str; 9] = ["auto", "text-bottom", "alphabetic", "ideographic",
    "middle", "central", "mathematical", "hanging", "text-top"];

fn keyword_index(words: &[&str], value: &str) -> Option<u8> {
    words.iter().position(|word| super::syntax::keyword_eq(value.trim(), word)).map(|index| index as u8)
}

/// `none | <url>`: `Some(None)` for `none`, `Some(Some(url("…")))` for a
/// URL (serialized as Chrome 155 does), `None` when invalid.
pub(crate) fn parse_marker(value: &str) -> Option<Option<Arc<str>>> {
    let value = value.trim();
    if super::syntax::keyword_eq(value, "none") { return Some(None); }
    let inner = value.strip_prefix("url(").or_else(|| value.strip_prefix("URL("))?.strip_suffix(')')?.trim();
    let inner = inner.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
        .or_else(|| inner.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(inner);
    if inner.contains(['"', '\\']) { return None; }
    Some(Some(Arc::from(format!("url(\"{inner}\")"))))
}

pub(crate) fn declaration_valid(id: PropertyId, value: &str) -> bool {
    match id {
        PropertyId::SvgPathLength => parse_path_length(value).is_some(),
        PropertyId::ClipRule => keyword_index(&["nonzero", "evenodd"], value).is_some(),
        PropertyId::TextAnchor => keyword_index(&TEXT_ANCHORS, value).is_some(),
        PropertyId::DominantBaseline => keyword_index(&DOMINANT_BASELINES, value).is_some(),
        PropertyId::MarkerStart | PropertyId::MarkerMid | PropertyId::MarkerEnd | PropertyId::Marker =>
            parse_marker(value).is_some(),
        _ => false,
    }
}

/// SVG 2 §9.6.2 uses non-negative lengths and a `none` initial value.
pub(crate) fn parse_path_length(value: &str) -> Option<Option<CssLength>> {
    if super::syntax::keyword_eq(value.trim(), "none") { return Some(None); }
    super::value_parse::parse_box_length(value, super::value_parse::BoxLengthGrammar::Padding)
        .filter(|length| !length.is_auto() && !length.has_percentage()).map(Some)
}

/// SVG 2 §9.6.1: the presentation attribute's unitless number is in pixels.
pub(crate) fn path_length_hint(value: &str) -> Option<f32> {
    value.trim().parse::<f32>().ok().filter(|value| value.is_finite() && *value >= 0.0)
}

pub(crate) fn path_length(style: &ComputedStyle) -> Option<&CssLength> {
    style.rare().svg_path.as_ref()?.path_length.as_ref()
}

fn set_path_length(style: &mut ComputedStyle, length: Option<CssLength>) {
    if path_length(style) == length.as_ref() { return; }
    let group = &mut style.rare_mut().svg_path;
    if length.is_none() && group.as_ref().is_none_or(|path| path.markers.iter().all(Option::is_none)) {
        *group = None;
    } else {
        Arc::make_mut(group.get_or_insert_with(Arc::default)).path_length = length;
    }
}

pub(crate) fn finalize_path_length(style: &mut ComputedStyle, resolve: &impl Fn(&CssLength) -> f32) {
    let Some(length) = path_length(style).filter(|length| !matches!(length, CssLength::Px(_) | CssLength::Zero))
    else { return; };
    let pixels = resolve(length).max(0.0);
    set_path_length(style, Some(CssLength::Px(pixels)));
}

fn markers(style: &ComputedStyle) -> [Option<Arc<str>>; 3] {
    style.rare().svg_path.as_ref().map(|path| path.markers.clone()).unwrap_or_default()
}

fn set_markers(style: &mut ComputedStyle, markers: [Option<Arc<str>>; 3]) {
    if style.rare().svg_path.as_ref().is_some_and(|path| path.markers == markers) { return; }
    if markers.iter().all(Option::is_none) && path_length(style).is_none() {
        if style.rare().svg_path.is_some() { style.rare_mut().svg_path = None; }
        return;
    }
    let group = &mut style.rare_mut().svg_path;
    Arc::make_mut(group.get_or_insert_with(Arc::default)).markers = markers;
}

fn set_marker(style: &mut ComputedStyle, slots: std::ops::Range<usize>, value: &str) {
    let Some(marker) = parse_marker(value) else { return };
    let mut current = markers(style);
    for slot in slots { current[slot] = marker.clone(); }
    set_markers(style, current);
}

fn copy_markers(dst: &mut ComputedStyle, src: &ComputedStyle, slots: std::ops::Range<usize>) {
    let source = markers(src);
    let mut current = markers(dst);
    for slot in slots { current[slot] = source[slot].clone(); }
    set_markers(dst, current);
}

macro_rules! def {
    ($id:ident, $name:literal, $apply:expr, $copy:expr, $longhands:expr) => {
        &PropertyDef { id: PropertyId::$id, name: $name, inherited: true, apply: $apply, copy: $copy,
            longhands: $longhands }
    };
}

pub(crate) fn property_def(id: PropertyId) -> Option<&'static PropertyDef> {
    Some(match id {
        PropertyId::SvgPathLength => &PropertyDef {
            id: PropertyId::SvgPathLength, name: "path-length", inherited: false,
            apply: |style, value| {
                if let Some(length) = parse_path_length(value) { set_path_length(style, length); }
            },
            copy: |dst, src| set_path_length(dst, path_length(src).cloned()),
            longhands: &[],
        },
        PropertyId::ClipRule => def!(ClipRule, "clip-rule",
            |s, v| if let Some(index) = keyword_index(&["nonzero", "evenodd"], v) {
                let evenodd = index == 1;
                if s.rare().svg_clip_evenodd != evenodd { s.rare_mut().svg_clip_evenodd = evenodd; }
            },
            |d, s| if d.rare().svg_clip_evenodd != s.rare().svg_clip_evenodd {
                d.rare_mut().svg_clip_evenodd = s.rare().svg_clip_evenodd;
            }, &[]),
        PropertyId::TextAnchor => def!(TextAnchor, "text-anchor",
            |s, v| if let Some(index) = keyword_index(&TEXT_ANCHORS, v) {
                if s.rare().svg_text_anchor != index { s.rare_mut().svg_text_anchor = index; }
            },
            |d, s| if d.rare().svg_text_anchor != s.rare().svg_text_anchor {
                d.rare_mut().svg_text_anchor = s.rare().svg_text_anchor;
            }, &[]),
        PropertyId::DominantBaseline => def!(DominantBaseline, "dominant-baseline",
            |s, v| if let Some(index) = keyword_index(&DOMINANT_BASELINES, v) {
                if s.rare().svg_dominant_baseline != index { s.rare_mut().svg_dominant_baseline = index; }
            },
            |d, s| if d.rare().svg_dominant_baseline != s.rare().svg_dominant_baseline {
                d.rare_mut().svg_dominant_baseline = s.rare().svg_dominant_baseline;
            }, &[]),
        PropertyId::MarkerStart => def!(MarkerStart, "marker-start", |s, v| set_marker(s, 0..1, v),
            |d, s| copy_markers(d, s, 0..1), &[]),
        PropertyId::MarkerMid => def!(MarkerMid, "marker-mid", |s, v| set_marker(s, 1..2, v),
            |d, s| copy_markers(d, s, 1..2), &[]),
        PropertyId::MarkerEnd => def!(MarkerEnd, "marker-end", |s, v| set_marker(s, 2..3, v),
            |d, s| copy_markers(d, s, 2..3), &[]),
        PropertyId::Marker => def!(Marker, "marker", |s, v| set_marker(s, 0..3, v),
            |d, s| copy_markers(d, s, 0..3),
            &[PropertyId::MarkerStart, PropertyId::MarkerMid, PropertyId::MarkerEnd]),
        _ => return None,
    })
}

pub(crate) fn property_id(name: &str) -> Option<PropertyId> {
    Some(match name {
        "clip-rule" => PropertyId::ClipRule,
        "text-anchor" => PropertyId::TextAnchor,
        "dominant-baseline" => PropertyId::DominantBaseline,
        "marker-start" => PropertyId::MarkerStart,
        "marker-mid" => PropertyId::MarkerMid,
        "marker-end" => PropertyId::MarkerEnd,
        "marker" => PropertyId::Marker,
        _ => return None,
    })
}

/// `getComputedStyle` serialization; `None` for other properties.
pub(crate) fn serialize(style: &ComputedStyle, name: &str) -> Option<String> {
    let rare = style.rare();
    let marker = |slot: usize| markers(style)[slot].as_deref().unwrap_or("none").to_owned();
    Some(match name {
        "clip-rule" => if rare.svg_clip_evenodd { "evenodd" } else { "nonzero" }.to_owned(),
        "text-anchor" => TEXT_ANCHORS[usize::from(rare.svg_text_anchor).min(2)].to_owned(),
        "dominant-baseline" => DOMINANT_BASELINES[usize::from(rare.svg_dominant_baseline).min(8)].to_owned(),
        "marker-start" => marker(0),
        "marker-mid" => marker(1),
        "marker-end" => marker(2),
        // A shorthand serializes only when its longhands agree.
        "marker" => {
            let all = markers(style);
            if all[0] == all[1] && all[1] == all[2] { marker(0) } else { String::new() }
        }
        _ => return None,
    })
}
