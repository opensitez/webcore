use std::{collections::BTreeMap, time::Instant};

use baby_js::{Context, Value, Vm};

use super::{DocumentRuntime, Renderer, flush_style, frames::Window};
use crate::{
    dom::{
        events::is_document_view_transition_pseudo,
        view_transition::{ViewTransitionParams, ViewTransitionState, VtEnd, VtPhase},
    },
    types::Document,
};

#[derive(Clone, Copy)]
pub(super) enum Owner {
    Document,
    Element(u32),
    Frame(u32),
}

pub(super) type Transitions = BTreeMap<u32, Owner>;

impl Owner {
    pub(super) fn element(self) -> Option<u32> {
        match self {
            Self::Element(owner) => Some(owner),
            Self::Document | Self::Frame(_) => None,
        }
    }

    fn read<R>(self, window: &Window, parent: &Document,
        run: impl FnOnce(&Document, Option<u32>) -> R,
    ) -> Option<R> {
        if let Self::Frame(generation) = self {
            window.iframe_document_window(parent, generation)?;
            return window.with_iframe_document(generation, |frame| run(&frame.doc, None));
        }
        Some(run(parent, self.element()))
    }

    pub(super) fn with_target<R>(self, window: &Window, parent: &mut Document,
        renderer: Option<&mut Renderer>,
        run: impl FnOnce(&mut Document, Option<&mut Renderer>, Option<u32>) -> R,
    ) -> Option<R> {
        if let Self::Frame(generation) = self {
            window.iframe_document_window(parent, generation)?;
            return window.with_iframe_document(generation, |frame| {
                run(&mut frame.doc, Some(&mut frame.renderer), None)
            });
        }
        Some(run(parent, renderer, self.element()))
    }

    pub(super) fn clear_retired_frame(self, window: &Window, id: u32) {
        if let Self::Frame(generation) = self {
            window.with_iframe_document(generation, |frame| {
                skip(&mut frame.doc, None, id, "AbortError");
            });
        }
    }
}

pub(super) fn active_mut(
    document: &mut Document, owner: Option<u32>, id: u32,
) -> Option<&mut ViewTransitionState> {
    match owner {
        Some(owner) => document.active_scoped_view_transition_mut(owner, id),
        None => document.view_transition.as_deref_mut().filter(|state| state.id == id),
    }
}

pub(super) fn active(document: &Document, owner: Option<u32>) -> Option<&ViewTransitionState> {
    match owner {
        Some(owner) => document.active_element_view_transition(owner),
        None => document.active_view_transition(),
    }
}

pub(super) fn skip(
    document: &mut Document,
    owner: Option<u32>,
    id: u32,
    reason: &'static str,
) -> Option<VtEnd> {
    if active(document, owner)?.id != id {
        return None;
    }
    match owner {
        Some(owner) => document.skip_element_view_transition(owner, id, reason),
        None => document.skip_view_transition(reason),
    }
}

fn animation_end_delay(
    document: &Document,
    owner: Option<u32>,
    id: u32,
    now: Instant,
) -> Option<u64> {
    let targets = owner.and_then(|owner| document.scoped_view_transition_targets(owner, id));
    document
        .active_animations
        .iter()
        .chain(&document.finished_animations)
        .filter(|state| {
            let target_matches = match owner {
                None => is_document_view_transition_pseudo(state.element_id),
                Some(_) => targets.is_some_and(|targets| targets.contains(state.element_id)),
            };
            target_matches
                && !state.is_idle()
                && state.paused_at.is_none()
                && !state.animation.play_state_paused
        })
        .filter_map(|state| {
            let rate = f64::from(state.playback_rate);
            let end = if rate < 0.0 {
                0.0
            } else {
                (f64::from(state.animation.delay_ms)
                    + f64::from(state.animation.duration_ms.max(0.0))
                        * f64::from(state.animation.iteration_count.max(0.0)))
                .max(0.0)
            };
            let left = (end - state.current_time(now)) / rate;
            (left.is_finite() && left > 0.0).then(|| left.ceil().max(1.0) as u64)
        })
        .min()
}

pub(super) struct NavigationActivation {
    pub(super) from: Option<String>,
    pub(super) destination: String,
    pub(super) navigation_type: &'static str,
}

impl NavigationActivation {
    fn script_payload(&self, context: &Context) -> Value {
        context.create_array(vec![
            self.from.as_ref().map_or(Value::Null, |url| Value::String(url.clone().into())),
            Value::String(self.destination.clone().into()),
            Value::String(self.navigation_type.into()),
        ])
    }
}

impl DocumentRuntime<'_> {
    pub(super) fn install_navigation_activation(&mut self, activation: &NavigationActivation) -> Result<(), String> {
        self.state.task.set("navigation activation");
        let handler = self.state.advance_lifecycle.clone();
        let result = self.enter(|context| {
            context.call(&handler, vec![Value::String("navigation-activation".into()), activation.script_payload(context)])
        });
        self.report(result, "navigation activation")
    }

    pub(super) fn outbound_navigation(
        &mut self, eligible: bool, activation: Option<&NavigationActivation>,
    ) -> Result<Option<ViewTransitionParams>, String> {
        flush_style(self.document, self.renderer.as_deref_mut());
        let outbound = eligible.then(|| self.document.start_outbound_view_transition(false)).flatten();
        let event_transition = if let Some((id, types, skipped)) = outbound {
            if let Some(end) = skipped { self.end_view_transition(end)?; }
            self.state.tasks.view_transitions.insert(id, Owner::Document);
            Some((id, types))
        } else {
            None
        };
        let expected_id = event_transition.as_ref().map(|(id, _)| *id);
        self.navigation_transition_event("pageswap", event_transition, activation)?;
        if !self.document.active_view_transition().is_some_and(|state| Some(state.id) == expected_id) {
            return Ok(None);
        }
        if let Some(renderer) = self.renderer.as_deref_mut()
            && let Some(end) = renderer.capture_view_transition_old(self.document)
        {
            self.end_view_transition(end)?;
        }
        Ok(self.document.take_outbound_view_transition_params())
    }

    pub(super) fn inbound_navigation(
        &mut self, params: Option<ViewTransitionParams>,
    ) -> Result<(), String> {
        flush_style(self.document, self.renderer.as_deref_mut());
        let inbound = params.and_then(|params| self.document.start_inbound_view_transition(params));
        if let Some((id, _)) = &inbound {
            self.state.tasks.view_transitions.insert(*id, Owner::Document);
        }
        self.navigation_transition_event("pagereveal", inbound, None)
    }

    fn navigation_transition_event(
        &mut self, phase: &'static str, transition: Option<(u32, Vec<String>)>, activation: Option<&NavigationActivation>,
    ) -> Result<(), String> {
        self.state.task.set(phase);
        let handler = self.state.advance_lifecycle.clone();
        let result = self.enter(|context| {
            let transition = transition.map_or(Value::Null, |(id, types)| {
                let types = context.create_array(types.into_iter().map(|value| Value::String(value.into())).collect());
                context.create_array(vec![Value::Number(f64::from(id)), types])
            });
            let activation = activation.map_or(Value::Null, |activation| activation.script_payload(context));
            let payload = context.create_array(vec![transition, activation]);
            context.call(&handler, vec![Value::String(phase.into()), payload])
        });
        self.report(result, phase)?;
        self.checkpoint()
    }

    pub(super) fn next_view_transition_render(&self) -> Option<u64> {
        let time = self.state.tasks.time;
        let next_frame = time.saturating_add(16 - time % 16);
        let now = self.now();
        self.state.tasks.view_transitions.iter().filter_map(|(&id, &owner)| {
            owner.read(&self.state.window, self.document, |document, element| {
                let Some(state) = active(document, element).filter(|state| state.id == id) else {
                    return matches!(owner, Owner::Frame(_)).then_some(next_frame);
                };
                match state.phase {
                    VtPhase::PendingCapture => return Some(next_frame),
                    VtPhase::Animating => {},
                    _ => return None,
                }
                let has_animation = match element {
                    None => crate::css::view_transition::has_running_or_paused_animation(document, now),
                    Some(element) => crate::css::view_transition::has_running_or_paused_scoped_animation(
                        document, element, id, now,
                    ),
                };
                if !has_animation && state.lifetime_holds == 0 {
                    return Some(next_frame);
                }
                animation_end_delay(document, element, id, now)
                    .map(|delay| time.saturating_add(delay))
            }).unwrap_or(Some(next_frame))
        }).min()
    }

    pub(super) fn render_view_transitions(&mut self) -> Result<(), String> {
        let transitions: Vec<_> = self.state.tasks.view_transitions.iter()
            .map(|(&id, &owner)| (id, owner)).collect();
        for (id, owner) in transitions {
            if !self.state.tasks.view_transitions.contains_key(&id) { continue; }
            let window = &self.state.window;
            let step = owner.with_target(window, self.document, self.renderer.as_deref_mut(),
                |document, mut renderer, element| {
                    let phase = active(document, element).filter(|state| state.id == id)?.phase;
                    let end = match phase {
                        VtPhase::PendingCapture => {
                            if matches!(owner, Owner::Document) && let Some(renderer) = renderer.as_deref_mut() {
                                window.publish_child_frames_for_capture(document, renderer);
                            }
                            match (renderer, element) {
                                (Some(renderer), Some(element)) => renderer.capture_element_view_transition_old(document, element, id),
                                (Some(renderer), None) => renderer.capture_view_transition_old(document),
                                (None, _) => skip(document, element, id, "InvalidStateError"),
                            }
                        },
                        VtPhase::Animating => {
                            flush_style(document, renderer.as_deref_mut());
                            match element {
                                None => document.view_transition_frame(),
                                Some(element) => document.element_view_transition_frame(element, id),
                            }
                        }
                        _ => None,
                    };
                    Some((phase, end))
                });
            let Some((phase, end)) = step.flatten() else {
                owner.clear_retired_frame(&self.state.window, id);
                self.end_view_transition(VtEnd::Skipped(id, "AbortError"))?;
                continue;
            };
            if let Some(end) = end {
                self.end_view_transition(end)?;
            } else if phase == VtPhase::PendingCapture {
                if matches!(owner, Owner::Document) && self.document.rendering_suppressed_for_view_transition() {
                    self.state.tasks.park_animation_frames();
                }
                self.view_transition_signal("view-transition-update", id, None)?;
            }
        }
        Ok(())
    }

    pub(super) fn end_view_transition(&mut self, end: VtEnd) -> Result<(), String> {
        let (id, reason) = match end {
            VtEnd::Finished(id) => (id, None),
            VtEnd::Skipped(id, reason) => (id, Some(reason)),
        };
        self.state.tasks.view_transitions.remove(&id);
        self.view_transition_signal("view-transition-end", id, reason)
    }

    fn view_transition_signal(
        &mut self,
        phase: &'static str,
        id: u32,
        reason: Option<&'static str>,
    ) -> Result<(), String> {
        self.state.task.set(phase);
        let handler = self.state.advance_lifecycle.clone();
        let result = self.enter(|context| {
            let payload = context.create_array(vec![
                Value::Number(f64::from(id)),
                reason.map_or(Value::Null, |name| Value::String(name.into())),
            ]);
            context.call(&handler, vec![Value::String(phase.into()), payload])
        });
        self.report(result, phase)?;
        self.checkpoint()
    }
}
