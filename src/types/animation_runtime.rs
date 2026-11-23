//! Driving CSS animations and transitions over time.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::events::DomEvent;
use crate::dom::*;
use crate::html::*;
use crate::layout::LayoutEngine;
use std::collections::{HashMap, HashSet};

/// Internal frame metadata. It follows the actual property samples for an owner
/// so it can be removed from borrowed CSSOM and debug sample slices.
pub(crate) const DELAYED_TRANSFORM_HINT: &str = "\0delayed-transform-hint";

pub(crate) fn samples_have_delayed_transform_hint(samples: &[(String, String)]) -> bool {
    samples.last().is_some_and(|(name, _)| name == DELAYED_TRANSFORM_HINT)
}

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
            composition: None,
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

/// The time a scroll-driven animation's whole timeline spans: its delay and
/// all iterations (an infinite count spans one).
fn scroll_timeline_span_ms(anim: &ParsedAnimation) -> f32 {
    let count = if anim.iteration_count.is_finite() { anim.iteration_count } else { 1.0 };
    (anim.delay_ms + anim.duration_ms * count).max(0.0)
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
    // Web Animations 1 §4.6.4.1: playing backwards, a local time exactly at
    // the before-active boundary is in the before phase and one exactly at
    // the active-after boundary is still active.
    let backwards = state.has_effect() && state.backwards();
    let phase = if delayed_ms < 0.0 || (backwards && delayed_ms <= 0.0) {
        Before
    } else if delayed_ms > duration || (!backwards && delayed_ms >= duration) {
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

pub(super) fn transition_event(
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

pub(super) fn transition_cancel_event(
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

/// The pseudo-element a materialized generated node stands for, when CSS
/// effects on it report to an originating element.
fn pseudo_effect_role(tag: &str) -> Option<&'static str> {
    match tag {
        "::before" => Some("::before"),
        "::after" => Some("::after"),
        "::marker" => Some("::marker"),
        _ => None,
    }
}

/// The originating element for generated children of `node`: `node` itself
/// unless it is an anonymous wrapper or a generated box, which keep `owner`.
fn pseudo_effect_child_owner(node: &WebCore, owner: u32) -> u32 {
    if node.tag.starts_with("anonymous") || node.tag.starts_with("::") || node.tag.starts_with('#') {
        owner
    } else {
        node.node_id
    }
}

/// CSS Animations 2 §2.2 orders generated targets with the originating
/// element, before its element children.
fn css_animation_composite_target(owners: &HashMap<u32, (u32, &'static str)>, target: u32) -> (u32, u8) {
    match owners.get(&target) {
        Some(&(owner, "::marker")) => (owner, 1),
        Some(&(owner, "::before")) => (owner, 2),
        Some(&(owner, "::after")) => (owner, 4),
        Some(&(owner, _)) => (owner, 3),
        None => (target, 0),
    }
}

/// css-animations-1 §4.2 / css-transitions-1 §6.1: an event for a
/// pseudo-element's effect targets its originating element, with
/// `pseudoElement` naming the pseudo-element.
fn retarget_pseudo_effect_event(owners: &HashMap<u32, (u32, &'static str)>, event: &mut DomEvent) {
    if let Some(&(owner, role)) = owners.get(&event.target) {
        event.target = owner;
        event.pseudo_element = role.to_string();
    }
}

/// An event of an animation on a view transition pseudo-element goes to its
/// originating element, with `pseudoElement` naming the generated target
/// (css-view-transitions-1 §3.2, css-animations-1 §4.1).
fn retarget_view_transition_event(doc: &Document, event: &mut DomEvent) {
    if !crate::dom::events::is_view_transition_pseudo(event.target) { return; }
    let Some(selector) = crate::css::view_transition::pseudo_selector(doc, event.target) else { return };
    let Some(owner) = crate::css::view_transition::pseudo_target_owner(doc, event.target) else { return };
    event.target = owner;
    event.pseudo_element = selector;
}

/// A `display: none` element still renders while an `allow-discrete`
/// `display` transition carries it out of a rendered state: the before-change
/// style was rendered, or such a transition is already running.
fn transition_keeps_display_rendered(node: &WebCore, previous: Option<&std::sync::Arc<ComputedStyle>>,
    running: Option<&Vec<TransitionState>>) -> bool
{
    node.style.rare().transitions.iter().any(|tr| tr.allow_discrete
        && transition_property_matches_for(&tr.property, "display", &node.style))
        && (previous.is_some_and(|style| style.box_.display != Display::None)
            || running.is_some_and(|states| states.iter().any(|state| state.property == "display")))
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
    // Shadow-tree elements animate too (css-scoping-1 §3.5). The light walk
    // goes first: a projected slot copy shares its light original's id, and
    // the original is the element.
    node.shadow_root.as_deref().and_then(|shadow| shadow.children.iter()
        .filter(|child| !crate::types::is_projected_slot_subtree(child)).find_map(|child| find_node_by_id(child, id)))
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
        current_color: Some(node.style.text.color),
        reference_w: node.layout.border_rect.w,
        reference_h: node.layout.border_rect.h,
        viewport_axes: ViewportAxes::from(node.style.text.writing_mode),
        lengths: TransformCtx {
            font_px: node.style.font_size_px(root_font_px, root_font_px),
            root_font_px,
            viewport_w,
            viewport_h,
        },
    }
}

fn viewport_transition_lengths(style: &ComputedStyle) -> impl Iterator<Item = (&'static str, &CssLength)> {
    let b = &style.box_;
    let spacing = &style.spacing;
    [
        ("width", &b.width), ("height", &b.height),
        ("min-width", &b.min_width), ("min-height", &b.min_height),
        ("max-width", &b.max_width), ("max-height", &b.max_height),
        ("top", &b.top), ("right", &b.right), ("bottom", &b.bottom), ("left", &b.left),
        ("margin-top", &spacing.margin_top), ("margin-right", &spacing.margin_right),
        ("margin-bottom", &spacing.margin_bottom), ("margin-left", &spacing.margin_left),
        ("padding-top", &spacing.padding_top), ("padding-right", &spacing.padding_right),
        ("padding-bottom", &spacing.padding_bottom), ("padding-left", &spacing.padding_left),
    ].into_iter().filter(|(property, length)| {
        crate::css::calc::length_needs_viewport_context(length)
            && style.rare().transitions.iter().any(|definition|
                transition_property_matches_for(&definition.property, property, style))
    })
}

/// These computed values can change even if the owner retains its style Arc.
#[inline(never)]
pub(crate) fn transition_style_reads_viewport(style: &ComputedStyle) -> bool {
    viewport_transition_lengths(style).next().is_some()
}

fn transition_target_sample(node: &WebCore, root_font_px: f32, viewport_w: f32,
    viewport_h: f32) -> (HashMap<String, String>, TransformSampleContext)
{
    let context = node_transform_sample_context(node, root_font_px, viewport_w, viewport_h);
    let mut values = extract_transitionable(node);
    for (property, original) in viewport_transition_lengths(&node.style) {
        let mut computed = original.clone();
        computed.bind_viewport_axes(context.viewport_axes);
        // The boxes store live viewport units to reuse cascaded styles.
        // Capture the computed value for this style event, retaining any
        // percentage component for the property's eventual containing box.
        crate::css::calc::compute_length_percentage(&mut computed, &|length|
            length.resolve_vp(context.lengths.font_px, 0.0, root_font_px, viewport_w, viewport_h));
        if let CssLength::Px(value) = &mut computed
            && (property.ends_with("width") || property.ends_with("height") || property.starts_with("padding-"))
        {
            *value = value.max(0.0);
        }
        if let Some(value) = values.get_mut(property) {
            *value = crate::html::serializer::serialize_length(&computed);
        }
    }
    // A custom property is sampled only when a definition names it
    // (`transition_property_matches`: `all` leaves custom properties out).
    for definition in node.style.rare().transitions.iter().filter(|definition| definition.property.starts_with("--")) {
        if let Some(value) = node.style.custom_props.get(&definition.property) {
            values.insert(definition.property.clone(), value.clone());
        }
    }
    // css-position-4 §3.4: `overlay` is not in the style; its value is the
    // UA's, from top-layer state. Sampled for top-layer elements and for
    // elements whose transitions select it.
    if node.top_layer_kind.is_some() || node.style.rare().transitions.iter()
        .any(|definition| transition_property_matches(&definition.property, "overlay"))
    {
        let auto = node.top_layer_kind.is_some_and(|kind| !kind.is_closing());
        values.insert("overlay".to_string(), if auto { "auto" } else { "none" }.to_string());
    }
    for property in ["transform-origin", "perspective-origin"] {
        if let Some(value) = values.get_mut(property)
            && let Some(computed) = computed_origin_sample(property, value, &context)
        {
            *value = computed;
        }
    }
    (values, context)
}

#[cfg(test)]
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

/// Whether canonical `sync_transitions` would start no transition for `node`
/// against `history`, for a document without running transitions. Values of
/// properties no `transition-property` selects only refresh the history.
pub(crate) fn transition_target_starts_nothing(node: &WebCore, candidate: &Document,
    history: &Document, history_id: u32) -> bool
{
    let Some(previous) = history.prev_styles.get(&history_id) else { return false; };
    let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
    let root_font_px = candidate.root.style.font_size_px(initial, initial);
    let (values, _) = transition_target_sample(node, root_font_px,
        candidate.viewport_w, candidate.viewport_h);
    if &values == previous { return true; }
    let definitions = &node.style.rare().transitions;
    // A custom property's value or unset state takes `sync_transitions`.
    if definitions.iter().any(|definition| definition.property.starts_with("--")) { return false; }
    values.iter().all(|(property, current)| {
        let Some(index) = selected_transition_definition_for(property, definitions, &node.style) else { return true; };
        let before = previous.get(property).cloned().or_else(|| history.transition_style_refs
            .get(&history_id)
            .and_then(|style| super::animation_helpers::transition_before_change_value(style, property)));
        let Some(before) = before else { return true; };
        let definition = &definitions[index];
        before == *current
            || definition.duration_ms.max(0.0) + definition.delay_ms <= 0.0
            || (transition_pair_is_discrete(&candidate.stylesheet, property, &before, current)
                && !definition.allow_discrete)
    })
}

/// Whether `from → to` of `property` has no interpolation; a custom
/// property's follows its registration.
fn transition_pair_is_discrete(stylesheet: &crate::css::Stylesheet, property: &str, from: &str, to: &str) -> bool {
    if property.starts_with("--") {
        super::custom_property_animation::custom_values_are_discrete(stylesheet, property, from, to)
    } else {
        transition_values_are_discrete(property, from, to)
    }
}

#[cfg(test)]
fn selected_transition_definition(property: &str, definitions: &[ParsedTransition]) -> Option<usize> {
    selected_transition_definition_for(property, definitions, &ComputedStyle::default())
}

/// The last definition selecting `property`, with logical requests mapped
/// through `style`'s writing mode and direction.
pub(super) fn selected_transition_definition_for(property: &str, definitions: &[ParsedTransition],
    style: &ComputedStyle) -> Option<usize>
{
    if !crate::css::property_defs::get(crate::css::properties::resolve(property)).longhands.is_empty() {
        return None;
    }
    definitions.iter().rposition(|definition|
        transition_property_matches_for(&definition.property, property, style))
}

#[cfg(test)]
mod selected_transition_definition_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn whitespace_transition_shorthands_select_only_their_owned_leaves() {
        let definitions = [
            ParsedTransition { property: "white-space".into(), ..Default::default() },
            ParsedTransition { property: "text-wrap".into(), ..Default::default() },
            ParsedTransition { property: "text-wrap-style".into(), ..Default::default() },
        ];
        assert_eq!(selected_transition_definition("white-space", &definitions), None);
        assert_eq!(selected_transition_definition("text-wrap", &definitions), None);
        assert_eq!(selected_transition_definition("white-space-collapse", &definitions), Some(0));
        assert_eq!(selected_transition_definition("text-wrap-mode", &definitions), Some(1));
        assert_eq!(selected_transition_definition("text-wrap-style", &definitions), Some(2));
        assert_eq!(selected_transition_definition("text-wrap-style", &definitions[..1]), None);
        assert_eq!(selected_transition_definition("white-space-collapse", &definitions[1..]), None);
    }

    // Preserve the pre-extraction canonical expression independently of the new helper.
    fn original_selection<'a>(values: &'a HashMap<String, String>, definitions: &[ParsedTransition])
        -> Vec<(&'a str, &'a str, usize)> {
        let mut selected: Vec<_> = values.iter()
            .filter(|(property, _)| {
                crate::css::property_defs::get(crate::css::properties::resolve(property))
                    .longhands.is_empty()
            })
            .filter_map(|(property, value)| {
                definitions.iter().rposition(|definition|
                    transition_property_matches(&definition.property, property))
                    .map(|index| (property.as_str(), value.as_str(), index))
            }).collect();
        selected.sort_unstable_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(b.0)));
        selected
    }

    #[test]
    fn selected_transition_definition_matches_original_selection_and_order() {
        let requests = ["all", "none", "opacity", "width", "margin", "margin-left", "background-color"];
        for length in 0..=3u32 {
            for mut code in 0..requests.len().pow(length) {
                let mut definitions = Vec::new();
                for index in 0..length {
                    definitions.push(ParsedTransition {
                        property: requests[code % requests.len()].into(),
                        duration_ms: if index % 2 == 0 { 0.0 } else { 1000.0 },
                        delay_ms: 50.0, allow_discrete: index % 2 == 0,
                        ..Default::default()
                    });
                    code /= requests.len();
                }
                for reversed in [false, true] {
                    let mut entries = vec![("opacity", "0.5"), ("width", "160px"),
                        ("margin", "1px"), ("margin-left", "2px"), ("margin-top", "3px"),
                        ("background", "red"), ("background-color", "red"), ("display", "none")];
                    if reversed { entries.reverse(); }
                    let values: HashMap<String, String> = entries.into_iter()
                        .map(|(property, value)| (property.into(), value.into())).collect();
                    let expected = original_selection(&values, &definitions);
                    let mut actual: Vec<_> = values.iter().filter_map(|(property, value)|
                        selected_transition_definition(property, &definitions)
                            .map(|index| (property.as_str(), value.as_str(), index))).collect();
                    actual.sort_unstable_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(b.0)));
                    assert_eq!(actual, expected, "definitions={definitions:?}, reversed={reversed}");
                }
            }
        }
        let definitions = [ParsedTransition { property: "all".into(), ..Default::default() },
            ParsedTransition { property: "margin".into(), ..Default::default() },
            ParsedTransition { property: "margin-left".into(), ..Default::default() }];
        assert_eq!(selected_transition_definition("margin", &definitions), None);
        assert_eq!(selected_transition_definition("margin-left", &definitions), Some(2));
        assert_eq!(selected_transition_definition("margin-top", &definitions), Some(1));
        assert_eq!(selected_transition_definition("opacity", &definitions), Some(0));
    }

    #[test]
    fn selected_transition_definition_unselected_width_updates_history_without_transition() {
        let mut doc = crate::parse_html("<div id=target style='width:120px;opacity:1;transition:opacity 1s linear'>Text</div>");
        let id = doc.get_element_by_id("target").unwrap();
        assert_eq!(doc.find_webcore(id).unwrap().style.rare().transitions.len(), 1);
        let events = Arc::new(Mutex::new(Vec::new()));
        for name in ["transitionrun", "transitionstart", "transitionend", "transitioncancel"] {
            let events = events.clone();
            doc.add_event_listener(id, name, Box::new(move |_, _| {
                events.lock().unwrap().push(name);
            }), Default::default());
        }
        let now = std::time::Instant::now();
        doc.sync_transitions(now);
        assert!(doc.transition_states.is_empty());
        assert!(events.lock().unwrap().is_empty());
        let old_values = doc.prev_styles[&id].clone();
        let old_style = doc.transition_style_refs[&id].clone();
        Arc::make_mut(&mut doc.find_webcore_mut(id).unwrap().style).box_.width = CssLength::Px(160.0);
        let target = doc.find_webcore(id).unwrap().style.clone();
        assert!(!Arc::ptr_eq(&target, &old_style));
        assert!(!doc.has_active_animations());
        // Demonstrate the conservative mismatch without changing admission.
        assert!(!transition_target_matches_history(doc.find_webcore(id).unwrap(), &doc, &doc, id));
        let (current, _) = transition_target_sample(doc.find_webcore(id).unwrap(),
            doc.root_font_px(), doc.viewport_w, doc.viewport_h);
        let mut changed: Vec<_> = current.iter().filter(|(property, value)|
            old_values.get(*property) != Some(*value)).map(|(property, _)| property.as_str()).collect();
        changed.sort_unstable();
        assert_eq!(changed, ["width"]);
        let selected = original_selection(&current, &target.rare().transitions);
        assert_eq!(selected.iter().map(|(property, _, _)| *property).collect::<Vec<_>>(), ["opacity"]);
        doc.sync_transitions(now);
        assert!(doc.transition_states.is_empty());
        assert!(doc.animation_overrides.is_empty());
        assert!(events.lock().unwrap().is_empty());
        assert_eq!(doc.prev_styles[&id], current);
        assert_ne!(doc.prev_styles[&id], old_values);
        assert!(Arc::ptr_eq(&doc.transition_style_refs[&id], &target));
        assert!(transition_target_matches_history(doc.find_webcore(id).unwrap(), &doc, &doc, id));
        doc.sync_transitions(now);
        assert!(doc.transition_states.is_empty());
        assert!(events.lock().unwrap().is_empty());

        Arc::make_mut(&mut doc.find_webcore_mut(id).unwrap().style).effects.opacity = 0.5;
        let target = doc.find_webcore(id).unwrap().style.clone();
        assert!(!transition_target_matches_history(doc.find_webcore(id).unwrap(), &doc, &doc, id));
        let changed_at = now + std::time::Duration::from_millis(10);
        doc.sync_transitions(changed_at);
        let states = &doc.transition_states[&id];
        assert_eq!(states.len(), 1);
        let state = &states[0];
        assert_eq!((&*state.property, &*state.from_value, &*state.to_value), ("opacity", "1", "0.5"));
        assert_eq!(state.start_time, changed_at);
        assert_eq!((state.duration_ms.to_bits(), state.delay_ms.to_bits()), (1000.0f32.to_bits(), 0.0f32.to_bits()));
        assert!(state.start_event_fired);
        assert!(doc.has_active_animations());
        assert_eq!(doc.prev_styles[&id]["width"], "160px");
        assert_eq!(doc.prev_styles[&id]["opacity"], "0.5");
        assert!(Arc::ptr_eq(&doc.transition_style_refs[&id], &target));
        assert_eq!(*events.lock().unwrap(), ["transitionrun", "transitionstart"]);
        doc.sync_transitions(changed_at);
        assert_eq!(doc.transition_states[&id].len(), 1);
        assert_eq!(doc.transition_states[&id][0].start_time, changed_at);
        assert_eq!(*events.lock().unwrap(), ["transitionrun", "transitionstart"]);
    }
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
    if let Some(custom) = &tr.custom {
        return super::custom_property_animation::custom_transition_value(custom, eased).0.unwrap_or_default();
    }
    if let Some(to) = &tr.sampled_to_value {
        return interpolate_property_value_with_context(&tr.property, &tr.from_value, to, eased, context);
    }
    if tr.allow_discrete && transition_values_are_discrete(&tr.property, &tr.from_value, &tr.to_value) {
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

/// `tr`'s timing between other endpoints: a `<use>` instance's own pair
/// (`UseInstanceCache::transitions`) runs on its element's transition.
fn transition_with_endpoints(tr: &TransitionState, from: &str, to: &str) -> TransitionState {
    let mut instance = tr.clone();
    instance.from_value = from.to_string();
    instance.to_value = to.to_string();
    instance.reversing_adjusted_start_value = from.to_string();
    instance.sampled_to_value = None;
    instance
}

/// css-transitions-1 §3: a transition replacing a running one starts from
/// the running one's current value. The one computation for an element's
/// own transition and for each of its `<use>` instances
/// (`UseInstanceCache::start_instance_transitions`).
fn retarget_start_value(old: &TransitionState, now: std::time::Instant, context: &TransformSampleContext) -> String {
    transition_value_at_time(old, now, context)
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
    let mut animated_props: Vec<&str> = Vec::new();
    for stop in stops {
        for (prop, _) in &stop.properties {
            if !animated_props.contains(&prop.as_str()) {
                animated_props.push(prop);
            }
        }
    }
    // CSS Animations 1 §3: each property without a 0% or 100% value gets a
    // neutral endpoint holding its underlying value, even when that offset
    // has a keyframe for other properties.
    for offset in [0.0, 1.0] {
        let properties: Vec<_> = animated_props.iter()
            .filter(|prop| !stops.iter().any(|stop| stop.offset == offset
                && stop.properties.iter().any(|(name, _)| name == *prop)))
            .filter_map(|prop| underlying.get(*prop).map(|value| (prop.to_string(), value.clone())))
            .collect();
        if properties.is_empty() {
            continue;
        }
        let stop = KeyframeStop { offset, timing_fn: None, properties,
            composition: Some(AnimationComposition::Replace) };
        if offset == 0.0 { out.insert(0, stop) } else { out.push(stop) }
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

/// css-values-5 §7.7: `attr()`/`if()`/`var()` in a keyframe read the
/// animated element; attr()-tainted URLs are invalid (§7.7.1).
fn substitute_keyframe_value(property: &str, value: &mut String, node: &WebCore) {
    if let Some(resolved) = crate::css::arbitrary_substitution::resolve_value_for_element(
        property, value, &node.style.custom_props, &node.attributes, &node.style.text.color_scheme) {
        *value = resolved;
    } else if value.contains("var(") {
        *value = resolve_var_references_for_color_scheme(value, &node.style.custom_props,
            &node.style.text.color_scheme);
    }
}

/// css-viewport-1 §5: the declared keyframes (before implicit endpoints are
/// synthesized from zoomed computed values) brought into the element's
/// zoomed space, substitutions first (`css::zoom::zoom_declared_value`).
/// `None` at zoom 1.
fn zoomed_keyframes(stops: &[KeyframeStop], node: &WebCore, root: &WebCore) -> Option<Vec<KeyframeStop>> {
    let zoom = crate::css::zoom::effective(&node.style);
    let html = if root.tag == "html" { Some(root) } else { root.children.iter().find(|child| child.tag == "html") };
    let root_zoom = html.map_or(1.0, |html| crate::css::zoom::effective(&html.style));
    if zoom == 1.0 && root_zoom == 1.0 { return None; }
    let mut out = stops.to_vec();
    for stop in &mut out {
        for (property, value) in &mut stop.properties {
            substitute_keyframe_value(property, value, node);
            if let Some(scaled) = crate::css::zoom::zoom_declared_value(property, value, zoom, root_zoom) {
                *value = scaled;
            }
        }
    }
    Some(out)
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
            substitute_keyframe_value(property, value, node);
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
            } else if let Some(context) = &paint_context
                && crate::css::rule::css_wide_keyword(value) == Some("inherit")
                && property == "clip-path"
                && let Some(Some(parent_style)) = parent.get_or_init(|| paint_keyframe_parent(context.root, node, context.index))
                && let Some(inherited) = super::animation_helpers::extract_keyframe_style_for(parent_style, |name| name == property)
                    .remove(property.as_str())
            {
                // css-animations-1 §3: `inherit` in a keyframe is the
                // parent's computed value (WPT css-masking
                // `clip-path-animation-inherit`).
                *value = inherited;
            }
            if property == "accent-color" {
                let color = if value.eq_ignore_ascii_case("currentcolor") {
                    Some(node.style.text.color)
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
                let _color_context = crate::css::enter_color_scheme(&node.style.text.color_scheme, false);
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
                    crate::css::parse_css_filter_resolved(value, node.style.text.color, &|length| {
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
                    node.style.text.color,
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
            style.effects.css_transform = transform;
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

/// Web Animations "Effect composition": each keyframe combines with the
/// underlying value before interpolation, under its own composite operation
/// or the animation's. Synthesized neutral endpoints replace.
pub(crate) fn compose_keyframe_stops(
    stops: &mut [KeyframeStop],
    underlying: &HashMap<String, String>,
    composition: &AnimationComposition,
    context: &TransformSampleContext,
) {
    for stop in stops {
        // css-position-4 §3.4: the UA's important overlay value outranks
        // keyframe effects. Transitions sample it through their own path.
        stop.properties.retain(|(property, _)| property != "overlay");
        let accumulate = match stop.composition.as_ref().unwrap_or(composition) {
            AnimationComposition::Replace => continue,
            AnimationComposition::Add => false,
            AnimationComposition::Accumulate => true,
        };
        for (prop, value) in &mut stop.properties {
            if let Some(composed) = underlying.get(prop.as_str()).and_then(|base|
                super::animation_composition::compose(prop, base, value, accumulate, context))
            {
                *value = composed;
            }
        }
    }
}

/// Where in its keyframes an effect samples: held at a keyframe offset (the
/// delay phase of a backwards fill, which ignores keyframe easing; CSS
/// Animations 1) or at an eased iteration progress.
#[derive(Clone, Copy)]
pub(crate) enum EffectPhase<'a> {
    Hold(f32),
    At(f32, &'a EasingFn),
}

/// The frame-wide inputs of [`sample_effect`].
pub(crate) struct EffectSampleEnv<'a> {
    pub root: &'a WebCore,
    pub index: &'a HashMap<u32, Vec<u32>>,
    pub viewport: (f32, f32),
    pub frame_colors: &'a HashMap<u32, Color>,
    /// `@property` / `CSS.registerProperty` registrations: a registered
    /// custom property's keyframes interpolate by its syntax.
    pub registrations: &'a crate::css::PropertyRegistrations,
}

/// The progress handed to the keyframes and their default easing. For
/// `element.animate()` the `easing` option is the effect's timing function
/// (Web Animations 1 §4.10): it transforms the directed progress, which may
/// then leave [0, 1], and keyframes without an `easing` are linear. A CSS
/// animation's `animation-timing-function` is instead each keyframe's default
/// (css-animations-1 §3.10), with a linear effect easing.
pub(crate) fn web_effect_easing(state: &AnimState, progress: f32) -> (f32, &EasingFn) {
    static LINEAR: EasingFn = EasingFn::Linear;
    if state.script_effect_easing() {
        (apply_easing(&state.animation.timing_fn, progress), &LINEAR)
    } else {
        (progress, &state.animation.timing_fn)
    }
}

/// The one keyframe-effect sampler (Web Animations 1 §5.4 "the effect
/// value of a keyframe effect"): the underlying values of `underlying_node`
/// (its computed style composed with `preceding` effects) fill neutral and
/// implicit keyframes, relative values resolve against `resolve_node`,
/// `add`/`accumulate` compose onto the underlying values, and `phase`
/// picks the sample. Every caller (each fill phase of a CSS animation)
/// goes through here.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sample_effect(
    cache: &mut AnimationUnderlyingCache,
    keyframes: &std::sync::Arc<Vec<KeyframeStop>>,
    underlying_node: Option<&WebCore>,
    resolve_node: Option<&WebCore>,
    preceding: Option<&Vec<(String, String)>>,
    composition: &AnimationComposition,
    phase: EffectPhase<'_>,
    env: &EffectSampleEnv<'_>,
) -> Vec<(String, String)> {
    let (underlying, prepared) = match underlying_node {
        Some(node) => animation_underlying_sample(cache, node, preceding, keyframes),
        None => (std::borrow::Cow::Owned(HashMap::new()), None),
    };
    let declared = prepared.as_deref().unwrap_or(keyframes);
    let zoomed = resolve_node.and_then(|node| zoomed_keyframes(declared, node, env.root));
    let mut stops = keyframes_with_synthesized_endpoints(zoomed.as_deref().unwrap_or(declared), &underlying);
    let initial_font_px = ComputedStyle::INITIAL_FONT_SIZE_PX;
    let root_font_px = env.root.style.font_size_px(initial_font_px, initial_font_px);
    if let Some(node) = resolve_node {
        resolve_keyframe_values_for_element(&mut stops, node, root_font_px, env.viewport.0, env.viewport.1,
            Some(PaintKeyframeEndpointContext { root: env.root, index: env.index, underlying: &underlying }));
    }
    let context = resolve_node
        .map(|node| node_frame_sample_context(node, root_font_px, env.viewport.0, env.viewport.1, env.frame_colors))
        .unwrap_or_default();
    compose_keyframe_stops(&mut stops, &underlying, composition, &context);
    match phase {
        EffectPhase::Hold(offset) => {
            let mut properties = Vec::new();
            for stop in stops.iter().filter(|stop| stop.offset == offset) {
                store_animation_properties(&mut properties, stop.properties.iter().cloned());
            }
            properties
        }
        EffectPhase::At(t, easing) => {
            let custom = stops.iter()
                .any(|stop| stop.properties.iter().any(|(name, _)| name.starts_with("--")));
            if !custom {
                return interpolate_keyframe_stops_with_context(&stops, t, easing, &context);
            }
            interpolate_keyframe_stops_by(&stops, t, easing, &|property, from, to, eased| {
                if !property.starts_with("--") {
                    return interpolate_property_value_with_context(property, from, to, eased, &context);
                }
                // css-properties-values-api-1 §2.5: a registered custom
                // property interpolates by its syntax on the computed
                // endpoints; an unregistered one (or the universal syntax,
                // or a pair without an interpolation) is discrete and flips
                // at 50% (css-variables-1 §2, "Animation type: discrete").
                env.registrations.get(property)
                    .and_then(|registration| registration.interpolate_on_element(from, to, eased, context.lengths,
                        context.viewport_axes, context.current_color.unwrap_or(Color::BLACK)))
                    .unwrap_or_else(|| (if eased < 0.5 { from } else { to }).to_owned())
            })
        }
    }
}

/// SVG 2 §5.6.2 `<use>` instances of animated elements, for per-instance
/// keyframe sampling: an animated element inside a `<use>`'s referenced
/// subtree runs its effects once more per instance, against the instance's
/// own underlying style (`svg::instance::instance_style`, the painter's
/// rule), and the samples reach the painter through
/// `Document::use_instance_samples`. Instance nodes are built once per
/// layout generation and rebuilt when the `<use>`'s or the element's style
/// changes.
#[derive(Default)]
pub(crate) struct UseInstanceCache {
    generation: Option<u64>,
    /// Same-document `<use>` elements by their referenced element's id.
    uses_by_target: HashMap<u32, Vec<u32>>,
    /// Child-index paths of the SVG elements, from the same walk (the first
    /// sample runs inside layout, before `Document::node_index` is built).
    svg_paths: HashMap<u32, Vec<u32>>,
    /// Per animated element: the style identities the instances were built
    /// from, and its instances. `<use>` elements referencing the same
    /// ancestor whose instance styles are equal share one instance node, so
    /// their samples are taken once.
    instances: HashMap<u32, (Vec<usize>, Vec<(Vec<u32>, WebCore)>)>,
    /// Per element with a running transition: per property, the instances'
    /// own endpoints, (`<use>` ids, before-change value, after-change value),
    /// taken from the instance styles when the transition started (svgwg
    /// #1002; WPT svg `use-element-transitions.tentative`). The element's
    /// `TransitionState` keeps the timing; tick samples each pair through
    /// the same `transition_value_at_time`.
    transitions: HashMap<u32, Vec<(String, Vec<(Vec<u32>, String, String)>)>>,
    /// The styled use-element shadow trees the painter paints
    /// (`svg::instance::InstanceTrees`).
    pub(crate) trees: crate::svg::instance::InstanceTrees,
    /// Lazily allocated for SVG use-element pointer dispatch.
    pub(crate) event_nodes: Option<Box<crate::svg::instance::SvgUseEventNodes>>,
}

impl UseInstanceCache {
    /// Re-indexes the `<use>` elements when the layout generation moved:
    /// one walk of the tree. Instances survive; each is revalidated by the
    /// identities it was built from ([`Self::instances_of`]).
    pub(crate) fn refresh(&mut self, root: &WebCore, generation: u64) {
        if self.generation == Some(generation) { return; }
        self.generation = Some(generation);
        self.uses_by_target.clear();
        self.svg_paths.clear();
        // (outermost svg root, `id`) → node, and each `<use>` with its root and reference.
        let mut ids: HashMap<(usize, &str), u32> = HashMap::new();
        let mut uses: Vec<(u32, usize, &str)> = Vec::new();
        fn walk<'a>(node: &'a WebCore, svg_root: usize, path: &mut Vec<u32>, ids: &mut HashMap<(usize, &'a str), u32>,
            uses: &mut Vec<(u32, usize, &'a str)>, paths: &mut HashMap<u32, Vec<u32>>)
        {
            let svg_root = if svg_root == 0 && node.svg_tree_path.is_some() { node as *const WebCore as usize } else { svg_root };
            if svg_root != 0 && node.svg_tree_path.is_some() {
                paths.insert(node.node_id, path.clone());
                if let Some(id) = node.attributes.get("id") { ids.entry((svg_root, id.as_str())).or_insert(node.node_id); }
                if node.tag == "use"
                    && let Some(href) = node.attributes.get("href").or_else(|| node.attributes.get("xlink:href"))
                    && let Some(id) = href.trim().strip_prefix('#')
                { uses.push((node.node_id, svg_root, id)); }
            }
            for (index, child) in node.children.iter().enumerate() {
                path.push(index as u32);
                walk(child, svg_root, path, ids, uses, paths);
                path.pop();
            }
        }
        let mut paths = HashMap::new();
        walk(root, 0, &mut Vec::new(), &mut ids, &mut uses, &mut paths);
        for (use_id, svg_root, id) in uses {
            if let Some(&target) = ids.get(&(svg_root, id)) { self.uses_by_target.entry(target).or_default().push(use_id); }
        }
        if self.uses_by_target.is_empty() { self.instances.clear(); } else { self.svg_paths = paths; }
    }

    /// `element_id`'s ancestor chain (root first, by the walk's paths) and
    /// the `<use>` elements that instantiate it: (`<use>` id, `<use>`, the
    /// depth of the referenced ancestor on the chain).
    #[allow(clippy::type_complexity)]
    fn instance_sources<'r>(&self, root: &'r WebCore, element_id: u32)
        -> Option<(Vec<&'r WebCore>, Vec<(u32, &'r WebCore, usize)>)>
    {
        if self.uses_by_target.is_empty() { return None; }
        let path = self.svg_paths.get(&element_id)?;
        let mut chain = vec![root];
        for &child in path {
            chain.push(chain.last()?.children.get(child as usize)?);
        }
        if chain.last().is_none_or(|node| node.node_id != element_id) { return None; }
        let mut sources = Vec::new();
        for (depth, ancestor) in chain.iter().enumerate() {
            let Some(uses) = self.uses_by_target.get(&ancestor.node_id) else { continue; };
            for &use_id in uses {
                let Some(use_node) = self.svg_paths.get(&use_id).and_then(|path| path.iter()
                    .try_fold(root, |node, &child| node.children.get(child as usize)))
                    .filter(|node| node.node_id == use_id) else { continue; };
                // An instance inside its own referenced subtree is a cycle.
                if chain.iter().any(|node| node.node_id == use_id) { continue; }
                sources.push((use_id, use_node, depth));
            }
        }
        (!sources.is_empty()).then_some((chain, sources))
    }

    /// The instance style of the chain's element under `use_node`, with the
    /// element's own style `element` (its before- or after-change style).
    fn instance_style_with(chain: &[&WebCore], use_node: &WebCore, depth: usize, element: &ComputedStyle)
        -> ComputedStyle
    {
        let mut style = (*use_node.style).clone();
        for (index, node) in chain.iter().enumerate().skip(depth) {
            let own = if index + 1 == chain.len() { element } else { &node.style };
            style = crate::svg::instance::instance_style(own, &style);
        }
        style
    }

    /// A transition of `properties` just started on `element_id`, whose
    /// before-change style is `before`: each instance's own endpoints, from
    /// its instance styles before and after (`instance_style_with`), equal
    /// pairs shared across `<use>`s. An instance whose value does not change
    /// gets none. Where a started transition replaces a running one
    /// (`retargeted`, the element's states before the change), an instance
    /// that was transitioning starts from its current value, sampled with
    /// the element's own retarget rule (`retarget_start_value`;
    /// css-transitions-1 §3).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_instance_transitions(&mut self, root: &WebCore, element_id: u32,
        before: &ComputedStyle, properties: &[String], retargeted: &[TransitionState],
        now: std::time::Instant, context: &TransformSampleContext)
    {
        let Some((chain, sources)) = self.instance_sources(root, element_id) else { return; };
        let after = &chain.last().expect("the chain ends at the element").style;
        let entry = self.transitions.entry(element_id).or_default();
        let mut styles = Vec::with_capacity(sources.len());
        for (use_id, use_node, depth) in &sources {
            styles.push((*use_id, Self::instance_style_with(&chain, use_node, *depth, before),
                Self::instance_style_with(&chain, use_node, *depth, after)));
        }
        for property in properties {
            // The running instance pairs of a replaced transition.
            let running = retargeted.iter().find(|old| old.property == *property).and_then(|old| {
                entry.iter().find(|(name, _)| name == property).map(|(_, groups)| (old, groups))
            });
            let mut groups: Vec<(Vec<u32>, String, String)> = Vec::new();
            for (use_id, from, to) in &styles {
                let (Some(from), Some(to)) = (super::animation_helpers::transition_before_change_value(from, property),
                    super::animation_helpers::transition_before_change_value(to, property)) else { continue; };
                let from = running
                    .and_then(|(old, groups)| groups.iter().find(|(uses, _, _)| uses.contains(use_id))
                        .map(|(_, old_from, old_to)| retarget_start_value(
                            &transition_with_endpoints(old, old_from, old_to), now, context)))
                    .unwrap_or(from);
                if from == to { continue; }
                match groups.iter_mut().find(|(_, f, t)| *f == from && *t == to) {
                    Some((uses, _, _)) => uses.push(*use_id),
                    None => groups.push((vec![*use_id], from, to)),
                }
            }
            entry.retain(|(name, _)| name != property);
            if !groups.is_empty() { entry.push((property.clone(), groups)); }
        }
        if entry.is_empty() { self.transitions.remove(&element_id); }
    }

    /// The instances of `element_id`, (re)built when stale.
    fn instances_of(&mut self, root: &WebCore, element_id: u32)
        -> &[(Vec<u32>, WebCore)]
    {
        let Some((chain, sources)) = self.instance_sources(root, element_id) else { return &[]; };
        let node = *chain.last().expect("the chain ends at the element");
        let mut stamp = Vec::new();
        for (use_id, use_node, depth) in &sources {
            stamp.extend([*use_id as usize, *depth, std::sync::Arc::as_ptr(&use_node.style) as usize]);
        }
        stamp.extend(chain.iter().map(|node| std::sync::Arc::as_ptr(&node.style) as usize));
        let fresh = self.instances.get(&element_id).is_some_and(|(cached, _)| *cached == stamp);
        if !fresh {
            // Instances whose computed instance style is equal (same
            // referenced element, so the same chain below it) sample equal
            // values: one node, sampled once, serves all their `<use>`s.
            // Keyed by the referenced ancestor (`depth` on this element's
            // chain) and a fingerprint of the instance's inherited values; a
            // key hit is confirmed by equality, so a fingerprint collision
            // only costs sharing.
            let mut built: Vec<(Vec<u32>, WebCore)> = Vec::new();
            let mut by_key: HashMap<(usize, u64), Vec<usize>> = HashMap::new();
            for (use_id, use_node, depth) in sources {
                let style = Self::instance_style_with(&chain, use_node, depth, &node.style);
                let key = (depth, crate::svg::instance::inherited_fingerprint(&style));
                let bucket = by_key.entry(key).or_default();
                if let Some(&index) = bucket.iter().find(|&&index| *built[index].1.style == style) {
                    built[index].0.push(use_id);
                    continue;
                }
                bucket.push(built.len());
                let mut instance = WebCore::new(node.tag.clone());
                instance.node_id = node.node_id;
                instance.attributes = node.attributes.clone();
                instance.svg_tree_path = node.svg_tree_path.clone();
                instance.style = std::sync::Arc::new(style);
                built.push((vec![use_id], instance));
            }
            self.instances.insert(element_id, (stamp, built));
        }
        &self.instances[&element_id].1
    }
}

/// Samples an effect for each `<use>` instance of `element_id` with the
/// same phase as the element itself ([`sample_effect`] against each
/// instance node), into `out` (by `<use>` id, then element id).
#[allow(clippy::too_many_arguments)]
fn sample_use_instances(
    instances: &mut UseInstanceCache,
    cache: &mut AnimationUnderlyingCache,
    keyframes: &std::sync::Arc<Vec<KeyframeStop>>,
    element_id: u32,
    composition: &AnimationComposition,
    phase: EffectPhase<'_>,
    env: &EffectSampleEnv<'_>,
    out: &mut HashMap<u32, Vec<(u32, Vec<(String, String)>)>>,
) {
    for (use_ids, instance) in instances.instances_of(env.root, element_id) {
        let samples = sample_effect(cache, keyframes, Some(instance), Some(instance), None, composition, phase, env);
        store_instance_samples(out, use_ids, element_id, &samples);
    }
}

/// One instance group's samples for `element_id`, into each of its `<use>`s;
/// a later sample of a property replaces an earlier one (animations after
/// transitions).
fn store_instance_samples(out: &mut HashMap<u32, Vec<(u32, Vec<(String, String)>)>>, use_ids: &[u32],
    element_id: u32, samples: &[(String, String)])
{
    if samples.is_empty() { return; }
    for use_id in use_ids {
        let entries = out.entry(*use_id).or_default();
        match entries.iter_mut().find(|(id, _)| *id == element_id) {
            Some((_, existing)) => store_animation_properties(existing, samples.iter().cloned()),
            None => entries.push((element_id, samples.to_vec())),
        }
    }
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

impl Document {
    pub(crate) fn cancel_script_animation(&mut self, finished: bool, index: usize, now: std::time::Instant) {
        let states = if finished { &mut self.finished_animations } else { &mut self.active_animations };
        let Some(state) = states.get_mut(index) else { return };
        if state.is_idle() { return; }

        let event = (!state.web_animation && !state.end_event_fired).then(|| {
            let elapsed = (state.current_time_ms(now) - state.animation.delay_ms)
                .clamp(0.0, animation_active_duration(&state.animation));
            animation_event("animationcancel", state, elapsed)
        });
        // Retain the idle CSS slot so a later cascade does not create a
        // replacement for the same authored animation.
        state.phase = AnimationPhase::Idle;
        state.end_event_fired = true;
        state.paused_at = None;
        state.start_event_fired = false;
        state.last_iteration_event = 0;

        if let Some(mut event) = event {
            retarget_pseudo_effect_event(&self.pseudo_effect_owners, &mut event);
            retarget_view_transition_event(self, &mut event);
            self.dispatch_dom_event(&mut event);
        }
        // Recompute the stack without this effect. Other animations on this
        // target still supply the values they own.
        self.tick_animations(now);
    }

    pub(crate) fn clear_scoped_view_transition_animations(&mut self, owner: u32,
        transition: &crate::dom::view_transition::ViewTransitionState,
        targets: crate::css::view_transition::ScopedPseudoTargets, cancel_effects: bool) {
        let now = crate::dom::view_transition::now();
        let mut cancelled = Vec::new();
        self.active_animations.retain(|state| {
            let Some((slot, kind)) = targets.decode(state.element_id) else { return true };
            if cancel_effects && !state.web_animation && !state.end_event_fired
                && let Some(selector) = crate::css::view_transition::scoped_pseudo_selector(transition, slot, kind)
            {
                let elapsed = (state.current_time_ms(now) - state.animation.delay_ms)
                    .clamp(0.0, animation_active_duration(&state.animation));
                let mut event = animation_event("animationcancel", state, elapsed);
                event.target = owner;
                event.pseudo_element = selector;
                cancelled.push(event);
            }
            false
        });
        self.finished_animations.retain(|state| !targets.contains(state.element_id));
        for mut event in cancelled { self.dispatch_dom_event(&mut event); }
    }

    /// Walk the tree and ensure an `AnimState` exists for every element that
    /// currently has an `animation` property.  Call this after each cascade pass.
    pub fn sync_animations(&mut self, now: std::time::Instant) {
        let mut current: Vec<(u32, ParsedAnimation)> = Vec::new();
        let mut started_events: Vec<Vec<DomEvent>> = Vec::new();
        let mut cancelled_events = Vec::new();
        fn collect(node: &WebCore, owner: u32, out: &mut Vec<(u32, ParsedAnimation)>,
            pseudos: &mut HashMap<u32, (u32, &'static str)>)
        {
            // Projected copies in a slot stand for light children collected
            // in the light tree.
            if crate::types::is_projected_slot_subtree(node) { return; }
            if node.style.box_.display == Display::None {
                return;
            }
            let id = node.node_id;
            if let Some(role) = pseudo_effect_role(&node.tag) {
                if !node.style.rare().animations.is_empty() { pseudos.insert(id, (owner, role)); }
            }
            let timelines = (node.style.animation_timeline != "auto")
                .then(|| AnimationTimeline::parse_list(&node.style.animation_timeline)).flatten()
                .filter(|timelines| !timelines.is_empty());
            let ranges = node.style.rare().animation_range.as_deref().and_then(|(starts, ends)|
                Some((TimelineRangeEdge::parse_list(starts)?, TimelineRangeEdge::parse_list(ends)?)))
                .filter(|(starts, ends)| !starts.is_empty() && !ends.is_empty());
            let name_scope = crate::css::tree_scope::of(&node.style, crate::css::tree_scope::ANIMATION_NAME);
            for (index, a) in node.style.rare().animations.iter().enumerate() {
                let mut a = a.clone();
                a.name_scope = name_scope;
                if let Some((starts, ends)) = &ranges {
                    a.range = (starts[index % starts.len()].clone(), ends[index % ends.len()].clone());
                }
                if let Some(timelines) = &timelines {
                    a.timeline = timelines[index % timelines.len()].clone();
                    // A scroll-driven `auto` (0s) duration fills the timeline.
                    if a.timeline.scroll_driven() && a.duration_ms <= 0.0 {
                        let count = if a.iteration_count.is_finite() && a.iteration_count > 0.0 { a.iteration_count } else { 1.0 };
                        a.duration_ms = 1000.0 / count;
                    }
                }
                out.push((id, a));
            }
            let owner = pseudo_effect_child_owner(node, owner);
            // A shadow tree's elements animate too (css-scoping-1 §3.5: with
            // their own tree's keyframes).
            if let Some(shadow) = node.shadow_root.as_deref() {
                for child in &shadow.children { collect(child, owner, out, pseudos); }
            }
            for child in &node.children {
                collect(child, owner, out, pseudos);
            }
        }
        let mut pseudos = std::mem::take(&mut self.pseudo_effect_owners);
        collect(&self.root, self.root.node_id, &mut current, &mut pseudos);
        self.pseudo_effect_owners = pseudos;

        {
            let keyframes = crate::css::tree_scope::Keyframes::new(&self.stylesheet.keyframes, &self.root);
            current.retain(|(_, anim)| !anim.name.is_empty() && keyframes.get(anim.name_scope, &anim.name).is_some());
        }
        // The active view transition's pseudo-elements are animation targets
        // too (css-view-transitions-1 §7.3.3), after the document's tree.
        // The transition supplies its capture-specific group keyframes.
        current.extend(crate::css::view_transition::pseudo_animations(self));

        // CSS Animations 1 matches the new list from last to first, consuming
        // the last old match once. Repeated names remain distinct animations.
        self.restore_finished_animations();
        // Script-created animations do not follow `animation-name`.
        let (web_animations, css_animations): (Vec<AnimState>, Vec<AnimState>) =
            std::mem::take(&mut self.active_animations).into_iter().partition(|state| state.web_animation);
        let mut previous: Vec<Option<AnimState>> = css_animations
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
                    script_play_state: None,
                    web_animation: false,
                    persist_view_transition_target: false,
                    script_timing: false, effect_override: Default::default(),
                    playback_rate: 1.0,
                };
                let mut initial_events = Vec::new();
                sample_animation_events(&mut state, -anim.delay_ms, &mut initial_events);
                if !initial_events.is_empty() {
                    started_events.push(initial_events);
                }
                state
            };
            let was_paused = state.animation.play_state_paused;
            let is_paused = state.script_play_state.unwrap_or(anim.play_state_paused);
            match (was_paused, is_paused, state.paused_at) {
                // An existing hold (a zero rate, a reversed animation that
                // finished) keeps its time when the animation pauses.
                (false, true, None) => {
                    state.paused_at = Some(now);
                }
                (false, true, Some(_)) => {}
                // A zero rate keeps holding when the animation resumes.
                (true, false, Some(_)) if state.playback_rate == 0.0 => {}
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
            // A timing update only replaces the authored fields it includes
            // (CSS Animations 2 §2). All other CSS values still follow style.
            if state.has_effect_override() {
                state.animation.name_scope = anim.name_scope;
                state.animation.timeline.clone_from(&anim.timeline);
                state.animation.range.clone_from(&anim.range);
            } else {
                let duration_ms = if state.script_timing { state.animation.duration_ms } else { anim.duration_ms };
                state.animation = anim.clone();
                state.animation.duration_ms = duration_ms;
            }
            state.animation.play_state_paused = is_paused;
            state.list_order = list_order;
            updated.push(state);
        }
        updated.reverse();
        updated.extend(web_animations);
        started_events.reverse();
        if started_events.len() > 1 && started_events.iter().any(|group|
            self.pseudo_effect_owners.contains_key(&group[0].target)
                || crate::dom::events::is_scoped_view_transition_pseudo(group[0].target))
        {
            let target = |group: &[DomEvent]| {
                let id = group[0].target;
                if crate::dom::events::is_scoped_view_transition_pseudo(id)
                    && let Some(owner) = crate::css::view_transition::pseudo_target_owner(self, id)
                {
                    return (owner, 5);
                }
                css_animation_composite_target(&self.pseudo_effect_owners, id)
            };
            let order = element_tree_order(&self.root, started_events.iter().map(|group| target(group).0));
            started_events.sort_by_cached_key(|group| {
                let (owner, generated_order) = target(group);
                (order.get(&owner).copied().unwrap_or(usize::MAX), generated_order)
            });
        }
        (self.finished_animations, self.active_animations) =
            updated.into_iter().partition(|state| state.end_event_fired);
        if self.active_animations.is_empty() && self.finished_animations.is_empty() {
            self.animation_underlying_cache = Default::default();
        }

        for s in previous.into_iter().flatten() {
            if s.end_event_fired {
                continue;
            }
            let elapsed_ms = s.current_time_ms(now);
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
            retarget_pseudo_effect_event(&self.pseudo_effect_owners, &mut event);
            retarget_view_transition_event(self, &mut event);
            self.dispatch_dom_event(&mut event);
        }
        self.prune_pseudo_effect_owners();
    }

    /// Forget pseudo-element owners that no effect, transition or
    /// transition history refers to any more.
    fn prune_pseudo_effect_owners(&mut self) {
        if self.pseudo_effect_owners.is_empty() { return; }
        let live: HashSet<u32> = self.active_animations.iter().chain(&self.finished_animations)
            .map(|state| state.element_id).collect();
        let (transitions, history) = (&self.transition_states, &self.prev_styles);
        self.pseudo_effect_owners.retain(|id, _| live.contains(id)
            || transitions.contains_key(id) || history.contains_key(id));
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
        #[allow(clippy::too_many_arguments)]
        fn collect(
            node: &WebCore,
            owner: u32,
            previous: &HashMap<u32, std::sync::Arc<ComputedStyle>>,
            running: &HashMap<u32, Vec<TransitionState>>,
            root_font_px: f32,
            viewport_w: f32,
            viewport_h: f32,
            out: &mut Vec<(
                u32,
                std::sync::Arc<ComputedStyle>,
                Option<(HashMap<String, String>, TransformSampleContext)>,
            )>,
            pseudos: &mut HashMap<u32, (u32, &'static str)>,
            plain: &mut Option<Vec<(u32, std::sync::Arc<ComputedStyle>)>>,
        ) {
            let id = node.node_id;
            // css-transitions-1 §3: an element that is not rendered (in a
            // `display: none` subtree) neither starts nor keeps transitions,
            // and one that becomes rendered has no before-change style. An
            // element leaving through an `allow-discrete` `display`
            // transition stays rendered while that transition runs.
            if node.style.box_.display == Display::None && !transition_keeps_display_rendered(
                node, previous.get(&id), running.get(&id))
            {
                return;
            }
            // A top-layer element keeps a before-change history even without
            // transitions of its own, so a transition added in the same task
            // as `close()`/`hidePopover()` still finds `overlay: auto` and its
            // rendered `display` (WPT css-position `overlay-transition-dialog`).
            if !node.style.rare().transitions.is_empty() || node.top_layer_kind.is_some() {
                if let Some(role) = pseudo_effect_role(&node.tag) { pseudos.insert(id, (owner, role)); }
                // `node.style` is already the active cascade target. Hover
                // invalidation swaps `style` and `hover_style`, so `hover_style`
                // stores the inactive side; overlaying it here reverses hover
                // transitions and leaves stale target values behind.
                // Top-layer state changes `overlay` without the style changing.
                let vals = (node.top_layer_kind.is_some() || previous
                    .get(&id)
                    .is_none_or(|style| !std::sync::Arc::ptr_eq(style, &node.style))
                    || transition_style_reads_viewport(&node.style))
                    .then(|| transition_target_sample(node, root_font_px, viewport_w, viewport_h));
                out.push((id, node.style.clone(), vals));
            } else if let Some(plain) = plain.as_mut().filter(|_| node.is_element()) {
                // Its before-change style, should the next style change
                // event give it a transition along with a new value.
                plain.push((id, node.style.clone()));
            }
            let owner = pseudo_effect_child_owner(node, owner);
            for child in &node.children {
                collect(child, owner, previous, running, root_font_px, viewport_w, viewport_h, out, pseudos, plain);
            }
        }
        let initial = ComputedStyle::INITIAL_FONT_SIZE_PX;
        let root_font_px = self.root.style.font_size_px(initial, initial);
        let mut pseudos = std::mem::take(&mut self.pseudo_effect_owners);
        // css-transitions-1 §3: the before-change style is every element's
        // style as of the previous style change event, so an element whose
        // new style declares a transition together with a new value starts
        // it. Kept (as the style's Arc) only while the document can declare
        // transitions at all.
        let mut plain = self.may_declare_transitions().then(Vec::new);
        collect(&self.root, self.root.node_id, &self.transition_style_refs, &self.transition_states,
            root_font_px, self.viewport_w, self.viewport_h, &mut current, &mut pseudos, &mut plain);
        self.pseudo_effect_owners = pseudos;

        let definitions_by_id: HashMap<u32, &ComputedStyle> = current
            .iter()
            .map(|(id, style, _)| (*id, &**style))
            .collect();
        self.transition_states.retain(|elem_id, states| {
            let style = definitions_by_id.get(elem_id).copied();
            states.retain(|state| {
                let matches_property = style.is_some_and(|style| {
                    style.rare().transitions
                        .iter()
                        .any(|tr| transition_property_matches_for(&tr.property, &state.property, style))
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
        self.transition_style_refs.extend(plain.into_iter().flatten());
        let has_starting_style_rules = self.stylesheet.rules.iter().any(|rule| rule.starting_style);
        let rendered_before = std::mem::take(&mut self.starting_style_rendered);
        if has_starting_style_rules {
            fn rendered(node: &WebCore, out: &mut HashSet<u32>) {
                if node.style.box_.display == Display::None { return; }
                out.insert(node.node_id);
                for child in &node.children { rendered(child, out); }
            }
            let mut set = HashSet::new();
            rendered(&self.root, &mut set);
            self.starting_style_rendered = Some(set);
        }
        // Each starting-style selector's match set, computed once per sync.
        let mut starting_matches: HashMap<String, HashSet<u32>> = HashMap::new();

        for (elem_id, style, values) in current {
            let Some((mut cur_vals, transform_context)) = values else {
                continue;
            };
            // A sampled custom property's after-change value is its
            // un-animated one, not the sample the cascade substituted.
            if let Some(bases) = self.custom_property_bases.get(&elem_id) {
                for (name, (base, _)) in bases {
                    match base {
                        Some(base) => { cur_vals.insert(name.clone(), base.clone()); }
                        None => { cur_vals.remove(name); }
                    }
                }
            }
            let trs = &style.rare().transitions;
            // css-transitions-2 §4: an element with no before-change style
            // (first style update after insertion, or after not being
            // rendered) transitions from its starting style when
            // `@starting-style` rules apply to it.
            let newly_rendered = match &rendered_before {
                Some(rendered) => !rendered.contains(&elem_id),
                None => !self.prev_styles.contains_key(&elem_id) && !self.transition_style_refs.contains_key(&elem_id),
            };
            let starting = (has_starting_style_rules && newly_rendered)
                .then(|| self.starting_style_values(elem_id, &style, &mut starting_matches))
                .flatten();
            let prev = self.prev_styles.get(&elem_id).or(starting.as_ref());

            let mut selected: Vec<_> = cur_vals
                .iter()
                .filter(|(property, _)| !property.starts_with("--"))
                .filter_map(|(property, value)| {
                    selected_transition_definition_for(property, trs, &style)
                        .map(|index| (property.as_str(), value.as_str(), index))
                })
                .collect();
            // One candidate per longhand; preserve winning list order while
            // making shorthand expansion independent of HashMap iteration.
            selected.sort_unstable_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(b.0)));
            let mut started: Vec<String> = Vec::new();
            // The running transitions the started ones replace, for their
            // `<use>` instances' start values.
            let mut retargeted: Vec<TransitionState> = Vec::new();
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
                            super::animation_helpers::transition_before_change_value(style, prop)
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
                // css-values-5 §6.1: under `interpolate-size: allow-keywords`
                // (read from the after-change style), a sizing keyword `K`
                // interpolates with a length as `calc-size(K, size)` (§6.3).
                // The samples are `calc-size()` values layout resolves
                // against the box's content each frame, so content that
                // changes mid-transition is followed.
                let keyword_size = |value: &str| {
                    let value = value.trim();
                    let keywords: &[&str] = match prop {
                        "width" | "height" | "min-width" | "min-height" =>
                            &["auto", "min-content", "max-content", "fit-content", "stretch"],
                        "max-width" | "max-height" => &["min-content", "max-content", "fit-content", "stretch"],
                        _ => &[],
                    };
                    (style.text.interpolate_size == "allow-keywords" && keywords.contains(&value))
                        .then(|| format!("calc-size({value}, size)"))
                };
                let keyword_from = super::animation_helpers::is_length_percentage_sample(cur)
                    .then(|| keyword_size(prv)).flatten();
                let keyword_to = super::animation_helpers::is_length_percentage_sample(prv)
                    .then(|| keyword_size(cur)).flatten();
                // CSS Transitions starts a transition only when its combined
                // duration is positive; a positive delay can outlive a zero duration.
                if tr.duration_ms.max(0.0) + tr.delay_ms <= 0.0
                    || (keyword_from.is_none() && keyword_to.is_none()
                        && transition_pair_is_discrete(&self.stylesheet, prop, prv, cur) && !tr.allow_discrete)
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
                    .map(|old| retarget_start_value(old, now, &transform_context))
                    .or_else(|| {
                        self.animation_overrides
                            .get(&elem_id)
                            .and_then(|ov| ov.iter().find(|(p, _)| p == prop))
                            .map(|(_, v)| v.clone())
                    })
                    .or_else(|| keyword_from.clone())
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
                let entry = self.transition_states.entry(elem_id).or_default();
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
                    start_event_fired: delay_ms <= 0.0, sampled_to_value: keyword_to, custom: None,
                });
                started.push(prop.to_string());
                if let Some(old) = replaced { retargeted.push(old); }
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
            if trs.iter().any(|definition| definition.property.starts_with("--")) {
                self.sync_custom_property_transitions(elem_id, &style, &cur_vals, now,
                    &mut started_events, &mut cancelled_events);
            }
            // `<use>` instances of the element transition between their own
            // instance styles (`UseInstanceCache::start_instance_transitions`).
            if !started.is_empty() && let Some(before) = self.transition_style_refs.get(&elem_id).cloned() {
                self.use_instance_cache.refresh(&self.root, self.layout_generation);
                self.use_instance_cache.start_instance_transitions(&self.root, elem_id, &before, &started,
                    &retargeted, now, &transform_context);
            }
            self.prev_styles.insert(elem_id, cur_vals);
            self.transition_style_refs.insert(elem_id, style);
        }
        self.transition_states
            .retain(|_, states| !states.is_empty());

        for mut event in cancelled_events.into_iter().chain(started_events) {
            retarget_pseudo_effect_event(&self.pseudo_effect_owners, &mut event);
            retarget_view_transition_event(self, &mut event);
            self.dispatch_dom_event(&mut event);
        }
        self.prune_pseudo_effect_owners();
    }

    /// Whether any element can have a `transition`: one is running or
    /// tracked, or a style rule declares one. Inline `style` transitions
    /// count once their element has been tracked.
    fn may_declare_transitions(&self) -> bool {
        !self.transition_states.is_empty() || !self.prev_styles.is_empty()
            || self.stylesheet.rules.iter().any(|rule| rule.declarations.keys()
                .chain(rule.important_declarations.keys()).any(|name| name.starts_with("transition")))
    }

    /// Advance all running animations and transitions to time `now`.
    /// Populates `animation_overrides` with frame samples and rendering hints.
    /// Sets `needs_animation_frame = true` if any animation/transition is still running.
    pub fn tick_animations(&mut self, now: std::time::Instant) -> bool {
        self.tick_animations_inner(now, None, None)
    }

    pub(crate) fn tick_animations_with_changed_owners(&mut self, now: std::time::Instant)
        -> AnimationSample
    {
        let mut changed_owners = HashMap::new();
        let changed = self.tick_animations_inner(now, Some(&mut changed_owners), None);
        AnimationSample { changed, changed_owners }
    }

    /// Sample effect values for script and retain the resulting events until dispatch.
    pub(crate) fn sample_animations_for_script(
        &mut self, now: std::time::Instant, pending: &mut PendingAnimationEvents,
    ) -> bool {
        self.tick_animations_inner(now, None, Some(pending))
    }

    fn tick_animations_inner(&mut self, now: std::time::Instant,
        changed_owners: Option<&mut HashMap<u32, bool>>, pending: Option<&mut PendingAnimationEvents>) -> bool
    {
        self.animation_sample_time = Some(now);
        self.restore_finished_animations();
        let frame_colors = sampled_color::frame_colors(self, now);
        let previous_overrides = std::mem::take(&mut self.animation_overrides);
        let keyframes = crate::css::tree_scope::Keyframes::new(&self.stylesheet.keyframes, &self.root);
        let mut still_running = false;
        // Web Animations 1 §4.4 "update animations and send events": each
        // event keeps its scheduled time, as an offset in ms from `now` on
        // its owner's timeline, and its composite class (transitions sort
        // before animations). A script can sample more than once per frame.
        let mut scheduled_events: Vec<ScheduledAnimationEvent<f32>> = Vec::new();
        let mut animation_events = Vec::new();

        // Transitions sample first: CSS transitions sort below CSS animations
        // in the effect stack (Web Animations 1 §5.4.2; css-transitions-2), so
        // an animation replaces or composites onto the transitioned value.
        // ── CSS Transitions ──────────────────────────────────────────────────
        let mut empty_elems: Vec<u32> = Vec::new();
        let mut custom_samples: Vec<(u32, crate::css::animated_custom::AnimatedCustomValue)> = Vec::new();
        let mut transition_instance_samples: Vec<(Vec<u32>, u32, (String, String))> = Vec::new();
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
                    let elapsed = (-tr.delay_ms).clamp(0.0, tr.duration_ms.max(0.0));
                    scheduled_events.push((elapsed - delayed_ms, 0, EventCompositeKey::transition(*elem_id, tr),
                        transition_event("transitionstart", *elem_id, tr, elapsed)));
                }
                if tr.duration_ms <= 0.0 {
                    store_animation_properties(
                        self.animation_overrides.entry(*elem_id).or_default(),
                        [(tr.property.clone(), tr.to_value.clone())],
                    );
                    scheduled_events.push((-delayed_ms, 0, EventCompositeKey::transition(*elem_id, tr),
                        transition_event("transitionend", *elem_id, tr, 0.0)));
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
                    scheduled_events.push((tr.duration_ms - delayed_ms, 0, EventCompositeKey::transition(*elem_id, tr),
                        transition_event("transitionend", *elem_id, tr, tr.duration_ms)));
                    done_trs.push(i);
                    continue;
                }

                still_running = true;
                let interp = transition_value_at_progress(tr, progress, &transform_context);
                let entry = self.animation_overrides.entry(*elem_id).or_default();
                store_animation_properties(entry, [(tr.property.clone(), interp)]);
            }
            // Each `<use>` instance samples the same timing between its own
            // endpoints (`UseInstanceCache::start_instance_transitions`).
            if let Some(instance_endpoints) = self.use_instance_cache.transitions.get(elem_id) {
                for tr in trs.iter() {
                    let Some((_, groups)) = instance_endpoints.iter().find(|(name, _)| *name == tr.property) else { continue; };
                    for (use_ids, from, to) in groups {
                        let value = transition_value_at_time(&transition_with_endpoints(tr, from, to), now,
                            &transform_context);
                        transition_instance_samples.push((use_ids.clone(), *elem_id, (tr.property.clone(), value)));
                    }
                }
            }
            // Custom properties reach the cascade, not the overrides
            // (`custom_property_animation`).
            if trs.iter().any(|tr| tr.custom.is_some()) {
                for tr in trs.iter().filter(|tr| tr.custom.is_some()) {
                    if let Some(sample) = super::custom_property_animation::custom_transition_sample(tr, now) {
                        custom_samples.push((*elem_id, sample));
                    }
                }
                if let Some(samples) = self.animation_overrides.get_mut(elem_id) {
                    samples.retain(|(name, _)| !name.starts_with("--"));
                    if samples.is_empty() { self.animation_overrides.remove(elem_id); }
                }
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
        let live = &self.transition_states;
        self.use_instance_cache.transitions.retain(|id, properties| {
            let Some(states) = live.get(id) else { return false; };
            properties.retain(|(name, _)| states.iter().any(|state| state.property == *name));
            !properties.is_empty()
        });
        // css-cascade-5 §6.1: `!important` declarations outrank animations.
        // Remember, per animated element with any, the transition samples
        // already stored, so the animation samples can be undone afterwards.
        let protected: Vec<(u32, Vec<crate::css::properties::PropertyId>, Vec<(String, String)>)> = {
            let mut ids: Vec<u32> = self.active_animations.iter().map(|state| state.element_id).collect();
            ids.sort_unstable();
            ids.dedup();
            ids.into_iter().filter_map(|id| {
                let important = &self.get_node(id)?.style.rare().important_properties;
                (!important.is_empty()).then(|| (id, important.clone(),
                    self.animation_overrides.get(&id).cloned().unwrap_or_default()))
            }).collect()
        };
        // ── CSS Animations ───────────────────────────────────────────────────
        let viewport = ViewportScroll { offset: (self.scroll_x, self.scroll_y), size: (self.viewport_w, self.viewport_h) };
        let mut timeline_reads = Vec::new();
        let mut delayed_transform_owners = HashSet::new();
        let env = EffectSampleEnv { root: &self.root, index: &self.node_index,
            viewport: (self.viewport_w, self.viewport_h), frame_colors: &frame_colors,
            registrations: &self.stylesheet.registered_properties };
        let mut instance_samples: HashMap<u32, Vec<(u32, Vec<(String, String)>)>> = HashMap::new();
        for (use_ids, element_id, sample) in transition_instance_samples {
            store_instance_samples(&mut instance_samples, &use_ids, element_id, &[sample]);
        }
        if !self.active_animations.is_empty() { self.use_instance_cache.refresh(&self.root, self.layout_generation); }
        for state in &mut self.active_animations {
            if state.is_idle() { continue; }
            let paused = state.animation.play_state_paused;
            // View transition pseudo effects sample into the overlay, while
            // a missing target samples nowhere. Both keep animation timing.
            let sample_into_document = state.element_id != crate::dom::arena::NodeId::NONE.0
                && !crate::dom::events::is_view_transition_pseudo(state.element_id);
            // Scroll-driven animations sample at their timeline's progress
            // and request frames only when a scroll offset changes.
            let range = (&state.animation.range.0, &state.animation.range.1);
            let (scroll_progress, inclusive_end) = match sample_timeline(&state.animation.timeline, range,
                &self.root, &self.node_index, state.element_id, viewport, &mut timeline_reads) {
                TimelineSample::Time => (None, false),
                TimelineSample::Inactive => continue,
                TimelineSample::Progress(progress, inclusive) => (Some(progress), inclusive),
            };
            if scroll_progress.is_none() {
                state.update_finished_state(now);
            }
            let elapsed_ms = match scroll_progress {
                Some(progress) => progress * scroll_timeline_span_ms(&state.animation),
                None => state.current_time_ms(now),
            };
            // A zero rate holds the current time; a reversed animation that
            // reached zero has finished (Web Animations 1 §4.4.13): neither
            // needs another frame.
            let advancing = state.playback_rate > 0.0 || (state.backwards() && elapsed_ms > 0.0);
            let backwards = state.backwards();
            // The end of a scroll-driven timeline is inclusive at the
            // scroller's limit: the effect holds its final value there even
            // without forwards fill.
            let fills_forwards = inclusive_end
                || matches!(state.animation.fill_mode, FillMode::Forwards | FillMode::Both);
            let delayed_ms = elapsed_ms - state.animation.delay_ms;
            sample_animation_events(state, delayed_ms, &mut animation_events);
            if state.web_animation {
                animation_events.clear();
            }
            // A backward seek's pair (start at the end, end at the start)
            // keeps its order: offsets within one sample never decrease.
            let mut floor = f32::NEG_INFINITY;
            let element_id = state.element_id;
            scheduled_events.extend(animation_events.drain(..).map(|event| {
                floor = floor.max((event.elapsed_time * 1000.0) as f32 - delayed_ms);
                (floor, 1, EventCompositeKey::animation(element_id, state.list_order), event)
            }));

            if !state.has_effect() { continue; }
            if delayed_ms < 0.0 || (backwards && delayed_ms <= 0.0) {
                // CSS Animations 1 §2 implies will-change before the active
                // interval, even when backwards fill supplies no CSS value.
                if !state.web_animation && sample_into_document
                    && state.effect_keyframes(&keyframes).is_some_and(|stops| {
                        stops.iter().flat_map(|stop| &stop.properties).any(|(name, _)| {
                            matches!(name.as_str(), "transform" | "-webkit-transform" | "translate" | "rotate" | "scale")
                        })
                    })
                {
                    delayed_transform_owners.insert(state.element_id);
                }
                // Delay phase: apply backwards fill if needed.
                if matches!(
                    state.animation.fill_mode,
                    FillMode::Backwards | FillMode::Both
                ) {
                    if let Some(kf) = state.effect_keyframes(&keyframes).filter(|_| sample_into_document) {
                        if let Some(node) = indexed_keyframe_sample_node(&self.root, &self.node_index, state.element_id) {
                            // CSS Animations 1 excludes keyframe easing during delay.
                            let reverse = matches!(
                                state.animation.direction,
                                AnimDirection::Reverse | AnimDirection::AlternateReverse
                            );
                            let phase = EffectPhase::Hold(if reverse { 1.0 } else { 0.0 });
                            let properties = sample_effect(&mut self.animation_underlying_cache, kf,
                                Some(node), Some(node), self.animation_overrides.get(&state.element_id),
                                &state.animation.composition, phase, &env);
                            sample_use_instances(&mut self.use_instance_cache, &mut self.animation_underlying_cache,
                                kf, state.element_id, &state.animation.composition, phase, &env, &mut instance_samples);
                            let entry = self
                                .animation_overrides
                                .entry(state.element_id)
                                .or_default();
                            store_animation_properties(
                                entry,
                                properties,
                            );
                        }
                    }
                }
                if !paused && advancing && scroll_progress.is_none() {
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
            let mut sample_iteration = iteration;
            let mut t_frac = total_progress.fract();
            let iteration_count = state.animation.iteration_count;
            let active_end = duration * iteration_count;

            if duration <= 0.0
                || (!iteration_count.is_infinite()
                    && (delayed_ms > active_end || (!backwards && delayed_ms >= active_end)))
            {
                // Finished: apply forwards fill if needed.
                if fills_forwards {
                    if let Some(kf) = state.effect_keyframes(&keyframes).filter(|_| sample_into_document) {
                        let node = indexed_keyframe_sample_node(&self.root, &self.node_index, state.element_id);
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
                        let (final_t, keyframe_easing) = web_effect_easing(state, final_t);
                        let phase = EffectPhase::At(final_t, keyframe_easing);
                        let props = sample_effect(&mut self.animation_underlying_cache, kf, node,
                            keyframe_node_for_phase(node, &self.root, state.element_id),
                            self.animation_overrides.get(&state.element_id), &state.animation.composition,
                            phase, &env);
                        sample_use_instances(&mut self.use_instance_cache, &mut self.animation_underlying_cache,
                            kf, state.element_id, &state.animation.composition, phase, &env, &mut instance_samples);
                        let entry = self
                            .animation_overrides
                            .entry(state.element_id)
                            .or_default();
                        store_animation_properties(entry, props);
                    }
                }
                continue;
            }
            if !paused && advancing && scroll_progress.is_none() {
                still_running = true;
            }
            // Web Animations 1 §4.8.3.4: at the very end of the active
            // interval (only reached playing backwards) the iteration is the
            // last one at progress 1, not the next one at 0.
            if t_frac == 0.0 && iteration > 0.0 && !iteration_count.is_infinite() && delayed_ms >= active_end {
                sample_iteration = iteration - 1.0;
                t_frac = 1.0;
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

            if let Some(kf) = state.effect_keyframes(&keyframes).filter(|_| sample_into_document) {
                let node = indexed_keyframe_sample_node(&self.root, &self.node_index, state.element_id);
                let (effective_t, keyframe_easing) = web_effect_easing(state, effective_t);
                let phase = EffectPhase::At(effective_t, keyframe_easing);
                let props = sample_effect(&mut self.animation_underlying_cache, kf, node,
                    keyframe_node_for_phase(node, &self.root, state.element_id),
                    self.animation_overrides.get(&state.element_id), &state.animation.composition,
                    phase, &env);
                sample_use_instances(&mut self.use_instance_cache, &mut self.animation_underlying_cache,
                    kf, state.element_id, &state.animation.composition, phase, &env, &mut instance_samples);
                let entry = self
                    .animation_overrides
                    .entry(state.element_id)
                    .or_default();
                store_animation_properties(entry, props);
            }
        }
        let previous_instance_samples = std::mem::replace(&mut self.use_instance_samples, instance_samples.into_iter()
            .map(|(use_id, samples)| (use_id, std::sync::Arc::new(samples))).collect());
        (self.finished_animations, self.active_animations) =
            std::mem::take(&mut self.active_animations)
                .into_iter()
                .partition(|state| state.end_event_fired);

        for (id, color) in frame_colors {
            if let Some(properties) = self.animation_overrides.get_mut(&id)
                && let Some((_, value)) = properties.iter_mut().find(|(name, _)| name == "color")
            { *value = color_to_rgba(color); }
        }
        for (id, important, transitions) in protected {
            let Some(properties) = self.animation_overrides.get_mut(&id) else { continue; };
            properties.retain_mut(|(name, value)| {
                if !important.contains(&crate::css::properties::resolve(name)) { return true; }
                // A transition on the property still wins over importance.
                match transitions.iter().find(|(property, _)| property == name) {
                    Some((_, sample)) => { *value = sample.clone(); true }
                    None => false,
                }
            });
            if properties.is_empty() { self.animation_overrides.remove(&id); }
        }
        // Interpolated line widths are computed values too: snap them like
        // the cascade does (css-values-4 §5.1.1; Chrome 154 `$S/paint4/bw.html`).
        let device_pixel_ratio = self.device_pixel_ratio;
        for properties in self.animation_overrides.values_mut() {
            crate::types::animation_helpers::snap_line_width_samples(properties, device_pixel_ratio);
        }
        self.publish_custom_property_samples(custom_samples);
        // Add hints after sampling and cascade protection so they never
        // participate in keyframe composition or in the property cascade.
        for owner in delayed_transform_owners {
            self.animation_overrides.entry(owner).or_default()
                .push((DELAYED_TRANSFORM_HINT.into(), String::new()));
        }
        self.needs_animation_frame = still_running;
        self.timeline_scrolls = timeline_reads;

        // Mark elements with layout-affecting active overrides as layout_dirty.
        // Paint/compositor-only animations (transform, opacity, stroke, etc.)
        // still need repaint, but forcing full geometry for every shimmer/spinner
        // makes large pages repaint continuously.
        let overrides_changed = self.animation_overrides != previous_overrides
            || self.use_instance_samples != previous_instance_samples;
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
            // A `<use>` repaints when its instances' samples change.
            for id in previous_instance_samples.keys().chain(self.use_instance_samples.keys()) {
                if previous_instance_samples.get(id) != self.use_instance_samples.get(id) {
                    changed_owners.insert(*id, false);
                }
            }
        }
        if overrides_changed {
            let current_layout = layout_animation_values(&self.animation_overrides, self);
            let previous_layout = layout_animation_values(&previous_overrides, self);
            // Ancestors of a re-dirtied box carry `has_dirty_layout_descendant`
            // so `has_dirty_layout` sees it from the root (a seek that moves
            // a layout animation between frames left the summary clean).
            fn mark_dirty(
                node: &mut WebCore,
                current: &HashMap<u32, Vec<(String, String)>>,
                previous: &HashMap<u32, Vec<(String, String)>>,
            ) -> bool {
                let mut dirty = false;
                if current.get(&node.node_id) != previous.get(&node.node_id) {
                    node.layout.layout_dirty = true;
                    dirty = true;
                }
                for child in &mut node.children {
                    if mark_dirty(child, current, previous) {
                        node.has_dirty_layout_descendant = true;
                        dirty = true;
                    }
                }
                dirty
            }
            if current_layout != previous_layout {
                let _ = mark_dirty(&mut self.root, &current_layout, &previous_layout);
            }
        }

        // Resolve generated targets while the sampled effects still have their
        // owners. Several script samples can precede event dispatch.
        for (_, class, key, event) in &mut scheduled_events {
            if *class == 1 && !self.pseudo_effect_owners.is_empty() {
                (key.element, key.generated_order) =
                    css_animation_composite_target(&self.pseudo_effect_owners, key.element);
            }
            if crate::dom::events::is_scoped_view_transition_pseudo(key.element)
                && let Some(owner) = crate::css::view_transition::pseudo_target_owner(self, key.element)
            {
                key.element = owner;
            }
            retarget_pseudo_effect_event(&self.pseudo_effect_owners, event);
            retarget_view_transition_event(self, event);
        }
        if let Some(pending) = pending {
            pending.append(now, scheduled_events);
        } else {
            // A native frame tick is its own dispatch batch.
            sort_animation_events(&self.root, &mut scheduled_events, |offset| (offset * 1000.0).round() as i64);
            for (_, _, _, mut event) in scheduled_events {
                self.dispatch_dom_event(&mut event);
            }
        }
        // HTML "process top layer removals" runs in the same update, right
        // after this frame's `overlay` samples exist.
        if !self.top_layer.is_empty() { self.process_top_layer_removals(); }
        overrides_changed
    }

    pub(crate) fn dispatch_pending_animation_events(&mut self, pending: &mut PendingAnimationEvents) {
        pending.origin = None;
        sort_animation_events(&self.root, &mut pending.events, |time| time);
        for (_, _, _, mut event) in pending.events.drain(..) {
            self.dispatch_dom_event(&mut event);
        }
    }
}

type ScheduledAnimationEvent<T> = (T, u8, EventCompositeKey, DomEvent);

/// Scheduled events from script samples between animation event drains.
#[derive(Default)]
pub(crate) struct PendingAnimationEvents {
    origin: Option<std::time::Instant>,
    events: Vec<ScheduledAnimationEvent<i128>>,
}

impl PendingAnimationEvents {
    fn append(&mut self, now: std::time::Instant, events: Vec<ScheduledAnimationEvent<f32>>) {
        if events.is_empty() { return; }
        let origin = *self.origin.get_or_insert(now);
        let sample_time = if now >= origin {
            now.duration_since(origin).as_micros() as i128
        } else {
            -(origin.duration_since(now).as_micros() as i128)
        };
        self.events.extend(events.into_iter().map(|(offset, class, key, event)| {
            let offset = (offset * 1000.0).round() as i64;
            (sample_time + i128::from(offset), class, key, event)
        }));
    }
}

fn sort_animation_events<T: Copy, K: Ord>(
    root: &WebCore, events: &mut [ScheduledAnimationEvent<T>], scheduled_time: impl Fn(T) -> K,
) {
    // Stable: a start/end pair of one effect keeps its order. Times use whole
    // microseconds so effects started together tie, then follow composite order
    // (CSS Transitions 2 §4.1 and CSS Animations 2 §2.2).
    let tree_order = (events.len() > 1 && events.iter().any(|event| event.2.element != events[0].2.element))
        .then(|| element_tree_order(root, events.iter().map(|event| event.2.element)));
    let position = |id: u32| tree_order.as_ref().and_then(|order| order.get(&id).copied()).unwrap_or(0);
    events.sort_by(|a, b| scheduled_time(a.0).cmp(&scheduled_time(b.0))
        .then(a.1.cmp(&b.1))
        .then_with(|| position(a.2.element).cmp(&position(b.2.element)))
        .then(a.2.generated_order.cmp(&b.2.generated_order))
        .then_with(|| a.2.generation.cmp(&b.2.generation))
        .then_with(|| a.2.property.cmp(&b.2.property))
        .then(a.2.index.cmp(&b.2.index)));
}

/// The composite-order tie-break of one scheduled CSS event.
struct EventCompositeKey {
    element: u32,
    generated_order: u8,
    generation: Option<std::time::Instant>,
    property: String,
    index: usize,
}

impl EventCompositeKey {
    fn transition(element: u32, transition: &TransitionState) -> Self {
        // Transitions started by one style change share their start time.
        Self { element, generated_order: 0, generation: Some(transition.start_time), property: transition.property.clone(), index: 0 }
    }

    fn animation(element: u32, index: usize) -> Self {
        Self { element, generated_order: 0, generation: None, property: String::new(), index }
    }
}

/// Preorder positions of `wanted` elements, stopping once all are found.
fn element_tree_order(root: &WebCore, wanted: impl Iterator<Item = u32>) -> HashMap<u32, usize> {
    let mut missing: std::collections::HashSet<u32> = wanted.collect();
    let mut order = HashMap::new();
    let mut stack = vec![root];
    let mut position = 0;
    while let Some(node) = stack.pop() {
        if missing.remove(&node.node_id) {
            order.insert(node.node_id, position);
            if missing.is_empty() { break; }
        }
        position += 1;
        stack.extend(node.children.iter().rev());
    }
    order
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
            | "text-emphasis-color"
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
            | "lighting-color"
    )
}

/// Whether `node`'s sampled transform may be drawn from a 3D plane
/// (css-transforms-2 §6): a 3D-rendering parent, 3D syntax of its own, or a
/// sampled 3D function. A cheap gate before building a sampled style.
pub(crate) fn transform_samples_may_render_3d(node: &WebCore, parent: Option<&WebCore>,
    samples: &[(String, String)]) -> bool
{
    use crate::renderer::transform_3d as t3d;
    parent.is_some_and(|parent| t3d::used_preserve_3d(parent)
        || !matches!(parent.style.effects.perspective.trim(), "" | "none"))
        || t3d::style_may_render_3d(&node.style)
        || samples.iter().any(|(property, value)| animation_property_is_transform(property) && {
            // Individual transforms carry depth as a z component or axis.
            let individual = match property.as_str() {
                "translate" => crate::css::parse_individual_translate(value),
                "rotate" => crate::css::parse_individual_rotate(value),
                "scale" => crate::css::parse_individual_scale(value),
                _ => None,
            };
            if let Some(individual) = individual {
                return individual.ops.len() > 1 || individual.ops.iter().any(crate::types::TransformOp::is_3d);
            }
            let value = value.to_ascii_lowercase();
            ["3d(", "rotatex(", "rotatey(", "translatez(", "scalez(", "perspective("]
                .into_iter().any(|function| value.contains(function))
        })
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
            properties: vec![("opacity".into(), ".5".into())], composition: None }]);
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
            composition: None,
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
        style.text.color = Color::rgb(255, 0, 0);
        style.rare_mut().text_stroke_width = CssLength::Px(1.0);
        let underlying = extract_animation_style_for(&style, |property|
            property == "-webkit-text-stroke-width" || property == "-webkit-text-fill-color");
        let stops = keyframes_with_synthesized_endpoints(&[KeyframeStop {
            offset: 1.0, timing_fn: None,
            properties: vec![("-webkit-text-stroke-width".into(), "5px".into()),
                ("-webkit-text-fill-color".into(), "rgba(0,0,255,1)".into())],
            composition: None,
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
            timing_fn: EasingFn::Linear, allow_discrete: true, start_event_fired: false, sampled_to_value: None, custom: None,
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
    fn keyframe_indexed_lookup_follows_topology_mutation_into_shadow_trees() {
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
        // A shadow-tree element animates too (css-scoping-1 §3.5), so the
        // stale index falls back to a walk that finds it in the shadow tree.
        assert_eq!(super::indexed_keyframe_sample_node(&doc.root, &doc.node_index, target).unwrap().node_id, target);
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
    fn scripted_animation_samples_keep_pending_events_in_scheduled_order() {
        use super::PendingAnimationEvents;
        use std::{sync::{Arc, Mutex}, time::{Duration, Instant}};

        let mut doc = crate::html::parse_html(
            "<style>@keyframes fade{from{opacity:0}to{opacity:1}}
            #first{animation:fade 2s 4s linear both paused}
            #second{animation:fade 3s 2 linear both paused}</style>
            <div id=first></div><div id=second></div>");
        crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
        let first = doc.get_element_by_id("first").unwrap();
        let second = doc.get_element_by_id("second").unwrap();
        let now = Instant::now() + Duration::from_secs(5);
        for state in &mut doc.active_animations {
            state.start_time = now;
            state.paused_at = Some(now);
        }
        doc.tick_animations(now);

        let received = Arc::new(Mutex::new(Vec::new()));
        for (target, kind) in [(first, "animationstart"), (second, "animationiteration")] {
            let received = received.clone();
            doc.add_event_listener(target, kind, Box::new(move |event, _| {
                received.lock().unwrap().push(event.target);
            }), Default::default());
        }

        let mut pending = PendingAnimationEvents::default();
        let seek = |doc: &mut crate::types::Document, target, seconds| {
            let state = doc.active_animations.iter_mut().find(|state| state.element_id == target).unwrap();
            state.start_time = now - Duration::from_secs(seconds);
        };
        seek(&mut doc, first, 5);
        doc.sample_animations_for_script(now, &mut pending);
        let opacity = doc.animation_overrides[&first].iter().find(|(name, _)| name == "opacity").unwrap();
        assert_eq!(opacity.1.parse::<f32>().unwrap(), 0.5);
        assert!(received.lock().unwrap().is_empty());

        seek(&mut doc, second, 5);
        doc.sample_animations_for_script(now, &mut pending);
        assert!(received.lock().unwrap().is_empty());
        doc.dispatch_pending_animation_events(&mut pending);
        assert_eq!(*received.lock().unwrap(), [second, first]);
        doc.dispatch_pending_animation_events(&mut pending);
        assert_eq!(*received.lock().unwrap(), [second, first]);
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
                // Legacy lookups: the underlying node, then one phase node
                // that `sample_effect` shares between keyframe resolution and
                // the sample context (three before that sharing).
                assert_eq!(count, 2);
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
        std::sync::Arc::make_mut(&mut crate::dom::find_box_mut(&mut doc.root, id).unwrap().style).box_.float = crate::types::Float::Left;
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

/// The cascade position of one declaration for the starting-style
/// comparison: `!important` first, then layer (reversed for important
/// declarations, CSS Cascade 5 §6.4), specificity (author rules carry the
/// origin boost) and source order.
fn starting_style_cascade_key(rule: &crate::css::rule::CssRule, important: bool, index: usize)
    -> (bool, u32, u32, usize)
{
    let layer = if important { u32::MAX - rule.layer_rank } else { rule.layer_rank };
    (important, layer, rule.specificity, index)
}

impl Document {
    /// css-transitions-2 §4 "the starting style": the transitionable values
    /// of `elem_id`'s after-change style `after` with the `@starting-style`
    /// rules that match it cascaded in. Those rules compete with the
    /// ordinary matched rules and the `style` attribute by the usual
    /// cascade order (WPT `starting-style-cascade`: a later or more specific
    /// normal rule wins). `inherit` reads the parent's after-change style,
    /// never a parent starting style. `None` when no rule applies, or when
    /// the starting style is not rendered (`display: none`, WPT
    /// `starting-style-rule-none`), so no transition starts.
    pub(crate) fn starting_style_values(&self, elem_id: u32, after: &std::sync::Arc<ComputedStyle>,
        match_sets: &mut HashMap<String, HashSet<u32>>) -> Option<HashMap<String, String>>
    {
        use crate::css::rule::PseudoElement;
        let node = self.find_webcore(elem_id)?;
        let (owner, pseudo) = match pseudo_effect_role(&node.tag) {
            Some(role) => {
                let (owner, _) = self.pseudo_effect_owners.get(&elem_id)?;
                (*owner, match role {
                    "::before" => PseudoElement::Before,
                    "::after" => PseudoElement::After,
                    _ => PseudoElement::Marker,
                })
            }
            None => (elem_id, PseudoElement::None),
        };
        let (vw, vh) = (self.viewport_w, self.viewport_h);
        let mut winners: HashMap<String, ((bool, u32, u32, usize), String)> = HashMap::new();
        for (index, rule) in self.stylesheet.rules.iter().enumerate() {
            if !rule.starting_style || rule.pseudo_element != pseudo || rule.part_names.is_some()
                || rule.is_slotted || !self.stylesheet.media_matches(&rule.media_condition, vw, vh)
            {
                continue;
            }
            let selector = if pseudo == PseudoElement::None { rule.original_selector.clone() }
                else { rule.selectors.first().map(crate::html::serializer::serialize_selector).unwrap_or_default() };
            if selector.trim().is_empty() { continue; }
            let matched = match_sets.entry(selector).or_insert_with_key(|selector|
                crate::dom::query_selector_all_ids(&self.root, selector).into_iter().collect());
            if !matched.contains(&owner) { continue; }
            for (important, block) in [(false, &rule.declarations), (true, &rule.important_declarations)] {
                for (name, value) in block.iter() {
                    let key = starting_style_cascade_key(rule, important, index);
                    let entry = winners.entry(name.clone()).or_insert((key, value.clone()));
                    if key >= entry.0 { *entry = (key, value.clone()); }
                }
            }
        }
        if winners.is_empty() { return None; }
        // The ordinary rules that match the element outrank a starting-style
        // declaration they precede in the cascade.
        if let Some(report) = crate::css::debug_match_report_for_node_with_active(
            &self.root, &self.stylesheet, owner, vw, vh, self.focused_box, self.keyboard_focus,
            &crate::css::build_hover_chain(&self.root, self.hovered_box), self.fragment_target_id(),
            &self.base_url, self.active_box)
        {
            let matched: &[usize] = match pseudo {
                PseudoElement::None => &report.matched_rule_indices,
                PseudoElement::Before => &report.before_rule_indices,
                PseudoElement::After => &report.after_rule_indices,
                _ => &[],
            };
            for &index in matched {
                let Some(rule) = self.stylesheet.rules.get(index) else { continue; };
                for (important, block) in [(false, &rule.declarations), (true, &rule.important_declarations)] {
                    for (name, _) in block.iter() {
                        if let Some((key, _)) = winners.get(name)
                            && starting_style_cascade_key(rule, important, index) > *key
                        {
                            winners.remove(name);
                        }
                    }
                }
            }
        }
        if pseudo == PseudoElement::None && let Some(inline) = node.attributes.get("style") {
            let (normal, important) = crate::css::parser::parse_declarations_important(inline);
            for (is_important, block) in [(false, &normal), (true, &important)] {
                for (name, _) in block.iter() {
                    if winners.get(name).is_some_and(|(key, _)| !key.0 || is_important) { winners.remove(name); }
                }
            }
        }
        if winners.is_empty() { return None; }
        let parent_style = if pseudo == PseudoElement::None {
            Some(self.parent_node(owner)).filter(|parent| *parent != 0)
                .and_then(|parent| self.find_webcore(parent)).map(|parent| parent.style.clone())
        } else {
            self.find_webcore(owner).map(|owner| owner.style.clone())
        };
        let mut starting = (**after).clone();
        for (name, (_, value)) in winners {
            let value = if value.contains("var(") {
                crate::css::apply::resolve_var_references(&value, &starting.custom_props)
            } else { value };
            let value = value.trim();
            if value.eq_ignore_ascii_case("inherit") {
                if let Some(inherited) = parent_style.as_deref()
                    .and_then(|style| super::animation_helpers::transition_before_change_value(style, &name))
                {
                    crate::css::apply_property(&mut starting, &name, &inherited);
                }
                continue;
            }
            crate::css::apply_property(&mut starting, &name, value);
        }
        // The starting style gets the cascade's display fix-ups
        // (blockification of floats and absolutely positioned boxes, a
        // `display: contents` image). The declared display is explicit, so a
        // tag's default never overrides it. WPT `starting-style-adjustment`
        // expects a body-level `legend` with starting `display: inline` to be
        // blockified: Chrome 155 blockifies every legend, HTML §15.3.13 only
        // the rendered legend of a fieldset, and this engine's cascade
        // follows HTML, so the starting style does too.
        crate::css::cascade::finalize_display(&mut starting, &node.tag, true, parent_style.as_deref());
        if starting.box_.display == Display::None { return None; }
        Some(super::animation_helpers::extract_transitionable_style_for(&starting, |property| {
            after.rare().transitions.iter()
                .any(|definition| transition_property_matches_for(&definition.property, property, after))
        }))
    }
}
