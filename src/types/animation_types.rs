//! CSS animation and transition types.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

// ─── CSS Animation / Transition types ─────────────────────────────────────────

/// A single keyframe stop inside a `@keyframes` block.
#[derive(Clone, Debug)]
pub struct KeyframeStop {
    /// Progress point in the animation (0.0 = `from` / `0%`, 1.0 = `to` / `100%`).
    pub offset: f32,
    /// CSS property/value pairs declared at this stop.
    pub properties: Vec<(String, String)>,
    /// Easing for intervals starting at this stop; omission uses the animation's easing.
    pub timing_fn: Option<EasingFn>,
    /// A keyframe's own `animation-composition`; omission uses the animation's.
    /// Synthesized neutral endpoints replace with the underlying value.
    pub composition: Option<AnimationComposition>,
}

/// A canonical linear easing point with its specified-value serialization state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinearEasingPoint {
    pub input: f32,
    pub output: f32,
    pub input_specified: bool,
}

/// CSS easing function (timing function).
#[derive(Clone, Debug, PartialEq)]
pub enum EasingFn {
    Linear,
    Ease,
    EaseIn,
    EaseOut,
    EaseInOut,
    CubicBezier(f32, f32, f32, f32),
    StepStart,
    StepEnd,
    Steps(u32, StepPosition),
    /// `linear()` — css-easing-2 §2.1. A piecewise-linear curve given as
    /// Control points already normalized by input, preserving omitted positions.
    LinearPoints(Vec<LinearEasingPoint>),
}

/// The step position of a `steps()` easing — css-easing-2 §2.3.
///
/// ⛔ FOUR values, not a boolean. `jump-none` and `jump-both` change the number
/// of JUMPS as well as where they land (`steps-1` and `steps+1` respectively),
/// so neither can be expressed as "is it jump-start". A `jump-none` sprite
/// animation must reach its last frame; folded onto jump-end it never does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StepPosition {
    JumpStart,
    JumpEnd,
    JumpNone,
    JumpBoth,
}
impl Default for EasingFn {
    fn default() -> Self {
        Self::Ease
    }
}

/// CSS `animation-direction` values.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum AnimDirection {
    #[default]
    Normal,
    Reverse,
    Alternate,
    AlternateReverse,
}

/// CSS `animation-fill-mode` values.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum FillMode {
    #[default]
    None,
    Forwards,
    Backwards,
    Both,
}

/// CSS `animation-composition` values.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum AnimationComposition {
    #[default]
    Replace,
    Add,
    Accumulate,
}

/// A fully parsed CSS `animation` shorthand or sub-property group.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedAnimation {
    pub name: String,
    pub duration_ms: f32,
    pub delay_ms: f32,
    pub timing_fn: EasingFn,
    /// `f32::INFINITY` for `animation-iteration-count: infinite`.
    pub iteration_count: f32,
    pub direction: AnimDirection,
    pub fill_mode: FillMode,
    pub play_state_paused: bool,
    pub composition: AnimationComposition,
    /// From `animation-timeline`, matched by list index when animations sync.
    pub timeline: AnimationTimeline,
    /// From `animation-range-start`/`-end`, matched by list index.
    pub range: (TimelineRangeEdge, TimelineRangeEdge),
    /// The tree scope of the `animation-name` declaration (css-scoping-1
    /// §3.5; 0 = the document), set on the running copy when animations
    /// sync. Styles keep it in `RareStyle::tree_scopes`.
    pub(crate) name_scope: u32,
}

impl Default for ParsedAnimation {
    fn default() -> Self {
        Self {
            name: String::new(), duration_ms: 0.0, delay_ms: 0.0,
            timing_fn: EasingFn::Ease, iteration_count: 1.0,
            direction: AnimDirection::Normal, fill_mode: FillMode::None,
            play_state_paused: false, composition: AnimationComposition::Replace,
            timeline: AnimationTimeline::Document,
            range: Default::default(),
            name_scope: 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum AnimationLonghand {
    Name, Duration, Delay, TimingFunction, IterationCount, Direction,
    FillMode, PlayState, Composition,
}

impl AnimationLonghand {
    const COUNT: usize = Self::Composition as usize + 1;
    const ALL: [Self; Self::COUNT] = [Self::Name, Self::Duration, Self::Delay,
        Self::TimingFunction, Self::IterationCount, Self::Direction,
        Self::FillMode, Self::PlayState, Self::Composition];

    fn copy(self, target: &mut ParsedAnimation, source: &ParsedAnimation) {
        match self {
            Self::Name => target.name = source.name.clone(),
            Self::Duration => target.duration_ms = source.duration_ms,
            Self::Delay => target.delay_ms = source.delay_ms,
            Self::TimingFunction => target.timing_fn = source.timing_fn.clone(),
            Self::IterationCount => target.iteration_count = source.iteration_count,
            Self::Direction => target.direction = source.direction.clone(),
            Self::FillMode => target.fill_mode = source.fill_mode.clone(),
            Self::PlayState => target.play_state_paused = source.play_state_paused,
            Self::Composition => target.composition = source.composition.clone(),
        }
    }
}

/// Independent computed lists, before repetition/truncation to animation-name.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationLonghands {
    values: Vec<ParsedAnimation>,
    lengths: [usize; AnimationLonghand::COUNT],
}

impl AnimationLonghands {
    pub(crate) fn from_animations(animations: &[ParsedAnimation]) -> Self {
        let values = if animations.is_empty() {
            vec![ParsedAnimation::default()]
        } else {
            animations.to_vec()
        };
        Self { lengths: [values.len(); AnimationLonghand::COUNT], values }
    }

    pub(crate) fn values(&self, field: AnimationLonghand) -> &[ParsedAnimation] {
        &self.values[..self.lengths[field as usize]]
    }

    pub(crate) fn set(&mut self, field: AnimationLonghand, values: &[ParsedAnimation]) {
        assert!(!values.is_empty());
        self.values.resize_with(self.values.len().max(values.len()), ParsedAnimation::default);
        for (target, source) in self.values.iter_mut().zip(values) {
            field.copy(target, source);
        }
        self.lengths[field as usize] = values.len();
    }

    pub(crate) fn animations(&self) -> Vec<ParsedAnimation> {
        use AnimationLonghand::*;
        (0..self.lengths[Name as usize]).map(|index| {
            let mut animation = ParsedAnimation::default();
            for field in AnimationLonghand::ALL {
                field.copy(&mut animation, &self.values[index % self.lengths[field as usize]]);
            }
            animation
        }).collect()
    }
}

/// A fully parsed CSS `transition` shorthand or sub-property group.
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedTransition {
    pub property: String,
    pub duration_ms: f32,
    pub delay_ms: f32,
    pub timing_fn: EasingFn,
    pub allow_discrete: bool,
}

impl Default for ParsedTransition {
    fn default() -> Self {
        Self { property: "all".into(), duration_ms: 0.0, delay_ms: 0.0,
            timing_fn: EasingFn::Ease, allow_discrete: false }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum TransitionLonghand {
    Property, Duration, Delay, TimingFunction, Behavior,
}

impl TransitionLonghand {
    const COUNT: usize = Self::Behavior as usize + 1;
    const ALL: [Self; Self::COUNT] = [Self::Property, Self::Duration,
        Self::Delay, Self::TimingFunction, Self::Behavior];

    fn copy(self, target: &mut ParsedTransition, source: &ParsedTransition) {
        match self {
            Self::Property => target.property = source.property.clone(),
            Self::Duration => target.duration_ms = source.duration_ms,
            Self::Delay => target.delay_ms = source.delay_ms,
            Self::TimingFunction => target.timing_fn = source.timing_fn.clone(),
            Self::Behavior => target.allow_discrete = source.allow_discrete,
        }
    }
}

/// Computed transition lists, before matching to transition-property for use.
#[derive(Clone, Debug, PartialEq)]
pub struct TransitionLonghands {
    values: Vec<ParsedTransition>,
    lengths: [usize; TransitionLonghand::COUNT],
}

impl TransitionLonghands {
    pub(crate) fn from_transitions(transitions: &[ParsedTransition]) -> Self {
        let values = if transitions.is_empty() {
            vec![ParsedTransition::default()]
        } else { transitions.to_vec() };
        Self { lengths: [values.len(); TransitionLonghand::COUNT], values }
    }

    pub(crate) fn values(&self, field: TransitionLonghand) -> &[ParsedTransition] {
        &self.values[..self.lengths[field as usize]]
    }

    pub(crate) fn set(&mut self, field: TransitionLonghand, values: &[ParsedTransition]) {
        assert!(!values.is_empty());
        self.values.resize_with(self.values.len().max(values.len()), ParsedTransition::default);
        for (target, source) in self.values.iter_mut().zip(values) {
            field.copy(target, source);
        }
        self.lengths[field as usize] = values.len();
    }

    pub(crate) fn transitions(&self) -> Vec<ParsedTransition> {
        if self.values[0].property == "none" { return Vec::new(); }
        (0..self.lengths[TransitionLonghand::Property as usize]).map(|index| {
            let mut transition = ParsedTransition::default();
            for field in TransitionLonghand::ALL {
                field.copy(&mut transition, &self.values[index % self.lengths[field as usize]]);
            }
            transition
        }).collect()
    }
}

/// The phase observed at the previous animation sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnimationPhase {
    Idle,
    Before,
    Active,
    After,
}

/// Script can replace or remove a running animation's associated effect.
#[derive(Clone, Debug, Default)]
pub(crate) enum EffectOverride {
    #[default]
    Authored,
    Detached,
    Keyframes(std::sync::Arc<Vec<KeyframeStop>>),
}

/// Playback identity and the last sampled event phase of a CSS animation.
#[derive(Clone, Debug)]
pub struct AnimState {
    /// The WebCore raw pointer, stored as `usize` for Hash/Eq.
    pub element_id: u32,
    pub animation: ParsedAnimation,
    pub start_time: std::time::Instant,
    pub paused_at: Option<std::time::Instant>,
    pub start_event_fired: bool,
    pub last_iteration_event: u32,
    pub(crate) list_order: usize,
    pub(crate) end_event_fired: bool,
    pub(crate) phase: AnimationPhase,
    /// Set by `Animation.pause()` (`Some(true)`) or `play()` (`Some(false)`):
    /// css-animations-2 §4.4, once script controls the play state,
    /// `animation-play-state` no longer changes it.
    pub(crate) script_play_state: Option<bool>,
    /// Created by `element.animate()` (Web Animations 1 §6.4), not by
    /// `animation-name`: style changes neither restart nor cancel it, it
    /// sorts after CSS animations, and it fires no CSS animation events.
    pub(crate) web_animation: bool,
    /// A persisted scripted effect can outlive its current transition pseudo.
    pub(crate) persist_view_transition_target: bool,
    /// Script set this effect's duration with `updateTiming()`. Future
    /// CSS animation-duration changes no longer control that field.
    pub(crate) script_timing: bool,
    pub(crate) effect_override: EffectOverride,
    /// The animation's playback rate (Web Animations 1 §4.4.15); 1 unless
    /// script set `playbackRate`, `updatePlaybackRate()` or `reverse()`.
    pub(crate) playback_rate: f32,
}

impl AnimState {
    pub(crate) fn is_idle(&self) -> bool { self.phase == AnimationPhase::Idle }

    pub(crate) fn release_transition_target(&mut self) -> bool {
        if !self.persist_view_transition_target { return false; }
        self.element_id = crate::dom::arena::NodeId::NONE.0;
        true
    }

    pub(crate) fn has_effect(&self) -> bool {
        !matches!(self.effect_override, EffectOverride::Detached)
    }

    pub(crate) fn has_effect_override(&self) -> bool {
        !matches!(self.effect_override, EffectOverride::Authored)
    }

    pub(crate) fn script_effect_easing(&self) -> bool {
        self.web_animation || matches!(self.effect_override, EffectOverride::Keyframes(_))
    }

    pub(crate) fn effect_keyframes<'a>(&'a self, keyframes: &crate::css::tree_scope::Keyframes<'a>)
        -> Option<&'a std::sync::Arc<Vec<KeyframeStop>>>
    {
        match &self.effect_override {
            EffectOverride::Authored => keyframes.get(self.animation.name_scope, &self.animation.name),
            EffectOverride::Detached => None,
            EffectOverride::Keyframes(stops) => Some(stops),
        }
    }

    pub(crate) fn replace_effect(&mut self, replacement: Option<(ParsedAnimation, std::sync::Arc<Vec<KeyframeStop>>)>) {
        let (mut animation, selection) = match replacement {
            Some((animation, stops)) => (animation, EffectOverride::Keyframes(stops)),
            None => (ParsedAnimation::default(), EffectOverride::Detached),
        };
        animation.name = std::mem::take(&mut self.animation.name);
        animation.name_scope = self.animation.name_scope;
        animation.timeline = self.animation.timeline.clone();
        animation.range = self.animation.range.clone();
        animation.play_state_paused = self.animation.play_state_paused;
        self.animation = animation;
        self.effect_override = selection;
        self.script_timing = false;
    }

    /// The current time in ms of a time-based animation (Web Animations 1
    /// §4.4.4): (timeline time − start time) × playback rate, signed. While
    /// `paused_at` is set the time is held there (the hold time): a paused
    /// animation, a zero rate (§4.4.15), and a reversed animation that
    /// finished at zero ([`Self::update_finished_state`]).
    pub(crate) fn current_time_ms(&self, now: std::time::Instant) -> f32 {
        self.current_time(now) as f32
    }

    /// [`Self::current_time_ms`] at full precision.
    pub(crate) fn current_time(&self, now: std::time::Instant) -> f64 {
        let rate = f64::from(self.playback_rate);
        let at = self.paused_at.unwrap_or(now);
        let since = match at.checked_duration_since(self.start_time) {
            Some(d) => d.as_secs_f64() * 1000.0,
            None => -(self.start_time.duration_since(at).as_secs_f64() * 1000.0),
        };
        if rate == 0.0 { since } else { since * rate }
    }

    /// "Update an animation's finished state" (Web Animations 1 §4.4.13)
    /// for a reversed, unpaused, time-based animation without a seek: once
    /// its current time reaches zero it holds there (hold time = min(previous
    /// current time, 0) = 0). Forward playback past the end is not held (the
    /// effect samples the same after its end, so the engine has no need).
    pub(crate) fn update_finished_state(&mut self, now: std::time::Instant) {
        if self.backwards() && self.paused_at.is_none() && !self.animation.play_state_paused
            && self.current_time(now) <= 0.0
        {
            self.paused_at = Some(now);
            self.start_time = now;
        }
    }

    /// Plays backwards (Web Animations 1 §4.4.15 "animation direction").
    pub(crate) fn backwards(&self) -> bool {
        self.playback_rate < 0.0
    }
}

/// Runtime state for one active CSS transition on one property of one element.
#[derive(Clone, Debug)]
pub struct TransitionState {
    pub property: String,
    pub from_value: String,
    pub to_value: String,
    pub reversing_adjusted_start_value: String,
    pub reversing_shortening_factor: f32,
    pub start_time: std::time::Instant,
    pub duration_ms: f32,
    pub delay_ms: f32,
    pub timing_fn: EasingFn,
    pub allow_discrete: bool,
    pub start_event_fired: bool,
    /// The used size a sizing keyword `to_value` interpolates toward under
    /// `interpolate-size: allow-keywords` (css-values-5 §6.1), e.g. `50px`
    /// for `to_value: "auto"`; `None` samples `to_value` itself.
    pub sampled_to_value: Option<String>,
    /// A custom property's transition (`property` starts with `--`): its
    /// registration and endpoint taint. `None` for every other property.
    pub custom: Option<std::sync::Arc<CustomTransition>>,
}

/// What a custom-property transition samples by (css-properties-values-api-1
/// §2.5): an unregistered or universal-syntax property is discrete, a
/// registered one interpolates by its syntax. Each endpoint's
/// `attr()` taint (css-values-5 §7.7) carries to the samples taken from it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CustomTransition {
    pub registration: Option<crate::css::PropertyRegistration>,
    /// The endpoints; `None` is the guaranteed-invalid value (unset), which
    /// `from_value`/`to_value` show as an empty string.
    pub from: Option<String>,
    pub to: Option<String>,
    pub from_tainted: bool,
    pub to_tainted: bool,
}
