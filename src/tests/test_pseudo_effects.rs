//! CSS animations and transitions on `::before`/`::after`, and transitions on
//! elements that stop being rendered.
//!
//! css-animations-1 §4.2 / css-transitions-1 §6.1: events for a
//! pseudo-element's effect fire at the originating element with
//! `pseudoElement` set (WPT `css-animations/animationevent-pseudoelement.html`,
//! `css-transitions/non-rendered-element-002.html`).
//! css-transitions-1 §3: an element in a `display: none` subtree neither
//! starts nor keeps transitions (WPT `non-rendered-element-001.html`,
//! `display-none-no-animations.html`, `event-dispatch.tentative.html`
//! "Before -> Idle (display: none)" and "Active -> Idle, with negative
//! delay (display: none)": cancel elapsedTime 0 and 50).

use crate::frame::inset_animation_work_tests::Clock;
use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::types::Document;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Log = Arc<Mutex<Vec<(String, u32, String, String, f64)>>>;

fn listen(doc: &mut Document, id: u32, names: &[&str]) -> Log {
    let log: Log = Default::default();
    for name in names {
        let log = log.clone();
        doc.add_event_listener(id, name, Box::new(move |event, _| {
            let name = if event.animation_name.is_empty() { event.property_name.clone() }
                else { event.animation_name.clone() };
            log.lock().unwrap().push((event.event_type.clone(), event.target,
                event.pseudo_element.clone(), name, event.elapsed_time));
        }), Default::default());
    }
    log
}

fn generated(doc: &Document, owner: u32, tag: &str) -> Option<u32> {
    fn find(node: &crate::types::WebCore, tag: &str) -> Option<u32> {
        node.children.iter().find_map(|child| if child.tag == tag { Some(child.node_id) }
            else if child.tag.starts_with("anonymous") { find(child, tag) } else { None })
    }
    find(doc.get_box_by_id(owner)?, tag)
}

fn relayout(doc: &mut Document, engine: &mut LayoutEngine, clock: &Clock, now: Instant) {
    clock.set(now);
    engine.layout(doc, 400.0);
    doc.sync_transitions(now);
}

fn sampled(doc: &Document, id: u32, property: &str) -> Option<String> {
    doc.animation_overrides.get(&id)?.iter().find(|(name, _)| name == property).map(|(_, v)| v.clone())
}

fn assert_number(doc: &Document, id: u32, property: &str, expected: f32) {
    let value = sampled(doc, id, property);
    let number: f32 = value.as_deref().and_then(|v| v.trim().parse().ok())
        .unwrap_or_else(|| panic!("{property} on {id}: {value:?}"));
    assert!((number - expected).abs() < 1e-3, "{property} on {id}: {number} != {expected}");
}

const EVENTS: [&str; 8] = ["animationstart", "animationiteration", "animationend", "animationcancel",
    "transitionrun", "transitionstart", "transitionend", "transitioncancel"];

#[test]
fn inline_pseudo_element_animation_samples_its_box_and_reports_to_the_originating_element() {
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut doc = parse_html("<style>@keyframes fade{from{opacity:0}to{opacity:1}}\
        #t::before{content:'';animation:fade 1s linear}\
        #t::after{content:'x';animation:fade 4s linear -1s}\
        #t.off::before,#t.off::after{animation:none}</style><div id=t>text</div>");
    let owner = doc.get_element_by_id("t").unwrap();
    let log = listen(&mut doc, owner, &EVENTS);
    let mut engine = LayoutEngine::new();
    relayout(&mut doc, &mut engine, &clock, start);
    let before = generated(&doc, owner, "::before").expect("animated ::before materializes");
    let after = generated(&doc, owner, "::after").expect("animated ::after materializes");
    assert_eq!(doc.active_animations.len(), 2);
    assert_eq!(*log.lock().unwrap(), vec![
        ("animationstart".into(), owner, "::before".into(), "fade".into(), 0.0),
        ("animationstart".into(), owner, "::after".into(), "fade".into(), 1.0),
    ]);
    doc.tick_animations(start + Duration::from_millis(500));
    assert_number(&doc, before, "opacity", 0.5);
    assert_number(&doc, after, "opacity", 0.375);
    assert_eq!(sampled(&doc, owner, "opacity"), None, "the originating element is not animated");
    log.lock().unwrap().clear();
    doc.tick_animations(start + Duration::from_millis(1200));
    assert_eq!(*log.lock().unwrap(), vec![
        ("animationend".into(), owner, "::before".into(), "fade".into(), 1.0),
    ]);
    log.lock().unwrap().clear();
    doc.set_attribute(owner, "class", "off");
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(1500));
    // The finished ::before animation is removed silently; the running
    // ::after one is cancelled at 2.5s of active time (1.5s plus the -1s delay).
    assert_eq!(*log.lock().unwrap(), vec![
        ("animationcancel".into(), owner, "::after".into(), "fade".into(), 2.5),
    ]);
    assert!(doc.active_animations.is_empty());
}

#[test]
fn pseudo_element_transitions_run_and_cancel_when_content_is_cleared() {
    for pseudo in ["before", "after"] {
        let start = Instant::now();
        let clock = Clock::at(start);
        let mut doc = parse_html(&format!("<style>.init::{pseudo}{{content:'';width:0px;\
            opacity:1;transition:width 100s,opacity 10s linear}}\
            .change::{pseudo}{{width:100px;opacity:0}} .cancel::{pseudo}{{content:none}}</style>\
            <div id=t class=init></div>"));
        let owner = doc.get_element_by_id("t").unwrap();
        let log = listen(&mut doc, owner, &EVENTS);
        let mut engine = LayoutEngine::new();
        relayout(&mut doc, &mut engine, &clock, start);
        let tag = format!("::{pseudo}");
        let node = generated(&doc, owner, &tag).expect("a transitioning pseudo-element materializes");
        doc.set_attribute(owner, "class", "init change");
        relayout(&mut doc, &mut engine, &clock, start);
        assert_eq!(*log.lock().unwrap(), vec![
            ("transitionrun".into(), owner, tag.clone(), "width".into(), 0.0),
            ("transitionstart".into(), owner, tag.clone(), "width".into(), 0.0),
            ("transitionrun".into(), owner, tag.clone(), "opacity".into(), 0.0),
            ("transitionstart".into(), owner, tag.clone(), "opacity".into(), 0.0),
        ], "{pseudo}");
        assert_eq!(generated(&doc, owner, &tag), Some(node), "{pseudo}: identity survives restyling");
        doc.tick_animations(start + Duration::from_secs(3));
        assert_number(&doc, node, "opacity", 0.7);
        log.lock().unwrap().clear();
        doc.set_attribute(owner, "class", "init change cancel");
        relayout(&mut doc, &mut engine, &clock, start + Duration::from_secs(4));
        assert_eq!(generated(&doc, owner, &tag), None, "{pseudo}");
        let mut events = log.lock().unwrap().clone();
        events.sort_by(|a, b| a.3.cmp(&b.3));
        assert_eq!(events, vec![
            ("transitioncancel".into(), owner, tag.clone(), "opacity".into(), 4.0),
            ("transitioncancel".into(), owner, tag.clone(), "width".into(), 4.0),
        ], "{pseudo}");
        assert!(doc.transition_states.is_empty());
        assert!(doc.pseudo_effect_owners.is_empty());
    }
}

#[test]
fn display_none_cancels_transitions_with_fill_both_active_time() {
    for (delay, run_elapsed, cancel_elapsed) in [("100s", 0.0, 0.0), ("-50s", 50.0, 50.0)] {
        let start = Instant::now();
        let clock = Clock::at(start);
        let mut doc = parse_html(&format!("<style>.t{{transition:margin-left 100s {delay}}}\
            .m{{margin-left:100px}} .h{{display:none}}</style>\
            <div id=t class=t></div><section id=p><div id=c class=t></div></section>"));
        let target = doc.get_element_by_id("t").unwrap();
        let child = doc.get_element_by_id("c").unwrap();
        let parent = doc.get_element_by_id("p").unwrap();
        let log = listen(&mut doc, target, &EVENTS);
        let child_log = listen(&mut doc, child, &EVENTS);
        let mut engine = LayoutEngine::new();
        relayout(&mut doc, &mut engine, &clock, start);
        doc.set_attribute(target, "class", "t m");
        doc.set_attribute(child, "class", "t m");
        relayout(&mut doc, &mut engine, &clock, start);
        let mut expected = vec![("transitionrun".to_string(), target, String::new(),
            "margin-left".to_string(), run_elapsed)];
        if run_elapsed > 0.0 {
            expected.push(("transitionstart".into(), target, String::new(), "margin-left".into(), run_elapsed));
        }
        assert_eq!(*log.lock().unwrap(), expected, "{delay}");
        log.lock().unwrap().clear();
        child_log.lock().unwrap().clear();
        doc.set_attribute(target, "class", "t m h");
        doc.set_attribute(parent, "class", "h");
        relayout(&mut doc, &mut engine, &clock, start);
        assert_eq!(*log.lock().unwrap(), vec![("transitioncancel".into(), target, String::new(),
            "margin-left".into(), cancel_elapsed)], "{delay}");
        assert_eq!(child_log.lock().unwrap().iter().map(|e| (e.0.as_str(), e.4)).collect::<Vec<_>>(),
            vec![("transitioncancel", cancel_elapsed)], "{delay}: a display:none ancestor cancels");
        assert!(doc.transition_states.is_empty(), "{delay}");
    }
}

#[test]
fn transitions_do_not_start_on_or_into_non_rendered_elements() {
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut doc = parse_html("<style>#t{transition:background-color 100s;background-color:red}\
        #t.h{display:none} #t.g{background-color:green}</style><div id=t class=h></div>");
    let target = doc.get_element_by_id("t").unwrap();
    let log = listen(&mut doc, target, &EVENTS);
    let mut engine = LayoutEngine::new();
    relayout(&mut doc, &mut engine, &clock, start);
    doc.set_attribute(target, "class", "h g");
    relayout(&mut doc, &mut engine, &clock, start);
    assert!(log.lock().unwrap().is_empty(), "no transition on a display:none element");
    doc.set_attribute(target, "class", "h");
    relayout(&mut doc, &mut engine, &clock, start);
    // Newly rendered with a changed color: it has no before-change style.
    doc.set_attribute(target, "class", "g");
    relayout(&mut doc, &mut engine, &clock, start);
    assert!(log.lock().unwrap().is_empty(), "no transition into a newly rendered element");
    assert!(doc.transition_states.is_empty());
}

#[test]
fn allow_discrete_display_exit_keeps_its_transitions_running() {
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut doc = parse_html("<style>#t{transition:display 1s allow-discrete,opacity 1s linear}\
        #t.gone{display:none;opacity:0}</style><div id=t><p id=c>x</p></div>");
    let target = doc.get_element_by_id("t").unwrap();
    let mut engine = LayoutEngine::new();
    relayout(&mut doc, &mut engine, &clock, start);
    doc.set_attribute(target, "class", "gone");
    relayout(&mut doc, &mut engine, &clock, start);
    doc.tick_animations(start + Duration::from_millis(400));
    assert_eq!(sampled(&doc, target, "display").as_deref(), Some("block"));
    assert_number(&doc, target, "opacity", 0.6);
    // A later style change while the exit runs keeps both transitions.
    relayout(&mut doc, &mut engine, &clock, start + Duration::from_millis(500));
    assert_eq!(doc.transition_states.get(&target).map(Vec::len), Some(2));
}

/// The common underline-on-hover pattern: a positioned `::after` whose
/// width transitions when its originating link is hovered.
#[test]
fn hover_starts_a_transition_on_the_hovered_elements_pseudo_element() {
    let start = Instant::now();
    let clock = Clock::at(start);
    let mut frame = crate::frame::EngineFrame::empty(320.0, 200.0);
    frame.load_html("<style>body{margin:0}a{position:relative;display:inline-block;width:100px;height:20px}\
        a::after{content:'';position:absolute;left:0;bottom:0;height:2px;width:0px;\
        transition:width 1s linear}a:hover::after{width:100px}</style><a id=a href='#'>link</a>");
    frame.update_frame();
    let owner = frame.doc.get_element_by_id("a").unwrap();
    let log = listen(&mut frame.doc, owner, &EVENTS);
    let after = generated(&frame.doc, owner, "::after").expect("positioned ::after");
    frame.mouse_move(10.0, 10.0);
    frame.update_frame();
    assert_eq!(log.lock().unwrap().first().map(|e| (e.0.as_str(), e.1, e.2.as_str(), e.3.as_str())),
        Some(("transitionrun", owner, "::after", "width")));
    clock.set(start + Duration::from_millis(250));
    frame.doc.tick_animations(start + Duration::from_millis(250));
    assert_eq!(sampled(&frame.doc, after, "width").as_deref(), Some("25px"));
}

/// Materializing an inline text pseudo-element for its effects keeps the
/// owner's line geometry and glyph coverage identical to the staged-text path.
#[test]
fn effect_materialized_inline_pseudo_text_matches_staged_text_pixels() {
    let render = |extra: &str| {
        let html = format!("<style>body{{margin:0;font:16px sans-serif}}\
            p::before{{content:'AB ';color:#c00{extra}}}p::after{{content:' YZ'{extra}}}</style>\
            <p id=p>middle words that wrap across lines in a narrow box</p>");
        let mut renderer = crate::renderer::Renderer::new();
        let mut doc = renderer.load_html(&html, 120.0);
        let mut pixmap = tiny_skia::Pixmap::new(120, 160).unwrap();
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let owner = doc.get_element_by_id("p").unwrap();
        let rect = doc.get_box_by_id(owner).unwrap().layout.border_rect;
        let materialized = generated(&doc, owner, "::before").is_some();
        (pixmap.data().to_vec(), (rect.w, rect.h), materialized)
    };
    let staged = render("");
    let effects = render(";transition:color 1s");
    assert!(!staged.2 && effects.2, "only the effect pseudo-element materializes");
    assert_eq!(staged.1, effects.1, "owner geometry");
    let red_rows = |data: &[u8]| (0..160).filter_map(|y| {
        let xs: Vec<usize> = (0..120).filter(|x| { let p = &data[(y * 120 + x) * 4..]; p[0] > 150 && p[1] < 80 }).collect();
        (!xs.is_empty()).then(|| (y, xs[0], *xs.last().unwrap()))
    }).collect::<Vec<_>>();
    let ink = |data: &[u8]| (0..160 * 120).filter(|i| data[i * 4] < 128 || data[i * 4 + 1] < 128).collect::<Vec<_>>();
    // Same glyph coverage everywhere: identical line breaking and placement.
    assert_eq!(ink(&staged.0), ink(&effects.0), "ink coverage");
    // The materialized `::before` paints its own `color` over just "AB " on
    // the first line. (The staged-text path paints it in the owner's black,
    // which is the staged path's own color gap, not a geometry difference.)
    let red = red_rows(&effects.0);
    assert!(!red.is_empty() && red.iter().all(|&(y, _, x1)| (18..30).contains(&y) && x1 <= 24), "{red:?}");
}

/// WPT css-animations `animationevent-marker-pseudoelement`: an inside
/// `::marker` with `content: ""` and an animation materializes as a node, so
/// its `animationstart` reaches the list item with `pseudoElement: "::marker"`,
/// and the empty node changes no layout (same geometry as without it).
#[test]
fn animated_empty_inside_marker_reports_to_its_list_item_without_moving_layout() {
    let start = Instant::now();
    let clock = Clock::at(start);
    let css = "@keyframes move{to{opacity:0.5}}\
        .item{display:list-item;list-style-position:inside}.item::marker{content:''}";
    let mut doc = parse_html(&format!("<style>{css}#t::marker{{animation:move 1s linear}}</style>\
        <div id=t class=item>text</div><div id=u class=item>text</div><p id=after>p</p>"));
    let (t, u) = (doc.get_element_by_id("t").unwrap(), doc.get_element_by_id("u").unwrap());
    let log = listen(&mut doc, t, &EVENTS);
    let mut engine = LayoutEngine::new();
    relayout(&mut doc, &mut engine, &clock, start);
    let marker = generated(&doc, t, "::marker").expect("animated empty marker materializes");
    assert!(generated(&doc, u, "::marker").is_none(), "unanimated empty marker stays nodeless");
    let log = log.lock().unwrap().clone();
    assert_eq!(log.first().map(|e| (e.0.as_str(), e.1, e.2.as_str(), e.3.as_str())),
        Some(("animationstart", t, "::marker", "move")));
    doc.tick_animations(start + Duration::from_millis(500));
    assert_number(&doc, marker, "opacity", 0.75);
    // Layout: the animated item's box and its first line match the plain one.
    let (bt, bu) = (doc.get_box_by_id(t).unwrap(), doc.get_box_by_id(u).unwrap());
    assert_eq!(bt.layout.border_rect.h, bu.layout.border_rect.h);
    assert_eq!(bt.layout.border_rect.w, bu.layout.border_rect.w);
    assert_eq!(bu.layout.border_rect.y - bt.layout.border_rect.y, bt.layout.border_rect.h);
    let first_line = |b: &crate::types::WebCore| b.layout.line_cache.first()
        .map(|line| (line.y - b.layout.border_rect.y, line.height, line.x + line.text_x_offset, line.width));
    assert_eq!(first_line(bt), first_line(bu), "the empty marker adds no line box or offset");
}
