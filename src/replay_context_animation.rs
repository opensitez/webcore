use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use baby_js::{Context, Value, Vm};

use crate::{
    css::view_transition::ScriptViewTransitionPseudo,
    dom::arena::NodeId,
    dom::events::{DomEvent, ListenerOptions, SVG_USE_SHADOW_EVENT_OBSERVER, WINDOW_TARGET, is_scoped_view_transition_pseudo},
    types::{
        AnimDirection, AnimState, AnimationComposition, AnimationPhase, Document, FillMode,
        EasingFn, KeyframeStop, ParsedAnimation, TransitionState,
        animation_runtime::PendingAnimationEvents,
    },
};

const NATIVE_EVENTS: &[&str] = &[
    "animationstart",
    "animationiteration",
    "animationend",
    "animationcancel",
    "transitionrun",
    "transitionstart",
    "transitionend",
    "transitioncancel",
    "beginEvent",
    "repeatEvent",
    "endEvent",
    "load",
    "error",
    "scroll",
    "scrollend",
    "loadstart",
    "loadedmetadata",
    "durationchange",
    "loadeddata",
    "canplay",
    "canplaythrough",
    "play",
    "playing",
    "pause",
    "ended",
    "seeking",
    "seeked",
    "timeupdate",
    "resize",
    "visibilitychange",
    "focus",
    "blur",
    "focusin",
    "focusout",
    "keydown",
    "keyup",
    "pointermove",
    "pointerover",
    "pointerout",
    "pointerenter",
    "pointerleave",
    "pointerdown",
    "pointerup",
    "touchstart",
    "touchmove",
    "touchend",
    "touchcancel",
    "pointercancel",
    "gotpointercapture",
    "lostpointercapture",
    "mousemove",
    "mouseover",
    "mouseout",
    "mouseenter",
    "mouseleave",
    "mousedown",
    "mouseup",
    "click",
    "auxclick",
    "dblclick",
];

pub(super) struct NativeEvent {
    kind: String,
    target: u32,
    path: Vec<u32>,
    svg_use_route: Option<Arc<[crate::dom::events::SvgUseEventRouteEntry]>>,
    bubbles: bool,
    cancelable: bool,
    composed: bool,
    time_stamp: f64,
    media: String,
    matches: bool,
    animation_name: String,
    property_name: String,
    pseudo_element: String,
    elapsed_time: f64,
    animation: Option<usize>,
    client_x: f32,
    client_y: f32,
    button: u8,
    buttons: u8,
    pointer_id: Option<u32>,
    related_target: u32,
    keyboard: Option<serde_json::Value>,
    touch: Option<serde_json::Value>,
    toggle: Option<(String, String)>,
}

impl NativeEvent {
    pub(super) fn is_native_mouse_up(&self) -> bool {
        self.kind == "pointerup" && self.pointer_id.is_some()
    }

    pub(super) fn json(&self) -> String {
        let svg_use_route = self.svg_use_route.as_ref().map(|route| {
            route.iter().map(|entry| serde_json::json!({
                "id": entry.id,
                "source": entry.source,
                "host": entry.host,
                "target": entry.target,
                "hidden": entry.hidden,
                "related": entry.related,
            })).collect::<Vec<_>>()
        });
        let mut event = serde_json::json!({
            "kind": self.kind,
            "target": self.target,
            "path": self.path,
            "svgUseRoute": svg_use_route,
            "bubbles": self.bubbles,
            "cancelable": self.cancelable,
            "composed": self.composed,
            "timeStamp": self.time_stamp,
            "media": self.media,
            "matches": self.matches,
            "animationName": self.animation_name,
            "propertyName": self.property_name,
            "pseudoElement": self.pseudo_element,
            "elapsedTime": self.elapsed_time,
            "animation": self.animation,
            "clientX": self.client_x,
            "clientY": self.client_y,
            "button": self.button,
            "buttons": self.buttons,
            "relatedTarget": self.related_target,
            "keyboard": self.keyboard,
            "toggle": self.toggle,
        });
        if let Some(pointer_id) = self.pointer_id {
            event["pointerId"] = pointer_id.into();
            event["pointerType"] = "mouse".into();
        }
        if let Some(touch) = &self.touch {
            event["touch"] = touch.clone();
        }
        event.to_string()
    }

    fn capture(event: &DomEvent, document: Option<&Document>) -> Self {
        let touch = event.touch_data().zip(document).map(|(touch, document)| {
            let point = |point: &crate::types::input_touch::TouchPoint| {
                let target = document.input_propagation_path(point.target).into_iter()
                    .find_map(|(_, host)| (host != 0).then_some(host)).unwrap_or(point.target);
                serde_json::json!({
                    "identifier": point.identifier,
                    "target": target,
                    "clientX": point.client.0, "clientY": point.client.1,
                    "pageX": point.page.0, "pageY": point.page.1,
                    "force": point.force,
                })
            };
            serde_json::json!({
                "changed": point(&touch.changed),
                "active": touch.active.iter().map(point).collect::<Vec<_>>(),
                "sameTarget": touch.active.iter().filter(|active| active.target == touch.changed.target)
                    .map(point).collect::<Vec<_>>(),
            })
        });
        Self {
            kind: event.event_type.clone(),
            target: event.target,
            path: event.composed_path.clone(),
            svg_use_route: event.svg_use_route.clone(),
            bubbles: event.bubbles,
            cancelable: event.cancelable,
            composed: event.composed,
            time_stamp: event.time_stamp,
            media: event.media.clone(),
            matches: event.matches,
            animation_name: event.animation_name.clone(),
            property_name: event.property_name.clone(),
            pseudo_element: event.pseudo_element.clone(),
            elapsed_time: event.elapsed_time,
            animation: None,
            client_x: event.client_x(),
            client_y: event.client_y(),
            button: event.button,
            buttons: event.buttons(),
            pointer_id: event.mouse_pointer_id.map(std::num::NonZeroU32::get),
            related_target: event.related_target,
            keyboard: matches!(event.event_type.as_str(), "keydown" | "keyup").then(|| serde_json::json!({
                "key": event.key(), "code": event.code(), "location": event.location(), "repeat": event.repeat(),
                "isComposing": event.is_composing(), "keyCode": event.key_code, "ctrlKey": event.ctrl_key,
                "shiftKey": event.shift_key, "altKey": event.alt_key, "metaKey": event.meta_key,
            })),
            touch,
            toggle: (event.event_type == "toggle")
                .then(|| (event.old_state.clone(), event.new_state.clone())),
        }
    }
}

#[derive(Clone, Eq, Hash, PartialEq)]
struct AnimationKey {
    element: u32,
    name: String,
    occurrence: usize,
    transition: bool,
}

struct EffectTiming {
    duration: Option<f32>,
    delay: f32,
    iterations: f32,
    fill: &'static str,
    direction: &'static str,
    easing: EasingFn,
}

impl Default for EffectTiming {
    fn default() -> Self {
        Self { duration: None, delay: 0.0, iterations: 1.0, fill: "auto",
            direction: "normal", easing: EasingFn::Linear }
    }
}

impl EffectTiming {
    fn animation(animation: &ParsedAnimation, script: bool, duration_auto: bool, fill_auto: bool) -> Self {
        Self {
            duration: (!duration_auto).then_some(animation.duration_ms),
            delay: animation.delay_ms,
            iterations: animation.iteration_count,
            fill: if fill_auto { "auto" } else {
                match animation.fill_mode {
                    FillMode::None => "none",
                    FillMode::Forwards => "forwards",
                    FillMode::Backwards => "backwards",
                    FillMode::Both => "both",
                }
            },
            direction: match animation.direction {
                AnimDirection::Normal => "normal",
                AnimDirection::Reverse => "reverse",
                AnimDirection::Alternate => "alternate",
                AnimDirection::AlternateReverse => "alternate-reverse",
            },
            easing: if script { animation.timing_fn.clone() } else { EasingFn::Linear },
        }
    }

    fn transition(state: &TransitionState) -> Self {
        Self {
            duration: Some(state.duration_ms),
            delay: state.delay_ms,
            fill: "backwards",
            easing: state.timing_fn.clone(),
            ..Self::default()
        }
    }

    fn value(&self, context: &Context) -> Value {
        context.create_array(vec![
            self.duration.map_or_else(|| Value::String("auto".into()), |ms| Value::Number(ms.into())),
            Value::Number(self.delay.into()),
            Value::Number(self.iterations.into()),
            Value::String(self.fill.into()),
            Value::String(self.direction.into()),
            Value::String(crate::dom::computed_style::serialize_easing(&self.easing).into()),
        ])
    }
}

struct ScriptKeyframeEffect {
    target: Option<u32>,
    pseudo: Option<ScriptViewTransitionPseudo>,
    timing: ParsedAnimation,
    stops: Arc<Vec<KeyframeStop>>,
    duration_auto: bool,
    fill_auto: bool,
    owner: Option<usize>,
}

#[derive(Default)]
pub(super) struct Animations {
    queue: Arc<Mutex<VecDeque<NativeEvent>>>,
    listeners: Vec<u32>,
    pending_events: PendingAnimationEvents,
    keys: Vec<AnimationKey>,
    handles: HashMap<AnimationKey, usize>,
    effect_timings: HashMap<usize, EffectTiming>,
    scoped_effect_targets: HashMap<u32, (u32, String)>,
    script_pseudo_targets: HashMap<usize, (u32, String)>,
    persisted: HashSet<usize>,
    script_keyframes: Vec<(String, Arc<Vec<KeyframeStop>>)>,
    keyframe_effects: Vec<ScriptKeyframeEffect>,
    associated_effects: HashMap<usize, usize>,
}

impl Animations {
    pub(super) fn install(&mut self, document: &mut Document, epoch: Instant) {
        // The runner builds the render tree before creating a JS realm. The first
        // event dispatch belongs to the page's first rendering opportunity.
        for state in document
            .active_animations
            .iter_mut()
            .chain(&mut document.finished_animations)
        {
            state.start_time = state.start_time.max(epoch);
            if let Some(held) = state.paused_at.as_mut() {
                *held = (*held).max(epoch);
            }
            state.phase = AnimationPhase::Before;
            state.start_event_fired = false;
            state.end_event_fired = false;
        }
        for transition in document.transition_states.values_mut().flatten() {
            transition.start_time = transition.start_time.max(epoch);
        }
        for &kind in NATIVE_EVENTS {
            self.listen(document, WINDOW_TARGET, kind);
        }
        self.listen(document, SVG_USE_SHADOW_EVENT_OBSERVER, "");
    }

    pub(super) fn listen(&mut self, document: &mut Document, target: u32, kind: &str) {
        let queue = self.queue.clone();
        let listener = document.add_event_listener(
            target,
            kind,
            Box::new(move |event, document| {
                if target == SVG_USE_SHADOW_EVENT_OBSERVER || event.svg_use_route.is_none() {
                    queue.lock().unwrap().push_back(NativeEvent::capture(event, Some(document)));
                }
            }),
            ListenerOptions::capture(true),
        );
        self.listeners.push(listener);
    }

    pub(super) fn observe_dom_event(&self, event: &DomEvent) {
        self.queue.lock().unwrap().push_back(NativeEvent::capture(event, None));
    }

    pub(super) fn restore_keyframes(&self, document: &mut Document) {
        for (name, keyframes) in &self.script_keyframes {
            document
                .stylesheet
                .keyframes
                .entry(name.clone())
                .or_insert_with(|| keyframes.clone());
        }
    }

    pub(super) fn create_keyframe_effect(
        &mut self, document: &Document, target: Option<u32>, frames: &serde_json::Value,
        options: &serde_json::Value,
    ) -> Result<usize, &'static str> {
        if target.is_some_and(|id| !document.is_element(id)) { return Err("TypeError"); }
        let pseudo = options["pseudoElement"].as_str().map(|specification| {
            ScriptViewTransitionPseudo::parse(specification).ok_or("NotSupportedError")?
                .map_err(|_| "SyntaxError")
        }).transpose()?;
        let (timing, stops) = parse_keyframe_effect(frames, options)?;
        let id = self.keyframe_effects.len();
        self.keyframe_effects.push(ScriptKeyframeEffect {
            target, pseudo, timing, stops: Arc::new(stops),
            duration_auto: options["durationAuto"].as_bool().unwrap_or(false),
            fill_auto: options["fill"].as_str() == Some("auto"),
            owner: None,
        });
        Ok(id)
    }

    pub(super) fn keyframe_effect_property(
        &mut self, context: &Context, document: &Document, id: usize, property: &str,
    ) -> Value {
        let Some(effect) = self.keyframe_effects.get(id) else { return Value::Undefined; };
        match property {
            "target" => effect.target.map_or(Value::Null, |id| Value::Number(id.into())),
            "pseudoElement" => effect.pseudo.as_ref()
                .map_or(Value::Null, |pseudo| Value::String(pseudo.selector().into())),
            "owner" => effect.owner.map_or(Value::Null, |id| Value::Number(id as f64)),
            "keyframes" => serialized_effect_keyframes(effect.stops.as_ref().clone(), None),
            "timing" => {
                if let Some(owner) = effect.owner {
                    return self.effect_timing(context, document, owner);
                }
                EffectTiming::animation(&effect.timing, true, effect.duration_auto, effect.fill_auto).value(context)
            }
            _ => Value::Undefined,
        }
    }

    pub(super) fn set_keyframe_effect_target(
        &mut self, document: &Document, id: usize, target: Option<u32>,
    ) -> Result<(), &'static str> {
        let effect = self.keyframe_effects.get_mut(id).ok_or("TypeError")?;
        if effect.target == target { return Ok(()); }
        if effect.owner.is_some() { return Err("NotSupportedError"); }
        if target.is_some_and(|id| !document.is_element(id)) { return Err("TypeError"); }
        effect.target = target;
        Ok(())
    }

    pub(super) fn update_detached_keyframe_duration(&mut self, id: usize, value: f64) -> Result<(), &'static str> {
        let effect = self.keyframe_effects.get_mut(id).ok_or("TypeError")?;
        if effect.owner.is_some() { return Err("InvalidStateError"); }
        effect.timing.duration_ms = finite_effect_duration(value)?;
        effect.duration_auto = false;
        Ok(())
    }

    pub(super) fn construct_from_keyframe_effect(
        &mut self, document: &mut Document, effect_id: usize, now: Instant,
    ) -> Result<(usize, Option<usize>), &'static str> {
        let effect = self.keyframe_effects.get(effect_id).ok_or("TypeError")?;
        let origin = effect.target.ok_or("NotSupportedError")?;
        if document.find_webcore(origin).is_none() || crate::dom::events::is_view_transition_pseudo(origin)
            || document.pseudo_effect_owners.contains_key(&origin) || document.svg_use_event_handle(origin).is_some()
        {
            return Err("NotSupportedError");
        }
        let previous = effect.owner;
        let pseudo = effect.pseudo.as_ref();
        let target = pseudo.map_or(origin, |pseudo| pseudo.target(document, origin).unwrap_or(NodeId::NONE.0));
        let pseudo_selector = pseudo.map(ScriptViewTransitionPseudo::selector);
        let mut timing = effect.timing.clone();
        if let Some((finished, index)) = previous.and_then(|id| {
            self.keys.get(id).and_then(|key| animation_slot(document, key))
        }) {
            timing = animation_state(document, finished, index).animation.clone();
            animation_state_mut(document, finished, index).replace_effect(None);
        }
        if let Some(previous) = previous { self.associated_effects.remove(&previous); }
        let name = format!("\u{1}animate-handle-{}", self.keys.len());
        timing.name.clone_from(&name);
        timing.name_scope = 0;
        timing.timeline = Default::default();
        timing.range = Default::default();
        timing.play_state_paused = false;
        let snapshot = EffectTiming::animation(&timing, true, effect.duration_auto, effect.fill_auto);
        document.finished_animations.push(AnimState {
            element_id: target,
            animation: timing,
            start_time: now,
            paused_at: None,
            start_event_fired: false,
            last_iteration_event: 0,
            list_order: 1_000_000 + self.keys.len(),
            end_event_fired: true,
            phase: AnimationPhase::Idle,
            script_play_state: None,
            web_animation: true,
            persist_view_transition_target: false,
            script_timing: false,
            effect_override: crate::types::EffectOverride::Keyframes(effect.stops.clone()),
            playback_rate: 1.0,
        });
        let id = self.handle(document, AnimationKey { element: target, name, occurrence: 0, transition: false },
            || Some(snapshot));
        if let Some(selector) = pseudo_selector {
            self.script_pseudo_targets.insert(id, (origin, selector));
        }
        self.keyframe_effects[effect_id].owner = Some(id);
        self.associated_effects.insert(id, effect_id);
        if previous.is_some() { self.sample(document, now); }
        Ok((id, previous))
    }

    pub(super) fn start_time_value(&self, document: &Document, id: usize, now: Instant, time: f64) -> Value {
        let Some((finished, index)) = self.keys.get(id).and_then(|key| animation_slot(document, key))
            else { return Value::Null; };
        let state = animation_state(document, finished, index);
        if state.is_idle() || state.animation.play_state_paused || state.animation.timeline.scroll_driven() {
            Value::Null
        } else {
            Value::Number(time - offset_ms(now, state.start_time))
        }
    }

    pub(super) fn set_start_time(
        &mut self, document: &mut Document, id: usize, now: Instant, time: f64, value: f64,
    ) -> Result<(), &'static str> {
        if !value.is_finite() { return Err("TypeError"); }
        let start = start_time(now, time - value)?;
        let Some((finished, index)) = self.keys.get(id).and_then(|key| animation_slot(document, key))
            else { return Err("InvalidStateError"); };
        let state = animation_state_mut(document, finished, index);
        if state.animation.timeline.scroll_driven() || state.playback_rate == 0.0 {
            return Err("NotSupportedError");
        }
        state.start_time = start;
        state.paused_at = None;
        if state.animation.play_state_paused {
            state.animation.play_state_paused = false;
            state.script_play_state = Some(false);
        }
        if state.is_idle() {
            state.phase = AnimationPhase::Before;
            state.end_event_fired = false;
        }
        self.sample(document, now);
        Ok(())
    }

    pub(super) fn set_associated_keyframe_effect(
        &mut self, document: &mut Document, animation: usize, next: Option<usize>, now: Instant,
    ) -> Result<Option<usize>, &'static str> {
        let key = self.keys.get(animation).ok_or("InvalidStateError")?;
        if key.transition || self.script_pseudo_targets.contains_key(&animation)
            || crate::dom::events::is_view_transition_pseudo(key.element)
            || document.pseudo_effect_owners.contains_key(&key.element)
            || document.svg_use_event_handle(key.element).is_some()
        {
            return Err("NotSupportedError");
        }
        let (finished, index) = animation_slot(document, key).ok_or("InvalidStateError")?;
        let (incoming, timing, old_owner) = if let Some(next) = next {
            let effect = self.keyframe_effects.get(next).ok_or("TypeError")?;
            if effect.target != Some(key.element) || effect.pseudo.is_some() { return Err("NotSupportedError"); }
            if effect.owner == Some(animation) { return Ok(None); }
            let from = effect.owner.and_then(|owner| {
                self.keys.get(owner).and_then(|key| animation_slot(document, key))
            });
            let params = match from {
                Some((finished, index)) => animation_state(document, finished, index).animation.clone(),
                None => effect.timing.clone(),
            };
            let timing = EffectTiming::animation(&params, true, effect.duration_auto, effect.fill_auto);
            (Some((params, effect.stops.clone())), Some(timing), effect.owner)
        } else {
            (None, None, None)
        };

        if let Some(previous) = self.associated_effects.remove(&animation) {
            let record = &mut self.keyframe_effects[previous];
            let displaced = animation_state(document, finished, index);
            record.timing = displaced.animation.clone();
            record.duration_auto &= !displaced.script_timing;
            record.owner = None;
        }
        if let Some(owner) = old_owner {
            if let Some((finished, index)) = self.keys.get(owner).and_then(|key| animation_slot(document, key)) {
                animation_state_mut(document, finished, index).replace_effect(None);
            }
            self.associated_effects.remove(&owner);
        }
        if let Some(id) = next {
            self.associated_effects.insert(animation, id);
            self.keyframe_effects[id].owner = Some(animation);
            if let Some(timing) = timing { self.effect_timings.insert(animation, timing); }
        }
        animation_state_mut(document, finished, index).replace_effect(incoming);
        self.sample(document, now);
        Ok(old_owner)
    }

    pub(super) fn create(
        &mut self,
        document: &mut Document,
        element: u32,
        frames: &serde_json::Value,
        options: &serde_json::Value,
        now: Instant,
    ) -> Result<usize, &'static str> {
        let (mut animation, stops) = parse_keyframe_effect(frames, options)?;
        let count = self.script_keyframes.len();
        let name = format!("\u{1}animate-{count}");
        animation.name.clone_from(&name);
        let mut transition_selector = None;
        let target = if let Some(specification) = options["pseudoElement"].as_str() {
            if let Some(parsed) = ScriptViewTransitionPseudo::parse(specification) {
                let pseudo = parsed.map_err(|_| "SyntaxError")?;
                transition_selector = Some(pseudo.selector());
                pseudo.target(document, element).unwrap_or(NodeId::NONE.0)
            } else {
                let role = match specification {
                    "::before" | ":before" => "::before",
                    "::after" | ":after" => "::after",
                    "::marker" => "::marker",
                    _ => return Err("NotSupportedError"),
                };
                let node = document
                    .get_node(element)
                    .and_then(|node| node.children.iter().find(|child| child.tag == role))
                    .ok_or("NotSupportedError")?
                    .node_id;
                document.pseudo_effect_owners.insert(node, (element, role));
                node
            }
        } else {
            element
        };
        let stops = Arc::new(stops);
        document
            .stylesheet
            .keyframes
            .insert(name.clone(), stops.clone());
        self.script_keyframes.push((name.clone(), stops));
        let timing = EffectTiming::animation(&animation, true,
            options["durationAuto"].as_bool() == Some(true), options["fill"].as_str() == Some("auto"));
        document.active_animations.push(AnimState {
            element_id: target,
            animation,
            start_time: now,
            paused_at: None,
            start_event_fired: false,
            last_iteration_event: 0,
            list_order: 1_000_000 + self.keys.len(),
            end_event_fired: false,
            phase: AnimationPhase::Before,
            script_play_state: None,
            web_animation: true,
            persist_view_transition_target: false,
            script_timing: false, effect_override: Default::default(),
            playback_rate: 1.0,
        });
        document.needs_animation_frame = true;
        let id = self.handle(document, AnimationKey {
            element: target,
            name,
            occurrence: 0,
            transition: false,
        }, || Some(timing));
        if let Some(selector) = transition_selector {
            self.script_pseudo_targets.insert(id, (element, selector));
        }
        Ok(id)
    }

    pub(super) fn next_completion(
        &self,
        document: &Document,
        ids: impl Iterator<Item = usize>,
        now: Instant,
    ) -> Option<u64> {
        ids.filter_map(|id| {
            let key = self.keys.get(id)?;
            if key.transition {
                let state = document
                    .transition_states
                    .get(&key.element)?
                    .iter()
                    .find(|state| state.property == key.name)?;
                return Some(
                    f64::from(state.duration_ms + state.delay_ms)
                        - offset_ms(now, state.start_time),
                );
            }
            let (finished, index) = animation_slot(document, key)?;
            if finished { return None; }
            let state = &document.active_animations[index];
            if state.is_idle() || state.animation.play_state_paused || state.paused_at.is_some() {
                return None;
            }
            let rate = f64::from(state.playback_rate);
            let current = state.current_time(now);
            if rate > 0.0 {
                Some((end_time(state) - current) / rate)
            } else if rate < 0.0 {
                Some(-current / rate)
            } else {
                None
            }
        })
        .filter(|time| time.is_finite())
        .reduce(f64::min)
        .map(|time| time.ceil().max(1.0) as u64)
    }

    pub(super) fn uninstall(&mut self, document: &mut Document) {
        for listener in self.listeners.drain(..) {
            document.remove_event_listener(listener);
        }
    }

    fn handle(&mut self, document: &Document, key: AnimationKey,
        timing: impl FnOnce() -> Option<EffectTiming>) -> usize {
        // Scoped pseudo IDs are unique across replacement transitions. An
        // existing Animation handle retains its effect origin after teardown.
        if is_scoped_view_transition_pseudo(key.element)
            && let std::collections::hash_map::Entry::Vacant(entry) = self.scoped_effect_targets.entry(key.element)
            && let Some((owner, state, slot, kind)) = document.scoped_view_transition_pseudo_target(key.element)
            && let Some(selector) = crate::css::view_transition::scoped_pseudo_selector(state, slot, kind)
        {
            entry.insert((owner, selector));
        }
        *self.handles.entry(key.clone()).or_insert_with(|| {
            let index = self.keys.len();
            self.keys.push(key);
            if let Some(timing) = timing() {
                self.effect_timings.insert(index, timing);
            }
            index
        })
    }

    pub(super) fn reattach_persisted_view_transition_effects(&mut self, document: &mut Document) {
        let root = document.root_element_id();
        let mut restored = false;
        for (&id, (owner, selector)) in &self.script_pseudo_targets {
            if root != Some(*owner) || !self.persisted.contains(&id) { continue; }
            let Some(Ok(pseudo)) = ScriptViewTransitionPseudo::parse(selector) else { continue };
            let Some(target) = pseudo.target(document, *owner) else { continue; };
            let key = &mut self.keys[id];
            let Some((finished, index)) = animation_slot(document, key) else { continue; };
            let state = animation_state_mut(document, finished, index);
            if state.element_id == target { continue; }
            self.handles.remove(key);
            key.element = target;
            self.handles.insert(key.clone(), id);
            state.element_id = target;
            restored = true;
        }
        if restored { self.restore_keyframes(document); }
    }

    pub(super) fn sample(&mut self, document: &mut Document, now: Instant) -> bool {
        document.sample_animations_for_script(now, &mut self.pending_events)
    }

    pub(super) fn dispatch_pending_events(&mut self, document: &mut Document) {
        document.dispatch_pending_animation_events(&mut self.pending_events);
    }

    pub(super) fn pop_event(&mut self, document: &Document) -> Option<NativeEvent> {
        let mut event = self.queue.lock().unwrap().pop_front()?;
        if event.kind.starts_with("animation") && !event.animation_name.is_empty() {
            let state = document
                .active_animations
                .iter()
                .chain(&document.finished_animations)
                .find(|state| {
                    state.animation.name == event.animation_name
                        && animation_owner(document, state.element_id) == event.target
                        && (event.pseudo_element.is_empty() == (state.element_id == event.target))
                });
            event.animation = Some(self.handle(document, AnimationKey {
                element: state.map_or(event.target, |state| state.element_id),
                name: event.animation_name.clone(),
                occurrence: 0,
                transition: false,
            }, || state.map(|state| EffectTiming::animation(&state.animation, state.script_effect_easing(), false, false))));
        }
        Some(event)
    }

    pub(super) fn list(
        &mut self,
        context: &Context,
        document: &Document,
        target: Option<u32>,
        subtree: bool,
    ) -> Value {
        let wanted = |id| match target {
            None => true,
            Some(target) if subtree => document.contains(target, animation_owner(document, id)),
            Some(target) => id == target,
        };
        let mut values = Vec::new();
        let mut transition_owners: Vec<_> = document
            .transition_states
            .keys()
            .copied()
            .filter(|id| wanted(*id))
            .collect();
        transition_owners.sort_unstable();
        for element in transition_owners {
            for transition in &document.transition_states[&element] {
                let id = self.handle(document, AnimationKey {
                    element,
                    name: transition.property.clone(),
                    occurrence: 0,
                    transition: true,
                }, || Some(EffectTiming::transition(transition)));
                values.push(Value::Number(id as f64));
            }
        }
        let mut states: Vec<_> = document
            .active_animations
            .iter()
            .chain(&document.finished_animations)
            .collect();
        states.sort_by_key(|state| state.list_order);
        let mut seen = HashMap::<_, usize>::new();
        for state in states {
            let element = state.element_id;
            let name = &state.animation.name;
            let count = seen.entry((element, name)).or_default();
            let contributes = state.has_effect() && !state.is_idle() && (!state.end_event_fired
                || matches!(state.animation.fill_mode, FillMode::Forwards | FillMode::Both));
            if contributes && wanted(element) {
                let id = self.handle(document, AnimationKey {
                    element,
                    name: name.clone(),
                    occurrence: *count,
                    transition: false,
                }, || Some(EffectTiming::animation(&state.animation, state.script_effect_easing(), false, false)));
                values.push(Value::Number(id as f64));
            }
            *count += 1;
        }
        context.create_array(values)
    }

    pub(super) fn effect_timing(
        &mut self, context: &Context, document: &Document, id: usize,
    ) -> Value {
        let Some(key) = self.keys.get(id) else { return Value::Undefined; };
        let previous = self.effect_timings.get(&id);
        let live = if key.transition {
            document.transition_states.get(&key.element)
                .and_then(|states| states.iter().find(|state| state.property == key.name))
                .map(EffectTiming::transition)
        } else {
            animation_slot(document, key).map(|(finished, index)| {
                let state = if finished { &document.finished_animations[index] }
                    else { &document.active_animations[index] };
                let duration_auto = !state.script_timing && previous.is_some_and(|timing| timing.duration.is_none());
                let fill_auto = previous.is_some_and(|timing| timing.fill == "auto");
                EffectTiming::animation(&state.animation, state.script_effect_easing(), duration_auto, fill_auto)
            })
        };
        if let Some(timing) = live {
            self.effect_timings.insert(id, timing);
        }
        self.effect_timings.get(&id).map_or_else(
            || EffectTiming::default().value(context), |timing| timing.value(context))
    }

    pub(super) fn property(
        &self,
        document: &Document,
        id: usize,
        name: &str,
        now: Instant,
    ) -> Value {
        let Some(key) = self.keys.get(id) else {
            return Value::Undefined;
        };
        if name == "element" {
            let owner = self.script_pseudo_targets.get(&id).or_else(|| self.scoped_effect_targets.get(&key.element))
                .map_or_else(|| animation_owner(document, key.element), |(owner, _)| *owner);
            return Value::Number(f64::from(owner));
        }
        if name == "pseudoElement" {
            let selector = self.script_pseudo_targets.get(&id).or_else(|| self.scoped_effect_targets.get(&key.element))
                .map(|(_, selector)| selector.clone())
                .or_else(|| crate::css::view_transition::pseudo_selector(document, key.element))
                .or_else(|| document.pseudo_effect_owners.get(&key.element).map(|(_, role)| (*role).to_owned()));
            return selector.map_or(Value::Null, |selector| Value::String(selector.into()));
        }
        if name == "replaceState" {
            return Value::String(if self.persisted.contains(&id) { "persisted" } else { "active" }.into());
        }
        if name == "name" {
            return Value::String(key.name.clone().into());
        }
        if name == "interface" {
            return Value::String(
                if key.transition {
                    "CSSTransition"
                } else if key.name.starts_with("\u{1}animate-") {
                    "Animation"
                } else {
                    "CSSAnimation"
                }
                .into(),
            );
        }
        if key.transition {
            let state = document
                .transition_states
                .get(&key.element)
                .and_then(|states| states.iter().find(|state| state.property == key.name));
            return match (name, state) {
                ("keyframes", Some(state)) => {
                    let stops = [(0.0, &state.from_value), (1.0, &state.to_value)]
                        .into_iter().map(|(offset, value)| KeyframeStop {
                            offset, properties: vec![(state.property.clone(), value.clone())],
                            timing_fn: None, composition: None,
                        }).collect();
                    serialized_effect_keyframes(stops, None)
                }
                ("keyframes", None) => Value::String("[]".into()),
                ("currentTime", Some(state)) => Value::Number(offset_ms(now, state.start_time)),
                ("playState", state) => Value::String(
                    if state.is_some() {
                        "running"
                    } else {
                        "finished"
                    }
                    .into(),
                ),
                ("currentTime", None) => Value::Null,
                _ => Value::Undefined,
            };
        }
        let state = animation_slot(document, key).map(|(finished, index)| {
            if finished { &document.finished_animations[index] } else { &document.active_animations[index] }
        });
        match (name, state) {
            ("keyframes", Some(state)) => {
                let stops = if crate::dom::events::is_view_transition_pseudo(state.element_id) {
                    crate::css::view_transition::pseudo_effect_keyframes(document, state.element_id, &key.name, state.animation.name_scope)
                        .unwrap_or_default()
                } else {
                    state.effect_keyframes(&crate::css::tree_scope::Keyframes::new(&document.stylesheet.keyframes, &document.root))
                        .map_or_else(Vec::new, |stops| stops.as_ref().clone())
                };
                serialized_effect_keyframes(stops, (!state.script_effect_easing()).then_some(&state.animation))
            }
            ("keyframes", None) => Value::String("[]".into()),
            ("currentTime", Some(state)) if !state.is_idle() => Value::Number(state.current_time(now)),
            ("currentTime", Some(_)) => Value::Null,
            ("currentTime", None) => Value::Null,
            ("playbackRate", Some(state)) => Value::Number(f64::from(state.playback_rate)),
            ("playState", state) => Value::String(
                match state {
                    None => "idle",
                    Some(state) if state.is_idle() => "idle",
                    Some(state) if state.animation.play_state_paused => "paused",
                    Some(state) if state.playback_rate < 0.0 && state.current_time(now) <= 0.0 => {
                        "finished"
                    }
                    Some(state)
                        if state.playback_rate >= 0.0 && state.phase == AnimationPhase::After =>
                    {
                        "finished"
                    }
                    _ => "running",
                }
                .into(),
            ),
            _ => Value::Undefined,
        }
    }

    /// Move the sampled box of an ordinary script-created effect without
    /// changing its playback or Replay identity.
    pub(super) fn retarget(
        &mut self, document: &mut Document, id: usize, target: u32,
    ) -> Result<bool, &'static str> {
        let key = self.keys.get(id).cloned().ok_or("InvalidStateError")?;
        if key.transition || self.script_pseudo_targets.contains_key(&id) { return Err("NotSupportedError"); }
        if !document.is_element(target) || document.find_webcore(target).is_none() {
            return Err("TypeError");
        }
        let is_pseudo = |id| crate::dom::events::is_view_transition_pseudo(id)
            || document.pseudo_effect_owners.contains_key(&id)
            || document.svg_use_event_handle(id).is_some();
        if is_pseudo(key.element) || is_pseudo(target) {
            return Err("NotSupportedError");
        }

        let (finished, index) = animation_slot(document, &key).ok_or("InvalidStateError")?;
        let states = if finished { &mut document.finished_animations } else { &mut document.active_animations };
        let state = &mut states[index];
        // CSS effect ownership also drives cascade matching and event routing.
        if !state.web_animation { return Err("NotSupportedError"); }
        if key.element == target { return Ok(false); }

        let next = AnimationKey { element: target, ..key.clone() };
        if self.handles.get(&key) != Some(&id) || self.handles.contains_key(&next) {
            return Err("InvalidStateError");
        }
        self.handles.remove(&key);
        self.handles.insert(next.clone(), id);
        self.keys[id] = next;
        state.element_id = target;
        document.needs_animation_frame = true;
        Ok(true)
    }

    pub(super) fn change(
        &mut self,
        document: &mut Document,
        id: usize,
        operation: &str,
        value: f64,
        now: Instant,
    ) -> Result<(), &'static str> {
        let Some(key) = self.keys.get(id) else {
            return Err("InvalidStateError");
        };
        if operation == "persist" {
            self.persisted.insert(id);
            if self.script_pseudo_targets.get(&id)
                .is_some_and(|(owner, _)| document.root_element_id() == Some(*owner))
                && let Some((finished, index)) = animation_slot(document, key)
            {
                animation_state_mut(document, finished, index).persist_view_transition_target = true;
            }
            return Ok(());
        }
        if key.transition {
            let Some(state) = document
                .transition_states
                .get_mut(&key.element)
                .and_then(|states| states.iter_mut().find(|state| state.property == key.name))
            else {
                return Ok(());
            };
            let time = match operation {
                "seek" => value,
                "finish" => f64::from(state.duration_ms + state.delay_ms).max(0.0),
                _ => return Err("NotSupportedError"),
            };
            state.start_time = start_time(now, time)?;
            return Ok(());
        }
        let Some((finished, index)) = animation_slot(document, key) else { return Ok(()) };
        if operation == "cancel" {
            document.cancel_script_animation(finished, index, now);
            return Ok(());
        }
        let state = if finished { &mut document.finished_animations[index] }
            else { &mut document.active_animations[index] };
        if operation == "updateDuration" {
            if state.animation.timeline.scroll_driven() { return Err("NotSupportedError"); }
            state.animation.duration_ms = finite_effect_duration(value)?;
            if let Some(effect) = self.associated_effects.get(&id) {
                self.keyframe_effects[*effect].duration_auto = false;
            }
            state.script_timing = true;
            let fill_auto = self.effect_timings.get(&id).is_some_and(|timing| timing.fill == "auto");
            self.effect_timings.insert(id,
                EffectTiming::animation(&state.animation, state.script_effect_easing(), false, fill_auto));
            self.sample(document, now);
            return Ok(());
        }
        let idle = state.is_idle();
        let current = if idle { 0.0 } else { state.current_time(now) };
        let rate = f64::from(state.playback_rate);
        match operation {
            "seek" => {
                if rate != 0.0 && !state.animation.play_state_paused {
                    state.paused_at = None;
                }
                let at = if rate == 0.0 || state.animation.play_state_paused {
                    *state.paused_at.get_or_insert(now)
                } else {
                    now
                };
                state.start_time = start_time(at, if rate == 0.0 { value } else { value / rate })?;
                if idle {
                    state.animation.play_state_paused = true;
                    state.script_play_state = Some(true);
                    state.paused_at = Some(now);
                }
            }
            "finish" => {
                let time = end_time(state);
                if rate == 0.0 || (rate > 0.0 && !time.is_finite()) {
                    return Err("InvalidStateError");
                }
                let start = start_time(now, if rate < 0.0 { 0.0 } else { time / rate })?;
                state.start_time = start;
                state.paused_at = None;
                if state.animation.play_state_paused || idle {
                    state.script_play_state = Some(false);
                }
                state.animation.play_state_paused = false;
            }
            "pause" => {
                if idle {
                    let time = if rate < 0.0 { end_time(state) / rate } else { 0.0 };
                    state.start_time = start_time(now, time)?;
                }
                state.paused_at.get_or_insert(now);
                state.animation.play_state_paused = true;
                state.script_play_state = Some(true);
            }
            "play" => {
                let current = if rate > 0.0 && current >= end_time(state) {
                    0.0
                } else if rate < 0.0 && current <= 0.0 {
                    end_time(state)
                } else {
                    current
                };
                let start = start_time(now, if rate == 0.0 { current } else { current / rate })?;
                state.start_time = start;
                state.paused_at = (rate == 0.0).then_some(now);
                state.animation.play_state_paused = false;
                state.script_play_state = Some(false);
            }
            "updatePlaybackRate" => {
                let start = start_time(
                    now,
                    if value == 0.0 {
                        current
                    } else {
                        current / value
                    },
                )?;
                state.start_time = start;
                state.paused_at =
                    (state.animation.play_state_paused || value == 0.0).then_some(now);
                state.playback_rate = value as f32;
            }
            _ => return Err("NotSupportedError"),
        }
        if idle && operation != "updatePlaybackRate" {
            state.phase = AnimationPhase::Before;
            state.end_event_fired = false;
            if finished {
                let state = document.finished_animations.remove(index);
                document.active_animations.push(state);
            }
            document.needs_animation_frame = true;
        }
        if matches!(operation, "seek" | "finish") {
            self.sample(document, now);
        }
        Ok(())
    }
}

pub(super) fn next_sample(document: &Document, now: Instant) -> Option<u64> {
    let animations = document.active_animations.iter().filter_map(|state| {
        let rate = f64::from(state.playback_rate);
        if state.is_idle() || state.paused_at.is_some() || state.animation.play_state_paused || rate <= 0.0 {
            return None;
        }
        let current = state.current_time(now);
        let delay = f64::from(state.animation.delay_ms);
        let duration = f64::from(state.animation.duration_ms);
        let end = end_time(state);
        if current < delay {
            return Some((delay - current) / rate);
        }
        if current >= end || duration <= 0.0 {
            return None;
        }
        let iteration = ((current - delay) / duration).floor() + 1.0;
        Some(((delay + iteration * duration).min(end) - current) / rate)
    });
    let transitions = document
        .transition_states
        .values()
        .flatten()
        .filter_map(|state| {
            let now = offset_ms(now, state.start_time);
            let delay = f64::from(state.delay_ms);
            let end = delay + f64::from(state.duration_ms);
            if now < delay {
                Some(delay - now)
            } else if now < end {
                Some(end - now)
            } else {
                None
            }
        });
    animations
        .chain(transitions)
        .filter(|time| time.is_finite())
        .reduce(f64::min)
        .map(|time| time.ceil().max(1.0) as u64)
}

fn animation_state(document: &Document, finished: bool, index: usize) -> &AnimState {
    let states = if finished { &document.finished_animations } else { &document.active_animations };
    &states[index]
}

fn animation_state_mut(document: &mut Document, finished: bool, index: usize) -> &mut AnimState {
    let states = if finished { &mut document.finished_animations } else { &mut document.active_animations };
    &mut states[index]
}

fn finite_effect_duration(value: f64) -> Result<f32, &'static str> {
    if value.is_nan() || value < 0.0 { return Err("TypeError"); }
    let duration = value as f32;
    if !duration.is_finite() { return Err("NotSupportedError"); }
    Ok(duration)
}

fn parse_keyframe_effect(
    frames: &serde_json::Value, options: &serde_json::Value,
) -> Result<(ParsedAnimation, Vec<KeyframeStop>), &'static str> {
    let easing = |value: &str| crate::css::parse_easing_checked(value).ok_or("TypeError");
    let composition = |value: &str| match value {
        "replace" => Ok(AnimationComposition::Replace),
        "add" => Ok(AnimationComposition::Add),
        "accumulate" => Ok(AnimationComposition::Accumulate),
        _ => Err("TypeError"),
    };
    let mut stops = Vec::new();
    for frame in frames.as_array().ok_or("TypeError")? {
        let mut properties = Vec::new();
        for pair in frame["properties"].as_array().ok_or("TypeError")? {
            properties.push((
                pair[0].as_str().ok_or("TypeError")?.to_string(),
                pair[1].as_str().ok_or("TypeError")?.to_string(),
            ));
        }
        stops.push(KeyframeStop {
            offset: frame["offset"].as_f64().ok_or("TypeError")? as f32,
            timing_fn: frame["easing"].as_str().map(easing).transpose()?,
            composition: frame["composite"]
                .as_str()
                .filter(|value| *value != "auto")
                .map(composition)
                .transpose()?,
            properties,
        });
    }
    let nonnegative_timing = |key| {
        if options[key].as_str() == Some("Infinity") {
            Ok(f32::INFINITY)
        } else {
            options[key]
                .as_f64()
                .filter(|value| *value >= 0.0)
                .map(|value| value as f32)
                .ok_or("TypeError")
        }
    };
    let animation = ParsedAnimation {
        duration_ms: nonnegative_timing("duration")?,
        delay_ms: options["delay"].as_f64().ok_or("TypeError")? as f32,
        iteration_count: nonnegative_timing("iterations")?,
        timing_fn: easing(options["easing"].as_str().ok_or("TypeError")?)?,
        direction: match options["direction"].as_str() {
            Some("normal") => AnimDirection::Normal,
            Some("reverse") => AnimDirection::Reverse,
            Some("alternate") => AnimDirection::Alternate,
            Some("alternate-reverse") => AnimDirection::AlternateReverse,
            _ => return Err("TypeError"),
        },
        fill_mode: match options["fill"].as_str() {
            Some("auto" | "none") => FillMode::None,
            Some("forwards") => FillMode::Forwards,
            Some("backwards") => FillMode::Backwards,
            Some("both") => FillMode::Both,
            _ => return Err("TypeError"),
        },
        composition: composition(options["composite"].as_str().ok_or("TypeError")?)?,
        ..Default::default()
    };
    Ok((animation, stops))
}

/// The native sampler partitions the list by state. Rank matching effects
/// by their authored order so an idle duplicate still occupies its slot.
fn animation_slot(document: &Document, key: &AnimationKey) -> Option<(bool, usize)> {
    let mut matches = document.active_animations.iter().enumerate().map(|(index, state)| (false, index, state))
        .chain(document.finished_animations.iter().enumerate().map(|(index, state)| (true, index, state)))
        .filter(|(_, _, state)| matches_key(state, key));
    let first = matches.next()?;
    if key.occurrence == 0 {
        let (finished, index, _) = matches.min_by_key(|(_, _, state)| state.list_order)
            .filter(|(_, _, state)| state.list_order < first.2.list_order).unwrap_or(first);
        return Some((finished, index));
    }
    let mut ordered: Vec<_> = std::iter::once(first).chain(matches).collect();
    ordered.sort_by_key(|(_, _, state)| state.list_order);
    ordered.get(key.occurrence).map(|&(finished, index, _)| (finished, index))
}

fn matches_key(state: &AnimState, key: &AnimationKey) -> bool {
    state.animation.name == key.name && (state.element_id == key.element
        || (state.persist_view_transition_target && state.element_id == NodeId::NONE.0))
}

fn serialized_effect_keyframes(stops: Vec<KeyframeStop>, css: Option<&ParsedAnimation>) -> Value {
    let frames: Vec<_> = stops.into_iter().map(|stop| {
        let mut entry = serde_json::Map::new();
        for (property, value) in stop.properties {
            let name = if property.starts_with("--") {
                property
            } else {
                let mut words = property.split('-');
                let mut name = words.next().unwrap_or_default().to_owned();
                for word in words {
                    let mut characters = word.chars();
                    if let Some(first) = characters.next() {
                        name.push(first.to_ascii_uppercase());
                        name.push_str(characters.as_str());
                    }
                }
                name
            };
            entry.insert(name, serde_json::Value::String(value));
        }
        let easing = stop.timing_fn.as_ref().or_else(|| css.map(|animation| &animation.timing_fn))
            .map_or_else(|| "linear".into(), crate::dom::computed_style::serialize_easing);
        let composite = match stop.composition.as_ref().or_else(|| css.map(|animation| &animation.composition)) {
            Some(AnimationComposition::Replace) => "replace",
            Some(AnimationComposition::Add) => "add",
            Some(AnimationComposition::Accumulate) => "accumulate",
            None => "auto",
        };
        entry.insert("offset".into(), serde_json::json!(stop.offset));
        entry.insert("computedOffset".into(), serde_json::json!(stop.offset));
        entry.insert("easing".into(), serde_json::Value::String(easing));
        entry.insert("composite".into(), serde_json::json!(composite));
        entry
    }).collect();
    Value::String(serde_json::to_string(&frames).expect("keyframe serialization").into())
}

fn animation_owner(document: &Document, id: u32) -> u32 {
    crate::css::view_transition::pseudo_target_owner(document, id)
        .or_else(|| document.pseudo_effect_owners.get(&id).map(|owner| owner.0))
        .unwrap_or(id)
}

fn offset_ms(now: Instant, start: Instant) -> f64 {
    now.checked_duration_since(start).map_or_else(
        || -start.duration_since(now).as_secs_f64() * 1000.0,
        |delta| delta.as_secs_f64() * 1000.0,
    )
}

fn start_time(now: Instant, offset_ms: f64) -> Result<Instant, &'static str> {
    let span = Duration::try_from_secs_f64(offset_ms.abs() / 1000.0).map_err(|_| "TypeError")?;
    if offset_ms < 0.0 {
        now.checked_add(span)
    } else {
        now.checked_sub(span)
    }
    .ok_or("TypeError")
}

fn end_time(state: &AnimState) -> f64 {
    (f64::from(state.animation.delay_ms)
        + f64::from(state.animation.duration_ms) * f64::from(state.animation.iteration_count))
    .max(0.0)
}
