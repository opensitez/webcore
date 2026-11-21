// Tests for Tab/focus keyboard navigation and :focus visual indicator.

use crate::css::apply_cascade_vp;
use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::types::{BorderStyle, Display};
use crate::types::{Color, Document, ComputedStyle};

// ── helpers ───────────────────────────────────────────────────────────────────

/// HTML focusing steps scroll the focused element into view "if needed":
/// the nearest edge in every scroller on the way, `overflow: hidden` ones
/// included, and the viewport (WPT css-contain `contain-body-overflow-002`,
/// where a paint-contained body keeps its `overflow: hidden` and the focused
/// `<p>` below its first 200px must scroll the red box away).
#[test]
fn focus_scrolls_the_element_into_view_through_hidden_scrollers_and_the_viewport() {
    let mut doc = parse_and_layout(
        "<style>html,body,p,div{margin:0;width:200px;height:200px}         body{overflow:hidden;contain:paint}</style>         <div></div><p tabindex=1 id=t>x</p>",
    );
    let body = doc.body().unwrap();
    let t = doc.get_element_by_id("t").unwrap();
    doc.focus(t);
    assert_eq!(doc.focused_box, t);
    assert_eq!(doc.get_node(body).unwrap().layout.scroll_top, 200.0, "nearest edge: the box is scrolled up by its height");
    assert_eq!(doc.scroll_y, 0.0, "the viewport does not scroll (html is 200px tall)");

    let mut doc = parse_and_layout(
        "<style>body{margin:0}</style><div style='height:2000px'></div>         <button id=b style='display:block;height:20px'>go</button>",
    );
    let b = doc.get_element_by_id("b").unwrap();
    doc.focus(b);
    assert_eq!(doc.focused_box, b);
    // 600px viewport: the button's bottom (2020px) lands at the viewport bottom.
    assert_eq!(doc.scroll_y, 2020.0 - doc.viewport_h);
    // Already visible: focusing again moves nothing.
    doc.focus(b);
    doc.focus(doc.get_element_by_id("b").unwrap());
    assert_eq!(doc.scroll_y, 2020.0 - doc.viewport_h);
}

#[test]
fn active_cascade_controls_geometry_inheritance_and_release() {
    let mut doc = parse_and_layout(
        "<style>body{margin:0}button{display:block;width:100px;color:black}\
         button:not(:active){background:blue}\
         button:active{width:180px;color:red;background:green;--pressed:purple}\
         section:active .result{color:var(--pressed,orange)}\
         button:active + .result{background:red}\
         button:active::before{content:'pressed'}</style>\
         <section id=owner><button id=go><span id=label>Go</span></button>\
         <span id=result class=result>Result</span></section>",
    );
    let go = doc.get_element_by_id("go").unwrap();
    let label = doc.get_element_by_id("label").unwrap();
    let owner = doc.get_element_by_id("owner").unwrap();
    let result = doc.get_element_by_id("result").unwrap();
    let generation = doc.layout_generation;
    let rect = doc.get_node(label).unwrap().layout.border_rect;
    let point = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, point, 0);
    assert_eq!(doc.active_box, go);
    assert_eq!(doc.query_selector_all("button:active"), vec![go]);
    assert_eq!(
        doc.query_selector_all("button:is(:active,:hover)"),
        vec![go]
    );
    assert_eq!(
        doc.query_selector_all_within(owner, ":scope > button:active"),
        vec![go]
    );
    assert_eq!(doc.query_selector_all("section:active"), vec![owner]);
    doc.recascade();
    assert_eq!(doc.active_box, go);
    assert_eq!(doc.layout_generation, generation);
    assert_eq!(doc.computed_style_property(go, "width"), "180px");
    assert_eq!(doc.get_node(go).unwrap().layout.border_rect.w, 180.0);
    assert_eq!(
        doc.computed_style_property(label, "color"),
        "rgb(255, 0, 0)"
    );
    assert_eq!(
        doc.computed_style_property(result, "background-color"),
        "rgb(255, 0, 0)"
    );
    assert!(doc.get_node(go).unwrap().style.active_style.is_none());
    assert_eq!(
        doc.computed_style_pseudo_property(go, "::before", "content"),
        "\"pressed\""
    );
    let report = crate::css::debug_match_report_for_node_with_active(
        &doc.root,
        &doc.stylesheet,
        owner,
        800.0,
        600.0,
        doc.focused_box,
        doc.keyboard_focus,
        &std::collections::HashSet::new(),
        0,
        "",
        doc.active_box,
    )
    .unwrap();
    assert_eq!(report.node_id, owner);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, point, 0);
    assert_eq!(doc.active_box, 0);
    assert!(doc.query_selector_all(":active").is_empty());
    assert_eq!(doc.computed_style_property(go, "width"), "100px");
    assert_eq!(
        doc.computed_style_property(go, "background-color"),
        "rgb(0, 0, 255)"
    );
    assert_eq!(doc.computed_style_property(label, "color"), "rgb(0, 0, 0)");
}

#[test]
fn active_cascade_does_not_share_pressed_style_between_identical_buttons() {
    for parallel in [false, true] {
        let mut css = String::from(
            "button{color:black}button:active{color:red}.owner:active{background:blue}",
        );
        if parallel {
            css.push_str(".owner:has(button:active){background:blue}");
            for i in 0..1001 {
                css.push_str(&format!(".unused{i}{{color:green}}"));
            }
        }
        let mut doc = parse_and_layout(&format!(
            "<style>{css}</style><section class=owner><button>First</button><button>Second</button><button>Third</button></section>"
        ));
        let buttons = doc.get_elements_by_tag_name("button");
        let mut engine = LayoutEngine::new();
        for pressed in [buttons[0], buttons[1], 0] {
            doc.active_box = pressed;
            doc.style_dirty = true;
            engine.layout(&mut doc, 800.0);
            for id in &buttons {
                assert_eq!(
                    doc.get_node(*id).unwrap().style.text.color,
                    if *id == pressed {
                        Color::rgb(255, 0, 0)
                    } else {
                        Color::rgb(0, 0, 0)
                    }
                );
            }
            let owner = doc.query_selector(".owner").unwrap();
            assert_eq!(
                doc.get_node(owner).unwrap().style.background.background_color,
                if pressed != 0 {
                    Color::rgb(0, 0, 255)
                } else {
                    Color::TRANSPARENT
                }
            );
        }
    }
}

#[test]
fn active_container_rules_follow_press_and_release() {
    let mut doc = parse_and_layout(
        "<style>.container{container-type:inline-size;width:300px}\
         button{width:80px}\
         @container (min-width:200px){button:active{width:140px;color:red}}</style>\
         <div class=container><button id=go>Go</button></div>",
    );
    let go = doc.get_element_by_id("go").unwrap();
    let mut engine = LayoutEngine::new();
    for (pressed, width) in [(go, 140.0), (0, 80.0)] {
        doc.active_box = pressed;
        doc.style_dirty = true;
        engine.layout(&mut doc, 800.0);
        assert_eq!(doc.get_node(go).unwrap().layout.border_rect.w, width);
    }
}

#[test]
fn active_grouped_selector_keeps_other_matching_states() {
    let mut doc = parse_and_layout(
        "<style>button{color:black}button:active,button:hover{color:red}</style><button id=go>Go</button>",
    );
    let go = doc.get_element_by_id("go").unwrap();
    let mut engine = LayoutEngine::new();
    for (hovered, pressed) in [(go, 0), (0, go), (0, 0)] {
        doc.hovered_box = hovered;
        doc.active_box = pressed;
        doc.style_dirty = true;
        engine.layout(&mut doc, 800.0);
        assert_eq!(
            doc.get_node(go).unwrap().style.text.color,
            if hovered != 0 || pressed != 0 {
                Color::rgb(255, 0, 0)
            } else {
                Color::rgb(0, 0, 0)
            }
        );
    }
}

#[test]
fn active_pointer_state_uses_only_the_primary_button() {
    let mut doc = parse_and_layout("<button id=go>Go</button>");
    let go = doc.get_element_by_id("go").unwrap();
    let rect = doc.get_node(go).unwrap().layout.border_rect;
    let point = (rect.x + 3.0, rect.y + 3.0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, point, 2);
    assert_eq!(doc.active_box, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, point, 0);
    assert_eq!(doc.active_box, go);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, point, 2);
    assert_eq!(doc.active_box, go);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, point, 0);
    assert_eq!(doc.active_box, 0);
}

#[test]
fn pointer_cancellation_clears_active_without_a_release_click() {
    use std::sync::{Arc, Mutex};
    let mut doc = parse_and_layout("<input id=go type=checkbox>");
    let go = doc.get_element_by_id("go").unwrap();
    let rect = doc.get_node(go).unwrap().layout.border_rect;
    let point = (rect.x + 2.0, rect.y + 2.0);
    let canceled = Arc::new(Mutex::new(0));
    let observed = canceled.clone();
    doc.add_event_listener(
        go,
        "pointercancel",
        Box::new(move |event, doc| {
            assert_eq!(event.target, go);
            assert_eq!((event.client_x, event.client_y), point);
            assert!(event.bubbles);
            assert!(!event.cancelable);
            assert!(event.composed);
            event.prevent_default();
            assert!(!event.default_prevented());
            assert_eq!(doc.active_box, 0);
            *observed.lock().unwrap() += 1;
        }),
        crate::dom::events::ListenerOptions::default(),
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, point, 0);
    assert_eq!(doc.active_box, go);
    doc.process_mouse_event(crate::dom::HtmlEventType::PointerCancel, (-50.0, -50.0), 0);
    assert_eq!(*canceled.lock().unwrap(), 1);
    assert_eq!(doc.active_box, 0);
    assert_eq!(doc.mousedown_target, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::PointerCancel, (-50.0, -50.0), 0);
    assert_eq!(*canceled.lock().unwrap(), 1);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, point, 0);
    assert!(!doc.get_node(go).unwrap().checkedness);
    assert!(doc.pointer_activation_target.is_none());
}

#[test]
fn pointer_cancel_does_not_disarm_an_independent_keyboard_press() {
    let mut doc = parse_and_layout("<input id=go type=checkbox>");
    let go = doc.get_element_by_id("go").unwrap();
    doc.focus(go);
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyDown,
        32,
        Some(' '),
        false,
        false,
        false,
        false,
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::PointerCancel, (-50.0, -50.0), 0);
    assert_eq!(doc.active_box, go);
    doc.process_key_event(
        crate::dom::HtmlEventType::KeyUp,
        32,
        Some(' '),
        false,
        false,
        false,
        false,
    );
    assert!(doc.get_node(go).unwrap().checkedness);
    assert_eq!(doc.active_box, 0);
}

#[test]
fn pointer_cancel_reuses_the_last_dispatched_pointer_target_and_coordinates() {
    use std::sync::{Arc, Mutex};
    let mut doc = parse_and_layout("<button id=start>Start</button><button id=last>Last</button>");
    let start = doc.get_element_by_id("start").unwrap();
    let last = doc.get_element_by_id("last").unwrap();
    let rect = doc.get_node(start).unwrap().layout.border_rect;
    let first_point = (rect.x + 3.0, rect.y + 3.0);
    let rect = doc.get_node(last).unwrap().layout.border_rect;
    let last_point = (rect.x + 3.0, rect.y + 3.0);
    let received = Arc::new(Mutex::new(None));
    let observed = received.clone();
    doc.add_event_listener(
        last,
        "pointercancel",
        Box::new(move |event, _| {
            *observed.lock().unwrap() = Some((event.target, (event.client_x, event.client_y)));
        }),
        crate::dom::events::ListenerOptions::default(),
    );
    doc.process_mouse_event(crate::dom::HtmlEventType::PointerDown, first_point, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::PointerMove, last_point, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::PointerCancel, (-50.0, -50.0), 0);
    assert_eq!(*received.lock().unwrap(), Some((last, last_point)));
    assert_eq!(doc.active_box, 0);
}

#[test]
fn canceled_range_drag_commits_once_and_does_not_follow_later_motion() {
    use std::sync::{Arc, Mutex};
    let mut doc = parse_and_layout("<input id=go type=range min=0 max=100 value=50>");
    let go = doc.get_element_by_id("go").unwrap();
    let rect = doc.get_node(go).unwrap().layout.border_rect;
    let point = (rect.x + rect.w - 2.0, rect.y + rect.h / 2.0);
    let changes = Arc::new(Mutex::new(0));
    let observed = changes.clone();
    doc.on_form_event = Some(Box::new(move |event| {
        if matches!(event.kind, crate::types::FormEventKind::Change(_)) {
            *observed.lock().unwrap() += 1;
        }
    }));
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, point, 0);
    let committed = crate::types::input_value(doc.get_node(go).unwrap());
    assert_ne!(committed, "50");
    assert_eq!(doc.dragging_range, go);
    doc.process_mouse_event(crate::dom::HtmlEventType::PointerCancel, point, 0);
    assert_eq!(doc.dragging_range, 0);
    assert_eq!(*changes.lock().unwrap(), 1);
    let other_point = (rect.x + 2.0, rect.y + rect.h / 2.0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseMove, other_point, 0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, other_point, 0);
    assert_eq!(
        crate::types::input_value(doc.get_node(go).unwrap()),
        committed
    );
    assert_eq!(*changes.lock().unwrap(), 1);
}

fn parse_and_layout(html: &str) -> Document {
    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.viewport_w = 800.0;
    engine.viewport_h = 600.0;
    engine.layout(&mut doc, 800.0);
    doc
}

#[test]
fn focus_changes_preserve_hover_and_defer_styles_until_cssom_read() {
    let mut doc = parse_and_layout(
        "<style>button:focus{color:red}form:focus-within{background:blue}</style><form id=f><button id=a>A</button><button id=b>B</button></form>",
    );
    let a = doc.get_element_by_id("a").unwrap();
    let b = doc.get_element_by_id("b").unwrap();
    let f = doc.get_element_by_id("f").unwrap();
    doc.hovered_box = a;
    let generation = doc.layout_generation;
    let before = doc.get_node(a).unwrap().style.text.color;
    assert!(doc.focus_next());
    assert!(doc.focus_next());
    assert_eq!(doc.focused_box, b);
    assert_eq!(doc.hovered_box, a);
    assert_eq!(doc.layout_generation, generation);
    assert_eq!(doc.get_node(a).unwrap().style.text.color, before);
    assert!(!doc.style_dirty && doc.native_state_dirty);
    assert_eq!(doc.computed_style_property(b, "color"), "rgb(255, 0, 0)");
    assert_eq!(
        doc.computed_style_property(f, "background-color"),
        "rgb(0, 0, 255)"
    );
    assert!(!doc.style_dirty);
    assert_eq!(doc.layout_generation, generation + 1);
}

#[test]
fn dom_focus_and_blur_dispatch_once_with_related_targets() {
    use std::sync::{Arc, Mutex};
    let mut doc = parse_and_layout("<button id=a>A</button><button id=b>B</button>");
    let a = doc.get_element_by_id("a").unwrap();
    let b = doc.get_element_by_id("b").unwrap();
    let log = Arc::new(Mutex::new(Vec::new()));
    for id in [a, b] {
        for kind in ["focus", "focusin", "blur", "focusout"] {
            let observed = log.clone();
            doc.add_event_listener(
                id,
                kind,
                Box::new(move |event, _| {
                    assert!(event.is_trusted);
                    observed.lock().unwrap().push((
                        event.event_type.clone(),
                        event.target,
                        event.related_target,
                    ));
                }),
                crate::dom::events::ListenerOptions::default(),
            );
        }
    }
    doc.focus(a);
    doc.focus(a);
    doc.focus(b);
    doc.blur(b);
    assert_eq!(doc.focused_box, 0);
    let expected = [
        ("focus", a, 0),
        ("focusin", a, 0),
        ("blur", a, b),
        ("focusout", a, b),
        ("focus", b, a),
        ("focusin", b, a),
        ("blur", b, 0),
        ("focusout", b, 0),
    ];
    assert_eq!(
        *log.lock().unwrap(),
        expected
            .map(|(kind, id, related)| (kind.to_string(), id, related))
            .to_vec()
    );
}

#[test]
fn blur_listener_focus_redirect_does_not_focus_the_stale_target() {
    let mut doc =
        parse_and_layout("<button id=a>A</button><button id=b>B</button><button id=c>C</button>");
    let a = doc.get_element_by_id("a").unwrap();
    let b = doc.get_element_by_id("b").unwrap();
    let c = doc.get_element_by_id("c").unwrap();
    doc.focus(a);
    doc.add_event_listener(
        a,
        "blur",
        Box::new(move |_, doc| doc.focus(c)),
        crate::dom::events::ListenerOptions::default(),
    );
    let seen = std::sync::Arc::new(std::sync::Mutex::new(0));
    let observed = seen.clone();
    doc.add_event_listener(
        b,
        "focus",
        Box::new(move |_, _| *observed.lock().unwrap() += 1),
        crate::dom::events::ListenerOptions::default(),
    );
    doc.focus(b);
    assert_eq!(doc.focused_box, c);
    assert_eq!(*seen.lock().unwrap(), 0);
}

// ── 1. Tab advances focus through native-focusable elements ───────────────────

#[test]
fn tab_focus_advances_in_document_order() {
    let mut doc = parse_and_layout(
        "<html><body><button id=a>A</button><button id=b>B</button><button id=c>C</button></body></html>",
    );

    // Initially no focus.
    assert!(doc.focused_box == 0, "no initial focus");

    // Tab → first focusable (button A).
    assert!(doc.focus_next(), "first Tab must return true");
    let a_id = crate::dom::query_selector(&doc.root, "#a")
        .map(|n| n.node_id)
        .unwrap();
    assert_eq!(
        doc.focused_box, a_id,
        "focus must be on button A after first Tab"
    );

    // Tab → second (B).
    assert!(doc.focus_next());
    let b_id = crate::dom::query_selector(&doc.root, "#b")
        .map(|n| n.node_id)
        .unwrap();
    assert_eq!(doc.focused_box, b_id, "focus must be on button B");

    // Tab → third (C).
    assert!(doc.focus_next());
    let c_id = crate::dom::query_selector(&doc.root, "#c")
        .map(|n| n.node_id)
        .unwrap();
    assert_eq!(doc.focused_box, c_id, "focus must be on button C");

    // Tab → wraps back to A.
    assert!(doc.focus_next());
    assert_eq!(doc.focused_box, a_id, "focus must wrap to button A");
}

#[test]
fn shift_tab_reverses_focus() {
    let mut doc = parse_and_layout(
        "<html><body><button id=a>A</button><button id=b>B</button></body></html>",
    );
    // Focus A, then Shift+Tab should go to B (wrap).
    doc.focus_next();
    doc.focus_prev();
    let b_id = crate::dom::query_selector(&doc.root, "#b")
        .map(|n| n.node_id)
        .unwrap();
    assert_eq!(
        doc.focused_box, b_id,
        "Shift+Tab from first element must wrap to last"
    );
}

#[test]
fn tab_includes_inputs_and_anchors() {
    let mut doc = parse_and_layout(
        "<html><body>\
            <input type=\"text\" id=i>\
            <a href=\"/\" id=l>Link</a>\
            <textarea id=t></textarea>\
        </body></html>",
    );
    let mut visited_ids: Vec<&str> = Vec::new();
    for _ in 0..3 {
        doc.focus_next();
        let focused = doc.focused_box;
        for id in ["i", "l", "t"] {
            if let Some(node) = crate::dom::query_selector(&doc.root, &format!("#{id}")) {
                if node.node_id == focused {
                    visited_ids.push(id);
                }
            }
        }
    }
    assert_eq!(
        visited_ids.len(),
        3,
        "Tab must visit input, link, and textarea"
    );
}

// ── 2. tabindex=-1 excluded, tabindex=0 included in normal order ──────────────

#[test]
fn tabindex_minus1_excluded_from_tab_order() {
    let mut doc = parse_and_layout(
        "<html><body>\
            <button id=a>A</button>\
            <button id=b tabindex=\"-1\">B (skip)</button>\
            <button id=c>C</button>\
        </body></html>",
    );
    doc.focus_next(); // → A
    doc.focus_next(); // → C (B is skipped)
    let c_id = crate::dom::query_selector(&doc.root, "#c")
        .map(|n| n.node_id)
        .unwrap();
    assert_eq!(
        doc.focused_box, c_id,
        "tabindex=-1 element must be skipped in Tab order"
    );
}

#[test]
fn tabindex_zero_included_in_normal_order() {
    let mut doc = parse_and_layout(
        "<html><body>\
            <div id=d tabindex=\"0\">Div</div>\
            <button id=b>Button</button>\
        </body></html>",
    );
    doc.focus_next(); // → div (tabindex=0, first in document order)
    let d_id = crate::dom::query_selector(&doc.root, "#d")
        .map(|n| n.node_id)
        .unwrap();
    assert_eq!(
        doc.focused_box, d_id,
        "tabindex=0 element must be in tab order"
    );
}

// ── 3. Positive tabindex ordering ─────────────────────────────────────────────

#[test]
fn positive_tabindex_sorted_before_normal_focusable() {
    let mut doc = parse_and_layout(
        "<html><body>\
            <button id=first>First (no tabindex)</button>\
            <button id=high tabindex=\"3\">High index</button>\
            <button id=low  tabindex=\"1\">Low index</button>\
        </body></html>",
    );
    // Tab order: tabindex=1 → tabindex=3 → natural (no tabindex)
    doc.focus_next();
    let low_id = crate::dom::query_selector(&doc.root, "#low")
        .map(|n| n.node_id)
        .unwrap();
    assert_eq!(
        doc.focused_box, low_id,
        "tabindex=1 must be first in tab order"
    );

    doc.focus_next();
    let high_id = crate::dom::query_selector(&doc.root, "#high")
        .map(|n| n.node_id)
        .unwrap();
    assert_eq!(
        doc.focused_box, high_id,
        "tabindex=3 must come before natural focusable"
    );

    doc.focus_next();
    let first_id = crate::dom::query_selector(&doc.root, "#first")
        .map(|n| n.node_id)
        .unwrap();
    assert_eq!(doc.focused_box, first_id, "natural button must come last");
}

// ── 4. Viewport stored in Document after layout ───────────────────────────────

#[test]
fn layout_stores_viewport_in_doc() {
    let doc = parse_and_layout("<html><body></body></html>");
    assert_eq!(doc.viewport_w, 800.0);
    assert_eq!(doc.viewport_h, 600.0);
}

// ── 5. focus_next / focus_prev fire Focus/Blur events ─────────────────────────

#[test]
fn tab_fires_focus_event() {
    
    use std::sync::{Arc, Mutex};

    let mut doc = parse_and_layout(
        "<html><body><button id=a>A</button><button id=b>B</button></body></html>",
    );

    let focused_count = Arc::new(Mutex::new(0u32));
    let fc = focused_count.clone();

    // One listener per button, the DOM way. `focus` does not bubble, so it
    // fires on the focused element itself.
    for id in doc.query_selector_all("button") {
        let c = fc.clone();
        doc.add_event_listener(
            id,
            "focus",
            Box::new(move |_evt, _d| {
                *c.lock().unwrap() += 1;
            }),
            crate::dom::events::ListenerOptions::default(),
        );
    }

    doc.focus_next(); // A gets focus → Focus fires on A
    doc.focus_next(); // B gets focus → Focus fires on B

    assert_eq!(
        *focused_count.lock().unwrap(),
        2,
        "each Tab must fire a Focus event on the target"
    );
}

// ── 6. :focus-visible indicator — keyboard only, not mouse ───────────────────

#[test]
fn keyboard_focused_element_has_ua_outline() {
    let mut doc = parse_and_layout("<html><body><button id=btn>Click</button></body></html>");
    // Tab = keyboard focus → :focus-visible fires → UA outline appears.
    doc.focus_next();
    assert!(
        doc.keyboard_focus,
        "focus_next must set keyboard_focus=true"
    );

    let mut engine = LayoutEngine::new();
    engine.viewport_h = doc.viewport_h;
    engine.layout(&mut doc, 800.0);

    let btn = crate::dom::query_selector(&doc.root, "#btn").unwrap();
    assert!(
        btn.style.border.outline_width.resolve(ComputedStyle::INITIAL_FONT_SIZE_PX, 0.0, ComputedStyle::INITIAL_FONT_SIZE_PX) > 0.0,
        "keyboard-focused element must have UA outline"
    );
    assert_ne!(
        btn.style.border.outline_style,
        BorderStyle::None,
        "keyboard-focused element must have non-None outline_style"
    );
}

#[test]
fn unfocused_element_has_no_ua_outline() {
    let doc = parse_and_layout("<html><body><button id=btn>Click</button></body></html>");
    let btn = crate::dom::query_selector(&doc.root, "#btn").unwrap();
    assert_eq!(
        btn.style.border.outline_style,
        BorderStyle::None,
        "unfocused element must not have an outline"
    );
}

#[test]
fn mouse_focus_does_not_show_outline() {
    // Simulate what happens after a mouse click sets focus (keyboard_focus = false).
    // :focus-visible must NOT match, so no UA outline.
    let mut doc = parse_and_layout("<html><body><button id=btn>Click</button></body></html>");
    // Manually set focus as if from mouse (keyboard_focus stays false).
    let btn_id = crate::dom::query_selector(&doc.root, "#btn")
        .map(|n| n.node_id)
        .unwrap();
    doc.focused_box = btn_id;
    doc.keyboard_focus = false;
    // Recascade with keyboard_focus=false.
    doc.stylesheet.rebuild_index();
    crate::css::apply_cascade_vp(
        &mut doc.root,
        &doc.stylesheet,
        None,
        16.0,
        doc.viewport_w,
        doc.viewport_h,
        doc.focused_box,
        false,
    );

    let btn = crate::dom::query_selector(&doc.root, "#btn").unwrap();
    assert_eq!(
        btn.style.border.outline_style,
        BorderStyle::None,
        "mouse-focused element must NOT get the :focus-visible UA outline"
    );
}

#[test]
fn mouse_focus_styles_apply_on_next_layout() {
    let mut doc = parse_and_layout(
        "<style>input:focus { background-color: #123456 } form:focus-within { color: #abcdef }</style><form id=f><input id=i></form>",
    );
    let rect = crate::dom::query_selector(&doc.root, "#i")
        .unwrap()
        .layout
        .border_rect;
    let center = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, center, 0);
    assert!(!doc.style_dirty && doc.native_state_dirty);

    let mut engine = LayoutEngine::new();
    engine.viewport_h = 600.0;
    engine.layout(&mut doc, 800.0);

    assert_eq!(
        crate::dom::query_selector(&doc.root, "#i")
            .unwrap()
            .style
            .background.background_color,
        Color::rgb(0x12, 0x34, 0x56),
    );
    assert_eq!(
        crate::dom::query_selector(&doc.root, "#f")
            .unwrap()
            .style
            .text.color,
        Color::rgb(0xab, 0xcd, 0xef),
    );
}

#[test]
fn author_can_override_focus_outline_color() {
    let mut doc = parse_and_layout(
        r#"<html><head><style>
            button:focus { outline-color: #ff0000; }
        </style></head><body><button id=btn>B</button></body></html>"#,
    );
    doc.focus_next();
    let id = doc.get_element_by_id("btn").unwrap();
    assert_eq!(
        doc.computed_style_property(id, "outline-color"),
        "rgb(255, 0, 0)"
    );

    let btn = crate::dom::query_selector(&doc.root, "#btn").unwrap();
    // Author rule overrides UA outline color to red.
    assert_eq!(
        btn.style.border.outline_color,
        Color::rgb(0xff, 0x00, 0x00),
        "author :focus outline-color must override the UA default"
    );
}

#[test]
fn author_can_suppress_focus_outline() {
    let mut doc = parse_and_layout(
        r#"<html><head><style>
            button:focus { outline: none; }
        </style></head><body><button id=btn>B</button></body></html>"#,
    );
    doc.focus_next();
    let id = doc.get_element_by_id("btn").unwrap();
    assert_eq!(doc.computed_style_property(id, "outline-style"), "none");

    let btn = crate::dom::query_selector(&doc.root, "#btn").unwrap();
    assert_eq!(
        btn.style.border.outline_style,
        BorderStyle::None,
        "author outline:none must suppress the UA focus outline"
    );
}

#[test]
fn focus_within_matches_custom_element_ancestor_across_siblings() {
    let mut doc = parse_and_layout(
        r#"<html><head><style>
            x-menu:not([loaded], :focus-within) [slot=dropdown] { display: none; }
        </style></head><body>
            <x-menu id="menu">
                <button id="trigger">HTML</button>
                <div id="panel" slot="dropdown">Panel</div>
            </x-menu>
        </body></html>"#,
    );

    let panel = crate::dom::query_selector(&doc.root, "#panel").unwrap();
    assert_eq!(
        panel.style.box_.display,
        Display::None,
        "unfocused custom menu fallback should hide its dropdown"
    );

    let trigger_id = crate::dom::query_selector(&doc.root, "#trigger")
        .map(|n| n.node_id)
        .unwrap();
    doc.focused_box = trigger_id;
    doc.keyboard_focus = false;
    doc.stylesheet.rebuild_index();
    apply_cascade_vp(
        &mut doc.root,
        &doc.stylesheet,
        None,
        16.0,
        doc.viewport_w,
        doc.viewport_h,
        doc.focused_box,
        false,
    );

    let panel = crate::dom::query_selector(&doc.root, "#panel").unwrap();
    assert_ne!(
        panel.style.box_.display,
        Display::None,
        "focused sibling should make the custom-element ancestor match :focus-within"
    );
}

#[test]
fn focus_within_revealed_absolute_child_under_display_contents_gets_layout() {
    let mut doc = parse_and_layout(
        r#"<html><head><style>
            .tab { position: relative; width: 320px; height: 40px; }
            x-menu { display: contents; }
            x-menu:not([loaded], :focus-within) [slot=dropdown] { display: none; }
            [slot=dropdown] {
                position: absolute;
                top: 24px;
                left: 0;
                width: 180px;
                height: 48px;
                display: block;
            }
        </style></head><body>
            <div class="tab">
                <x-menu>
                    <button id="trigger">HTML</button>
                    <div id="panel" slot="dropdown">Panel</div>
                </x-menu>
            </div>
        </body></html>"#,
    );

    let trigger_id = crate::dom::query_selector(&doc.root, "#trigger")
        .map(|n| n.node_id)
        .unwrap();
    doc.focused_box = trigger_id;
    doc.keyboard_focus = false;
    doc.stylesheet.rebuild_index();
    apply_cascade_vp(
        &mut doc.root,
        &doc.stylesheet,
        None,
        16.0,
        doc.viewport_w,
        doc.viewport_h,
        doc.focused_box,
        false,
    );
    crate::dom::mark_layout_dirty(&mut doc.root);
    let mut engine = LayoutEngine::new();
    engine.viewport_w = 800.0;
    engine.viewport_h = 600.0;
    engine.layout(&mut doc, 800.0);

    let panel = crate::dom::query_selector(&doc.root, "#panel").unwrap();
    assert_eq!(panel.style.box_.display, Display::Block);
    assert!(
        panel.layout.border_rect.w >= 179.0 && panel.layout.border_rect.h >= 47.0,
        "revealed absolute dropdown should have non-zero layout, got {:?}",
        panel.layout.border_rect
    );
}

#[test]
fn abspos_stretch_dropdown_under_display_contents_sizes_from_content() {
    let mut doc = parse_and_layout(
        r#"<html><head><style>
            .tab { position: relative; width: 360px; min-height: 40px; }
            x-menu { display: contents; }
            x-menu:not([loaded], :focus-within) [slot=dropdown] { display: none; }
            [slot=dropdown] {
                position: absolute;
                left: 0;
                right: 0;
                margin-top: -1px;
                display: block;
                background: #111;
            }
            .content { display: grid; grid-template-columns: repeat(3, 1fr); padding: 16px; gap: 16px; }
        </style></head><body>
            <div class="tab">
                <x-menu>
                    <button id="trigger">HTML</button>
                    <div id="panel" slot="dropdown">
                        <p><a>HTML: Markup language</a></p>
                        <div class="content"><dl><dt>HTML reference</dt><dd>Elements</dd></dl></div>
                    </div>
                </x-menu>
            </div>
        </body></html>"#,
    );

    let trigger_id = crate::dom::query_selector(&doc.root, "#trigger")
        .map(|n| n.node_id)
        .unwrap();
    doc.focused_box = trigger_id;
    doc.keyboard_focus = false;
    doc.stylesheet.rebuild_index();
    apply_cascade_vp(
        &mut doc.root,
        &doc.stylesheet,
        None,
        16.0,
        doc.viewport_w,
        doc.viewport_h,
        doc.focused_box,
        false,
    );
    crate::dom::mark_layout_dirty(&mut doc.root);
    let mut engine = LayoutEngine::new();
    engine.viewport_w = 800.0;
    engine.viewport_h = 600.0;
    engine.layout(&mut doc, 800.0);

    let panel = crate::dom::query_selector(&doc.root, "#panel").unwrap();
    assert_eq!(panel.style.box_.display, Display::Block);
    assert!(
        panel.layout.border_rect.w >= 350.0,
        "left/right abspos stretch should use containing width, got {:?}",
        panel.layout.border_rect
    );
    assert!(
        panel.layout.border_rect.h > 20.0,
        "auto-height abspos dropdown should size from content, got {:?}",
        panel.layout.border_rect
    );
}

#[test]
fn focused_display_contents_dropdown_relayouts_incrementally() {
    let mut doc = parse_and_layout(
        r#"<html><head><style>
            .nav { width: 500px; }
            .tab { position: relative; width: 240px; min-height: 32px; }
            x-menu { display: contents; }
            x-menu:not(:focus-within) [slot=dropdown] { display: none; }
            button { display: block; width: 80px; height: 24px; }
            [slot=dropdown] {
                position: absolute;
                left: 0;
                right: 0;
                top: 24px;
                display: block;
                padding: 12px;
                border: 1px solid black;
            }
            .panel-content { display: grid; grid-template-columns: repeat(2, 1fr); gap: 8px; }
        </style></head><body>
            <div class="nav">
                <div class="tab">
                    <x-menu>
                        <button id="trigger">HTML</button>
                        <div id="panel" slot="dropdown">
                            <div id="content" class="panel-content">
                                <p>HTML reference</p><p>Markup languages</p>
                            </div>
                        </div>
                    </x-menu>
                </div>
            </div>
        </body></html>"#,
    );

    let trigger_id = crate::dom::query_selector(&doc.root, "#trigger")
        .map(|n| n.node_id)
        .unwrap();
    doc.focused_box = trigger_id;
    doc.keyboard_focus = false;
    doc.stylesheet.rebuild_index();
    apply_cascade_vp(
        &mut doc.root,
        &doc.stylesheet,
        None,
        16.0,
        doc.viewport_w,
        doc.viewport_h,
        doc.focused_box,
        false,
    );

    let mut engine = LayoutEngine::new();
    engine.viewport_w = 800.0;
    engine.viewport_h = 600.0;
    engine.layout(&mut doc, 800.0);

    let panel = crate::dom::query_selector(&doc.root, "#panel").unwrap();
    let content = crate::dom::query_selector(&doc.root, "#content").unwrap();
    assert_eq!(panel.style.box_.display, Display::Block);
    assert!(
        panel.layout.border_rect.w >= 230.0 && panel.layout.border_rect.h > 24.0,
        "incrementally revealed dropdown should be laid out, got {:?}",
        panel.layout.border_rect
    );
    assert!(
        content.layout.border_rect.w > 0.0 && content.layout.border_rect.h > 0.0,
        "revealed dropdown descendants should not keep stale zero boxes, got {:?}",
        content.layout.border_rect
    );
}

#[test]
fn empty_content_after_pseudo_with_size_gets_layout_box() {
    let doc = parse_and_layout(
        r#"<html><head><style>
            button::after {
                content: "";
                display: inline-block;
                width: 20px;
                height: 12px;
            }
        </style></head><body><button id="trigger">HTML</button></body></html>"#,
    );

    let button = crate::dom::query_selector(&doc.root, "#trigger").unwrap();
    let after = button
        .children
        .iter()
        .find(|child| child.tag == "::after")
        .expect("button should have an ::after pseudo box");
    assert!(
        after.layout.border_rect.w >= 19.0 && after.layout.border_rect.h >= 11.0,
        "sized empty-content pseudo should create a box, got {:?}",
        after.layout.border_rect
    );
}

// ── 7. text inputs always show :focus-visible even on mouse click ─────────────

#[test]
fn mouse_focused_text_input_shows_outline() {
    // <input type="text"> is a text-entry control: :focus-visible must match
    // even when keyboard_focus=false (mouse click).
    let mut doc = parse_and_layout("<html><body><input type=\"text\" id=inp></body></html>");
    let inp_id = crate::dom::query_selector(&doc.root, "#inp")
        .map(|n| n.node_id)
        .unwrap();
    doc.focused_box = inp_id;
    doc.keyboard_focus = false;
    doc.stylesheet.rebuild_index();
    apply_cascade_vp(
        &mut doc.root,
        &doc.stylesheet,
        None,
        16.0,
        doc.viewport_w,
        doc.viewport_h,
        doc.focused_box,
        false,
    );

    let inp = crate::dom::query_selector(&doc.root, "#inp").unwrap();
    assert!(
        inp.style.border.outline_width.resolve(ComputedStyle::INITIAL_FONT_SIZE_PX, 0.0, ComputedStyle::INITIAL_FONT_SIZE_PX) > 0.0,
        "mouse-focused text input must still get :focus-visible outline"
    );
}

#[test]
fn mouse_focused_button_no_outline() {
    // <button> is not text-entry: no :focus-visible on mouse click.
    let mut doc = parse_and_layout("<html><body><button id=btn>Click</button></body></html>");
    let btn_id = crate::dom::query_selector(&doc.root, "#btn")
        .map(|n| n.node_id)
        .unwrap();
    doc.focused_box = btn_id;
    doc.keyboard_focus = false;
    doc.stylesheet.rebuild_index();
    apply_cascade_vp(
        &mut doc.root,
        &doc.stylesheet,
        None,
        16.0,
        doc.viewport_w,
        doc.viewport_h,
        doc.focused_box,
        false,
    );

    let btn = crate::dom::query_selector(&doc.root, "#btn").unwrap();
    assert_eq!(
        btn.style.border.outline_style,
        BorderStyle::None,
        "mouse-focused button must NOT show :focus-visible outline"
    );
}

// ── 8. contenteditable included in tab order ──────────────────────────────────

#[test]
fn contenteditable_is_focusable() {
    let mut doc = parse_and_layout(
        "<html><body><div id=ed contenteditable=\"true\">Edit me</div></body></html>",
    );
    doc.focus_next();
    let ed_id = crate::dom::query_selector(&doc.root, "#ed")
        .map(|n| n.node_id)
        .unwrap();
    assert_eq!(
        doc.focused_box, ed_id,
        "contenteditable must be in tab order"
    );
}

// ── 8. display:none elements skipped ─────────────────────────────────────────

#[test]
fn display_none_element_skipped_in_tab_order() {
    let mut doc = parse_and_layout(
        "<html><head><style>#hidden { display: none; }</style></head>\
         <body><button id=hidden>Hidden</button><button id=vis>Visible</button></body></html>",
    );
    doc.focus_next();
    let vis_id = crate::dom::query_selector(&doc.root, "#vis")
        .map(|n| n.node_id)
        .unwrap();
    assert_eq!(
        doc.focused_box, vis_id,
        "display:none button must not be in tab order"
    );
}
