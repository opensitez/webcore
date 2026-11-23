//! Transitions and animations of custom properties (css-transitions-2 §2,
//! css-properties-values-api-1 §2.5, css-values-5 §7.7).
//!
//! - An unregistered custom property, or a registered one with the universal
//!   syntax `*`, is discrete. It transitions only under `allow-discrete` and
//!   flips at 50%. The guaranteed-invalid value (unset) is an endpoint like
//!   any other.
//! - A registered one interpolates by its syntax
//!   (`PropertyRegistration::interpolate`).
//! - Samples reach `var()` users through the cascade (`css::animated_custom`),
//!   never through the post-cascade overrides.
//! - A sample keeps the `attr()` taint of the endpoint it came from.

use super::animation_runtime::{selected_transition_definition_for, transition_cancel_event, transition_event};
use super::{ComputedStyle, CustomTransition, Document, TransitionState, WebCore};
use crate::css::animated_custom::{AnimatedCustomSamples, AnimatedCustomValue, CustomBase};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Whether `from → to` of the custom property `name` has no interpolation.
pub(crate) fn custom_values_are_discrete(stylesheet: &crate::css::Stylesheet, name: &str, from: &str, to: &str) -> bool {
    stylesheet.registered_properties.get(name)
        .is_none_or(|registration| registration.interpolate(from, to, 0.5).is_none())
}

/// A custom property's sample at eased progress `t` and its taint: an
/// interpolated value reads both endpoints, a discrete one the endpoint it
/// shows.
pub(crate) fn custom_transition_value(custom: &CustomTransition, t: f32) -> (Option<String>, bool) {
    if let (Some(registration), Some(from), Some(to)) = (&custom.registration, &custom.from, &custom.to)
        && let Some(value) = registration.interpolate(from, to, t)
    {
        return (Some(value), custom.from_tainted || custom.to_tainted);
    }
    if t < 0.5 { (custom.from.clone(), custom.from_tainted) } else { (custom.to.clone(), custom.to_tainted) }
}

/// The sample of the custom transition `transition` at `now`, as the
/// cascade takes it; `None` for other transitions.
pub(crate) fn custom_transition_sample(transition: &TransitionState, now: std::time::Instant)
    -> Option<AnimatedCustomValue>
{
    let custom = transition.custom.as_deref()?;
    let delayed_ms = now.saturating_duration_since(transition.start_time).as_secs_f32() * 1000.0 - transition.delay_ms;
    let (value, tainted) = if delayed_ms < 0.0 {
        (custom.from.clone(), custom.from_tainted)
    } else if transition.duration_ms <= 0.0 || delayed_ms >= transition.duration_ms {
        (custom.to.clone(), custom.to_tainted)
    } else {
        let eased = super::apply_easing(&transition.timing_fn, delayed_ms / transition.duration_ms);
        custom_transition_value(custom, eased)
    };
    Some(AnimatedCustomValue { name: transition.property.clone(), value, tainted, transition: true })
}

impl Document {
    /// The un-animated value of `name` on `id` and its taint: the base the
    /// cascade recorded when `id` has a sample of `name`, else its style's.
    fn custom_property_after_change(&self, id: u32, style: &ComputedStyle, name: &str) -> CustomBase {
        if let Some((_, base)) = self.custom_property_bases.get(&id)
            .and_then(|bases| bases.iter().find(|(base, _)| base == name))
        {
            return base.clone();
        }
        (style.custom_props.get(name).cloned(), style.custom_props.is_tainted(name))
    }

    /// css-transitions-1 §3 for the custom properties `style`'s
    /// `transition-property` names (`sync_transitions` handles the others).
    /// `current` is the after-change sample: the un-animated values, absent
    /// when unset. The before-change values are the last ones recorded.
    pub(super) fn sync_custom_property_transitions(&mut self, id: u32, style: &Arc<ComputedStyle>,
        current: &HashMap<String, String>, now: std::time::Instant,
        started: &mut Vec<crate::dom::events::DomEvent>, cancelled: &mut Vec<crate::dom::events::DomEvent>)
    {
        // An element without a before-change style starts nothing.
        let Some(before) = self.prev_styles.get(&id) else { return; };
        let definitions = &style.rare().transitions;
        let mut names: Vec<&str> = Vec::new();
        for definition in definitions.iter().filter(|definition| definition.property.starts_with("--")) {
            if !names.contains(&definition.property.as_str()) { names.push(&definition.property); }
        }
        let changes: Vec<(String, Option<String>, Option<String>, usize)> = names.into_iter().filter_map(|name| {
            let index = selected_transition_definition_for(name, definitions, style)?;
            let (from, to) = (before.get(name).cloned(), current.get(name).cloned());
            (from != to).then(|| (name.to_string(), from, to, index))
        }).collect();
        for (name, before, after, index) in changes {
            let definition = &definitions[index];
            let discrete = match (&before, &after) {
                (Some(from), Some(to)) => custom_values_are_discrete(&self.stylesheet, &name, from, to),
                _ => true,
            };
            let running = self.transition_states.get(&id)
                .and_then(|states| states.iter().position(|state| state.property == name));
            let cancel = |document: &mut Document, cancelled: &mut Vec<crate::dom::events::DomEvent>| {
                if let Some(index) = running && let Some(states) = document.transition_states.get_mut(&id) {
                    let old = states.remove(index);
                    cancelled.push(transition_cancel_event(id, &old, now));
                }
            };
            if definition.duration_ms.max(0.0) + definition.delay_ms <= 0.0 || (discrete && !definition.allow_discrete) {
                cancel(self, cancelled);
                continue;
            }
            let old = running.and_then(|index| self.transition_states.get(&id).map(|states| states[index].clone()));
            if old.as_ref().and_then(|old| old.custom.as_deref()).is_some_and(|custom| custom.to == after) { continue; }
            // A running transition hands on its current sample (and taint).
            let (from, from_tainted) = match old.as_ref().and_then(|old| custom_transition_sample(old, now)) {
                Some(sample) => (sample.value, sample.tainted),
                None => (before, self.transition_style_refs.get(&id)
                    .is_some_and(|before| before.custom_props.is_tainted(&name))),
            };
            cancel(self, cancelled);
            if old.is_some() && from == after { continue; }
            let to_tainted = self.custom_property_after_change(id, style, &name).1;
            let custom = Arc::new(CustomTransition {
                registration: self.stylesheet.registered_properties.get(&name).cloned(),
                from: from.clone(), to: after.clone(), from_tainted, to_tainted,
            });
            let state = TransitionState {
                property: name,
                from_value: from.clone().unwrap_or_default(),
                to_value: after.unwrap_or_default(),
                reversing_adjusted_start_value: from.unwrap_or_default(),
                reversing_shortening_factor: 1.0,
                start_time: now,
                duration_ms: definition.duration_ms,
                delay_ms: definition.delay_ms,
                timing_fn: definition.timing_fn.clone(),
                allow_discrete: definition.allow_discrete,
                start_event_fired: definition.delay_ms <= 0.0,
                sampled_to_value: None,
                custom: Some(custom),
            };
            let elapsed = (-state.delay_ms).clamp(0.0, state.duration_ms.max(0.0));
            started.push(transition_event("transitionrun", id, &state, elapsed));
            if state.delay_ms <= 0.0 { started.push(transition_event("transitionstart", id, &state, elapsed)); }
            self.transition_states.entry(id).or_default().push(state);
        }
    }

    /// After a tick: publish the custom-property samples (`transitions`,
    /// then CSS animations' `--*` entries of `animation_overrides`, which
    /// sit above them) to the cascade, and restyle every element whose
    /// style was cascaded with other samples (and so its subtree, through
    /// inheritance). An element whose samples ended keeps an empty entry
    /// until one restyle has dropped them.
    pub(crate) fn publish_custom_property_samples(&mut self, transitions: Vec<(u32, AnimatedCustomValue)>) {
        if transitions.is_empty() && self.custom_property_cascaded.is_empty()
            && !self.animation_overrides.values().any(|overrides| overrides.iter().any(|(name, _)| name.starts_with("--")))
        {
            if !self.custom_property_samples.is_empty() {
                self.custom_property_samples = AnimatedCustomSamples::default();
                self.custom_property_bases.clear();
            }
            return;
        }
        let mut samples: HashMap<u32, Vec<AnimatedCustomValue>> = HashMap::new();
        for (id, sample) in transitions { samples.entry(id).or_default().push(sample); }
        for (&id, overrides) in &self.animation_overrides {
            for (name, value) in overrides.iter().filter(|(name, _)| name.starts_with("--")) {
                let values = samples.entry(id).or_default();
                values.retain(|sample| sample.name != *name);
                values.push(AnimatedCustomValue { name: name.clone(), value: Some(value.clone()),
                    tainted: false, transition: false });
            }
        }
        let mut samples: HashMap<u32, Arc<[AnimatedCustomValue]>> = samples.into_iter()
            .map(|(id, values)| (id, values.into())).collect();
        for (&id, cascaded) in &self.custom_property_cascaded {
            if !cascaded.is_empty() && !samples.contains_key(&id) { samples.insert(id, Arc::from([])); }
        }
        let stale: HashSet<u32> = samples.iter()
            .filter(|(id, values)| match self.custom_property_cascaded.get(id) {
                Some(cascaded) => cascaded != *values,
                None => !values.is_empty(),
            })
            .map(|(id, _)| *id)
            .collect();
        self.custom_property_bases.retain(|id, _| samples.get(id).is_some_and(|values| !values.is_empty()));
        self.custom_property_samples = AnimatedCustomSamples::new(samples);
        if stale.is_empty() { return; }
        fn mark(node: &mut WebCore, ids: &mut HashSet<u32>) -> bool {
            let mut hit = false;
            if ids.remove(&node.node_id) {
                node.cascade_dirty = true;
                node.layout.layout_dirty = true;
                hit = true;
            }
            for child in &mut node.children {
                if ids.is_empty() { break; }
                if mark(child, ids) {
                    node.has_dirty_descendant = true;
                    node.has_dirty_layout_descendant = true;
                    hit = true;
                }
            }
            hit
        }
        // The targeted restyle of `cascade_dirty` elements, as for a
        // resource batch (`native_state_dirty`): never a full cascade.
        let mut stale = stale;
        if mark(&mut self.root, &mut stale) {
            self.native_state_dirty = true;
            self.native_state_geometry_reusable = false;
        }
        // Ids left are no longer in the tree.
        self.custom_property_cascaded.retain(|id, _| !stale.contains(id));
    }

    /// The custom-property samples for a style flush, as a scope the cascade
    /// reads (`None` when there are none, which is every ordinary page).
    pub(crate) fn enter_custom_property_samples(&self) -> Option<crate::css::animated_custom::AnimatedCustomScope> {
        crate::css::animated_custom::enter(&self.custom_property_samples)
    }

    /// Keep the base values a style flush recorded, and which samples each
    /// restyled element now has.
    pub(crate) fn finish_custom_property_samples(&mut self,
        scope: Option<crate::css::animated_custom::AnimatedCustomScope>)
    {
        let Some(scope) = scope else { return; };
        for (id, bases) in scope.finish() {
            match self.custom_property_samples.get(&id) {
                Some(values) if !values.is_empty() => {
                    self.custom_property_cascaded.insert(id, values.clone());
                    self.custom_property_bases.insert(id, bases);
                }
                _ => { self.custom_property_cascaded.remove(&id); }
            }
        }
    }
}
