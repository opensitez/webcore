//! Transitions of custom properties (css-transitions-2 §2,
//! css-properties-values-api-1 §2.5), row 19535. Chrome reference:
//! `agent-tools/cv5/chrome/tall.html`.
use crate::frame::inset_animation_work_tests::Clock;
use crate::layout::LayoutEngine;
use crate::types::Document;
use std::time::{Duration, Instant};

struct Run { doc: Document, engine: LayoutEngine, clock: Clock, start: Instant }

impl Run {
    fn new(html: &str) -> Self {
        let start = Instant::now();
        let clock = Clock::at(start);
        let mut doc = crate::html::parse_html(html);
        let mut engine = LayoutEngine::new();
        engine.layout(&mut doc, 400.0);
        doc.sync_transitions(start);
        Run { doc, engine, clock, start }
    }
    fn id(&self, id: &str) -> u32 { self.doc.get_element_by_id(id).unwrap() }
    /// A style change at +10ms, then the frame at `ms`.
    fn change(&mut self, id: &str, class: &str) {
        let node = self.id(id);
        self.doc.set_attribute(node, "class", class);
        let at = self.start + Duration::from_millis(10);
        self.clock.set(at);
        self.engine.layout(&mut self.doc, 400.0);
        self.doc.sync_transitions(at);
    }
    fn frame(&mut self, ms: u64) {
        let at = self.start + Duration::from_millis(10 + ms);
        self.doc.tick_animations(at);
        self.clock.set(at);
        self.engine.layout(&mut self.doc, 400.0);
        self.doc.sync_transitions(at);
    }
    fn running(&self, id: &str, property: &str) -> bool {
        self.doc.transition_states.get(&self.id(id))
            .is_some_and(|states| states.iter().any(|state| state.property == property))
    }
    fn read(&self, id: &str, property: &str) -> String {
        self.doc.computed_style_property_current(self.id(id), property).trim().to_string()
    }
}

#[test]
fn unregistered_custom_properties_transition_discretely_under_allow_discrete() {
    let mut run = Run::new(r#"<style>
        #d { --u: 10px; width: var(--u); transition: --u 1000ms linear allow-discrete; }
        #d.go { --u: 90px; }
        #n { --u: 10px; width: var(--u); transition: --u 1000ms linear; }
        #n.go { --u: 90px; }
    </style><div id=d><span id=k style="display:block; width: var(--u)"></span></div><div id=n></div>"#);
    run.change("d", "go");
    run.change("n", "go");
    assert!(run.running("d", "--u"), "allow-discrete starts the transition");
    assert!(!run.running("n", "--u"), "an unregistered property is discrete: no transition without allow-discrete");
    run.frame(250);
    assert_eq!(run.read("d", "--u"), "10px");
    assert_eq!(run.read("d", "width"), "10px", "a var() user substitutes the sample");
    assert_eq!(run.read("k", "width"), "10px", "a descendant inherits the sample");
    assert_eq!(run.read("n", "width"), "90px");
    run.frame(750);
    assert_eq!(run.read("d", "--u"), "90px");
    assert_eq!(run.read("d", "width"), "90px");
    assert!(run.running("d", "--u"), "its own sample is not a new after-change value");
    run.frame(1500);
    assert!(!run.running("d", "--u"));
    assert_eq!(run.read("k", "width"), "90px");
}

#[test]
fn registered_custom_properties_interpolate_by_their_syntax() {
    let mut run = Run::new(r#"<style>
        @property --r { syntax: "<length>"; inherits: true; initial-value: 0px; }
        @property --s { syntax: "*"; inherits: false; }
        #d { --r: 0px; --s: 0px; transition: --r 1000ms linear, --s 1000ms linear; }
        #d.go { --r: 100px; --s: 100px; }
    </style><div id=d><span id=k style="display:block; width: var(--r)"></span></div>"#);
    run.change("d", "go");
    assert!(run.running("d", "--r"));
    assert!(!run.running("d", "--s"), "the universal syntax is discrete");
    run.frame(500);
    assert_eq!(run.read("d", "--r"), "50px");
    assert_eq!(run.read("k", "width"), "50px");
    run.frame(750);
    assert_eq!(run.read("k", "width"), "75px");
}

/// Chrome leaves registered and unregistered custom properties out of
/// `transition: all` (csswg-drafts#8456 is open).
#[test]
fn transition_all_leaves_custom_properties_out() {
    let mut run = Run::new(r#"<style>
        @property --r { syntax: "<length>"; inherits: false; initial-value: 0px; }
        #a { --r: 0px; --u: 0px; transition: all 1000ms linear allow-discrete; }
        #a.go { --r: 100px; --u: 100px; }
    </style><div id=a></div>"#);
    run.change("a", "go");
    assert!(!run.running("a", "--r"));
    assert!(!run.running("a", "--u"));
    assert_eq!(run.read("a", "--r"), "100px");
}

#[test]
fn registered_interpolation_follows_the_component_type() {
    let doc = crate::html::parse_html(r#"<style>
        @property --c { syntax: "<color>"; inherits: false; initial-value: black; }
        @property --i { syntax: "<integer>"; inherits: false; initial-value: 0; }
        @property --l { syntax: "<length>+"; inherits: false; initial-value: 0px; }
        @property --p { syntax: "<length-percentage>"; inherits: false; initial-value: 0px; }
        @property --t { syntax: "<custom-ident>"; inherits: false; initial-value: a; }
    </style>"#);
    let mut doc = doc;
    LayoutEngine::new().layout(&mut doc, 400.0);
    let get = |name: &str| doc.stylesheet.registered_properties.get(name).unwrap_or_else(|| panic!("{name}"));
    assert_eq!(get("--c").interpolate("rgba(0, 0, 0, 1)", "rgba(200, 100, 0, 1)", 0.5).as_deref(),
        Some("rgba(100, 50, 0, 1)"));
    assert_eq!(get("--i").interpolate("0", "3", 0.5).as_deref(), Some("2"), "halves round up");
    assert_eq!(get("--l").interpolate("0px 10px", "10px 30px", 0.5).as_deref(), Some("5px 20px"));
    assert_eq!(get("--l").interpolate("0px", "10px 30px", 0.5), None, "lists of different lengths are discrete");
    assert_eq!(get("--p").interpolate("10px", "50%", 0.5).as_deref(), Some("calc(25% + 5px)"));
    assert_eq!(get("--t").interpolate("a", "b", 0.5), None);
}

/// css-transitions-2 §2: the guaranteed-invalid value is a discrete
/// endpoint (WPT css-transitions `unregistered-custom-property-transition`).
#[test]
fn unset_custom_properties_transition_to_and_from_a_value() {
    let mut run = Run::new(r#"<style>
        #d { width: var(--x, 40px); transition: --x 1000ms linear allow-discrete; }
        #d.go { --x: 90px; }
        #e { --x: 10px; width: var(--x, 40px); transition: --x 1000ms linear allow-discrete; }
        #e.go { --x: initial; }
    </style><div id=d></div><div id=e></div>"#);
    run.change("d", "go");
    run.change("e", "go");
    assert!(run.running("d", "--x"), "unset to a value");
    assert!(run.running("e", "--x"), "a value to unset");
    run.frame(250);
    assert_eq!(run.read("d", "width"), "40px", "still unset: the fallback");
    assert_eq!(run.read("e", "width"), "10px");
    run.frame(750);
    assert_eq!(run.read("d", "width"), "90px");
    assert_eq!(run.read("e", "width"), "40px");
}

/// `Document::custom_property_cascaded` holds an element only while it has
/// samples: it empties once the transition ends and when the element leaves.
#[test]
fn cascaded_samples_are_dropped_when_transitions_end_or_elements_leave() {
    let mut run = Run::new(r#"<style>
        div { --u: 10px; width: var(--u); transition: --u 1000ms linear allow-discrete; }
        div.go { --u: 90px; }
    </style><div id=d></div><div id=r></div>"#);
    run.change("d", "go");
    run.change("r", "go");
    run.frame(250);
    let (d, r) = (run.id("d"), run.id("r"));
    assert!(run.doc.custom_property_cascaded.contains_key(&d));
    assert!(run.doc.custom_property_cascaded.contains_key(&r));
    run.doc.remove_child(r);
    run.frame(300);
    run.frame(350);
    assert!(!run.doc.custom_property_cascaded.contains_key(&r), "a removed element leaves the map");
    run.frame(1500);
    run.frame(1600);
    assert_eq!(run.read("d", "width"), "90px");
    assert!(run.doc.custom_property_cascaded.is_empty(), "nothing once the transition ended");
    assert!(run.doc.custom_property_samples.is_empty());
    assert!(run.doc.custom_property_bases.is_empty());
}
