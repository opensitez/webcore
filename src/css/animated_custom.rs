//! Sampled custom properties as a cascade input (css-animations-1 §3,
//! css-transitions-1 §3, css-properties-values-api-1 §2.5).
//!
//! Animations and transitions of ordinary properties are applied after the
//! cascade (`inherit::apply_animation_overrides_scoped`). A custom property
//! cannot be: `var()` users on the element and its descendants were already
//! substituted. So the document hands its custom-property samples to the
//! cascade for one style flush (`enter`), the cascade gives a sampled element
//! the animation/transition-origin value before substitution
//! (`cascade::inject_animated_custom_properties`), and records each sampled
//! name's un-animated value. That base value is the transition's
//! after-change value (`Document::custom_property_bases`), so a running
//! transition never sees its own sample as a new target.
//!
//! Outside a flush with samples, `for_element` is one thread-local flag read.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

/// One sampled custom property of one element.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AnimatedCustomValue {
    pub name: String,
    /// `None` is the guaranteed-invalid value (the property is unset).
    pub value: Option<String>,
    /// The sample came from an `attr()`-tainted endpoint (css-values-5 §7.7).
    pub tainted: bool,
    /// From a transition, which outranks `!important`; a CSS animation does not
    /// (css-cascade-5 §6.1).
    pub transition: bool,
}

/// Every element's samples, by node id.
pub(crate) type AnimatedCustomSamples = Arc<HashMap<u32, Arc<[AnimatedCustomValue]>>>;

/// An un-animated custom value: the value (`None` = unset) and its taint.
pub(crate) type CustomBase = (Option<String>, bool);

/// Base values the cascade recorded, by node id and property name.
pub(crate) type CustomBases = HashMap<u32, Vec<(String, CustomBase)>>;

struct Scope {
    samples: AnimatedCustomSamples,
    bases: CustomBases,
}

thread_local! {
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static SCOPE: RefCell<Option<Scope>> = const { RefCell::new(None) };
}

/// The samples of one style flush. Dropping it ends the scope; `finish`
/// returns the base values recorded for the elements the flush restyled.
pub(crate) struct AnimatedCustomScope { previous: Option<Scope>, previous_active: bool, finished: bool }

impl AnimatedCustomScope {
    pub(crate) fn finish(mut self) -> CustomBases {
        self.finished = true;
        let scope = SCOPE.with(|scope| std::mem::replace(&mut *scope.borrow_mut(), self.previous.take()));
        ACTIVE.with(|active| active.set(self.previous_active));
        scope.map(|scope| scope.bases).unwrap_or_default()
    }
}

impl Drop for AnimatedCustomScope {
    fn drop(&mut self) {
        if self.finished { return; }
        SCOPE.with(|scope| *scope.borrow_mut() = self.previous.take());
        ACTIVE.with(|active| active.set(self.previous_active));
    }
}

/// Start a flush with `samples`; `None` (no scope, nothing to read) when
/// there are none.
pub(crate) fn enter(samples: &AnimatedCustomSamples) -> Option<AnimatedCustomScope> {
    if samples.is_empty() { return None; }
    let previous = SCOPE.with(|scope| scope.borrow_mut().replace(Scope {
        samples: samples.clone(), bases: HashMap::new(),
    }));
    let previous_active = ACTIVE.with(|active| active.replace(true));
    Some(AnimatedCustomScope { previous, previous_active, finished: false })
}

/// The samples of `node_id` in the current flush (an empty list for an
/// element whose samples just ended). Marks `node_id` as restyled.
pub(crate) fn for_element(node_id: u32) -> Option<Arc<[AnimatedCustomValue]>> {
    if !ACTIVE.with(Cell::get) { return None; }
    SCOPE.with(|scope| {
        let mut scope = scope.borrow_mut();
        let scope = scope.as_mut()?;
        let samples = scope.samples.get(&node_id)?.clone();
        scope.bases.entry(node_id).or_default();
        Some(samples)
    })
}

/// Whether `node_id` has samples in the current flush (its style is its own,
/// never shared with a sibling).
pub(crate) fn is_animated(node_id: u32) -> bool {
    ACTIVE.with(Cell::get)
        && SCOPE.with(|scope| scope.borrow().as_ref().is_some_and(|scope| scope.samples.contains_key(&node_id)))
}

/// Record the value `name` has on `node_id` without its sample.
pub(crate) fn record_base(node_id: u32, name: &str, base: CustomBase) {
    SCOPE.with(|scope| {
        let mut scope = scope.borrow_mut();
        let Some(scope) = scope.as_mut() else { return; };
        let entry = scope.bases.entry(node_id).or_default();
        match entry.iter_mut().find(|(existing, _)| existing == name) {
            Some((_, value)) => *value = base,
            None => entry.push((name.to_string(), base)),
        }
    });
}
