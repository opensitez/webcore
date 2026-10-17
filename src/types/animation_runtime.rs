//! Driving CSS animations and transitions over time.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::events::DomEvent;
use crate::dom::*;
use crate::html::*;
use crate::layout::LayoutEngine;
use std::collections::{HashMap, HashSet};

const UNDERLYING_CACHE_ENTRIES: usize = 64;
const UNDERLYING_CACHE_BYTES: usize = 256 * 1024;

#[cfg(test)]
#[path = "../tests/test_fill_stroke_keyframe_endpoints.rs"]
mod fill_stroke_keyframe_endpoint_tests;

#[path = "animation_color.rs"]
mod sampled_color;

struct AnimationUnderlyingEntry {
    style: std::sync::Weak<ComputedStyle>,
    keyframes: std::sync::Weak<Vec<KeyframeStop>>,
    properties: HashMap<String, String>,
    prepared_keyframes: Option<std::sync::Arc<Vec<KeyframeStop>>>,
    bytes: usize,
}

/// Pass-independent specified-value serialization, not resolved animation samples.
/// Weak owners make COW edits miss without retaining old style/keyframe payloads.
#[derive(Default)]
pub(crate) struct AnimationUnderlyingCache {
    entries: HashMap<(usize, usize), AnimationUnderlyingEntry>,
    fifo: std::collections::VecDeque<(usize, usize)>,
    bytes: usize,
    #[cfg(test)]
    serialized_properties: usize,
    #[cfg(test)]
    identity_validations: usize,
}

impl AnimationUnderlyingCache {
    #[cfg(test)]
    fn underlying<'a>(
        &'a mut self,
        style: &std::sync::Arc<ComputedStyle>,
        keyframes: &std::sync::Arc<Vec<KeyframeStop>>,
        preceding_effects: Option<&Vec<(String, String)>>,
    ) -> std::borrow::Cow<'a, HashMap<String, String>> {
        self.sample(style, keyframes, preceding_effects).0
    }

    fn sample<'a>(
        &'a mut self,
        style: &std::sync::Arc<ComputedStyle>,
        keyframes: &std::sync::Arc<Vec<KeyframeStop>>,
        preceding_effects: Option<&Vec<(String, String)>>,
    ) -> (std::borrow::Cow<'a, HashMap<String, String>>, Option<std::sync::Arc<Vec<KeyframeStop>>>) {
        // Addresses select a candidate only; live retained owners authenticate every hit.
        let key = (std::sync::Arc::as_ptr(style) as usize, std::sync::Arc::as_ptr(keyframes) as usize);
        let hit = self.entries.get(&key).is_some_and(|entry| {
            #[cfg(test)]
            {
                self.identity_validations += 1;
            }
            entry.style.upgrade().is_some_and(|owner| std::sync::Arc::ptr_eq(&owner, style))
                && entry.keyframes.upgrade().is_some_and(|owner| {
                    std::sync::Arc::ptr_eq(&owner, keyframes)
                })
        });
        let (base, prepared_keyframes) = if hit {
            let entry = self.entries.get(&key).unwrap();
            (std::borrow::Cow::Borrowed(&entry.properties), entry.prepared_keyframes.clone())
        } else {
            if let Some(rejected) = self.entries.remove(&key) {
                self.bytes -= rejected.bytes;
            }
            self.entries.retain(|_, entry| {
                let live = entry.style.strong_count() != 0 && entry.keyframes.strong_count() != 0;
                if !live {
                    self.bytes -= entry.bytes;
                }
                live
            });
            self.fifo.retain(|key| self.entries.contains_key(key));
            let prepared_keyframes = crate::css::keyframes::prepare_text_stroke_keyframes(keyframes, style)
                .map(std::sync::Arc::new);
            let source = prepared_keyframes.as_deref().unwrap_or(keyframes);
            let properties = extract_keyframe_style_for(style, |property| {
                source.iter().any(|stop| {
                    stop.properties.iter().any(|(name, _)| name == property)
                })
            });
            #[cfg(test)]
            {
                self.serialized_properties += properties.len();
            }
            let bytes = properties.iter().fold(
                std::mem::size_of::<AnimationUnderlyingEntry>()
                    + properties.capacity() * std::mem::size_of::<(String, String)>(),
                |total, (key, value)| total.saturating_add(key.capacity()).saturating_add(value.capacity()),
            ).saturating_add(prepared_keyframes.as_ref().map_or(0, |stops| {
                stops.iter().fold(std::mem::size_of::<Vec<KeyframeStop>>()
                    + stops.capacity() * std::mem::size_of::<KeyframeStop>(), |bytes, stop| {
                    stop.properties.iter().fold(bytes.saturating_add(stop.properties.capacity()
                        * std::mem::size_of::<(String, String)>()), |bytes, (name, value)| {
                        bytes.saturating_add(name.capacity()).saturating_add(value.capacity())
                    })
                })
            }));
            if bytes > UNDERLYING_CACHE_BYTES {
                (std::borrow::Cow::Owned(properties), prepared_keyframes)
            } else {
                while self.entries.len() >= UNDERLYING_CACHE_ENTRIES
                    || self.bytes + bytes > UNDERLYING_CACHE_BYTES
                {
                    let oldest = self.fifo.pop_front().unwrap();
                    self.bytes -= self.entries.remove(&oldest).unwrap().bytes;
                }
                self.bytes += bytes;
                self.entries.insert(key, AnimationUnderlyingEntry {
                    style: std::sync::Arc::downgrade(style),
                    keyframes: std::sync::Arc::downgrade(keyframes),
                    properties,
                    prepared_keyframes,
                    bytes,
                });
                self.fifo.push_back(key);
                let entry = self.entries.get(&key).unwrap();
                (std::borrow::Cow::Borrowed(&entry.properties), entry.prepared_keyframes.clone())
            }
        };
        let underlying = if let Some(effects) = preceding_effects.filter(|effects| !effects.is_empty()) {
            let mut properties = base.into_owned();
            properties.extend(effects.iter().cloned());
            std::borrow::Cow::Owned(properties)
        } else {
            base
        };
        (underlying, prepared_keyframes)
    }
}

#[cfg(test)]
mod animation_underlying_cache_tests {
    use super::*;
    use std::borrow::Cow;
    use std::sync::Arc;

    fn stops(properties: &[&str]) -> Arc<Vec<KeyframeStop>> {
        Arc::new(vec![KeyframeStop {
            offset: 1.0,
            properties: properties.iter().map(|name| (name.to_string(), "0".into())).collect(),
            timing_fn: None,
        }])
    }

    fn canonical(style: &ComputedStyle, frames: &[KeyframeStop]) -> HashMap<String, String> {
        extract_keyframe_style_for(style, |name| {
            frames.iter().any(|stop| stop.properties.iter().any(|(property, _)| property == name))
        })
    }

    #[test]
    fn animation_underlying_cache_borrows_repeated_base_and_applies_ordered_effects_fresh() {
        let style = Arc::new(ComputedStyle::default());
        let frames = stops(&["opacity", "transform", "color", "width"]);
        let expected = canonical(&style, &frames);
        assert_eq!(expected.len(), 4);
        let mut cache = AnimationUnderlyingCache::default();
        let mut uncached_serializations = 0;
        for _ in 0..240 {
            let actual = cache.underlying(&style, &frames, None);
            assert!(matches!(actual, Cow::Borrowed(_)));
            assert_eq!(*actual, expected);
            let cold = canonical(&style, &frames);
            uncached_serializations += cold.len();
            assert_eq!(*actual, cold);
        }
        assert_eq!(cache.serialized_properties, 4);
        assert_eq!(uncached_serializations, 960);
        for opacity in ["0.1", "0.9"] {
            let effects = vec![
                ("opacity".into(), "0.5".into()),
                ("unrelated-property".into(), "retained".into()),
                ("opacity".into(), opacity.into()),
            ];
            let mut expected = expected.clone();
            expected.extend(effects.iter().cloned());
            let actual = cache.underlying(&style, &frames, Some(&effects));
            assert!(matches!(actual, Cow::Owned(_)));
            assert_eq!(*actual, expected);
        }
        assert!(matches!(cache.underlying(&style, &frames, Some(&Vec::new())), Cow::Borrowed(_)));
        assert_eq!(cache.serialized_properties, 4);
    }

    #[test]
    fn animation_underlying_cache_exact_live_owners_reject_same_count_cow_changes() {
        let mut style = Arc::new(ComputedStyle::default());
        let mut frames = stops(&["opacity", "width"]);
        let mut cache = AnimationUnderlyingCache::default();
        assert_eq!(*cache.underlying(&style, &frames, None), canonical(&style, &frames));
        let old_style = style.clone();
        let old_frames = frames.clone();
        apply_property(Arc::make_mut(&mut style), "opacity", ".25");
        assert_eq!(*cache.underlying(&style, &frames, None), canonical(&style, &frames));
        assert_eq!(cache.serialized_properties, 4);
        Arc::make_mut(&mut frames)[0].properties[1].0 = "color".into();
        assert_eq!(*cache.underlying(&style, &frames, None), canonical(&style, &frames));
        assert_eq!(cache.serialized_properties, 6);
        assert_eq!(*cache.underlying(&old_style, &old_frames, None), canonical(&old_style, &old_frames));
        assert_eq!(cache.serialized_properties, 6);
        let equal_distinct = Arc::new((*style).clone());
        assert_eq!(*cache.underlying(&equal_distinct, &frames, None), canonical(&equal_distinct, &frames));
        assert_eq!(cache.serialized_properties, 8);
        drop(old_style);
        drop(old_frames);
        drop(equal_distinct);
        // With no other strong owner, make_mut may dissociate the weak proof instead of cloning.
        apply_property(Arc::make_mut(&mut style), "opacity", ".75");
        Arc::make_mut(&mut frames)[0].properties[0].0 = "width".into();
        assert_eq!(*cache.underlying(&style, &frames, None), canonical(&style, &frames));
        assert_eq!(cache.serialized_properties, 10);
        assert_eq!(cache.entries.len(), 1);
    }

    #[test]
    fn animation_underlying_cache_warm_owner_lookup_validates_one_candidate_per_sample() {
        let frames = stops(&["opacity", "transform", "color", "width"]);
        let styles: Vec<_> = (0..UNDERLYING_CACHE_ENTRIES)
            .map(|_| Arc::new(ComputedStyle::default())).collect();
        let mut cache = AnimationUnderlyingCache::default();
        for style in &styles {
            assert_eq!(*cache.underlying(style, &frames, None), canonical(style, &frames));
        }
        assert_eq!(cache.serialized_properties, UNDERLYING_CACHE_ENTRIES * 4);
        assert_eq!(cache.identity_validations, 0);
        for _ in 0..240 {
            for style in &styles {
                assert!(matches!(cache.underlying(style, &frames, None), Cow::Borrowed(_)));
            }
        }
        assert_eq!(cache.identity_validations, 240 * UNDERLYING_CACHE_ENTRIES);
        assert_eq!(cache.serialized_properties, UNDERLYING_CACHE_ENTRIES * 4);
    }

    #[test]
    fn animation_underlying_cache_rejected_live_candidate_repairs_fifo_and_byte_ledger() {
        let style = Arc::new(ComputedStyle::default());
        let other = Arc::new(ComputedStyle::default());
        let frames = stops(&["opacity"]);
        let mut cache = AnimationUnderlyingCache::default();
        cache.underlying(&style, &frames, None);
        let key = (Arc::as_ptr(&style) as usize, Arc::as_ptr(&frames) as usize);
        // A deliberately forged address candidate must not authenticate another live owner.
        cache.entries.get_mut(&key).unwrap().style = Arc::downgrade(&other);
        assert_eq!(*cache.underlying(&style, &frames, None), canonical(&style, &frames));
        assert_eq!(cache.serialized_properties, 2);
        assert_eq!(cache.entries.len(), 1);
        assert_eq!(cache.fifo.len(), 1);
        assert_eq!(cache.bytes, cache.entries.values().map(|entry| entry.bytes).sum::<usize>());
    }

    #[test]
    fn animation_underlying_cache_bounds_bytes_entries_and_drops_payload_owners() {
        let frames = stops(&["opacity"]);
        let mut cache = AnimationUnderlyingCache::default();
        let styles: Vec<_> = (0..UNDERLYING_CACHE_ENTRIES + 10)
            .map(|_| Arc::new(ComputedStyle::default())).collect();
        for style in &styles {
            assert_eq!(*cache.underlying(style, &frames, None), canonical(style, &frames));
            assert!(cache.entries.len() <= UNDERLYING_CACHE_ENTRIES);
            assert!(cache.bytes <= UNDERLYING_CACHE_BYTES);
        }
        assert_eq!(cache.entries.len(), UNDERLYING_CACHE_ENTRIES);
        assert_eq!(cache.bytes, cache.entries.values().map(|entry| entry.bytes).sum::<usize>());
        let weak_style = Arc::downgrade(styles.last().unwrap());
        let weak_frames = Arc::downgrade(&frames);
        assert_eq!(Arc::strong_count(&frames), 1);
        assert!(styles.iter().all(|style| Arc::strong_count(style) == 1));
        drop(styles);
        drop(frames);
        assert!(weak_style.upgrade().is_none());
        assert!(weak_frames.upgrade().is_none());
        let mut style = ComputedStyle::default();
        style.rare_mut().filter = "blur(1px) ".repeat(UNDERLYING_CACHE_BYTES / 9 + 1);
        let style = Arc::new(style);
        let frames = stops(&["filter"]);
        let expected = canonical(&style, &frames);
        assert!(expected["filter"].len() > UNDERLYING_CACHE_BYTES);
        let actual = cache.underlying(&style, &frames, None);
        assert!(matches!(actual, Cow::Owned(_)));
        assert_eq!(*actual, expected);
        assert!(cache.entries.is_empty());
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn animation_underlying_cache_serialized_byte_budget_evicts_fifo_not_live_owners() {
        let frames = stops(&["filter"]);
        let styles: Vec<_> = (0..4).map(|index| {
            let mut style = ComputedStyle::default();
            style.rare_mut().filter = format!("{index}{}", "x".repeat(UNDERLYING_CACHE_BYTES / 3));
            Arc::new(style)
        }).collect();
        let mut cache = AnimationUnderlyingCache::default();
        for style in &styles {
            assert_eq!(*cache.underlying(style, &frames, None), canonical(style, &frames));
            assert!(cache.bytes <= UNDERLYING_CACHE_BYTES);
        }
        assert_eq!(cache.entries.len(), 2);
        assert_eq!(cache.fifo.len(), 2);
        let serialized = cache.serialized_properties;
        assert_eq!(*cache.underlying(&styles[3], &frames, None), canonical(&styles[3], &frames));
        assert_eq!(cache.serialized_properties, serialized);
        assert_eq!(*cache.underlying(&styles[0], &frames, None), canonical(&styles[0], &frames));
        assert_eq!(cache.serialized_properties, serialized + 1);
        assert!(styles.iter().all(|style| Arc::strong_count(style) == 1));
        assert_eq!(cache.bytes, cache.entries.values().map(|entry| entry.bytes).sum::<usize>());
    }
}

fn animation_active_duration(anim: &ParsedAnimation) -> f32 {
    if anim.duration_ms <= 0.0 {
        0.0
    } else {
        anim.duration_ms * anim.iteration_count
    }
}

fn animation_event(
    event_type: &str,
    state: &AnimState,
    elapsed_ms: f32,
) -> crate::dom::events::DomEvent {
    let mut event = crate::dom::events::DomEvent::new(event_type, state.element_id);
    event.animation_name = state.animation.name.clone();
    event.elapsed_time = f64::from(elapsed_ms.max(0.0)) / 1000.0;
    event
}

fn sample_animation_events(state: &mut AnimState, delayed_ms: f32, events: &mut Vec<DomEvent>) {
    use AnimationPhase::*;
    let duration = animation_active_duration(&state.animation);
    let phase = if delayed_ms < 0.0 {
        Before
    } else if delayed_ms >= duration {
        After
    } else {
        Active
    };
    let interval_start = (-state.animation.delay_ms).clamp(0.0, duration);
    let iteration = if state.animation.duration_ms > 0.0 {
        (delayed_ms.max(0.0) / state.animation.duration_ms).floor() as u32
    } else {
        0
    };
    // CSS Animations 2 compares consecutive sampled phases, not every missed
    // timeline boundary. Compound phase changes dispatch adjacent event pairs.
    match (state.phase, phase) {
        (Before, Active) => events.push(animation_event("animationstart", state, interval_start)),
        (Before, After) => {
            events.push(animation_event("animationstart", state, interval_start));
            events.push(animation_event("animationend", state, duration));
        }
        (Active, Before) => events.push(animation_event("animationend", state, interval_start)),
        (Active, After) => events.push(animation_event("animationend", state, duration)),
        (After, Active) => events.push(animation_event("animationstart", state, duration)),
        (After, Before) => {
            events.push(animation_event("animationstart", state, duration));
            events.push(animation_event("animationend", state, interval_start));
        }
        (Active, Active) if iteration != state.last_iteration_event => {
            let boundary = if state.last_iteration_event > iteration {
                iteration.saturating_add(1)
            } else {
                iteration
            };
            events.push(animation_event(
                "animationiteration",
                state,
                boundary as f32 * state.animation.duration_ms,
            ));
        }
        _ => {}
    }
    state.phase = phase;
    state.last_iteration_event = iteration;
    state.start_event_fired = phase != Before;
    state.end_event_fired = phase == After;
}

fn transition_event(
    event_type: &str,
    target: u32,
    state: &TransitionState,
    elapsed_ms: f32,
) -> crate::dom::events::DomEvent {
    let mut event = crate::dom::events::DomEvent::new(event_type, target);
    event.property_name = state.property.clone();
    event.elapsed_time = f64::from(elapsed_ms.max(0.0)) / 1000.0;
    event
}

fn transition_cancel_event(
    target: u32,
    state: &TransitionState,
    now: std::time::Instant,
) -> crate::dom::events::DomEvent {
    let elapsed_ms = now
        .saturating_duration_since(state.start_time)
        .as_secs_f32()
        * 1000.0;
    transition_event(
        "transitioncancel",
        target,
        state,
        (elapsed_ms - state.delay_ms).clamp(0.0, state.duration_ms.max(0.0)),
    )
}

fn find_node_by_id<'a>(node: &'a WebCore, id: u32) -> Option<&'a WebCore> {
    #[cfg(test)]
    KEYFRAME_TREE_VISITS.with(|count| count.set(count.get() + 1));
    if node.node_id == id {
        return Some(node);
    }
    for child in &node.children {
        if let Some(found) = find_node_by_id(child, id) {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
thread_local! {
    static KEYFRAME_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static LEGACY_KEYFRAME_LOOKUPS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static KEYFRAME_TREE_VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn keyframe_sample_node(root: &WebCore, id: u32) -> Option<&WebCore> {
    #[cfg(test)]
    KEYFRAME_LOOKUPS.with(|count| count.set(count.get() + 1));
    find_node_by_id(root, id)
}

fn indexed_keyframe_sample_node<'a>(
    root: &'a WebCore,
    index: &HashMap<u32, Vec<u32>>,
    id: u32,
) -> Option<&'a WebCore> {
    #[cfg(test)]
    if LEGACY_KEYFRAME_LOOKUPS.with(std::cell::Cell::get) {
        return keyframe_sample_node(root, id);
    }
    #[cfg(test)]
    KEYFRAME_LOOKUPS.with(|count| count.set(count.get() + 1));
    Document::indexed_box_by_id(root, index, id).or_else(|| find_node_by_id(root, id))
}

#[inline]
fn keyframe_node_for_phase<'a>(
    node: Option<&'a WebCore>, _root: &'a WebCore, _id: u32,
) -> Option<&'a WebCore> {
    #[cfg(test)]
    if LEGACY_KEYFRAME_LOOKUPS.with(std::cell::Cell::get) {
        return keyframe_sample_node(_root, _id);
    }
    node
}

fn transform_sample_context(
    root: &WebCore,
    index: &HashMap<u32, Vec<u32>>,
    id: u32,
    viewport_w: f32,
    viewport_h: f32,
) -> TransformSampleContext {
    let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
    let root_font_px = root.style.font_size_px(initial, initial);
    Document::indexed_box_by_id(root, index, id).or_else(|| find_node_by_id(root, id))
        .map(|node| node_transform_sample_context(node, root_font_px, viewport_w, viewport_h))
        .unwrap_or_default()
}

fn node_transform_sample_context(
    node: &WebCore,
    root_font_px: f32,
    viewport_w: f32,
    viewport_h: f32,
) -> TransformSampleContext {
    TransformSampleContext {
        current_color: Some(node.style.color),
        reference_w: node.layout.border_rect.w,
        reference_h: node.layout.border_rect.h,
        viewport_axes: ViewportAxes::from(node.style.writing_mode),
        lengths: TransformCtx {
            font_px: node.style.font_size_px(root_font_px, root_font_px),
            root_font_px,
            viewport_w,
            viewport_h,
        },
    }
}

fn transition_target_sample(node: &WebCore, root_font_px: f32, viewport_w: f32,
    viewport_h: f32) -> (HashMap<String, String>, TransformSampleContext)
{
    let context = node_transform_sample_context(node, root_font_px, viewport_w, viewport_h);
    let mut values = extract_transitionable(node);
    for property in ["transform-origin", "perspective-origin"] {
        if let Some(value) = values.get_mut(property)
            && let Some(computed) = computed_origin_sample(property, value, &context)
        {
            *value = computed;
        }
    }
    (values, context)
}

pub(crate) fn transition_target_matches_history(node: &WebCore, candidate: &Document,
    history: &Document, history_id: u32) -> bool
{
    history.prev_styles.get(&history_id).is_some_and(|previous| {
        let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
        let root_font_px = candidate.root.style.font_size_px(initial, initial);
        let (values, _) = transition_target_sample(node, root_font_px,
            candidate.viewport_w, candidate.viewport_h);
        &values == previous
    })
}

fn node_frame_sample_context(node: &WebCore, root_font_px: f32, viewport_w: f32,
    viewport_h: f32, colors: &HashMap<u32, Color>) -> TransformSampleContext
{
    let mut context = node_transform_sample_context(node, root_font_px, viewport_w, viewport_h);
    if let Some(color) = colors.get(&node.node_id) { context.current_color = Some(*color); }
    context
}

fn transition_value_at_progress(
    tr: &TransitionState,
    progress: f32,
    context: &TransformSampleContext,
) -> String {
    let eased = apply_easing(&tr.timing_fn, progress);
    if tr.allow_discrete && is_discrete_transition_property(&tr.property) {
        discrete_transition_value(&tr.property, &tr.from_value, &tr.to_value, eased)
    } else {
        interpolate_property_value_with_context(
            &tr.property,
            &tr.from_value,
            &tr.to_value,
            eased,
            context,
        )
    }
}

fn transition_value_at_time(
    tr: &TransitionState,
    now: std::time::Instant,
    context: &TransformSampleContext,
) -> String {
    let elapsed_ms = now.duration_since(tr.start_time).as_secs_f32() * 1000.0;
    let delayed_ms = elapsed_ms - tr.delay_ms;
    if delayed_ms < 0.0 {
        tr.from_value.clone()
    } else if tr.duration_ms <= 0.0 || delayed_ms >= tr.duration_ms {
        tr.to_value.clone()
    } else {
        transition_value_at_progress(tr, delayed_ms / tr.duration_ms, context)
    }
}

fn keyframes_with_synthesized_endpoints(
    stops: &[KeyframeStop],
    underlying: &HashMap<String, String>,
) -> Vec<KeyframeStop> {
    if stops.is_empty() {
        return Vec::new();
    }
    let mut out = stops.to_vec();
    let mut animated_props: Vec<String> = Vec::new();
    for stop in stops {
        for (prop, _) in &stop.properties {
            if !animated_props.iter().any(|p| p == prop) {
                animated_props.push(prop.clone());
            }
        }
    }
    if stops.first().map_or(true, |s| s.offset > 0.0) {
        let properties = animated_props
            .iter()
            .filter_map(|prop| {
                underlying
                    .get(prop)
                    .map(|value| (prop.clone(), value.clone()))
            })
            .collect();
        out.insert(
            0,
            KeyframeStop {
                offset: 0.0,
                timing_fn: None,
                properties,
            },
        );
    }
    if stops.last().map_or(true, |s| s.offset < 1.0) {
        let properties = animated_props
            .iter()
            .filter_map(|prop| {
                underlying
                    .get(prop)
                    .map(|value| (prop.clone(), value.clone()))
            })
            .collect();
        out.push(KeyframeStop {
            offset: 1.0,
            timing_fn: None,
            properties,
        });
    }
    // Endpoints are synthesized per property, even when other properties
    // already supplied an explicit 0% or 100% stop.
    for endpoint in [0, out.len() - 1] {
        for prop in &animated_props {
            if !out[endpoint]
                .properties
                .iter()
                .any(|(name, _)| name == prop)
            {
                if let Some(value) = underlying.get(prop) {
                    out[endpoint].properties.push((prop.clone(), value.clone()));
                }
            }
        }
    }
    out
}

struct PaintKeyframeEndpointContext<'a> {
    root: &'a WebCore,
    index: &'a HashMap<u32, Vec<u32>>,
    underlying: &'a HashMap<String, String>,
}

fn paint_keyframe_parent<'a>(root: &'a WebCore, node: &WebCore,
    index: &HashMap<u32, Vec<u32>>) -> Option<Option<&'a ComputedStyle>>
{
    let is_parent = |node: &WebCore| node.is_element() && !node.tag.starts_with("anonymous-");
    if std::ptr::eq(root, node) { return Some(None); }
    if let Some(path) = index.get(&node.node_id) {
        let mut current = root;
        let mut parent = None;
        let mut valid = true;
        for &step in path {
            if is_parent(current) { parent = Some(current.style.as_ref()); }
            let Some(next) = current.children.get(step as usize) else { valid = false; break; };
            current = next;
        }
        if valid && std::ptr::eq(current, node) { return Some(parent); }
    }
    fn find<'a>(current: &'a WebCore, target: &WebCore, parent: Option<&'a ComputedStyle>)
        -> Option<Option<&'a ComputedStyle>>
    {
        if std::ptr::eq(current, target) { return Some(parent); }
        let parent = if current.is_element() && !current.tag.starts_with("anonymous-") {
            Some(current.style.as_ref())
        } else { parent };
        current.children.iter().find_map(|child| find(child, target, parent)).or_else(||
            current.shadow_root.as_ref().and_then(|shadow|
                shadow.children.iter().find_map(|child| find(child, target, parent))))
    }
    find(root, node, None)
}

fn resolve_keyframe_values_for_element(
    stops: &mut [KeyframeStop],
    node: &WebCore,
    root_font_px: f32,
    viewport_w: f32,
    viewport_h: f32,
    paint_context: Option<PaintKeyframeEndpointContext<'_>>,
) {
    let parent = std::cell::OnceCell::new();
    for stop in stops.iter_mut() {
        for (property, value) in &mut stop.properties {
            if value.contains("var(") {
                *value = resolve_var_references_for_color_scheme(
                    value,
                    &node.style.custom_props,
                    &node.style.color_scheme,
                );
            }
            if let Some(context) = &paint_context
                && (property.starts_with("fill-") || property.starts_with("stroke-"))
                && let Some(keyword) = crate::css::rule::css_wide_keyword(value)
            {
                let id = crate::css::properties::resolve(property);
                if let Some(def) = crate::css::fill_stroke::property_def(id) {
                    let inherited = keyword == "inherit" || keyword == "unset" && def.inherited;
                    let declaration = if inherited {
                        match parent.get_or_init(|| paint_keyframe_parent(context.root, node, context.index)) {
                            Some(Some(parent)) => crate::css::fill_stroke::value(parent, id),
                            Some(None) => crate::css::fill_stroke::initial(id).map(std::borrow::Cow::Borrowed),
                            None => None,
                        }
                    } else if keyword == "initial" || keyword == "unset" {
                        crate::css::fill_stroke::initial(id).map(std::borrow::Cow::Borrowed)
                    } else { None };
                    if let Some(declaration) = declaration {
                        *value = crate::css::fill_stroke::serialize(declaration.as_ref(), None,
                            &crate::html::serializer::serialize_length, None);
                    } else if keyword == "revert-layer"
                        && let Some(underlying) = context.underlying.get(property)
                    { *value = underlying.clone(); }
                    // `revert` needs the lower-origin cascade, not the author
                    // underlying value. Do not misresolve it as revert-layer.
                }
            }
            if property == "accent-color" {
                let color = if value.eq_ignore_ascii_case("currentcolor") {
                    Some(node.style.color)
                } else {
                    crate::css::parse_color(value)
                };
                if let Some(color) = color {
                    *value = color_to_rgba(color);
                }
            }
            if matches!(property.as_str(), "-webkit-text-stroke-width"
                | "-webkit-text-stroke-color" | "-webkit-text-fill-color")
            {
                let _color_context = crate::css::enter_color_scheme(&node.style.color_scheme, false);
                let computed = if property == "-webkit-text-stroke-width" {
                    crate::css::text_stroke::parse_width(value).map(|width| {
                        let context = node_transform_sample_context(node, root_font_px, viewport_w, viewport_h);
                        let width = width.resolve_vp_in(
                            context.lengths.font_px, 0.0, root_font_px, viewport_w, viewport_h, context.viewport_axes);
                        format!("{}px", format_css_number(width.max(0.0)))
                    })
                } else {
                    crate::css::text_stroke::parse_color(value)
                        .map(|color| color.map_or_else(|| "currentcolor".into(), color_to_rgba))
                };
                if let Some(computed) = computed { *value = computed; }
            }
            if matches!(property.as_str(), "transform-origin" | "perspective-origin") {
                let context = node_transform_sample_context(node, root_font_px, viewport_w, viewport_h);
                if let Some(computed) = computed_origin_sample(property, value, &context) {
                    *value = computed;
                }
            }
            if matches!(property.as_str(), "filter" | "backdrop-filter") {
                let font = node.style.font_size_px(root_font_px, root_font_px);
                if let Some(filters) =
                    crate::css::parse_css_filter_resolved(value, node.style.color, &|length| {
                        length.resolve_vp(font, 0.0, root_font_px, viewport_w, viewport_h)
                    })
                {
                    *value = filters.to_css();
                }
            }
            if matches!(property.as_str(), "box-shadow" | "text-shadow") {
                let font = node.style.font_size_px(root_font_px, root_font_px);
                if let Some(shadows) = crate::css::shadow::resolve_shadow_css(
                    value,
                    property == "box-shadow",
                    node.style.color,
                    &|length| length.resolve_vp(font, 0.0, root_font_px, viewport_w, viewport_h),
                ) {
                    *value = shadows;
                }
            }
        }
    }

    // calc() can combine lengths and percentages, so interpolating its text
    // loses the element's reference box. Resolve both transform endpoints to
    // matrices first; the ordinary transform interpolation path stays intact.
    let has_calculated_transform = stops.iter().any(|stop| {
        stop.properties
            .iter()
            .any(|(property, value)| property == "transform" && value.contains("calc("))
    });
    if !has_calculated_transform {
        return;
    }
    let ctx = TransformCtx {
        font_px: node.style.font_size_px(root_font_px, root_font_px),
        root_font_px,
        viewport_w,
        viewport_h,
    };
    for stop in stops.iter_mut() {
        for (property, value) in &mut stop.properties {
            if property != "transform" {
                continue;
            }
            let Some(transform) = parse_css_transform_checked(value) else {
                continue;
            };
            let mut style = ComputedStyle::default();
            style.css_transform = transform;
            let matrix = crate::renderer::display_list_builder::compute_transform_matrix_raw(
                &style,
                node.layout.border_rect.w,
                node.layout.border_rect.h,
                &ctx,
            );
            *value = format!(
                "matrix({},{},{},{},{},{})",
                matrix[0], matrix[1], matrix[2], matrix[3], matrix[4], matrix[5]
            );
        }
    }
}

fn compose_animation_properties(
    properties: Vec<(String, String)>,
    underlying: &HashMap<String, String>,
    composition: &AnimationComposition,
) -> Vec<(String, String)> {
    if matches!(composition, AnimationComposition::Replace) {
        return properties;
    }
    properties
        .into_iter()
        .map(|(prop, value)| {
            let composed = compose_animation_property(&prop, &value, underlying, composition)
                .unwrap_or_else(|| value.clone());
            (prop, composed)
        })
        .collect()
}

fn animation_underlying_sample<'a>(
    cache: &'a mut AnimationUnderlyingCache,
    node: &WebCore,
    preceding_effects: Option<&Vec<(String, String)>>,
    keyframes: &std::sync::Arc<Vec<KeyframeStop>>,
) -> (std::borrow::Cow<'a, HashMap<String, String>>, Option<std::sync::Arc<Vec<KeyframeStop>>>) {
    #[cfg(test)]
    if LEGACY_KEYFRAME_LOOKUPS.with(std::cell::Cell::get) {
        let prepared = crate::css::keyframes::prepare_text_stroke_keyframes(keyframes, &node.style)
            .map(std::sync::Arc::new);
        let source = prepared.as_deref().unwrap_or(keyframes);
        let mut underlying = extract_keyframe_style_for(&node.style, |property| {
            source.iter().any(|stop| stop.properties.iter().any(|(name, _)| name == property))
        });
        if let Some(effects) = preceding_effects {
            underlying.extend(effects.iter().cloned());
        }
        return (std::borrow::Cow::Owned(underlying), prepared);
    }
    cache.sample(&node.style, keyframes, preceding_effects)
}

fn store_animation_properties(
    target: &mut Vec<(String, String)>,
    properties: impl IntoIterator<Item = (String, String)>,
) {
    for (property, value) in properties {
        if let Some((_, previous)) = target.iter_mut().find(|(name, _)| *name == property) {
            *previous = value;
        } else {
            target.push((property, value));
        }
    }
}

fn compose_animation_property(
    prop: &str,
    value: &str,
    underlying: &HashMap<String, String>,
    composition: &AnimationComposition,
) -> Option<String> {
    if prop == "transform" && matches!(composition, AnimationComposition::Add) {
        let base = underlying.get(prop)?.trim();
        let effect = value.trim();
        parse_css_transform_checked(base)?;
        parse_css_transform_checked(effect)?;
        // CSS Transforms 2 defines addition as ordered list concatenation.
        return Some(if base.eq_ignore_ascii_case("none") || base.is_empty() {
            effect.to_string()
        } else if effect.eq_ignore_ascii_case("none") || effect.is_empty() {
            base.to_string()
        } else {
            format!("{base} {effect}")
        });
    }
    if !matches!(
        prop,
        "opacity" | "fill-opacity" | "stroke-opacity" | "stop-opacity"
    ) {
        return None;
    }
    let underlying = underlying.get(prop)?;
    let base = parse_css_alpha(underlying)?;
    let effect = parse_css_alpha(value)?;
    let composed = match composition {
        AnimationComposition::Replace => return None,
        AnimationComposition::Add | AnimationComposition::Accumulate => base + effect,
    };
    Some(format_css_number(composed.clamp(0.0, 1.0)))
}

impl Document {
    /// Walk the tree and ensure an `AnimState` exists for every element that
    /// currently has an `animation` property.  Call this after each cascade pass.
    pub fn sync_animations(&mut self, now: std::time::Instant) {
        let mut current: Vec<(u32, ParsedAnimation)> = Vec::new();
        let mut started_events: Vec<Vec<DomEvent>> = Vec::new();
        let mut cancelled_events = Vec::new();
        fn collect(node: &WebCore, out: &mut Vec<(u32, ParsedAnimation)>) {
            if node.style.display == Display::None {
                return;
            }
            let id = node.node_id;
            for a in &node.style.rare().animations {
                out.push((id, a.clone()));
            }
            for child in &node.children {
                collect(child, out);
            }
        }
        collect(&self.root, &mut current);

        current.retain(|(_, anim)| {
            !anim.name.is_empty() && self.stylesheet.keyframes.contains_key(&anim.name)
        });

        // CSS Animations 1 matches the new list from last to first, consuming
        // the last old match once. Repeated names remain distinct animations.
        self.restore_finished_animations();
        let mut previous: Vec<Option<AnimState>> = std::mem::take(&mut self.active_animations)
            .into_iter()
            .map(Some)
            .collect();
        let mut matches: HashMap<u32, HashMap<String, Vec<usize>>> = HashMap::new();
        for (index, state) in previous.iter().enumerate() {
            let state = state.as_ref().unwrap();
            matches
                .entry(state.element_id)
                .or_default()
                .entry(state.animation.name.clone())
                .or_default()
                .push(index);
        }
        let mut updated = Vec::with_capacity(current.len());
        for (list_order, (id, anim)) in current.iter().enumerate().rev() {
            let existing = matches
                .get_mut(id)
                .and_then(|names| names.get_mut(&anim.name))
                .and_then(Vec::pop)
                .and_then(|index| previous[index].take());
            let mut state = if let Some(state) = existing {
                state
            } else {
                let mut state = AnimState {
                    element_id: *id,
                    animation: anim.clone(),
                    start_time: now,
                    paused_at: anim.play_state_paused.then_some(now),
                    start_event_fired: false,
                    last_iteration_event: 0,
                    list_order,
                    end_event_fired: false,
                    phase: AnimationPhase::Before,
                };
                let mut initial_events = Vec::new();
                sample_animation_events(&mut state, -anim.delay_ms, &mut initial_events);
                if !initial_events.is_empty() {
                    started_events.push(initial_events);
                }
                state
            };
            let was_paused = state.animation.play_state_paused;
            let is_paused = anim.play_state_paused;
            match (was_paused, is_paused, state.paused_at) {
                (false, true, _) => {
                    state.paused_at = Some(now);
                }
                (true, false, Some(paused_at)) => {
                    if let Some(paused_duration) = now.checked_duration_since(paused_at) {
                        state.start_time += paused_duration;
                    }
                    state.paused_at = None;
                }
                (true, true, None) => {
                    state.paused_at = Some(now);
                }
                _ => {}
            }
            state.animation = anim.clone();
            state.list_order = list_order;
            updated.push(state);
        }
        updated.reverse();
        started_events.reverse();
        (self.finished_animations, self.active_animations) =
            updated.into_iter().partition(|state| state.end_event_fired);
        if self.active_animations.is_empty() && self.finished_animations.is_empty() {
            self.animation_underlying_cache = Default::default();
        }

        for s in previous.into_iter().flatten() {
            if s.end_event_fired {
                continue;
            }
            let sample_now = s.paused_at.unwrap_or(now);
            let elapsed_ms = sample_now
                .saturating_duration_since(s.start_time)
                .as_secs_f32()
                * 1000.0;
            cancelled_events.push(animation_event(
                "animationcancel",
                &s,
                (elapsed_ms - s.animation.delay_ms)
                    .clamp(0.0, animation_active_duration(&s.animation)),
            ));
        }

        for mut event in cancelled_events
            .into_iter()
            .chain(started_events.into_iter().flatten())
        {
            self.dispatch_dom_event(&mut event);
        }
    }

    fn restore_finished_animations(&mut self) {
        if !self.finished_animations.is_empty() {
            self.active_animations.append(&mut self.finished_animations);
            self.active_animations.sort_by_key(|state| state.list_order);
        }
    }

    /// Detect CSS property changes caused by the cascade and start transitions.
    pub fn sync_transitions(&mut self, now: std::time::Instant) {
        let mut current = Vec::new();
        let mut started_events = Vec::new();
        let mut cancelled_events = Vec::new();
        fn collect(
            node: &WebCore,
            previous: &HashMap<u32, std::sync::Arc<ComputedStyle>>,
            root_font_px: f32,
            viewport_w: f32,
            viewport_h: f32,
            out: &mut Vec<(
                u32,
                std::sync::Arc<ComputedStyle>,
                Option<(HashMap<String, String>, TransformSampleContext)>,
            )>,
        ) {
            let id = node.node_id;
            if !node.style.rare().transitions.is_empty() {
                // `node.style` is already the active cascade target. Hover
                // invalidation swaps `style` and `hover_style`, so `hover_style`
                // stores the inactive side; overlaying it here reverses hover
                // transitions and leaves stale target values behind.
                let vals = previous
                    .get(&id)
                    .is_none_or(|style| !std::sync::Arc::ptr_eq(style, &node.style))
                    .then(|| transition_target_sample(node, root_font_px, viewport_w, viewport_h));
                out.push((id, node.style.clone(), vals));
            }
            for child in &node.children {
                collect(child, previous, root_font_px, viewport_w, viewport_h, out);
            }
        }
        let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
        let root_font_px = self.root.style.font_size_px(initial, initial);
        collect(&self.root, &self.transition_style_refs, root_font_px,
            self.viewport_w, self.viewport_h, &mut current);

        let definitions_by_id: HashMap<u32, &[ParsedTransition]> = current
            .iter()
            .map(|(id, style, _)| (*id, style.rare().transitions.as_slice()))
            .collect();
        self.transition_states.retain(|elem_id, states| {
            let definitions = definitions_by_id.get(elem_id).copied();
            states.retain(|state| {
                let matches_property = definitions.is_some_and(|transitions| {
                    transitions
                        .iter()
                        .any(|tr| transition_property_matches(&tr.property, &state.property))
                });
                if !matches_property {
                    cancelled_events.push(transition_cancel_event(*elem_id, state, now));
                }
                matches_property
            });
            !states.is_empty()
        });
        self.prev_styles
            .retain(|id, _| definitions_by_id.contains_key(id));
        self.transition_style_refs
            .retain(|id, _| definitions_by_id.contains_key(id));

        for (elem_id, style, values) in current {
            let Some((cur_vals, transform_context)) = values else {
                continue;
            };
            let trs = &style.rare().transitions;
            let prev = self.prev_styles.get(&elem_id);

            let mut selected: Vec<_> = cur_vals
                .iter()
                .filter(|(property, _)| {
                    crate::css::property_defs::get(crate::css::properties::resolve(property))
                        .longhands
                        .is_empty()
                })
                .filter_map(|(property, value)| {
                    trs.iter()
                        .rposition(|definition| {
                            transition_property_matches(&definition.property, property)
                        })
                        .map(|index| (property.as_str(), value.as_str(), index))
                })
                .collect();
            // One candidate per longhand; preserve winning list order while
            // making shorthand expansion independent of HashMap iteration.
            selected.sort_unstable_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(b.0)));
            for (prop, cur, index) in selected {
                let tr = &trs[index];
                // A newly selected discrete property may not be in the
                // old filtered snapshot. Read its before-change style,
                // rather than either skipping it or storing every keyword.
                let previous_discrete = prev
                    .and_then(|values| values.get(prop))
                    .is_none()
                    .then(|| {
                        self.transition_style_refs.get(&elem_id).and_then(|style| {
                            crate::dom::computed_style::discrete_style_value(style, prop)
                        })
                    })
                    .flatten();
                let prv = match prev
                    .and_then(|values| values.get(prop).map(String::as_str))
                    .or(previous_discrete.as_deref())
                {
                    Some(v) => v,
                    None => {
                        continue;
                    }
                };
                if prv == cur {
                    // Uncomment to debug: eprintln!("[TR-SKIP] {} same={:?}", prop, cur);
                    continue;
                }
                // CSS Transitions starts a transition only when its combined
                // duration is positive; a positive delay can outlive a zero duration.
                if tr.duration_ms.max(0.0) + tr.delay_ms <= 0.0
                    || (transition_values_are_discrete(prop, prv, cur) && !tr.allow_discrete)
                {
                    if let Some(states) = self.transition_states.get_mut(&elem_id) {
                        states.retain(|state| {
                            if state.property == prop {
                                cancelled_events.push(transition_cancel_event(elem_id, state, now));
                                false
                            } else {
                                true
                            }
                        });
                    }
                    continue;
                }

                // Already transitioning to this value?
                let already = self
                    .transition_states
                    .entry(elem_id)
                    .or_default()
                    .iter()
                    .any(|t| t.property == prop && t.to_value == cur);
                if already {
                    continue;
                }

                // If a transition is already running for this property, start the
                // new one from the current animated value (not from prev_styles) to
                // avoid a visual jump to the original from/to endpoint.
                let replaced = self
                    .transition_states
                    .get(&elem_id)
                    .and_then(|states| states.iter().find(|t| t.property == prop))
                    .cloned();
                let from_val = replaced
                    .as_ref()
                    .map(|old| transition_value_at_time(old, now, &transform_context))
                    .or_else(|| {
                        self.animation_overrides
                            .get(&elem_id)
                            .and_then(|ov| ov.iter().find(|(p, _)| p == prop))
                            .map(|(_, v)| v.clone())
                    })
                    .unwrap_or_else(|| prv.to_string());
                if replaced.is_some() && from_val == cur {
                    if let Some(states) = self.transition_states.get_mut(&elem_id) {
                        states.retain(|state| state.property != prop);
                    }
                    cancelled_events.push(transition_cancel_event(
                        elem_id,
                        replaced.as_ref().unwrap(),
                        now,
                    ));
                    continue;
                }
                let entry = self.transition_states.entry(elem_id).or_default();
                let mut duration_ms = tr.duration_ms;
                let mut delay_ms = tr.delay_ms;
                let mut reversing_adjusted_start_value = from_val.clone();
                let mut reversing_shortening_factor = 1.0;
                if let Some(old) = &replaced {
                    if cur == old.reversing_adjusted_start_value && old.duration_ms > 0.0 {
                        let elapsed = now.duration_since(old.start_time).as_secs_f32() * 1000.0;
                        let progress = ((elapsed - old.delay_ms) / old.duration_ms).clamp(0.0, 1.0);
                        // CSS Transitions: travelled value distance, including the
                        // untravelled portion from any earlier reversal.
                        reversing_shortening_factor = (apply_easing(&old.timing_fn, progress)
                            * old.reversing_shortening_factor
                            + (1.0 - old.reversing_shortening_factor))
                            .abs()
                            .clamp(0.0, 1.0);
                        reversing_adjusted_start_value = old.to_value.clone();
                        duration_ms = tr.duration_ms * reversing_shortening_factor;
                        if delay_ms < 0.0 {
                            delay_ms *= reversing_shortening_factor;
                        }
                    }
                }
                entry.retain(|t| t.property != prop);
                if let Some(old) = &replaced {
                    cancelled_events.push(transition_cancel_event(elem_id, old, now));
                }
                if duration_ms.max(0.0) + delay_ms <= 0.0 {
                    continue;
                }
                entry.push(TransitionState {
                    property: prop.to_string(),
                    from_value: from_val,
                    to_value: cur.to_string(),
                    reversing_adjusted_start_value,
                    reversing_shortening_factor,
                    start_time: now,
                    duration_ms,
                    delay_ms,
                    timing_fn: tr.timing_fn.clone(),
                    allow_discrete: tr.allow_discrete,
                    start_event_fired: delay_ms <= 0.0,
                });
                let state = entry.last().unwrap();
                let start_elapsed = (-delay_ms).clamp(0.0, duration_ms.max(0.0));
                started_events.push(transition_event(
                    "transitionrun",
                    elem_id,
                    state,
                    start_elapsed,
                ));
                if delay_ms <= 0.0 {
                    started_events.push(transition_event(
                        "transitionstart",
                        elem_id,
                        state,
                        start_elapsed,
                    ));
                }
            }
            self.prev_styles.insert(elem_id, cur_vals);
            self.transition_style_refs.insert(elem_id, style);
        }
        self.transition_states
            .retain(|_, states| !states.is_empty());

        for mut event in cancelled_events.into_iter().chain(started_events) {
            self.dispatch_dom_event(&mut event);
        }
    }

    /// Advance all running animations and transitions to time `now`.
    /// Populates `animation_overrides` with interpolated CSS values.
    /// Sets `needs_animation_frame = true` if any animation/transition is still running.
    pub fn tick_animations(&mut self, now: std::time::Instant) -> bool {
        self.tick_animations_inner(now, None)
    }

    pub(crate) fn tick_animations_with_changed_owners(&mut self, now: std::time::Instant)
        -> AnimationSample
    {
        let mut changed_owners = HashMap::new();
        let changed = self.tick_animations_inner(now, Some(&mut changed_owners));
        AnimationSample { changed, changed_owners }
    }

    fn tick_animations_inner(&mut self, now: std::time::Instant,
        changed_owners: Option<&mut HashMap<u32, bool>>) -> bool
    {
        self.animation_sample_time = Some(now);
        self.restore_finished_animations();
        let frame_colors = sampled_color::frame_colors(self, now);
        let previous_overrides = std::mem::take(&mut self.animation_overrides);
        let keyframes = &self.stylesheet.keyframes;
        let mut still_running = false;
        let mut finished_events = Vec::new();
        let mut animation_events = Vec::new();

        // ── CSS Animations ───────────────────────────────────────────────────
        for state in self.active_animations.iter_mut() {
            let paused = state.animation.play_state_paused;
            let sample_now = if paused {
                state.paused_at.unwrap_or(now)
            } else {
                now
            };
            let elapsed_ms = sample_now.duration_since(state.start_time).as_secs_f32() * 1000.0;
            let delayed_ms = elapsed_ms - state.animation.delay_ms;
            sample_animation_events(state, delayed_ms, &mut animation_events);

            if delayed_ms < 0.0 {
                // Delay phase: apply backwards fill if needed.
                if matches!(
                    state.animation.fill_mode,
                    FillMode::Backwards | FillMode::Both
                ) {
                    if let Some(kf) = keyframes.get(&state.animation.name) {
                        if let Some(node) = indexed_keyframe_sample_node(&self.root, &self.node_index, state.element_id) {
                            let (underlying, prepared) = animation_underlying_sample(
                                &mut self.animation_underlying_cache,
                                node,
                                self.animation_overrides.get(&state.element_id),
                                kf,
                            );
                            let mut stops = keyframes_with_synthesized_endpoints(
                                prepared.as_deref().unwrap_or(kf), &underlying);
                            let initial_font_px = ComputedStyle::INITIAL_FONT_SIZE_PX;
                            let root_font_px = self
                                .root
                                .style
                                .font_size_px(initial_font_px, initial_font_px);
                            resolve_keyframe_values_for_element(
                                &mut stops,
                                node,
                                root_font_px,
                                self.viewport_w,
                                self.viewport_h,
                                Some(PaintKeyframeEndpointContext { root: &self.root,
                                    index: &self.node_index, underlying: &underlying }),
                            );
                            let reverse = matches!(
                                state.animation.direction,
                                AnimDirection::Reverse | AnimDirection::AlternateReverse
                            );
                            // CSS Animations 1 excludes keyframe easing during delay.
                            let properties = if reverse { stops.last() } else { stops.first() }
                                .map(|stop| stop.properties.clone()).unwrap_or_default();
                            let entry = self
                                .animation_overrides
                                .entry(state.element_id)
                                .or_default();
                            store_animation_properties(
                                entry,
                                compose_animation_properties(
                                    properties,
                                    &underlying,
                                    &state.animation.composition,
                                ),
                            );
                        }
                    }
                }
                if !paused {
                    still_running = true;
                }
                continue;
            }
            let duration = state.animation.duration_ms;
            let total_progress = if duration > 0.0 {
                delayed_ms / duration
            } else {
                0.0
            };
            let iteration = total_progress.floor();
            let sample_iteration = iteration;
            let t_frac = total_progress.fract();
            let iteration_count = state.animation.iteration_count;

            if duration <= 0.0
                || (!iteration_count.is_infinite() && delayed_ms >= duration * iteration_count)
            {
                // Finished: apply forwards fill if needed.
                if matches!(
                    state.animation.fill_mode,
                    FillMode::Forwards | FillMode::Both
                ) {
                    if let Some(kf) = keyframes.get(&state.animation.name) {
                        let node = indexed_keyframe_sample_node(&self.root, &self.node_index, state.element_id);
                        let (underlying, prepared) = match node {
                            Some(node) => animation_underlying_sample(
                                    &mut self.animation_underlying_cache,
                                    node,
                                    self.animation_overrides.get(&state.element_id),
                                    kf,
                                ),
                            None => (std::borrow::Cow::Owned(HashMap::new()), None),
                        };
                        let mut stops = keyframes_with_synthesized_endpoints(
                            prepared.as_deref().unwrap_or(kf), &underlying);
                        if let Some(node) = keyframe_node_for_phase(node, &self.root, state.element_id) {
                            let initial_font_px = ComputedStyle::INITIAL_FONT_SIZE_PX;
                            let root_font_px = self
                                .root
                                .style
                                .font_size_px(initial_font_px, initial_font_px);
                            resolve_keyframe_values_for_element(
                                &mut stops,
                                node,
                                root_font_px,
                                self.viewport_w,
                                self.viewport_h,
                                Some(PaintKeyframeEndpointContext { root: &self.root,
                                    index: &self.node_index, underlying: &underlying }),
                            );
                        }
                        // A zero-duration infinite effect still has a finite terminal sample.
                        let terminal_count = if duration <= 0.0 && iteration_count.is_infinite() {
                            1.0
                        } else {
                            iteration_count
                        };
                        let endpoint_frac = terminal_count.fract();
                        let final_iteration = if endpoint_frac == 0.0 {
                            (terminal_count - 1.0).max(0.0).floor()
                        } else {
                            terminal_count.floor()
                        };
                        let base_t = if endpoint_frac == 0.0 {
                            1.0
                        } else {
                            endpoint_frac
                        };
                        let final_t = match state.animation.direction {
                            AnimDirection::Normal => base_t,
                            AnimDirection::Reverse => 1.0 - base_t,
                            AnimDirection::Alternate => {
                                if (final_iteration as u32) % 2 == 0 {
                                    base_t
                                } else {
                                    1.0 - base_t
                                }
                            }
                            AnimDirection::AlternateReverse => {
                                if (final_iteration as u32) % 2 == 0 {
                                    1.0 - base_t
                                } else {
                                    base_t
                                }
                            }
                        };
                        let props = compose_animation_properties(
                            interpolate_keyframe_stops_with_context(
                                &stops,
                                final_t,
                                &state.animation.timing_fn,
                                &keyframe_node_for_phase(node, &self.root, state.element_id)
                                    .map(|node| node_frame_sample_context(node,
                                        self.root.style.font_size_px(ComputedStyle::INITIAL_FONT_SIZE_PX,
                                            ComputedStyle::INITIAL_FONT_SIZE_PX),
                                        self.viewport_w, self.viewport_h, &frame_colors))
                                    .unwrap_or_default(),
                            ),
                            &underlying,
                            &state.animation.composition,
                        );
                        let entry = self
                            .animation_overrides
                            .entry(state.element_id)
                            .or_default();
                        store_animation_properties(entry, props);
                    }
                }
                continue;
            }
            if !paused {
                still_running = true;
            }

            let effective_t = match state.animation.direction {
                AnimDirection::Normal => t_frac,
                AnimDirection::Reverse => 1.0 - t_frac,
                AnimDirection::Alternate => {
                    if (sample_iteration as u32) % 2 == 0 {
                        t_frac
                    } else {
                        1.0 - t_frac
                    }
                }
                AnimDirection::AlternateReverse => {
                    if (sample_iteration as u32) % 2 == 0 {
                        1.0 - t_frac
                    } else {
                        t_frac
                    }
                }
            };

            if let Some(kf) = keyframes.get(&state.animation.name) {
                let node = indexed_keyframe_sample_node(&self.root, &self.node_index, state.element_id);
                let (underlying, prepared) = match node {
                    Some(node) => animation_underlying_sample(
                            &mut self.animation_underlying_cache,
                            node,
                            self.animation_overrides.get(&state.element_id),
                            kf,
                        ),
                    None => (std::borrow::Cow::Owned(HashMap::new()), None),
                };
                let mut stops = keyframes_with_synthesized_endpoints(
                    prepared.as_deref().unwrap_or(kf), &underlying);
                if let Some(node) = keyframe_node_for_phase(node, &self.root, state.element_id) {
                    let initial_font_px = ComputedStyle::INITIAL_FONT_SIZE_PX;
                    let root_font_px = self
                        .root
                        .style
                        .font_size_px(initial_font_px, initial_font_px);
                    resolve_keyframe_values_for_element(
                        &mut stops,
                        node,
                        root_font_px,
                        self.viewport_w,
                        self.viewport_h,
                        Some(PaintKeyframeEndpointContext { root: &self.root,
                            index: &self.node_index, underlying: &underlying }),
                    );
                }
                let props = compose_animation_properties(
                    interpolate_keyframe_stops_with_context(
                        &stops,
                        effective_t,
                        &state.animation.timing_fn,
                        &keyframe_node_for_phase(node, &self.root, state.element_id)
                            .map(|node| node_frame_sample_context(node,
                                self.root.style.font_size_px(ComputedStyle::INITIAL_FONT_SIZE_PX,
                                    ComputedStyle::INITIAL_FONT_SIZE_PX),
                                self.viewport_w, self.viewport_h, &frame_colors))
                            .unwrap_or_default(),
                    ),
                    &underlying,
                    &state.animation.composition,
                );
                let entry = self
                    .animation_overrides
                    .entry(state.element_id)
                    .or_default();
                store_animation_properties(entry, props);
            }
        }
        (self.finished_animations, self.active_animations) =
            std::mem::take(&mut self.active_animations)
                .into_iter()
                .partition(|state| state.end_event_fired);
        for mut event in animation_events {
            self.dispatch_dom_event(&mut event);
        }

        // ── CSS Transitions ──────────────────────────────────────────────────
        let mut empty_elems: Vec<u32> = Vec::new();
        let mut transition_started_events = Vec::new();
        for (elem_id, trs) in &mut self.transition_states {
            let mut transform_context =
                transform_sample_context(&self.root, &self.node_index, *elem_id, self.viewport_w, self.viewport_h);
            if let Some(color) = frame_colors.get(elem_id) { transform_context.current_color = Some(*color); }
            let mut done_trs: Vec<usize> = Vec::new();
            for (i, tr) in trs.iter_mut().enumerate() {
                let elapsed_ms = now.duration_since(tr.start_time).as_secs_f32() * 1000.0;
                let delayed_ms = elapsed_ms - tr.delay_ms;

                if delayed_ms < 0.0 {
                    // Apply "from" value during delay.
                    let entry = self.animation_overrides.entry(*elem_id).or_default();
                    store_animation_properties(
                        entry,
                        [(tr.property.clone(), tr.from_value.clone())],
                    );
                    still_running = true;
                    continue;
                }
                if !tr.start_event_fired {
                    tr.start_event_fired = true;
                    transition_started_events.push(transition_event(
                        "transitionstart",
                        *elem_id,
                        tr,
                        (-tr.delay_ms).clamp(0.0, tr.duration_ms.max(0.0)),
                    ));
                }
                if tr.duration_ms <= 0.0 {
                    store_animation_properties(
                        self.animation_overrides.entry(*elem_id).or_default(),
                        [(tr.property.clone(), tr.to_value.clone())],
                    );
                    finished_events.push(transition_event("transitionend", *elem_id, tr, 0.0));
                    done_trs.push(i);
                    continue;
                }

                let progress = (delayed_ms / tr.duration_ms).min(1.0);
                if progress >= 1.0 {
                    // Write the final value into animation_overrides so that
                    // transitioning_ids still contains this element for the
                    // completion frame.  Without this, has_transition becomes
                    // false while is_hovered may still be true, causing the
                    // renderer to pick hover_style's color instead of the
                    // correctly-reverted base color.
                    let entry = self.animation_overrides.entry(*elem_id).or_default();
                    store_animation_properties(entry, [(tr.property.clone(), tr.to_value.clone())]);
                    finished_events.push(transition_event(
                        "transitionend",
                        *elem_id,
                        tr,
                        tr.duration_ms,
                    ));
                    done_trs.push(i);
                    continue;
                }

                still_running = true;
                let interp = transition_value_at_progress(tr, progress, &transform_context);
                let entry = self.animation_overrides.entry(*elem_id).or_default();
                store_animation_properties(entry, [(tr.property.clone(), interp)]);
            }
            for idx in done_trs.into_iter().rev() {
                trs.remove(idx);
            }
            if trs.is_empty() {
                empty_elems.push(*elem_id);
            }
        }
        for eid in empty_elems {
            self.transition_states.remove(&eid);
        }
        for mut event in transition_started_events {
            self.dispatch_dom_event(&mut event);
        }

        for (id, color) in frame_colors {
            if let Some(properties) = self.animation_overrides.get_mut(&id)
                && let Some((_, value)) = properties.iter_mut().find(|(name, _)| name == "color")
            { *value = color_to_rgba(color); }
        }
        self.needs_animation_frame = still_running;

        // Mark elements with layout-affecting active overrides as layout_dirty.
        // Paint/compositor-only animations (transform, opacity, stroke, etc.)
        // still need repaint, but forcing full geometry for every shimmer/spinner
        // makes large pages repaint continuously.
        let overrides_changed = self.animation_overrides != previous_overrides;
        if let Some(changed_owners) = changed_owners {
            let transform_only = |props: &Vec<(String, String)>| props.iter()
                .all(|(property, _)| animation_property_is_transform(property));
            for (&id, previous) in &previous_overrides {
                let current = self.animation_overrides.get(&id);
                if current != Some(previous) {
                    changed_owners.insert(id, transform_only(previous)
                        && current.is_none_or(transform_only));
                }
            }
            for (&id, current) in &self.animation_overrides {
                if !previous_overrides.contains_key(&id) {
                    changed_owners.insert(id, transform_only(current));
                }
            }
        }
        if overrides_changed {
            let current_layout = layout_animation_values(&self.animation_overrides, self);
            let previous_layout = layout_animation_values(&previous_overrides, self);
            fn mark_dirty(
                node: &mut WebCore,
                current: &HashMap<u32, Vec<(String, String)>>,
                previous: &HashMap<u32, Vec<(String, String)>>,
            ) {
                if current.get(&node.node_id) != previous.get(&node.node_id) {
                    node.layout.layout_dirty = true;
                }
                for child in &mut node.children {
                    mark_dirty(child, current, previous);
                }
            }
            if current_layout != previous_layout {
                mark_dirty(&mut self.root, &current_layout, &previous_layout);
            }
        }

        for mut event in finished_events {
            self.dispatch_dom_event(&mut event);
        }
        overrides_changed
    }
}

#[derive(Debug)]
pub(crate) struct AnimationSample {
    pub changed: bool,
    // True only when both the previous and current sample are transform-only.
    pub changed_owners: HashMap<u32, bool>,
}

#[cfg(test)]
pub(crate) fn animation_properties_affect_layout(props: &[(String, String)]) -> bool {
    props
        .iter()
        .any(|(prop, _)| animation_property_affects_layout(prop))
}

pub(crate) fn layout_animation_values(
    overrides: &HashMap<u32, Vec<(String, String)>>,
    doc: &Document,
) -> HashMap<u32, Vec<(String, String)>> {
    overrides
        .iter()
        .filter_map(|(&id, props)| {
            let values = props
                .iter()
                .filter(|(prop, _)| {
                    use crate::css::properties::PropertyId::*;
                    let radius = matches!(crate::css::properties::resolve(prop),
                        BorderRadius | BorderTopLeftRadius | BorderTopRightRadius
                        | BorderBottomLeftRadius | BorderBottomRightRadius
                        | BorderStartStartRadius | BorderStartEndRadius
                        | BorderEndStartRadius | BorderEndEndRadius);
                    if radius {
                        doc.get_node(id).is_none_or(|node| node.style.rounded_corners_affect_geometry())
                    } else {
                        animation_property_affects_layout(prop)
                    }
                })
                .cloned()
                .collect::<Vec<_>>();
            (!values.is_empty()).then_some((id, values))
        })
        .collect()
}

pub(crate) fn animation_property_affects_layout(prop: &str) -> bool {
    if animation_property_is_transform(prop) {
        return false;
    }
    if crate::css::fill_stroke::is_property(crate::css::properties::resolve(prop)) {
        return false;
    }
    !matches!(
        prop,
        "opacity"
            | "perspective-origin"
            | "transform"
            | "filter"
            | "backdrop-filter"
            | "visibility"
            | "color"
            | "accent-color"
            | "image-rendering"
            | "slider-orientation"
            | "background"
            | "background-color"
            | "background-position"
            | "background-position-x"
            | "background-position-y"
            | "clip-path"
            | "border-color"
            | "border-top-color"
            | "border-right-color"
            | "border-bottom-color"
            | "border-left-color"
            | "outline-color"
            | "text-decoration-color"
            | "-webkit-text-stroke"
            | "-webkit-text-stroke-width"
            | "-webkit-text-stroke-color"
            | "-webkit-text-fill-color"
            | "paint-order"
            | "box-shadow"
            | "text-shadow"
            | "fill"
            | "fill-opacity"
            | "stroke"
            | "stroke-opacity"
            | "stroke-width"
            | "stroke-dasharray"
            | "stroke-dashoffset"
            | "stop-color"
            | "stop-opacity"
            | "flood-color"
            | "flood-opacity"
    )
}

pub(crate) fn animation_property_is_transform(prop: &str) -> bool {
    matches!(
        prop,
        "transform" | "-webkit-transform" | "-moz-transform" | "-ms-transform"
            | "translate" | "rotate" | "scale" | "transform-origin" | "transform-box"
    )
}

#[cfg(test)]
mod tests {
    use super::animation_property_affects_layout;

    #[test]
    fn fill_stroke_animation_channels_do_not_request_geometry() {
        for &id in crate::css::properties::PROPERTY_IDS {
            if let Some(definition) = crate::css::fill_stroke::property_def(id) {
                assert!(!animation_property_affects_layout(definition.name), "{}", definition.name);
            }
        }
        assert!(animation_property_affects_layout("font-size"));
        assert!(animation_property_affects_layout("width"));
    }

    #[test]
    fn text_stroke_var_sparse_tracks_discover_only_the_expanded_underlying_properties() {
        use super::*;
        let doc = crate::parse_html("<div id=a style='font-size:20px;color:red;\
            -webkit-text-stroke:1px red;--paint:calc(.2em + 1px) blue'></div>");
        let node = doc.get_box_by_id(doc.get_element_by_id("a").unwrap()).unwrap();
        let frames = std::sync::Arc::new(crate::css::extract_keyframes(
            "@keyframes paint{50%{-webkit-text-stroke:var(--paint)}}")["paint"].clone());
        let mut cache = AnimationUnderlyingCache::default();
        let (underlying, prepared) = animation_underlying_sample(&mut cache, node, None, &frames);
        assert_eq!(underlying.len(), 2);
        assert!(underlying.contains_key("-webkit-text-stroke-width"));
        assert!(underlying.contains_key("-webkit-text-stroke-color"));
        assert!(!underlying.contains_key("-webkit-text-stroke"));
        let mut stops = keyframes_with_synthesized_endpoints(prepared.as_ref().unwrap(), &underlying);
        assert_eq!(stops.iter().map(|stop| stop.offset).collect::<Vec<_>>(), vec![0.0, 0.5, 1.0]);
        resolve_keyframe_values_for_element(&mut stops, node, 16.0, 800.0, 600.0, None);
        for (t, width) in [(0.0, "1px"), (0.25, "5px"), (0.75, "1px"), (1.0, "1px")] {
            let sample: HashMap<_, _> = interpolate_keyframe_stops(&stops, t).into_iter().collect();
            assert_eq!(sample["-webkit-text-stroke-width"], width, "{t}");
            if t == 0.25 || t == 0.75 {
                assert_eq!(crate::css::parse_color(&sample["-webkit-text-stroke-color"]), Some(Color::rgb(128, 0, 128)));
            }
        }
    }

    #[test]
    fn text_stroke_var_preparation_cache_reuses_live_owners_and_refreshes_changed_variables() {
        use super::*;
        use std::sync::Arc;
        let mut style = Arc::new(ComputedStyle::default());
        apply_property(Arc::make_mut(&mut style), "--paint", "2px red");
        let frames = Arc::new(crate::css::extract_keyframes(
            "@keyframes paint{to{-webkit-text-stroke:var(--paint)}}")["paint"].clone());
        let mut cache = AnimationUnderlyingCache::default();
        let first = cache.sample(&style, &frames, None).1.unwrap();
        for _ in 0..8 {
            let (underlying, prepared) = cache.sample(&style, &frames, None);
            assert!(matches!(underlying, std::borrow::Cow::Borrowed(_)));
            assert!(Arc::ptr_eq(prepared.as_ref().unwrap(), &first));
        }
        assert_eq!(cache.serialized_properties, 2);
        let previous_style = style.clone();
        apply_property(Arc::make_mut(&mut style), "--paint", "4px blue");
        let second = cache.sample(&style, &frames, None).1.unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(second[0].properties.iter().any(|(name, value)| name == "-webkit-text-stroke-width" && value == "4px"));
        assert!(Arc::ptr_eq(&cache.sample(&previous_style, &frames, None).1.unwrap(), &first));
        let plain = Arc::new(vec![KeyframeStop { offset: 1.0, timing_fn: None,
            properties: vec![("opacity".into(), ".5".into())] }]);
        assert!(cache.sample(&style, &plain, None).1.is_none());
        assert!(cache.bytes <= UNDERLYING_CACHE_BYTES);
    }

    #[test]
    fn text_stroke_var_runtime_samples_delay_active_and_forwards_fill_with_missing_endpoints() {
        use super::*;
        let mut doc = crate::parse_html("<style>@keyframes paint{50%{-webkit-text-stroke:var(--paint)}}\
            #a{font-size:20px;color:red;-webkit-text-stroke:1px red;--paint:5px blue;\
            animation:paint 1000ms linear 200ms both}</style><div id=a>Text</div>");
        let id = doc.get_element_by_id("a").unwrap();
        let start = std::time::Instant::now();
        doc.sync_animations(start);
        assert_eq!(doc.active_animations.len(), 1);
        for (millis, width, color) in [(0, "1px", Color::rgb(255, 0, 0)),
            (500, "5px", Color::rgb(102, 0, 153)),
            (900, "5px", Color::rgb(102, 0, 153)),
            (1000, "1px", Color::rgb(153, 0, 102)),
            (1300, "1px", Color::rgb(255, 0, 0))] {
            doc.tick_animations(start + std::time::Duration::from_millis(millis));
            let sample: HashMap<_, _> = doc.animation_overrides[&id].iter().cloned().collect();
            assert_eq!(sample["-webkit-text-stroke-width"], width, "{millis}");
            assert_eq!(crate::css::parse_color(&sample["-webkit-text-stroke-color"]), Some(color), "{millis}");
            assert!(!sample.contains_key("-webkit-text-stroke"));
        }
    }

    #[test]
    fn text_stroke_animation_resolves_element_colors_variables_and_width_math() {
        use super::*;
        let doc = crate::parse_html("<div id=a style='font-size:20px;color:red;--width:calc(.2em + 1px);--fill:blue'></div>");
        let node = doc.get_box_by_id(doc.get_element_by_id("a").unwrap()).unwrap();
        let mut stops = vec![KeyframeStop {
            offset: 1.0, timing_fn: None,
            properties: vec![
                ("-webkit-text-stroke-width".into(), "var(--width)".into()),
                ("-webkit-text-stroke-color".into(), "currentcolor".into()),
                ("-webkit-text-fill-color".into(), "var(--fill)".into()),
            ],
        }];
        resolve_keyframe_values_for_element(&mut stops, node, 16.0, 800.0, 600.0, None);
        let values: HashMap<_, _> = stops[0].properties.iter().cloned().collect();
        assert_eq!(values["-webkit-text-stroke-width"], "5px");
        assert_eq!(values["-webkit-text-stroke-color"], "currentcolor");
        let context = node_transform_sample_context(node, 16.0, 800.0, 600.0);
        let sampled = interpolate_property_value_with_context("-webkit-text-stroke-color",
            &values["-webkit-text-stroke-color"], &values["-webkit-text-stroke-color"], 0.5, &context);
        assert_eq!(crate::css::parse_color(&sampled), Some(Color::rgb(255, 0, 0)));
        assert_eq!(crate::css::parse_color(&values["-webkit-text-fill-color"]), Some(Color::rgb(0, 0, 255)));
    }

    #[test]
    fn text_stroke_animation_missing_endpoint_uses_underlying_paint_snapshot() {
        use super::*;
        let mut style = ComputedStyle::default();
        style.color = Color::rgb(255, 0, 0);
        style.rare_mut().text_stroke_width = CssLength::Px(1.0);
        let underlying = extract_animation_style_for(&style, |property|
            property == "-webkit-text-stroke-width" || property == "-webkit-text-fill-color");
        let stops = keyframes_with_synthesized_endpoints(&[KeyframeStop {
            offset: 1.0, timing_fn: None,
            properties: vec![("-webkit-text-stroke-width".into(), "5px".into()),
                ("-webkit-text-fill-color".into(), "rgba(0,0,255,1)".into())],
        }], &underlying);
        assert_eq!(stops.len(), 2);
        let sample: HashMap<_, _> = interpolate_keyframe_stops(&stops, 0.5).into_iter().collect();
        assert_eq!(sample["-webkit-text-stroke-width"], "5px");
        assert_eq!(crate::css::parse_color(&sample["-webkit-text-fill-color"]), Some(Color::rgb(128, 0, 128)));
    }

    #[test]
    fn text_stroke_animation_transitions_are_paint_only_and_discrete_when_allowed() {
        use super::*;
        for property in ["-webkit-text-stroke", "-webkit-text-stroke-width",
            "-webkit-text-stroke-color", "-webkit-text-fill-color"] {
            assert!(!animation_property_affects_layout(property), "{property}");
            assert!(!animation_property_is_transform(property), "{property}");
        }
        let transition = TransitionState {
            property: "-webkit-text-stroke-width".into(), from_value: "1px".into(), to_value: "5px".into(),
            reversing_adjusted_start_value: "1px".into(), reversing_shortening_factor: 1.0,
            start_time: std::time::Instant::now(), duration_ms: 1000.0, delay_ms: 0.0,
            timing_fn: EasingFn::Linear, allow_discrete: true, start_event_fired: false,
        };
        let context = TransformSampleContext::default();
        assert_eq!(transition_value_at_progress(&transition, 0.499, &context), "1px");
        assert_eq!(transition_value_at_progress(&transition, 0.5, &context), "5px");
    }

    #[test]
    fn detailed_animation_sample_preserves_bool_and_classifies_removed_owners() {
        let mut doc = crate::parse_html("<!doctype html><div id=paint></div><div id=transform></div>");
        let paint = doc.get_element_by_id("paint").unwrap();
        let transform = doc.get_element_by_id("transform").unwrap();
        doc.animation_overrides = std::collections::HashMap::from([
            (paint, vec![("opacity".into(), "0.5".into())]),
            (transform, vec![("transform".into(), "translateX(20px)".into())]),
        ]);
        let mut legacy = doc.clone();
        let now = std::time::Instant::now();
        let sample = doc.tick_animations_with_changed_owners(now);
        assert_eq!(sample.changed, legacy.tick_animations(now));
        assert!(sample.changed);
        assert_eq!(sample.changed_owners, std::collections::HashMap::from([(paint, false), (transform, true)]));
        assert_eq!(doc.animation_overrides, legacy.animation_overrides);
        assert_eq!(doc.needs_animation_frame, legacy.needs_animation_frame);
        let unchanged = doc.tick_animations_with_changed_owners(now);
        assert!(!unchanged.changed);
        assert!(unchanged.changed_owners.is_empty());
    }

    #[test]
    fn keyframe_indexed_lookup_skips_siblings_and_rejects_stale_paths() {
        let mut html = String::from("<main>");
        for _ in 0..1024 { html.push_str("<div><span>unrelated</span></div>"); }
        html.push_str("<section><div id=target></div></section></main>");
        let mut doc = crate::html::parse_html(&html);
        doc.rebuild_node_index();
        let id = doc.get_element_by_id("target").unwrap();
        let expected = super::find_node_by_id(&doc.root, id).unwrap() as *const _;
        super::KEYFRAME_TREE_VISITS.with(|count| count.set(0));
        for _ in 0..240 {
            let actual = super::indexed_keyframe_sample_node(&doc.root, &doc.node_index, id).unwrap();
            assert_eq!(actual as *const _, expected);
            let context = super::transform_sample_context(&doc.root, &doc.node_index, id, 800.0, 600.0);
            assert_eq!(context.reference_w, actual.layout.border_rect.w);
            assert_eq!(context.lengths.viewport_w, 800.0);
        }
        assert_eq!(super::KEYFRAME_TREE_VISITS.with(std::cell::Cell::get), 0);
        for path in [vec![], vec![u32::MAX]] {
            doc.node_index.insert(id, path);
            super::KEYFRAME_TREE_VISITS.with(|count| count.set(0));
            let actual = super::indexed_keyframe_sample_node(&doc.root, &doc.node_index, id).unwrap();
            assert_eq!(actual as *const _, expected);
            assert!(super::KEYFRAME_TREE_VISITS.with(std::cell::Cell::get) > 1024);
            assert_eq!(doc.get_node(id).unwrap() as *const _, expected);
        }
        doc.node_index.clear();
        assert_eq!(super::indexed_keyframe_sample_node(&doc.root, &doc.node_index, id).unwrap() as *const _, expected);
        assert!(super::indexed_keyframe_sample_node(&doc.root, &doc.node_index, u32::MAX).is_none());
    }

    #[test]
    fn keyframe_indexed_lookup_preserves_light_tree_after_topology_mutation() {
        let mut doc = crate::html::parse_html(
            "<main id=parent><div id=target></div><section id=host></section></main>");
        let parent = doc.get_element_by_id("parent").unwrap();
        let target = doc.get_element_by_id("target").unwrap();
        let host = doc.get_element_by_id("host").unwrap();
        doc.rebuild_node_index();
        doc.find_webcore_mut(parent).unwrap().children.reverse();
        let expected = super::find_node_by_id(&doc.root, target).unwrap();
        let actual = super::indexed_keyframe_sample_node(&doc.root, &doc.node_index, target).unwrap();
        assert!(std::ptr::eq(actual, expected));
        let moved = {
            let parent = doc.find_webcore_mut(parent).unwrap();
            let position = parent.children.iter().position(|child| child.node_id == target).unwrap();
            parent.children.remove(position)
        };
        doc.attach_shadow(host, crate::types::ShadowMode::Open).unwrap();
        doc.find_webcore_mut(host).unwrap().shadow_root.as_mut().unwrap().children.push(moved);
        assert!(super::indexed_keyframe_sample_node(&doc.root, &doc.node_index, target).is_none());
        assert_eq!(doc.get_node(target).unwrap().node_id, target);
        doc.find_webcore_mut(host).unwrap().shadow_root.as_mut().unwrap().children.clear();
        assert!(super::indexed_keyframe_sample_node(&doc.root, &doc.node_index, target).is_none());
        assert!(doc.get_node(target).is_none());
    }

    #[test]
    fn keyframe_indexed_lookup_preserves_anonymous_root_matching() {
        let mut root = crate::types::WebCore::new("div");
        root.node_id = 0;
        let mut child = crate::types::WebCore::new("span");
        child.node_id = 0;
        root.children.push(child);
        let index = std::collections::HashMap::from([(0, vec![0])]);
        assert!(std::ptr::eq(
            super::indexed_keyframe_sample_node(&root, &index, 0).unwrap(), &root));
    }

    #[test]
    fn keyframe_indexed_lookup_keeps_slot_projection_outside_light_target_lookup() {
        let mut doc = crate::html::parse_html(
            "<div id=host><span id=target slot=item>Slotted</span></div>");
        let host = doc.get_element_by_id("host").unwrap();
        let target = doc.get_element_by_id("target").unwrap();
        doc.find_webcore_mut(target).unwrap().layout.border_rect = crate::types::Rect::new(10.0, 20.0, 100.0, 30.0);
        doc.attach_shadow(host, crate::types::ShadowMode::Open).unwrap();
        doc.set_shadow_inner_html(host, "<slot name=item></slot><slot name=item></slot>");
        let node = doc.find_webcore_mut(host).unwrap();
        node.resolve_slots(400.0, 300.0);
        let mut projected_count = 0;
        for slot in &mut node.shadow_root.as_mut().unwrap().children {
            for projected in &mut slot.children {
                if projected.node_id == target {
                    projected.layout.border_rect = crate::types::Rect::new(90.0, 120.0, 20.0, 60.0);
                    projected_count += 1;
                }
            }
        }
        assert!(projected_count > 0);
        doc.rebuild_node_index();
        let reference = super::find_node_by_id(&doc.root, target).unwrap();
        let indexed = super::indexed_keyframe_sample_node(&doc.root, &doc.node_index, target).unwrap();
        assert!(std::ptr::eq(reference, indexed));
        let context = super::transform_sample_context(&doc.root, &doc.node_index, target, 400.0, 300.0);
        assert_eq!(context.reference_w, 100.0);
        assert_eq!(context.reference_h, 30.0);
    }

    fn sample_with_lookup_mode(doc: &mut crate::types::Document, now: std::time::Instant,
        legacy: bool) -> (bool, usize) {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) { super::LEGACY_KEYFRAME_LOOKUPS.with(|flag| flag.set(false)); }
        }
        let _reset = Reset;
        super::LEGACY_KEYFRAME_LOOKUPS.with(|flag| flag.set(legacy));
        super::KEYFRAME_LOOKUPS.with(|count| count.set(0));
        let changed = doc.tick_animations(now);
        (changed, super::KEYFRAME_LOOKUPS.with(std::cell::Cell::get))
    }

    #[test]
    fn keyframe_borrowed_node_matches_legacy_samples_events_and_dirty_state() {
        assert_underlying_cache_runtime_parity();
    }

    #[test]
    fn animation_underlying_cache_matches_legacy_resize_font_events_and_keyframe_mutations() {
        assert_underlying_cache_runtime_parity();
    }

    #[test]
    fn animation_underlying_cache_sync_releases_unused_maps_but_keeps_finished_fill() {
        let mut doc = crate::html::parse_html(
            "<style>@keyframes fade{to{opacity:.2}}#target{animation:fade .1s linear both}</style><div id=target></div>");
        crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
        assert_eq!(doc.active_animations.len(), 1);
        let start = doc.active_animations[0].start_time;
        doc.tick_animations(start + std::time::Duration::from_millis(50));
        assert!(!doc.animation_underlying_cache.entries.is_empty());
        let geometry = doc.clone_for_geometry();
        assert!(geometry.animation_underlying_cache.entries.is_empty());
        assert_eq!(geometry.animation_underlying_cache.bytes, 0);
        doc.tick_animations(start + std::time::Duration::from_millis(150));
        assert!(doc.active_animations.is_empty());
        assert_eq!(doc.finished_animations.len(), 1);
        doc.sync_animations(start + std::time::Duration::from_millis(160));
        assert!(!doc.animation_underlying_cache.entries.is_empty());
        assert_eq!(doc.finished_animations.len(), 1);
        let id = doc.get_element_by_id("target").unwrap();
        crate::css::apply_property(std::sync::Arc::make_mut(&mut doc.find_webcore_mut(id).unwrap().style),
            "animation", "none");
        doc.sync_animations(start + std::time::Duration::from_millis(170));
        assert!(doc.active_animations.is_empty());
        assert!(doc.finished_animations.is_empty());
        assert!(doc.animation_underlying_cache.entries.is_empty());
        assert_eq!(doc.animation_underlying_cache.entries.capacity(), 0);
        assert_eq!(doc.animation_underlying_cache.fifo.capacity(), 0);
        assert_eq!(doc.animation_underlying_cache.bytes, 0);
    }

    fn assert_underlying_cache_runtime_parity() {
        let html = "<style>@keyframes move{to{transform:translateX(50%);transform-origin:var(--origin);opacity:.3;width:120px}}@keyframes add{to{opacity:.2}}@keyframes held{to{opacity:.4}}#target{width:80px;height:30px;--origin:25% 20%;animation:move .2s linear .1s 2 both,add .2s linear .1s 2 both,held 1s linear paused;animation-composition:replace,add,replace}</style><div id=target></div>";
        let make = || {
            let mut doc = crate::html::parse_html(html);
            crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
            assert!(!doc.active_animations.is_empty());
            doc
        };
        let mut fused = make();
        let mut legacy = make();
        let start = std::time::Instant::now();
        type Log = std::sync::Arc<std::sync::Mutex<Vec<(String, String, f64)>>>;
        let attach = |doc: &mut crate::types::Document| -> Log {
            let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let id = doc.get_element_by_id("target").unwrap();
            for name in ["animationstart", "animationiteration", "animationend"] {
                let log = log.clone();
                doc.add_event_listener(id, name, Box::new(move |event, document| {
                    log.lock().unwrap().push((event.event_type.clone(), event.animation_name.clone(), event.elapsed_time));
                    if event.event_type == "animationstart" {
                        let node = document.find_webcore_mut(id).unwrap();
                        crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style),
                            "--origin", "75% 80%");
                    }
                }), Default::default());
            }
            for state in &mut doc.active_animations {
                state.start_time = start;
                state.paused_at = state.animation.play_state_paused.then_some(start);
            }
            log
        };
        let fused_events = attach(&mut fused);
        let legacy_events = attach(&mut legacy);
        let snapshot = |doc: &crate::types::Document| {
            let mut nodes = Vec::new();
            crate::types::Document::walk_all(&doc.root, &mut |node| {
                nodes.push((node.node_id, node.style.clone(), node.layout.layout_dirty,
                    node.layout.border_rect, node.layout.content_rect));
            });
            nodes
        };
        for millis in [0, 99, 100, 175, 250, 300, 501, 600] {
            if millis == 175 {
                for doc in [&mut fused, &mut legacy] {
                    doc.viewport_w = 520.0;
                    let id = doc.get_element_by_id("target").unwrap();
                    let node = doc.find_webcore_mut(id).unwrap();
                    node.layout.border_rect.w = 95.0;
                    crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style), "font-size", "21px");
                }
            }
            if millis == 250 {
                for doc in [&mut fused, &mut legacy] {
                    doc.viewport_w = 610.0;
                    doc.viewport_h = 350.0;
                    let id = doc.get_element_by_id("target").unwrap();
                    doc.find_webcore_mut(id).unwrap().layout.border_rect.w = 135.0;
                    // Root-relative resolution changes without changing the target style owner.
                    crate::css::apply_property(std::sync::Arc::make_mut(&mut doc.root.style), "font-size", "24px");
                }
            }
            if millis == 300 {
                for doc in [&mut fused, &mut legacy] {
                    let frames = doc.stylesheet.keyframes.get_mut("move").unwrap();
                    let frames = std::sync::Arc::make_mut(frames);
                    let (_, value) = frames.iter_mut().flat_map(|stop| &mut stop.properties)
                        .find(|(name, _)| name == "transform").unwrap();
                    *value = "translateX(75%)".into();
                }
            }
            let serialized_before = fused.animation_underlying_cache.serialized_properties;
            let now = start + std::time::Duration::from_millis(millis);
            let (actual, fused_lookups) = sample_with_lookup_mode(&mut fused, now, false);
            let (expected, legacy_lookups) = sample_with_lookup_mode(&mut legacy, now, true);
            assert_eq!(actual, expected, "changed at {millis}");
            assert_eq!(fused.animation_overrides, legacy.animation_overrides, "sample at {millis}");
            assert_eq!(fused.needs_animation_frame, legacy.needs_animation_frame);
            assert_eq!(snapshot(&fused), snapshot(&legacy), "style/geometry/dirty at {millis}");
            assert_eq!(*fused_events.lock().unwrap(), *legacy_events.lock().unwrap());
            assert!(fused_lookups <= legacy_lookups);
            if millis == 250 {
                assert_eq!(fused.animation_underlying_cache.serialized_properties, serialized_before,
                    "fresh viewport/root font/geometry resolution must reuse specified-value serialization");
            }
        }
        assert!(!fused_events.lock().unwrap().is_empty());
    }

    #[test]
    fn keyframe_borrowed_node_reduces_three_lookups_to_one_including_missing_nodes() {
        for missing in [false, true] {
            let mut doc = crate::html::parse_html(
                "<style>@keyframes fade{to{opacity:.2}}#target{animation:fade 1s linear both}</style><div id=target></div>");
            crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
            assert_eq!(doc.active_animations.len(), 1);
            if missing { doc.active_animations[0].element_id = u32::MAX; }
            let start = doc.active_animations[0].start_time;
            for millis in [500, 1500] {
                let now = start + std::time::Duration::from_millis(millis);
                let (_, count) = sample_with_lookup_mode(&mut doc, now, false);
                let overrides = doc.animation_overrides.clone();
                let running = doc.needs_animation_frame;
                assert_eq!(count, 1);
                let (repeated_changed, count) = sample_with_lookup_mode(&mut doc, now, true);
                assert!(!repeated_changed);
                assert_eq!(count, 3);
                assert_eq!(doc.animation_overrides, overrides);
                assert_eq!(doc.needs_animation_frame, running);
            }
        }
    }

    #[test]
    fn radius_animation_layout_depends_on_float_exclusion_shape() {
        let mut doc = crate::html::parse_html("<div id=target></div>");
        let id = doc.get_element_by_id("target").unwrap();
        let radii = [
            "border-radius", "border-top-left-radius", "border-top-right-radius",
            "border-bottom-left-radius", "border-bottom-right-radius",
            "border-start-start-radius", "border-start-end-radius",
            "border-end-start-radius", "border-end-end-radius",
        ];
        let props: Vec<_> = radii.iter().map(|name| (name.to_string(), "20px".into())).collect();
        let overrides = std::collections::HashMap::from([(id, props.clone())]);
        assert!(super::layout_animation_values(&overrides, &doc).is_empty());
        std::sync::Arc::make_mut(&mut crate::dom::find_box_mut(&mut doc.root, id).unwrap().style).float = crate::types::Float::Left;
        assert!(super::layout_animation_values(&overrides, &doc).is_empty());
        std::sync::Arc::make_mut(&mut crate::dom::find_box_mut(&mut doc.root, id).unwrap().style).shape_outside = "border-box".into();
        assert_eq!(super::layout_animation_values(&overrides, &doc)[&id], props);
        let missing = std::collections::HashMap::from([(u32::MAX, props.clone())]);
        assert_eq!(super::layout_animation_values(&missing, &doc)[&u32::MAX], props);
        let mixed = std::collections::HashMap::from([(id, vec![
            ("width".into(), "100px".into()),
            ("transform".into(), "translateX(10px)".into()),
            ("color".into(), "red".into()),
        ])]);
        assert_eq!(super::layout_animation_values(&mixed, &doc)[&id], vec![("width".into(), "100px".into())]);
    }

    #[test]
    fn clip_path_animation_only_changes_paint() {
        assert!(!animation_property_affects_layout("clip-path"));
        assert!(!animation_property_affects_layout("transform"));
        assert!(!animation_property_affects_layout("perspective-origin"));
        assert!(!animation_property_affects_layout("-webkit-transform"));
        assert!(!animation_property_affects_layout("-ms-transform"));
        for property in ["translate", "rotate", "scale", "transform-origin", "transform-box"] {
            assert!(!animation_property_affects_layout(property), "{property}");
        }
        assert!(animation_property_affects_layout("width"));
    }
}
