//! `@starting-style` (css-transitions-2 §4): the before-change style of an
//! element's first style update after insertion or after not being rendered
//! is its starting style, the after-change style with the matching
//! `@starting-style` rules cascaded in. WPT `css-transitions/starting-style-*`
//! (testharness, so their checks are unit tests here).

use crate::frame::inset_animation_work_tests::Clock;
use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::types::{Document, TransitionState};
use std::time::{Duration, Instant};

fn relayout(doc: &mut Document, engine: &mut LayoutEngine, clock: &Clock, now: Instant) {
    clock.set(now);
    engine.layout(doc, 400.0);
    doc.sync_transitions(now);
}

fn transition<'a>(doc: &'a Document, id: u32, property: &str) -> Option<&'a TransitionState> {
    doc.transition_states.get(&id)?.iter().find(|state| state.property == property)
}

fn endpoints(doc: &Document, id: u32, property: &str) -> Option<(String, String)> {
    transition(doc, id, property).map(|state| (state.from_value.clone(), state.to_value.clone()))
}

fn sampled(doc: &Document, id: u32, property: &str) -> Option<String> {
    doc.animation_overrides.get(&id)?.iter().find(|(name, _)| name == property).map(|(_, v)| v.clone())
}

fn generated(doc: &Document, owner: u32, tag: &str) -> Option<u32> {
    fn find(node: &crate::types::WebCore, tag: &str) -> Option<u32> {
        node.children.iter().find_map(|child| if child.tag == tag { Some(child.node_id) }
            else if child.tag.starts_with("anonymous") { find(child, tag) } else { None })
    }
    find(doc.get_box_by_id(owner)?, tag)
}

/// WPT `starting-style-rule-basic` "Triggered transition from first style
/// update": only the properties the starting style changes transition, and a
/// later change transitions from the current value, not the starting style.
#[test]
fn starting_style_is_the_before_change_style_of_the_first_style_update() {
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut doc = parse_html("<style>#target{transition:background-color 1s linear,color 1s linear,opacity 1s linear;\
        color:green;background-color:white;opacity:1}\
        @starting-style{#target{background-color:black;opacity:0}}</style><div id=target></div>");
    let id = doc.get_element_by_id("target").unwrap();
    let mut engine = LayoutEngine::new();
    relayout(&mut doc, &mut engine, &clock, start);
    assert_eq!(endpoints(&doc, id, "background-color"), Some(("rgba(0,0,0,1.0000)".into(), "rgba(255,255,255,1.0000)".into())));
    assert_eq!(endpoints(&doc, id, "opacity"), Some(("0".into(), "1".into())));
    assert!(transition(&doc, id, "color").is_none(), "color has the same starting and after-change value");
    doc.tick_animations(start + Duration::from_millis(250));
    assert_eq!(sampled(&doc, id, "opacity").as_deref(), Some("0.25"));
    doc.set_style_property(id, "opacity", "0.8");
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(500));
    assert_eq!(endpoints(&doc, id, "opacity"), Some(("0.5".into(), "0.8".into())),
        "the second style update transitions from the running value");
}

/// WPT `starting-style-rule-none`: a starting style with `display: none` is
/// not rendered, so nothing transitions.
#[test]
fn starting_style_display_none_starts_no_transition() {
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut doc = parse_html("<style>#target{transition:background-color 1s;background-color:green}\
        @starting-style{#target{display:none;background-color:red}}</style><div id=target></div>");
    let id = doc.get_element_by_id("target").unwrap();
    let mut engine = LayoutEngine::new();
    relayout(&mut doc, &mut engine, &clock, start);
    assert!(transition(&doc, id, "background-color").is_none());
    assert!(doc.transition_states.is_empty());
}

/// WPT `starting-style-cascade`: starting-style rules cascade with the
/// ordinary rules (order of appearance, specificity), and a child's starting
/// style does not inherit from its parent's starting style.
#[test]
fn starting_style_rules_cascade_with_ordinary_rules() {
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut doc = parse_html("<style>.t{transition:color 1s linear}\
        @starting-style{#t1{color:red}} #t1{color:green}\
        @starting-style{div#t2{color:lime}} #t2{color:green}\
        #t3{color:green} @starting-style{#t3{color:red}} #t3>div{color:green}\
        @starting-style{#t5{color:black}} #t5{color:green !important}\
        </style><div id=t1 class=t></div><div id=t2 class=t></div><div id=t3><div id=t3c class=t></div></div>\
        <div id=t5 class=t></div>");
    let id = |doc: &Document, name: &str| doc.get_element_by_id(name).unwrap();
    let mut engine = LayoutEngine::new();
    relayout(&mut doc, &mut engine, &clock, start);
    assert!(transition(&doc, id(&doc, "t1"), "color").is_none(), "a later ordinary rule wins");
    assert_eq!(endpoints(&doc, id(&doc, "t2"), "color"), Some(("rgba(0,255,0,1.0000)".into(), "rgba(0,128,0,1.0000)".into())),
        "a more specific starting-style rule wins");
    assert!(transition(&doc, id(&doc, "t3c"), "color").is_none(), "no inheritance from a parent starting style");
    assert!(transition(&doc, id(&doc, "t5"), "color").is_none(), "an important ordinary declaration wins");
}

/// WPT `starting-style-cascade` "inheriting from parent's after-change
/// style": `inherit` in a starting style reads the parent's after-change
/// value, here when the subtree becomes rendered.
#[test]
fn starting_style_inherit_reads_the_parent_after_change_style_when_rendered() {
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut doc = parse_html("<style>.t{transition:color 1s linear}\
        #t4{color:green} #t4[hidden]{color:red} #t4>div{color:lime}\
        @starting-style{#t4>div{color:inherit}}</style><div id=t4 hidden><div id=t4c class=t></div></div>");
    let parent = doc.get_element_by_id("t4").unwrap();
    let child = doc.get_element_by_id("t4c").unwrap();
    let mut engine = LayoutEngine::new();
    relayout(&mut doc, &mut engine, &clock, start);
    assert!(doc.transition_states.is_empty(), "a hidden subtree starts nothing");
    doc.remove_attribute(parent, "hidden");
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(100));
    assert_eq!(endpoints(&doc, child, "color"), Some(("rgba(0,128,0,1.0000)".into(), "rgba(0,255,0,1.0000)".into())));
}

/// WPT `starting-style-rule-basic` "display:none to display:block": an
/// element that becomes rendered again has no before-change style, so the
/// starting style applies once more.
#[test]
fn starting_style_applies_again_after_display_none() {
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut doc = parse_html("<style>#d{transition:background-color 1s linear;background-color:white}\
        #d.off{display:none} @starting-style{#d{background-color:black}}</style><div id=d class=off></div>");
    let id = doc.get_element_by_id("d").unwrap();
    let mut engine = LayoutEngine::new();
    relayout(&mut doc, &mut engine, &clock, start);
    assert!(transition(&doc, id, "background-color").is_none());
    doc.set_attribute(id, "class", "");
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(100));
    assert_eq!(endpoints(&doc, id, "background-color"), Some(("rgba(0,0,0,1.0000)".into(), "rgba(255,255,255,1.0000)".into())));
    doc.tick_animations(start + Duration::from_millis(1200));
    doc.set_attribute(id, "class", "off");
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(1300));
    doc.set_attribute(id, "class", "");
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(1400));
    assert_eq!(endpoints(&doc, id, "background-color"), Some(("rgba(0,0,0,1.0000)".into(), "rgba(255,255,255,1.0000)".into())),
        "re-rendered after display: none, the starting style applies again");
}

/// WPT `starting-style-rule-pseudo-elements`: a `::before` transitions from
/// its own starting style.
#[test]
fn starting_style_applies_to_pseudo_elements() {
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut doc = parse_html("<style>#p::before{content:'';transition:background-color 1s linear,color 1s linear;\
        background-color:white;color:green} @starting-style{#p::before{background-color:black}}</style><div id=p></div>");
    let owner = doc.get_element_by_id("p").unwrap();
    let mut engine = LayoutEngine::new();
    relayout(&mut doc, &mut engine, &clock, start);
    let before = generated(&doc, owner, "::before").expect("a transitioning ::before materializes");
    assert_eq!(endpoints(&doc, before, "background-color"), Some(("rgba(0,0,0,1.0000)".into(), "rgba(255,255,255,1.0000)".into())));
    assert!(transition(&doc, before, "color").is_none());
    assert!(transition(&doc, owner, "background-color").is_none(), "the originating element is untouched");
    // An unrelated restyle keeps the generated node and its transition.
    doc.set_attribute(owner, "title", "x");
    doc.set_style_property(owner, "outline-color", "red");
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(100));
    assert_eq!(generated(&doc, owner, "::before"), Some(before));
    let state = transition(&doc, before, "background-color").expect("still running");
    assert_eq!((state.from_value.as_str(), state.start_time), ("rgba(0,0,0,1.0000)", start));
}

/// The rules of `@starting-style` take no part in the ordinary cascade,
/// `at-rule(@starting-style)` is supported, a nested `@starting-style`
/// belongs to its style rule, and name-defining rules inside it apply.
#[test]
fn starting_style_rules_are_parsed_but_not_cascaded() {
    let mut doc = parse_html("<style>@starting-style{p{color:red} @keyframes k{from{opacity:0}to{opacity:1}}}\
        @supports at-rule(@starting-style){p{width:10px}} @starting-style bad{p{height:5px}}\
        .n{color:white;@starting-style{color:black}}</style><p id=p class=n>x</p>");
    let p = doc.get_element_by_id("p").unwrap();
    assert_eq!(doc.computed_style_property(p, "color"), "rgb(255, 255, 255)");
    assert_eq!(doc.computed_style_property(p, "width"), "10px");
    assert_ne!(doc.computed_style_property(p, "height"), "5px", "a prelude makes @starting-style invalid");
    let starting: Vec<&str> = doc.stylesheet.rules.iter().filter(|rule| rule.starting_style)
        .map(|rule| rule.original_selector.as_str()).collect();
    assert_eq!(starting, ["p", ".n"]);
    assert!(doc.stylesheet.keyframes.contains_key("k"), "@keyframes in @starting-style applies");
}

/// A sheet whose `@starting-style` rules arrive after elements were already
/// rendered (a CSSOM insertion here; a late `<link>` or script-inserted
/// `<style>` alike) gives those elements no starting style: they had a
/// before-change style.
#[test]
fn starting_style_rules_added_later_do_not_restart_rendered_elements() {
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut doc = parse_html("<style>#t{transition:opacity 1s linear;opacity:1}</style><div id=t></div>");
    let id = doc.get_element_by_id("t").unwrap();
    let mut engine = LayoutEngine::new();
    relayout(&mut doc, &mut engine, &clock, start);
    let count = doc.style_sheet_css_rules(0).unwrap().len();
    doc.insert_style_sheet_rule(0, "@starting-style { #t { opacity: 0 } }", count).unwrap();
    doc.style_dirty = true;
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(100));
    assert!(transition(&doc, id, "opacity").is_none(), "an already-rendered element keeps its before-change style");
    let fresh = doc.create_element("div");
    doc.set_attribute(fresh, "id", "t");
    let body = doc.query_selector("body").unwrap();
    doc.append_child(body, fresh);
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(200));
    assert_eq!(endpoints(&doc, fresh, "opacity"), Some(("0".into(), "1".into())), "an inserted element starts from it");
    assert!(transition(&doc, id, "opacity").is_none());
}

/// The starting style takes the cascade's display fix-ups: a floated
/// element's starting `display: inline` is blockified, so an
/// `allow-discrete` display transition does not start.
#[test]
fn starting_style_display_is_blockified_like_the_cascade() {
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut doc = parse_html("<style>#f{float:left;transition:display 1s step-end allow-discrete}\
        @starting-style{#f{display:inline}}</style><span id=f>x</span>");
    let id = doc.get_element_by_id("f").unwrap();
    let mut engine = LayoutEngine::new();
    relayout(&mut doc, &mut engine, &clock, start);
    assert!(transition(&doc, id, "display").is_none());
}

/// `@starting-style` rules for `::backdrop` and `::selection` do not leak
/// into those pseudo-elements' ordinary styles.
#[test]
fn starting_style_pseudo_rules_do_not_leak_into_the_cascade() {
    let mut doc = parse_html("<style>dialog::backdrop{opacity:0.5} @starting-style{dialog[open]::backdrop{opacity:0}}\
        @starting-style{::selection{color:rgb(1, 2, 3)}}</style><dialog id=d>x</dialog><p id=p>y</p>");
    let d = doc.get_element_by_id("d").unwrap();
    let p = doc.get_element_by_id("p").unwrap();
    doc.show_dialog(d, true);
    assert_eq!(doc.computed_style_pseudo_property(d, "::backdrop", "opacity"), "0.5");
    assert_ne!(doc.computed_style_pseudo_property(p, "::selection", "color"), "rgb(1, 2, 3)");
}
