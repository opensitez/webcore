//! Tests for the NodeId-based event dispatch with capture/bubble phases.

use crate::dom::events::{DomEvent, EventPhase};
use crate::html::parse_html;
use std::sync::{Arc, Mutex};

#[test]
fn svg_use_pointer_events_run_source_listeners_on_distinct_instances() {
    use crate::dom::{HtmlEventType, events::ListenerOptions};

    let mut renderer = crate::renderer::Renderer::new();
    let mut doc = renderer.load_html_vp(
        "<!doctype html><style>body{margin:0}</style><svg width='140' height='60'>\
         <defs><rect id='shape' width='40' height='40'/></defs>\
         <use id='first' href='#shape'/><use id='second' href='#shape' x='60'/></svg>",
        200.0, 100.0,
    );
    let source = doc.get_element_by_id("shape").unwrap();
    let first = doc.get_element_by_id("first").unwrap();
    let second = doc.get_element_by_id("second").unwrap();
    let hovered = Arc::new(Mutex::new(Vec::new()));
    let clicked = Arc::new(Mutex::new(Vec::new()));
    let outside = Arc::new(Mutex::new(Vec::new()));
    for (kind, log) in [("mouseover", &hovered), ("click", &clicked)] {
        let log = Arc::clone(log);
        doc.add_event_listener(source, kind, Box::new(move |event, doc| {
            assert_eq!(event.current_target, event.target);
            assert_eq!(event.phase, EventPhase::Target);
            assert_eq!(event.composed_path.first(), Some(&event.target));
            assert!(!event.composed_path.contains(&source));
            let instance = doc.svg_use_event_handle(event.target).expect("instance target");
            assert_eq!(instance.corresponding, Some(source));
            log.lock().unwrap().push((instance.outer_host, instance.id));
        }), ListenerOptions { once: kind == "click", ..Default::default() });
    }
    for host in [first, second] {
        let log = Arc::clone(&outside);
        doc.add_event_listener(host, "click", Box::new(move |event, _| {
            assert_eq!(event.current_target, host);
            assert_eq!(event.target, host);
            assert_eq!(event.phase, EventPhase::Target);
            assert_eq!(event.composed_path.first(), Some(&host));
            log.lock().unwrap().push(host);
        }), ListenerOptions::default());
    }

    for point in [(10.0, 10.0), (10.0, 10.0), (70.0, 10.0)] {
        doc.process_pointer_motion(point);
        doc.process_mouse_event(HtmlEventType::MouseDown, point, 0);
        doc.process_mouse_event(HtmlEventType::MouseUp, point, 0);
    }
    let hovered = hovered.lock().unwrap();
    assert_eq!(hovered.len(), 2);
    assert_eq!(hovered[0].0, first);
    assert_eq!(hovered[1].0, second);
    assert_ne!(hovered[0].1, hovered[1].1);
    assert_eq!(*clicked.lock().unwrap(), *hovered);
    assert_eq!(*outside.lock().unwrap(), [first, first, second]);
}

#[test]
fn pointer_motion_shares_target_and_orders_compatibility_events() {
    let mut doc = parse_html("<style>body{margin:0}#host{width:200px;height:100px}#leaf{display:block;width:100px;height:50px}</style><div id=host><span id=leaf>Move</span></div>");
    crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
    let host = doc.get_element_by_id("host").unwrap();
    let leaf = doc.get_element_by_id("leaf").unwrap();
    let log = Arc::new(Mutex::new(Vec::new()));
    for kind in ["pointerover", "mouseover", "pointermove", "mousemove"] {
        let log = log.clone();
        doc.add_event_listener(host, kind, Box::new(move |event, _| {
            log.lock().unwrap().push((kind, event.target));
        }), crate::dom::events::ListenerOptions::capture(false));
    }
    doc.process_pointer_motion((20.0, 20.0));
    assert_eq!(*log.lock().unwrap(), [
        ("pointerover", leaf), ("mouseover", leaf), ("pointermove", leaf), ("mousemove", leaf),
    ]);
    log.lock().unwrap().clear();
    doc.process_pointer_motion((25.0, 20.0));
    assert_eq!(*log.lock().unwrap(), [("pointermove", leaf), ("mousemove", leaf)]);
}

#[test]
fn pointer_motion_sample_preserves_listener_removal_and_event_coordinates() {
    let mut doc = parse_html("<style>body{margin:0}#host{width:200px;height:100px}#leaf{display:block;width:100px;height:50px}</style><div id=host><span id=leaf>Remove</span></div>");
    crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
    let host = doc.get_element_by_id("host").unwrap();
    let leaf = doc.get_element_by_id("leaf").unwrap();
    doc.scroll_y = 10.0;
    let hit = doc.pointer_hit((20.0, 20.0), 0).unwrap();
    assert_eq!(hit, leaf);
    doc.add_event_listener(leaf, "pointermove", Box::new(move |_, doc| {
        doc.remove_child(leaf);
    }), crate::dom::events::ListenerOptions::default());
    let log = Arc::new(Mutex::new(Vec::new()));
    let captured = log.clone();
    doc.add_event_listener(host, "mousemove", Box::new(move |event, _| {
        captured.lock().unwrap().push((event.target, event.client_x, event.client_y));
    }), crate::dom::events::ListenerOptions::default());
    let before = crate::dom::top_layer::pointer_hit_samples();
    doc.process_pointer_motion_with_hit((20.0, 20.0), Some(hit));
    assert_eq!(crate::dom::top_layer::pointer_hit_samples(), before);
    assert!(!doc.is_connected(leaf));
    assert_eq!(*log.lock().unwrap(), [(host, 20.0, 10.0)]);
}

#[test]
fn pointer_motion_compatibility_target_survives_listener_removal() {
    let mut doc = parse_html("<style>body{margin:0}#host{width:200px;height:100px}#leaf{display:block;width:100px;height:50px}</style><div id=host><span id=leaf>Remove</span></div>");
    crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
    let host = doc.get_element_by_id("host").unwrap();
    let leaf = doc.get_element_by_id("leaf").unwrap();
    doc.add_event_listener(leaf, "pointermove", Box::new(move |_, doc| {
        doc.remove_child(leaf);
    }), crate::dom::events::ListenerOptions::capture(false));
    let log = Arc::new(Mutex::new(Vec::new()));
    let captured = log.clone();
    doc.add_event_listener(host, "mousemove", Box::new(move |event, _| {
        captured.lock().unwrap().push(event.target);
    }), crate::dom::events::ListenerOptions::capture(false));
    doc.process_pointer_motion((20.0, 20.0));
    assert!(!doc.is_connected(leaf));
    assert_eq!(*log.lock().unwrap(), [host]);
}

#[test]
fn positioned_and_floating_links_hit_the_leaf_and_bubble_once_after_scroll() {
    for (name, container_style, target_style, sibling, expected_origin) in [
        ("document absolute", "width:60px;height:20px",
         "position:absolute;left:250px;top:100px;width:80px;height:40px", "", (250.0, 100.0)),
        ("relative containing block", "position:relative;left:40px;top:30px;width:60px;height:20px",
         "position:absolute;left:80px;top:20px;width:80px;height:40px", "", (120.0, 50.0)),
        ("float", "height:100px", "float:left;width:80px;height:40px",
         "<div style='width:400px;height:100px;background:blue'></div>", (0.0, 0.0)),
    ] {
        let mut doc = parse_html(&format!(
            "<style>body{{margin:0}}#host{{width:400px;height:250px}}#container{{{container_style}}}#target{{display:block;{target_style}}}#leaf{{display:block;width:50px;height:30px}}</style><div id=host><div id=container><a id=target href='/next'><span id=leaf>Hit</span></a>{sibling}</div></div><div style='height:1000px'></div>"
        ));
        crate::layout::LayoutEngine::new().layout(&mut doc, 600.0);
        let ids = ["host", "container", "target", "leaf"].map(|id| doc.get_element_by_id(id).unwrap());
        let leaf = ids[3];
        let rect = doc.get_node(leaf).unwrap().layout.border_rect;
        assert!((rect.x - expected_origin.0).abs() < 0.5
            && (rect.y - expected_origin.1).abs() < 0.5, "{name}: {rect:?}");
        let point = (rect.x + 10.0, rect.y + 20.0);
        let log = Arc::new(Mutex::new(Vec::new()));
        for id in ids {
            for capture in [true, false] {
                let log = log.clone();
                doc.add_event_listener(id, "click", Box::new(move |event, _| {
                    log.lock().unwrap().push((event.target, event.current_target, capture));
                }), crate::dom::events::ListenerOptions::capture(capture));
            }
        }
        for scroll in [0.0, 15.0, 0.0] {
            doc.scroll_y = scroll;
            assert_eq!(doc.pointer_hit(point, 0), Some(leaf), "{name}/{scroll}");
            assert_eq!(doc.element_from_point(point.0, point.1 - scroll), Some(leaf), "{name}/{scroll}");
            assert_eq!(doc.pointer_link(point, 0).as_deref(), Some("/next"), "{name}/{scroll}");
            doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, point, 0);
            assert_eq!(doc.hovered_box, leaf, "{name}/{scroll}");
            log.lock().unwrap().clear();
            for kind in [crate::dom::HtmlEventType::MouseDown, crate::dom::HtmlEventType::MouseUp] {
                doc.process_mouse_event(kind, point, 0);
            }
            let expected: Vec<_> = ids.iter().map(|id| (leaf, *id, true))
                .chain(ids.iter().rev().map(|id| (leaf, *id, false))).collect();
            assert_eq!(*log.lock().unwrap(), expected, "{name}/{scroll}");
        }
    }
}

#[test]
fn pointer_click_on_anonymous_inline_text_targets_leaf_and_bubbles_once() {
    let mut doc = parse_html("<div id=host>Prefix <span id=outer>Before <span id=inner>Click here</span></span><div>Block sibling</div></div>");
    crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
    let host = doc.get_element_by_id("host").unwrap();
    let outer = doc.get_element_by_id("outer").unwrap();
    let inner = doc.get_element_by_id("inner").unwrap();
    let log = Arc::new(Mutex::new(Vec::new()));
    for current in [inner, outer, host] {
        let log = log.clone();
        doc.add_event_listener(current, "click", Box::new(move |event, _| {
            log.lock().unwrap().push((event.target, event.current_target));
        }), crate::dom::events::ListenerOptions::capture(false));
    }
    let rect = doc.get_node(inner).unwrap().layout.border_rect;
    let point = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    for kind in [crate::dom::HtmlEventType::MouseDown, crate::dom::HtmlEventType::MouseUp] {
        doc.process_mouse_event(kind, point, 0);
    }
    assert_eq!(*log.lock().unwrap(), [(inner, inner), (inner, outer), (inner, host)]);
}

fn setup() -> (crate::types::Document, u32, u32, u32) {
    // <div id="outer"><p id="middle"><span id="inner">text</span></p></div>
    let doc =
        parse_html(r#"<div id="outer"><p id="middle"><span id="inner">click me</span></p></div>"#);
    let outer = doc.get_element_by_id("outer").unwrap();
    let middle = doc.get_element_by_id("middle").unwrap();
    let inner = doc.get_element_by_id("inner").unwrap();
    (doc, outer, middle, inner)
}

#[test]
fn bubble_fires_target_then_ancestors() {
    let (mut doc, outer, middle, inner) = setup();
    let log: Arc<Mutex<Vec<(u32, String)>>> = Arc::new(Mutex::new(Vec::new()));

    // Register bubble listeners on all three
    let log1 = log.clone();
    doc.add_event_listener(
        inner,
        "click",
        Box::new(move |e, _d: &mut crate::Document| {
            log1.lock()
                .unwrap()
                .push((e.current_target, "inner".into()));
        }),
        crate::dom::events::ListenerOptions::capture(false),
    );

    let log2 = log.clone();
    doc.add_event_listener(
        middle,
        "click",
        Box::new(move |e, _d: &mut crate::Document| {
            log2.lock()
                .unwrap()
                .push((e.current_target, "middle".into()));
        }),
        crate::dom::events::ListenerOptions::capture(false),
    );

    let log3 = log.clone();
    doc.add_event_listener(
        outer,
        "click",
        Box::new(move |e, _d: &mut crate::Document| {
            log3.lock()
                .unwrap()
                .push((e.current_target, "outer".into()));
        }),
        crate::dom::events::ListenerOptions::capture(false),
    );

    let mut event = DomEvent::new("click", inner);
    doc.dispatch_event(&mut event);

    let result = log.lock().unwrap();
    assert_eq!(result.len(), 3, "all three should fire");
    assert_eq!(result[0].1, "inner", "target fires first");
    assert_eq!(result[1].1, "middle", "parent fires second");
    assert_eq!(result[2].1, "outer", "grandparent fires third");
}

#[test]
fn capture_fires_before_bubble() {
    let (mut doc, outer, _middle, inner) = setup();
    let log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    // Capture listener on outer
    let log1 = log.clone();
    doc.add_event_listener(
        outer,
        "click",
        Box::new(move |_, _d: &mut crate::Document| {
            log1.lock().unwrap().push("outer-capture".into());
        }),
        crate::dom::events::ListenerOptions::capture(true),
    );

    // Bubble listener on outer
    let log2 = log.clone();
    doc.add_event_listener(
        outer,
        "click",
        Box::new(move |_, _d: &mut crate::Document| {
            log2.lock().unwrap().push("outer-bubble".into());
        }),
        crate::dom::events::ListenerOptions::capture(false),
    );

    // Bubble listener on inner
    let log3 = log.clone();
    doc.add_event_listener(
        inner,
        "click",
        Box::new(move |_, _d: &mut crate::Document| {
            log3.lock().unwrap().push("inner-bubble".into());
        }),
        crate::dom::events::ListenerOptions::capture(false),
    );

    let mut event = DomEvent::new("click", inner);
    doc.dispatch_event(&mut event);

    let result = log.lock().unwrap();
    assert_eq!(result.len(), 3);
    assert_eq!(result[0], "outer-capture", "capture should fire first");
    assert_eq!(result[1], "inner-bubble", "target fires after capture");
    assert_eq!(result[2], "outer-bubble", "bubble fires last");
}

#[test]
fn stop_propagation_stops_bubble() {
    let (mut doc, outer, middle, inner) = setup();
    let log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    let log1 = log.clone();
    doc.add_event_listener(
        inner,
        "click",
        Box::new(move |_, _d: &mut crate::Document| {
            log1.lock().unwrap().push("inner".into());
        }),
        crate::dom::events::ListenerOptions::capture(false),
    );

    let log2 = log.clone();
    doc.add_event_listener(
        middle,
        "click",
        Box::new(move |e, _d: &mut crate::Document| {
            log2.lock().unwrap().push("middle".into());
            e.stop_propagation();
        }),
        crate::dom::events::ListenerOptions::capture(false),
    );

    let log3 = log.clone();
    doc.add_event_listener(
        outer,
        "click",
        Box::new(move |_, _d: &mut crate::Document| {
            log3.lock().unwrap().push("outer".into());
        }),
        crate::dom::events::ListenerOptions::capture(false),
    );

    let mut event = DomEvent::new("click", inner);
    doc.dispatch_event(&mut event);

    let result = log.lock().unwrap();
    assert_eq!(result.len(), 2, "outer should NOT fire");
    assert_eq!(result[0], "inner");
    assert_eq!(result[1], "middle");
}

#[test]
fn prevent_default_is_readable() {
    let (mut doc, _outer, _middle, inner) = setup();

    doc.add_event_listener(
        inner,
        "click",
        Box::new(|e, _d: &mut crate::Document| {
            e.prevent_default();
        }),
        crate::dom::events::ListenerOptions::capture(false),
    );

    let mut event = DomEvent::new("click", inner);
    doc.dispatch_event(&mut event);

    assert!(event.default_prevented(), "preventDefault should be set");
}

#[test]
fn event_phase_is_correct() {
    let (mut doc, outer, _middle, inner) = setup();
    let phases: Arc<Mutex<Vec<EventPhase>>> = Arc::new(Mutex::new(Vec::new()));

    let p1 = phases.clone();
    doc.add_event_listener(
        outer,
        "click",
        Box::new(move |e, _d: &mut crate::Document| {
            p1.lock().unwrap().push(e.phase);
        }),
        crate::dom::events::ListenerOptions::capture(true),
    ); // capture

    let p2 = phases.clone();
    doc.add_event_listener(
        inner,
        "click",
        Box::new(move |e, _d: &mut crate::Document| {
            p2.lock().unwrap().push(e.phase);
        }),
        crate::dom::events::ListenerOptions::capture(false),
    ); // target/bubble

    let p3 = phases.clone();
    doc.add_event_listener(
        outer,
        "click",
        Box::new(move |e, _d: &mut crate::Document| {
            p3.lock().unwrap().push(e.phase);
        }),
        crate::dom::events::ListenerOptions::capture(false),
    ); // bubble

    let mut event = DomEvent::new("click", inner);
    doc.dispatch_event(&mut event);

    let result = phases.lock().unwrap();
    assert_eq!(result[0], EventPhase::Capture);
    assert_eq!(result[1], EventPhase::Target);
    assert_eq!(result[2], EventPhase::Bubble);
}

#[test]
fn remove_listener_works() {
    let (mut doc, _outer, _middle, inner) = setup();
    let count: Arc<Mutex<u32>> = Arc::new(Mutex::new(0));

    let c = count.clone();
    let id = doc.add_event_listener(
        inner,
        "click",
        Box::new(move |_, _d: &mut crate::Document| {
            *c.lock().unwrap() += 1;
        }),
        crate::dom::events::ListenerOptions::capture(false),
    );

    let mut event = DomEvent::new("click", inner);
    doc.dispatch_event(&mut event);
    assert_eq!(*count.lock().unwrap(), 1);

    doc.remove_event_listener(id);

    let mut event2 = DomEvent::new("click", inner);
    doc.dispatch_event(&mut event2);
    assert_eq!(*count.lock().unwrap(), 1, "should not fire after removal");
}

#[test]
fn different_event_types_dont_interfere() {
    let (mut doc, _outer, _middle, inner) = setup();
    let log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    let l1 = log.clone();
    doc.add_event_listener(
        inner,
        "click",
        Box::new(move |_, _d: &mut crate::Document| {
            l1.lock().unwrap().push("click".into());
        }),
        crate::dom::events::ListenerOptions::capture(false),
    );

    let l2 = log.clone();
    doc.add_event_listener(
        inner,
        "mousedown",
        Box::new(move |_, _d: &mut crate::Document| {
            l2.lock().unwrap().push("mousedown".into());
        }),
        crate::dom::events::ListenerOptions::capture(false),
    );

    let mut event = DomEvent::new("click", inner);
    doc.dispatch_event(&mut event);

    let result = log.lock().unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(result[0], "click");
}

#[test]
fn frame_on_off_integration() {
    let doc = parse_html(r#"<button id="btn">Click</button>"#);
    let mut frame = crate::frame::EngineFrame::new(doc, 800.0, 600.0);
    frame.update_frame();

    let btn = frame.doc.get_element_by_id("btn").unwrap();
    let clicked = Arc::new(Mutex::new(false));
    let c = clicked.clone();

    let id = frame.on(
        btn,
        "click",
        Box::new(move |_, _d: &mut crate::Document| {
            *c.lock().unwrap() = true;
        }),
    );

    let mut event = DomEvent::new("click", btn);
    frame.dispatch_event(&mut event);
    assert!(*clicked.lock().unwrap(), "click handler should fire");

    // Remove and verify
    *clicked.lock().unwrap() = false;
    frame.off(id);
    let mut event2 = DomEvent::new("click", btn);
    frame.dispatch_event(&mut event2);
    assert!(!*clicked.lock().unwrap(), "should not fire after off()");
}
#[test]
fn transparent_checkbox_overlay_accepts_pointer_activation() {
    let mut doc = crate::parse_html("<style>body{margin:0}#host{position:relative;width:40px;height:40px}#toggle{position:absolute;inset:0;width:100%;height:100%;margin:0;opacity:0;z-index:1}#panel{display:none}#toggle:checked~#panel{display:block}</style><div id=host><input id=toggle type=checkbox><label for=toggle>Menu</label><div id=panel>Contents</div></div>");
    let mut engine = crate::layout::LayoutEngine::new();
    engine.layout(&mut doc, 400.0);
    let toggle = doc.get_element_by_id("toggle").unwrap();
    let panel = doc.get_element_by_id("panel").unwrap();
    assert_eq!(doc.pointer_hit((20.0, 20.0), 0), Some(toggle));
    for expected in [true, false] {
        doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, (20.0, 20.0), 0);
        doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, (20.0, 20.0), 0);
        engine.layout(&mut doc, 400.0);
        assert_eq!(doc.get_node(toggle).unwrap().checkedness, expected);
        assert_eq!(doc.get_node(panel).unwrap().style.box_.display == crate::types::Display::Block, expected);
    }
    doc.set_attribute(toggle, "style", "pointer-events:none");
    engine.layout(&mut doc, 400.0);
    assert_ne!(doc.pointer_hit((20.0, 20.0), 0), Some(toggle));
}

/// css-position-4 §3.2: a hit on a modal dialog's `::backdrop` targets the
/// dialog itself, so `event.target === dialog` detects clicks outside its
/// box; `pointer-events: none` on the backdrop leaves no target.
#[test]
fn backdrop_hits_target_the_modal_dialog() {
    for (css, expect_dialog) in [("", true), ("dialog::backdrop{pointer-events:none}", false)] {
        let mut doc = parse_html(&format!("<style>body{{margin:0}}{css}</style><div id=page style='height:300px'>page</div>\
            <dialog id=d style='width:100px;height:50px'>inside</dialog>"));
        doc.viewport_w = 800.0;
        doc.viewport_h = 600.0;
        let dialog = doc.get_element_by_id("d").unwrap();
        doc.show_dialog(dialog, true);
        crate::layout::LayoutEngine::new().layout(&mut doc, 800.0);
        let log = Arc::new(Mutex::new(Vec::new()));
        let sink = log.clone();
        let root = doc.get_element_by_id("page").map(|_| doc.root.node_id).unwrap();
        doc.add_event_listener(root, "mousedown", Box::new(move |event, _| {
            sink.lock().unwrap().push(event.target);
        }), crate::dom::events::ListenerOptions::capture(true));
        doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, (10.0, 10.0), 0);
        let page = doc.get_element_by_id("page").unwrap();
        let targets = log.lock().unwrap().clone();
        assert!(!targets.contains(&page), "{css}: the page under a modal is inert");
        assert_eq!(targets.contains(&dialog), expect_dialog, "{css}: {targets:?}");
    }
}
