//! Scroll-driven animation timelines (scroll-animations-1): `animation-timeline`
//! values and the progress a scroll or view timeline reports for an element.
//!
//! A scroll-driven animation is sampled at `progress × (delay + duration ×
//! iterations)`, so its time-based delays and durations divide the timeline
//! proportionally (as Chrome 155 does). Its end is inclusive.

use super::*;
use std::collections::HashMap;

/// `scroll()`'s scroller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimelineScroller { #[default] Nearest, Root, SelfElement }

/// A timeline axis; `block`/`inline` follow the scroller's writing mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimelineAxis { #[default] Block, Inline, X, Y }

/// One `animation-timeline` entry.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum AnimationTimeline {
    /// `auto`: the document timeline.
    #[default]
    Document,
    None,
    Scroll(TimelineScroller, TimelineAxis),
    /// `view(<axis> <inset>{1,2})`; an inset of `None` is `auto` (0).
    View(TimelineAxis, [Option<CssLength>; 2]),
    /// A `scroll-timeline-name` on the element or an ancestor.
    Named(String),
}

fn parse_axis(word: &str) -> Option<TimelineAxis> {
    Some(match word.to_ascii_lowercase().as_str() {
        "block" => TimelineAxis::Block, "inline" => TimelineAxis::Inline,
        "x" => TimelineAxis::X, "y" => TimelineAxis::Y,
        _ => return None,
    })
}

impl AnimationTimeline {
    fn parse_one(value: &str) -> Option<Self> {
        let value = value.trim();
        let lower = value.to_ascii_lowercase();
        if lower == "auto" { return Some(Self::Document); }
        if lower == "none" { return Some(Self::None); }
        if value.starts_with("--") && value.len() > 2 && crate::css::syntax::keyword_token(value).is_some() {
            return Some(Self::Named(value.to_owned()));
        }
        let (function, rest) = lower.split_once('(')?;
        let body = rest.strip_suffix(')')?;
        let words: Vec<&str> = crate::css::syntax::split_component_values(body);
        match function.trim() {
            "scroll" => {
                let (mut scroller, mut axis) = (None, None);
                for word in words {
                    let parsed_scroller = match word {
                        "nearest" => Some(TimelineScroller::Nearest), "root" => Some(TimelineScroller::Root),
                        "self" => Some(TimelineScroller::SelfElement), _ => None,
                    };
                    if let Some(found) = parsed_scroller && scroller.is_none() { scroller = Some(found); }
                    else if let Some(found) = parse_axis(word) && axis.is_none() { axis = Some(found); }
                    else { return None; }
                }
                Some(Self::Scroll(scroller.unwrap_or_default(), axis.unwrap_or_default()))
            }
            "view" => {
                let mut axis = None;
                let mut insets: Vec<Option<CssLength>> = Vec::new();
                for word in words {
                    if let Some(found) = parse_axis(word) && axis.is_none() && insets.is_empty() { axis = Some(found); continue; }
                    if insets.len() == 2 { return None; }
                    if word == "auto" { insets.push(None); continue; }
                    insets.push(Some(crate::css::parse_length_checked(word)?));
                }
                let start = insets.first().cloned().flatten();
                let end = if insets.len() == 2 { insets[1].clone() } else { start.clone() };
                Some(Self::View(axis.unwrap_or_default(), [start, end]))
            }
            _ => None,
        }
    }

    /// A comma-separated `animation-timeline` list.
    pub fn parse_list(value: &str) -> Option<Vec<Self>> {
        crate::css::split_top_level_commas(value).into_iter().map(Self::parse_one).collect()
    }

    pub(crate) fn scroll_driven(&self) -> bool {
        !matches!(self, Self::Document)
    }
}

/// What a timeline gives an animation at a sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TimelineSample {
    /// The document timeline: sample by elapsed time.
    Time,
    /// No effect: `none`, an unknown name or a scroller without overflow.
    Inactive,
    /// Progress through the animation's range: 0 at its start and 1 at its
    /// end, outside [0, 1] beyond them; and whether the end counts as
    /// inside (fills forwards).
    Progress(f32, bool),
}

/// The scroll state a sample read, so a changed offset, scroll range or
/// subject position (after layout) can request another sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TimelineScroll {
    pub(crate) scroller: u32,
    pub(crate) offset: (f32, f32),
    pub(crate) max: (f32, f32),
    pub(crate) subject: u32,
    pub(crate) subject_origin: (f32, f32),
}

/// The scroller id recorded for the document's viewport scroll.
pub(crate) const VIEWPORT_SCROLLER: u32 = u32::MAX;

fn is_scroll_container(node: &WebCore) -> bool {
    let (x, y) = node.used_overflow();
    [x, y].iter().any(|overflow| matches!(overflow, Overflow::Auto | Overflow::Scroll | Overflow::Hidden))
}

/// `element`'s ancestors, root first, ending with the element itself.
fn ancestry<'a>(root: &'a WebCore, index: &HashMap<u32, Vec<u32>>, element: u32) -> Option<Vec<&'a WebCore>> {
    if let Some(path) = index.get(&element) {
        let mut chain = vec![root];
        let mut current = root;
        for &step in path {
            let Some(child) = current.children.get(step as usize) else { break; };
            current = child;
            chain.push(current);
        }
        if current.node_id == element { return Some(chain); }
    }
    fn search<'a>(node: &'a WebCore, element: u32, chain: &mut Vec<&'a WebCore>) -> bool {
        chain.push(node);
        if node.node_id == element { return true; }
        for child in &node.children {
            if search(child, element, chain) { return true; }
        }
        chain.pop();
        false
    }
    let mut chain = Vec::new();
    search(root, element, &mut chain).then_some(chain)
}

/// The document scroll position and viewport size, for root scrollers.
#[derive(Clone, Copy)]
pub(crate) struct ViewportScroll { pub(crate) offset: (f32, f32), pub(crate) size: (f32, f32) }

/// A scroller as a timeline reads it.
struct Scrollport { id: u32, offset: (f32, f32), max: (f32, f32), port: Rect, horizontal_block: bool,
    /// Axes whose scroll origin is the right/bottom edge (offsets run negative).
    reversed: (bool, bool) }

fn scrollport(node: Option<&WebCore>, root: &WebCore, viewport: ViewportScroll) -> Scrollport {
    match node {
        Some(node) if node.node_id != root.node_id => {
            let port = node.layout.padding_rect;
            Scrollport {
                id: node.node_id,
                offset: (node.layout.scroll_left, node.layout.scroll_top),
                max: ((node.layout.scroll_width - port.w).max(0.0), (node.layout.scroll_height - port.h).max(0.0)),
                port,
                horizontal_block: !crate::types::inline_axis_is_horizontal(node.style.text.writing_mode),
                reversed: node.scroll_origin_reversed(),
            }
        }
        _ => {
            let reverse_x = Document::viewport_scrolls_left(root);
            let (width, height) = if reverse_x {
                let bounds = Document::viewport_content_rect(root, viewport.size.0, viewport.size.1);
                (bounds.w, bounds.h)
            } else {
                (root.layout.content_rect.x + root.layout.scroll_width, Document::scroll_height(root))
            };
            Scrollport {
                id: VIEWPORT_SCROLLER,
                offset: viewport.offset,
                max: ((width - viewport.size.0).max(0.0), (height - viewport.size.1).max(0.0)),
                port: Rect::new(0.0, 0.0, viewport.size.0, viewport.size.1),
                horizontal_block: !crate::types::inline_axis_is_horizontal(root.style.text.writing_mode),
                reversed: (reverse_x, false),
            }
        }
    }
}

/// A `<timeline-range-name>` (scroll-animations-1 §3.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimelineRangeName { Cover, Contain, Entry, Exit, EntryCrossing, ExitCrossing }

impl TimelineRangeName {
    fn parse(word: &str) -> Option<Self> {
        Some(match word.to_ascii_lowercase().as_str() {
            "cover" => Self::Cover, "contain" => Self::Contain, "entry" => Self::Entry, "exit" => Self::Exit,
            "entry-crossing" => Self::EntryCrossing, "exit-crossing" => Self::ExitCrossing,
            _ => return None,
        })
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Cover => "cover", Self::Contain => "contain", Self::Entry => "entry", Self::Exit => "exit",
            Self::EntryCrossing => "entry-crossing", Self::ExitCrossing => "exit-crossing",
        }
    }
}

/// One `animation-range-start`/`-end` value; both parts `None` is `normal`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimelineRangeEdge {
    pub name: Option<TimelineRangeName>,
    /// The offset; with a name, `None` is 0% for a start and 100% for an end.
    pub offset: Option<CssLength>,
}

fn parse_length_percentage(word: &str) -> Option<CssLength> {
    crate::css::parse_length_checked(word)
        .filter(|length| !matches!(length, CssLength::Auto | CssLength::None))
}

impl TimelineRangeEdge {
    /// `normal | <length-percentage> | <timeline-range-name> <length-percentage>?`,
    /// consuming words from the front of `words`.
    fn parse_prefix(words: &mut &[&str]) -> Option<Self> {
        let (first, rest) = words.split_first()?;
        if first.eq_ignore_ascii_case("normal") {
            *words = rest;
            return Some(Self::default());
        }
        if let Some(name) = TimelineRangeName::parse(first) {
            *words = rest;
            let offset = words.first().and_then(|word| parse_length_percentage(word));
            if offset.is_some() { *words = &words[1..]; }
            return Some(Self { name: Some(name), offset });
        }
        let offset = parse_length_percentage(first)?;
        *words = rest;
        Some(Self { name: None, offset: Some(offset) })
    }

    fn parse_one(value: &str) -> Option<Self> {
        let words: Vec<&str> = crate::css::syntax::split_component_values(value);
        let mut rest = &words[..];
        let edge = Self::parse_prefix(&mut rest)?;
        rest.is_empty().then_some(edge)
    }

    /// A comma-separated longhand list.
    pub fn parse_list(value: &str) -> Option<Vec<Self>> {
        crate::css::split_top_level_commas(value).into_iter().map(Self::parse_one).collect()
    }

    fn is_default_offset(&self, end: bool) -> bool {
        match &self.offset {
            None => true,
            Some(CssLength::Percent(percent)) => *percent == if end { 100.0 } else { 0.0 },
            Some(CssLength::Zero) => !end,
            _ => false,
        }
    }

    /// The computed value, as Chrome 155 serializes it: a name's default
    /// offset is omitted.
    pub fn serialize(&self, end: bool) -> String {
        let offset = self.offset.as_ref().map(crate::html::serialize_length);
        match (self.name, offset) {
            (None, None) => "normal".to_owned(),
            (None, Some(offset)) => offset,
            (Some(name), _) if self.is_default_offset(end) => name.as_str().to_owned(),
            (Some(name), Some(offset)) => format!("{} {offset}", name.as_str()),
            (Some(name), None) => name.as_str().to_owned(),
        }
    }
}

/// `animation-range: [<'animation-range-start'> <'animation-range-end'>?]#`,
/// as (start, end) lists. An omitted end takes the start's range name at
/// 100%, else `normal`.
pub fn parse_animation_range(value: &str) -> Option<(Vec<TimelineRangeEdge>, Vec<TimelineRangeEdge>)> {
    let (mut starts, mut ends) = (Vec::new(), Vec::new());
    for entry in crate::css::split_top_level_commas(value) {
        let words: Vec<&str> = crate::css::syntax::split_component_values(entry);
        let mut rest = &words[..];
        let start = TimelineRangeEdge::parse_prefix(&mut rest)?;
        let end = if rest.is_empty() {
            TimelineRangeEdge { name: start.name, offset: None }
        } else {
            let end = TimelineRangeEdge::parse_prefix(&mut rest)?;
            if !rest.is_empty() { return None; }
            end
        };
        starts.push(start);
        ends.push(end);
    }
    Some((starts, ends))
}

/// The `animation-range` shorthand's shortest serialization.
pub fn serialize_animation_range(starts: &[TimelineRangeEdge], ends: &[TimelineRangeEdge]) -> String {
    starts.iter().zip(ends).map(|(start, end)| {
        let implied_end = TimelineRangeEdge { name: start.name, offset: None };
        if *end == implied_end || (end.name.is_some() && end.name == start.name && end.is_default_offset(true)) {
            start.serialize(false)
        } else {
            format!("{} {}", start.serialize(false), end.serialize(true))
        }
    }).collect::<Vec<_>>().join(", ")
}

pub fn serialize_range_list(edges: &[TimelineRangeEdge], end: bool) -> String {
    edges.iter().map(|edge| edge.serialize(end)).collect::<Vec<_>>().join(", ")
}

/// One `view-timeline` entry.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewTimelineEntry {
    /// `None` is `none`.
    pub name: Option<String>,
    pub axis: TimelineAxis,
    pub inset: [Option<CssLength>; 2],
}

fn parse_dashed_name(word: &str) -> Option<Option<String>> {
    if word.eq_ignore_ascii_case("none") { return Some(None); }
    (word.starts_with("--") && word.len() > 2 && crate::css::syntax::keyword_token(word).is_some())
        .then(|| Some(word.to_owned()))
}

fn parse_inset(words: &[&str]) -> Option<[Option<CssLength>; 2]> {
    let values: Vec<Option<CssLength>> = words.iter().map(|word|
        if word.eq_ignore_ascii_case("auto") { Some(None) } else { parse_length_percentage(word).map(Some) })
        .collect::<Option<_>>()?;
    match values.as_slice() {
        [start] => Some([start.clone(), start.clone()]),
        [start, end] => Some([start.clone(), end.clone()]),
        _ => None,
    }
}

fn serialize_inset(inset: &[Option<CssLength>; 2]) -> String {
    let one = |value: &Option<CssLength>| value.as_ref().map_or("auto".to_owned(), crate::html::serialize_length);
    if inset[0] == inset[1] { one(&inset[0]) } else { format!("{} {}", one(&inset[0]), one(&inset[1])) }
}

fn axis_str(axis: TimelineAxis) -> &'static str {
    match axis { TimelineAxis::Block => "block", TimelineAxis::Inline => "inline", TimelineAxis::X => "x", TimelineAxis::Y => "y" }
}

/// `view-timeline: [<'view-timeline-name'> [<'view-timeline-axis'> || <'view-timeline-inset'>]?]#`.
pub fn parse_view_timeline(value: &str) -> Option<Vec<ViewTimelineEntry>> {
    crate::css::split_top_level_commas(value).into_iter().map(|entry| {
        let words: Vec<&str> = crate::css::syntax::split_component_values(entry);
        let (first, rest) = words.split_first()?;
        let name = parse_dashed_name(first)?;
        let (mut axis, mut inset_words, mut axis_after_inset) = (None, Vec::new(), false);
        for word in rest {
            if let Some(found) = parse_axis(word) {
                if axis.is_some() || (!inset_words.is_empty() && axis_after_inset) { return None; }
                axis_after_inset = !inset_words.is_empty();
                axis = Some(found);
            } else {
                if axis_after_inset { return None; }
                inset_words.push(*word);
            }
        }
        let inset = if inset_words.is_empty() { [None, None] } else { parse_inset(&inset_words)? };
        Some(ViewTimelineEntry { name, axis: axis.unwrap_or_default(), inset })
    }).collect()
}

pub fn serialize_view_timeline(entries: &[ViewTimelineEntry]) -> String {
    entries.iter().map(|entry| {
        let mut out = entry.name.clone().unwrap_or_else(|| "none".to_owned());
        if entry.axis != TimelineAxis::Block { out.push(' '); out.push_str(axis_str(entry.axis)); }
        if entry.inset != [None, None] { out.push(' '); out.push_str(&serialize_inset(&entry.inset)); }
        out
    }).collect::<Vec<_>>().join(", ")
}

pub fn parse_view_timeline_names(value: &str) -> Option<Vec<Option<String>>> {
    crate::css::split_top_level_commas(value).into_iter().map(|word| parse_dashed_name(word.trim())).collect()
}

pub fn parse_timeline_axes(value: &str) -> Option<Vec<TimelineAxis>> {
    crate::css::split_top_level_commas(value).into_iter().map(|word| parse_axis(word.trim())).collect()
}

pub fn parse_view_timeline_insets(value: &str) -> Option<Vec<[Option<CssLength>; 2]>> {
    crate::css::split_top_level_commas(value).into_iter().map(|entry| {
        let words: Vec<&str> = crate::css::syntax::split_component_values(entry);
        parse_inset(&words)
    }).collect()
}

pub fn serialize_view_timeline_part(entries: &[ViewTimelineEntry], part: &str) -> String {
    entries.iter().map(|entry| match part {
        "name" => entry.name.clone().unwrap_or_else(|| "none".to_owned()),
        "axis" => axis_str(entry.axis).to_owned(),
        _ => serialize_inset(&entry.inset),
    }).collect::<Vec<_>>().join(", ")
}

/// Replace one longhand of a coordinated `view-timeline` list. The name list
/// sets the length; other lists repeat to fill it (css-values-4 §coordinating
/// list-valued properties).
pub fn with_view_timeline_part(entries: &[ViewTimelineEntry], names: Option<Vec<Option<String>>>,
    axes: Option<Vec<TimelineAxis>>, insets: Option<Vec<[Option<CssLength>; 2]>>) -> Vec<ViewTimelineEntry> {
    let names = names.unwrap_or_else(|| entries.iter().map(|entry| entry.name.clone()).collect());
    let axes = axes.unwrap_or_else(|| entries.iter().map(|entry| entry.axis).collect());
    let insets = insets.unwrap_or_else(|| entries.iter().map(|entry| entry.inset.clone()).collect());
    names.into_iter().enumerate().map(|(index, name)| ViewTimelineEntry {
        name,
        axis: if axes.is_empty() { TimelineAxis::Block } else { axes[index % axes.len()] },
        inset: if insets.is_empty() { [None, None] } else { insets[index % insets.len()].clone() },
    }).collect()
}

/// `timeline-scope: none | all | <dashed-ident>#`. `all` is in the current
/// draft though Chrome 155 rejects it.
pub fn timeline_scope_valid(value: &str) -> bool {
    let value = value.trim();
    value.eq_ignore_ascii_case("none") || value.eq_ignore_ascii_case("all")
        || crate::css::split_top_level_commas(value).into_iter()
            .all(|name| matches!(parse_dashed_name(name.trim()), Some(Some(_))))
}

fn scope_includes(node: &WebCore, name: &str) -> bool {
    let Some(scope) = node.style.rare().timeline_scope.as_deref() else { return false; };
    scope.eq_ignore_ascii_case("all")
        || crate::css::split_top_level_commas(scope).into_iter().any(|entry| entry.trim() == name)
}

/// A named timeline's declaration.
enum NamedTimeline<'a> {
    Scroll(&'a WebCore, TimelineAxis),
    View { ancestors: Vec<&'a WebCore>, subject: &'a WebCore, axis: TimelineAxis, inset: [Option<CssLength>; 2] },
}

fn declares<'a>(node: &'a WebCore, ancestors: &[&'a WebCore], name: &str) -> Option<NamedTimeline<'a>> {
    for entry in crate::css::split_top_level_commas(&node.style.scroll_timeline) {
        let mut words = entry.split_ascii_whitespace();
        if words.next() == Some(name) {
            return Some(NamedTimeline::Scroll(node, words.next().and_then(parse_axis).unwrap_or_default()));
        }
    }
    let view = node.style.rare().view_timeline.as_deref()?;
    let entry = parse_view_timeline(view)?.into_iter().find(|entry| entry.name.as_deref() == Some(name))?;
    Some(NamedTimeline::View { ancestors: ancestors.to_vec(), subject: node, axis: entry.axis, inset: entry.inset })
}

/// The declaration a name refers to from the last node of `chain`: the
/// nearest inclusive ancestor declaring it, or one whose `timeline-scope`
/// names it and whose subtree declares it exactly once.
fn find_named<'a>(chain: &[&'a WebCore], name: &str) -> Option<NamedTimeline<'a>> {
    for index in (0..chain.len()).rev() {
        let node = chain[index];
        if let Some(found) = declares(node, &chain[..index], name) { return Some(found); }
        if scope_includes(node, name) {
            fn collect<'a>(node: &'a WebCore, path: &mut Vec<&'a WebCore>, name: &str, found: &mut Vec<NamedTimeline<'a>>) {
                for child in &node.children {
                    if let Some(declaration) = declares(child, path, name) { found.push(declaration); }
                    path.push(child);
                    collect(child, path, name, found);
                    path.pop();
                }
            }
            let mut path = chain[..=index].to_vec();
            let mut found = Vec::new();
            collect(node, &mut path, name, &mut found);
            return if found.len() == 1 { found.pop() } else { None };
        }
    }
    None
}

/// Sample `timeline` over the range [`range.0`, `range.1`] for `element`,
/// recording the scroll state it read.
pub(crate) fn sample_timeline(timeline: &AnimationTimeline, range: (&TimelineRangeEdge, &TimelineRangeEdge),
    root: &WebCore, index: &HashMap<u32, Vec<u32>>, element: u32, viewport: ViewportScroll,
    read: &mut Vec<TimelineScroll>) -> TimelineSample {
    if matches!(timeline, AnimationTimeline::Document) { return TimelineSample::Time; }
    if matches!(timeline, AnimationTimeline::None) { return TimelineSample::Inactive; }
    let Some(resolved) = resolve_timeline(timeline, range, root, index, element, viewport, read) else {
        return TimelineSample::Inactive;
    };
    let ResolvedTimeline { offset, max, start, end, .. } = resolved;
    if end <= start { return TimelineSample::Inactive; }
    let progress = (offset - start) / (end - start);
    // The end is inclusive only at the scroller's own limit (Chrome 155).
    let inclusive = offset >= max - 1e-3 && (progress - 1.0).abs() < 1e-4;
    TimelineSample::Progress(progress, inclusive)
}

/// A scroll or view timeline resolved against the current scroll state: the
/// offset along its axis (from the scroll origin), the scroll range's end,
/// the animation range's start and end offsets, and the source scroller
/// (`VIEWPORT_SCROLLER` for the document).
#[derive(Clone, Copy, Debug)]
struct ResolvedTimeline { offset: f32, max: f32, start: f32, end: f32, source: u32 }

fn resolve_timeline(timeline: &AnimationTimeline, range: (&TimelineRangeEdge, &TimelineRangeEdge),
    root: &WebCore, index: &HashMap<u32, Vec<u32>>, element: u32, viewport: ViewportScroll,
    read: &mut Vec<TimelineScroll>) -> Option<ResolvedTimeline> {
    let chain = ancestry(root, index, element)?;
    let element_node = *chain.last().unwrap();
    fn nearest<'a>(ancestors: &[&'a WebCore], root: &WebCore) -> Option<&'a WebCore> {
        ancestors.iter().rev().copied().find(|node| is_scroll_container(node)).filter(|node| node.node_id != root.node_id)
    }
    // (scrollport, axis, view subject and inset)
    let (port, axis, view) = match timeline {
        AnimationTimeline::Scroll(TimelineScroller::SelfElement, axis) => (scrollport(Some(element_node), root, viewport), *axis, None),
        AnimationTimeline::Scroll(TimelineScroller::Root, axis) => (scrollport(None, root, viewport), *axis, None),
        AnimationTimeline::Scroll(TimelineScroller::Nearest, axis) =>
            (scrollport(nearest(&chain[..chain.len() - 1], root), root, viewport), *axis, None),
        AnimationTimeline::View(axis, inset) =>
            (scrollport(nearest(&chain[..chain.len() - 1], root), root, viewport), *axis, Some((element_node, inset.clone()))),
        AnimationTimeline::Named(name) => match find_named(&chain, name) {
            Some(NamedTimeline::Scroll(owner, axis)) => (scrollport(Some(owner), root, viewport), axis, None),
            Some(NamedTimeline::View { ancestors, subject, axis, inset }) =>
                (scrollport(nearest(&ancestors, root), root, viewport), axis, Some((subject, inset))),
            None => return None,
        },
        AnimationTimeline::Document | AnimationTimeline::None => return None,
    };
    let subject = view.as_ref().map_or(element_node, |(subject, _)| *subject);
    let origin = subject.layout.border_rect;
    read.push(TimelineScroll { scroller: port.id, offset: port.offset, max: port.max,
        subject: subject.node_id, subject_origin: (origin.x, origin.y) });
    let horizontal = match axis {
        TimelineAxis::X => true, TimelineAxis::Y => false,
        TimelineAxis::Block => port.horizontal_block, TimelineAxis::Inline => !port.horizontal_block,
    };
    let (offset, max) = if horizontal { (port.offset.0, port.max.0) } else { (port.offset.1, port.max.1) };
    // scroll-animations-1 §2.1: progress runs from the scroll origin, so a
    // reversed axis (rtl, vertical-rl) counts the negative offset's
    // magnitude. View timelines mirror the subject inside the port too, so
    // `cover` starts when the subject's start (right) edge meets the
    // port's end (left) edge. Chrome 155 mirrors without the subject's
    // size, starting one subject-size late; the spec is followed.
    let reversed = if horizontal { port.reversed.0 } else { port.reversed.1 };
    let offset = if reversed { 0.0 - offset } else { offset };
    // A scroller without scrollable overflow is an inactive timeline.
    if max <= 0.0 { return None; }
    // Each named range as [start, end] scroll offsets.
    let named: Box<dyn Fn(TimelineRangeName) -> (f32, f32)> = match view {
        None => Box::new(move |_| (0.0, max)),
        Some((subject, inset)) => {
            let rect = subject.layout.border_rect;
            let (subject_start, subject_size, port_start, port_size) = if horizontal {
                (rect.x, rect.w, port.port.x, port.port.w)
            } else {
                (rect.y, rect.h, port.port.y, port.port.h)
            };
            let resolve = |length: &Option<CssLength>| length.as_ref().map_or(0.0, |length| length.resolve(16.0, port_size, 16.0));
            let (start_inset, port_end) = (resolve(&inset[0]), port_size - resolve(&inset[1]));
            let position = if reversed { port_size - (subject_start - port_start + subject_size) }
                else { subject_start - port_start };
            let cover = (position - port_end, position + subject_size - start_inset);
            let contain_a = position + subject_size - port_end;
            let contain_b = position - start_inset;
            let contain = (contain_a.min(contain_b), contain_a.max(contain_b));
            Box::new(move |name| match name {
                TimelineRangeName::Cover => cover,
                TimelineRangeName::Contain => contain,
                TimelineRangeName::Entry => (cover.0, contain.0),
                TimelineRangeName::Exit => (contain.1, cover.1),
                TimelineRangeName::EntryCrossing => (position - port_end, position + subject_size - port_end),
                TimelineRangeName::ExitCrossing => (position - start_inset, position + subject_size - start_inset),
            })
        }
    };
    let edge = |edge: &TimelineRangeEdge, end: bool| -> f32 {
        let (low, high) = named(edge.name.unwrap_or(TimelineRangeName::Cover));
        match (&edge.name, &edge.offset) {
            (None, None) => if end { high } else { low },
            (_, None) => if end { high } else { low },
            (_, Some(offset)) => low + offset.resolve(16.0, high - low, 16.0),
        }
    };
    let (start, end) = (edge(range.0, false), edge(range.1, true));
    Some(ResolvedTimeline { offset, max, start, end, source: port.id })
}

/// scroll-animations-1 §2.2 `ScrollTimeline` for hosts: a timeline over a
/// scroller's progress along one axis. `source: None` is a null source
/// (inactive); the document's scrolling element is the viewport.
#[derive(Clone, Debug, PartialEq)]
pub struct ScrollTimeline {
    pub source: Option<u32>,
    pub axis: TimelineAxis,
}

/// scroll-animations-1 §3.3 `ViewTimeline` for hosts: progress of `subject`
/// through its nearest ancestor scroller's `cover` range.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewTimeline {
    pub subject: u32,
    pub axis: TimelineAxis,
    /// `inset` start/end; `None` is `auto` (0).
    pub inset: [Option<CssLength>; 2],
}

impl ScrollTimeline {
    /// `new ScrollTimeline()`: the document's scrolling element, block axis.
    pub fn new(doc: &Document) -> Self {
        Self { source: Some(doc.root.node_id), axis: TimelineAxis::Block }
    }

    /// `currentTime` as a percentage of the scroll range, or `None` (null)
    /// for an inactive timeline: no source, a source that is not a scroll
    /// container, or one without scrollable overflow.
    pub fn current_time(&self, doc: &Document) -> Option<f32> {
        let source = self.source?;
        let viewport_owner = source == doc.root.node_id || doc.cssom_viewport_scroll_owner(source)
            || Document::viewport_overflow_body(&doc.root) == Some(source);
        let scroller = if viewport_owner { TimelineScroller::Root } else {
            if !doc.find_webcore(source).is_some_and(is_scroll_container) { return None; }
            TimelineScroller::SelfElement
        };
        let normal = TimelineRangeEdge::default();
        let resolved = resolve_timeline(&AnimationTimeline::Scroll(scroller, self.axis), (&normal, &normal),
            &doc.root, &doc.node_index, if viewport_owner { doc.root.node_id } else { source },
            doc_viewport(doc), &mut Vec::new())?;
        (resolved.end > resolved.start)
            .then(|| (resolved.offset - resolved.start) / (resolved.end - resolved.start) * 100.0)
    }
}

impl ViewTimeline {
    pub fn new(subject: u32) -> Self {
        Self { subject, axis: TimelineAxis::Block, inset: [None, None] }
    }

    fn resolve(&self, doc: &Document) -> Option<ResolvedTimeline> {
        let normal = TimelineRangeEdge::default();
        resolve_timeline(&AnimationTimeline::View(self.axis, self.inset.clone()), (&normal, &normal),
            &doc.root, &doc.node_index, self.subject, doc_viewport(doc), &mut Vec::new())
    }

    /// `source`: the subject's nearest ancestor scroll container, or the
    /// document's scrolling element for the viewport, whether or not the
    /// timeline is active; `None` only for a subject not in the box tree.
    pub fn source(&self, doc: &Document) -> Option<u32> {
        let chain = ancestry(&doc.root, &doc.node_index, self.subject)?;
        let scroller = chain[..chain.len() - 1].iter().rev()
            .find(|node| is_scroll_container(node) && node.node_id != doc.root.node_id);
        Some(scroller.map_or(doc.root.node_id, |node| node.node_id))
    }

    /// `currentTime` as a percentage of the `cover` range (below 0 before
    /// it, above 100 after it), or `None` when inactive.
    pub fn current_time(&self, doc: &Document) -> Option<f32> {
        let resolved = self.resolve(doc)?;
        (resolved.end > resolved.start)
            .then(|| (resolved.offset - resolved.start) / (resolved.end - resolved.start) * 100.0)
    }

    /// `startOffset` and `endOffset`: the `cover` range's scroll offsets in
    /// px, measured from the scroll origin.
    pub fn offsets(&self, doc: &Document) -> Option<(f32, f32)> {
        self.resolve(doc).map(|resolved| (resolved.start, resolved.end))
    }
}

fn doc_viewport(doc: &Document) -> ViewportScroll {
    ViewportScroll { offset: (doc.scroll_x, doc.scroll_y), size: (doc.viewport_w, doc.viewport_h) }
}

/// Whether a scroll offset read by the last animation sample has changed.
pub(crate) fn timeline_scrolls_changed(doc: &Document) -> bool {
    let viewport = ViewportScroll { offset: (doc.scroll_x, doc.scroll_y), size: (doc.viewport_w, doc.viewport_h) };
    doc.timeline_scrolls.iter().any(|read| {
        let node = if read.scroller == VIEWPORT_SCROLLER { None } else {
            match doc.find_webcore(read.scroller) { Some(node) => Some(node), None => return false }
        };
        let port = scrollport(node, &doc.root, viewport);
        let subject_moved = doc.find_webcore(read.subject).is_some_and(|subject|
            (subject.layout.border_rect.x, subject.layout.border_rect.y) != read.subject_origin);
        port.offset != read.offset || port.max != read.max || subject_moved
    })
}

/// `scroll-timeline: none | [<dashed-ident> <axis>?]#`.
pub(crate) fn scroll_timeline_valid(value: &str) -> bool {
    if value.trim().eq_ignore_ascii_case("none") { return true; }
    crate::css::split_top_level_commas(value).into_iter().all(|entry| {
        let words: Vec<&str> = entry.split_ascii_whitespace().collect();
        match words.as_slice() {
            [name] => name.starts_with("--") && name.len() > 2,
            [name, axis] => name.starts_with("--") && name.len() > 2 && parse_axis(axis).is_some(),
            _ => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animation_timeline_grammar() {
        assert_eq!(AnimationTimeline::parse_list("auto, none, --a"),
            Some(vec![AnimationTimeline::Document, AnimationTimeline::None, AnimationTimeline::Named("--a".into())]));
        assert_eq!(AnimationTimeline::parse_list("scroll(x root)"),
            Some(vec![AnimationTimeline::Scroll(TimelineScroller::Root, TimelineAxis::X)]));
        assert_eq!(AnimationTimeline::parse_list("view(inline 10px)"),
            Some(vec![AnimationTimeline::View(TimelineAxis::Inline, [Some(CssLength::Px(10.0)), Some(CssLength::Px(10.0))])]));
        for invalid in ["scroll(x y)", "scroll(foo)", "view(1px 2px 3px)", "bogus"] {
            assert_eq!(AnimationTimeline::parse_list(invalid), None, "{invalid}");
        }
    }

    /// Insets and range offsets are `<length-percentage>`s: a math function
    /// with inner spaces is one component value, not several words.
    #[test]
    fn timeline_grammar_accepts_math_functions() {
        let Some(list) = AnimationTimeline::parse_list("view(block calc(110px - 0px) 0)") else {
            panic!("view() with a calc() inset must parse");
        };
        let [AnimationTimeline::View(TimelineAxis::Block, [Some(start), Some(_)])] = list.as_slice() else {
            panic!("{list:?}");
        };
        assert!(!matches!(start, CssLength::Auto | CssLength::None), "{start:?}");
        assert!(AnimationTimeline::parse_list("view(calc(1px + 1px) auto)").is_some());
        assert_eq!(AnimationTimeline::parse_list("view(calc(1px + 1px) 2px 3px)"), None);

        let insets = parse_view_timeline_insets("calc(5px + 5px), auto max(0%, calc(100% - 120px))")
            .expect("view-timeline-inset with math functions");
        assert_eq!(insets.len(), 2);
        assert!(insets[0][0].is_some() && insets[1][0].is_none() && insets[1][1].is_some());
        let entries = parse_view_timeline("--vi block calc(5px + 5px)").expect("view-timeline with calc inset");
        assert_eq!(entries[0].axis, TimelineAxis::Block);
        assert!(entries[0].inset[0].is_some());

        let (starts, ends) = parse_animation_range(
            "cover 0 cover 160px, exit max(0%,calc(100% - 120px)) exit 100%")
            .expect("animation-range with max()/calc() offsets");
        assert_eq!((starts.len(), ends.len()), (2, 2));
        assert_eq!(starts[1].name, Some(TimelineRangeName::Exit));
        assert!(starts[1].offset.is_some());
        assert!(TimelineRangeEdge::parse_list("entry calc(10% + 5px)").is_some());
    }
}
