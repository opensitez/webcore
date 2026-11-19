//! Typed SVG animation element metadata.
//!
//! This module only models parsed animation declarations. Timeline sampling and
//! applying animated values are a later integration step.

use super::{SvgAttribute, SvgDocument, SvgElementKind, SvgNode};
use crate::css::parse_color;
use crate::svg::path::{measure_path, parse_path_data};
use crate::types::WebCore;
use crate::types::{EasingFn, apply_easing};
use std::collections::HashMap;

pub(crate) const WEBCORE_ANIMATED_ATTR_NS: &str = "webcore";
pub(crate) const WEBCORE_ANIMATED_ATTR_PREFIX: &str = "animated-";

#[derive(Clone, Debug, PartialEq)]
pub struct SvgAnimationElement {
    pub kind: SvgAnimationKind,
    pub target_attribute: Option<String>,
    pub href: Option<String>,
    pub begin: Vec<SvgAnimationTime>,
    pub dur: Option<SvgAnimationTime>,
    pub end: Vec<SvgAnimationTime>,
    pub min: Option<SvgAnimationTime>,
    pub max: Option<SvgAnimationTime>,
    pub repeat_dur: Option<SvgAnimationTime>,
    pub repeat_count: SvgRepeatCount,
    pub restart: SvgAnimationRestart,
    pub fill_mode: SvgAnimationFillMode,
    pub calc_mode: SvgCalcMode,
    pub additive: SvgAdditiveMode,
    pub accumulate: SvgAccumulateMode,
    pub key_times: Vec<f32>,
    pub key_splines: Vec<[f32; 4]>,
    pub key_points: Vec<f32>,
    pub values: SvgAnimationValues,
    pub transform_type: Option<SvgAnimateTransformType>,
    pub rotate: Option<SvgAnimateMotionRotate>,
    pub path: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SvgAnimationKind {
    Animate,
    AnimateColor,
    AnimateTransform,
    AnimateMotion,
    Set,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SvgAnimationTime {
    Seconds(f32),
    Indefinite,
    Syncbase {
        id: String,
        event: SvgSyncbaseEvent,
        offset: f32,
    },
    Eventbase {
        id: String,
        event: String,
        offset: f32,
    },
    AccessKey {
        key: String,
        offset: f32,
    },
    Event {
        event: String,
        offset: f32,
    },
    Media,
    Wallclock(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SvgSyncbaseEvent {
    Begin,
    End,
    Repeat(u32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum SvgRepeatCount {
    Once,
    Count(f32),
    Indefinite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SvgAnimationRestart {
    Always,
    WhenNotActive,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SvgAnimationFillMode {
    Remove,
    Freeze,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SvgCalcMode {
    Linear,
    Discrete,
    Paced,
    Spline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SvgAdditiveMode {
    Replace,
    Sum,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SvgAccumulateMode {
    None,
    Sum,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SvgAnimationValues {
    pub from: Option<String>,
    pub to: Option<String>,
    pub by: Option<String>,
    pub values: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SvgAnimateTransformType {
    Translate,
    Scale,
    Rotate,
    SkewX,
    SkewY,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SvgAnimateMotionRotate {
    Auto,
    AutoReverse,
    Angle(f32),
}

pub(crate) type SvgAnimationOverride = (Vec<usize>, String, String);
pub(crate) type SvgAnimationControl = (Vec<usize>, String, f32);

pub(crate) fn parse_animation_element(node: &SvgNode) -> Option<SvgAnimationElement> {
    let kind = match node.kind {
        SvgElementKind::Animate => SvgAnimationKind::Animate,
        SvgElementKind::AnimateColor => SvgAnimationKind::AnimateColor,
        SvgElementKind::AnimateTransform => SvgAnimationKind::AnimateTransform,
        SvgElementKind::AnimateMotion => SvgAnimationKind::AnimateMotion,
        SvgElementKind::Set => SvgAnimationKind::Set,
        _ => return None,
    };

    Some(SvgAnimationElement {
        kind,
        target_attribute: node
            .attr_ascii_case_insensitive("attributeName")
            .map(str::to_string),
        href: node
            .attr_ascii_case_insensitive("href")
            .or_else(|| attr_ns(node, "xlink", "href"))
            .map(str::to_string),
        begin: parse_time_list(node.attr_ascii_case_insensitive("begin"))
            .unwrap_or_else(|| vec![SvgAnimationTime::Seconds(0.0)]),
        dur: node
            .attr_ascii_case_insensitive("dur")
            .and_then(parse_time_value),
        end: parse_time_list(node.attr_ascii_case_insensitive("end")).unwrap_or_default(),
        min: node
            .attr_ascii_case_insensitive("min")
            .and_then(parse_time_value),
        max: node
            .attr_ascii_case_insensitive("max")
            .and_then(parse_time_value),
        repeat_dur: node
            .attr_ascii_case_insensitive("repeatDur")
            .and_then(parse_time_value),
        repeat_count: parse_repeat_count(node.attr_ascii_case_insensitive("repeatCount")),
        restart: parse_restart(node.attr_ascii_case_insensitive("restart")),
        fill_mode: parse_fill_mode(node.attr_ascii_case_insensitive("fill")),
        calc_mode: parse_calc_mode_for_kind(node.attr_ascii_case_insensitive("calcMode"), kind),
        additive: parse_additive(node.attr_ascii_case_insensitive("additive")),
        accumulate: parse_accumulate(node.attr_ascii_case_insensitive("accumulate")),
        key_times: parse_number_list(node.attr_ascii_case_insensitive("keyTimes")),
        key_splines: parse_key_splines(node.attr_ascii_case_insensitive("keySplines")),
        key_points: parse_number_list(node.attr_ascii_case_insensitive("keyPoints")),
        values: SvgAnimationValues {
            from: node.attr_ascii_case_insensitive("from").map(str::to_string),
            to: node.attr_ascii_case_insensitive("to").map(str::to_string),
            by: node.attr_ascii_case_insensitive("by").map(str::to_string),
            values: parse_semicolon_list(node.attr_ascii_case_insensitive("values")),
        },
        transform_type: node
            .attr_ascii_case_insensitive("type")
            .and_then(parse_animate_transform_type),
        rotate: node
            .attr_ascii_case_insensitive("rotate")
            .and_then(parse_animate_motion_rotate),
        path: node.attr_ascii_case_insensitive("path").map(str::to_string),
    })
}

fn attr_ns<'a>(node: &'a SvgNode, namespace: &str, name: &str) -> Option<&'a str> {
    node.attributes
        .iter()
        .find(|attr| attr.namespace.as_deref() == Some(namespace) && attr.name == name)
        .map(|attr| attr.value.as_str())
}

fn parse_time_list(raw: Option<&str>) -> Option<Vec<SvgAnimationTime>> {
    let raw = raw?;
    let times: Vec<SvgAnimationTime> = raw
        .split(';')
        .filter_map(|part| parse_time_value(part.trim()))
        .collect();
    (!times.is_empty()).then_some(times)
}

fn parse_time_value(raw: &str) -> Option<SvgAnimationTime> {
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    if let Some(syncbase) = parse_syncbase_time(value) {
        return Some(syncbase);
    }
    if let Some(access_key) = parse_access_key_time(value) {
        return Some(access_key);
    }
    if let Some(eventbase) = parse_eventbase_time(value) {
        return Some(eventbase);
    }
    if value.eq_ignore_ascii_case("media") {
        return Some(SvgAnimationTime::Media);
    }
    if let Some(wallclock) = parse_wallclock_time(value) {
        return Some(wallclock);
    }
    if value.eq_ignore_ascii_case("indefinite") {
        return Some(SvgAnimationTime::Indefinite);
    }
    if let Some(seconds) = parse_clock_seconds(value) {
        return Some(SvgAnimationTime::Seconds(seconds));
    }
    if value.ends_with("ms") {
        if let Ok(n) = value[..value.len() - 2].trim().parse::<f32>() {
            return Some(SvgAnimationTime::Seconds(n / 1000.0));
        }
    }
    if value.ends_with('s') {
        if let Ok(n) = value[..value.len() - 1].trim().parse::<f32>() {
            return Some(SvgAnimationTime::Seconds(n));
        }
    }
    if value.chars().any(|ch| ch.is_ascii_alphabetic()) {
        let (event, offset) = split_eventbase_event_and_offset(value)?;
        return Some(SvgAnimationTime::Event {
            event: event.to_string(),
            offset,
        });
    }
    value.parse::<f32>().ok().map(SvgAnimationTime::Seconds)
}

fn parse_wallclock_time(value: &str) -> Option<SvgAnimationTime> {
    let value = value.trim();
    let open = value.find('(')?;
    let close = value.rfind(')')?;
    if close <= open || !value[..open].eq_ignore_ascii_case("wallclock") {
        return None;
    }
    let clock = value[open + 1..close].trim();
    if clock.is_empty() || !value[close + 1..].trim().is_empty() {
        return None;
    }
    Some(SvgAnimationTime::Wallclock(clock.to_string()))
}

fn parse_clock_seconds(value: &str) -> Option<f32> {
    let value = value.trim();
    if value.contains(':') {
        let parts = value.split(':').collect::<Vec<_>>();
        return match parts.as_slice() {
            [minutes, seconds] => {
                let minutes = minutes.trim().parse::<f32>().ok()?;
                let seconds = seconds.trim().parse::<f32>().ok()?;
                Some(minutes * 60.0 + seconds)
            }
            [hours, minutes, seconds] => {
                let hours = hours.trim().parse::<f32>().ok()?;
                let minutes = minutes.trim().parse::<f32>().ok()?;
                let seconds = seconds.trim().parse::<f32>().ok()?;
                Some(hours * 3600.0 + minutes * 60.0 + seconds)
            }
            _ => None,
        };
    }
    for (suffix, scale) in [("min", 60.0), ("h", 3600.0)] {
        if let Some(raw) = value.strip_suffix(suffix) {
            let n = raw.trim().parse::<f32>().ok()?;
            return Some(n * scale);
        }
    }
    None
}

fn parse_access_key_time(value: &str) -> Option<SvgAnimationTime> {
    let value = value.trim();
    let open = value.find('(')?;
    let close = value.rfind(')')?;
    if close <= open || !value[..open].eq_ignore_ascii_case("accessKey") {
        return None;
    }
    let offset = parse_syncbase_offset(value[close + 1..].trim())?;
    let key = value[open + 1..close].trim();
    if key.is_empty() {
        return None;
    }
    Some(SvgAnimationTime::AccessKey {
        key: key.to_string(),
        offset,
    })
}

fn parse_syncbase_time(value: &str) -> Option<SvgAnimationTime> {
    if let Some(repeat) = parse_syncbase_repeat_time(value) {
        return Some(repeat);
    }
    for (marker, event) in [
        (".begin", SvgSyncbaseEvent::Begin),
        (".end", SvgSyncbaseEvent::End),
    ] {
        let Some(marker_pos) = value.find(marker) else {
            continue;
        };
        let id = value[..marker_pos].trim();
        if id.is_empty() {
            return None;
        }
        let rest = value[marker_pos + marker.len()..].trim();
        let offset = if rest.is_empty() {
            0.0
        } else if let Some(raw_offset) = rest.strip_prefix('+') {
            match parse_time_value(raw_offset.trim())? {
                SvgAnimationTime::Seconds(s) => s,
                _ => return None,
            }
        } else if let Some(raw_offset) = rest.strip_prefix('-') {
            match parse_time_value(raw_offset.trim())? {
                SvgAnimationTime::Seconds(s) => -s,
                _ => return None,
            }
        } else {
            return None;
        };
        return Some(SvgAnimationTime::Syncbase {
            id: id.to_string(),
            event,
            offset,
        });
    }
    None
}

fn parse_syncbase_repeat_time(value: &str) -> Option<SvgAnimationTime> {
    let marker = ".repeat(";
    let marker_pos = value.find(marker)?;
    let id = value[..marker_pos].trim();
    if id.is_empty() {
        return None;
    }
    let repeat_start = marker_pos + marker.len();
    let repeat_end = value[repeat_start..].find(')')? + repeat_start;
    let repeat = value[repeat_start..repeat_end].trim().parse::<u32>().ok()?;
    let rest = value[repeat_end + 1..].trim();
    let offset = parse_syncbase_offset(rest)?;
    Some(SvgAnimationTime::Syncbase {
        id: id.to_string(),
        event: SvgSyncbaseEvent::Repeat(repeat),
        offset,
    })
}

fn parse_syncbase_offset(rest: &str) -> Option<f32> {
    if rest.is_empty() {
        return Some(0.0);
    }
    if let Some(raw_offset) = rest.strip_prefix('+') {
        match parse_time_value(raw_offset.trim())? {
            SvgAnimationTime::Seconds(s) => Some(s),
            _ => None,
        }
    } else if let Some(raw_offset) = rest.strip_prefix('-') {
        match parse_time_value(raw_offset.trim())? {
            SvgAnimationTime::Seconds(s) => Some(-s),
            _ => None,
        }
    } else {
        None
    }
}

fn parse_eventbase_time(value: &str) -> Option<SvgAnimationTime> {
    let dot = value.find('.')?;
    let id = value[..dot].trim();
    if id.is_empty() {
        return None;
    }
    let mut id_chars = id.chars();
    let first = id_chars.next()?;
    if !(first == '_' || first.is_ascii_alphabetic()) {
        return None;
    }
    if !id_chars.all(|ch| ch == '_' || ch == '-' || ch == ':' || ch.is_ascii_alphanumeric()) {
        return None;
    }
    let rest = value[dot + 1..].trim();
    if rest.is_empty() {
        return None;
    }
    let (event, offset) = split_eventbase_event_and_offset(rest)?;
    if event.eq_ignore_ascii_case("begin") || event.eq_ignore_ascii_case("end") {
        return None;
    }
    Some(SvgAnimationTime::Eventbase {
        id: id.to_string(),
        event: event.to_string(),
        offset,
    })
}

fn split_eventbase_event_and_offset(rest: &str) -> Option<(&str, f32)> {
    let offset_pos = rest
        .char_indices()
        .skip(1)
        .find(|(_, ch)| *ch == '+' || *ch == '-')
        .map(|(idx, _)| idx);
    let Some(offset_pos) = offset_pos else {
        return Some((rest.trim(), 0.0));
    };
    let event = rest[..offset_pos].trim();
    if event.is_empty() {
        return None;
    }
    let sign = rest.as_bytes()[offset_pos] as char;
    let raw_offset = rest[offset_pos + 1..].trim();
    let SvgAnimationTime::Seconds(mut offset) = parse_time_value(raw_offset)? else {
        return None;
    };
    if sign == '-' {
        offset = -offset;
    }
    Some((event, offset))
}

fn parse_repeat_count(raw: Option<&str>) -> SvgRepeatCount {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return SvgRepeatCount::Once;
    };
    if raw.eq_ignore_ascii_case("indefinite") {
        SvgRepeatCount::Indefinite
    } else {
        raw.parse::<f32>()
            .ok()
            .filter(|count| *count >= 0.0)
            .map(SvgRepeatCount::Count)
            .unwrap_or(SvgRepeatCount::Once)
    }
}

fn parse_restart(raw: Option<&str>) -> SvgAnimationRestart {
    match raw.map(str::trim) {
        Some(value) if value.eq_ignore_ascii_case("never") => SvgAnimationRestart::Never,
        Some(value) if value.eq_ignore_ascii_case("whenNotActive") => {
            SvgAnimationRestart::WhenNotActive
        }
        _ => SvgAnimationRestart::Always,
    }
}

fn parse_fill_mode(raw: Option<&str>) -> SvgAnimationFillMode {
    match raw.map(str::trim) {
        Some(value) if value.eq_ignore_ascii_case("freeze") => SvgAnimationFillMode::Freeze,
        _ => SvgAnimationFillMode::Remove,
    }
}

fn parse_calc_mode(raw: Option<&str>) -> SvgCalcMode {
    match raw.map(str::trim) {
        Some(value) if value.eq_ignore_ascii_case("discrete") => SvgCalcMode::Discrete,
        Some(value) if value.eq_ignore_ascii_case("paced") => SvgCalcMode::Paced,
        Some(value) if value.eq_ignore_ascii_case("spline") => SvgCalcMode::Spline,
        _ => SvgCalcMode::Linear,
    }
}

fn parse_calc_mode_for_kind(raw: Option<&str>, kind: SvgAnimationKind) -> SvgCalcMode {
    match raw {
        Some(_) => parse_calc_mode(raw),
        None if kind == SvgAnimationKind::AnimateMotion => SvgCalcMode::Paced,
        None => SvgCalcMode::Linear,
    }
}

fn parse_additive(raw: Option<&str>) -> SvgAdditiveMode {
    match raw.map(str::trim) {
        Some(value) if value.eq_ignore_ascii_case("sum") => SvgAdditiveMode::Sum,
        _ => SvgAdditiveMode::Replace,
    }
}

fn parse_accumulate(raw: Option<&str>) -> SvgAccumulateMode {
    match raw.map(str::trim) {
        Some(value) if value.eq_ignore_ascii_case("sum") => SvgAccumulateMode::Sum,
        _ => SvgAccumulateMode::None,
    }
}

fn parse_number_list(raw: Option<&str>) -> Vec<f32> {
    raw.unwrap_or("")
        .split(';')
        .filter_map(|part| part.trim().parse::<f32>().ok())
        .collect()
}

fn parse_key_splines(raw: Option<&str>) -> Vec<[f32; 4]> {
    raw.unwrap_or("")
        .split(';')
        .filter_map(|part| {
            let nums = parse_number_tokens(part)?;
            (nums.len() == 4).then(|| [nums[0], nums[1], nums[2], nums[3]])
        })
        .collect()
}

fn parse_semicolon_list(raw: Option<&str>) -> Vec<String> {
    raw.unwrap_or("")
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

fn parse_animate_transform_type(raw: &str) -> Option<SvgAnimateTransformType> {
    match raw.trim() {
        value if value.eq_ignore_ascii_case("translate") => {
            Some(SvgAnimateTransformType::Translate)
        }
        value if value.eq_ignore_ascii_case("scale") => Some(SvgAnimateTransformType::Scale),
        value if value.eq_ignore_ascii_case("rotate") => Some(SvgAnimateTransformType::Rotate),
        value if value.eq_ignore_ascii_case("skewX") => Some(SvgAnimateTransformType::SkewX),
        value if value.eq_ignore_ascii_case("skewY") => Some(SvgAnimateTransformType::SkewY),
        _ => None,
    }
}

fn parse_animate_motion_rotate(raw: &str) -> Option<SvgAnimateMotionRotate> {
    let value = raw.trim();
    if value.eq_ignore_ascii_case("auto") {
        Some(SvgAnimateMotionRotate::Auto)
    } else if value.eq_ignore_ascii_case("auto-reverse") {
        Some(SvgAnimateMotionRotate::AutoReverse)
    } else {
        value.parse::<f32>().ok().map(SvgAnimateMotionRotate::Angle)
    }
}

pub(crate) fn tick_svg_animations(doc: &mut crate::Document, now: std::time::Instant) -> bool {
    tick_svg_document_animations_in_band(doc, now, None).0
}

pub(crate) fn tick_svg_animations_with_damage(
    root: &mut WebCore,
    now: std::time::Instant,
) -> (bool, Vec<crate::types::Rect>) {
    let (running, _, damage) = tick_svg_animations_in_band(root, now, None);
    (running, damage)
}

pub(crate) fn tick_svg_animations_in_band(
    root: &mut WebCore,
    now: std::time::Instant,
    paint_band: Option<crate::types::Rect>,
) -> (bool, bool, Vec<crate::types::Rect>) {
    tick_svg_animation_sample(root, now, paint_band, &mut None)
}

/// Samples a live document timeline and queues trusted timing events after
/// the sampling traversal. Detached image and snapshot callers use the
/// paint-only sampler.
pub(crate) fn tick_svg_document_animations_in_band(
    doc: &mut crate::Document,
    now: std::time::Instant,
    paint_band: Option<crate::types::Rect>,
) -> (bool, bool, Vec<crate::types::Rect>) {
    tick_live_svg_animation_sample(doc, now, paint_band, None).0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SvgTimingEvent {
    Begin,
    Repeat(i32),
    End,
}

impl SvgTimingEvent {
    fn name(self) -> &'static str {
        match self {
            Self::Begin => "beginEvent",
            Self::Repeat(_) => "repeatEvent",
            Self::End => "endEvent",
        }
    }

    fn detail(self) -> i32 {
        match self {
            Self::Repeat(iteration) => iteration,
            Self::Begin | Self::End => 0,
        }
    }
}

#[derive(Debug)]
struct SvgTimingSample {
    elapsed: f32,
    paused_at: Option<f32>,
    observes_inline_timing: bool,
    inline_deadline: Option<f32>,
    immediate: Vec<(u32, f32, SvgTimingEvent)>,
}

/// Live time-event delivery is local to the SVG root's own tree. Parsed
/// tree equivalence and paint clones do not depend on its history.
#[derive(Debug, Default)]
pub(crate) struct SvgTimingSampleSlot(Option<Box<SvgTimingSample>>);

impl Clone for SvgTimingSampleSlot {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for SvgTimingSampleSlot {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl SvgTimingSampleSlot {
    fn sample_at(&mut self, elapsed: f32) -> &mut SvgTimingSample {
        self.0.get_or_insert_with(|| Box::new(SvgTimingSample {
            elapsed, paused_at: None, observes_inline_timing: false,
            inline_deadline: None, immediate: Vec::new(),
        }))
    }

    pub(crate) fn paused_elapsed(&self) -> Option<f32> {
        self.0.as_deref().and_then(|sample| sample.paused_at)
    }

    pub(crate) fn pause(&mut self, elapsed: f32) {
        self.sample_at(elapsed).paused_at.get_or_insert(elapsed);
    }

    pub(crate) fn clear_pause(&mut self) {
        if let Some(sample) = self.0.as_deref_mut() {
            sample.paused_at = None;
        }
    }

    pub(crate) fn seek(&mut self, elapsed: f32) {
        let sample = self.sample_at(elapsed);
        sample.elapsed = elapsed;
        if sample.paused_at.is_some() {
            sample.paused_at = Some(elapsed);
        }
        sample.immediate.clear();
        sample.inline_deadline = sample.observes_inline_timing.then_some(elapsed);
    }

    pub(crate) fn record_control(&mut self, elapsed: f32, target: u32, ended: bool, began: bool) {
        let Some(sample) = self.0.as_deref_mut() else {
            if ended || began { self.seek(elapsed); }
            return;
        };
        sample.inline_deadline = sample.observes_inline_timing.then_some(elapsed);
        if ended { sample.immediate.push((target, elapsed, SvgTimingEvent::End)); }
        if began { sample.immediate.push((target, elapsed, SvgTimingEvent::Begin)); }
    }

    fn advance(&mut self, elapsed: f32, observes_inline_timing: bool, inline_deadline: Option<f32>) {
        let sample = self.sample_at(elapsed);
        if elapsed < sample.elapsed { sample.immediate.clear(); }
        sample.elapsed = elapsed;
        sample.observes_inline_timing = observes_inline_timing;
        sample.inline_deadline = inline_deadline;
        sample.immediate.retain(|(_, instant, _)| *instant > elapsed);
    }
}

/// Next native time boundary needed by a current Replay callback.
#[cfg(any(feature = "replay", test))]
pub(crate) fn svg_timing_deadline(doc: &crate::Document, observers: &SvgTimingObservers)
    -> Option<std::time::Instant>
{
    let mut next = None;
    let mut nodes = vec![&doc.root];
    while let Some(node) = nodes.pop() {
        if node.has_css_replacement_image() { continue; }
        nodes.extend(&node.children);
        // This Replay proxy receives events that reach the realm's Window.
        // Non-composed timing events in a shadow tree use a different path.
        let (Some(start), Some(svg)) = (node.svg_animation_start_time, node.svg_document.as_deref())
        else { continue; };
        let Some(sample) = svg.timing_sample.0.as_deref().filter(|sample| sample.paused_at.is_none())
        else { continue; };
        let registered = if observers.nodes.is_empty() { None } else {
            registered_svg_timing_deadline(doc, node, svg, sample.elapsed, observers)
        };
        let Some(deadline) = sample.inline_deadline.into_iter().chain(registered).min_by(f32::total_cmp)
            .and_then(|seconds| std::time::Duration::try_from_secs_f32(seconds).ok())
            .and_then(|offset| start.checked_add(offset))
        else { continue; };
        next = Some(next.map_or(deadline, |previous: std::time::Instant| previous.min(deadline)));
    }
    next
}

/// Compute only for currently observed animation targets. Keeping this
/// query separate from the stored inline deadline makes removal, `once`,
/// and a new layout path effective before the next scheduled task.
#[cfg(any(feature = "replay", test))]
#[inline(never)]
fn registered_svg_timing_deadline(doc: &crate::Document, owner: &WebCore, svg: &SvgDocument,
    elapsed: f32, observers: &SvgTimingObservers) -> Option<f32>
{
    let mut targets = Vec::new();
    let mut nodes: Vec<_> = owner.children.iter().collect();
    while let Some(node) = nodes.pop() {
        if node.svg_document.is_some() { continue; }
        nodes.extend(&node.children);
        if node.node_id == 0 { continue; }
        let Some(path) = node.svg_tree_path.as_deref() else { continue; };
        let Some(anim) = node_at_path_ref(&svg.root, path).and_then(|node| node.animation.as_ref())
        else { continue; };
        let interest = observers.for_target(doc, node.node_id);
        if interest.any() { targets.push((path, anim, interest)); }
    }
    if targets.is_empty() { return None; }
    let metadata = collect_animation_metadata::<false>(&svg.root);
    let mut timing = SvgTimingFrame::new(elapsed, elapsed);
    for (path, anim, interest) in targets {
        timing.observe_animation(anim, path, &metadata.animation_defs,
            &metadata.animation_paths, &owner.svg_animation_controls, interest);
    }
    timing.deadline
}

#[derive(Clone, Copy, Default)]
struct SvgTimingInterest(u8);

impl SvgTimingInterest {
    const BEGIN: u8 = 1;
    const REPEAT: u8 = 2;
    const END: u8 = 4;

    fn authored(node: &SvgNode) -> Self {
        let has_handler = |name| node.attr_ascii_case_insensitive(name)
            .is_some_and(|body| !body.trim().is_empty());
        let mut mask = 0;
        if has_handler("onbegin") { mask |= Self::BEGIN; }
        if has_handler("onrepeat") { mask |= Self::REPEAT; }
        if has_handler("onend") { mask |= Self::END; }
        Self(mask)
    }

    fn any(self) -> bool { self.0 != 0 }
}

/// The active JS registrations of one Replay realm. Native Window proxy
/// listeners used for event delivery do not add any entries here.
#[cfg(any(feature = "replay", test))]
#[derive(Default)]
pub(crate) struct SvgTimingObservers {
    nodes: HashMap<u32, [u8; 2]>,
    has_capture: bool,
}

#[cfg(any(feature = "replay", test))]
impl SvgTimingObservers {
    pub(crate) fn register(&mut self, target: u32, event: &str, capture: bool) {
        let bit = match event {
            "beginEvent" => SvgTimingInterest::BEGIN,
            "repeatEvent" => SvgTimingInterest::REPEAT,
            "endEvent" => SvgTimingInterest::END,
            _ => return,
        };
        self.nodes.entry(target).or_default()[usize::from(capture)] |= bit;
        self.has_capture |= capture;
    }

    fn for_target(&self, doc: &crate::Document, target: u32) -> SvgTimingInterest {
        let [bubble, capture] = self.nodes.get(&target).copied().unwrap_or_default();
        let mut mask = bubble | capture;
        if self.has_capture {
            let path = doc.input_propagation_path(target);
            if let Some((&(_, host), ancestors)) = path.split_last() {
                for &(id, ancestor_host) in ancestors {
                    // SVG time events do not bubble or cross a shadow root.
                    if (host == 0 || ancestor_host == host) && let Some(&[_, capture]) = self.nodes.get(&id) {
                        mask |= capture;
                    }
                }
            }
        }
        SvgTimingInterest(mask)
    }
}

struct SvgTimingBoundary {
    path: Vec<usize>,
    elapsed: f32,
    event: SvgTimingEvent,
}

struct SvgTimingFrame {
    previous: f32,
    elapsed: f32,
    pending: bool,
    observes_timing: bool,
    deadline: Option<f32>,
    boundaries: Vec<SvgTimingBoundary>,
}

impl SvgTimingFrame {
    fn new(previous: f32, elapsed: f32) -> Self {
        Self { previous, elapsed, pending: false, observes_timing: false,
            deadline: None, boundaries: Vec::new() }
    }

    fn record_deadline(&mut self, elapsed: f32) {
        if elapsed.is_finite() && elapsed > self.elapsed
            && self.deadline.is_none_or(|previous| elapsed < previous)
        {
            self.deadline = Some(elapsed);
        }
    }

    fn record(&mut self, path: &[usize], elapsed: f32, event: SvgTimingEvent) {
        if self.previous < elapsed && elapsed <= self.elapsed {
            self.boundaries.push(SvgTimingBoundary { path: path.to_vec(), elapsed, event });
        }
    }

    fn observe_interval(&mut self, anim: &SvgAnimationElement, path: &[usize], begin: f32, end: f32,
        interest: SvgTimingInterest)
    {
        if begin > self.elapsed {
            self.pending = true;
            if interest.any() { self.record_deadline(begin); }
            return;
        }
        self.record(path, begin, SvgTimingEvent::Begin);
        self.pending |= end.is_finite() && end > self.elapsed;
        if interest.0 & SvgTimingInterest::END != 0 { self.record_deadline(end); }
        if let Some(simple) = duration_seconds(anim).filter(|simple| simple.is_finite() && *simple > 0.0) {
            let repeat_end = (begin + repeated_duration_seconds(anim, simple)).min(end);
            let simple = f64::from(simple);
            let begin = f64::from(begin);
            let first = (((f64::from(self.previous) - begin) / simple).floor() as i64)
                .max(0).saturating_add(1);
            let mut iteration = first;
            loop {
                let boundary = (begin + simple * iteration as f64) as f32;
                if boundary >= repeat_end { break; }
                if boundary > self.elapsed {
                    self.pending = true;
                    if interest.0 & SvgTimingInterest::REPEAT != 0 { self.record_deadline(boundary); }
                    break;
                }
                self.record(path, boundary, SvgTimingEvent::Repeat(
                    i32::try_from(iteration).unwrap_or(i32::MAX)));
                let Some(next) = iteration.checked_add(1) else { break };
                iteration = next;
            }
        }
        self.record(path, end, SvgTimingEvent::End);
    }

    #[inline(never)]
    fn observe_animation(
        &mut self,
        anim: &SvgAnimationElement,
        path: &[usize],
        definitions: &HashMap<String, SvgAnimationElement>,
        paths: &HashMap<String, Vec<usize>>,
        controls: &[SvgAnimationControl],
        interest: SvgTimingInterest,
    ) {
        self.observes_timing |= interest.any();
        let mut starts = Vec::new();
        let accepted = runtime_begin_seconds_with_history(anim, path, self.elapsed, definitions,
            paths, controls, &mut Vec::new(), Some(&mut starts));
        let fallback = accepted.is_none().then(|| begin_seconds(anim, definitions)).flatten();
        starts.dedup_by(|first, second| first == second);
        let mut starts = starts.into_iter().chain(fallback).peekable();
        while let Some(begin) = starts.next() {
            let active = set_active_duration_seconds_for_path(anim, path, begin, definitions, paths, controls);
            let end = (begin + active).min(starts.peek().copied().unwrap_or(f32::INFINITY));
            self.observe_interval(anim, path, begin, end, interest);
        }
        let started = accepted.or(fallback).is_some_and(|begin| begin <= self.elapsed);
        if anim.restart != SvgAnimationRestart::Never || !started {
            let elapsed = self.elapsed;
            let mut future = anim.begin.iter().filter_map(|time| match time {
                SvgAnimationTime::Seconds(at) => Some(*at),
                _ => None,
            }).chain(controls.iter().filter_map(|(target, kind, at)| {
                (target.as_slice() == path && kind == "begin").then_some(*at)
            })).filter(|at| *at > elapsed);
            if interest.any() {
                if let Some(next) = future.min_by(f32::total_cmp) {
                    self.pending = true;
                    self.record_deadline(next);
                }
            } else {
                self.pending |= future.next().is_some();
            }
        }
    }
}

#[inline(never)]
fn append_svg_timing_targets(
    owner: &WebCore,
    mut boundaries: Vec<SvgTimingBoundary>,
    prior: &SvgTimingSampleSlot,
    targets: &mut Vec<(u32, SvgTimingEvent)>,
) {
    if boundaries.is_empty() { return; }
    let mut projected = HashMap::new();
    let mut children: Vec<_> = owner.children.iter().rev().collect();
    while let Some(node) = children.pop() {
        if node.svg_document.is_some() { continue; }
        if node.node_id != 0 && let Some(path) = node.svg_tree_path.as_deref() {
            projected.insert(path, node.node_id);
        }
        children.extend(node.children.iter().rev());
    }
    boundaries.sort_by(|a, b| a.elapsed.total_cmp(&b.elapsed).then_with(|| a.path.cmp(&b.path)));
    for boundary in boundaries {
        let Some(&target) = projected.get(boundary.path.as_slice()) else { continue };
        if prior.0.as_deref().is_some_and(|sample| sample.immediate.iter().any(|&(id, at, event)|
            id == target && at == boundary.elapsed && event == boundary.event))
        {
            continue;
        }
        targets.push((target, boundary.event));
    }
}

#[derive(Default)]
struct LiveSvgSample {
    initial_begins: Vec<u32>,
    timing_targets: Vec<(u32, SvgTimingEvent)>,
    hidden_timing_running: bool,
    class_dirty: bool,
    class_timeline: bool,
    class_overlay: Option<SvgClassOverlay>,
}

pub(crate) fn sample_svg_classes_for_layout(
    doc: &mut crate::Document,
    now: std::time::Instant,
) -> (bool, SvgClassOverlay, bool) {
    let (result, overlay, class_timeline) = tick_live_svg_animation_sample(doc, now, None, Some(SvgClassOverlay::new()));
    (result.0, overlay.unwrap(), class_timeline)
}

fn tick_live_svg_animation_sample(
    doc: &mut crate::Document,
    now: std::time::Instant,
    paint_band: Option<crate::types::Rect>,
    class_overlay: Option<SvgClassOverlay>,
) -> ((bool, bool, Vec<crate::types::Rect>), Option<SvgClassOverlay>, bool) {
    let mut live = Some(LiveSvgSample { class_overlay, ..Default::default() });
    let mut result = tick_svg_animation_sample(&mut doc.root, now, paint_band, &mut live);
    let live = live.unwrap();
    if live.hidden_timing_running && doc.event_targets.has_svg_timing_listener() {
        result.1 = true;
    }
    doc.style_dirty |= live.class_dirty;
    for target in live.initial_begins {
        doc.queue_svg_timing_task(target, SvgTimingEvent::Begin.name(), 0);
    }
    for (target, event) in live.timing_targets {
        doc.queue_svg_timing_task(target, event.name(), event.detail());
    }
    (result, live.class_overlay, live.class_timeline)
}

fn tick_svg_animation_sample(
    root: &mut WebCore,
    now: std::time::Instant,
    paint_band: Option<crate::types::Rect>,
    live: &mut Option<LiveSvgSample>,
) -> (bool, bool, Vec<crate::types::Rect>) {
    let mut still_running = false;
    let mut visible_running = false;
    let mut damage = Vec::new();
    let mut hidden = [false; 2];
    tick_svg_animations_in_node(
        root,
        now,
        paint_band,
        &mut still_running,
        &mut visible_running,
        &mut damage,
        live,
        &mut hidden,
    );
    if hidden.iter().any(|flag| *flag) {
        referencing_svg_damage(root, hidden, &mut visible_running, &mut damage);
    }
    (still_running, visible_running, damage)
}

/// An inline `<svg>` root that is not rendered (`display: none`) still runs
/// its timeline, and `<use>` instances in other roots mirror its animated
/// elements (SVG 2 §5.6.3): when such a root's sample changed
/// (`hidden[0]`) or still runs (`hidden[1]`), the roots that reference
/// another document's element repaint and keep the frame clock going.
#[inline(never)]
fn referencing_svg_damage(
    root: &WebCore,
    hidden: [bool; 2],
    visible_running: &mut bool,
    damage: &mut Vec<crate::types::Rect>,
) {
    fn references_elsewhere(node: &SvgNode, own: &std::collections::HashSet<&str>) -> bool {
        node.reference_href().and_then(|href| href.strip_prefix('#')).is_some_and(|id| !own.contains(id))
            || node.children.iter().any(|child| references_elsewhere(child, own))
    }
    fn ids<'a>(node: &'a SvgNode, out: &mut std::collections::HashSet<&'a str>) {
        if let Some(id) = node.attr("id") { out.insert(id); }
        for child in &node.children { ids(child, out); }
    }
    let mut nodes = vec![root];
    while let Some(node) = nodes.pop() {
        if let Some(doc) = node.svg_document.as_deref().filter(|_| node.tag == "svg") {
            let mut own = std::collections::HashSet::new();
            ids(&doc.root, &mut own);
            if node.style.text.visibility && node.used_display() != crate::types::Display::None
                && references_elsewhere(&doc.root, &own)
            {
                if hidden[0] { damage.push(node.layout.border_rect); }
                *visible_running |= hidden[1];
            }
            continue;
        }
        nodes.extend(node.children.iter());
    }
}

#[cfg(test)]
thread_local! {
    // Visits, visibility entries, used-display calls, band intersection checks.
    static SVG_VISIBILITY_WORK: std::cell::Cell<[usize; 4]> = const { std::cell::Cell::new([0; 4]) };
}

#[cfg(test)]
fn record_svg_visibility_work(index: usize) {
    SVG_VISIBILITY_WORK.with(|work| {
        let mut counts = work.get();
        counts[index] += 1;
        work.set(counts);
    });
}

#[cfg(test)]
#[path = "animation_visibility_tests.rs"]
mod payload_visibility_tests;

/// The current SVG document time, including the held time of a paused
/// native SVG root. Images have independent animation clocks.
pub(crate) fn svg_animation_elapsed_at(node: &WebCore, now: std::time::Instant) -> f32 {
    node.svg_document.as_deref().and_then(|doc| doc.timing_sample.paused_elapsed())
        .unwrap_or_else(|| node.svg_animation_start_time
            .map_or(0.0, |start| now.saturating_duration_since(start).as_secs_f32()))
}

fn tick_svg_animations_in_node(
    node: &mut WebCore,
    now: std::time::Instant,
    paint_band: Option<crate::types::Rect>,
    still_running: &mut bool,
    visible_running: &mut bool,
    damage: &mut Vec<crate::types::Rect>,
    live: &mut Option<LiveSvgSample>,
    hidden: &mut [bool; 2],
) {
    #[cfg(test)]
    record_svg_visibility_work(0);
    let css_replaced = node.has_css_replacement_image();
    // Visibility affects payload sampling and cleanup, never traversal or time.
    let has_svg_payload = !node.svg_background_sources.is_empty()
        || if css_replaced {
            node.content_image.as_ref().is_some_and(|image| image.svg_document.is_some())
        } else {
            node.svg_document.is_some()
        };
    let visible = has_svg_payload && {
        #[cfg(test)]
        record_svg_visibility_work(1);
        node.style.text.visibility
            && {
                #[cfg(test)]
                record_svg_visibility_work(2);
                node.used_display() != crate::types::Display::None
            }
            && paint_band.is_none_or(|band| {
                #[cfg(test)]
                record_svg_visibility_work(3);
                let rect = node.layout.border_rect;
                rect.w > 0.0
                    && rect.h > 0.0
                    && rect.x < band.x + band.w
                    && rect.x + rect.w > band.x
                    && rect.y < band.y + band.h
                    && rect.y + rect.h > band.y
            })
    };
    if css_replaced {
        if node.current_content_image().is_some() {
            let image = node.content_image.as_mut().unwrap();
            let (running, changed) = image.sample_svg_animation(now);
            *still_running |= running;
            *visible_running |= visible && running;
            if visible && changed { damage.push(node.layout.border_rect); }
        }
    } else if let Some(doc) = node.svg_document.as_deref() {
        if document_has_svg_animations(&doc) {
            if node.svg_animation_start_time.is_none()
                && node.svg_tree_path.is_some()
                && node.tag == "svg"
                && let Some(live) = live
            {
                initial_svg_begin_targets(node, doc, &mut live.initial_begins);
            }
            node.svg_animation_start_time.get_or_insert(now);
            let elapsed = svg_animation_elapsed_at(node, now);
            let paused = doc.timing_sample.paused_elapsed().is_some();
            let mut node_running = false;
            let live_root = live.is_some() && node.tag == "svg" && node.svg_tree_path.is_some();
            let mut timing = live_root.then(|| {
                let previous = doc.timing_sample.0.as_deref().map_or(elapsed, |sample| sample.elapsed);
                SvgTimingFrame::new(previous.min(elapsed), elapsed)
            });
            let sampled = sample_svg_animation_frame(
                doc,
                elapsed,
                &node.svg_animation_controls,
                &mut node_running,
                &mut timing,
            );
            node_running &= !paused;
            *still_running |= node_running;
            *visible_running |= visible && node_running;
            // A hidden root's elements may still show through `<use>` in
            // another root (`referencing_svg_damage`).
            // Only an unrendered root: an offscreen one keeps its suspension.
            let hidden_root = !visible && node.tag == "svg" && !css_replaced
                && node.used_display() == crate::types::Display::None;
            hidden[1] |= hidden_root && node_running;
            if node.tag == "svg" && node.svg_tree_path.is_some() && let Some(live) = live {
                if (live.class_overlay.is_some() && !live.class_timeline) || (node_running && !visible) {
                    let class_timeline = has_svg_class_timeline(node);
                    live.class_timeline |= class_timeline;
                    // An offscreen class may style a visible node through a
                    // combinator. Keep ticking until its interval settles.
                    *visible_running |= class_timeline && node_running;
                }
                let previous = &node.svg_animation_overrides;
                if previous.iter().any(|(_, name, _)| name == "class")
                    || sampled.iter().any(|(_, name, _)| name == "class")
                {
                    let classes = effective_svg_classes(doc, &sampled);
                    if previous != &sampled {
                        live.class_dirty |= effective_svg_classes(doc, previous) != classes;
                    }
                    if let Some(overlay) = &mut live.class_overlay {
                        append_projected_classes(node, &classes, overlay);
                    }
                }
            }
            if let Some(timing) = timing && let Some(live) = live {
                let pending = timing.pending && !paused;
                *still_running |= pending;
                *visible_running |= visible && pending;
                live.hidden_timing_running |= !visible && pending;
                append_svg_timing_targets(node, timing.boundaries, &doc.timing_sample, &mut live.timing_targets);
                if let Some(doc) = node.svg_document.as_deref_mut() {
                    doc.timing_sample.advance(elapsed, timing.observes_timing, timing.deadline);
                }
            }
            if node.svg_animation_overrides != sampled {
                if visible {
                    damage.push(node.layout.border_rect);
                }
                hidden[0] |= hidden_root;
                node.svg_animation_overrides = sampled;
            }
        } else {
            if node.tag == "svg" && let Some(live) = live
                && node.svg_animation_overrides.iter().any(|(_, name, _)| name == "class")
            {
                live.class_dirty |= !effective_svg_classes(doc, &node.svg_animation_overrides).is_empty();
            }
            if visible && !node.svg_animation_overrides.is_empty() {
                damage.push(node.layout.border_rect);
            }
            node.svg_animation_overrides.clear();
            if doc.timing_sample.paused_elapsed().is_none() {
                node.svg_animation_start_time = None;
                if let Some(doc) = node.svg_document.as_deref_mut() {
                    doc.timing_sample = Default::default();
                }
            }
        }
    }
    let mut background_changed = false;
    for animation in &mut node.svg_background_sources {
        if !animation.animation_eligible || !animation.matches_source(&node.style) { continue; }
        let start = *animation.start_time.get_or_insert(now);
        let mut running = false;
        let sampled = sample_svg_animation_overrides(
            &animation.document,
            now.saturating_duration_since(start).as_secs_f32(),
            &mut running,
        );
        *still_running |= running;
        *visible_running |= visible && running;
        // Keep the timeline offscreen, but don't rasterize invisible backgrounds.
        // Retain the last painted sample so scrolling back also paints the final state.
        if visible && animation.overrides != sampled {
            animation.overrides = sampled;
            background_changed = true;
        }
    }
    if background_changed {
        damage.push(node.layout.border_rect);
    }
    if css_replaced { return; }
    for child in &mut node.children {
        tick_svg_animations_in_node(
            child,
            now,
            paint_band,
            still_running,
            visible_running,
            damage,
            live,
            hidden,
        );
    }
    if let Some(shadow) = node.shadow_root.as_mut() {
        for child in &mut shadow.children {
            tick_svg_animations_in_node(child, now, paint_band, still_running, visible_running, damage, live, hidden);
        }
    }
}

/// SVG Animations §§2.3 and 5.1: the intervals starting with the time
/// container enter their active duration at the first live sample.
#[inline(never)]
fn initial_svg_begin_targets(owner: &WebCore, doc: &SvgDocument, output: &mut Vec<u32>) {
    use std::collections::HashSet;
    fn initial_paths(
        node: &SvgNode,
        path: &mut Vec<usize>,
        metadata: &SvgAnimationMetadata,
        controls: &[SvgAnimationControl],
        out: &mut HashSet<Vec<usize>>,
    ) {
        if !super::condition::switch_accepts(node) { return; }
        if let Some(animation) = &node.animation
            && active_svg_interval_start(animation, path, 0.0, metadata, controls).is_some()
        {
            out.insert(path.clone());
        }
        for (index, child) in node.children.iter().enumerate() {
            path.push(index);
            initial_paths(child, path, metadata, controls, out);
            path.pop();
        }
    }

    let metadata = collect_animation_metadata::<false>(&doc.root);
    let mut active = HashSet::new();
    initial_paths(&doc.root, &mut Vec::new(), &metadata, &owner.svg_animation_controls, &mut active);
    if active.is_empty() { return; }
    let mut pending: Vec<&WebCore> = owner.children.iter().rev().collect();
    while let Some(node) = pending.pop() {
        if node.svg_document.is_some() { continue; }
        if node.node_id != 0
            && let Some(path) = node.svg_tree_path.as_deref()
            && active.remove(path)
        {
            output.push(node.node_id);
            if active.is_empty() { break; }
        }
        pending.extend(node.children.iter().rev());
    }
}

fn active_svg_interval_start(
    animation: &SvgAnimationElement,
    path: &[usize],
    elapsed: f32,
    metadata: &SvgAnimationMetadata,
    controls: &[SvgAnimationControl],
) -> Option<f32> {
    let start = begin_seconds_for_path(animation, path, elapsed,
        &metadata.animation_defs, &metadata.animation_paths, controls)?;
    let active = set_active_duration_seconds_for_path(animation, path, start,
        &metadata.animation_defs, &metadata.animation_paths, controls);
    (start <= elapsed && elapsed < start + active).then_some(start)
}

/// Apply an instance time. Immediate operations can compare the accepted
/// intervals at one sampling time, without advancing the time container.
/// SVG Animations §5.1: when playback restarts, end precedes begin.
pub(crate) fn push_svg_animation_control(
    doc: &SvgDocument,
    controls: &mut Vec<SvgAnimationControl>,
    path: Vec<usize>,
    kind: &str,
    elapsed: f32,
    offset: f32,
) -> (bool, bool) {
    let animation = if offset <= 0.0 && super::condition::switch_accepts(&doc.root) {
        path.iter().try_fold(&doc.root, |parent, &index| {
            parent.children.get(index).filter(|child| super::condition::switch_accepts(child))
        }).and_then(|node| node.animation.as_ref())
    } else {
        None
    };
    let Some(animation) = animation else {
        controls.push((path, kind.to_string(), elapsed + offset));
        return (false, false);
    };
    let metadata = collect_animation_metadata::<false>(&doc.root);
    let before = active_svg_interval_start(animation, &path, elapsed, &metadata, controls);
    controls.push((path, kind.to_string(), elapsed + offset));
    let path = &controls.last().unwrap().0;
    let after = active_svg_interval_start(animation, path, elapsed, &metadata, controls);
    let changed = before != after;
    (changed && before.is_some(), changed && after.is_some())
}

pub(crate) fn document_has_svg_animations(doc: &SvgDocument) -> bool {
    node_has_svg_animations(&doc.root)
}

pub(crate) fn has_svg_class_timeline(owner: &WebCore) -> bool {
    owner.tag == "svg" && owner.svg_tree_path.is_some()
        && owner.svg_document.as_deref().is_some_and(|doc| doc.has_class_timeline)
}

type ClassSample<'a> = HashMap<&'a [usize], &'a str>;

fn effective_svg_classes<'a>(doc: &SvgDocument, samples: &'a [SvgAnimationOverride]) -> ClassSample<'a> {
    let mut classes: ClassSample<'a> = samples.iter()
        .filter(|(_, name, _)| name == "class")
        .map(|(path, _, value)| (path.as_slice(), value.as_str()))
        .collect();
    classes.retain(|path, value| node_at_path_ref(&doc.root, path)
        .is_some_and(|source| source.attr("class") != Some(*value)));
    classes
}

pub(crate) type SvgClassOverlay = HashMap<u32, String>;

pub(crate) fn current_projected_svg_classes(root: &WebCore) -> SvgClassOverlay {
    let mut classes = SvgClassOverlay::new();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if node.tag == "svg" && node.svg_tree_path.is_some()
            && let Some(doc) = node.svg_document.as_deref()
            && node.svg_animation_overrides.iter().any(|(_, name, _)| name == "class")
        {
            append_projected_classes(node, &effective_svg_classes(doc, &node.svg_animation_overrides), &mut classes);
        }
        pending.extend(node.children.iter());
        if let Some(shadow) = &node.shadow_root { pending.extend(shadow.children.iter()); }
    }
    classes
}

pub(crate) fn svg_class_changes_at(owner: &WebCore, elapsed: f32) -> bool {
    if !has_svg_class_timeline(owner) { return false; }
    let doc = owner.svg_document.as_deref().unwrap();
    let samples = sample_svg_animation_overrides_with_controls(
        doc, elapsed, &owner.svg_animation_controls, &mut false);
    effective_svg_classes(doc, &owner.svg_animation_overrides) != effective_svg_classes(doc, &samples)
}

fn append_projected_classes(owner: &WebCore, classes: &ClassSample<'_>, out: &mut SvgClassOverlay) {
    if classes.is_empty() { return; }
    let mut pending = vec![owner];
    while let Some(node) = pending.pop() {
        if !std::ptr::eq(node, owner) && node.svg_document.is_some() { continue; }
        if node.node_id != 0 && let Some(value) = node.svg_tree_path.as_deref()
            .and_then(|path| classes.get(path))
        {
            out.insert(node.node_id, (*value).to_string());
        }
        pending.extend(node.children.iter());
        if let Some(shadow) = &node.shadow_root { pending.extend(shadow.children.iter()); }
    }
}

/// Give ordinary CSS matching and style sharing one consistent effective
/// class per projection. Never change the arena's authored DOM attributes.
/// This scope is for synchronous CSS-only code and must end before callbacks.
pub(crate) fn with_projected_svg_classes<T>(
    root: &mut WebCore,
    classes: &SvgClassOverlay,
    cascade: impl FnOnce(&mut WebCore) -> T,
) -> T {
    if classes.is_empty() { return cascade(root); }

    fn for_each(root: &mut WebCore, mut change: impl FnMut(&mut WebCore)) {
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            change(node);
            pending.extend(node.children.iter_mut());
            if let Some(shadow) = &mut node.shadow_root { pending.extend(shadow.children.iter_mut()); }
        }
    }

    struct Restore<'a>(&'a mut WebCore);
    impl Drop for Restore<'_> {
        fn drop(&mut self) {
            // CSS may copy projected nodes. Their COW attributes carry the
            // original value as well, so every surviving copy is restored.
            for_each(self.0, |node| node.attributes.leave_svg_class());
        }
    }

    let scope = Restore(root);
    for_each(&mut *scope.0, |node| {
        if let Some(class) = classes.get(&node.node_id) { node.attributes.enter_svg_class(class); }
    });
    cascade(scope.0)
}

fn node_has_svg_animations(node: &SvgNode) -> bool {
    node.animation.is_some() || node.children.iter().any(node_has_svg_animations)
}

pub(crate) fn sample_svg_animation_overrides(
    doc: &SvgDocument,
    elapsed_s: f32,
    still_running: &mut bool,
) -> Vec<SvgAnimationOverride> {
    sample_svg_animation_overrides_with_controls(doc, elapsed_s, &[], still_running)
}

/// The document time of an SVG image `elapsed_s` seconds after its timeline
/// began, under the temporal media fragment of its URL (`#t=npt:3,3.01`,
/// Media Fragments URI 1.0 §4.2.1, which SVG 2 §16.2 applies to SVG
/// documents): the timeline starts at the fragment's start and holds at its
/// end (`true` once held there). `None` when the fragment has no valid
/// `t=` dimension.
#[inline(never)]
fn media_fragment_time(fragment: &str, elapsed_s: f32) -> Option<(f32, bool)> {
    fn clock(value: &str) -> Option<f32> {
        // npt-sec `3`, `3.5`, or npt-hhmmss / npt-mmss `[h:]mm:ss[.f]`.
        let mut seconds = 0.0f32;
        let parts: Vec<&str> = value.split(':').collect();
        if parts.len() > 3 { return None; }
        for (index, part) in parts.iter().enumerate() {
            let last = index + 1 == parts.len();
            let ok = !part.is_empty() && part.chars().all(|c| c.is_ascii_digit() || (last && c == '.'));
            if !ok { return None; }
            let number: f32 = part.parse().ok()?;
            if index > 0 && number >= 60.0 { return None; }
            seconds = seconds * 60.0 + number;
        }
        seconds.is_finite().then_some(seconds)
    }
    let value = fragment.split('&').rev().find_map(|pair| pair.strip_prefix("t="))?;
    let value = value.strip_prefix("npt:").unwrap_or(value);
    let (start, end) = match value.split_once(',') {
        Some((start, end)) => (start, Some(end)),
        None => (value, None),
    };
    let start = if start.is_empty() { 0.0 } else { clock(start)? };
    let end = match end { Some(end) => Some(clock(end)?), None => None };
    if end.is_some_and(|end| end <= start) { return None; }
    let time = start + elapsed_s.max(0.0);
    Some(match end {
        Some(end) if time >= end => (end, true),
        _ => (time, false),
    })
}

pub(crate) fn sample_svg_animation_overrides_with_controls(
    doc: &SvgDocument,
    elapsed_s: f32,
    controls: &[SvgAnimationControl],
    still_running: &mut bool,
) -> Vec<SvgAnimationOverride> {
    sample_svg_animation_frame(doc, elapsed_s, controls, still_running, &mut None)
}

fn sample_svg_animation_frame(
    doc: &SvgDocument,
    elapsed_s: f32,
    controls: &[SvgAnimationControl],
    still_running: &mut bool,
    timing: &mut Option<SvgTimingFrame>,
) -> Vec<SvgAnimationOverride> {
    let (elapsed_s, held) = doc.target_id.as_deref().filter(|fragment| fragment.contains("t="))
        .and_then(|fragment| media_fragment_time(fragment, elapsed_s)).unwrap_or((elapsed_s, false));
    // A timeline held at its fragment's end no longer runs.
    let mut held_running = false;
    let still_running = if held { &mut held_running } else { still_running };
    let SvgAnimationMetadata { id_paths, animation_defs, animation_paths, has_motion } =
        collect_animation_metadata::<true>(&doc.root);

    let mut out = Vec::new();
    let mut ordinary_values = HashMap::new();
    collect_animation_samples(
        &doc.root,
        &doc.root,
        &mut Vec::new(),
        elapsed_s,
        &id_paths,
        &animation_defs,
        &animation_paths,
        controls,
        still_running,
        &mut out,
        &mut ordinary_values,
        false,
        timing,
    );
    #[cfg(test)]
    let has_motion = has_motion || fused_metadata_tests::reference_enabled();
    if !has_motion {
        return out;
    }
    // Motion is supplemental even when its own animation stack uses replace.
    let mut motion = Vec::new();
    collect_animation_samples(
        &doc.root,
        &doc.root,
        &mut Vec::new(),
        elapsed_s,
        &id_paths,
        &animation_defs,
        &animation_paths,
        controls,
        still_running,
        &mut motion,
        &mut HashMap::new(),
        true,
        timing,
    );
    for (path, attr, value) in motion {
        let base = ordinary_values
            .get(&(path.clone(), attr.clone()))
            .map(String::as_str)
            .or_else(|| node_at_path_ref(&doc.root, &path).and_then(|node| node.attr(&attr)));
        let value = match base.filter(|base| !base.trim().is_empty()) {
            Some(base) => format!("{base} {value}"),
            None => value,
        };
        out.push((path, attr, value));
    }
    out
}

pub(crate) fn animation_controls_for_event(
    doc: &SvgDocument,
    event_target_path: &[usize],
    event_name: &str,
    elapsed_s: f32,
) -> Vec<SvgAnimationControl> {
    let mut id_paths = Vec::new();
    collect_id_refs(&doc.root, &mut Vec::new(), &mut id_paths);
    let mut out = Vec::new();
    collect_animation_event_controls(
        &doc.root,
        &mut Vec::new(),
        None,
        event_target_path,
        event_name,
        elapsed_s,
        &id_paths,
        &mut out,
    );
    out
}

pub(crate) fn animation_controls_for_external_event_id(
    doc: &SvgDocument,
    event_target_id: &str,
    event_name: &str,
    elapsed_s: f32,
) -> Vec<SvgAnimationControl> {
    let mut out = Vec::new();
    collect_animation_external_event_controls(
        &doc.root,
        &mut Vec::new(),
        event_target_id,
        event_name,
        elapsed_s,
        &mut out,
    );
    out
}

pub(crate) fn animation_controls_for_access_key(
    doc: &SvgDocument,
    key: &str,
    elapsed_s: f32,
) -> Vec<SvgAnimationControl> {
    let mut out = Vec::new();
    collect_animation_access_key_controls(&doc.root, &mut Vec::new(), key, elapsed_s, &mut out);
    out
}

pub(crate) fn animation_start_seconds_for_path(
    doc: &SvgDocument,
    animation_path: &[usize],
    elapsed_s: f32,
    controls: &[SvgAnimationControl],
) -> Option<f32> {
    let node = node_at_path_ref(&doc.root, animation_path)?;
    let anim = node.animation.as_ref()?;
    let SvgAnimationMetadata { animation_defs, animation_paths, .. } =
        collect_animation_metadata::<false>(&doc.root);
    begin_seconds_for_path(
        anim,
        animation_path,
        elapsed_s,
        &animation_defs,
        &animation_paths,
        controls,
    )
}

pub(crate) fn animation_simple_duration_seconds_for_path(
    doc: &SvgDocument,
    animation_path: &[usize],
) -> Option<f32> {
    let node = node_at_path_ref(&doc.root, animation_path)?;
    let anim = node.animation.as_ref()?;
    duration_seconds(anim)
}

pub(crate) fn animation_target_path_for_path(
    doc: &SvgDocument,
    animation_path: &[usize],
) -> Option<Vec<usize>> {
    let node = node_at_path_ref(&doc.root, animation_path)?;
    let anim = node.animation.as_ref()?;
    if let Some(target_id) = anim.href.as_deref().and_then(|href| href.strip_prefix('#')) {
        let mut id_paths = Vec::new();
        collect_id_refs(&doc.root, &mut Vec::new(), &mut id_paths);
        return id_paths
            .into_iter()
            .find(|(id, _, _)| id == target_id)
            .map(|(_, path, _)| path);
    }
    (!animation_path.is_empty()).then(|| animation_path[..animation_path.len() - 1].to_vec())
}

pub(crate) fn svg_document_with_animation_overrides(
    doc: &SvgDocument,
    overrides: &[SvgAnimationOverride],
) -> SvgDocument {
    let mut doc = doc.clone();
    for (path, name, value) in overrides {
        if let Some(node) = node_at_path_mut(&mut doc.root, path) {
            set_attr(node, name, value);
            mark_animated_attr(node, name);
        }
    }
    doc
}

fn collect_id_refs(
    node: &SvgNode,
    path: &mut Vec<usize>,
    out: &mut Vec<(String, Vec<usize>, Option<String>)>,
) {
    if let Some(id) = node.attr("id") {
        out.push((
            id.to_string(),
            path.clone(),
            node.attr("d").map(str::to_string),
        ));
    }
    for (idx, child) in node.children.iter().enumerate() {
        path.push(idx);
        collect_id_refs(child, path, out);
        path.pop();
    }
}

#[derive(Default)]
struct SvgAnimationMetadata {
    id_paths: Vec<(String, Vec<usize>, Option<String>)>,
    animation_defs: HashMap<String, SvgAnimationElement>,
    animation_paths: HashMap<String, Vec<usize>>,
    has_motion: bool,
}

#[cfg(test)]
#[path = "../tests/test_svg_animation_metadata.rs"]
mod fused_metadata_tests;

fn collect_animation_metadata<const ID_REFS: bool>(root: &SvgNode) -> SvgAnimationMetadata {
    #[cfg(test)]
    if fused_metadata_tests::reference_enabled() {
        return fused_metadata_tests::legacy_metadata::<ID_REFS>(root);
    }
    fn collect<const ID_REFS: bool>(node: &SvgNode, path: &mut Vec<usize>, out: &mut SvgAnimationMetadata) {
        #[cfg(test)]
        fused_metadata_tests::record(0);
        if node.animation.as_ref().is_some_and(|animation| animation.kind == SvgAnimationKind::AnimateMotion) {
            out.has_motion = true;
        }
        if let Some(id) = node.attr("id") {
            if ID_REFS {
                #[cfg(test)]
                fused_metadata_tests::record(1);
                out.id_paths.push((id.to_string(), path.clone(), motion_path_data(node)));
            }
            if let Some(animation) = &node.animation {
                #[cfg(test)]
                { fused_metadata_tests::record(2); fused_metadata_tests::record(3); }
                // References retain preorder duplicates; definitions and paths retain the last ID.
                out.animation_defs.insert(id.to_string(), animation.clone());
                out.animation_paths.insert(id.to_string(), path.clone());
            }
        }
        for (index, child) in node.children.iter().enumerate() {
            path.push(index);
            collect::<ID_REFS>(child, path, out);
            path.pop();
        }
    }
    let mut out = SvgAnimationMetadata::default();
    collect::<ID_REFS>(root, &mut Vec::new(), &mut out);
    out
}

#[cfg(test)]
#[path = "../tests/test_svg_animation_parent_paths.rs"]
mod parent_path_tests;

fn collect_animation_samples(
    root: &SvgNode,
    node: &SvgNode,
    path: &mut Vec<usize>,
    elapsed_s: f32,
    id_paths: &[(String, Vec<usize>, Option<String>)],
    animation_defs: &HashMap<String, SvgAnimationElement>,
    animation_paths: &HashMap<String, Vec<usize>>,
    controls: &[SvgAnimationControl],
    still_running: &mut bool,
    out: &mut Vec<SvgAnimationOverride>,
    active_values: &mut HashMap<(Vec<usize>, String), String>,
    motion_only: bool,
    timing: &mut Option<SvgTimingFrame>,
) {
    #[cfg(test)]
    parent_path_tests::record(0, 1);
    #[cfg(test)]
    fused_metadata_tests::record_sample_visit(motion_only);
    if let Some(anim) = &node.animation
        && (anim.kind == SvgAnimationKind::AnimateMotion) == motion_only
    {
        if let Some(timing) = timing {
            timing.observe_animation(anim, path, animation_defs, animation_paths, controls,
                SvgTimingInterest::authored(node));
        }
        let target_path = anim
            .href
            .as_deref()
            .and_then(|href| href.strip_prefix('#'))
            .and_then(|id| id_paths.iter().find(|(found, _, _)| found == id))
            .map(|(_, path, _)| path.clone())
            .or_else(|| path.split_last().map(|(_, parent)| {
                #[cfg(test)]
                {
                    parent_path_tests::record(2, 1);
                    parent_path_tests::record(3, parent.len());
                }
                parent.to_vec()
            }));
        let motion_path = resolve_animation_motion_path(anim, node, id_paths);
        let base_value = target_path.as_ref().and_then(|path| {
            let attr = animation_target_attr_name(anim)?;
            active_values
                .get(&(path.clone(), attr.clone()))
                .cloned()
                .or_else(|| {
                    (!motion_only)
                        .then(|| node_at_path_ref(root, path))
                        .flatten()
                        .and_then(|target| animation_base_attr(target, anim))
                })
        });
        if let (Some(target_path), Some((attr, sample))) = (
            target_path,
            sample_animation_override(
                anim,
                elapsed_s,
                motion_path.as_deref(),
                base_value.as_deref(),
                animation_defs,
                animation_paths,
                controls,
                path,
            ),
        ) {
            active_values.insert((target_path.clone(), attr.clone()), sample.clone());
            out.push((target_path, attr, sample));
        }
        if animation_still_running(
            anim,
            path,
            elapsed_s,
            animation_defs,
            animation_paths,
            controls,
        ) {
            *still_running = true;
        }
    }

    for (idx, child) in node.children.iter().enumerate() {
        // SVG 2 §5.8.4: a subtree whose conditional processing attributes
        // are false is not rendered, and the animations in it do not apply
        // (WPT svg/animations `conditional-processing-01`).
        if !super::condition::switch_accepts(child) { continue; }
        path.push(idx);
        collect_animation_samples(
            root,
            child,
            path,
            elapsed_s,
            id_paths,
            animation_defs,
            animation_paths,
            controls,
            still_running,
            out,
            active_values,
            motion_only,
            timing,
        );
        path.pop();
    }
}

fn collect_animation_event_controls(
    node: &SvgNode,
    path: &mut Vec<usize>,
    parent_path: Option<Vec<usize>>,
    event_target_path: &[usize],
    event_name: &str,
    elapsed_s: f32,
    id_paths: &[(String, Vec<usize>, Option<String>)],
    out: &mut Vec<SvgAnimationControl>,
) {
    if let Some(anim) = &node.animation {
        let target_path = anim
            .href
            .as_deref()
            .and_then(|href| href.strip_prefix('#'))
            .and_then(|id| id_paths.iter().find(|(found, _, _)| found == id))
            .map(|(_, path, _)| path.clone())
            .or_else(|| parent_path.clone());
        for time in &anim.begin {
            if let Some(at) = animation_event_instance_time(
                time,
                target_path.as_deref(),
                event_target_path,
                event_name,
                elapsed_s,
                id_paths,
            ) {
                out.push((path.clone(), "begin".to_string(), at));
            }
        }
        for time in &anim.end {
            if let Some(at) = animation_event_instance_time(
                time,
                target_path.as_deref(),
                event_target_path,
                event_name,
                elapsed_s,
                id_paths,
            ) {
                out.push((path.clone(), "end".to_string(), at));
            }
        }
    }

    for (idx, child) in node.children.iter().enumerate() {
        let parent_for_child = path.clone();
        path.push(idx);
        collect_animation_event_controls(
            child,
            path,
            Some(parent_for_child),
            event_target_path,
            event_name,
            elapsed_s,
            id_paths,
            out,
        );
        path.pop();
    }
}

fn collect_animation_external_event_controls(
    node: &SvgNode,
    path: &mut Vec<usize>,
    event_target_id: &str,
    event_name: &str,
    elapsed_s: f32,
    out: &mut Vec<SvgAnimationControl>,
) {
    if let Some(anim) = &node.animation {
        for time in &anim.begin {
            if let SvgAnimationTime::Eventbase { id, event, offset } = time {
                if id == event_target_id && event.eq_ignore_ascii_case(event_name) {
                    out.push((path.clone(), "begin".to_string(), elapsed_s + offset));
                }
            }
        }
        for time in &anim.end {
            if let SvgAnimationTime::Eventbase { id, event, offset } = time {
                if id == event_target_id && event.eq_ignore_ascii_case(event_name) {
                    out.push((path.clone(), "end".to_string(), elapsed_s + offset));
                }
            }
        }
    }

    for (idx, child) in node.children.iter().enumerate() {
        path.push(idx);
        collect_animation_external_event_controls(
            child,
            path,
            event_target_id,
            event_name,
            elapsed_s,
            out,
        );
        path.pop();
    }
}

fn collect_animation_access_key_controls(
    node: &SvgNode,
    path: &mut Vec<usize>,
    key: &str,
    elapsed_s: f32,
    out: &mut Vec<SvgAnimationControl>,
) {
    if let Some(anim) = &node.animation {
        for time in &anim.begin {
            if animation_access_key_matches(time, key) {
                out.push((
                    path.clone(),
                    "begin".to_string(),
                    elapsed_s + animation_access_key_offset(time),
                ));
            }
        }
        for time in &anim.end {
            if animation_access_key_matches(time, key) {
                out.push((
                    path.clone(),
                    "end".to_string(),
                    elapsed_s + animation_access_key_offset(time),
                ));
            }
        }
    }

    for (idx, child) in node.children.iter().enumerate() {
        path.push(idx);
        collect_animation_access_key_controls(child, path, key, elapsed_s, out);
        path.pop();
    }
}

fn animation_access_key_matches(time: &SvgAnimationTime, key: &str) -> bool {
    matches!(time, SvgAnimationTime::AccessKey { key: expected, .. } if expected.eq_ignore_ascii_case(key))
}

fn animation_access_key_offset(time: &SvgAnimationTime) -> f32 {
    match time {
        SvgAnimationTime::AccessKey { offset, .. } => *offset,
        _ => 0.0,
    }
}

fn animation_event_instance_time(
    time: &SvgAnimationTime,
    animation_target_path: Option<&[usize]>,
    event_target_path: &[usize],
    event_name: &str,
    elapsed_s: f32,
    id_paths: &[(String, Vec<usize>, Option<String>)],
) -> Option<f32> {
    match time {
        SvgAnimationTime::Event { event, offset }
            if event.eq_ignore_ascii_case(event_name)
                && animation_target_path == Some(event_target_path) =>
        {
            Some(elapsed_s + offset)
        }
        SvgAnimationTime::Eventbase { id, event, offset }
            if event.eq_ignore_ascii_case(event_name)
                && id_paths.iter().any(|(found, path, _)| {
                    found == id && path.as_slice() == event_target_path
                }) =>
        {
            Some(elapsed_s + offset)
        }
        SvgAnimationTime::AccessKey { .. } => None,
        _ => None,
    }
}

fn sample_animation_override(
    anim: &SvgAnimationElement,
    elapsed_s: f32,
    motion_path: Option<&str>,
    base_value: Option<&str>,
    animation_defs: &HashMap<String, SvgAnimationElement>,
    animation_paths: &HashMap<String, Vec<usize>>,
    controls: &[SvgAnimationControl],
    animation_path: &[usize],
) -> Option<(String, String)> {
    if anim.kind == SvgAnimationKind::AnimateMotion {
        return sample_motion_transform(
            anim,
            elapsed_s,
            motion_path,
            base_value,
            animation_defs,
            animation_paths,
            controls,
            animation_path,
        )
        .map(|value| ("transform".to_string(), value));
    }
    let attr = anim.target_attribute.clone()?;
    let value = sample_animation(
        anim,
        elapsed_s,
        base_value,
        animation_defs,
        animation_paths,
        controls,
        animation_path,
    )?;
    let value = if anim.kind == SvgAnimationKind::AnimateTransform {
        format_transform_animation_value(anim, &value)
    } else {
        value
    };
    let value = compose_additive_value(anim, &attr, base_value, &value);
    Some((attr, value))
}

fn sample_animation(
    anim: &SvgAnimationElement,
    elapsed_s: f32,
    base_value: Option<&str>,
    animation_defs: &HashMap<String, SvgAnimationElement>,
    animation_paths: &HashMap<String, Vec<usize>>,
    controls: &[SvgAnimationControl],
    animation_path: &[usize],
) -> Option<String> {
    let begin_s = begin_seconds_for_path(
        anim,
        animation_path,
        elapsed_s,
        animation_defs,
        animation_paths,
        controls,
    )?;
    if elapsed_s < begin_s {
        return None;
    }
    let local_s = elapsed_s - begin_s;

    if anim.kind == SvgAnimationKind::Set {
        let value = anim
            .values
            .to
            .clone()
            .or_else(|| anim.values.values.first().cloned())?;
        let active_s = set_active_duration_seconds_for_path(
            anim,
            animation_path,
            begin_s,
            animation_defs,
            animation_paths,
            controls,
        );
        if local_s >= active_s {
            return (anim.fill_mode == SvgAnimationFillMode::Freeze).then_some(value);
        }
        return Some(value);
    }

    let dur_s = duration_seconds(anim)?;
    if dur_s <= 0.0 {
        return anim.values.to.clone();
    }

    let active_s = active_duration_seconds_for_path(
        anim,
        animation_path,
        begin_s,
        dur_s,
        animation_defs,
        animation_paths,
        controls,
    );
    if local_s >= active_s {
        return (anim.fill_mode == SvgAnimationFillMode::Freeze)
            .then(|| {
                let final_value = sample_animation_at_progress(anim, 1.0, base_value)?;
                Some(apply_accumulate_value(
                    anim,
                    &final_value,
                    final_iteration(local_s, dur_s, active_s),
                ))
            })
            .flatten();
    }

    let progress = iteration_progress(local_s, dur_s, active_s);
    let iteration = current_iteration(local_s, dur_s, active_s);
    let value = sample_animation_at_progress(anim, progress, base_value)?;
    Some(apply_accumulate_value(anim, &value, iteration))
}

fn animation_still_running(
    anim: &SvgAnimationElement,
    animation_path: &[usize],
    elapsed_s: f32,
    animation_defs: &HashMap<String, SvgAnimationElement>,
    animation_paths: &HashMap<String, Vec<usize>>,
    controls: &[SvgAnimationControl],
) -> bool {
    let Some(begin_s) = begin_seconds_for_path(
        anim,
        animation_path,
        elapsed_s,
        animation_defs,
        animation_paths,
        controls,
    ) else {
        if controls.iter().any(|(path, kind, at)| {
            path.as_slice() == animation_path && kind == "begin" && *at > elapsed_s
        }) {
            return true;
        }
        if has_pending_runtime_syncbase_begin(
            anim,
            elapsed_s,
            animation_defs,
            animation_paths,
            controls,
        ) {
            return true;
        }
        return false;
    };
    if elapsed_s < begin_s
        || (anim.restart != SvgAnimationRestart::Never && anim.begin.iter().any(|time|
            matches!(time, SvgAnimationTime::Seconds(at) if *at > elapsed_s)))
    {
        return true;
    }
    if anim.kind == SvgAnimationKind::Set {
        let active_s = set_active_duration_seconds_for_path(
            anim,
            animation_path,
            begin_s,
            animation_defs,
            animation_paths,
            controls,
        );
        return active_s.is_finite() && elapsed_s - begin_s <= active_s;
    }
    let Some(dur_s) = duration_seconds(anim) else {
        return false;
    };
    elapsed_s - begin_s
        <= active_duration_seconds_for_path(
            anim,
            animation_path,
            begin_s,
            dur_s,
            animation_defs,
            animation_paths,
            controls,
        )
}

fn begin_seconds_for_path(
    anim: &SvgAnimationElement,
    animation_path: &[usize],
    elapsed_s: f32,
    animation_defs: &HashMap<String, SvgAnimationElement>,
    animation_paths: &HashMap<String, Vec<usize>>,
    controls: &[SvgAnimationControl],
) -> Option<f32> {
    let runtime_begin = runtime_begin_seconds(
        anim,
        animation_path,
        elapsed_s,
        animation_defs,
        animation_paths,
        controls,
    );
    runtime_begin.or_else(|| begin_seconds(anim, animation_defs))
}

fn runtime_begin_seconds(
    anim: &SvgAnimationElement,
    animation_path: &[usize],
    elapsed_s: f32,
    animation_defs: &HashMap<String, SvgAnimationElement>,
    animation_paths: &HashMap<String, Vec<usize>>,
    controls: &[SvgAnimationControl],
) -> Option<f32> {
    runtime_begin_seconds_inner(
        anim,
        animation_path,
        elapsed_s,
        animation_defs,
        animation_paths,
        controls,
        &mut Vec::new(),
    )
}

fn runtime_begin_seconds_inner(
    anim: &SvgAnimationElement,
    animation_path: &[usize],
    elapsed_s: f32,
    animation_defs: &HashMap<String, SvgAnimationElement>,
    animation_paths: &HashMap<String, Vec<usize>>,
    controls: &[SvgAnimationControl],
    stack: &mut Vec<Vec<usize>>,
) -> Option<f32> {
    runtime_begin_seconds_with_history(anim, animation_path, elapsed_s, animation_defs,
        animation_paths, controls, stack, None)
}

fn runtime_begin_seconds_with_history(
    anim: &SvgAnimationElement,
    animation_path: &[usize],
    elapsed_s: f32,
    animation_defs: &HashMap<String, SvgAnimationElement>,
    animation_paths: &HashMap<String, Vec<usize>>,
    controls: &[SvgAnimationControl],
    stack: &mut Vec<Vec<usize>>,
    mut history: Option<&mut Vec<f32>>,
) -> Option<f32> {
    if stack.iter().any(|seen| seen.as_slice() == animation_path) {
        return None;
    }
    stack.push(animation_path.to_vec());

    let mut begins: Vec<f32> = controls
        .iter()
        .filter(|(path, kind, at)| {
            path.as_slice() == animation_path && kind == "begin" && *at <= elapsed_s
        })
        .map(|(_, _, at)| *at)
        .collect();
    begins.extend(anim.begin.iter().filter_map(|time| {
        runtime_syncbase_instance_seconds(
            time,
            elapsed_s,
            animation_defs,
            animation_paths,
            controls,
            stack,
            true,
        )
    }));
    // A single authored start with no runtime candidate already takes
    // the static fallback. Keep that common case allocation-free here.
    if !begins.is_empty() || anim.begin.len() != 1 {
        begins.extend(anim.begin.iter().filter_map(|time| match time {
            SvgAnimationTime::Seconds(at) if *at <= elapsed_s => Some(*at),
            _ => None,
        }));
    }
    begins.sort_by(|a, b| a.total_cmp(b));

    let accepted = match anim.restart {
        SvgAnimationRestart::Always => {
            if let Some(history) = history { history.extend_from_slice(&begins); }
            begins.last().copied()
        }
        SvgAnimationRestart::Never => {
            if let Some(history) = history { history.extend(begins.first().copied()); }
            begins.first().copied()
        },
        SvgAnimationRestart::WhenNotActive => {
            let dur_s = duration_seconds(anim);
            let mut accepted = None;
            for begin_s in begins {
                let active_at_begin = match (accepted, dur_s) {
                    (Some(prev), Some(dur_s)) => {
                        begin_s
                            < prev
                                + active_duration_seconds_for_path(
                                    anim,
                                    animation_path,
                                    prev,
                                    dur_s,
                                    animation_defs,
                                    animation_paths,
                                    controls,
                                )
                    }
                    (Some(_), None) => true,
                    _ => false,
                };
                if !active_at_begin {
                    accepted = Some(begin_s);
                    if let Some(history) = history.as_deref_mut() { history.push(begin_s); }
                }
            }
            accepted
        }
    };

    stack.pop();
    accepted
}

fn runtime_syncbase_instance_seconds(
    time: &SvgAnimationTime,
    elapsed_s: f32,
    animation_defs: &HashMap<String, SvgAnimationElement>,
    animation_paths: &HashMap<String, Vec<usize>>,
    controls: &[SvgAnimationControl],
    stack: &mut Vec<Vec<usize>>,
    require_due: bool,
) -> Option<f32> {
    let SvgAnimationTime::Syncbase { id, event, offset } = time else {
        return None;
    };
    let referenced_path = animation_paths.get(id)?;
    let referenced = animation_defs.get(id)?;
    let begin = runtime_begin_seconds_inner(
        referenced,
        referenced_path,
        elapsed_s,
        animation_defs,
        animation_paths,
        controls,
        stack,
    )
    .or_else(|| begin_seconds(referenced, animation_defs))?;
    let base = match event {
        SvgSyncbaseEvent::Begin => begin,
        SvgSyncbaseEvent::End => {
            let dur_s = duration_seconds(referenced)?;
            begin
                + active_duration_seconds_for_path(
                    referenced,
                    referenced_path,
                    begin,
                    dur_s,
                    animation_defs,
                    animation_paths,
                    controls,
                )
        }
        SvgSyncbaseEvent::Repeat(repeat) => {
            let dur_s = duration_seconds(referenced)?;
            let active_s = active_duration_seconds_for_path(
                referenced,
                referenced_path,
                begin,
                dur_s,
                animation_defs,
                animation_paths,
                controls,
            );
            let repeat_at = begin + dur_s * *repeat as f32;
            if repeat_at - begin > active_s {
                return None;
            }
            repeat_at
        }
    };
    let instance = base + *offset;
    (!require_due || instance <= elapsed_s).then_some(instance)
}

fn has_pending_runtime_syncbase_begin(
    anim: &SvgAnimationElement,
    elapsed_s: f32,
    animation_defs: &HashMap<String, SvgAnimationElement>,
    animation_paths: &HashMap<String, Vec<usize>>,
    controls: &[SvgAnimationControl],
) -> bool {
    anim.begin.iter().any(|time| {
        runtime_syncbase_instance_seconds(
            time,
            elapsed_s,
            animation_defs,
            animation_paths,
            controls,
            &mut Vec::new(),
            false,
        )
        .is_some_and(|begin| begin > elapsed_s)
    })
}

fn begin_seconds(
    anim: &SvgAnimationElement,
    animation_defs: &HashMap<String, SvgAnimationElement>,
) -> Option<f32> {
    begin_seconds_inner(anim, animation_defs, &mut Vec::new())
}

fn begin_seconds_inner(
    anim: &SvgAnimationElement,
    animation_defs: &HashMap<String, SvgAnimationElement>,
    stack: &mut Vec<String>,
) -> Option<f32> {
    anim.begin
        .iter()
        .filter_map(|time| resolve_time_seconds(time, animation_defs, stack))
        .min_by(|a, b| a.total_cmp(b))
}

fn duration_seconds(anim: &SvgAnimationElement) -> Option<f32> {
    match anim.dur.as_ref()? {
        SvgAnimationTime::Seconds(s) => Some(*s),
        SvgAnimationTime::Indefinite
        | SvgAnimationTime::AccessKey { .. }
        | SvgAnimationTime::Event { .. }
        | SvgAnimationTime::Eventbase { .. }
        | SvgAnimationTime::Media
        | SvgAnimationTime::Wallclock(_)
        | SvgAnimationTime::Syncbase { .. } => None,
    }
}

fn min_seconds(anim: &SvgAnimationElement) -> Option<f32> {
    match anim.min.as_ref()? {
        SvgAnimationTime::Seconds(s) => Some(*s),
        SvgAnimationTime::Indefinite
        | SvgAnimationTime::AccessKey { .. }
        | SvgAnimationTime::Event { .. }
        | SvgAnimationTime::Eventbase { .. }
        | SvgAnimationTime::Media
        | SvgAnimationTime::Wallclock(_)
        | SvgAnimationTime::Syncbase { .. } => None,
    }
}

fn max_seconds(anim: &SvgAnimationElement) -> Option<f32> {
    match anim.max.as_ref()? {
        SvgAnimationTime::Seconds(s) => Some(*s),
        SvgAnimationTime::Indefinite
        | SvgAnimationTime::AccessKey { .. }
        | SvgAnimationTime::Event { .. }
        | SvgAnimationTime::Eventbase { .. }
        | SvgAnimationTime::Media
        | SvgAnimationTime::Wallclock(_)
        | SvgAnimationTime::Syncbase { .. } => None,
    }
}

fn first_static_end_seconds_inner(
    anim: &SvgAnimationElement,
    animation_defs: &HashMap<String, SvgAnimationElement>,
    stack: &mut Vec<String>,
) -> Option<f32> {
    anim.end
        .iter()
        .filter_map(|time| resolve_time_seconds(time, animation_defs, stack))
        .min_by(|a, b| a.total_cmp(b))
}

fn active_duration_seconds(
    anim: &SvgAnimationElement,
    begin_s: f32,
    dur_s: f32,
    animation_defs: &HashMap<String, SvgAnimationElement>,
) -> f32 {
    active_duration_seconds_inner(anim, begin_s, dur_s, animation_defs, &mut Vec::new())
}

fn active_duration_seconds_for_path(
    anim: &SvgAnimationElement,
    animation_path: &[usize],
    begin_s: f32,
    dur_s: f32,
    animation_defs: &HashMap<String, SvgAnimationElement>,
    _animation_paths: &HashMap<String, Vec<usize>>,
    controls: &[SvgAnimationControl],
) -> f32 {
    let active = active_duration_seconds(anim, begin_s, dur_s, animation_defs);
    controls
        .iter()
        .filter(|(path, kind, at)| {
            path.as_slice() == animation_path && kind == "end" && *at >= begin_s
        })
        .map(|(_, _, at)| (*at - begin_s).max(0.0))
        .min_by(|a, b| a.total_cmp(b))
        .map(|runtime_end| active.min(runtime_end))
        .unwrap_or(active)
}

fn set_active_duration_seconds_for_path(
    anim: &SvgAnimationElement,
    animation_path: &[usize],
    begin_s: f32,
    animation_defs: &HashMap<String, SvgAnimationElement>,
    animation_paths: &HashMap<String, Vec<usize>>,
    controls: &[SvgAnimationControl],
) -> f32 {
    if let Some(dur_s) = duration_seconds(anim) {
        return active_duration_seconds_for_path(
            anim,
            animation_path,
            begin_s,
            dur_s,
            animation_defs,
            animation_paths,
            controls,
        );
    }

    let static_end = first_static_end_seconds_inner(anim, animation_defs, &mut Vec::new())
        .map(|end_s| (end_s - begin_s).max(0.0));
    let runtime_end = controls
        .iter()
        .filter(|(path, kind, at)| {
            path.as_slice() == animation_path && kind == "end" && *at >= begin_s
        })
        .map(|(_, _, at)| (*at - begin_s).max(0.0))
        .min_by(|a, b| a.total_cmp(b));
    let mut active = match (static_end, runtime_end) {
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) | (None, Some(a)) => a,
        (None, None) => f32::INFINITY,
    };
    if let Some(min_s) = min_seconds(anim) {
        active = active.max(min_s);
    }
    if let Some(max_s) = max_seconds(anim) {
        active = active.min(max_s);
    }
    active
}

fn repeated_duration_seconds(anim: &SvgAnimationElement, dur_s: f32) -> f32 {
    let repeated = match anim.repeat_count {
        SvgRepeatCount::Once => dur_s,
        SvgRepeatCount::Count(count) => dur_s * count.max(0.0),
        SvgRepeatCount::Indefinite => f32::INFINITY,
    };
    repeat_duration_seconds(anim).map_or(repeated, |repeat_dur| repeated.min(repeat_dur))
}

fn active_duration_seconds_inner(
    anim: &SvgAnimationElement,
    begin_s: f32,
    dur_s: f32,
    animation_defs: &HashMap<String, SvgAnimationElement>,
    stack: &mut Vec<String>,
) -> f32 {
    let repeated = repeated_duration_seconds(anim, dur_s);
    let active = if let Some(end_s) = first_static_end_seconds_inner(anim, animation_defs, stack) {
        repeated.min((end_s - begin_s).max(0.0))
    } else {
        repeated
    };
    let active = if let Some(min_s) = min_seconds(anim) {
        active.max(min_s)
    } else {
        active
    };
    if let Some(max_s) = max_seconds(anim) {
        active.min(max_s)
    } else {
        active
    }
}

fn resolve_time_seconds(
    time: &SvgAnimationTime,
    animation_defs: &HashMap<String, SvgAnimationElement>,
    stack: &mut Vec<String>,
) -> Option<f32> {
    match time {
        SvgAnimationTime::Seconds(s) => Some(*s),
        SvgAnimationTime::Indefinite
        | SvgAnimationTime::AccessKey { .. }
        | SvgAnimationTime::Event { .. }
        | SvgAnimationTime::Eventbase { .. }
        | SvgAnimationTime::Media
        | SvgAnimationTime::Wallclock(_) => None,
        SvgAnimationTime::Syncbase { id, event, offset } => {
            if stack.iter().any(|seen| seen == id) {
                return None;
            }
            let referenced = animation_defs.get(id)?;
            stack.push(id.clone());
            let base = match event {
                SvgSyncbaseEvent::Begin => begin_seconds_inner(referenced, animation_defs, stack),
                SvgSyncbaseEvent::End => {
                    let begin = begin_seconds_inner(referenced, animation_defs, stack)?;
                    let dur = duration_seconds(referenced)?;
                    Some(
                        begin
                            + active_duration_seconds_inner(
                                referenced,
                                begin,
                                dur,
                                animation_defs,
                                stack,
                            ),
                    )
                }
                SvgSyncbaseEvent::Repeat(repeat) => {
                    let begin = begin_seconds_inner(referenced, animation_defs, stack)?;
                    let dur = duration_seconds(referenced)?;
                    let active = active_duration_seconds_inner(
                        referenced,
                        begin,
                        dur,
                        animation_defs,
                        stack,
                    );
                    let repeat_at = begin + dur * *repeat as f32;
                    (repeat_at - begin <= active).then_some(repeat_at)
                }
            };
            stack.pop();
            base.map(|base| base + offset)
        }
    }
}

fn repeat_duration_seconds(anim: &SvgAnimationElement) -> Option<f32> {
    match anim.repeat_dur.as_ref()? {
        SvgAnimationTime::Seconds(s) => Some(*s),
        SvgAnimationTime::Indefinite => Some(f32::INFINITY),
        SvgAnimationTime::AccessKey { .. }
        | SvgAnimationTime::Event { .. }
        | SvgAnimationTime::Eventbase { .. }
        | SvgAnimationTime::Media
        | SvgAnimationTime::Wallclock(_)
        | SvgAnimationTime::Syncbase { .. } => None,
    }
}

fn sample_animation_at_progress(
    anim: &SvgAnimationElement,
    progress: f32,
    base_value: Option<&str>,
) -> Option<String> {
    if !anim.values.values.is_empty() {
        return sample_values_list(anim, progress);
    }
    match (&anim.values.from, &anim.values.to, &anim.values.by) {
        (Some(from), Some(to), _) => interpolate_svg_value(
            from,
            to,
            eased_segment_progress(anim, 0, progress),
            anim.calc_mode,
        ),
        (Some(from), None, Some(by)) => {
            let to = add_numeric_values(from, by)?;
            interpolate_svg_value(
                from,
                &to,
                eased_segment_progress(anim, 0, progress),
                anim.calc_mode,
            )
        }
        (None, Some(to), _) => {
            if let Some(from) = base_value {
                interpolate_svg_value(
                    from,
                    to,
                    eased_segment_progress(anim, 0, progress),
                    anim.calc_mode,
                )
            } else if progress < 0.5 && parse_color(to).is_none()
                && interpolate_number_lists(to, to, 0.0).is_none()
            {
                // A non-interpolable to-animation of a property with no
                // attribute: the underlying (cascaded) value holds for the
                // first half (SMIL 3 §3.6.4).
                None
            } else {
                Some(to.clone())
            }
        }
        (Some(from), None, None) => Some(from.clone()),
        (None, None, Some(by)) => {
            let from = base_value.unwrap_or("0");
            let to = add_numeric_values(from, by)?;
            interpolate_svg_value(
                from,
                &to,
                eased_segment_progress(anim, 0, progress),
                anim.calc_mode,
            )
        }
        (None, None, None) => None,
    }
}

fn sample_values_list(anim: &SvgAnimationElement, progress: f32) -> Option<String> {
    let values = &anim.values.values;
    if values.len() == 1 {
        return values.first().cloned();
    }
    if anim.calc_mode == SvgCalcMode::Discrete {
        return sample_discrete_values(values, &anim.key_times, progress);
    }
    if anim.calc_mode == SvgCalcMode::Paced {
        return sample_paced_values(values, progress);
    }
    let idx = segment_index(values.len(), &anim.key_times, progress);
    let from = values.get(idx)?;
    let to = values.get((idx + 1).min(values.len() - 1))?;
    let local_t = segment_progress(values.len(), &anim.key_times, idx, progress);
    let local_t = eased_segment_progress(anim, idx, local_t);
    interpolate_svg_value(from, to, local_t, anim.calc_mode)
}

fn sample_discrete_values(values: &[String], key_times: &[f32], progress: f32) -> Option<String> {
    if values.is_empty() {
        return None;
    }
    let progress = progress.clamp(0.0, 1.0);
    if key_times.len() == values.len() {
        let idx = key_times
            .iter()
            .enumerate()
            .rev()
            .find(|(_, key_time)| progress >= **key_time)
            .map(|(idx, _)| idx)
            .unwrap_or(0)
            .min(values.len() - 1);
        return values.get(idx).cloned();
    }
    let idx = ((progress * values.len() as f32).floor() as usize).min(values.len() - 1);
    values.get(idx).cloned()
}

fn eased_segment_progress(anim: &SvgAnimationElement, idx: usize, local_t: f32) -> f32 {
    if anim.calc_mode != SvgCalcMode::Spline {
        return local_t;
    }
    let Some([x1, y1, x2, y2]) = anim.key_splines.get(idx).copied() else {
        return local_t;
    };
    apply_easing(&EasingFn::CubicBezier(x1, y1, x2, y2), local_t).clamp(0.0, 1.0)
}

fn sample_paced_values(values: &[String], progress: f32) -> Option<String> {
    let parsed: Vec<Vec<(f32, String)>> = values
        .iter()
        .map(|value| parse_numeric_components(value))
        .collect::<Option<_>>()?;
    if parsed.len() < 2 || parsed.windows(2).any(|pair| pair[0].len() != pair[1].len()) {
        return None;
    }
    let mut distances = Vec::new();
    let mut total = 0.0;
    for pair in parsed.windows(2) {
        if pair[0]
            .iter()
            .zip(pair[1].iter())
            .any(|(a, b)| matching_numeric_suffix(&a.1, &b.1).is_none())
        {
            return None;
        }
        let distance = pair[0]
            .iter()
            .zip(pair[1].iter())
            .map(|(a, b)| (b.0 - a.0).powi(2))
            .sum::<f32>()
            .sqrt();
        distances.push(distance);
        total += distance;
    }
    if total <= 0.0 {
        return values.first().cloned();
    }
    let mut target = total * progress.clamp(0.0, 1.0);
    for (idx, distance) in distances.iter().enumerate() {
        if target <= *distance {
            let t = if *distance > 0.0 {
                target / *distance
            } else {
                0.0
            };
            return Some(
                parsed[idx]
                    .iter()
                    .zip(parsed[idx + 1].iter())
                    .map(|(a, b)| {
                        matching_numeric_suffix(&a.1, &b.1)
                            .map(|suffix| format_dimension(a.0 + (b.0 - a.0) * t, suffix))
                    })
                    .collect::<Option<Vec<_>>>()?
                    .join(" "),
            );
        }
        target -= *distance;
    }
    values.last().cloned()
}

fn segment_index(value_count: usize, key_times: &[f32], progress: f32) -> usize {
    if key_times.len() == value_count {
        for i in 0..key_times.len().saturating_sub(1) {
            if progress >= key_times[i] && progress <= key_times[i + 1] {
                return i;
            }
        }
        return value_count.saturating_sub(2);
    }
    let segment_count = value_count.saturating_sub(1).max(1);
    ((progress * segment_count as f32).floor() as usize).min(segment_count - 1)
}

fn segment_progress(value_count: usize, key_times: &[f32], idx: usize, progress: f32) -> f32 {
    if key_times.len() == value_count {
        let start = key_times[idx];
        let end = key_times[(idx + 1).min(key_times.len() - 1)];
        if end > start {
            return ((progress - start) / (end - start)).clamp(0.0, 1.0);
        }
        return 1.0;
    }
    let segment_count = value_count.saturating_sub(1).max(1) as f32;
    (progress * segment_count - idx as f32).clamp(0.0, 1.0)
}

fn interpolate_svg_value(from: &str, to: &str, t: f32, calc_mode: SvgCalcMode) -> Option<String> {
    // SMIL 3 §3.6.4 (SVG 2 §19.2.9): a discrete from-to animation, and a
    // non-interpolable one under any calcMode, takes each value for half
    // the simple duration (WPT svg/animations `animate-display-to-none-001`).
    if matches!(calc_mode, SvgCalcMode::Discrete) {
        return Some(if t < 0.5 { from } else { to }.to_string());
    }
    if let (Some(a), Some(b)) = (parse_color(from), parse_color(to)) {
        let mix = |x: u8, y: u8| x as f32 + (y as f32 - x as f32) * t;
        return Some(format!(
            "rgba({},{},{},{:.4})",
            mix(a.r, b.r).round() as u8,
            mix(a.g, b.g).round() as u8,
            mix(a.b, b.b).round() as u8,
            (a.a as f32 + (b.a as f32 - a.a as f32) * t) / 255.0
        ));
    }
    if let Some(value) = interpolate_number_lists(from, to, t) {
        return Some(value);
    }
    Some(if t < 0.5 { from } else { to }.to_string())
}

fn compose_additive_value(
    anim: &SvgAnimationElement,
    attr: &str,
    base_value: Option<&str>,
    sampled: &str,
) -> String {
    if anim.additive != SvgAdditiveMode::Sum {
        return sampled.to_string();
    }
    let Some(base) = base_value.map(str::trim).filter(|base| !base.is_empty()) else {
        return sampled.to_string();
    };
    if anim.kind == SvgAnimationKind::AnimateTransform || attr == "transform" {
        return format!("{base} {sampled}");
    }
    add_numeric_values(base, sampled).unwrap_or_else(|| sampled.to_string())
}

fn apply_accumulate_value(anim: &SvgAnimationElement, sampled: &str, iteration: u32) -> String {
    if anim.accumulate != SvgAccumulateMode::Sum || iteration == 0 {
        return sampled.to_string();
    }
    let Some(endpoint) = animation_accumulation_value(anim) else {
        return sampled.to_string();
    };
    let Some(offset) = scale_numeric_value(&endpoint, iteration as f32) else {
        return sampled.to_string();
    };
    add_numeric_values(sampled, &offset).unwrap_or_else(|| sampled.to_string())
}

fn animation_accumulation_value(anim: &SvgAnimationElement) -> Option<String> {
    // SVG accumulate=sum adds the simple-duration endpoint, not end minus start.
    if !anim.values.values.is_empty() {
        return anim.values.values.last().cloned();
    }
    match (&anim.values.from, &anim.values.to, &anim.values.by) {
        (Some(_), Some(to), _) => Some(to.clone()),
        (Some(from), None, Some(by)) => add_numeric_values(from, by),
        (None, None, Some(by)) => Some(by.clone()),
        // To-only animations do not accumulate; their underlying value can change.
        _ => None,
    }
}

fn final_iteration(local_s: f32, dur_s: f32, active_s: f32) -> u32 {
    current_iteration(local_s.min(active_s), dur_s, active_s)
}

fn current_iteration(local_s: f32, dur_s: f32, active_s: f32) -> u32 {
    if dur_s <= 0.0 {
        return 0;
    }
    if (local_s - active_s).abs() < 0.0001 && active_s > 0.0 {
        return ((active_s / dur_s).ceil().max(1.0) as u32).saturating_sub(1);
    }
    (local_s / dur_s).floor().max(0.0) as u32
}

fn add_numeric_values(a: &str, b: &str) -> Option<String> {
    let a = parse_numeric_components(a)?;
    let b = parse_numeric_components(b)?;
    if a.len() != b.len() || a.is_empty() {
        return None;
    }
    Some(
        a.iter()
            .zip(b.iter())
            .map(|(x, y)| {
                matching_numeric_suffix(&x.1, &y.1)
                    .map(|suffix| format_dimension(x.0 + y.0, suffix))
            })
            .collect::<Option<Vec<_>>>()?
            .join(" "),
    )
}

fn scale_numeric_value(value: &str, factor: f32) -> Option<String> {
    let values = parse_numeric_components(value)?;
    if values.is_empty() {
        return None;
    }
    Some(
        values
            .iter()
            .map(|value| format_dimension(value.0 * factor, &value.1))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

fn interpolate_number_lists(from: &str, to: &str, t: f32) -> Option<String> {
    let a = parse_numeric_components(from)?;
    let b = parse_numeric_components(to)?;
    if a.len() != b.len() || a.is_empty() {
        return None;
    }
    Some(
        a.iter()
            .zip(b.iter())
            .map(|(x, y)| {
                matching_numeric_suffix(&x.1, &y.1)
                    .map(|suffix| format_dimension(x.0 + (y.0 - x.0) * t, suffix))
            })
            .collect::<Option<Vec<_>>>()?
            .join(" "),
    )
}

fn parse_number_tokens(raw: &str) -> Option<Vec<f32>> {
    parse_numeric_components(raw).map(|values| values.into_iter().map(|(value, _)| value).collect())
}

fn parse_numeric_components(raw: &str) -> Option<Vec<(f32, String)>> {
    raw.split(|ch: char| ch == ',' || ch.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .map(parse_numeric_component)
        .collect()
}

fn parse_numeric_component(part: &str) -> Option<(f32, String)> {
    let split = part
        .char_indices()
        .find(|(idx, ch)| {
            *idx > 0
                && !ch.is_ascii_digit()
                && *ch != '.'
                && *ch != 'e'
                && *ch != 'E'
                && *ch != '+'
                && *ch != '-'
        })
        .map(|(idx, _)| idx)
        .unwrap_or(part.len());
    let number = part[..split].parse::<f32>().ok()?;
    let suffix = part[split..].to_string();
    Some((number, suffix))
}

fn matching_numeric_suffix<'a>(a: &'a str, b: &'a str) -> Option<&'a str> {
    if a == b {
        Some(a)
    } else if a.is_empty() {
        Some(b)
    } else if b.is_empty() {
        Some(a)
    } else {
        None
    }
}

fn format_dimension(value: f32, suffix: &str) -> String {
    format!("{}{}", format_number(value), suffix)
}

fn format_number(value: f32) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    if (rounded - rounded.round()).abs() < 0.0001 {
        format!("{}", rounded.round() as i32)
    } else {
        format!("{rounded}")
    }
}

fn format_transform_animation_value(anim: &SvgAnimationElement, raw: &str) -> String {
    let value = raw.trim();
    if value.contains('(') {
        return value.to_string();
    }
    match anim
        .transform_type
        .unwrap_or(SvgAnimateTransformType::Translate)
    {
        SvgAnimateTransformType::Translate => format!("translate({value})"),
        SvgAnimateTransformType::Scale => format!("scale({value})"),
        SvgAnimateTransformType::Rotate => format!("rotate({value})"),
        SvgAnimateTransformType::SkewX => format!("skewX({value})"),
        SvgAnimateTransformType::SkewY => format!("skewY({value})"),
    }
}

/// A path element's data for an `<mpath>` reference: the CSS `d` property
/// from its `style` attribute (`d: path("…")`, SVG 2 §9.3.1) over the `d`
/// attribute; `d: none` has none (WPT svg/path/property `mpath`).
fn motion_path_data(node: &SvgNode) -> Option<String> {
    let styled = node.attr("style").and_then(|style| {
        let (normal, important) = crate::css::parser::parse_declarations_important(style);
        important.get("d").or_else(|| normal.get("d")).cloned()
    });
    let Some(value) = styled else { return node.attr("d").map(str::to_string) };
    let inner = value.trim().strip_prefix("path(")?.strip_suffix(')')?.trim();
    inner.strip_prefix('"').and_then(|inner| inner.strip_suffix('"'))
        .or_else(|| inner.strip_prefix('\'').and_then(|inner| inner.strip_suffix('\'')))
        .map(str::to_string)
}

fn resolve_animation_motion_path(
    anim: &SvgAnimationElement,
    node: &SvgNode,
    id_paths: &[(String, Vec<usize>, Option<String>)],
) -> Option<String> {
    if anim.kind != SvgAnimationKind::AnimateMotion {
        return None;
    }
    let href = node
        .children
        .iter()
        .find(|child| child.kind == SvgElementKind::MPath)
        .and_then(|child| {
            child
                .attr("href")
                .or_else(|| attr_ns(child, "xlink", "href"))
                .and_then(|href| href.strip_prefix('#'))
        });
    href.and_then(|href| {
        id_paths
            .iter()
            .find(|(id, _, _)| id == href)
            .and_then(|(_, _, d)| d.clone())
    })
    .or_else(|| anim.path.clone())
}

fn sample_motion_transform(
    anim: &SvgAnimationElement,
    elapsed_s: f32,
    motion_path: Option<&str>,
    base_value: Option<&str>,
    animation_defs: &HashMap<String, SvgAnimationElement>,
    animation_paths: &HashMap<String, Vec<usize>>,
    controls: &[SvgAnimationControl],
    animation_path: &[usize],
) -> Option<String> {
    let begin_s = begin_seconds_for_path(
        anim,
        animation_path,
        elapsed_s,
        animation_defs,
        animation_paths,
        controls,
    )?;
    if elapsed_s < begin_s {
        return None;
    }
    let dur_s = duration_seconds(anim)?;
    if dur_s <= 0.0 {
        return None;
    }
    let local_s = elapsed_s - begin_s;
    let active_s = active_duration_seconds_for_path(
        anim,
        animation_path,
        begin_s,
        dur_s,
        animation_defs,
        animation_paths,
        controls,
    );
    if local_s >= active_s {
        return (anim.fill_mode == SvgAnimationFillMode::Freeze)
            .then(|| motion_transform_at_progress(anim, 1.0, motion_path, base_value))
            .flatten();
    }
    let progress = iteration_progress(local_s, dur_s, active_s);
    motion_transform_at_progress(anim, progress, motion_path, base_value)
}

fn iteration_progress(local_s: f32, dur_s: f32, active_s: f32) -> f32 {
    if dur_s <= 0.0 {
        return 1.0;
    }
    if (local_s - active_s).abs() < 0.0001 && active_s.is_finite() {
        return 1.0;
    }
    ((local_s % dur_s) / dur_s).clamp(0.0, 1.0)
}

fn motion_transform_at_progress(
    anim: &SvgAnimationElement,
    progress: f32,
    motion_path: Option<&str>,
    base_value: Option<&str>,
) -> Option<String> {
    let motion_progress = motion_path_progress(anim, progress);
    let (x, y, angle) = if let Some(path) = motion_path.or(anim.path.as_deref()) {
        sample_motion_path(path, motion_progress)?
    } else if !anim.values.values.is_empty() {
        let value = sample_values_list(anim, motion_progress)?;
        let nums = parse_number_tokens(&value)?;
        (*nums.first()?, *nums.get(1).unwrap_or(&0.0), 0.0)
    } else {
        let from = match anim.values.from.as_deref() {
            Some(value) => motion_coordinate_pair(value)?,
            None => [0.0, 0.0],
        };
        let to = if let Some(to) = anim.values.to.as_deref() {
            motion_coordinate_pair(to)?
        } else if let Some(by) = anim.values.by.as_deref() {
            let by = motion_coordinate_pair(by)?;
            [from[0] + by[0], from[1] + by[1]]
        } else if anim.values.from.is_some() {
            from
        } else {
            return None;
        };
        let value = sample_animation_at_progress(anim, motion_progress, Some("0 0"))?;
        let [x, y] = motion_coordinate_pair(&value)?;
        let angle = (to[1] - from[1]).atan2(to[0] - from[0]).to_degrees();
        (x, y, angle)
    };

    let mut transform = format!("translate({} {})", format_number(x), format_number(y));
    if let Some(rotate) = &anim.rotate {
        let degrees = match rotate {
            SvgAnimateMotionRotate::Auto => angle,
            SvgAnimateMotionRotate::AutoReverse => angle + 180.0,
            SvgAnimateMotionRotate::Angle(deg) => *deg,
        };
        transform.push_str(&format!(" rotate({})", format_number(degrees)));
    }
    let mut composition = anim.clone();
    if motion_path.is_none()
        && anim.path.is_none()
        && anim.values.values.is_empty()
        && anim.values.from.is_none()
        && anim.values.to.is_none()
        && anim.values.by.is_some()
    {
        composition.additive = SvgAdditiveMode::Sum;
    }
    Some(compose_additive_value(
        &composition,
        "transform",
        base_value,
        &transform,
    ))
}

fn motion_coordinate_pair(raw: &str) -> Option<[f32; 2]> {
    let components = parse_numeric_components(raw)?;
    if components.len() != 2
        || components
            .iter()
            .any(|(value, unit)| !value.is_finite() || (!unit.is_empty() && unit != "px"))
    {
        return None;
    }
    Some([components[0].0, components[1].0])
}

fn motion_path_progress(anim: &SvgAnimationElement, progress: f32) -> f32 {
    if anim.key_points.len() < 2 {
        return progress;
    }
    let point_count = anim.key_points.len();
    let idx = segment_index(point_count, &anim.key_times, progress);
    let from = anim.key_points[idx];
    let to = anim.key_points[(idx + 1).min(point_count - 1)];
    let local_t = segment_progress(point_count, &anim.key_times, idx, progress);
    let local_t = eased_segment_progress(anim, idx, local_t);
    (from + (to - from) * local_t).clamp(0.0, 1.0)
}

fn sample_motion_path(path: &str, progress: f32) -> Option<(f32, f32, f32)> {
    let parsed = parse_path_data(path)?;
    let metrics = measure_path(&parsed);
    if metrics.length() <= 0.0 {
        return None;
    }
    let (x, y, angle) = metrics.point_at_distance(metrics.length() * progress.clamp(0.0, 1.0))?;
    Some((x, y, angle.to_degrees()))
}

fn node_at_path_mut<'a>(node: &'a mut SvgNode, path: &[usize]) -> Option<&'a mut SvgNode> {
    node.at_path_mut(path)
}

fn node_at_path_ref<'a>(node: &'a SvgNode, path: &[usize]) -> Option<&'a SvgNode> {
    let mut current = node;
    for idx in path {
        current = current.children.get(*idx)?;
    }
    Some(current)
}

fn animation_base_attr(node: &SvgNode, anim: &SvgAnimationElement) -> Option<String> {
    let attr = animation_target_attr_name(anim)?;
    node.attr(&attr).map(str::to_string)
}

fn animation_target_attr_name(anim: &SvgAnimationElement) -> Option<String> {
    let attr = if anim.kind == SvgAnimationKind::AnimateMotion {
        "transform"
    } else {
        anim.target_attribute.as_deref()?
    };
    Some(attr.to_string())
}

fn set_attr(node: &mut SvgNode, name: &str, value: &str) {
    node.set_attribute(name, Some(value));
}

fn mark_animated_attr(node: &mut SvgNode, name: &str) {
    let marker = format!("{WEBCORE_ANIMATED_ATTR_PREFIX}{name}");
    if node.attributes.iter().any(|attr| {
        attr.namespace.as_deref() == Some(WEBCORE_ANIMATED_ATTR_NS) && attr.name == marker
    }) {
        return;
    }
    node.attributes.push(SvgAttribute {
        namespace: Some(WEBCORE_ANIMATED_ATTR_NS.to_string()),
        name: marker,
        value: String::from("1"),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::svg::parse_svg_document;

    #[test]
    fn svg_class_scope_restores_projected_copies_after_cascade() {
        let mut root = WebCore::new("svg");
        root.node_id = 1;
        root.attributes.insert("class", "");
        let mut child = WebCore::new("g");
        child.node_id = 2;
        root.children.push(child);
        let classes = SvgClassOverlay::from([(1, "sampled".into()), (2, "sampled".into())]);

        with_projected_svg_classes(&mut root, &classes, |root| {
            assert_eq!(root.attributes.get("class").map(String::as_str), Some("sampled"));
            assert_eq!(root.attributes.authored_attribute("class").map(String::as_str), Some(""));
            assert!(root.children[0].attributes.authored_attribute("class").is_none());
            let copy = root.children[0].clone();
            root.children.push(copy);
        });

        assert_eq!(root.attributes.get("class").map(String::as_str), Some(""));
        assert!(root.children.iter().all(|child| child.attributes.get("class").is_none()));
    }

    #[test]
    fn animated_class_changes_css_selectors_without_mutating_authored_attributes() {
        let now = std::time::Instant::now();
        let _clock = crate::frame::inset_animation_work_tests::Clock::at(now);
        let markup = r#"<style>
            #present {fill:green}
            #present[class=sampled] {fill:red}
            .sampled + rect {fill:blue}
            .context[data-other] #peer {stroke:purple}
            g.sampled > rect {fill:lime}
            svg.sampled #absent:hover #child {fill:yellow}
        </style><div class="context" id="context">
          <svg id="svg" width="80" height="80">
            <set attributeName="class" to="sampled" dur="2s"/>
            <rect id="present" class="authored" width="20" height="20">
              <set attributeName="class" to="sampled" dur="2s"/>
            </rect>
            <rect id="peer" x="20" width="20" height="20"/>
            <g id="absent">
              <set attributeName="class" to="sampled" dur="2s"/>
              <rect id="child" x="40" width="20" height="20"/>
            </g>
          </svg>
        </div>"#;
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp(markup, 90.0, 90.0);
        let root = doc.get_element_by_id("svg").unwrap();
        let present = doc.get_element_by_id("present").unwrap();
        let absent = doc.get_element_by_id("absent").unwrap();
        let peer = doc.get_element_by_id("peer").unwrap();
        let child = doc.get_element_by_id("child").unwrap();
        assert_eq!(doc.get_attribute(present, "class").as_deref(), Some("authored"));
        assert!(doc.get_attribute(absent, "class").is_none());
        assert!(doc.get_attribute(root, "class").is_none());
        assert_eq!(doc.query_selector("#present.authored"), Some(present));
        assert!(doc.query_selector(".sampled").is_none());
        assert_eq!(doc.computed_style_property_current(present, "fill"), "rgb(255, 0, 0)");
        assert_eq!(doc.computed_style_property_current(peer, "fill"), "rgb(0, 0, 255)");
        assert_eq!(doc.computed_style_property_current(child, "fill"), "rgb(0, 255, 0)");
        assert!(crate::css::cascade_preparation::CascadePreparation::start(&doc, 90.0, 90.0, 0, None).is_none());

        doc.set_attribute(doc.get_element_by_id("context").unwrap(), "data-other", "1");
        doc.update_computed_style(renderer.layout_engine());
        assert_eq!(doc.computed_style_property_current(peer, "stroke"), "rgb(128, 0, 128)");
        assert_eq!(doc.computed_style_property_current(peer, "fill"), "rgb(0, 0, 255)");
        assert!(doc.get_attribute(absent, "class").is_none());

        assert!(renderer.layout_engine().has_effective_svg_classes());
        doc.hovered_box = absent;
        doc.hover_changed = true;
        doc.update_computed_style(renderer.layout_engine());
        assert_eq!(doc.computed_style_property_current(child, "fill"), "rgb(255, 255, 0)");

        assert!(!doc.style_dirty);
        tick_svg_document_animations_in_band(&mut doc, now + std::time::Duration::from_secs(1), None);
        assert!(!doc.style_dirty, "an unchanged effective class must not recascade");

        assert!(doc.svg_set_current_time(root, 2.0));
        doc.update_computed_style(renderer.layout_engine());
        assert!(!renderer.layout_engine().has_effective_svg_classes());
        assert_eq!(doc.computed_style_property_current(present, "fill"), "rgb(0, 128, 0)");
        assert_eq!(doc.computed_style_property_current(peer, "fill"), "rgb(0, 0, 0)");
        assert_eq!(doc.computed_style_property_current(child, "fill"), "rgb(0, 0, 0)");
        assert_eq!(doc.get_attribute(present, "class").as_deref(), Some("authored"));
    }

    #[test]
    fn initial_live_svg_begin_event_reaches_the_animation_once() {
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp(r#"<svg id="root" width="20" height="20">
            <rect width="20" height="20">
              <set id="initial" attributeName="fill" to="green" dur="2s"/>
              <set id="future" attributeName="fill" to="red" begin="1s" dur="2s"/>
            </rect>
            <g systemLanguage="x-no-such-language">
              <set id="blocked" attributeName="fill" to="red" dur="2s"/>
            </g>
        </svg>"#, 30.0, 30.0);
        let root = doc.get_element_by_id("root").unwrap();
        let initial = doc.get_element_by_id("initial").unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let hits = seen.clone();
        doc.add_event_listener(root, "beginEvent", Box::new(move |event, _| {
            hits.lock().unwrap().push((event.target, event.bubbles, event.cancelable, event.is_trusted));
        }), crate::dom::events::ListenerOptions::capture(true));
        doc.run_queued_tasks();
        tick_svg_animations(&mut doc, std::time::Instant::now());
        doc.run_queued_tasks();
        assert_eq!(&*seen.lock().unwrap(), &[(initial, false, false, true)]);
    }

    #[test]
    fn immediate_svg_controls_queue_accepted_interval_transitions() {
        let zero = std::time::Instant::now();
        let clock = crate::frame::inset_animation_work_tests::Clock::at(zero);
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp(r#"<svg id="root" width="20" height="20">
            <rect width="20" height="20">
              <set id="restarts" attributeName="fill" to="green" begin="indefinite" dur="5s"/>
              <set id="once" attributeName="fill" to="red" begin="indefinite" dur="5s" restart="never"/>
            </rect>
            <g systemLanguage="x-no-such-language">
              <set id="blocked" attributeName="fill" to="red" begin="indefinite" dur="5s"/>
            </g>
        </svg>"#, 30.0, 30.0);
        let root = doc.get_element_by_id("root").unwrap();
        let restarts = doc.get_element_by_id("restarts").unwrap();
        let once = doc.get_element_by_id("once").unwrap();
        let blocked = doc.get_element_by_id("blocked").unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        for kind in ["beginEvent", "endEvent"] {
            let hits = seen.clone();
            doc.add_event_listener(root, kind, Box::new(move |event, _| {
                hits.lock().unwrap().push((event.target, event.event_type.clone()));
            }), crate::dom::events::ListenerOptions::capture(true));
        }
        assert!(doc.svg_begin_element(restarts));
        assert!(doc.svg_begin_element(once));
        assert!(doc.svg_begin_element(blocked));
        clock.set(zero + std::time::Duration::from_secs(1));
        assert!(doc.svg_begin_element(restarts));
        assert!(doc.svg_begin_element(once));
        clock.set(zero + std::time::Duration::from_secs(2));
        assert!(doc.svg_end_element(restarts));
        assert!(doc.svg_begin_element_at(restarts, 1.0));
        doc.run_queued_tasks();
        let seen = seen.lock().unwrap();
        let actual: Vec<_> = seen.iter().map(|(id, event)| (*id, event.as_str())).collect();
        assert_eq!(actual, [
            (restarts, "beginEvent"), (once, "beginEvent"),
            (restarts, "endEvent"), (restarts, "beginEvent"), (restarts, "endEvent"),
        ]);
    }

    #[test]
    fn natural_svg_timing_reports_crossed_intervals_in_order() {
        use crate::dom::events::ListenerOptions;
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        let zero = Instant::now();
        let clock = crate::frame::inset_animation_work_tests::Clock::at(zero);
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp(r#"<svg id="root" width="20" height="20">
            <rect width="20" height="20">
                <animate id="restarts" attributeName="x" from="0" to="2"
                    begin="0s;0.5s" dur="1s" repeatCount="2"/>
                <set id="timekeeper" attributeName="visibility" to="visible" begin="0s" end="2.75s"/>
            </rect>
        </svg>"#, 30.0, 30.0);
        let root = doc.get_element_by_id("root").unwrap();
        let restarts = doc.get_element_by_id("restarts").unwrap();
        let timekeeper = doc.get_element_by_id("timekeeper").unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        for name in ["beginEvent", "repeatEvent", "endEvent"] {
            let seen = Arc::clone(&seen);
            doc.add_event_listener(root, name, Box::new(move |event, _| {
                assert!(event.is_trusted && !event.bubbles && !event.cancelable);
                seen.lock().unwrap().push((event.target, name, event.ui_detail()));
            }), ListenerOptions::capture(true));
        }
        // A live timing listener needs another frame even when SVG paint
        // is outside the retained band.
        let offscreen = Some(crate::types::Rect::new(200.0, 200.0, 100.0, 100.0));
        assert!(tick_svg_document_animations_in_band(&mut doc, zero, offscreen).1);
        doc.run_queued_tasks();
        assert_eq!(&*seen.lock().unwrap(), &[
            (restarts, "beginEvent", 0), (timekeeper, "beginEvent", 0),
        ]);
        seen.lock().unwrap().clear();

        let end = zero + Duration::from_secs(3);
        clock.set(end);
        assert!(!tick_svg_document_animations_in_band(&mut doc, end, offscreen).1);
        doc.run_queued_tasks();
        assert_eq!(&*seen.lock().unwrap(), &[
            (restarts, "endEvent", 0), (restarts, "beginEvent", 0),
            (restarts, "repeatEvent", 1), (restarts, "endEvent", 0),
            (timekeeper, "endEvent", 0),
        ]);
        tick_svg_animations(&mut doc, end);
        assert_eq!(doc.run_queued_tasks(), 0);
    }

    #[test]
    fn natural_svg_timing_does_not_repeat_immediate_control_events() {
        use crate::dom::events::ListenerOptions;
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        let zero = Instant::now();
        let clock = crate::frame::inset_animation_work_tests::Clock::at(zero);
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp(r#"<svg id="root" width="20" height="20">
            <rect><set id="animation" attributeName="fill" to="green" begin="indefinite" dur="1s"/></rect>
        </svg>"#, 30.0, 30.0);
        let target = doc.get_element_by_id("animation").unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        for name in ["beginEvent", "endEvent"] {
            let seen = Arc::clone(&seen);
            doc.add_event_listener(target, name, Box::new(move |_, _| {
                seen.lock().unwrap().push(name);
            }), ListenerOptions::default());
        }
        tick_svg_animations(&mut doc, zero);
        clock.set(zero + Duration::from_millis(250));
        assert!(doc.svg_begin_element(target));
        doc.run_queued_tasks();
        clock.set(zero + Duration::from_millis(500));
        assert!(doc.svg_begin_element(target));
        doc.run_queued_tasks();
        assert!(doc.svg_begin_element_at(target, 1.5));
        let later = zero + Duration::from_millis(2250);
        clock.set(later);
        tick_svg_animations(&mut doc, later);
        doc.run_queued_tasks();
        assert_eq!(&*seen.lock().unwrap(), &[
            "beginEvent", "endEvent", "beginEvent", "endEvent", "beginEvent",
        ]);
    }

    #[test]
    fn natural_svg_timing_preserves_live_tree_rebuilds_and_baselines_a_seek() {
        use crate::dom::events::ListenerOptions;
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        let zero = Instant::now();
        let clock = crate::frame::inset_animation_work_tests::Clock::at(zero);
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp(r#"<svg id="root" width="20" height="20">
            <rect><animate id="animation" attributeName="x" from="0" to="2" dur="1s" repeatCount="3"/></rect>
        </svg>"#, 30.0, 30.0);
        let root = doc.get_element_by_id("root").unwrap();
        let target = doc.get_element_by_id("animation").unwrap();
        let iterations = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&iterations);
        doc.add_event_listener(target, "repeatEvent", Box::new(move |event, _| {
            seen.lock().unwrap().push(event.ui_detail());
        }), ListenerOptions::default());
        tick_svg_animations(&mut doc, zero);
        let seek = zero + Duration::from_millis(1400);
        clock.set(seek);
        assert!(doc.svg_set_current_time(root, 1.4));
        let owner = doc.find_webcore_mut(root).unwrap();
        let native = owner.svg_document.as_deref().unwrap();
        assert!(native.timing_sample.0.is_some());
        assert!(native.clone().timing_sample.0.is_none());
        super::super::source::rebuild_inline_svg_document(owner);

        let later = zero + Duration::from_millis(2250);
        clock.set(later);
        tick_svg_animations(&mut doc, later);
        doc.run_queued_tasks();
        assert_eq!(&*iterations.lock().unwrap(), &[2]);
    }

    #[test]
    fn svg_pause_holds_sampling_and_survives_a_seek_and_live_rebuild() {
        use std::time::{Duration, Instant};

        let zero = Instant::now();
        let clock = crate::frame::inset_animation_work_tests::Clock::at(zero);
        let mut renderer = crate::Renderer::new();
        let mut doc = renderer.load_html_vp(r#"<svg id="root" width="20" height="20">
            <rect width="20" height="20">
                <animate attributeName="x" from="0" to="10" dur="10s"/>
            </rect>
        </svg><svg id="peer" width="20" height="20"/>"#, 50.0, 30.0);
        let root = doc.get_element_by_id("root").unwrap();
        let peer = doc.get_element_by_id("peer").unwrap();
        assert!(tick_svg_animations(&mut doc, zero));

        let paused_at = zero + Duration::from_secs(1);
        clock.set(paused_at);
        assert!(doc.svg_set_animations_paused(root, true));
        assert!(doc.svg_animations_paused(root));
        assert!(!doc.svg_animations_paused(peer));
        assert!(!tick_svg_animations(&mut doc, paused_at));
        let held = doc.find_webcore(root).unwrap().svg_animation_overrides.clone();

        let late = zero + Duration::from_secs(4);
        clock.set(late);
        assert!(doc.svg_set_animations_paused(root, true));
        assert_eq!(doc.svg_animation_current_time(root), Some(1.0));
        assert!(!tick_svg_animations(&mut doc, late));
        assert_eq!(doc.find_webcore(root).unwrap().svg_animation_overrides, held);
        assert!(doc.svg_set_current_time(root, 2.0));
        super::super::source::rebuild_inline_svg_document(doc.find_webcore_mut(root).unwrap());
        assert!(doc.svg_animations_paused(root));
        assert!(!tick_svg_animations(&mut doc, late));
        assert_ne!(doc.find_webcore(root).unwrap().svg_animation_overrides, held);
        assert_eq!(doc.svg_animation_current_time(root), Some(2.0));

        assert!(doc.svg_set_animations_paused(root, false));
        assert!(!doc.svg_animations_paused(root));
        let resumed = late + Duration::from_millis(500);
        clock.set(resumed);
        assert!(tick_svg_animations(&mut doc, resumed));
        assert_eq!(doc.svg_animation_current_time(root), Some(2.5));
    }

    /// Media Fragments URI 1.0 §4.2.1 temporal fragments on an SVG image
    /// (WPT svg/animations `media-fragment-override-animation`).
    #[test]
    fn media_fragment_time_starts_and_holds_the_timeline() {
        assert_eq!(media_fragment_time("t=npt:3,3.01", 0.0), Some((3.0, false)));
        assert_eq!(media_fragment_time("t=npt:3,3.01", 1.0), Some((3.01, true)));
        assert_eq!(media_fragment_time("t=2", 0.5), Some((2.5, false)));
        assert_eq!(media_fragment_time("t=,4", 0.5), Some((0.5, false)));
        assert_eq!(media_fragment_time("xywh=1,2,3,4&t=0:01:02.5", 0.0), Some((62.5, false)));
        for invalid in ["t=a", "t=3,2", "t=0:60", "id"] {
            assert_eq!(media_fragment_time(invalid, 0.0), None, "{invalid}");
        }
        let mut doc = parse_svg_document(r#"<svg xmlns="http://www.w3.org/2000/svg"><rect fill="red"><set attributeName="fill" to="green" begin="3s" dur="0.5s"/></rect></svg>"#).unwrap();
        doc.target_id = Some("t=npt:3,3.01".into());
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 0.0, &mut running);
        assert!(overrides.iter().any(|(_, name, value)| name == "fill" && value == "green"), "{overrides:?}");
        let mut running = false;
        sample_svg_animation_overrides(&doc, 5.0, &mut running);
        assert!(!running, "held at the fragment end");
    }

    /// SVG 2 §5.8.4: animations inside a subtree whose conditional
    /// processing attributes are false do not apply (WPT svg/animations
    /// `conditional-processing-01`).
    #[test]
    fn animations_in_a_failed_conditional_subtree_do_not_apply() {
        let doc = parse_svg_document(
            r##"<svg xmlns:xlink="http://www.w3.org/1999/xlink"><g systemLanguage="x-xl"><set xlink:href="#r" attributeName="width" begin="0s" to="0"/></g><rect id="r" width="100" height="100"/></svg>"##,
        )
        .unwrap();
        let mut running = false;
        assert!(sample_svg_animation_overrides(&doc, 2.0, &mut running).is_empty());
        let doc = parse_svg_document(
            r##"<svg xmlns:xlink="http://www.w3.org/1999/xlink"><g><set xlink:href="#r" attributeName="width" begin="0s" to="0"/></g><rect id="r" width="100" height="100"/></svg>"##,
        )
        .unwrap();
        assert_eq!(sample_svg_animation_overrides(&doc, 2.0, &mut running).len(), 1);
    }

    #[test]
    fn samples_basic_animate_fill() {
        let doc = parse_svg_document(
            r#"<svg><rect id="r" fill="red"><animate attributeName="fill" from="red" to="blue" dur="2s"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(running);
        assert_eq!(overrides.len(), 1);
        assert_eq!(overrides[0].0, vec![0]);
        assert_eq!(overrides[0].1, "fill");
        assert!(
            overrides[0].2.starts_with("rgba(128,0,128"),
            "expected mid red/blue fill, got {}",
            overrides[0].2
        );
    }

    #[test]
    fn animate_color_uses_existing_color_interpolation() {
        let doc = parse_svg_document(
            r#"<svg><rect fill="red"><animateColor attributeName="fill" from="red" to="blue" dur="2s"/></rect></svg>"#,
        )
        .unwrap();
        assert_eq!(
            doc.root.children[0].children[0]
                .animation
                .as_ref()
                .unwrap()
                .kind,
            SvgAnimationKind::AnimateColor
        );

        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(running);
        assert!(
            overrides[0].2.starts_with("rgba(128,0,128"),
            "expected midpoint purple fill, got {}",
            overrides[0].2
        );
    }

    #[test]
    fn inline_smil_deadlines_skip_unobserved_repeats_and_hold_while_paused() {
        use std::time::{Duration, Instant};

        let mut doc = crate::parse_html(r#"
            <svg><rect><animate attributeName="x" from="0" to="10" dur="10ms" repeatCount="indefinite"/></rect></svg>
            <svg id="observed" style="display:none"><rect><animate attributeName="fill"
                values="red;green" begin="0.25s" dur="0.25s" onend="capture()"/></rect></svg>
            "#);
        let owner = doc.get_element_by_id("observed").unwrap();
        let epoch = Instant::now();
        let begin = epoch + Duration::from_millis(250);
        let end = epoch + Duration::from_millis(500);
        tick_svg_animations(&mut doc, epoch);
        assert_eq!(svg_timing_deadline(&doc, &SvgTimingObservers::default()), Some(begin));
        tick_svg_animations(&mut doc, begin);
        assert_eq!(svg_timing_deadline(&doc, &SvgTimingObservers::default()), Some(end));

        let slot = &mut doc.find_webcore_mut(owner).unwrap().svg_document.as_deref_mut().unwrap().timing_sample;
        slot.pause(0.25);
        assert_eq!(svg_timing_deadline(&doc, &SvgTimingObservers::default()), None);
        let slot = &mut doc.find_webcore_mut(owner).unwrap().svg_document.as_deref_mut().unwrap().timing_sample;
        slot.clear_pause();
        assert_eq!(svg_timing_deadline(&doc, &SvgTimingObservers::default()), Some(end));
        tick_svg_animations(&mut doc, end);
        assert_eq!(svg_timing_deadline(&doc, &SvgTimingObservers::default()), None);
    }

    #[test]
    fn parses_smil_clock_values() {
        assert_eq!(
            parse_time_value("2min"),
            Some(SvgAnimationTime::Seconds(120.0))
        );
        assert_eq!(
            parse_time_value("1.5h"),
            Some(SvgAnimationTime::Seconds(5400.0))
        );
        assert_eq!(
            parse_time_value("02:03"),
            Some(SvgAnimationTime::Seconds(123.0))
        );
        assert_eq!(
            parse_time_value("01:02:03.5"),
            Some(SvgAnimationTime::Seconds(3723.5))
        );
    }

    #[test]
    fn parses_smil_clock_offsets() {
        assert_eq!(
            parse_time_value("button.click+2min"),
            Some(SvgAnimationTime::Eventbase {
                id: "button".to_string(),
                event: "click".to_string(),
                offset: 120.0,
            })
        );
        assert_eq!(
            parse_time_value("accessKey(a)-00:02"),
            Some(SvgAnimationTime::AccessKey {
                key: "a".to_string(),
                offset: -2.0,
            })
        );
    }

    #[test]
    fn parses_media_and_wallclock_timing_as_typed_values() {
        assert_eq!(parse_time_value("media"), Some(SvgAnimationTime::Media));
        assert_eq!(
            parse_time_value("wallclock(2026-09-09T12:00:00Z)"),
            Some(SvgAnimationTime::Wallclock(
                "2026-09-09T12:00:00Z".to_string()
            ))
        );
        assert_eq!(
            parse_time_value("load"),
            Some(SvgAnimationTime::Event {
                event: "load".to_string(),
                offset: 0.0,
            })
        );
    }

    #[test]
    fn media_duration_is_ignored_for_svg_set_animation_elements() {
        let doc = parse_svg_document(
            r#"<svg><rect><set attributeName="visibility" to="hidden" dur="media"/></rect></svg>"#,
        )
        .unwrap();

        let mut running = false;
        let sampled = sample_svg_animation_overrides(&doc, 3.0, &mut running);
        assert!(!running);
        assert_eq!(
            sampled,
            vec![(vec![0], "visibility".to_string(), "hidden".to_string())]
        );
    }

    #[test]
    fn media_min_and_max_are_ignored_for_svg_animation_elements() {
        let min_doc = parse_svg_document(
            r#"<svg><rect><set attributeName="visibility" to="hidden" dur="1s" min="media"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let after_min = sample_svg_animation_overrides(&min_doc, 1.5, &mut running);
        assert!(!running);
        assert!(after_min.is_empty());

        let max_doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" values="0;10" dur="1s" repeatCount="3" max="media"/></rect></svg>"#,
        )
        .unwrap();
        running = false;
        let sampled = sample_svg_animation_overrides(&max_doc, 2.5, &mut running);
        assert!(running);
        assert_eq!(sampled, vec![(vec![0], "x".to_string(), "5".to_string())]);
    }

    #[test]
    fn set_animation_removes_after_duration_by_default() {
        let doc = parse_svg_document(
            r#"<svg><rect><set attributeName="visibility" to="hidden" dur="1s"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let active = sample_svg_animation_overrides(&doc, 0.5, &mut running);
        assert!(running);
        assert_eq!(
            active,
            vec![(vec![0], "visibility".to_string(), "hidden".to_string())]
        );

        running = false;
        let after = sample_svg_animation_overrides(&doc, 1.5, &mut running);
        assert!(!running);
        assert!(after.is_empty());
    }

    #[test]
    fn set_animation_freezes_after_duration_when_requested() {
        let doc = parse_svg_document(
            r#"<svg><rect><set attributeName="visibility" to="hidden" dur="1s" fill="freeze"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let after = sample_svg_animation_overrides(&doc, 1.5, &mut running);
        assert!(!running);
        assert_eq!(
            after,
            vec![(vec![0], "visibility".to_string(), "hidden".to_string())]
        );
    }

    #[test]
    fn set_animation_respects_runtime_end_control() {
        let doc = parse_svg_document(
            r#"<svg><rect><set attributeName="visibility" to="hidden" begin="click" end="mouseout"/></rect></svg>"#,
        )
        .unwrap();
        let controls = vec![
            (vec![0, 0], "begin".to_string(), 1.0),
            (vec![0, 0], "end".to_string(), 2.0),
        ];
        let mut running = false;
        let active =
            sample_svg_animation_overrides_with_controls(&doc, 1.5, &controls, &mut running);
        assert!(running);
        assert_eq!(
            active,
            vec![(vec![0], "visibility".to_string(), "hidden".to_string())]
        );

        running = false;
        let after =
            sample_svg_animation_overrides_with_controls(&doc, 2.5, &controls, &mut running);
        assert!(!running);
        assert!(after.is_empty());
    }

    #[test]
    fn samples_href_target_and_freezes_after_end() {
        let doc = parse_svg_document(
            r##"<svg><circle id="dot" cx="0"/><animate href="#dot" attributeName="cx" values="0;10;20" keyTimes="0;0.5;1" dur="2s" fill="freeze"/></svg>"##,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 3.0, &mut running);
        assert!(!running);
        assert_eq!(
            overrides,
            vec![(vec![0], "cx".to_string(), "20".to_string())]
        );
    }

    #[test]
    fn repeat_count_keeps_animation_running_until_active_duration() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" values="0;10" dur="1s" repeatCount="2"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.25, &mut running);
        assert!(running);
        assert_eq!(overrides[0].2, "2.5");
    }

    #[test]
    fn animate_transform_wraps_sampled_values() {
        let doc = parse_svg_document(
            r#"<svg><rect><animateTransform attributeName="transform" type="rotate" values="0;90" dur="2s"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(running);
        assert_eq!(
            overrides,
            vec![(vec![0], "transform".to_string(), "rotate(45)".to_string())]
        );
    }

    #[test]
    fn animate_motion_does_not_travel_between_disconnected_subpaths() {
        let doc = parse_svg_document(
            r#"<svg><rect><animateMotion path="M0 0 L10 0 M100 100 L100 110" dur="4s" rotate="auto"/></rect></svg>"#,
        ).unwrap();
        for (time, expected) in [
            (1.0, "translate(5 0) rotate(0)"),
            (3.0, "translate(100 105) rotate(90)"),
        ] {
            let overrides = sample_svg_animation_overrides(&doc, time, &mut false);
            let sampled = svg_document_with_animation_overrides(&doc, &overrides);
            assert_eq!(sampled.root.children[0].attr("transform"), Some(expected));
        }
    }

    #[test]
    fn animate_motion_samples_path_as_transform() {
        let doc = parse_svg_document(
            r#"<svg><rect><animateMotion path="M 0 0 L 20 0" dur="2s" rotate="auto"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(running);
        assert_eq!(
            overrides,
            vec![(
                vec![0],
                "transform".to_string(),
                "translate(10 0) rotate(0)".to_string()
            )]
        );
    }

    #[test]
    fn motion_preserves_base_and_animated_transform_in_either_document_order() {
        for animations in [
            r#"<animateMotion path="M0 0L20 0" dur="2s"/><animateTransform attributeName="transform" type="scale" from="1" to="3" dur="2s"/>"#,
            r#"<animateTransform attributeName="transform" type="scale" from="1" to="3" dur="2s"/><animateMotion path="M0 0L20 0" dur="2s"/>"#,
        ] {
            let doc = parse_svg_document(&format!(
                r#"<svg><rect transform="rotate(30)">{animations}</rect></svg>"#
            ))
            .unwrap();
            let mut running = false;
            let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
            let sampled = svg_document_with_animation_overrides(&doc, &overrides);
            assert_eq!(
                sampled.root.children[0].attr("transform"),
                Some("scale(2) translate(10 0)")
            );
        }
        let doc = parse_svg_document(r#"<svg><rect transform="rotate(30)"><animateMotion path="M0 0L20 0" dur="2s"/></rect></svg>"#).unwrap();
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut false);
        let sampled = svg_document_with_animation_overrides(&doc, &overrides);
        assert_eq!(
            sampled.root.children[0].attr("transform"),
            Some("rotate(30) translate(10 0)")
        );
    }

    #[test]
    fn motion_from_to_from_by_and_by_only_sample_coordinates() {
        for (attributes, expected) in [
            (r#"from="10 20" to="30 40""#, "translate(20 30) rotate(45)"),
            (r#"from="10 20" by="20 20""#, "translate(20 30) rotate(45)"),
            (r#"by="20 20""#, "translate(10 10) rotate(45)"),
            (r#"from="10 20" to="10 20""#, "translate(10 20) rotate(0)"),
        ] {
            let doc = parse_svg_document(&format!(
                r#"<svg><rect><animateMotion {attributes} dur="2s" rotate="auto"/></rect></svg>"#
            ))
            .unwrap();
            let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut false);
            let sampled = svg_document_with_animation_overrides(&doc, &overrides);
            assert_eq!(
                sampled.root.children[0].attr("transform"),
                Some(expected),
                "{attributes}"
            );
        }
    }

    #[test]
    fn motion_replace_and_sum_affect_only_supplemental_motion_stack() {
        for (additive, expected) in [
            ("replace", "scale(2) translate(0 20)"),
            ("sum", "scale(2) translate(10 0) translate(0 20)"),
        ] {
            let doc = parse_svg_document(&format!(r#"<svg><rect transform="scale(2)"><animateMotion path="M0 0L20 0" dur="2s"/><animateMotion path="M0 0L0 40" dur="2s" additive="{additive}"/></rect></svg>"#)).unwrap();
            let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut false);
            let sampled = svg_document_with_animation_overrides(&doc, &overrides);
            assert_eq!(sampled.root.children[0].attr("transform"), Some(expected));
        }
    }

    #[test]
    fn animate_motion_defaults_to_paced_calc_mode() {
        let doc = parse_svg_document(
            r#"<svg><rect><animateMotion values="0 0;100 0;110 0" dur="2s"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(running);
        assert_eq!(
            overrides,
            vec![(
                vec![0],
                "transform".to_string(),
                "translate(55 0)".to_string()
            )]
        );
    }

    #[test]
    fn animate_motion_resolves_mpath_reference() {
        let doc = parse_svg_document(
            r##"<svg><defs><path id="track" d="M 0 0 L 0 20"/></defs><rect><animateMotion dur="2s" rotate="auto"><mpath href="#track"/></animateMotion></rect></svg>"##,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(running);
        assert_eq!(
            overrides,
            vec![(
                vec![1],
                "transform".to_string(),
                "translate(0 10) rotate(90)".to_string()
            )]
        );
    }

    #[test]
    fn explicit_end_clamps_active_duration() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" values="0;10" dur="2s" end="1s" fill="freeze"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.5, &mut running);
        assert!(!running);
        assert_eq!(
            overrides,
            vec![(vec![0], "x".to_string(), "10".to_string())]
        );
    }

    #[test]
    fn key_splines_ease_segment_progress() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" values="0;100" dur="2s" calcMode="spline" keySplines="0.42 0 1 1"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(running);
        let value = overrides[0].2.parse::<f32>().unwrap();
        assert!(
            value > 25.0 && value < 40.0,
            "ease-in midpoint should be behind linear midpoint, got {value}"
        );
    }

    #[test]
    fn paced_values_follow_numeric_distance() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" values="0;100;110" dur="2s" calcMode="paced"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(running);
        assert_eq!(overrides[0].2, "55");
    }

    #[test]
    fn paced_values_preserve_matching_length_units() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" values="0px;100px;110px" dur="2s" calcMode="paced"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(running);
        assert_eq!(overrides[0].2, "55px");
    }

    #[test]
    fn discrete_values_use_equal_duration_buckets() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="visibility" values="hidden;visible" calcMode="discrete" dur="2s"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let first = sample_svg_animation_overrides(&doc, 0.75, &mut running);
        assert!(running);
        assert_eq!(
            first,
            vec![(vec![0], "visibility".to_string(), "hidden".to_string())]
        );

        running = false;
        let second = sample_svg_animation_overrides(&doc, 1.25, &mut running);
        assert!(running);
        assert_eq!(
            second,
            vec![(vec![0], "visibility".to_string(), "visible".to_string())]
        );
    }

    #[test]
    fn discrete_values_respect_key_times() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="display" values="none;inline;block" calcMode="discrete" keyTimes="0;0.25;0.75" dur="4s"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let first = sample_svg_animation_overrides(&doc, 0.5, &mut running);
        assert!(running);
        assert_eq!(
            first,
            vec![(vec![0], "display".to_string(), "none".to_string())]
        );

        running = false;
        let second = sample_svg_animation_overrides(&doc, 2.0, &mut running);
        assert!(running);
        assert_eq!(
            second,
            vec![(vec![0], "display".to_string(), "inline".to_string())]
        );

        running = false;
        let third = sample_svg_animation_overrides(&doc, 3.5, &mut running);
        assert!(running);
        assert_eq!(
            third,
            vec![(vec![0], "display".to_string(), "block".to_string())]
        );
    }

    #[test]
    fn to_animation_interpolates_from_underlying_value() {
        let doc = parse_svg_document(
            r#"<svg><rect x="4"><animate attributeName="x" to="10" dur="2s"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(running);
        assert_eq!(overrides, vec![(vec![0], "x".to_string(), "7".to_string())]);
    }

    #[test]
    fn interpolates_matching_length_units() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" from="10px" to="20px" dur="2s"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(running);
        assert_eq!(
            overrides,
            vec![(vec![0], "x".to_string(), "15px".to_string())]
        );
    }

    #[test]
    fn interpolates_matching_percent_units() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="width" values="0%;100%" dur="2s"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(running);
        assert_eq!(
            overrides,
            vec![(vec![0], "width".to_string(), "50%".to_string())]
        );
    }

    #[test]
    fn additive_transform_composes_with_base_transform() {
        let doc = parse_svg_document(
            r#"<svg><rect transform="translate(5 0)"><animateTransform attributeName="transform" type="translate" values="0 0;10 0" dur="2s" additive="sum"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(running);
        assert_eq!(
            overrides,
            vec![(
                vec![0],
                "transform".to_string(),
                "translate(5 0) translate(5 0)".to_string()
            )]
        );
    }

    #[test]
    fn accumulate_adds_completed_iteration_endpoint() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" values="0;10" dur="1s" repeatCount="3" accumulate="sum"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.5, &mut running);
        assert!(running);
        assert_eq!(overrides[0].2, "15");
    }

    #[test]
    fn repeat_dur_clamps_active_duration() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" values="0;10" dur="1s" repeatCount="indefinite" repeatDur="2s" fill="freeze"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 2.5, &mut running);
        assert!(!running);
        assert_eq!(
            overrides,
            vec![(vec![0], "x".to_string(), "10".to_string())]
        );
    }

    #[test]
    fn syncbase_begin_uses_referenced_animation_end() {
        let doc = parse_svg_document(
            r##"<svg><rect><animate id="a" attributeName="x" values="0;10" dur="1s"/><animate attributeName="y" values="0;10" begin="a.end+0.5s" dur="1s"/></rect></svg>"##,
        )
        .unwrap();

        let mut running = false;
        let before = sample_svg_animation_overrides(&doc, 1.25, &mut running);
        assert_eq!(before.len(), 0);
        assert!(running);

        running = false;
        let during = sample_svg_animation_overrides(&doc, 2.0, &mut running);
        assert!(running);
        assert_eq!(during, vec![(vec![0], "y".to_string(), "5".to_string())]);
    }

    #[test]
    fn syncbase_repeat_event_starts_from_referenced_iteration() {
        let doc = parse_svg_document(
            r##"<svg><rect><animate id="a" attributeName="x" values="0;10" dur="1s" repeatCount="4"/><animate attributeName="y" values="0;10" begin="a.repeat(2)+0.5s" dur="1s"/></rect></svg>"##,
        )
        .unwrap();

        let mut running = false;
        let before = sample_svg_animation_overrides(&doc, 2.25, &mut running);
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].1, "x");
        assert!(running);

        running = false;
        let during = sample_svg_animation_overrides(&doc, 3.0, &mut running);
        assert!(running);
        assert_eq!(during.len(), 2);
        assert_eq!(during[1], (vec![0], "y".to_string(), "5".to_string()));
    }

    #[test]
    fn runtime_syncbase_begin_starts_from_referenced_runtime_begin() {
        let doc = parse_svg_document(
            r##"<svg><rect><animate id="a" attributeName="x" values="0;10" begin="click" dur="2s"/><animate attributeName="y" values="0;10" begin="a.begin+0.5s" dur="2s"/></rect></svg>"##,
        )
        .unwrap();
        let controls = vec![(vec![0, 0], "begin".to_string(), 1.0)];

        let mut running = false;
        let overrides =
            sample_svg_animation_overrides_with_controls(&doc, 1.75, &controls, &mut running);
        assert!(running);
        assert_eq!(
            overrides,
            vec![
                (vec![0], "x".to_string(), "3.75".to_string()),
                (vec![0], "y".to_string(), "1.25".to_string()),
            ]
        );
    }

    #[test]
    fn runtime_syncbase_end_starts_from_referenced_runtime_end() {
        let doc = parse_svg_document(
            r##"<svg><rect><animate id="a" attributeName="x" values="0;10" begin="click" dur="2s"/><animate attributeName="y" values="0;10" begin="a.end+0.5s" dur="2s"/></rect></svg>"##,
        )
        .unwrap();
        let controls = vec![(vec![0, 0], "begin".to_string(), 1.0)];

        let mut running = false;
        let before =
            sample_svg_animation_overrides_with_controls(&doc, 3.25, &controls, &mut running);
        assert_eq!(before.len(), 0);
        assert!(running);

        running = false;
        let during =
            sample_svg_animation_overrides_with_controls(&doc, 3.75, &controls, &mut running);
        assert!(running);
        assert_eq!(during, vec![(vec![0], "y".to_string(), "1.25".to_string())]);
    }

    #[test]
    fn runtime_syncbase_repeat_starts_from_referenced_runtime_iteration() {
        let doc = parse_svg_document(
            r##"<svg><rect><animate id="a" attributeName="x" values="0;10" begin="click" dur="1s" repeatCount="4"/><animate attributeName="y" values="0;10" begin="a.repeat(2)+0.5s" dur="1s"/></rect></svg>"##,
        )
        .unwrap();
        let controls = vec![(vec![0, 0], "begin".to_string(), 1.0)];

        let mut running = false;
        let before =
            sample_svg_animation_overrides_with_controls(&doc, 3.25, &controls, &mut running);
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].1, "x");
        assert!(running);

        running = false;
        let during =
            sample_svg_animation_overrides_with_controls(&doc, 3.75, &controls, &mut running);
        assert!(running);
        assert_eq!(during.len(), 2);
        assert_eq!(during[1], (vec![0], "y".to_string(), "2.5".to_string()));
    }

    #[test]
    fn animate_motion_key_points_remap_path_progress() {
        let doc = parse_svg_document(
            r#"<svg><rect><animateMotion path="M 0 0 L 100 0" dur="2s" keyPoints="0;0.25;1" keyTimes="0;0.5;1"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(running);
        assert_eq!(
            overrides,
            vec![(
                vec![0],
                "transform".to_string(),
                "translate(25 0)".to_string()
            )]
        );
    }

    #[test]
    fn min_extends_active_duration_before_freeze() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" values="0;10" dur="1s" min="2s" fill="freeze"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.5, &mut running);
        assert!(running);
        assert_eq!(overrides, vec![(vec![0], "x".to_string(), "5".to_string())]);
    }

    #[test]
    fn max_clamps_repeated_active_duration() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" values="0;10" dur="1s" repeatCount="5" max="2s" fill="freeze"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 2.5, &mut running);
        assert!(!running);
        assert_eq!(
            overrides,
            vec![(vec![0], "x".to_string(), "10".to_string())]
        );
    }

    #[test]
    fn from_by_interpolates_to_from_plus_by() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" from="10" by="20" dur="2s"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(running);
        assert_eq!(
            overrides,
            vec![(vec![0], "x".to_string(), "20".to_string())]
        );
    }

    #[test]
    fn by_only_interpolates_from_underlying_value() {
        let doc = parse_svg_document(
            r#"<svg><rect x="5"><animate attributeName="x" by="20" dur="2s"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(running);
        assert_eq!(
            overrides,
            vec![(vec![0], "x".to_string(), "15".to_string())]
        );
    }

    #[test]
    fn by_only_freeze_preserves_underlying_value() {
        let doc = parse_svg_document(
            r#"<svg><rect x="5"><animate attributeName="x" by="20" dur="2s" fill="freeze"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 3.0, &mut running);
        assert!(!running);
        assert_eq!(
            overrides,
            vec![(vec![0], "x".to_string(), "25".to_string())]
        );
    }

    #[test]
    fn from_by_freeze_uses_from_plus_by() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" from="10" by="20" dur="2s" fill="freeze"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 3.0, &mut running);
        assert!(!running);
        assert_eq!(
            overrides,
            vec![(vec![0], "x".to_string(), "30".to_string())]
        );
    }

    #[test]
    fn to_animation_freeze_ends_at_to_value() {
        let doc = parse_svg_document(
            r#"<svg><rect x="5"><animate attributeName="x" to="20" dur="2s" fill="freeze"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 3.0, &mut running);
        assert!(!running);
        assert_eq!(
            overrides,
            vec![(vec![0], "x".to_string(), "20".to_string())]
        );
    }

    #[test]
    fn accumulate_repeat_boundary_uses_last_completed_iteration() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" from="0" to="10" dur="1s" repeatCount="2" accumulate="sum" fill="freeze"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let at_end = sample_svg_animation_overrides(&doc, 2.0, &mut running);
        assert!(running);
        assert_eq!(at_end, vec![(vec![0], "x".to_string(), "20".to_string())]);

        running = false;
        let frozen = sample_svg_animation_overrides(&doc, 3.0, &mut running);
        assert!(!running);
        assert_eq!(frozen, vec![(vec![0], "x".to_string(), "20".to_string())]);
    }

    #[test]
    fn accumulate_from_by_uses_from_plus_by_as_iteration_endpoint() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" from="10" by="5" dur="1s" repeatCount="2" accumulate="sum" fill="freeze"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let frozen = sample_svg_animation_overrides(&doc, 3.0, &mut running);
        assert!(!running);
        assert_eq!(frozen, vec![(vec![0], "x".to_string(), "30".to_string())]);
    }

    #[test]
    fn accumulate_nonzero_start_uses_endpoint_at_repeat_and_freeze_boundaries() {
        for endpoints in [
            r#"values="10;15""#,
            r#"from="10" to="15""#,
            r#"from="10" by="5""#,
        ] {
            let doc = parse_svg_document(&format!(
                r#"<svg><rect><animate attributeName="x" {endpoints} dur="1s" repeatCount="3" accumulate="sum" fill="freeze"/></rect></svg>"#,
            )).unwrap();
            for (time, expected) in [
                (0.0, "10"),
                (1.0, "25"),
                (1.5, "27.5"),
                (2.0, "40"),
                (2.5, "42.5"),
                (3.0, "45"),
                (4.0, "45"),
            ] {
                let mut running = false;
                let values = sample_svg_animation_overrides(&doc, time, &mut running);
                assert_eq!(
                    values,
                    vec![(vec![0], "x".to_string(), expected.to_string())],
                    "{endpoints} at {time}"
                );
                assert_eq!(running, time <= 3.0);
            }
        }
    }

    #[test]
    fn accumulate_indefinite_repeats_count_completed_iterations() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" from="10" to="15" dur="1s" repeatCount="indefinite" accumulate="sum"/></rect></svg>"#,
        ).unwrap();
        for (time, expected) in [(1.5, "27.5"), (2.5, "42.5"), (10.5, "162.5")] {
            let mut running = false;
            let values = sample_svg_animation_overrides(&doc, time, &mut running);
            assert!(running);
            assert_eq!(values[0].2, expected);
        }
    }

    #[test]
    fn accumulate_transform_adds_endpoint_parameters_not_matrix_or_delta() {
        let doc = parse_svg_document(
            r#"<svg><rect><animateTransform attributeName="transform" type="scale" from="2" to="3" dur="4s" repeatCount="3" accumulate="sum" fill="freeze"/></rect></svg>"#,
        ).unwrap();
        for (time, expected) in [
            (0.0, "scale(2)"),
            (4.0, "scale(5)"),
            (6.0, "scale(5.5)"),
            (8.0, "scale(8)"),
            (12.0, "scale(9)"),
            (13.0, "scale(9)"),
        ] {
            let mut running = false;
            let values = sample_svg_animation_overrides(&doc, time, &mut running);
            assert_eq!(values[0].2, expected);
        }
    }

    #[test]
    fn accumulate_to_only_is_ignored_and_by_only_keeps_underlying_once() {
        for (endpoints, expected, frozen) in
            [(r#"to="15""#, "10", "15"), (r#"by="5""#, "12.5", "15")]
        {
            let doc = parse_svg_document(&format!(
                r#"<svg><rect x="5"><animate attributeName="x" {endpoints} dur="1s" repeatCount="2" accumulate="sum" fill="freeze"/></rect></svg>"#,
            )).unwrap();
            let mut running = false;
            let values = sample_svg_animation_overrides(&doc, 1.5, &mut running);
            assert_eq!(values[0].2, expected);
            let values = sample_svg_animation_overrides(&doc, 3.0, &mut running);
            assert_eq!(values[0].2, frozen);
        }
    }

    #[test]
    fn accumulate_restart_resets_completed_iteration_count() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" from="10" to="15" begin="click" dur="1s" repeatCount="3" accumulate="sum"/></rect></svg>"#,
        ).unwrap();
        let controls = vec![
            (vec![0, 0], "begin".to_string(), 0.0),
            (vec![0, 0], "begin".to_string(), 2.0),
        ];
        let mut running = false;
        let values =
            sample_svg_animation_overrides_with_controls(&doc, 2.5, &controls, &mut running);
        assert!(running);
        assert_eq!(values[0].2, "12.5");
    }

    #[test]
    fn stacked_additive_animations_compose_in_document_order() {
        let doc = parse_svg_document(
            r#"<svg><rect x="5"><animate attributeName="x" from="0" to="10" dur="2s" additive="sum"/><animate attributeName="x" from="0" to="20" dur="2s" additive="sum"/></rect></svg>"#,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(running);
        assert_eq!(overrides.len(), 2);
        assert_eq!(overrides[0].2, "10");
        assert_eq!(overrides[1].2, "20");
    }

    #[test]
    fn syncbase_cycle_does_not_overflow() {
        let doc = parse_svg_document(
            r##"<svg><rect><animate id="a" attributeName="x" values="0;10" begin="b.end" dur="1s"/><animate id="b" attributeName="y" values="0;10" begin="a.end" dur="1s"/></rect></svg>"##,
        )
        .unwrap();
        let mut running = false;
        let overrides = sample_svg_animation_overrides(&doc, 1.0, &mut running);
        assert!(!running);
        assert!(overrides.is_empty());
    }

    #[test]
    fn runtime_begin_control_starts_event_animation() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" values="0;10" begin="click" dur="2s"/></rect></svg>"#,
        )
        .unwrap();
        let controls = vec![(vec![0, 0], "begin".to_string(), 1.0)];
        let mut running = false;
        let before =
            sample_svg_animation_overrides_with_controls(&doc, 0.5, &controls, &mut running);
        assert!(before.is_empty());

        running = false;
        let during =
            sample_svg_animation_overrides_with_controls(&doc, 2.0, &controls, &mut running);
        assert!(running);
        assert_eq!(during, vec![(vec![0], "x".to_string(), "5".to_string())]);
    }

    #[test]
    fn runtime_event_offset_delays_matching_animation() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" values="0;10" begin="click+0.5s" dur="2s"/></rect></svg>"#,
        )
        .unwrap();
        let controls = animation_controls_for_event(&doc, &[0], "click", 1.0);
        assert_eq!(controls, vec![(vec![0, 0], "begin".to_string(), 1.5)]);
    }

    #[test]
    fn eventbase_begin_uses_referenced_target_event_with_offset() {
        let doc = parse_svg_document(
            r##"<svg><rect id="button"/><circle id="dot" cx="0"><animate attributeName="cx" values="0;10" begin="button.click+0.5s" dur="2s"/></circle></svg>"##,
        )
        .unwrap();
        let controls = animation_controls_for_event(&doc, &[0], "click", 1.0);
        assert_eq!(controls, vec![(vec![1, 0], "begin".to_string(), 1.5)]);

        let mut running = false;
        let before =
            sample_svg_animation_overrides_with_controls(&doc, 1.25, &controls, &mut running);
        assert!(before.is_empty());
        assert!(running);

        running = false;
        let during =
            sample_svg_animation_overrides_with_controls(&doc, 2.5, &controls, &mut running);
        assert!(running);
        assert_eq!(during, vec![(vec![1], "cx".to_string(), "5".to_string())]);
    }

    #[test]
    fn eventbase_negative_offset_can_start_animation_before_event_time() {
        let doc = parse_svg_document(
            r##"<svg><rect id="button"/><circle id="dot" cx="0"><animate attributeName="cx" values="0;10" begin="button.click-0.5s" dur="2s"/></circle></svg>"##,
        )
        .unwrap();
        let controls = animation_controls_for_event(&doc, &[0], "click", 1.0);
        assert_eq!(controls, vec![(vec![1, 0], "begin".to_string(), 0.5)]);

        let mut running = false;
        let overrides =
            sample_svg_animation_overrides_with_controls(&doc, 1.0, &controls, &mut running);
        assert!(running);
        assert_eq!(
            overrides,
            vec![(vec![1], "cx".to_string(), "2.5".to_string())]
        );
    }

    #[test]
    fn access_key_begin_starts_matching_animation() {
        let doc = parse_svg_document(
            r##"<svg><rect x="0"><animate attributeName="x" values="0;10" begin="accessKey(m)" dur="2s"/></rect></svg>"##,
        )
        .unwrap();
        let controls = animation_controls_for_access_key(&doc, "m", 1.0);
        assert_eq!(controls, vec![(vec![0, 0], "begin".to_string(), 1.0)]);

        let mut running = false;
        let overrides =
            sample_svg_animation_overrides_with_controls(&doc, 2.0, &controls, &mut running);
        assert!(running);
        assert_eq!(overrides, vec![(vec![0], "x".to_string(), "5".to_string())]);
    }

    #[test]
    fn access_key_matching_is_ascii_case_insensitive() {
        let doc = parse_svg_document(
            r##"<svg><rect><animate attributeName="x" values="0;10" begin="accessKey(M)" dur="2s"/></rect></svg>"##,
        )
        .unwrap();
        let controls = animation_controls_for_access_key(&doc, "m", 1.0);
        assert_eq!(controls, vec![(vec![0, 0], "begin".to_string(), 1.0)]);
    }

    #[test]
    fn access_key_offset_delays_matching_animation() {
        let doc = parse_svg_document(
            r##"<svg><rect><animate attributeName="x" values="0;10" begin="accessKey(m)+0.25s" dur="2s"/></rect></svg>"##,
        )
        .unwrap();
        let controls = animation_controls_for_access_key(&doc, "m", 1.0);
        assert_eq!(controls, vec![(vec![0, 0], "begin".to_string(), 1.25)]);
    }

    #[test]
    fn authored_clock_starts_follow_the_restart_policy_and_keep_future_intervals_running() {
        for (restart, first, later) in [
            ("always", "20", Some("20")),
            ("whenNotActive", "60", Some("20")),
            ("never", "60", None),
        ] {
            let doc = parse_svg_document(&format!(
                r#"<svg><rect><animate attributeName="x" values="0;80" begin="0s;1s;4s" dur="2s" restart="{restart}"/></rect></svg>"#,
            )).unwrap();
            let mut running = false;
            let overrides = sample_svg_animation_overrides(&doc, 1.5, &mut running);
            assert_eq!(overrides.first().map(|value| value.2.as_str()), Some(first), "{restart}");
            assert!(running, "{restart}");

            running = false;
            let gap = sample_svg_animation_overrides(&doc, 3.5, &mut running);
            assert!(gap.is_empty(), "{restart}");
            assert_eq!(running, later.is_some(), "{restart}");

            running = false;
            let overrides = sample_svg_animation_overrides(&doc, 4.5, &mut running);
            assert_eq!(overrides.first().map(|value| value.2.as_str()), later, "{restart}");
            assert_eq!(running, later.is_some(), "{restart}");
        }
    }

    #[test]
    fn when_not_active_can_restart_at_the_exact_interval_end() {
        let doc = parse_svg_document(r#"<svg><rect>
            <animate attributeName="x" from="0" to="40" begin="0s;2s"
                dur="2s" restart="whenNotActive"/>
        </rect></svg>"#).unwrap();
        let mut timing = Some(SvgTimingFrame::new(0.0, 2.5));
        let overrides = sample_svg_animation_frame(&doc, 2.5, &[], &mut false, &mut timing);
        assert_eq!(overrides.first().map(|value| value.2.as_str()), Some("10"));
        let events = timing.unwrap().boundaries;
        let events: Vec<_> = events.iter().map(|event| (event.elapsed, event.event)).collect();
        assert_eq!(events, [(2.0, SvgTimingEvent::End), (2.0, SvgTimingEvent::Begin)]);
    }

    #[test]
    fn restart_never_ignores_later_runtime_begins() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" values="0;10" begin="click" dur="2s" restart="never"/></rect></svg>"#,
        )
        .unwrap();
        let controls = vec![
            (vec![0, 0], "begin".to_string(), 1.0),
            (vec![0, 0], "begin".to_string(), 3.0),
        ];
        let mut running = false;
        let overrides =
            sample_svg_animation_overrides_with_controls(&doc, 3.5, &controls, &mut running);
        assert!(!running);
        assert!(overrides.is_empty());
    }

    #[test]
    fn restart_when_not_active_accepts_only_inactive_runtime_begins() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" values="0;10" begin="click" dur="2s" restart="whenNotActive"/></rect></svg>"#,
        )
        .unwrap();
        let controls = vec![
            (vec![0, 0], "begin".to_string(), 1.0),
            (vec![0, 0], "begin".to_string(), 2.0),
            (vec![0, 0], "begin".to_string(), 4.0),
        ];
        let mut running = false;
        let overrides =
            sample_svg_animation_overrides_with_controls(&doc, 4.5, &controls, &mut running);
        assert!(running);
        assert_eq!(
            overrides,
            vec![(vec![0], "x".to_string(), "2.5".to_string())]
        );
    }

    #[test]
    fn runtime_end_control_clamps_active_duration() {
        let doc = parse_svg_document(
            r#"<svg><rect><animate attributeName="x" values="0;10" dur="4s" fill="freeze"/></rect></svg>"#,
        )
        .unwrap();
        let controls = vec![(vec![0, 0], "end".to_string(), 1.0)];
        let mut running = false;
        let overrides =
            sample_svg_animation_overrides_with_controls(&doc, 2.0, &controls, &mut running);
        assert!(!running);
        assert_eq!(
            overrides,
            vec![(vec![0], "x".to_string(), "10".to_string())]
        );
    }
}
