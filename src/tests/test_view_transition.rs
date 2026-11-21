//! View transitions (css-view-transitions-1): capture, the pseudo-element
//! tree's cascade and animations, and the view transition layer.

use crate::dom::view_transition::{VtEnd, VtPhase};
use crate::frame::inset_animation_work_tests::Clock;
use crate::renderer::Renderer;
use tiny_skia::Pixmap;

fn pixel(pm: &Pixmap, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * pm.width() + x) * 4) as usize;
    let d = pm.data();
    [d[i], d[i + 1], d[i + 2], d[i + 3]]
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];

/// Loads `html` at 200×100, renders it, starts a transition and captures
/// the old state.
fn started(html: &str) -> (Renderer, crate::types::Document, Pixmap) {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let mut pm = Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    doc.start_view_transition(Vec::new());
    assert_eq!(renderer.capture_view_transition_old(&mut doc), None);
    (renderer, doc, pm)
}

const MOVING: &str = "<style>html { view-transition-name: none } body { margin: 0; background: white }\
    #t { position: absolute; left: 0; top: 0; width: 50px; height: 50px; background: red; view-transition-name: t }\
    html::view-transition-group(t) { animation: unset }\
    html::view-transition-old(t) { animation: unset; opacity: 1 }\
    html::view-transition-new(t) { animation: unset; opacity: 0 }</style><div id=t></div>";

#[test]
fn document_viewport_capture_respects_the_image_area_limit() {
    const HTML: &str = "<!doctype html><style>body { background: red; margin: 0 }</style>";
    let mut renderer = Renderer::new();
    let mut oversized = renderer.load_html_vp(HTML, 40_000.0, 40_000.0);
    let (id, preempted) = oversized.start_view_transition(Vec::new());
    assert!(preempted.is_none());
    assert_eq!(
        renderer.capture_view_transition_old(&mut oversized),
        Some(VtEnd::Skipped(id, "InvalidStateError")),
    );
    assert!(oversized.active_view_transition().is_none());
    assert!(!oversized.rendering_suppressed_for_view_transition());

    let mut ordinary = renderer.load_html_vp(HTML, 160.0, 90.0);
    let (id, _) = ordinary.start_view_transition(Vec::new());
    assert_eq!(renderer.capture_view_transition_old(&mut ordinary), None);
    let state = ordinary.active_view_transition().unwrap();
    assert_eq!(state.id, id);
    assert_eq!(state.phase, VtPhase::UpdateCallbackCalled);
    let held = state.suppressed_frame.as_ref().unwrap();
    assert_eq!((held.width, held.height), (160, 90));
    assert!(ordinary.rendering_suppressed_for_view_transition());
}

#[test]
fn active_view_transition_cascade_settles_before_old_capture_and_after_skip() {
    let html = "<style>
        html { view-transition-name: none }
        #subject { width: 25px; height: 25px; color: red }
        html:active-view-transition #subject { width: 40px; color: green; view-transition-name: sample }
        html:active-view-transition #subject:hover { color: blue }
        @scope (html:active-view-transition) { #subject { height: 35px } }
        </style><div id=subject></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let subject = doc.get_element_by_id("subject").unwrap();
    assert_eq!(doc.computed_style_property(subject, "width"), "25px");

    doc.start_view_transition(Vec::new());
    assert_eq!(renderer.capture_view_transition_old(&mut doc), None);
    let active = doc.active_view_transition().unwrap();
    assert_eq!(active.named.len(), 1);
    assert_eq!(active.named[0].name, "sample");
    assert_eq!(active.named[0].old_image.as_ref().map(|image| (image.width, image.height)),
        Some((40, 35)));
    assert_eq!(doc.computed_style_property(subject, "color"), "rgb(0, 128, 0)");

    assert_eq!(doc.activate_view_transition(), None);
    doc.hovered_box = subject;
    doc.hover_changed = true;
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.computed_style_property(subject, "color"), "rgb(0, 0, 255)");
    assert_eq!(doc.computed_style_property(subject, "width"), "40px");

    assert!(doc.skip_view_transition("AbortError").is_some());
    assert_eq!(doc.computed_style_property(subject, "width"), "25px");
    assert_eq!(doc.computed_style_property(subject, "color"), "rgb(255, 0, 0)");
}

#[test]
fn document_transition_capture_respects_scope_boundaries_after_the_update() {
    for (display, authored_scope, initial_scope) in [
        ("block", "view-transition-scope: all", "all"),
        ("contents", "", "none"),
    ] {
        let html = format!("<style>
            html {{ view-transition-name: root; {authored_scope} }}
            #outside {{ view-transition-name: outside }}
            #boundary {{ display: {display}; view-transition-name: boundary; view-transition-class: grouped }}
            #inside {{ view-transition-name: inside }}
            #boundary.closed {{ view-transition-scope: ALL }}
            div {{ min-height: 10px }}
            </style><div id=outside></div><div id=boundary><div id=inside></div></div>");
        let (mut renderer, mut doc, _) = started(&html);
        let root = doc.document_element().unwrap();
        let boundary = doc.get_element_by_id("boundary").unwrap();
        assert_eq!(doc.computed_style_property(root, "view-transition-scope"), "all");
        assert_eq!(doc.computed_style_property(boundary, "view-transition-scope"), "none");
        let old = doc.active_view_transition().unwrap();
        assert!(old.named.iter().any(|capture| capture.name == "inside" && capture.old.is_some()));
        assert!(old.named.iter().any(|capture| capture.name == "root" && capture.old.is_some()));

        doc.set_attribute(boundary, "class", "closed");
        doc.update_computed_style(renderer.layout_engine());
        assert_eq!(doc.computed_style_property(boundary, "view-transition-scope"), "all");
        assert_eq!(doc.computed_style_property(boundary, "view-transition-class"), "grouped");
        assert_eq!(doc.activate_view_transition(), None);
        let active = doc.active_view_transition().unwrap();
        let mut names: Vec<_> = active.named.iter()
            .filter(|capture| capture.has_new_capture()).map(|capture| capture.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["outside", "root"], "{display}");
        assert!(doc.skip_view_transition("AbortError").is_some());
        assert_eq!(doc.computed_style_property(root, "view-transition-scope"), initial_scope);
    }
}

#[test]
fn scoped_capture_discovery_uses_its_own_root_and_generated_names() {
    use crate::dom::view_transition::{CaptureName, CaptureSubject};
    let html = "<style>
        html { view-transition-name:none }
        .owner { view-transition-name:owner; view-transition-scope:all }
        .child { view-transition-name:shared }
        .generated { view-transition-name:match-element }
        .boundary { view-transition-name:boundary; view-transition-scope:all }
        .hidden { view-transition-name:hidden }
        div { min-height:8px }
        </style><div id=left class=owner><div class=child></div><div id=first class=generated></div>
        <div class=boundary><div class=hidden></div></div></div>
        <div id=right class=owner><div class=child></div><div id=second class=generated></div></div>";
    let (_, doc, _) = started(html);
    assert!(doc.active_view_transition().unwrap().named.is_empty());
    for (owner, generated, transition) in [("left", "first", 701), ("right", "second", 702)] {
        let owner = doc.get_element_by_id(owner).unwrap();
        let generated = doc.get_element_by_id(generated).unwrap();
        let captures = doc.discover_view_transition_captures(Some(owner), Some(transition)).unwrap();
        assert_eq!(captures.len(), 3);
        assert!(captures.iter().any(|capture| capture.subject == CaptureSubject::Element(owner)
            && capture.name == CaptureName::Authored("owner".into())));
        assert!(captures.iter().any(|capture| capture.name == CaptureName::Authored("shared".into())));
        let generated = CaptureSubject::Element(generated);
        assert!(captures.iter().any(|capture| capture.subject == generated
            && capture.name == CaptureName::Local { transition, subject: generated }));
    }
}

#[test]
fn scoped_transition_owner_requires_a_rendered_containable_box() {
    let html = "<style>
        html { view-transition-name:none }
        #contents { display:contents }
        #hidden { display:none }
        #skipped { content-visibility:hidden }
        #atomic { display:inline-block; width:0; height:0; transform:scale(0) }
        </style><span id=inline>inline</span><div id=contents><div id=ordinary></div></div>
        <div id=hidden><div id=hiddenChild></div></div><div id=skipped><div id=skippedChild></div></div>
        <div id=atomic></div><table id=table><caption id=caption>caption</caption>
        <tr id=row><td id=cell>cell</td></tr></table>";
    let (mut renderer, mut doc, _) = started(html);
    for (name, eligible) in [("inline", false), ("contents", false), ("ordinary", true),
        ("hidden", false), ("hiddenChild", false), ("skippedChild", false), ("atomic", true),
        ("table", true), ("row", false), ("cell", true), ("caption", true)]
    {
        let id = doc.get_element_by_id(name).unwrap();
        let capture = doc.discover_view_transition_captures(Some(id), Some(701));
        if eligible {
            assert!(capture.is_ok(), "{name}");
        } else {
            assert_eq!(capture.err().as_deref(), Some("InvalidStateError"), "{name}");
        }
    }
    let detached = doc.create_element("div");
    assert_eq!(doc.discover_view_transition_captures(Some(detached), Some(701)).err().as_deref(),
        Some("InvalidStateError"));

    let owner = doc.get_element_by_id("ordinary").unwrap();
    doc.set_attribute(owner, "style", "display: inline");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.discover_view_transition_captures(Some(owner), Some(701)).err().as_deref(),
        Some("InvalidStateError"));
}

#[test]
fn renderer_element_activation_settles_document_root_alias_layout() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp("<!doctype html><style>
        html { view-transition-name:none }
        #target { width:10px; height:10px; view-transition-name:tile }
        </style><div id=target></div>", 100.0, 80.0);
    let owner = doc.document_element().unwrap();
    let target = doc.get_element_by_id("target").unwrap();
    let (id, _) = doc.start_element_view_transition(owner, vec![]);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);
    doc.set_attribute(target, "style", "width:35px");
    assert_eq!(renderer.activate_element_view_transition(&mut doc, owner, 0), None);
    assert_eq!(doc.active_view_transition().unwrap().phase, VtPhase::UpdateCallbackCalled);
    assert_eq!(renderer.activate_element_view_transition(&mut doc, owner, id), None);
    let state = doc.active_view_transition().unwrap();
    assert_eq!(state.phase, VtPhase::Animating);
    assert_eq!(state.named[0].old.as_ref().unwrap().width, 10.0);
    assert_eq!(state.named[0].new.as_ref().unwrap().width, 35.0);
}

#[test]
fn hidden_document_start_rejects_without_replacing_held_state() {
    let (_, mut doc, _) = started("<!doctype html><div>Visible</div>");
    let previous = doc.active_view_transition().unwrap().id;
    let changes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let observed = changes.clone();
    doc.add_event_listener(crate::dom::events::WINDOW_TARGET, "visibilitychange", Box::new(move |event, doc| {
        assert_eq!(event.target, doc.document_node());
        assert!(event.is_trusted && event.bubbles && !event.cancelable);
        observed.lock().unwrap().push(doc.document_hidden());
    }), crate::dom::events::ListenerOptions::default());

    doc.set_document_visibility(true);
    doc.set_document_visibility(true);
    assert_eq!(doc.visibility_state(), "hidden");
    let (id, skipped) = doc.start_view_transition(vec![]);
    assert_eq!(skipped, Some(VtEnd::Skipped(id, "InvalidStateError")));
    assert_eq!(doc.active_view_transition().unwrap().id, previous);
    assert_eq!(doc.process_view_transition_visibility_change(),
        Some(VtEnd::Skipped(previous, "InvalidStateError")));
    assert!(doc.active_view_transition().is_none());
    assert_eq!(doc.process_view_transition_visibility_change(), None);

    doc.set_document_visibility(false);
    assert_eq!(doc.visibility_state(), "visible");
    assert_eq!(*changes.lock().unwrap(), [true, false]);
    let (id, skipped) = doc.start_view_transition(vec![]);
    assert_eq!(skipped, None);
    assert_eq!(doc.active_view_transition().unwrap().id, id);
}

#[test]
fn element_view_transition_states_are_owned_and_cleared_independently() {
    let html = "<style>html { view-transition-name:none }
        .panel { width:30px; height:20px }</style>
        <div id=left class=panel></div><div id=right class=panel></div><span id=inline>inline</span>";
    let (_, mut doc, _) = started(html);
    let root = doc.document_element().unwrap();
    let left = doc.get_element_by_id("left").unwrap();
    let right = doc.get_element_by_id("right").unwrap();
    let invalid = doc.get_element_by_id("inline").unwrap();
    let previous_document = doc.active_view_transition().unwrap().id;
    assert!(doc.scoped_view_transitions.is_none());
    let (document, skipped) = doc.start_element_view_transition(root, vec!["document".into()]);
    assert_eq!(skipped, Some(VtEnd::Skipped(previous_document, "AbortError")));
    assert_eq!(doc.active_element_view_transition(root).unwrap().id, document);
    let (invalid, skipped) = doc.start_element_view_transition(invalid, Vec::new());
    assert_eq!(skipped, Some(VtEnd::Skipped(invalid, "InvalidStateError")));
    assert!(doc.scoped_view_transitions.is_none());

    let (first, skipped) = doc.start_element_view_transition(left, vec!["left".into()]);
    assert_eq!(skipped, None);
    let (second, skipped) = doc.start_element_view_transition(right, vec!["right".into()]);
    assert_eq!(skipped, None);
    assert_ne!(first, second);
    assert_eq!(doc.active_element_view_transition(left).unwrap().initial_size, (30.0, 20.0));
    assert_eq!(doc.active_element_view_transition(right).unwrap().types, ["right"]);
    let (replacement, skipped) = doc.start_element_view_transition(left, vec!["replacement".into()]);
    assert_eq!(skipped, Some(VtEnd::Skipped(first, "AbortError")));
    assert_eq!(doc.active_element_view_transition(left).unwrap().id, replacement);
    assert_eq!(doc.active_element_view_transition(right).unwrap().id, second);
    assert_eq!(doc.skip_element_view_transition(left, first, "AbortError"), None);
    assert_eq!(doc.revalidate_element_view_transition(left, replacement), None);

    let clone = doc.clone();
    assert!(clone.active_view_transition().is_none());
    assert!(clone.scoped_view_transitions.is_none());
    assert_eq!(doc.active_element_view_transition(left).unwrap().id, replacement);
    assert_eq!(doc.skip_element_view_transition(left, replacement, "AbortError"),
        Some(VtEnd::Skipped(replacement, "AbortError")));
    assert!(doc.active_element_view_transition(left).is_none());
    assert_eq!(doc.active_element_view_transition(right).unwrap().id, second);

    doc.remove_child(right);
    assert_eq!(doc.revalidate_element_view_transition(right, second),
        Some(VtEnd::Skipped(second, "InvalidStateError")));
    assert!(doc.scoped_view_transitions.is_none());
    assert_eq!(doc.active_view_transition().unwrap().id, document);
}

#[test]
fn scoped_view_transition_layout_containment_reaches_projection_and_clears_on_exit() {
    let html = "<style>
        html { view-transition-name:none }
        body { margin:0 }
        #host { margin-left:100px }
        #scope { width:50px; height:50px }
        #abs { position:absolute; left:10px; top:0; width:8px; height:8px }
        </style><div id=host><template shadowrootmode=open><slot></slot></template>
        <div id=scope><div id=abs></div></div></div>";
    let (mut renderer, mut doc, _) = started(html);
    let host = doc.get_element_by_id("host").unwrap();
    let owner = doc.get_element_by_id("scope").unwrap();
    let abs = doc.get_element_by_id("abs").unwrap();
    assert!(!doc.projected_render_copy(owner).unwrap().has_layout_containment());
    assert_eq!(doc.get_bounding_client_rect(abs).unwrap().x, 10.0);

    let (id, skipped) = doc.start_element_view_transition(owner, Vec::new());
    assert_eq!(skipped, None);
    doc.update_computed_style(renderer.layout_engine());
    assert!(doc.projected_render_copy(owner).unwrap().has_layout_containment());
    assert_eq!(doc.get_bounding_client_rect(abs).unwrap().x, 110.0);
    assert_eq!(doc.computed_style_property(owner, "contain"), "none");

    assert!(doc.set_shadow_inner_html(host, "<section><slot></slot></section>"));
    doc.update_computed_style(renderer.layout_engine());
    assert!(doc.projected_render_copy(owner).unwrap().has_layout_containment());
    assert_eq!(doc.get_bounding_client_rect(abs).unwrap().x, 110.0);

    assert_eq!(doc.skip_element_view_transition(owner, id, "AbortError"),
        Some(VtEnd::Skipped(id, "AbortError")));
    doc.update_computed_style(renderer.layout_engine());
    assert!(!doc.projected_render_copy(owner).unwrap().has_layout_containment());
    assert_eq!(doc.get_bounding_client_rect(abs).unwrap().x, 10.0);
}

#[test]
fn skipped_scoped_owner_loses_containment_while_its_slot_fallback_is_parked() {
    let html = "<div id=host><template shadowrootmode=open>
        <slot><div id=fallback></div></slot></template></div>";
    let (_, mut doc, _) = started(html);
    let host = doc.get_element_by_id("host").unwrap();
    let owner = doc.shadow_query_selector(host, "#fallback").unwrap();
    let (id, skipped) = doc.start_element_view_transition(owner, Vec::new());
    assert_eq!(skipped, None);
    assert!(doc.find_webcore(owner).unwrap().has_layout_containment());

    let assigned = doc.create_element("span");
    doc.append_child(host, assigned);
    assert_eq!(doc.revalidate_element_view_transition(owner, id),
        Some(VtEnd::Skipped(id, "InvalidStateError")));
    doc.remove_child(assigned);
    doc.flush_standalone_computed_style();
    assert!(!doc.find_webcore(owner).unwrap().has_layout_containment());
}

/// An element owner's capture keeps its own image and local name namespace.
#[test]
fn element_owned_old_captures_are_isolated() {
    use crate::dom::view_transition::VtImage;

    let html = "<style>
        html { view-transition-name:none }
        body { margin:0; background:white }
        .owner { width:40px; height:30px; view-transition-name:none }
        .named { height:12px; view-transition-name:item }
        #first { background:red }
        #second { background:blue }
        </style><div id=first class=owner><div class=named></div></div>
        <div id=second class=owner><div class=named></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let first = doc.get_element_by_id("first").unwrap();
    let second = doc.get_element_by_id("second").unwrap();
    let (first_id, _) = doc.start_element_view_transition(first, Vec::new());
    let (second_id, _) = doc.start_element_view_transition(second, Vec::new());
    let (document_id, _) = doc.start_view_transition(Vec::new());

    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, first, second_id), None);
    assert_eq!(doc.active_element_view_transition(first).unwrap().phase, VtPhase::PendingCapture);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, first, first_id), None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, second, second_id), None);

    let at = |image: &VtImage, x: usize, y: usize| -> [u8; 4] {
        let offset = (y * image.width as usize + x) * 4;
        image.pixels[offset..offset + 4].try_into().unwrap()
    };
    for (owner, id, color) in [(first, first_id, RED), (second, second_id, BLUE)] {
        let state = doc.active_element_view_transition(owner).unwrap();
        assert_eq!(state.id, id);
        assert_eq!(state.phase, VtPhase::UpdateCallbackCalled);
        assert_eq!(state.initial_size, (40.0, 30.0));
        assert_eq!(state.named.len(), 1);
        assert_eq!(state.named[0].name, "item");
        let image = state.suppressed_frame.as_ref().unwrap();
        assert_eq!((image.width, image.height), (40, 30));
        assert_eq!(at(image, 10, 10), color);
    }

    assert_eq!(doc.active_view_transition().unwrap().phase, VtPhase::PendingCapture);
    let root = doc.root_element_id().unwrap();
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, root, document_id), None);
    let state = doc.active_view_transition().unwrap();
    assert_eq!(state.phase, VtPhase::UpdateCallbackCalled);
    assert_eq!(state.initial_size, (200.0, 100.0));
    assert!(state.named.is_empty());
    assert_eq!(at(state.suppressed_frame.as_ref().unwrap(), 100, 10), WHITE);
}

#[test]
fn scoped_and_document_old_captures_use_projected_owner_geometry() {
    let html = "<style>
        html { view-transition-name:none }
        body { margin:0 } #host { margin:11px 0 0 25px }
        #owner { width:32px; height:19px; background:red; view-transition-name:owner }
        </style><div id=host><template shadowrootmode=open><slot></slot></template>
        <div id=owner></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let owner = doc.get_element_by_id("owner").unwrap();
    let (id, skipped) = doc.start_element_view_transition(owner, Vec::new());
    assert_eq!(skipped, None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);
    let state = doc.active_element_view_transition(owner).unwrap();
    assert_eq!(state.phase, VtPhase::UpdateCallbackCalled);
    assert_eq!(state.initial_size, (32.0, 19.0));
    let assert_snapshot = |state: &crate::dom::view_transition::ViewTransitionState, origin| {
        assert_eq!(state.named.len(), 1);
        let capture = &state.named[0];
        assert_eq!(capture.name, "owner");
        let geometry = capture.old.as_ref().unwrap();
        assert_eq!((geometry.width, geometry.height), (32.0, 19.0));
        assert_eq!([geometry.transform[4], geometry.transform[5]], origin);
        let image = capture.old_image.as_ref().unwrap();
        assert_eq!((image.width, image.height), (32, 19));
        let offset = (6 * image.width as usize + 8) * 4;
        assert_eq!(&image.pixels[offset..offset + 4], &RED);
    };
    assert_snapshot(state, [0.0, 0.0]);

    assert_eq!(doc.skip_element_view_transition(owner, id, "AbortError"), Some(VtEnd::Skipped(id, "AbortError")));
    doc.start_view_transition(Vec::new());
    assert_eq!(renderer.capture_view_transition_old(&mut doc), None);
    assert_snapshot(doc.active_view_transition().unwrap(), [25.0, 11.0]);
}

#[test]
fn duplicate_old_capture_names_skip_only_their_element_owner() {
    let html = "<style>
        .owner { width:30px; height:20px }
        .name { view-transition-name:duplicate; width:5px; height:5px }
        </style><div id=first class=owner><div class=name></div><div class=name></div></div>
        <div id=second class=owner><div class=name></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let first = doc.get_element_by_id("first").unwrap();
    let second = doc.get_element_by_id("second").unwrap();
    let (first_id, _) = doc.start_element_view_transition(first, Vec::new());
    let (second_id, _) = doc.start_element_view_transition(second, Vec::new());
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, first, first_id),
        Some(VtEnd::Skipped(first_id, "InvalidStateError")));
    assert!(doc.active_element_view_transition(first).is_none());
    assert!(!doc.find_webcore(first).unwrap().has_layout_containment());
    assert_eq!(doc.active_element_view_transition(second).unwrap().id, second_id);

    doc.remove_child(second);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, second, second_id),
        Some(VtEnd::Skipped(second_id, "InvalidStateError")));
    assert!(doc.active_element_view_transition(second).is_none());
    assert!(!doc.find_webcore(second).unwrap().has_layout_containment());
}

#[test]
fn scoped_capture_holds_intrinsic_size_and_sibling_offset_during_update() {
    let html = "<!doctype html><style>
        body { margin:0 }
        #owner { width:fit-content; padding:2px; border:1px solid black }
        #child { width:30px; height:20px }
        #sibling { width:10px; height:10px }
        </style><div id=owner><div id=child></div></div><div id=sibling></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let owner = doc.get_element_by_id("owner").unwrap();
    let child = doc.get_element_by_id("child").unwrap();
    let sibling = doc.get_element_by_id("sibling").unwrap();
    let coordinates = |doc: &crate::types::Document| {
        let owner = doc.get_bounding_client_rect(owner).unwrap();
        let sibling = doc.get_bounding_client_rect(sibling).unwrap();
        (owner.w, owner.h, sibling.y)
    };

    assert_eq!(coordinates(&doc), (36.0, 26.0, 26.0));
    let (id, skipped) = doc.start_element_view_transition(owner, Vec::new());
    assert_eq!(skipped, None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);
    assert_eq!(doc.active_element_view_transition(owner).unwrap().phase, VtPhase::UpdateCallbackCalled);
    assert_eq!(coordinates(&doc), (36.0, 26.0, 26.0));

    doc.remove_child(child);
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(coordinates(&doc), (36.0, 26.0, 26.0));
    assert_eq!(doc.computed_style_property(owner, "contain"), "none");
    assert_eq!(doc.computed_style_property(owner, "contain-intrinsic-size"), "none");

    assert_eq!(doc.skip_element_view_transition(owner, id, "AbortError"), Some(VtEnd::Skipped(id, "AbortError")));
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(coordinates(&doc), (6.0, 6.0, 6.0));
}

#[test]
fn projected_grid_transition_hold_clears_on_callback_revalidation_and_replacement() {
    let html = "<!doctype html><style>
        body { margin:0 }
        #owner { display:grid; width:fit-content }
        #child { width:35px; height:21px }
        </style><div id=host><template shadowrootmode=open><slot></slot></template>
        <div id=owner><div id=child></div></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let host = doc.get_element_by_id("host").unwrap();
    let owner = doc.get_element_by_id("owner").unwrap();
    let child = doc.get_element_by_id("child").unwrap();
    let dimensions = |doc: &crate::types::Document| {
        let rect = doc.get_bounding_client_rect(owner).unwrap();
        (rect.w, rect.h)
    };
    let assert_hold = |doc: &crate::types::Document, expected: Option<(f32, f32)>| {
        let light = doc.get_node(host).unwrap().children.iter().find(|node| node.node_id == owner).unwrap();
        let projected = doc.projected_render_copy(owner).unwrap();
        for node in [light, projected] {
            assert_eq!(node.has_scoped_view_transition_intrinsic_hold(), expected.is_some());
            assert_eq!(node.layout.rare_geometry.as_ref().and_then(|rare| rare.scoped_view_transition_intrinsic_size), expected);
        }
    };
    assert_eq!(dimensions(&doc), (35.0, 21.0));
    let (original, skipped) = doc.start_element_view_transition(owner, Vec::new());
    assert_eq!(skipped, None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, original), None);
    assert!(doc.set_shadow_inner_html(host, "<section><slot></slot></section>"));
    doc.remove_child(child);
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(dimensions(&doc), (35.0, 21.0));
    assert_hold(&doc, Some((35.0, 21.0)));

    let independent = doc.clone();
    assert_eq!(independent.find_webcore(owner).unwrap().scoped_view_transition_intrinsic_size(), None);
    let snapshot = doc.clone_for_geometry();
    assert_eq!(snapshot.find_webcore(owner).unwrap().scoped_view_transition_intrinsic_size(), Some((35.0, 21.0)));

    assert_eq!(doc.revalidate_element_view_transition(owner, original), None);
    assert_hold(&doc, None);
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(dimensions(&doc), (0.0, 0.0));
    assert!(doc.projected_render_copy(owner).unwrap().has_layout_containment());

    doc.append_child(owner, child);
    let (replacement, skipped) = doc.start_element_view_transition(owner, Vec::new());
    assert_eq!(skipped, Some(VtEnd::Skipped(original, "AbortError")));
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, replacement), None);
    assert_eq!(doc.skip_element_view_transition(owner, original, "AbortError"), None);
    assert_hold(&doc, Some((35.0, 21.0)));

    doc.set_attribute(child, "style", "width:0; height:0");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(dimensions(&doc), (35.0, 21.0));
    let (latest, skipped) = doc.start_element_view_transition(owner, Vec::new());
    assert_eq!(skipped, Some(VtEnd::Skipped(replacement, "AbortError")));
    assert_hold(&doc, None);
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(dimensions(&doc), (0.0, 0.0));
    assert_eq!(doc.active_element_view_transition(owner).unwrap().id, latest);
    assert!(doc.projected_render_copy(owner).unwrap().has_layout_containment());
}

#[test]
fn scoped_held_size_respects_constraints_and_positioned_descendant_release() {
    let html = "<!doctype html><style>
        body { margin:0 }
        #host { margin-left:30px }
        #owner { width:max-content; min-width:18px; max-width:32px; min-height:12px; max-height:22px }
        #child { width:30px; height:20px }
        .positioned { right:0; bottom:0; width:5px; height:4px }
        #abs { position:absolute }
        #fixed { position:fixed }
        </style><div id=host><div id=owner><div id=child></div>
        <div id=abs class=positioned></div><div id=fixed class=positioned></div></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let owner = doc.get_element_by_id("owner").unwrap();
    let child = doc.get_element_by_id("child").unwrap();
    let abs = doc.get_element_by_id("abs").unwrap();
    let fixed = doc.get_element_by_id("fixed").unwrap();
    let owner_size = |doc: &crate::types::Document| {
        let rect = doc.get_bounding_client_rect(owner).unwrap();
        (rect.w, rect.h)
    };
    let assert_positioned = |doc: &crate::types::Document, expected| {
        for id in [abs, fixed] {
            let rect = doc.get_bounding_client_rect(id).unwrap();
            assert_eq!((rect.x, rect.y), expected);
        }
    };

    let (id, skipped) = doc.start_element_view_transition(owner, Vec::new());
    assert_eq!(skipped, None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);
    assert_eq!(owner_size(&doc), (30.0, 20.0));
    assert_positioned(&doc, (55.0, 16.0));

    doc.remove_child(child);
    doc.set_attribute(owner, "style", "max-width:24px; max-height:16px");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(owner_size(&doc), (24.0, 16.0));
    assert_positioned(&doc, (49.0, 12.0));

    assert_eq!(doc.revalidate_element_view_transition(owner, id), None);
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(owner_size(&doc), (18.0, 12.0));
    assert_positioned(&doc, (43.0, 8.0));

    assert_eq!(doc.skip_element_view_transition(owner, id, "AbortError"), Some(VtEnd::Skipped(id, "AbortError")));
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(owner_size(&doc), (18.0, 12.0));
    assert_positioned(&doc, (195.0, 96.0));
}

#[test]
fn scoped_capture_holds_old_subtree_pixels_under_updated_siblings() {
    let html = "<!doctype html><style>
        body { margin:0; background:white }
        #owner { position:relative; width:30px; height:20px; background:red; outline:2px solid black }
        #owner.updated { width:15px; background:green; outline:1px solid blue }
        #sibling { position:absolute; z-index:2; top:10px; left:10px; width:10px; height:8px; background:blue }
        #sibling.updated { background:yellow }
        </style><div id=owner></div><div id=sibling></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let mut surface = Pixmap::new(200, 100).unwrap();
    let owner = doc.get_element_by_id("owner").unwrap();
    let sibling = doc.get_element_by_id("sibling").unwrap();
    let black = [0, 0, 0, 255];
    let yellow = [255, 255, 0, 255];

    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 5, 5), RED);
    assert_eq!(pixel(&surface, 31, 5), black);
    assert_eq!(pixel(&surface, 14, 14), BLUE);

    let (id, skipped) = doc.start_element_view_transition(owner, Vec::new());
    assert_eq!(skipped, None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);
    doc.set_attribute(owner, "class", "updated");
    doc.set_attribute(sibling, "class", "updated");
    doc.update_computed_style(renderer.layout_engine());
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 5, 5), RED);
    assert_eq!(pixel(&surface, 25, 5), RED);
    assert_eq!(pixel(&surface, 31, 5), black);
    assert_eq!(pixel(&surface, 14, 14), yellow);

    assert_eq!(doc.skip_element_view_transition(owner, id, "AbortError"), Some(VtEnd::Skipped(id, "AbortError")));
    doc.update_computed_style(renderer.layout_engine());
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 5, 5), GREEN);
    assert_eq!(pixel(&surface, 25, 5), WHITE);
    assert_eq!(pixel(&surface, 31, 5), WHITE);
    assert_eq!(pixel(&surface, 14, 14), yellow);
}

#[test]
fn scoped_held_paint_keeps_its_old_local_transform() {
    let html = "<!doctype html><style>
        body { margin:0; background:white }
        #owner { width:20px; height:20px; background:red; transform:translateX(20px) }
        #owner.updated { background:green; transform:translateX(50px) }
        #sibling { position:absolute; top:0; left:85px; width:12px; height:12px; background:blue }
        #sibling.updated { background:green }
        </style><div id=owner></div><div id=sibling></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let mut surface = Pixmap::new(200, 100).unwrap();
    let owner = doc.get_element_by_id("owner").unwrap();
    let sibling = doc.get_element_by_id("sibling").unwrap();
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 25, 5), RED);
    assert_eq!(pixel(&surface, 55, 5), WHITE);

    let (id, skipped) = doc.start_element_view_transition(owner, Vec::new());
    assert_eq!(skipped, None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);
    doc.set_attribute(owner, "class", "updated");
    doc.set_attribute(sibling, "class", "updated");
    doc.update_computed_style(renderer.layout_engine());
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 5, 5), WHITE);
    assert_eq!(pixel(&surface, 25, 5), RED);
    assert_eq!(pixel(&surface, 45, 5), WHITE);
    assert_eq!(pixel(&surface, 55, 5), WHITE);
    assert_eq!(pixel(&surface, 90, 5), GREEN);

    assert_eq!(doc.skip_element_view_transition(owner, id, "AbortError"), Some(VtEnd::Skipped(id, "AbortError")));
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 25, 5), WHITE);
    assert_eq!(pixel(&surface, 55, 5), GREEN);
}

#[test]
fn an_outer_scope_captures_the_displayed_held_inner_scope() {
    let html = "<!doctype html><style>
        body { margin:0; background:white }
        #outer { width:50px; height:40px; background:red }
        #inner { width:20px; height:20px; background:blue }
        </style><div id=outer><div id=inner></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let mut surface = Pixmap::new(200, 100).unwrap();
    let outer = doc.get_element_by_id("outer").unwrap();
    let inner = doc.get_element_by_id("inner").unwrap();
    renderer.render(&mut doc, &mut surface, 1.0);

    let (inner_id, skipped) = doc.start_element_view_transition(inner, Vec::new());
    assert_eq!(skipped, None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, inner, inner_id), None);
    doc.set_attribute(inner, "style", "background:green");
    doc.update_computed_style(renderer.layout_engine());
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 5, 5), BLUE);

    let (outer_id, skipped) = doc.start_element_view_transition(outer, Vec::new());
    assert_eq!(skipped, None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, outer, outer_id), None);
    assert_eq!(doc.skip_element_view_transition(inner, inner_id, "AbortError"), Some(VtEnd::Skipped(inner_id, "AbortError")));
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 5, 5), BLUE);
    assert_eq!(pixel(&surface, 25, 5), RED);

    assert_eq!(doc.skip_element_view_transition(outer, outer_id, "AbortError"), Some(VtEnd::Skipped(outer_id, "AbortError")));
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 5, 5), GREEN);
}

#[test]
fn scoped_held_paint_follows_ancestor_scroll_clip_and_opacity() {
    let html = "<!doctype html><style>
        body { margin:0; background:white }
        #scroller { width:40px; height:25px; margin-left:10px; overflow:hidden; opacity:.5 }
        #before { height:10px }
        #after { height:50px }
        #owner { width:30px; height:20px; background:red; transform:translateX(20px) }
        #owner.updated { background:green; transform:translateX(10px) }
        </style><div id=scroller><div id=before></div><div id=owner></div><div id=after></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let mut surface = Pixmap::new(200, 100).unwrap();
    let owner = doc.get_element_by_id("owner").unwrap();
    let scroller = doc.get_element_by_id("scroller").unwrap();

    doc.element_scroll_to(scroller, 0.0, 4.0);
    assert_eq!(doc.element_scroll_top(scroller), 4.0);
    renderer.render(&mut doc, &mut surface, 1.0);
    let held_color = pixel(&surface, 35, 8);
    assert_eq!(held_color[0], 255);
    assert!((120..=135).contains(&held_color[1]));
    assert_eq!(held_color[1], held_color[2]);
    assert_eq!(pixel(&surface, 35, 3), WHITE);
    assert_eq!(pixel(&surface, 55, 8), WHITE);
    assert_eq!(pixel(&surface, 35, 26), WHITE);

    let (id, skipped) = doc.start_element_view_transition(owner, Vec::new());
    assert_eq!(skipped, None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);
    doc.set_attribute(owner, "class", "updated");
    doc.update_computed_style(renderer.layout_engine());
    doc.element_scroll_to(scroller, 0.0, 12.0);
    assert_eq!(doc.element_scroll_top(scroller), 12.0);
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 35, 3), held_color);
    assert_eq!(pixel(&surface, 35, 19), WHITE);
    assert_eq!(pixel(&surface, 55, 3), WHITE);
    assert_eq!(pixel(&surface, 25, 3), WHITE);

    assert_eq!(doc.skip_element_view_transition(owner, id, "AbortError"), Some(VtEnd::Skipped(id, "AbortError")));
    renderer.render(&mut doc, &mut surface, 1.0);
    let released_color = pixel(&surface, 25, 3);
    assert!(released_color[1] > released_color[0]);
    assert_eq!(pixel(&surface, 55, 3), WHITE);
}

#[test]
fn scoped_new_state_merges_names_after_releasing_intrinsic_size() {
    let html = "<style>
        body { margin:0 }
        #first { width:fit-content; view-transition-name:container; view-transition-group:contain }
        #second { view-transition-name:none }
        #leave { width:30px; height:20px; background:red; view-transition-name:leave }
        .stay { width:10px; height:10px; background:blue; view-transition-name:stay; view-transition-class:old-class }
        #first .stay.updated { view-transition-class:new-class }
        #enter { display:none; width:40px; height:15px; background:green; view-transition-name:enter }
        #enter.updated { display:block }
        </style><div id=first><div id=leave></div><div id=stay class=stay></div><div id=enter></div></div>
        <div id=second><div class=stay></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let first = doc.get_element_by_id("first").unwrap();
    let second = doc.get_element_by_id("second").unwrap();
    let leave = doc.get_element_by_id("leave").unwrap();
    let stay = doc.get_element_by_id("stay").unwrap();
    let enter = doc.get_element_by_id("enter").unwrap();
    let (first_id, _) = doc.start_element_view_transition(first, Vec::new());
    let (second_id, _) = doc.start_element_view_transition(second, Vec::new());
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, first, first_id), None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, second, second_id), None);
    let held_pixels = std::sync::Arc::downgrade(
        &doc.active_element_view_transition(first).unwrap().suppressed_frame.as_ref().unwrap().pixels,
    );

    doc.remove_child(leave);
    doc.set_attribute(stay, "class", "stay updated");
    doc.set_attribute(enter, "class", "updated");
    doc.update_computed_style(renderer.layout_engine());
    let held = doc.get_bounding_client_rect(first).unwrap();
    assert_eq!((held.w, held.h), (30.0, 30.0));
    assert_eq!(doc.capture_element_view_transition_new(first, second_id, renderer.layout_engine()), None);
    assert_eq!(doc.active_element_view_transition(first).unwrap().phase, VtPhase::UpdateCallbackCalled);
    assert_eq!(doc.capture_element_view_transition_new(first, first_id, renderer.layout_engine()), None);
    assert_eq!(doc.capture_element_view_transition_new(first, first_id, renderer.layout_engine()), None);

    let state = doc.active_element_view_transition(first).unwrap();
    assert_eq!(state.phase, VtPhase::NewStateCaptured);
    assert!(state.start.is_none());
    assert!(doc.scoped_view_transition_held_images().any(|(owner, id, image)|
        owner == first && id == first_id && std::ptr::eq(held_pixels.as_ptr(), std::sync::Arc::as_ptr(&image.pixels))));
    let group = state.named.iter().position(|capture| capture.name == "container").unwrap();
    let container = &state.named[group];
    let old = container.old.as_ref().unwrap();
    let new = container.new.as_ref().unwrap();
    assert_eq!((old.width, old.height), (30.0, 30.0));
    assert_eq!((new.width, new.height), (40.0, 25.0));
    assert!(doc.find_webcore(first).unwrap().has_layout_containment());
    assert!(!doc.find_webcore(first).unwrap().has_scoped_view_transition_intrinsic_hold());

    let lookup = |name| state.named.iter().find(|capture| capture.name == name).unwrap();
    let leaving = lookup("leave");
    assert!(leaving.old_image.is_some());
    assert_eq!(leaving.new_element, None);
    assert_eq!(leaving.group_parent, Some(group));
    let incoming = lookup("enter");
    assert!(incoming.old_image.is_none());
    assert_eq!(incoming.new_element, Some(enter));
    assert_eq!(incoming.group_parent, Some(group));
    let surviving = lookup("stay");
    assert!(surviving.old_image.is_some());
    assert_eq!(surviving.new_element, Some(stay));
    assert_eq!(surviving.classes, ["new-class"]);
    assert_eq!(surviving.group_parent, Some(group));
    assert!(state.pseudo_slot("stay").is_some());

    let unaffected = doc.active_element_view_transition(second).unwrap();
    assert_eq!(unaffected.phase, VtPhase::UpdateCallbackCalled);
    assert_eq!(unaffected.named[0].name, "stay");
    assert_eq!(unaffected.named[0].new_element, None);
    assert!(doc.find_webcore(second).unwrap().has_scoped_view_transition_intrinsic_hold());

    assert_eq!(doc.skip_element_view_transition(first, second_id, "AbortError"), None);
    assert!(held_pixels.upgrade().is_some());
    assert_eq!(doc.skip_element_view_transition(first, first_id, "AbortError"), Some(VtEnd::Skipped(first_id, "AbortError")));
    assert!(held_pixels.upgrade().is_none());
    assert!(doc.active_element_view_transition(first).is_none());
    assert!(!doc.find_webcore(first).unwrap().has_layout_containment());
    assert_eq!(doc.scoped_view_transition_held_images().map(|(owner, id, _)| (owner, id)).collect::<Vec<_>>(),
        [(second, second_id)]);
}

#[test]
fn nested_scope_cannot_take_an_existing_owners_participant() {
    let html = "<style>
        #outer, #inner { width:80px; height:32px; view-transition-name:none }
        #part { width:24px; height:16px; background:blue; view-transition-name:shared }
        ::view-transition-group(*) { animation-play-state:paused }
        </style><div id=outer><div id=inner><div id=part></div></div></div>";
    for expected_phase in [VtPhase::UpdateCallbackCalled, VtPhase::Animating] {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(html, 160.0, 100.0);
        let outer = doc.get_element_by_id("outer").unwrap();
        let inner = doc.get_element_by_id("inner").unwrap();
        let (outer_id, _) = doc.start_element_view_transition(outer, vec![]);
        assert_eq!(renderer.capture_element_view_transition_old(&mut doc, outer, outer_id), None);
        if expected_phase == VtPhase::Animating {
            assert_eq!(renderer.activate_element_view_transition(&mut doc, outer, outer_id), None);
        }
        let (inner_id, _) = doc.start_element_view_transition(inner, vec![]);
        assert_eq!(renderer.capture_element_view_transition_old(&mut doc, inner, inner_id),
            Some(VtEnd::Skipped(inner_id, "InvalidStateError")));
        assert!(doc.active_element_view_transition(inner).is_none());
        let outer_state = doc.active_element_view_transition(outer).unwrap();
        assert_eq!(outer_state.id, outer_id);
        assert_eq!(outer_state.phase, expected_phase);
        assert!(outer_state.named.iter().any(|capture| capture.name == "shared"));
    }
}

#[test]
fn nested_scope_rechecks_capture_ownership_after_update_callback() {
    let html = "<style>
        #outer, #inner { width:80px; height:32px; view-transition-name:none }
        #part { width:24px; height:16px; background:blue; view-transition-name:shared }
        ::view-transition-group(*) { animation-play-state:paused }
        </style><div id=outer><div id=inner><div id=part></div></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 160.0, 100.0);
    let outer = doc.get_element_by_id("outer").unwrap();
    let inner = doc.get_element_by_id("inner").unwrap();
    let part = doc.get_element_by_id("part").unwrap();
    let (outer_id, _) = doc.start_element_view_transition(outer, vec![]);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, outer, outer_id), None);
    assert_eq!(renderer.activate_element_view_transition(&mut doc, outer, outer_id), None);

    doc.set_attribute(part, "style", "view-transition-name:none");
    let (inner_id, _) = doc.start_element_view_transition(inner, vec![]);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, inner, inner_id), None);
    assert!(doc.active_element_view_transition(inner).unwrap().named.is_empty());
    doc.remove_attribute(part, "style");
    assert_eq!(doc.capture_element_view_transition_new(inner, inner_id, renderer.layout_engine()),
        Some(VtEnd::Skipped(inner_id, "InvalidStateError")));
    assert!(doc.active_element_view_transition(inner).is_none());
    let outer_state = doc.active_element_view_transition(outer).unwrap();
    assert_eq!(outer_state.id, outer_id);
    assert_eq!(outer_state.phase, VtPhase::Animating);
    assert!(outer_state.named.iter().any(|capture| capture.new_element == Some(part)));
}

#[test]
fn duplicate_scoped_new_names_abort_only_their_owner() {
    let html = "<style>
        .box { width:30px; height:20px }
        .named { width:10px; height:5px; view-transition-name:item }
        </style><div id=first class=box><div class=named></div><div id=duplicate></div></div>
        <div id=second class=box><div class=named></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let first = doc.get_element_by_id("first").unwrap();
    let second = doc.get_element_by_id("second").unwrap();
    let duplicate = doc.get_element_by_id("duplicate").unwrap();
    let (first_id, _) = doc.start_element_view_transition(first, Vec::new());
    let (second_id, _) = doc.start_element_view_transition(second, Vec::new());
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, first, first_id), None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, second, second_id), None);
    doc.set_attribute(duplicate, "class", "named");
    assert_eq!(doc.capture_element_view_transition_new(first, first_id, renderer.layout_engine()),
        Some(VtEnd::Skipped(first_id, "InvalidStateError")));
    assert!(doc.active_element_view_transition(first).is_none());
    assert!(!doc.find_webcore(first).unwrap().has_layout_containment());
    assert_eq!(doc.active_element_view_transition(second).unwrap().id, second_id);
    assert!(doc.find_webcore(second).unwrap().has_scoped_view_transition_intrinsic_hold());

    doc.remove_child(duplicate);
    let root = doc.root_element_id().unwrap();
    let (root_id, _) = doc.start_element_view_transition(root, Vec::new());
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, root, root_id), None);
    assert_eq!(doc.capture_element_view_transition_new(root, root_id, renderer.layout_engine()), None);
    assert_eq!(doc.active_view_transition().unwrap().phase, VtPhase::Animating);
}

#[test]
fn scoped_body_containment_stops_viewport_overflow_propagation() {
    let html = "<style>html { view-transition-name:none } body { overflow:hidden }</style><body id=scope></body>";
    let (_, mut doc, _) = started(html);
    let owner = doc.get_element_by_id("scope").unwrap();
    let propagated = |doc: &crate::types::Document| crate::types::Document::viewport_overflow_body(&doc.root);
    assert_eq!(propagated(&doc), Some(owner));
    let (id, skipped) = doc.start_element_view_transition(owner, Vec::new());
    assert_eq!(skipped, None);
    assert_eq!(propagated(&doc), None);
    assert_eq!(doc.skip_element_view_transition(owner, id, "AbortError"), Some(VtEnd::Skipped(id, "AbortError")));
    assert_eq!(propagated(&doc), Some(owner));
}

#[test]
fn independent_document_clone_clears_scoped_layout_containment() {
    let (_, mut doc, _) = started("<div id=owner style='width:30px;height:20px'></div>");
    let owner = doc.get_element_by_id("owner").unwrap();
    let (_, skipped) = doc.start_element_view_transition(owner, Vec::new());
    assert_eq!(skipped, None);
    assert!(doc.find_webcore(owner).unwrap().has_layout_containment());

    let copy = doc.clone();
    assert!(!copy.find_webcore(owner).unwrap().has_layout_containment());
    assert!(copy.scoped_view_transitions.is_none());
    assert!(doc.find_webcore(owner).unwrap().has_layout_containment());

    let geometry = doc.clone_for_geometry();
    assert!(geometry.find_webcore(owner).unwrap().has_layout_containment());
    assert_eq!(std::mem::size_of::<crate::types::WebCore>(), 1008);
}

#[test]
fn active_element_view_transitions_isolate_their_nested_capture_names() {
    use crate::dom::view_transition::CaptureName;
    let html = "<style>
        html { view-transition-name:none }
        #outside { view-transition-name:outside }
        #outer { view-transition-name:outer; view-transition-scope:none }
        #sibling { view-transition-name:sibling }
        #inner { view-transition-name:inner; view-transition-scope:none }
        #leaf { view-transition-name:leaf }
        div { min-height:8px }
        </style><div id=outside></div><div id=outer><div id=sibling></div>
        <div id=inner><div id=leaf></div></div></div>";
    let (_, mut doc, _) = started(html);
    let document = doc.active_view_transition().unwrap().id;
    let outer = doc.get_element_by_id("outer").unwrap();
    let inner = doc.get_element_by_id("inner").unwrap();
    let names = |doc: &crate::types::Document, owner, id| {
        doc.discover_view_transition_captures(owner, Some(id)).unwrap().into_iter().map(|capture| {
            let CaptureName::Authored(name) = capture.name else { panic!("unexpected generated capture") };
            name
        }).collect::<Vec<_>>()
    };
    assert_eq!(names(&doc, None, document), ["outside", "outer", "sibling", "inner", "leaf"]);
    let (outer_id, skipped) = doc.start_element_view_transition(outer, Vec::new());
    assert_eq!(skipped, None);
    let (inner_id, skipped) = doc.start_element_view_transition(inner, Vec::new());
    assert_eq!(skipped, None);
    assert_eq!(names(&doc, None, document), ["outside"]);
    assert_eq!(names(&doc, Some(outer), outer_id), ["outer", "sibling"]);
    assert_eq!(names(&doc, Some(inner), inner_id), ["inner", "leaf"]);
    let clone = doc.clone();
    assert_eq!(names(&clone, None, document), ["outside", "outer", "sibling", "inner", "leaf"]);
    assert_eq!(doc.skip_element_view_transition(inner, inner_id, "AbortError"),
        Some(VtEnd::Skipped(inner_id, "AbortError")));
    assert_eq!(names(&doc, Some(outer), outer_id), ["outer", "sibling", "inner", "leaf"]);
    assert_eq!(doc.skip_element_view_transition(outer, outer_id, "AbortError"),
        Some(VtEnd::Skipped(outer_id, "AbortError")));
    assert_eq!(names(&doc, None, document), ["outside", "outer", "sibling", "inner", "leaf"]);
}

#[test]
fn view_transition_group_uses_case_sensitive_names_and_tree_scoped_inherit() {
    use crate::types::{ComputedStyle, ViewTransitionGroupValue};
    let mut style = ComputedStyle::default();
    assert_eq!(style.rare().view_transition_group(), &ViewTransitionGroupValue::Normal);
    crate::css::apply_property(&mut style, "view-transition-group", "NEAREST");
    assert_eq!(style.rare().view_transition_group(), &ViewTransitionGroupValue::Nearest);
    crate::css::apply_property(&mut style, "view-transition-group", r"Fancy\,Name");
    assert_eq!(style.rare().view_transition_group(), &ViewTransitionGroupValue::Named("Fancy,Name".into()));
    assert_eq!(style.rare().view_transition_group().css_text(), r"Fancy\,Name");
    crate::css::tree_scope::settle_owned(&mut style, 17);
    let values = style.rare().view_transition_values.as_deref().unwrap();
    assert_eq!(crate::css::tree_scope::decode(values.group_raw_scope), 17);

    let mut doc = crate::parse_html("<style>
        body { view-transition-group: Outer }
        #p { view-transition-group: inherit }
        #q { view-transition-group: default }
        </style><p id=p></p><p id=q></p>");
    let p = doc.get_element_by_id("p").unwrap();
    let q = doc.get_element_by_id("q").unwrap();
    assert_eq!(doc.computed_style_property(p, "view-transition-group"), "Outer");
    assert_eq!(doc.computed_style_property(q, "view-transition-group"), "normal");
    let inherited = doc.get_computed_style(p).unwrap().rare().view_transition_values.as_deref().unwrap();
    assert_eq!(inherited.group_raw_scope, crate::css::tree_scope::encode(0));
    doc.set_attribute(p, "style", r"view-transition-group: Fancy\,Name");
    assert_eq!(doc.computed_style_property(p, "view-transition-group"), r"Fancy\,Name");
}

#[test]
fn old_image_paints_in_its_group_at_the_new_position() {
    let (mut renderer, mut doc, mut pm) = started(MOVING);
    let vt = doc.active_view_transition().unwrap();
    assert_eq!(vt.phase, VtPhase::UpdateCallbackCalled);
    assert_eq!(vt.named.len(), 1);
    assert_eq!(vt.named[0].name, "t");
    let t = doc.get_element_by_id("t").unwrap();
    doc.set_attribute(t, "style", "left: 100px; background: blue");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.activate_view_transition(), None);
    renderer.render(&mut doc, &mut pm, 1.0);
    // The new element does not paint in place; the group, sized and
    // placed as the new element, shows the old (red) image.
    assert_eq!(pixel(&pm, 125, 25), RED);
    assert_eq!(pixel(&pm, 25, 25), WHITE);
    assert_eq!(pixel(&pm, 125, 75), WHITE);
}

#[test]
fn new_image_is_live_and_old_one_can_be_hidden() {
    let html = MOVING.replace("html::view-transition-old(t) { animation: unset; opacity: 1 }",
        "html::view-transition-old(t) { animation: unset; opacity: 0 }")
        .replace("html::view-transition-new(t) { animation: unset; opacity: 0 }",
        "html::view-transition-new(t) { animation: unset; opacity: 1 }");
    let (mut renderer, mut doc, mut pm) = started(&html);
    let t = doc.get_element_by_id("t").unwrap();
    doc.set_attribute(t, "style", "left: 100px; background: blue");
    doc.update_computed_style(renderer.layout_engine());
    doc.activate_view_transition();
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(pixel(&pm, 125, 25), BLUE);
    assert_eq!(pixel(&pm, 25, 25), WHITE);
    // With no animation left on the pseudo-elements the transition
    // finishes at the next frame and the element paints in place again.
    let id = doc.active_view_transition().unwrap().id;
    assert_eq!(doc.view_transition_frame(), Some(VtEnd::Finished(id)));
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(pixel(&pm, 125, 25), BLUE);
}

#[test]
fn document_transition_preserves_the_canvas_outside_child_content() {
    let html = "<!doctype html><style>
        body { margin: 0 }
        div { width: 12px; height: 9px; background: red }
        ::view-transition-group(root) { animation: none }
        ::view-transition-old(root) { animation: none; opacity: 0 }
        ::view-transition-new(root) { animation: none; opacity: 1 }
        </style><div id=box></div>";
    for (canvas, outside) in [
        (tiny_skia::Color::TRANSPARENT, [0, 0, 0, 0]),
        (tiny_skia::Color::WHITE, WHITE),
    ] {
        let mut renderer = Renderer::new();
        renderer.set_canvas_background(canvas);
        let mut doc = renderer.load_html_vp(html, 80.0, 50.0);
        let mut surface = Pixmap::new(80, 50).unwrap();
        let box_id = doc.get_element_by_id("box").unwrap();
        renderer.render(&mut doc, &mut surface, 1.0);
        assert_eq!(pixel(&surface, 5, 5), RED);
        assert_eq!(pixel(&surface, 60, 40), outside);

        doc.start_view_transition(Vec::new());
        assert_eq!(renderer.capture_view_transition_old(&mut doc), None);
        doc.set_attribute(box_id, "style", "background: blue");
        doc.update_computed_style(renderer.layout_engine());
        renderer.render(&mut doc, &mut surface, 1.0);
        assert_eq!(pixel(&surface, 5, 5), RED);
        assert_eq!(pixel(&surface, 60, 40), outside, "held canvas");

        assert_eq!(doc.activate_view_transition(), None);
        renderer.render(&mut doc, &mut surface, 1.0);
        assert_eq!(pixel(&surface, 5, 5), BLUE);
        assert_eq!(pixel(&surface, 60, 40), outside, "active canvas");
    }
}

#[test]
fn default_cross_fade_starts_on_the_old_root_and_ends_on_the_new() {
    let epoch = std::time::Instant::now();
    let clock = Clock::at(epoch);
    let (mut renderer, mut doc, mut pm) =
        started("<style>body { margin: 0 } html { background: red }</style><p>");
    let root = doc.root_element_id().unwrap();
    doc.set_attribute(root, "style", "background: blue");
    doc.update_computed_style(renderer.layout_engine());
    doc.activate_view_transition();
    assert!(doc.active_view_transition().unwrap().root_new);
    renderer.render(&mut doc, &mut pm, 1.0);
    // t = 0: old at opacity 1, new at 0, blended plus-lighter.
    assert_eq!(pixel(&pm, 100, 50), RED);
    // The 0.25s cross-fade still runs at 0.2s.
    clock.set(epoch + std::time::Duration::from_millis(200));
    assert_eq!(doc.view_transition_frame(), None);
    clock.set(epoch + std::time::Duration::from_millis(300));
    assert!(matches!(doc.view_transition_frame(), Some(VtEnd::Finished(_))));
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(pixel(&pm, 100, 50), BLUE);
}

#[test]
fn global_view_transition_keyframes_animate_an_author_element() {
    for (author_rules, expected_out) in [
        ("", "0.5"),
        ("@keyframes -ua-view-transition-fade-out { to { opacity: .4 } }", "0.7"),
    ] {
        let html = format!(r#"<!doctype html><style>
            #out {{ animation: -ua-view-transition-fade-out 1s linear both }}
            #in {{ animation: -ua-view-transition-fade-in 1s linear both }}
            #group {{ animation: -ua-view-transition-group-anim-item 1s linear both }}
            {author_rules}
            </style><div id=out></div><div id=in></div><div id=group></div>"#);
        let mut doc = crate::html::parse_html(&html);
        crate::layout::LayoutEngine::new().layout(&mut doc, 200.0);
        let out = doc.get_element_by_id("out").unwrap();
        let fade_in = doc.get_element_by_id("in").unwrap();
        let group = doc.get_element_by_id("group").unwrap();
        assert_eq!(doc.active_animations.len(), 2);
        assert!(doc.active_animations.iter().all(|state| state.element_id != group));
        let start = doc.active_animations[0].start_time;
        doc.tick_animations(start + std::time::Duration::from_millis(500));
        for (id, expected) in [(out, expected_out), (fade_in, "0.5")] {
            let value = doc.animation_overrides[&id].iter()
                .find(|(property, _)| property == "opacity").unwrap();
            assert_eq!(value.1, expected);
        }
    }
}

#[test]
fn author_keyframes_override_a_builtin_name_on_a_transition_pseudo() {
    let epoch = std::time::Instant::now();
    let clock = Clock::at(epoch);
    let html = r#"<!doctype html><style>
        html { view-transition-name: none }
        body { margin: 0 }
        #target { background: red; width: 40px; height: 40px; view-transition-name: item }
        @keyframes -ua-view-transition-fade-out { to { opacity: .4 } }
        html::view-transition-group(item) { animation: none }
        html::view-transition-old(item) { animation: -ua-view-transition-fade-out 1s linear both }
        html::view-transition-new(item) { display: none }
        </style><div id=target></div>"#;
    let (_renderer, mut doc, _pixmap) = started(html);
    assert_eq!(doc.activate_view_transition(), None);
    clock.set(epoch + std::time::Duration::from_millis(500));
    let style = crate::css::view_transition::pseudo_style(&doc, "::view-transition-old(item)").unwrap();
    assert!((style.effects.opacity - 0.7).abs() < 1e-5);
}

#[test]
fn duplicate_names_skip_the_transition() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp("<style>div { view-transition-name: dup; height: 10px }</style>\
        <div></div><div></div>", 200.0, 100.0);
    let mut pm = Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let (id, _) = doc.start_view_transition(Vec::new());
    assert_eq!(renderer.capture_view_transition_old(&mut doc), Some(VtEnd::Skipped(id, "InvalidStateError")));
    assert!(doc.active_view_transition().is_none());
}

/// Real sites ship `::view-transition-*` rules: outside a transition they
/// change no element's style and no pixel.
#[test]
fn view_transition_rules_are_inert_without_a_transition() {
    let body = "<style>body { margin: 0 } #a { width: 40px; height: 40px; background: green }</style><div id=a>x</div>";
    let rules = "<style>::view-transition-group(*) { animation-duration: 2s; background: red }\
        html::view-transition-old(root) { opacity: 0 } ::view-transition { background: red }\
        :root::view-transition-new(a.b) { display: none }</style>";
    let render = |html: &str| {
        let mut renderer = Renderer::new();
        let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
        let mut pm = Pixmap::new(200, 100).unwrap();
        renderer.render(&mut doc, &mut pm, 1.0);
        let a = doc.get_element_by_id("a").unwrap();
        let styles: Vec<String> = ["background-color", "animation-duration", "opacity", "display", "view-transition-name"]
            .iter().map(|property| doc.computed_style_property_current(a, property)).collect();
        (pm.data().to_vec(), styles)
    };
    let (plain_pixels, plain_styles) = render(body);
    let (rules_pixels, rules_styles) = render(&format!("{rules}{body}"));
    assert_eq!(plain_styles, rules_styles);
    assert!(plain_pixels == rules_pixels);
}

/// A captured element paints only in its pseudo-elements: with both images
/// hidden nothing shows where the new element sits, whether it is static,
/// relatively or absolutely positioned (WPT `escaped-name`).
#[test]
fn captured_new_element_does_not_paint_in_place() {
    for position in ["static", "relative", "absolute"] {
        let html = format!("<style>html {{ view-transition-name: none }} body {{ margin: 0; background: white }}\
            #t {{ position: {position}; width: 50px; height: 50px; background: red; view-transition-name: t }}\
            .after {{ left: 100px; margin-left: 50px }}\
            html::view-transition-group(t) {{ animation-play-state: paused }}\
            html::view-transition-old(t) {{ animation: unset; opacity: 0 }}\
            html::view-transition-new(t) {{ animation: unset; opacity: 0 }}</style><div id=t></div>");
        let (mut renderer, mut doc, mut pm) = started(&html);
        let t = doc.get_element_by_id("t").unwrap();
        doc.set_attribute(t, "class", "after");
        doc.update_computed_style(renderer.layout_engine());
        assert_eq!(doc.activate_view_transition(), None);
        renderer.render(&mut doc, &mut pm, 1.0);
        for x in [25, 125, 175] {
            assert_eq!(pixel(&pm, x, 25), WHITE, "{position} at {x}");
        }
    }
}

#[test]
fn live_capture_excludes_positioned_descendants_from_document_hits() {
    let html = "<style>html { view-transition-name: none } body { margin: 0 }\
        #under, #captured { position: absolute; inset: 0 auto auto 0; width: 70px; height: 50px }\
        #captured { z-index: 2; view-transition-name: item }\
        #child { position: absolute; width: 30px; height: 30px; pointer-events: auto }\
        html::view-transition { pointer-events: none }\
        html::view-transition-group(item) { animation-play-state: paused }\
        </style><div id=under></div><div id=captured><div id=child></div></div>";
    let (_renderer, mut doc, _pixmap) = started(html);
    let child = doc.get_element_by_id("child").unwrap();
    let under = doc.get_element_by_id("under").unwrap();
    assert_eq!(doc.activate_view_transition(), None);
    assert_eq!(doc.element_from_point(20.0, 20.0), Some(under));
    assert_eq!(crate::layout::hit_test::hit_test_box_at(&doc.root, (20.0, 20.0), 0), child);
    doc.clear_view_transition();
    assert_eq!(doc.element_from_point(20.0, 20.0), Some(child));
}

#[test]
fn transition_overlay_hits_the_clipped_transformed_group_before_first_paint() {
    let html = r#"<!doctype html><style>
        html { view-transition-name: none }
        body { margin: 0 }
        #under { position: absolute; inset: 0; background: blue }
        #target { position: absolute; width: 40px; height: 40px; z-index: 1;
                  background: red; view-transition-name: item }
        html::view-transition { pointer-events: none }
        html::view-transition-group(item) {
            animation: none; pointer-events: auto; transform: translate(70px, 10px);
            clip-path: inset(0 12px 0 0)
        }
        html::view-transition-old(item) { animation: none; opacity: 1 }
        html::view-transition-new(item) { display: none }
        </style><div id=under></div><div id=target></div>"#;
    let (mut renderer, mut doc, mut pixmap) = started(html);
    let root = doc.root_element_id().unwrap();
    let under = doc.get_element_by_id("under").unwrap();
    assert_eq!(doc.activate_view_transition(), None);
    let check_hits = |doc: &crate::types::Document| {
        assert_eq!(doc.element_from_point(85.0, 20.0), Some(root));
        assert_eq!(doc.element_from_point(103.0, 20.0), Some(under));
        assert_eq!(doc.element_from_point(15.0, 20.0), Some(under));
    };
    check_hits(&doc);
    renderer.render(&mut doc, &mut pixmap, 1.0);
    check_hits(&doc);
    assert_eq!(pixel(&pixmap, 85, 20), RED);
    assert_eq!(pixel(&pixmap, 103, 20), BLUE);
}

#[test]
fn transition_overlay_root_hits_only_its_own_box() {
    let html = r#"<!doctype html><style>
        html { view-transition-name: none }
        body { margin: 0 }
        #under { position: absolute; inset: 0 }
        #target { position: absolute; left: 100px; width: 40px; height: 40px;
                  view-transition-name: item }
        html::view-transition { width: 60px; height: 25px }
        html::view-transition-group(item) { animation: none; pointer-events: none }
        </style><div id=under></div><div id=target></div>"#;
    let (_renderer, mut doc, _pixmap) = started(html);
    let root = doc.root_element_id().unwrap();
    let under = doc.get_element_by_id("under").unwrap();
    assert_eq!(doc.activate_view_transition(), None);
    assert_eq!(doc.element_from_point(20.0, 20.0), Some(root));
    assert_eq!(doc.element_from_point(65.0, 20.0), Some(under));
    assert_eq!(doc.element_from_point(20.0, 30.0), Some(under));
}

#[test]
fn transition_overlay_new_image_hits_at_its_natural_ratio_before_rasterization() {
    let html = r#"<!doctype html><style>
        html { view-transition-name: none }
        body { margin: 0 }
        #under { position: absolute; inset: 0; background: blue }
        #target { position: absolute; width: 20px; height: 40px;
                  z-index: 1; background: red }
        #target.active { view-transition-name: item }
        html::view-transition { pointer-events: none }
        html::view-transition-group(item) { animation: none; height: 20px }
        html::view-transition-new(item) { animation: none; pointer-events: auto }
        </style><div id=under></div><div id=target></div>"#;
    let (mut renderer, mut doc, mut pixmap) = started(html);
    let root = doc.root_element_id().unwrap();
    let target = doc.get_element_by_id("target").unwrap();
    let under = doc.get_element_by_id("under").unwrap();
    doc.set_attribute(target, "class", "active");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.activate_view_transition(), None);
    let capture = &doc.active_view_transition().unwrap().named[0];
    assert!(capture.old_image.is_none() && capture.new_image.is_none());
    assert_eq!(doc.element_from_point(10.0, 30.0), Some(root));
    assert_eq!(doc.element_from_point(10.0, 45.0), Some(under));
    renderer.render(&mut doc, &mut pixmap, 1.0);
    assert_eq!(doc.element_from_point(10.0, 30.0), Some(root));
    assert_eq!(pixel(&pixmap, 10, 30), RED);
}

/// Between the old-state capture and activation rendering is suppressed:
/// a frame shows the captured one, not the DOM the update callback changed
/// (§4.4; WPT `no-painting-while-render-blocked`).
#[test]
fn rendering_is_suppressed_until_activation() {
    let (mut renderer, mut doc, mut pm) = started(MOVING);
    let t = doc.get_element_by_id("t").unwrap();
    doc.set_attribute(t, "style", "left: 100px; background: blue");
    doc.update_computed_style(renderer.layout_engine());
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(pixel(&pm, 25, 25), RED);
    assert_eq!(pixel(&pm, 125, 25), WHITE);
    doc.skip_view_transition("AbortError");
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(pixel(&pm, 125, 25), BLUE);
}

#[test]
fn pointer_targets_root_during_rendering_suppression() {
    use crate::dom::{HtmlEventType, events::{DOCUMENT_TARGET, ListenerOptions}};
    use std::sync::{Arc, Mutex};

    let html = r#"<!doctype html><style>
        html { view-transition-name: none }
        body { margin: 0 }
        #target, #captured, dialog { width: 100px; height: 45px }
        #captured { view-transition-name: item }
        dialog { position: fixed; inset: 0 auto auto 0; margin: 0; padding: 0; border: 0 }
        html::view-transition { pointer-events: none }
        html::view-transition-group(item) { animation-play-state: paused }
        </style><div id=target></div><div id=captured></div><dialog id=modal></dialog>"#;
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let mut pixmap = Pixmap::new(200, 100).unwrap();
    let target = doc.get_element_by_id("target").unwrap();
    let modal = doc.get_element_by_id("modal").unwrap();
    let root = doc.root_element_id().unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    for name in ["pointermove", "click"] {
        let events = events.clone();
        doc.add_event_listener(DOCUMENT_TARGET, name, Box::new(move |event, _| {
            events.lock().unwrap().push(event.target);
        }), ListenerOptions::default());
    }
    let check_pointer_target = |doc: &mut crate::types::Document, viewport_point: (f32, f32), expected| {
        assert_eq!(
            doc.element_from_point(viewport_point.0, viewport_point.1),
            Some(expected),
            "point {viewport_point:?}, phase {:?}",
            doc.active_view_transition().map(|transition| transition.phase),
        );
        let point = (viewport_point.0 + doc.scroll_x, viewport_point.1 + doc.scroll_y);
        doc.process_pointer_motion(point);
        doc.process_mouse_event(HtmlEventType::MouseDown, point, 0);
        doc.process_mouse_event(HtmlEventType::MouseUp, point, 0);
        let delivered = std::mem::take(&mut *events.lock().unwrap());
        assert_eq!(delivered, [expected, expected], "pointermove and click");
    };

    for ordinary_target in [target, modal] {
        if ordinary_target == modal {
            doc.show_dialog(modal, true);
            doc.update_computed_style(renderer.layout_engine());
        }
        renderer.render(&mut doc, &mut pixmap, 1.0);
        let ordinary_rect = doc.get_bounding_client_rect(ordinary_target).unwrap();
        assert!(ordinary_rect.w > 0.0 && ordinary_rect.h > 0.0, "{ordinary_rect:?}");
        let point = (ordinary_rect.x + ordinary_rect.w / 2.0, ordinary_rect.y + ordinary_rect.h / 2.0);
        check_pointer_target(&mut doc, point, ordinary_target);
        for activate in [false, true] {
            let (transition, _) = doc.start_view_transition(Vec::new());
            check_pointer_target(&mut doc, point, ordinary_target);
            assert_eq!(renderer.capture_view_transition_old(&mut doc), None);
            assert_eq!(doc.active_view_transition().unwrap().phase, VtPhase::UpdateCallbackCalled);
            check_pointer_target(&mut doc, point, root);
            if activate {
                assert_eq!(doc.activate_view_transition(), None);
                assert_eq!(doc.active_view_transition().unwrap().phase, VtPhase::Animating);
            } else {
                assert_eq!(doc.skip_view_transition("AbortError"), Some(VtEnd::Skipped(transition, "AbortError")));
            }
            check_pointer_target(&mut doc, point, ordinary_target);
            doc.clear_view_transition();
        }
    }
}

/// Escaped names are compared decoded, and paused animations hold their
/// first frame: each group shows its old image where the element was, and
/// the moved elements paint nowhere else (WPT `escaped-name`).
#[test]
fn escaped_names_with_paused_animations_show_the_old_state() {
    let html = "<style>:root { view-transition-name: none } body { margin: 0; background: white }\
        #first { view-transition-name: first\\!; } #second { view-transition-name: secon\\'d; }\
        #third { view-transition-name: third\\000021; }\
        .box { background: red; width: 30px; height: 30px; position: relative }\
        ::view-transition-group(*), ::view-transition-new(*), ::view-transition-old(*),\
        ::view-transition-image-pair(*) { animation-play-state: paused; }\
        .box.after { background: blue; left: 100px; }</style>\
        <div class=box id=first></div><div class=box id=second></div><div class=box id=third></div>";
    let (mut renderer, mut doc, mut pm) = started(html);
    assert_eq!(doc.active_view_transition().unwrap().named.len(), 3);
    for id in ["first", "second", "third"] {
        let node = doc.get_element_by_id(id).unwrap();
        doc.set_attribute(node, "class", "box after");
    }
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.activate_view_transition(), None);
    let vt = doc.active_view_transition().unwrap();
    assert!(vt.named.iter().all(|capture| capture.new_element.is_some()), "{:?}",
        vt.named.iter().map(|capture| &capture.name).collect::<Vec<_>>());
    renderer.render(&mut doc, &mut pm, 1.0);
    for y in [15, 45, 75] {
        assert_eq!(pixel(&pm, 15, y), RED, "old image at {y}");
        assert_eq!(pixel(&pm, 115, y), WHITE, "new element at {y}");
    }
}

/// A capture keeps the element's ink overflow, up to its overflow clip,
/// painted around the border-box-sized image (§7.4; WPT `no-root-capture`).
#[test]
fn captured_image_keeps_ink_overflow_within_the_clip() {
    let html = "<style>html { view-transition-name: none } body { margin: 0; background: white }\
        #t { width: 30px; height: 30px; contain: paint; overflow-clip-margin: 20px; view-transition-name: t }\
        #c { position: relative; left: 20px; top: 20px; width: 60px; height: 60px; background: blue }\
        html::view-transition-group(t) { animation: unset }\
        html::view-transition-old(t) { animation: unset; opacity: 1 }</style><div id=t><div id=c></div></div>";
    let (mut renderer, mut doc, mut pm) = started(html);
    let t = doc.get_element_by_id("t").unwrap();
    doc.remove(t);
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.activate_view_transition(), None);
    renderer.render(&mut doc, &mut pm, 1.0);
    // The child overflows to 80px; the clip margin keeps it to 50px.
    assert_eq!(pixel(&pm, 25, 25), BLUE);
    assert_eq!(pixel(&pm, 45, 45), BLUE);
    assert_eq!(pixel(&pm, 60, 60), WHITE);
}

/// A transformed element's image is captured untransformed; its group
/// applies the transform once (WPT `fractional-translation-from-transform`).
#[test]
fn transformed_element_is_captured_without_its_transform() {
    let html = "<style>html { view-transition-name: none } body { margin: 0; background: white }\
        #t { width: 30px; height: 30px; background: red; transform: translateX(40px); view-transition-name: t }\
        html::view-transition-group(t) { animation: unset }\
        html::view-transition-old(t) { animation: unset; opacity: 1 }\
        html::view-transition-new(t) { animation: unset; opacity: 0 }</style><div id=t></div>";
    let (mut renderer, mut doc, mut pm) = started(html);
    assert_eq!(doc.activate_view_transition(), None);
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(pixel(&pm, 55, 15), RED);
    assert_eq!(pixel(&pm, 15, 15), WHITE);
    assert_eq!(pixel(&pm, 95, 15), WHITE);
}

/// An element at a fractional position is captured in its own device
/// pixel phase: shown unchanged in its group, the old image matches the
/// element's live paint pixel for pixel (WPT `fractional-translation-*`).
#[test]
fn capture_keeps_the_elements_subpixel_phase() {
    let html = "<style>html { view-transition-name: none } body { margin: 0; background: white }\
        #t { position: absolute; left: 10.37px; top: 20.52px; width: 40px; height: 20px; color: blue;\
        font: 16px/1 sans-serif; view-transition-name: t }\
        html::view-transition-group(t) { animation: unset }\
        html::view-transition-old(t) { animation: unset; opacity: 1 }\
        html::view-transition-new(t) { animation: unset; opacity: 0 }</style><div id=t>Xg</div>";
    let (mut renderer, mut doc, mut pm) = started(html);
    let live = pm.clone();
    assert_eq!(doc.activate_view_transition(), None);
    renderer.render(&mut doc, &mut pm, 1.0);
    let differing = live.pixels().iter().zip(pm.pixels()).filter(|(a, b)| a != b).count();
    assert_eq!(differing, 0);
}

/// Names found in shadow trees (here through `::part()`) are captured:
/// the walk follows the flat tree (WPT `shadow-part-with-name`).
#[test]
fn names_in_shadow_trees_are_captured() {
    let html = "<style>html { view-transition-name: none } ::part(p) { view-transition-name: party }</style>\
        <x-host><template shadowrootmode=open><div part=p style='width: 10px; height: 10px'></div></template></x-host>";
    let (_renderer, doc, _pm) = started(html);
    let vt = doc.active_view_transition().unwrap();
    assert_eq!(vt.named.iter().map(|capture| capture.name.as_str()).collect::<Vec<_>>(), ["party"]);
}

fn captured_names(html: &str) -> Vec<String> {
    let (_renderer, doc, _pm) = started(html);
    let mut names: Vec<String> = doc.active_view_transition().unwrap().named.iter().map(|capture| capture.name.clone()).collect();
    names.sort();
    names
}

/// css-view-transitions-1 §3.1.1: a name set by a shadow tree's own sheet is
/// ignored; slotted light-tree children keep their document names (WPT
/// `names-are-tree-scoped`).
#[test]
fn names_from_shadow_sheets_are_ignored() {
    let html = "<style>html { view-transition-name: none } div { width: 10px; height: 10px }\
        #one { view-transition-name: light1 } #two { view-transition-name: light2 }</style>\
        <x-host><template shadowrootmode=open><style>div { view-transition-name: shadow }</style>\
        <div><slot></slot></div></template><div id=one></div><div id=two></div></x-host>";
    assert_eq!(captured_names(html), ["light1", "light2"]);
}

/// A shadow sheet's `!important` name beats the document's `::part()` rule
/// in the cascade, and as a shadow-tree name it is then ignored (WPT
/// `shadow-part-with-name-overridden-by-important`).
#[test]
fn important_shadow_name_over_part_is_ignored() {
    let html = "<style>html { view-transition-name: none } ::part(p) { view-transition-name: doc }</style>\
        <x-host><template shadowrootmode=open><style>div { width: 10px; height: 10px; \
        view-transition-name: shadow !important }</style><div part=p></div></template></x-host>";
    assert!(captured_names(html).is_empty());
}

/// An inline style in a shadow tree belongs to that tree: ignored too.
#[test]
fn inline_names_in_shadow_trees_are_ignored() {
    let html = "<style>html { view-transition-name: none }</style><x-host><template shadowrootmode=open>\
        <div style='width: 10px; height: 10px; view-transition-name: inline'></div></template></x-host>";
    assert!(captured_names(html).is_empty());
}

/// The `view-transition-name` scope slot lives in the boxed `RareStyle`:
/// `ComputedStyle` keeps its size after the inherited-property mask expansion.
#[test]
fn view_transition_name_scope_keeps_computed_style_size() {
    assert_eq!(std::mem::size_of::<crate::types::ComputedStyle>(), 1072);
}

const GREEN: [u8; 4] = [0, 128, 0, 255];

fn rendered(html: &str) -> (crate::types::Document, Pixmap) {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let mut pm = Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    (doc, pm)
}

/// css-view-transitions-1 §named-and-transitioning: a named element forms a
/// stacking context with no transition running, so its `z-index: -1`
/// child paints above its background (WPT
/// `view-transition-name-stacking-context-dynamic`).
#[test]
fn a_named_element_forms_a_stacking_context() {
    let html = |name: &str| format!("<style>body {{ margin: 0 }} div {{ width: 100px; height: 100px }}\
        #wc {{ background: red; position: relative; view-transition-name: {name} }}\
        #child {{ position: absolute; top: 0; left: 0; z-index: -1; background: green }}</style>\
        <div id=wc><div id=child></div></div>");
    assert_eq!(pixel(&rendered(&html("something")).1, 50, 50), GREEN);
    assert_eq!(pixel(&rendered(&html("none")).1, 50, 50), RED);
}

/// The same predicate orders hit testing: a later named in-flow block paints
/// and hits above an earlier positioned sibling it overlaps.
#[test]
fn a_named_element_hits_above_an_earlier_positioned_sibling() {
    let html = |name: &str| format!("<style>body {{ margin: 0 }} div {{ width: 100px; height: 50px }}\
        #a {{ position: relative; background: red }}\
        #b {{ margin-top: -50px; background: green; view-transition-name: {name} }}</style>\
        <div id=a></div><div id=b></div>");
    let (doc, pm) = rendered(&html("b"));
    assert_eq!(pixel(&pm, 50, 25), GREEN);
    assert_eq!(crate::layout::hit_test::hit_test_box_at(&doc.root, (50.0, 25.0), 0), doc.get_element_by_id("b").unwrap());
    let (doc, pm) = rendered(&html("none"));
    assert_eq!(pixel(&pm, 50, 25), RED);
    assert_eq!(crate::layout::hit_test::hit_test_box_at(&doc.root, (50.0, 25.0), 0), doc.get_element_by_id("a").unwrap());
}

/// Single identifiers are valid, including Level 2 keywords, while lists
/// and the reserved default identifier are invalid.
#[test]
fn view_transition_name_parses_identifiers_and_keywords() {
    for (value, expected) in [("none", Some("none")), ("foo", Some("foo")), ("first\\!", Some("first\\!")),
        ("auto", Some("auto")), ("maTch-element", Some("match-element")),
        ("a, b", None), ("a b", None), ("default", None), ("12", None)]
    {
        assert_eq!(crate::css::view_transition::valid_name_value(value), expected.is_some(), "{value}");
        let mut style = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut style, "view-transition-name", "keep");
        crate::css::apply_property(&mut style, "view-transition-name", value);
        assert_eq!(style.view_transition_name, expected.unwrap_or("keep"), "{value}");
    }
}

/// Named elements are flattened: `preserve-3d` has a used value of `flat`.
#[test]
fn a_named_element_is_flattened() {
    let mut node = crate::types::WebCore::new("div");
    let style = std::sync::Arc::make_mut(&mut node.style);
    crate::css::apply_property(style, "display", "block");
    crate::css::apply_property(style, "transform-style", "preserve-3d");
    assert!(crate::renderer::transform_3d::used_preserve_3d(&node));
    crate::css::apply_property(std::sync::Arc::make_mut(&mut node.style), "view-transition-name", "n");
    assert!(!crate::renderer::transform_3d::used_preserve_3d(&node));
}

fn old_outset(html: &str) -> [f32; 4] {
    let (_renderer, doc, _pm) = started(html);
    let vt = doc.active_view_transition().unwrap();
    vt.named[0].old_image.as_ref().expect("old image").ink_outset
}

/// §7.4 "capture the image": the image holds the element's ink overflow,
/// box shadows and outlines included (WPT `fractional-box-with-shadow-*`,
/// `inline-child-with-overflow-shadow`).
#[test]
fn captured_image_includes_shadows_and_outlines() {
    let style = |decor: &str| format!("<style>html {{ view-transition-name: none }} body {{ margin: 0 }}\
        #t {{ position: absolute; left: 60px; top: 30px; width: 20px; height: 20px; background: blue; \
        view-transition-name: t; {decor} }}</style><div id=t></div>");
    let [top, right, bottom, left] = old_outset(&style("box-shadow: 10px 0 0 red"));
    assert!(right >= 10.0 && left <= 1.0 && top <= 1.0 && bottom <= 1.0, "{:?}", [top, right, bottom, left]);
    let outset = old_outset(&style("outline: 5px solid red"));
    assert!(outset.iter().all(|side| *side >= 5.0), "{outset:?}");
    let outset = old_outset(&style(""));
    assert!(outset.iter().all(|side| *side < 1.0), "{outset:?}");
}

fn captured_classes(html: &str) -> Vec<(String, Vec<String>)> {
    let (_renderer, doc, _pm) = started(html);
    doc.active_view_transition().unwrap().named.iter().map(|capture| (capture.name.clone(), capture.classes.clone())).collect()
}

/// css-view-transitions-2 §3.3 `view-transition-class`: parsed as
/// `none | <custom-ident>+`, captured with the name, and tree-scoped like
/// it (WPT `shadow-part-with-class`, `-inside-shadow`, `-inside-shadow-important`).
#[test]
fn view_transition_classes_are_captured_and_tree_scoped() {
    for (value, parsed) in [("none", Some(vec![])), ("a", Some(vec!["a"])), ("a  b", Some(vec!["a", "b"])),
        ("a none", None), ("a, b", None), ("inherit", None), ("1a", None)] {
        assert_eq!(crate::css::view_transition::parse_class_value(value),
            parsed.map(|list| list.into_iter().map(str::to_owned).collect::<Vec<_>>()), "{value}");
    }
    let base = "<style>html { view-transition-name: none } div { width: 10px; height: 10px }";
    assert_eq!(captured_classes(&format!("{base} #t {{ view-transition-name: t; view-transition-class: x y }}</style><div id=t></div>")),
        [("t".to_owned(), vec!["x".to_owned(), "y".to_owned()])]);
    // A document ::part() rule beats the shadow tree's normal inline class.
    assert_eq!(captured_classes(&format!("{base} ::part(p) {{ view-transition-name: party; view-transition-class: green }}</style>\
        <x-host><template shadowrootmode=open><div part=p style='view-transition-class: red'></div></template></x-host>")),
        [("party".to_owned(), vec!["green".to_owned()])]);
    // A class only the shadow tree sets is ignored.
    assert_eq!(captured_classes(&format!("{base} ::part(p) {{ view-transition-name: party }}</style>\
        <x-host><template shadowrootmode=open><div part=p style='view-transition-class: red'></div></template></x-host>")),
        [("party".to_owned(), vec![])]);
    // The shadow tree's important `none` wins the cascade.
    assert_eq!(captured_classes(&format!("{base} ::part(p) {{ view-transition-name: party; view-transition-class: red }}</style>\
        <x-host><template shadowrootmode=open><div part=p style='view-transition-class: none !important'></div></template></x-host>")),
        [("party".to_owned(), vec![])]);
}

/// The class list and scope share one thin pointer in `RareStyle`.
#[test]
fn rare_style_size_is_pinned() {
    assert_eq!(std::mem::size_of::<crate::types::ViewTransitionClasses>(), 24);
    assert_eq!(std::mem::size_of::<Option<Box<crate::types::ViewTransitionValues>>>(), 8);
    assert_eq!(std::mem::size_of::<crate::types::RareStyle>(), 2152, "RareStyle size moved");
}

/// A fixed-position descendant records in viewport coordinates; its ink
/// still belongs to the captured image (WPT `named-element-with-fix-pos-child-*`).
#[test]
fn captured_image_includes_fixed_descendants() {
    let html = "<style>html { view-transition-name: none } body { margin: 0 }\
        #t { width: 20px; height: 20px; background: blue; view-transition-name: t }\
        #c { position: fixed; left: 60px; top: 50px; width: 10px; height: 10px; background: gray }</style>\
        <div id=t><div id=c></div></div>";
    let [top, right, bottom, left] = old_outset(html);
    assert!(right >= 50.0 && bottom >= 40.0 && top <= 1.0 && left <= 1.0, "{:?}", [top, right, bottom, left]);
}

/// WPT `new-root-vertical-writing-mode`: in a `vertical-lr` root, a group
/// whose animation lasts 0s sits at its new element's place.
#[test]
fn zero_duration_group_in_a_vertical_root_ends_at_the_new_place() {
    let html = "<style>html { writing-mode: vertical-lr } body { margin: 8px }\
        #hidden { width: 100px; height: 100px; background: red; position: absolute; top: 0; left: 0; contain: paint; view-transition-name: hidden }\
        .shared { margin: 2px; width: 90px; height: 50px; background: green; contain: paint }\
        #target { background: red; position: absolute; top: 50px; left: 50px; width: 100px; height: 500px; contain: paint; view-transition-name: s1 }\
        #two { background: lightblue }\
        html::view-transition-group(hidden) { animation-duration: 300s }\
        html::view-transition-image-pair(hidden) { animation: unset; opacity: 0 }\
        html::view-transition-group(s1) { animation-duration: 0s }\
        html::view-transition-new(s1) { animation: unset; opacity: 1 }\
        html::view-transition-old(s1) { animation: unset; opacity: 0 }\
        html::view-transition-new(root) { animation: unset; opacity: 1 }\
        html::view-transition-old(root) { animation: unset; opacity: 0 }</style>\
        <div id=hidden>Should not be visible</div><div id=target>Should not be visible</div>\
        <div id=one class=shared>T</div><div id=two class=shared></div>";
    let (mut renderer, mut doc, mut pm) = started(html);
    let target = doc.get_element_by_id("target").unwrap();
    doc.remove_child(target);
    let hidden = doc.get_element_by_id("hidden").unwrap();
    doc.set_attribute(hidden, "style", "left: 200px");
    let one = doc.get_element_by_id("one").unwrap();
    doc.set_attribute(one, "style", "view-transition-name: s1");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.activate_view_transition(), None);
    renderer.render(&mut doc, &mut pm, 1.0);
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(pixel(&pm, 30, 30), GREEN);
    assert_ne!(pixel(&pm, 120, 80), GREEN);
}

/// The UA sheet names the document element `root`, which must not make it
/// an isolated backdrop root or stacking context of its own: it already is
/// the root one, so a backdrop-filter samples the page (filter-effects
/// `backdrop-filter-basic`).
#[test]
fn the_named_root_keeps_backdrop_filters_sampling_the_page() {
    let html = "<style>body { margin: 0 } #a { width: 50px; height: 50px; background: blue }\
        #f { position: absolute; left: 0; top: 0; width: 50px; height: 50px; backdrop-filter: invert(1) }</style>\
        <div id=a></div><div id=f></div>";
    assert_eq!(pixel(&rendered(html).1, 25, 25), [255, 255, 0, 255]);
    // A named element is a backdrop root: its descendant still sees the
    // element's own content.
    let named = html.replace("<div id=a></div><div id=f></div>",
        "<div id=a style='view-transition-name: n'><div id=f></div></div>");
    assert_eq!(pixel(&rendered(&named).1, 25, 25), [255, 255, 0, 255]);
}

/// css-transforms-2 §6: the computed `transform` without a box is the
/// function list, lengths absolute and percentages kept; implicit keyframes
/// interpolate from it (web-animations-1 §5.3.4). It was `None`, which held
/// every implicit-`to` animation at its `from` (WPT
/// `new-root-vertical-writing-mode`: a 0s view transition group).
#[test]
fn computed_transform_is_the_absolute_function_list() {
    let context = crate::dom::computed_style::ComputedPropertyContext {
        font_px: 16.0, root_font_px: 16.0, viewport_w: 200.0, viewport_h: 100.0, base_url: None };
    for (value, computed) in [("rotate(45deg)", "rotate(45deg)"), ("translateX(2em)", "translateX(32px)"),
        ("translate(50%, 10vw)", "translate(50%,20px)"), ("none", "none")] {
        let mut style = crate::types::ComputedStyle::default();
        crate::css::apply_property(&mut style, "transform", value);
        assert_eq!(crate::dom::computed_style::computed_property_value(&style, "transform", context).as_deref(),
            Some(computed), "{value}");
    }
}

/// An `animate()` keyframe list with only a `to` takes its `from` from the
/// element's own transform, and `getComputedStyle()` still reads a matrix.
#[test]
fn implicit_from_keyframe_uses_the_computed_transform() {
    let html = "<!DOCTYPE html><style>body { margin: 0 } #t { width: 20px; height: 20px; transform: rotate(45deg) }</style>\
        <div id=t></div><p id=out></p>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let mut pm = Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    let script = "const t = document.getElementById('t');\
        const a = t.animate([{ transform: 'translateX(100px)' }], { duration: 1000, fill: 'both' });\
        a.pause(); a.currentTime = 500;\
        document.getElementById('out').textContent = getComputedStyle(t).transform;";
    crate::tests::script_replay::replay_scripts(&mut doc, &mut renderer, &[script.to_string()], true).unwrap();
    let out = doc.text_content(doc.get_element_by_id("out").unwrap());
    let numbers: Vec<f32> = out.trim_start_matches("matrix(").trim_end_matches(')').split(',')
        .filter_map(|part| part.trim().parse().ok()).collect();
    assert!(out.starts_with("matrix(") && numbers.len() == 6, "{out}");
    // Halfway: translate(50px) rotate(22.5deg).
    let (cos, sin) = (22.5f32.to_radians().cos(), 22.5f32.to_radians().sin());
    for (got, want) in numbers.iter().zip([cos, sin, -sin, cos, 50.0, 0.0]) {
        assert!((got - want).abs() < 0.01, "{out}");
    }
}

/// filter-effects `backdrop-filter-basic-blur`: three backdrop-filtered
/// boxes over one red box, one of them with `opacity`. Its display list
/// must stay a few dozen commands and the frame must render promptly (it
/// once grew to ~13 800 commands, a cycle of push-transform / clip / fill /
/// border / opacity layer repeated about a thousand times, and the frame
/// took minutes).
#[test]
fn backdrop_filtered_boxes_record_a_bounded_display_list() {
    let html = r#"<!DOCTYPE html><div><p>Expected: A red box with three blurred boxes on top of it.</p>
        <p>All three should have similar levels of blur and opacity applied.</p></div>
        <div class="colorbox"><div class="filterbox box1"></div><div class="filterbox box2"></div>
        <div class="filterbox box3"></div></div>
        <style>
        .colorbox { width: 200px; height: 200px; background: red; position: absolute; left: 150px; top: 150px; }
        .filterbox { display: block; position: absolute; left: 100px; width: 150px; height: 100px;
            margin: 0px auto; border: 1px solid blue; backdrop-filter: blur(10px); }
        .box1 { top: -50px; background: #0000ff7f; }
        .box2 { top: 150px; }
        .box3 { top: 50px; left: -100px; opacity: 0.6; }
        </style>"#;
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 800.0, 600.0);
    renderer.layout_engine().layout(&mut doc, 800.0);
    let list = crate::renderer::display_list_builder::build_display_list_full_with_font_system(
        &doc.root, 800.0, 600.0, 0.0, 0.0, doc.hovered_box, 0, &Default::default(), "",
        Some(&mut renderer.font_system as *mut _));
    let names: Vec<String> = list.commands.iter().take(60).map(|command| {
        let text = format!("{command:?}");
        text[..text.find([' ', '{', '(']).unwrap_or(text.len())].to_string()
    }).collect();
    assert!(list.commands.len() < 200, "{} commands: {names:?}", list.commands.len());
    let started = std::time::Instant::now();
    let mut pm = Pixmap::new(800, 600).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    assert!(started.elapsed() < std::time::Duration::from_secs(20), "frame took {:?}", started.elapsed());
}

/// css-view-transitions-1 §7.4 "capture the image": an implementation may
/// clip a captured image too large to keep, but what lies in the snapshot
/// containing block must stay in it (WPT `massive-element-*`). Here a
/// 40000px tall element sits mostly above the viewport, only its red
/// bottom on screen; the old image, shown alone at the old place, must
/// paint that bottom where the element painted it.
#[test]
fn a_massive_capture_keeps_the_part_in_the_viewport() {
    for (top, expected) in [("-39950px", RED), ("0px", BLUE)] {
        let html = format!("<style>html {{ view-transition-name: none }} body {{ margin: 0; background: white }}\
            #t {{ position: absolute; left: 0; top: {top}; width: 50px; height: 40000px; view-transition-name: t;\
            background: linear-gradient(blue 0 50px, green 50px calc(100% - 50px), red calc(100% - 50px)) }}\
            html::view-transition-group(t) {{ animation: unset }}\
            html::view-transition-old(t) {{ animation: unset; opacity: 1 }}\
            html::view-transition-new(t) {{ animation: unset; opacity: 0 }}</style><div id=t></div>");
        let (mut renderer, mut doc, mut pm) = started(&html);
        let image = doc.active_view_transition().unwrap().named[0].old_image.as_ref().map(|image| (image.width, image.height));
        assert!(image.is_some_and(|(w, h)| w >= 50 && h >= 100), "{top}: captured {image:?}");
        assert_eq!(doc.activate_view_transition(), None);
        pm.fill(tiny_skia::Color::BLACK);
        renderer.render(&mut doc, &mut pm, 1.0);
        assert_eq!(pixel(&pm, 20, 20), expected, "{top}: captured {image:?}");
        assert_eq!(pixel(&pm, 120, 20), WHITE, "{top}");
    }
}

/// css-view-transitions-1 §named-and-transitioning: an element captured in
/// the active transition stays "named and transitioning" after its name is
/// removed mid-transition (WPT `element-is-grouping-during-animation`):
/// its new image is captured as a stacking context, and hit testing, which
/// shares the predicate, still orders it above the earlier positioned
/// sibling; once the transition ends both go back to the unnamed order.
#[test]
fn a_captured_element_stays_grouping_after_its_name_is_removed() {
    let html = "<style>html { view-transition-name: none } body { margin: 0 } div { width: 100px; height: 50px }\
        #a { position: relative; background: red }\
        #b { margin-top: -50px; background: green; view-transition-name: b }\
        html::view-transition-group(b) { animation: unset }\
        html::view-transition-old(b) { animation: unset; opacity: 0 }\
        html::view-transition-new(b) { animation: unset; opacity: 1 }</style>\
        <div id=a></div><div id=b></div>";
    let (mut renderer, mut doc, mut pm) = started(html);
    assert_eq!(doc.activate_view_transition(), None);
    let (a, b) = (doc.get_element_by_id("a").unwrap(), doc.get_element_by_id("b").unwrap());
    doc.set_attribute(b, "style", "view-transition-name: none");
    doc.update_computed_style(renderer.layout_engine());
    renderer.render(&mut doc, &mut pm, 1.0);
    assert!(doc.find_webcore(b).unwrap().captured_in_view_transition());
    assert_eq!(pixel(&pm, 50, 25), GREEN);
    assert_eq!(crate::layout::hit_test::hit_test_box_at(&doc.root, (50.0, 25.0), 0), b);
    doc.clear_view_transition();
    assert!(!doc.find_webcore(b).unwrap().captured_in_view_transition());
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(pixel(&pm, 50, 25), RED);
    assert_eq!(crate::layout::hit_test::hit_test_box_at(&doc.root, (50.0, 25.0), 0), a);
}

/// §7.3.1: an inline element's captured border box is the bounding box of
/// its fragments, as `getBoundingClientRect()` reads it (WPT
/// `inline-element-size`), not the box tree's empty inline rect.
#[test]
fn an_inline_element_is_captured_at_its_fragments_bounding_box() {
    let html = "<style>html { view-transition-name: none } body { margin: 0; font: 20px/1 sans-serif }\
        #t { background: green; view-transition-name: t }</style>x <span id=t>BOX</span>";
    let (_renderer, doc, _pm) = started(html);
    let t = doc.get_element_by_id("t").unwrap();
    let rect = doc.get_bounding_client_rect(t).unwrap();
    assert!(rect.w > 20.0 && rect.h > 10.0, "{rect:?}");
    let old = doc.active_view_transition().unwrap().named[0].old.clone().unwrap();
    assert_eq!((old.width, old.height), (rect.w, rect.h));
    assert_eq!((old.transform[4], old.transform[5]), (rect.x, rect.y));
}

/// The same past the viewport's far edge (WPT
/// `massive-element-below-viewport-offscreen-*`): a fixed element entirely
/// below the viewport keeps its top in the image; the group, moved to the
/// viewport origin by the page, shows it there.
#[test]
fn a_massive_offscreen_capture_keeps_its_near_edge() {
    massive_offscreen_capture(false, false);
    // As WPT builds it: `contain: paint` on the element, colour in children,
    // shown through the new image.
    massive_offscreen_capture(true, false);
    massive_offscreen_capture(true, true);
}

fn massive_offscreen_capture(children: bool, new: bool) {
    let content = if children {
        "#t { contain: paint } #t > div { height: 50px; background: blue } #t > .m { height: 39900px; background: green }"
    } else { "" };
    let body = if children { "<div></div><div class=m></div><div style='background:red'></div>" } else { "" };
    let html = "<style>html { view-transition-name: none } body { margin: 0; background: white }\
        #t { position: fixed; left: 0; top: 20000px; width: 50px; height: 40000px; view-transition-name: t;\
        background: linear-gradient(blue 0 50px, green 50px calc(100% - 50px), red calc(100% - 50px)) }\
        html::view-transition-group(t) { animation: unset; transform: unset; position: fixed; top: 0; left: 0 }\
        html::view-transition-old(t) { animation: unset; opacity: 1; object-fit: none }\
        html::view-transition-new(t) { animation: unset; opacity: 0; object-fit: none }</style><div id=t></div>";
    let mut html = html.replace("</style><div id=t></div>", &format!("{content}</style><div id=t>{body}</div>"));
    if new {
        html = html.replace("old(t) { animation: unset; opacity: 1", "old(t) { animation: unset; opacity: 0")
            .replace("new(t) { animation: unset; opacity: 0", "new(t) { animation: unset; opacity: 1");
    }
    let (mut renderer, mut doc, mut pm) = started(&html);
    let image = doc.active_view_transition().unwrap().named[0].old_image.as_ref()
        .map(|image| (image.width, image.height, image.ink_outset));
    assert_eq!(doc.activate_view_transition(), None);
    pm.fill(tiny_skia::Color::BLACK);
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(pixel(&pm, 20, 20), BLUE, "children {children} new {new}: captured {image:?}");
}

/// The view transition pseudo-element ids are a reserved range of their
/// own: no id in it is a node, shadow, document, window, visual viewport or
/// `MediaQueryList` id, and every id `pseudo_id` hands out falls in it.
#[test]
fn view_transition_pseudo_ids_overlap_no_other_reserved_range() {
    use crate::dom::events::*;
    use crate::css::view_transition::{pseudo_id, VtPseudo};
    let (first, last) = (VIEW_TRANSITION_PSEUDO_FIRST, VIEW_TRANSITION_PSEUDO_LAST);
    assert!(last < first);
    // Below the MediaQueryList range, which sits below the visual viewport,
    // shadow, document and window ids.
    assert!(first < MEDIA_QUERY_LIST_TARGET_LAST);
    assert!(MEDIA_QUERY_LIST_TARGET_FIRST < VISUAL_VIEWPORT_TARGET);
    for id in [first, last, first - 1, last + 1] {
        assert!(is_view_transition_pseudo(id));
        assert!(!is_media_query_list_target(id) && !is_visual_viewport_target(id)
            && !is_document_target(id) && id != WINDOW_TARGET
            && !crate::dom::arena::is_shadow_node_id(id), "{id}");
    }
    for id in [first + 1, last - 1, MEDIA_QUERY_LIST_TARGET_LAST, VISUAL_VIEWPORT_TARGET,
        DOCUMENT_TARGET, WINDOW_TARGET, u32::MAX - 2, 1] {
        assert!(!is_view_transition_pseudo(id), "{id}");
    }
    for id in [SCOPED_VIEW_TRANSITION_PSEUDO_FIRST, SCOPED_VIEW_TRANSITION_PSEUDO_LAST] {
        assert!(is_view_transition_pseudo(id) && is_scoped_view_transition_pseudo(id));
        assert!(!is_document_view_transition_pseudo(id) && !is_media_query_list_target(id)
            && !is_visual_viewport_target(id) && !is_document_target(id) && id != WINDOW_TARGET
            && !crate::dom::arena::is_shadow_node_id(id), "{id}");
        assert!(crate::css::view_transition::pseudo_of_id(id).is_none());
    }
    assert!(!is_view_transition_pseudo(SCOPED_VIEW_TRANSITION_PSEUDO_LAST - 1));
    let kinds = [VtPseudo::Root, VtPseudo::Group, VtPseudo::ImagePair, VtPseudo::Old, VtPseudo::New,
        VtPseudo::GroupChildren];
    let mut seen = std::collections::HashSet::new();
    for slot in [0usize, 1, 2, 1000] {
        for kind in kinds {
            let id = pseudo_id(Some(slot), kind).unwrap();
            assert!(is_view_transition_pseudo(id));
            assert!(kind == VtPseudo::Root || seen.insert(id), "{slot} {kind:?} reuses {id}");
            let expected_slot = (kind != VtPseudo::Root).then_some(slot);
            assert_eq!(crate::css::view_transition::pseudo_of_id(id), Some((expected_slot, kind)));
        }
    }
    // A slot past the range is refused rather than wrapped into another range.
    assert_eq!(pseudo_id(Some(1 << 20), VtPseudo::Group), None);
}

#[test]
fn nested_view_transition_groups_follow_named_ancestors_and_keep_exits() {
    use crate::css::view_transition::{pseudo_id, pseudo_selector, VtPseudo};
    let html = r"<style>
        html { view-transition-name: none }
        #outer { position:relative; z-index:2; view-transition-name: Out\,er; view-transition-group:contain }
        #middle { view-transition-name:middle }
        #closest { view-transition-name:closest; view-transition-group:nearest }
        #explicit { view-transition-name:explicit; view-transition-group:Out\,er }
        #fallback { view-transition-name:fallback; view-transition-group:out\,er }
        #vanishing { view-transition-name:vanishing; view-transition-group:contain }
        #leaving { view-transition-name:leaving }
        ::view-transition-group(Out\,er) { color: red }
        ::view-transition-group-children(Out\,er) { color: blue }
        ::view-transition-group(middle):only-child { color: lime }
        ::view-transition-group-children(middle) { color: green }
        ::view-transition-image-pair(middle):only-child { color: aqua }
        </style><div id=outer><div id=vanishing><div id=leaving>leaving</div></div>
        <div id=middle><div id=closest>
        <div id=explicit>explicit</div><div id=fallback>fallback</div>
        </div></div></div>";
    let (mut renderer, mut doc, _) = started(html);
    let root = doc.document_element().unwrap();
    let explicit = doc.get_element_by_id("explicit").unwrap();
    let vanishing = doc.get_element_by_id("vanishing").unwrap();
    doc.remove_child(explicit);
    doc.remove_child(vanishing);
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.activate_view_transition(), None);
    let active = doc.active_view_transition().unwrap();
    let named = &active.named;
    let parent = |name: &str| named.iter().find(|capture| capture.name == name).unwrap()
        .group_parent.map(|index| named[index].name.as_str());
    assert_eq!(parent("Out,er"), None);
    assert_eq!(parent("middle"), Some("Out,er"));
    assert_eq!(parent("closest"), Some("middle"));
    assert_eq!(parent("explicit"), Some("Out,er"));
    assert_eq!(parent("fallback"), Some("closest"));
    assert_eq!(parent("vanishing"), Some("Out,er"));
    assert_eq!(parent("leaving"), Some("vanishing"));
    let id = pseudo_id(active.pseudo_slot("Out,er"), VtPseudo::GroupChildren).unwrap();
    assert_eq!(pseudo_selector(&doc, id).as_deref(), Some(r"::view-transition-group-children(Out\,er)"));
    let color = |pseudo| doc.computed_style_pseudo_property_current(root, pseudo, "color");
    assert_eq!(color("::view-transition-group(middle)"), "rgb(0, 0, 255)");
    assert_eq!(color("::view-transition-image-pair(middle)"), "rgb(0, 0, 255)");
    assert_eq!(color("::view-transition-group(closest)"), "rgb(0, 128, 0)");
    assert_eq!(color("::view-transition-group-children(fallback)"), "");
}

#[test]
fn nested_view_transition_groups_share_scaled_border_clip_for_paint_and_hit() {
    let html = "<style>
        html { view-transition-name:none }
        body { margin:0; background:white }
        #under { position:absolute; inset:0 }
        #parent { position:absolute; left:30px; top:20px; width:80px; height:40px;
            view-transition-name:parent; view-transition-group:contain;
            border-style:solid; border-color:transparent; border-width:5px 3px 2px 7px;
            transform-origin:0 0; transform:scale(1.5) }
        #child, #front { position:absolute; left:60px; top:8px; width:50px; height:20px;
            background:blue; view-transition-name:child }
        #front { z-index:3; top:14px; height:10px; background:red; view-transition-name:front }
        ::view-transition { pointer-events:none }
        ::view-transition-group(*) { animation-play-state:paused }
        ::view-transition-group-children(parent) { overflow:clip }
        ::view-transition-old(*) { animation:none; opacity:1 }
        ::view-transition-new(*) { animation:none; opacity:0 }
        ::view-transition-old(child) { pointer-events:auto }
        </style><div id=under></div><div id=parent><div id=front></div><div id=child></div></div>";
    let (mut renderer, mut doc, mut pm) = started(html);
    assert_eq!(doc.activate_view_transition(), None);
    let root = doc.document_element().unwrap();
    let under = doc.get_element_by_id("under").unwrap();
    assert_eq!(doc.computed_style_pseudo_property_current(root, "::view-transition-group-children(parent)",
        "border-left-width"), "7px");
    assert_eq!(doc.element_from_point(140.0, 45.0), Some(root));
    assert_eq!(doc.element_from_point(168.0, 45.0), Some(under));
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(pixel(&pm, 140, 45), BLUE);
    assert_eq!(pixel(&pm, 140, 53), RED);
    assert_eq!(pixel(&pm, 168, 45), WHITE);
    assert_eq!(pixel(&pm, 168, 53), WHITE);
}

#[test]
fn nested_transition_children_animate_width_radius_and_corner_shape() {
    let epoch = std::time::Instant::now();
    let clock = Clock::at(epoch);
    let html = "<style>
        html { view-transition-name:none }
        #parent { width:40px; height:30px; border:12px solid; border-radius:20px;
            corner-shape:bevel; view-transition-name:parent; view-transition-group:contain }
        #parent.updated { border-width:30px; border-radius:40px; corner-shape:squircle }
        #child { view-transition-name:child; width:10px; height:10px }
        ::view-transition-group(*), ::view-transition-old(*), ::view-transition-new(*) { animation:none }
        ::view-transition-group-children(parent) { animation-duration:1s; animation-timing-function:linear;
            animation-fill-mode:both }
        </style><div id=parent><div id=child></div></div>";
    let (mut renderer, mut doc, _) = started(html);
    let parent = doc.get_element_by_id("parent").unwrap();
    doc.set_attribute(parent, "class", "updated");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.activate_view_transition(), None);
    let root = doc.document_element().unwrap();
    let pseudo = "::view-transition-group-children(parent)";
    assert_eq!(doc.active_animations.len(), 1);
    assert_eq!(crate::css::view_transition::pseudo_selector(&doc, doc.active_animations[0].element_id)
        .as_deref(), Some(pseudo));
    for (elapsed_ms, width, radius, shape) in [(0, "12px", "20px", "superellipse(0)"),
        (500, "21px", "30px", "superellipse(0.793851)"), (1000, "30px", "40px", "superellipse(2)")]
    {
        clock.set(epoch + std::time::Duration::from_millis(elapsed_ms));
        let value = |property| doc.computed_style_pseudo_property_current(root, pseudo, property);
        assert_eq!(value("border-width"), width, "{elapsed_ms}ms");
        assert_eq!(value("border-radius"), radius, "{elapsed_ms}ms");
        assert_eq!(value("corner-shape"), shape, "{elapsed_ms}ms");
    }
}

#[test]
fn nested_transition_children_clip_to_the_captured_corner_shape() {
    let html = "<style>
        html { view-transition-name:none }
        body { margin:0; background:white }
        #under { position:absolute; inset:0 }
        #parent { position:absolute; left:20px; top:10px; width:70px; height:70px;
            border-radius:20px; corner-shape:bevel; view-transition-name:parent;
            view-transition-group:contain }
        #child { position:absolute; inset:0; background:blue; view-transition-name:child }
        ::view-transition { pointer-events:none }
        ::view-transition-group(*) { animation-play-state:paused }
        ::view-transition-group-children(parent) { overflow:clip }
        ::view-transition-old(*) { animation:none; opacity:1 }
        ::view-transition-old(child) { pointer-events:auto }
        ::view-transition-new(*) { display:none }
        </style><div id=under></div><div id=parent><div id=child></div></div>";
    let (mut renderer, mut doc, mut pm) = started(html);
    let root = doc.document_element().unwrap();
    let under = doc.get_element_by_id("under").unwrap();
    assert_eq!(doc.activate_view_transition(), None);
    assert_eq!(doc.element_from_point(22.0, 12.0), Some(under));
    assert_eq!(doc.element_from_point(65.0, 45.0), Some(root));
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(pixel(&pm, 22, 12), WHITE);
    assert_eq!(pixel(&pm, 65, 45), BLUE);
}

#[test]
fn nested_transition_group_none_opts_out_of_the_containing_clip() {
    let html = "<style>
        html { view-transition-name:none }
        body { margin:0; background:white }
        #under { position:absolute; inset:0 }
        #parent { position:absolute; left:20px; top:10px; width:50px; height:60px;
            view-transition-name:parent; view-transition-group:contain; box-sizing:border-box;
            border-style:solid; border-color:transparent; border-width:3px 2px 1px 5px;
            border-radius:9px }
        #inner, #popout { position:absolute; left:40px; width:40px; height:14px;
            view-transition-name:match-element }
        #inner { top:8px; background:blue; view-transition-group:unknown-name }
        #popout { top:32px; background:red; view-transition-group:none }
        ::view-transition { pointer-events:none }
        ::view-transition-group(*) { animation-play-state:paused }
        ::view-transition-group-children(parent) { overflow:clip }
        ::view-transition-old(*) { animation:none; opacity:1; pointer-events:auto }
        ::view-transition-new(*) { display:none }
        </style><div id=under></div><div id=parent><div id=inner></div><div id=popout></div></div>";
    let (mut renderer, mut doc, mut pm) = started(html);
    assert_eq!(doc.activate_view_transition(), None);
    let captured = &doc.active_view_transition().unwrap().named;
    let containing_name = |element| {
        let element = doc.get_element_by_id(element).unwrap();
        captured.iter().find(|capture| capture.new_element == Some(element)).unwrap()
            .group_parent.map(|index| captured[index].name.as_str())
    };
    assert_eq!(containing_name("inner"), Some("parent"));
    assert_eq!(containing_name("popout"), None);
    let root = doc.document_element().unwrap();
    let under = doc.get_element_by_id("under").unwrap();
    assert_eq!(doc.element_from_point(90.0, 23.0), Some(under));
    assert_eq!(doc.element_from_point(90.0, 48.0), Some(root));
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(pixel(&pm, 67, 23), BLUE);
    assert_eq!(pixel(&pm, 90, 23), WHITE);
    assert_eq!(pixel(&pm, 90, 48), RED);
}

/// An author `object-view-box` on `::view-transition-new()` selects from
/// the element's border box (§3.2.5), composed with the capture's ink
/// outsets: here a box shadow grows the image, and `inset(50px 0 0 0)`
/// still starts the view at the box's own half-way line.
#[test]
fn an_author_object_view_box_is_over_the_border_box() {
    let html = "<style>html { view-transition-name: none } body { margin: 0; background: white }\
        #t { width: 100px; height: 100px; view-transition-name: t; box-shadow: 0 -30px 0 red;\
            background: linear-gradient(green 0 50px, blue 50px) }\
        html::view-transition-group(t) { animation: unset; transform: unset; position: absolute; top: 40px; left: 0 }\
        html::view-transition-old(t) { animation: unset; opacity: 0 }\
        html::view-transition-new(t) { animation: unset; opacity: 1; height: 100%;\
            object-view-box: inset(50px 0 0 0); object-fit: none; object-position: 0 0 }</style><div id=t></div>";
    let (mut renderer, mut doc, mut pm) = started(html);
    assert_eq!(doc.activate_view_transition(), None);
    pm.fill(tiny_skia::Color::BLACK);
    renderer.render(&mut doc, &mut pm, 1.0);
    assert_eq!(pixel(&pm, 20, 45), BLUE);
    assert_eq!(pixel(&pm, 20, 85), BLUE);
}

/// WPT `massive-element-below-viewport-offscreen-new` as written, at its
/// 800x600 viewport: the new image of a fixed element wholly below the
/// viewport keeps its top edge.
#[test]
fn an_offscreen_fixed_element_below_the_viewport_is_captured() {
    let mut results = Vec::new();
    for (vw, vh) in [(800u32, 600u32), (200, 100)] {
        for extra in ["", "html { view-transition-name: none }", "body { margin: 0 }"] {
            results.push(((vw, vh, extra), offscreen_fixed_capture(vw, vh, extra)));
        }
    }
    assert!(results.iter().all(|(_, ok)| ok.is_ok()), "{results:#?}");
}

fn offscreen_fixed_capture(vw: u32, vh: u32, extra: &str) -> Result<(), String> {
    let html = format!("<style>{extra} .t {{ position: fixed; top: 20000px; left: 0; contain: paint; width: 100px; height: 40000px;\
            view-transition-name: target }}\
        .top {{ height: 100px; background: blue }} .middle {{ height: 39800px; background: green }}\
        .bottom {{ height: 100px; background: red }}\
        html::view-transition-old(*), html::view-transition-new(*) {{ object-fit: none }}\
        html::view-transition-group(target) {{ animation: unset; transform: unset; position: fixed; top: 0; left: 0 }}\
        html::view-transition-old(target) {{ animation: unset; opacity: 0 }}\
        html::view-transition-new(target) {{ animation: unset; opacity: 1 }}\
        html::view-transition-group(root) {{ animation: unset; opacity: 0 }}</style>\
        <div class=t><div class=top></div><div class=middle></div><div class=bottom></div></div>");
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(&html, vw as f32, vh as f32);
    let mut pm = Pixmap::new(vw, vh).unwrap();
    renderer.render(&mut doc, &mut pm, 1.0);
    doc.start_view_transition(Vec::new());
    assert_eq!(renderer.capture_view_transition_old(&mut doc), None);
    assert_eq!(doc.activate_view_transition(), None);
    renderer.render(&mut doc, &mut pm, 1.0);
    let vt = doc.active_view_transition().unwrap();
    let images = vt.named.iter().map(|c| c.new_image.as_ref().map(|i| (i.width, i.height, i.ink_outset,
        i.pixels.chunks(4).filter(|p| p[3] != 0).count()))).collect::<Vec<_>>();
    (pixel(&pm, 20, 20) == BLUE).then_some(()).ok_or(format!("{:?} {images:?}", pixel(&pm, 20, 20)))
}

/// §7.4 lets the UA clip a captured image to an implementation-defined
/// area that keeps the visible part: a 100000px square fixed element gets
/// an image of at most 16384 device px per axis and 32 Mpx in all, and its
/// part in the viewport still shows.
#[test]
fn a_huge_capture_surface_is_capped() {
    let html = "<style>html { view-transition-name: none } body { margin: 0; background: white }\
        #t { position: fixed; left: -50000px; top: -50000px; width: 100000px; height: 100000px;\
            background: blue; view-transition-name: t }\
        html::view-transition-group(t) { animation-duration: 300s }\
        html::view-transition-old(t) { animation: unset; opacity: 1 }\
        html::view-transition-new(t) { animation: unset; opacity: 0 }</style><div id=t></div>";
    let (mut renderer, mut doc, mut pm) = started(html);
    let image = doc.active_view_transition().unwrap().named[0].old_image.clone().unwrap();
    assert!(image.width <= 16_384 && image.height <= 16_384, "{}x{}", image.width, image.height);
    assert!(image.width as u64 * image.height as u64 <= 32 * 1024 * 1024, "{}x{}", image.width, image.height);
    assert!(image.width >= 200 && image.height >= 100, "{}x{}", image.width, image.height);
    assert_eq!(doc.activate_view_transition(), None);
    pm.fill(tiny_skia::Color::BLACK);
    renderer.render(&mut doc, &mut pm, 1.0);
    for (x, y) in [(1, 1), (100, 50), (198, 98)] {
        assert_eq!(pixel(&pm, x, y), BLUE, "({x}, {y}) of a {}x{} image", image.width, image.height);
    }
}

/// Twenty massive named elements: one capture pass takes at most its
/// budget (32 Mpx, 128 MiB) beyond the viewport-sized window every image
/// keeps, so a transition's images stay bounded however many names it has
/// (§7.4 implementation-defined clipping), and each still shows its part in
/// the viewport.
#[test]
fn many_massive_captures_share_one_budget() {
    let mut css = String::from("html { view-transition-name: none } body { margin: 0; background: white }\
        div { position: fixed; left: -50000px; top: -50000px; width: 100000px; height: 100000px; background: blue }\
        ::view-transition-group(*) { animation-duration: 300s }\
        ::view-transition-old(*) { animation: unset; opacity: 1 } ::view-transition-new(*) { animation: unset; opacity: 0 }");
    let mut body = String::new();
    for i in 0..20 {
        css.push_str(&format!("#d{i} {{ view-transition-name: n{i} }}"));
        body.push_str(&format!("<div id=d{i}></div>"));
    }
    let (mut renderer, mut doc, mut pm) = started(&format!("<style>{css}</style>{body}"));
    assert_eq!(doc.activate_view_transition(), None);
    pm.fill(tiny_skia::Color::BLACK);
    renderer.render(&mut doc, &mut pm, 1.0);
    let vt = doc.active_view_transition().unwrap();
    assert_eq!(vt.named.len(), 20);
    let window = 200u64 * 100;
    for pass in [0, 1] {
        let sizes: Vec<(u32, u32)> = vt.named.iter().map(|c| if pass == 0 { &c.old_image } else { &c.new_image })
            .map(|image| image.as_ref().map(|i| (i.width, i.height)).unwrap()).collect();
        let total: u64 = sizes.iter().map(|(w, h)| *w as u64 * *h as u64).sum();
        assert!(total <= 32 * 1024 * 1024 + 20 * window, "pass {pass}: {total} px in {sizes:?}");
        assert!(sizes.iter().all(|(w, h)| *w >= 200 && *h >= 100), "pass {pass}: {sizes:?}");
    }
    assert_eq!(pixel(&pm, 100, 50), BLUE);
}

/// Cross-document view transitions (css-view-transitions-2 §7.3/§7.4): the
/// old document's capture, handed over as `ViewTransitionParams`, paints
/// in the new document's transition, which needs both documents to opt in.
#[test]
fn cross_document_old_state_reaches_the_new_document() {
    const OPT_IN: &str = "@view-transition { navigation: auto; types: slide }";
    let old_html = MOVING.replace("<style>", &format!("<style>{OPT_IN} "));
    let mut renderer = Renderer::new();
    let mut old = renderer.load_html_vp(&old_html, 200.0, 100.0);
    let mut pm = Pixmap::new(200, 100).unwrap();
    renderer.render(&mut old, &mut pm, 1.0);
    // A reload never transitions.
    assert!(old.start_outbound_view_transition(true).is_none());
    let (_, types, skipped) = old.start_outbound_view_transition(false).expect("the old document opts in");
    assert_eq!((types, skipped), (vec!["slide".to_string()], None));
    assert_eq!(renderer.capture_view_transition_old(&mut old), None);
    let params = old.take_outbound_view_transition_params().expect("captured");
    assert!(params.named.iter().all(|capture| capture.old_subject.is_none()));
    assert!(old.active_view_transition().is_none());
    assert_eq!(params.named.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["t"]);

    // A new document without the opt-in skips it.
    let mut renderer = Renderer::new();
    let mut plain = renderer.load_html_vp(MOVING, 200.0, 100.0);
    assert!(plain.start_inbound_view_transition(params.clone()).is_none());

    let new_html = old_html.replace("left: 0;", "left: 100px;").replace("background: red", "background: blue");
    let mut new = renderer.load_html_vp(&new_html, 200.0, 100.0);
    renderer.render(&mut new, &mut pm, 1.0);
    let (_, types) = new.start_inbound_view_transition(params).expect("both documents opt in");
    assert_eq!(types, ["slide"]);
    assert_eq!(new.active_view_transition().map(|vt| vt.phase), Some(VtPhase::UpdateCallbackCalled));
    assert_eq!(new.activate_view_transition(), None);
    renderer.render(&mut new, &mut pm, 1.0);
    // The group sits at the new element's place and shows the old image.
    assert_eq!(pixel(&pm, 125, 25), RED);
    assert_eq!(pixel(&pm, 25, 25), WHITE);
}

/// `pageswap`'s `skipTransition()` leaves nothing to hand over.
#[test]
fn a_skipped_outbound_transition_hands_over_nothing() {
    let mut renderer = Renderer::new();
    let mut old = renderer.load_html_vp(&MOVING.replace("<style>", "<style>@view-transition { navigation: auto } "),
        200.0, 100.0);
    let (id, _, _) = old.start_outbound_view_transition(false).unwrap();
    assert_eq!(old.skip_view_transition("AbortError"), Some(VtEnd::Skipped(id, "AbortError")));
    assert_eq!(renderer.capture_view_transition_old(&mut old), None);
    assert!(old.take_outbound_view_transition_params().is_none());
}

#[test]
fn scoped_shadow_discovery_retains_its_adopted_name_class_and_group() {
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp("<div id=host></div>", 150.0, 100.0);
    let host = doc.get_element_by_id("host").unwrap();
    let shadow = doc.attach_shadow(host, crate::types::ShadowMode::Closed).unwrap();
    assert!(doc.set_shadow_inner_html(host, "<div id=scope><div id=tile></div></div>"));
    let scope = doc.shadow_query_selector(host, "#scope").unwrap();
    let tile = doc.shadow_query_selector(host, "#tile").unwrap();
    let sheet = doc.create_constructed_sheet(None);
    doc.replace_constructed_sheet(sheet, "
        #scope { width:80px; height:40px; view-transition-name:owner; view-transition-group:contain }
        #tile { width:20px; height:16px; background:#00f;
                view-transition-name:tile; view-transition-class:accent }
    ");
    doc.set_shadow_adopted_stylesheets(shadow, vec![sheet]);

    let (id, _) = doc.start_element_view_transition(scope, vec![]);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, scope, id), None);
    let old = doc.active_element_view_transition(scope).unwrap();
    let old_capture = old.named.iter().find(|capture| capture.name == "tile").unwrap();
    assert_eq!(old_capture.old_subject, Some(crate::dom::view_transition::CaptureSubject::Element(tile)));
    assert_eq!(old_capture.classes, ["accent"]);
    assert!(old_capture.old_image.is_some());
    assert_eq!(doc.capture_element_view_transition_new(scope, id, renderer.layout_engine()), None);
    let state = doc.active_element_view_transition(scope).unwrap();
    let capture = state.named.iter().find(|capture| capture.name == "tile").unwrap();
    assert_eq!(capture.new_element, Some(tile));
    assert_eq!(capture.classes, ["accent"]);
    assert_eq!(state.named[capture.group_parent.unwrap()].new_element, Some(scope));
}

#[test]
fn scoped_transition_pseudos_use_their_exact_origin_for_cascade_and_inheritance() {
    use crate::css::view_transition::{pseudo_tree, scoped_pseudo_tree};
    use crate::types::{Color, Position};

    let html = "<style>
        html { view-transition-name:none }
        body { margin:0 }
        #first { color:blue; view-transition-name:none }
        #second { color:green; view-transition-name:none }
        .named { width:20px; height:15px; view-transition-name:item }
        :root::view-transition-group(item) { color:lime }
        #first::view-transition-group(item) { color:red }
        #second::view-transition-new(item) { color:blue }
        </style><div class=named></div>
        <div id=first><div class=named></div></div>
        <div id=second><div class=named></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let first = doc.get_element_by_id("first").unwrap();
    let second = doc.get_element_by_id("second").unwrap();
    let (first_id, _) = doc.start_element_view_transition(first, Vec::new());
    let (second_id, _) = doc.start_element_view_transition(second, Vec::new());
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, first, first_id), None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, second, second_id), None);
    assert!(scoped_pseudo_tree(&doc, first, first_id).is_none());
    assert_eq!(doc.capture_element_view_transition_new(first, first_id, renderer.layout_engine()), None);
    assert_eq!(doc.capture_element_view_transition_new(second, second_id, renderer.layout_engine()), None);
    assert!(scoped_pseudo_tree(&doc, first, second_id).is_none());

    let a = scoped_pseudo_tree(&doc, first, first_id).unwrap();
    let b = scoped_pseudo_tree(&doc, second, second_id).unwrap();
    assert_eq!(a.root.style.box_.position, Position::Absolute);
    assert_eq!(b.root.style.box_.position, Position::Absolute);
    assert_eq!(a.root.style.text.color, Color::rgb(0, 0, 255));
    assert_eq!(b.root.style.text.color, Color::rgb(0, 128, 0));
    assert_eq!(a.groups[0].group.style.text.color, Color::rgb(255, 0, 0));
    assert_eq!(a.groups[0].old.as_ref().unwrap().style.text.color, Color::rgb(255, 0, 0));
    assert_eq!(b.groups[0].group.style.text.color, Color::rgb(0, 128, 0));
    assert_eq!(b.groups[0].new.as_ref().unwrap().style.text.color, Color::rgb(0, 0, 255));

    let _ = doc.start_view_transition(Vec::new());
    assert_eq!(renderer.capture_view_transition_old(&mut doc), None);
    assert_eq!(doc.activate_view_transition(), None);
    let global = pseudo_tree(&doc, crate::dom::view_transition::now()).unwrap();
    assert_eq!(global.groups[0].group.style.text.color, Color::rgb(0, 255, 0));
}

#[test]
fn scoped_group_keyframes_resolve_live_pseudo_variables() {
    use crate::css::view_transition::{VtPseudo, pseudo_effect_keyframes};
    use std::time::{Duration, Instant};

    let html = "<style>
        :root { --size:200px }
        #scope { width:400px; height:200px; view-transition-name:none }
        #scope.big { --size:300px !important }
        #scope::view-transition-group(item) { animation:reveal 10s steps(1, jump-start) }
        #part { width:100px; height:100px; background:green; view-transition-name:item }
        @keyframes reveal { from { transform:translateX(0px); clip-path:inset(10px) }
            to { transform:translateX(calc(var(--size, 0px) / 2)); clip-path:inset(30px) } }
        </style><div id=scope><div id=part></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 500.0, 260.0);
    let owner = doc.get_element_by_id("scope").unwrap();
    let epoch = Instant::now();
    let clock = Clock::at(epoch);
    let (id, _) = doc.start_element_view_transition(owner, Vec::new());
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);
    assert_eq!(doc.capture_element_view_transition_new(owner, id, renderer.layout_engine()), None);
    assert_eq!(renderer.publish_element_view_transition_layer(&mut doc, owner, id), None);
    let group = doc.scoped_view_transition_pseudo_id(owner, id, Some(0), VtPseudo::Group).unwrap();
    let selector = "::view-transition-group(item)";
    let assert_sample = |doc: &crate::types::Document, size, transform| {
        let style = crate::css::view_transition::pseudo_style_for_origin(doc, owner, selector).unwrap();
        assert_eq!(style.custom_props.get("--size").map(String::as_str), Some(size));
        assert_eq!(doc.computed_style_pseudo_property_current(owner, selector, "transform"), transform);
    };
    clock.set(epoch + Duration::from_millis(16));
    assert_sample(&doc, "200px", "matrix(1, 0, 0, 1, 100, 0)");

    doc.set_attribute(owner, "class", "big");
    doc.update_computed_style(renderer.layout_engine());
    assert_sample(&doc, "300px", "matrix(1, 0, 0, 1, 150, 0)");
    let frames = pseudo_effect_keyframes(&doc, group, "reveal", 0).unwrap();
    let endpoint = frames.iter().find(|stop| stop.offset == 1.0).unwrap();
    let transform = endpoint.properties.iter().find(|(name, _)| name == "transform").unwrap();
    assert!(transform.1.contains("300px") && !transform.1.contains("var("), "{transform:?}");
}

#[test]
fn scoped_transition_pseudos_inherit_from_the_rendered_slotted_owner() {
    use crate::css::view_transition::scoped_pseudo_tree;
    use crate::types::Color;

    let html = "<style>
        #host { color:red }
        #named { width:20px; height:15px; view-transition-name:item }
        </style><div id=host><template shadowrootmode=open>
        <style>slot { color:green }</style><slot></slot></template>
        <div id=owner><div id=named></div></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let owner = doc.get_element_by_id("owner").unwrap();
    let (id, skipped) = doc.start_element_view_transition(owner, Vec::new());
    assert_eq!(skipped, None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);
    assert_eq!(doc.capture_element_view_transition_new(owner, id, renderer.layout_engine()), None);

    let rendered = doc.projected_render_copy(owner).unwrap();
    assert_eq!(rendered.style.text.color, Color::rgb(0, 128, 0));
    let tree = scoped_pseudo_tree(&doc, owner, id).unwrap();
    assert_eq!(tree.root.style.text.color, rendered.style.text.color);
    let state = doc.active_element_view_transition(owner).unwrap();
    let item = tree.groups.iter().find(|group| state.named[group.capture].name == "item").unwrap();
    assert_eq!(item.group.style.text.color, rendered.style.text.color);
    assert_eq!(item.old.as_ref().unwrap().style.text.color, rendered.style.text.color);
    assert_eq!(item.new.as_ref().unwrap().style.text.color, rendered.style.text.color);
}

#[test]
fn scoped_transition_ua_defaults_respect_authored_none_and_active_types() {
    let html = "<style>
        html { view-transition-name:none }
        .scope { width:40px; height:30px }
        #unnamed { color:blue }
        #optout { view-transition-name:none; view-transition-group:none }
        #part { width:15px; height:10px }
        body:has(> #unnamed:active-view-transition-type(baz)) #part { view-transition-name:part }
        </style><div id=unnamed class=scope><div id=part></div></div><div id=optout class=scope></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let unnamed = doc.get_element_by_id("unnamed").unwrap();
    let optout = doc.get_element_by_id("optout").unwrap();
    let part = doc.get_element_by_id("part").unwrap();
    assert_eq!(doc.query_selector(":active-view-transition"), None);
    assert_eq!(doc.computed_style_property(unnamed, "view-transition-name"), "none");

    let (first_id, _) = doc.start_element_view_transition(unnamed, vec!["baz".into()]);
    let (second_id, _) = doc.start_element_view_transition(optout, vec!["peer".into()]);
    assert_eq!(doc.query_selector("#unnamed:active-view-transition-type(baz)"), Some(unnamed));
    assert_eq!(doc.query_selector("#optout:active-view-transition-type(baz)"), None);
    assert_eq!(doc.query_selector("#optout:active-view-transition-type(peer)"), Some(optout));
    assert_eq!(doc.computed_style_property(unnamed, "view-transition-name"), "root");
    assert_eq!(doc.computed_style_property(unnamed, "view-transition-group"), "contain");
    assert_eq!(doc.computed_style_property(optout, "view-transition-name"), "none");
    assert_eq!(doc.computed_style_property(optout, "view-transition-group"), "none");
    assert_eq!(doc.computed_style_property(part, "view-transition-name"), "part");

    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, unnamed, first_id), None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, optout, second_id), None);
    let scoped = doc.active_element_view_transition(unnamed).unwrap();
    assert_eq!(scoped.named.iter().map(|capture| capture.name.as_str()).collect::<Vec<_>>(), ["root", "part"]);
    assert_eq!(scoped.named[1].old_group_name, Some(crate::dom::view_transition::CaptureName::Authored("root".into())));
    assert!(doc.active_element_view_transition(optout).unwrap().named.is_empty());

    let mut independent = doc.clone();
    assert_eq!(independent.query_selector(":active-view-transition"), None);
    assert_eq!(independent.computed_style_property(unnamed, "view-transition-name"), "none");
    assert_eq!(independent.computed_style_property(part, "view-transition-name"), "none");

    let environment = crate::css::cascade_preparation::CascadeDocumentEnvironment::capture(&doc);
    assert!(environment.matches(&doc));
    let (replacement, skipped) = doc.start_element_view_transition(unnamed, vec!["new".into()]);
    assert_eq!(skipped, Some(VtEnd::Skipped(first_id, "AbortError")));
    assert!(!environment.matches(&doc));
    assert_eq!(doc.query_selector("#unnamed:active-view-transition-type(baz)"), None);
    assert_eq!(doc.query_selector("#unnamed:active-view-transition-type(new)"), Some(unnamed));
    assert_eq!(doc.computed_style_property(part, "view-transition-name"), "none");

    let pending_environment = crate::css::cascade_preparation::CascadeDocumentEnvironment::capture(&doc);
    let (latest, skipped) = doc.start_element_view_transition(unnamed, vec!["baz".into()]);
    assert_eq!(skipped, Some(VtEnd::Skipped(replacement, "AbortError")));
    assert!(!pending_environment.matches(&doc));
    assert_eq!(doc.computed_style_property(part, "view-transition-name"), "part");
    assert_eq!(doc.skip_element_view_transition(unnamed, latest, "AbortError"), Some(VtEnd::Skipped(latest, "AbortError")));
    assert_eq!(doc.query_selector("#unnamed:active-view-transition"), None);
    assert_eq!(doc.query_selector("#optout:active-view-transition"), Some(optout));
    assert_eq!(doc.computed_style_property(unnamed, "view-transition-name"), "none");
}

#[test]
fn scoped_old_and_new_geometry_use_the_owners_inner_origin() {
    let html = "<!doctype html><style>
        body { margin:0; background:white }
        #owner { position:absolute; left:80px; top:60px; width:80px; height:50px;
            border:4px solid transparent; transform:scale(0); view-transition-name:scope }
        #owner.updated { left:125px; top:95px; border-width:6px; transform:scale(.5) }
        #part { position:absolute; left:20px; top:25px; width:13px; height:10px;
            background:green; view-transition-name:part; transform:translate(3px,4px) }
        #part.updated { left:38px; top:37px }
        </style><div id=owner><div id=part></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 240.0, 180.0);
    let owner = doc.get_element_by_id("owner").unwrap();
    let part = doc.get_element_by_id("part").unwrap();
    let (id, _) = doc.start_element_view_transition(owner, vec![]);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);
    doc.set_attribute(owner, "class", "updated");
    doc.set_attribute(part, "class", "updated");
    assert_eq!(doc.capture_element_view_transition_new(owner, id, renderer.layout_engine()), None);

    let state = doc.active_element_view_transition(owner).unwrap();
    let scope = state.named.iter().find(|capture| capture.name == "scope").unwrap();
    let part = state.named.iter().find(|capture| capture.name == "part").unwrap();
    let old_scope = scope.old.as_ref().unwrap();
    let new_scope = scope.new.as_ref().unwrap();
    assert_eq!((old_scope.width, old_scope.height), (88.0, 58.0));
    assert_eq!((new_scope.width, new_scope.height), (92.0, 62.0));
    assert_eq!(old_scope.transform, [1.0, 0.0, 0.0, 1.0, -4.0, -4.0]);
    assert_eq!(new_scope.transform, [1.0, 0.0, 0.0, 1.0, -6.0, -6.0]);
    assert_eq!(part.old.as_ref().unwrap().transform, [1.0, 0.0, 0.0, 1.0, 23.0, 29.0]);
    assert_eq!(part.new.as_ref().unwrap().transform, [1.0, 0.0, 0.0, 1.0, 41.0, 41.0]);
}

#[test]
fn auto_nested_groups_clip_only_for_their_overflow_clipping_owner() {
    let html = "<style>
        .scope { width:64px; height:32px }
        .part { width:24px; height:48px; view-transition-name:part; background:blue }
        #clipped, #overridden { overflow:clip }
        #overridden::view-transition-group-children(root) { overflow:visible }
        ::view-transition-group(*) { animation-play-state:paused }
        </style><div id=clipped class=scope><div class=part></div></div>
        <div id=visible class=scope><div class=part></div></div>
        <div id=overridden class=scope><div class=part></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 160.0, 130.0);
    for (id, expected) in [("clipped", "clip"), ("visible", "visible"), ("overridden", "visible")] {
        let owner = doc.get_element_by_id(id).unwrap();
        let (transition, _) = doc.start_element_view_transition(owner, vec![]);
        assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, transition), None);
        assert_eq!(renderer.activate_element_view_transition(&mut doc, owner, transition), None);
        let state = doc.active_element_view_transition(owner).unwrap();
        let child = state.named.iter().find(|capture| capture.name == "part").unwrap();
        assert_eq!(child.group_parent.map(|index| state.named[index].new_element), Some(Some(owner)));
        assert_eq!(doc.computed_style_pseudo_property_current(
            owner, "::view-transition-group-children(root)", "overflow-x"), expected);
    }
}

#[test]
fn old_only_scope_group_keeps_its_owner_default_clip() {
    let html = "<style>
        #scope { width:64px; height:32px; overflow:clip }
        #part { width:24px; height:48px; view-transition-name:part; background:blue }
        ::view-transition-group(*) { animation-play-state:paused }
        </style><div id=scope><div id=part></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 160.0, 130.0);
    let owner = doc.get_element_by_id("scope").unwrap();
    let part = doc.get_element_by_id("part").unwrap();
    let (transition, _) = doc.start_element_view_transition(owner, vec![]);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, transition), None);
    doc.set_attribute(owner, "style", "view-transition-name:none");
    doc.remove_child(part);
    assert_eq!(renderer.activate_element_view_transition(&mut doc, owner, transition), None);
    let state = doc.active_element_view_transition(owner).unwrap();
    let child = state.named.iter().find(|capture| capture.name == "part").unwrap();
    let parent = &state.named[child.group_parent.unwrap()];
    assert_eq!(parent.old_subject, Some(crate::dom::view_transition::CaptureSubject::Element(owner)));
    assert_eq!(parent.new_element, None);
    assert_eq!(doc.computed_style_pseudo_property_current(
        owner, "::view-transition-group-children(root)", "overflow-x"), "clip");
}

#[test]
fn scoped_capture_geometry_tracks_owner_content_scroll() {
    let html = "<!doctype html><style>
        body { margin:0 }
        #owner { position:absolute; left:71px; top:43px; width:80px; height:50px;
            border:4px solid black; overflow:hidden; view-transition-name:scope }
        .spacer { height:50px }
        #part { width:13px; height:10px; margin-left:10px;
            background:green; view-transition-name:part }
        </style><div id=owner><div class=spacer></div><div id=part></div><div class=spacer></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 240.0, 180.0);
    let owner = doc.get_element_by_id("owner").unwrap();
    doc.element_scroll_to(owner, 0.0, 12.0);
    assert_eq!(doc.element_scroll_top(owner), 12.0);
    let (id, _) = doc.start_element_view_transition(owner, vec![]);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);
    doc.element_scroll_to(owner, 0.0, 22.0);
    assert_eq!(doc.element_scroll_top(owner), 22.0);
    assert_eq!(doc.capture_element_view_transition_new(owner, id, renderer.layout_engine()), None);

    let state = doc.active_element_view_transition(owner).unwrap();
    let scope = state.named.iter().find(|capture| capture.name == "scope").unwrap();
    let part = state.named.iter().find(|capture| capture.name == "part").unwrap();
    assert_eq!(scope.old.as_ref().unwrap().transform, scope.new.as_ref().unwrap().transform);
    assert_eq!(part.old.as_ref().unwrap().transform, [1.0, 0.0, 0.0, 1.0, 10.0, 38.0]);
    assert_eq!(part.new.as_ref().unwrap().transform, [1.0, 0.0, 0.0, 1.0, 10.0, 28.0]);
}

#[test]
fn scoped_old_snapshot_keeps_singular_owner_pixels_culled() {
    let html = "<style>
        .scope { width:40px; height:24px; background:blue }
        #flat { transform:scale(0) }
        #depth { transform:scale3d(1,1,0) }
        #invertible { transform:scale(.5) }
        </style><div id=flat class=scope></div><div id=depth class=scope></div>
        <div id=invertible class=scope></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 160.0, 100.0);
    for (id, paints) in [("flat", false), ("depth", false), ("invertible", true)] {
        let owner = doc.get_element_by_id(id).unwrap();
        let (transition, _) = doc.start_element_view_transition(owner, vec![]);
        assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, transition), None);
        let state = doc.active_element_view_transition(owner).unwrap();
        let capture = state.named.iter().find(|capture| capture.name == "root").unwrap();
        let geometry = capture.old.as_ref().unwrap();
        assert_eq!((geometry.width, geometry.height), (40.0, 24.0));
        let old = capture.old_image.as_ref().expect("preserve the captured pseudo image");
        assert_eq!(old.pixels.chunks_exact(4).any(|pixel| pixel[3] != 0), paints, "{id}");
    }
}

#[test]
fn scoped_capture_geometry_keeps_owner_perspective_for_descendants() {
    let html = "<!doctype html><style>
        body { margin:0 }
        #owner { margin:20px 0 0 30px; width:80px; height:50px; transform:scale(0);
            perspective:100px; view-transition-name:scope }
        #part { width:15px; height:12px; transform:rotateY(30deg); view-transition-name:part }
        </style><div id=owner><div id=part></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 240.0, 180.0);
    let owner = doc.get_element_by_id("owner").unwrap();
    let (id, _) = doc.start_element_view_transition(owner, vec![]);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);

    let state = doc.active_element_view_transition(owner).unwrap();
    let scope = state.named.iter().find(|capture| capture.name == "scope").unwrap();
    let part = state.named.iter().find(|capture| capture.name == "part").unwrap();
    assert_eq!(scope.old.as_ref().unwrap().transform, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    assert!(part.old.as_ref().unwrap().transform_css().starts_with("matrix3d("));
}


#[test]
fn scoped_overlay_publishes_above_the_owner_and_keeps_ancestor_effects() {
    let html = "<!doctype html><style>
        body { margin:0; background:white }
        #ancestor { position:relative; margin-left:8px; width:100px; height:88px;
            overflow:hidden; opacity:.5 }
        #owner { position:relative; margin:8px 0 0 8px; width:40px; height:30px;
            overflow:hidden; opacity:.2; transform:translateX(8px); view-transition-name:none }
        #owner::view-transition { inset:0 auto auto 0; width:100px; height:15px;
            background:lime; animation:none }
        #peer { position:absolute; left:120px; top:20px; width:30px; height:20px; background:blue }
        #peer.changed { background:green }
        #foreground { position:absolute; z-index:4; left:50px; top:10px;
            width:20px; height:12px; background:red }
        </style><div id=ancestor><div id=owner></div></div>
        <div id=peer></div><div id=foreground></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 120.0);
    let owner = doc.get_element_by_id("owner").unwrap();
    let peer = doc.get_element_by_id("peer").unwrap();
    let (owner_id, _) = doc.start_element_view_transition(owner, vec![]);
    let (peer_id, _) = doc.start_element_view_transition(peer, vec![]);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, owner_id), None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, peer, peer_id), None);
    let owner_hold = std::sync::Arc::downgrade(
        &doc.active_element_view_transition(owner).unwrap().suppressed_frame.as_ref().unwrap().pixels,
    );
    let peer_hold = std::sync::Arc::downgrade(
        &doc.active_element_view_transition(peer).unwrap().suppressed_frame.as_ref().unwrap().pixels,
    );
    doc.set_attribute(peer, "class", "changed");
    assert_eq!(doc.capture_element_view_transition_new(owner, owner_id, renderer.layout_engine()), None);
    assert!(owner_hold.upgrade().is_some());

    assert_eq!(renderer.publish_element_view_transition_layer(&mut doc, owner, peer_id), None);
    assert!(owner_hold.upgrade().is_some());
    assert_eq!(renderer.publish_element_view_transition_layer(&mut doc, owner, owner_id), None);
    assert!(owner_hold.upgrade().is_none());
    assert!(peer_hold.upgrade().is_some());

    let mut surface = Pixmap::new(200, 120).unwrap();
    renderer.render(&mut doc, &mut surface, 1.0);
    let beyond_owner_clip = pixel(&surface, 76, 13);
    assert_eq!(beyond_owner_clip[1], 255);
    assert!((123..=132).contains(&beyond_owner_clip[0]));
    assert_eq!(beyond_owner_clip[0], beyond_owner_clip[2]);
    assert_eq!(pixel(&surface, 22, 13), WHITE);
    assert_eq!(pixel(&surface, 25, 13), beyond_owner_clip);
    assert_eq!(pixel(&surface, 110, 13), WHITE);
    assert_eq!(pixel(&surface, 55, 13), RED);
    assert_eq!(pixel(&surface, 124, 23), BLUE);

    assert_eq!(doc.skip_element_view_transition(owner, peer_id, "AbortError"), None);
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 76, 13), beyond_owner_clip);
    assert_eq!(doc.skip_element_view_transition(owner, owner_id, "AbortError"), Some(VtEnd::Skipped(owner_id, "AbortError")));
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 76, 13), WHITE);
    assert_eq!(pixel(&surface, 124, 23), BLUE);
}

#[test]
fn scoped_held_and_named_overlay_paint_once_in_the_owner_stacking_slot() {
    let html = "<!doctype html><style>
        body { margin:0; background:white }
        #owner { width:40px; height:25px; contain:layout;
            background:rgba(0,0,0,.5); view-transition-name:scope }
        #owner::view-transition-group(scope) { animation-play-state:paused }
        #owner::view-transition-old(scope) { animation:none; opacity:0 }
        #owner::view-transition-new(scope) { animation:none; opacity:1 }
        </style><div id=owner></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 80.0, 60.0);
    let mut surface = Pixmap::new(80, 60).unwrap();
    renderer.render(&mut doc, &mut surface, 1.0);
    let live = pixel(&surface, 10, 10);
    assert!((126..=128).contains(&live[0]));

    let owner = doc.get_element_by_id("owner").unwrap();
    let (id, _) = doc.start_element_view_transition(owner, vec![]);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);
    renderer.render(&mut doc, &mut surface, 1.0);
    let held = pixel(&surface, 10, 10);

    assert_eq!(renderer.activate_element_view_transition(&mut doc, owner, id), None);
    let state = doc.active_element_view_transition(owner).unwrap();
    assert_eq!(state.phase, VtPhase::Animating);
    assert!(state.named.iter().any(|capture| capture.new_image.is_some()));
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!([held, pixel(&surface, 10, 10)], [live, live]);
    assert_eq!(pixel(&surface, 42, 10), WHITE);
}

#[test]
fn scoped_unnamed_overlay_paints_once_above_the_live_owner() {
    let html = "<!doctype html><style>
        body { margin:0; background:white }
        #owner { width:40px; height:25px; contain:layout; view-transition-name:none }
        #owner::view-transition { background:rgba(0,0,0,.5) }
        </style><div id=owner></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 80.0, 60.0);
    let owner = doc.get_element_by_id("owner").unwrap();
    let (id, _) = doc.start_element_view_transition(owner, vec![]);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);
    assert_eq!(renderer.activate_element_view_transition(&mut doc, owner, id), None);

    let mut surface = Pixmap::new(80, 60).unwrap();
    renderer.render(&mut doc, &mut surface, 1.0);
    let overlay = pixel(&surface, 10, 10);
    assert!((126..=128).contains(&overlay[0]), "{overlay:?}");
    assert_eq!(overlay, [overlay[0], overlay[0], overlay[0], 255]);
    assert_eq!(pixel(&surface, 42, 10), WHITE);
}

#[test]
fn scoped_overlay_replaces_named_live_paint_after_new_image_capture() {
    let html = "<!doctype html><style>
        body { margin:0; background:white }
        #owner { position:relative; margin:10px; width:90px; height:40px; view-transition-name:none }
        #part { width:16px; height:14px; background:red; view-transition-name:item }
        #part.changed { background:blue }
        #owner::view-transition-group(item) { animation:none; transform:translateX(30px) }
        #owner::view-transition-old(item) { animation:none; opacity:0 }
        #owner::view-transition-new(item) { animation:none; opacity:1 }
        </style><div id=owner><div id=part></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 200.0, 100.0);
    let owner = doc.get_element_by_id("owner").unwrap();
    let part = doc.get_element_by_id("part").unwrap();
    let (id, _) = doc.start_element_view_transition(owner, vec![]);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);
    doc.set_attribute(part, "class", "changed");
    assert_eq!(doc.capture_element_view_transition_new(owner, id, renderer.layout_engine()), None);
    let mut surface = Pixmap::new(200, 100).unwrap();
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 13, 13), RED);
    assert_eq!(pixel(&surface, 43, 13), WHITE);

    assert_eq!(renderer.publish_element_view_transition_layer(&mut doc, owner, id), None);
    let state = doc.active_element_view_transition(owner).unwrap();
    assert!(state.named.iter().any(|capture| capture.name == "item" && capture.new_image.is_some()));
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 13, 13), WHITE);
    assert_eq!(pixel(&surface, 43, 13), BLUE);

    assert_eq!(doc.skip_element_view_transition(owner, id, "AbortError"), Some(VtEnd::Skipped(id, "AbortError")));
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 13, 13), BLUE);
    assert_eq!(pixel(&surface, 43, 13), WHITE);
}

#[test]
fn generated_view_transition_effect_selectors_use_match_element() {
    use crate::css::view_transition::{VtPseudo, pseudo_id, pseudo_selector};

    let html = "<style>
        html, #scope { view-transition-name:none }
        .part { width:12px; height:10px }
        #auto { view-transition-name:auto }
        #local { view-transition-name:match-element }
        #authored { view-transition-name:-ua-id-6175746f }
        </style><div id=scope><div id=auto class=part></div>
        <div id=local class=part></div><div id=authored class=part></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 160.0, 100.0);
    let owner = doc.get_element_by_id("scope").unwrap();
    let cases = [("auto", "match-element"), ("local", "match-element"), ("authored", "-ua-id-6175746f")];

    let check = |doc: &crate::types::Document, state: &crate::dom::view_transition::ViewTransitionState,
        scoped: bool, effect_id: &dyn Fn(usize) -> u32| {
        let mut targets = std::collections::HashSet::new();
        for (element, public_name) in cases {
            let element = doc.get_element_by_id(element).unwrap();
            let capture = state.named.iter().find(|capture| capture.new_element == Some(element)).unwrap();
            let public_name = if scoped { public_name } else { capture.name.as_str() };
            let slot = state.pseudo_slot(&capture.name).unwrap();
            let target = effect_id(slot);
            assert!(targets.insert(target), "duplicate animation target for {public_name}");
            assert_eq!(
                pseudo_selector(doc, target),
                Some(format!("::view-transition-group({public_name})")),
            );
        }
    };

    let (scoped_id, _) = doc.start_element_view_transition(owner, vec![]);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, scoped_id), None);
    assert_eq!(renderer.activate_element_view_transition(&mut doc, owner, scoped_id), None);
    let scoped = doc.active_element_view_transition(owner).unwrap();
    assert_eq!(scoped.phase, VtPhase::Animating);
    check(&doc, scoped, true, &|slot| {
        doc.scoped_view_transition_pseudo_id(owner, scoped_id, Some(slot), VtPseudo::Group).unwrap()
    });
    assert_eq!(doc.skip_element_view_transition(owner, scoped_id, "AbortError"),
        Some(VtEnd::Skipped(scoped_id, "AbortError")));

    doc.start_view_transition(vec![]);
    assert_eq!(renderer.capture_view_transition_old(&mut doc), None);
    assert_eq!(doc.activate_view_transition(), None);
    check(&doc, doc.active_view_transition().unwrap(), false, &|slot| pseudo_id(Some(slot), VtPseudo::Group).unwrap());
}

#[test]
fn scoped_effect_targets_route_events_and_cleanup_to_exact_owners() {
    use crate::css::view_transition::{VtPseudo, pseudo_id, pseudo_selector};
    use crate::types::{AnimState, AnimationPhase, ParsedAnimation};

    let html = r"<!doctype html><style>
        body { margin:0; background:white }
        .scope { width:40px; height:18px; view-transition-name:none }
        .part { width:12px; height:10px; view-transition-name:a\?b; background:blue }
        </style><div id=first class=scope><div class=part></div></div>
        <div id=second class=scope><div class=part></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 160.0, 100.0);
    let first = doc.get_element_by_id("first").unwrap();
    let second = doc.get_element_by_id("second").unwrap();
    let epoch = std::time::Instant::now();
    let clock = Clock::at(epoch);
    let prepare = |renderer: &mut Renderer, doc: &mut crate::types::Document, owner| {
        let (id, _) = doc.start_element_view_transition(owner, vec![]);
        assert_eq!(renderer.capture_element_view_transition_old(doc, owner, id), None);
        assert_eq!(doc.capture_element_view_transition_new(owner, id, renderer.layout_engine()), None);
        assert_eq!(renderer.publish_element_view_transition_layer(doc, owner, id), None);
        id
    };
    let first_id = prepare(&mut renderer, &mut doc, first);
    let second_id = prepare(&mut renderer, &mut doc, second);
    let (document_id, _) = doc.start_view_transition(vec![]);
    assert_eq!(renderer.capture_view_transition_old(&mut doc), None);
    assert_eq!(doc.activate_view_transition(), None);

    let first_effect = doc.scoped_view_transition_pseudo_id(first, first_id, Some(0), VtPseudo::Group).unwrap();
    let second_effect = doc.scoped_view_transition_pseudo_id(second, second_id, Some(0), VtPseudo::Group).unwrap();
    let root_effect = pseudo_id(Some(0), VtPseudo::Group).unwrap();
    assert_ne!(first_effect, second_effect);
    assert_ne!(first_effect, root_effect);
    assert_ne!(second_effect, root_effect);
    assert_eq!(doc.scoped_view_transition_pseudo_id(first, second_id, Some(0), VtPseudo::Group), None);
    assert_eq!(pseudo_selector(&doc, first_effect).as_deref(), Some(r"::view-transition-group(a\?b)"));
    assert_eq!(pseudo_selector(&doc, second_effect).as_deref(), Some(r"::view-transition-group(a\?b)"));

    let observed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    for owner in [first, second] {
        for kind in ["animationstart", "animationcancel"] {
            let observed = std::sync::Arc::clone(&observed);
            doc.event_targets.add_event_listener(owner, kind, Box::new(move |event, _| {
                observed.lock().unwrap().push((kind, event.target, event.pseudo_element.clone()));
            }), false);
        }
    }
    let start = crate::dom::view_transition::now();
    for element_id in [second_effect, first_effect] {
        doc.active_animations.push(AnimState {
            element_id,
            animation: ParsedAnimation { name: "scoped".into(), duration_ms: 1000.0, ..Default::default() },
            start_time: start,
            paused_at: None,
            start_event_fired: false,
            last_iteration_event: 0,
            list_order: 0,
            end_event_fired: false,
            phase: AnimationPhase::Before,
            script_play_state: None,
            web_animation: false,
            persist_view_transition_target: false,
            script_timing: false, effect_override: Default::default(),
            playback_rate: 1.0,
        });
    }
    clock.set(start + std::time::Duration::from_millis(10));
    doc.tick_animations(crate::dom::view_transition::now());
    let expected = String::from(r"::view-transition-group(a\?b)");
    assert_eq!(*observed.lock().unwrap(), [
        ("animationstart", first, expected.clone()),
        ("animationstart", second, expected.clone()),
    ]);

    clock.set(start + std::time::Duration::from_millis(300));
    doc.tick_animations(crate::dom::view_transition::now());
    assert_eq!(doc.view_transition_frame(), Some(VtEnd::Finished(document_id)));
    assert!(doc.active_animations.iter().any(|state| state.element_id == first_effect));
    assert!(doc.active_animations.iter().any(|state| state.element_id == second_effect));
    assert_eq!(doc.skip_element_view_transition(first, first_id, "AbortError"), Some(VtEnd::Skipped(first_id, "AbortError")));
    assert!(!doc.active_animations.iter().any(|state| state.element_id == first_effect));
    assert!(doc.active_animations.iter().any(|state| state.element_id == second_effect));
    assert_eq!(observed.lock().unwrap().last(), Some(&("animationcancel", first, expected)));
    assert_eq!(pseudo_selector(&doc, first_effect), None);
    let replacement = prepare(&mut renderer, &mut doc, first);
    let replacement_effect = doc.scoped_view_transition_pseudo_id(first, replacement, Some(0), VtPseudo::Group).unwrap();
    assert_ne!(replacement_effect, first_effect);
    assert_ne!(replacement_effect, second_effect);
    assert_eq!(doc.skip_element_view_transition(first, first_id, "AbortError"), None);
}

#[test]
fn scoped_overlays_sample_each_owners_animation_clock() {
    let html = "<!doctype html><style>
        body { margin:0; background:white }
        .scope { position:absolute; width:60px; height:28px; view-transition-name:none }
        #first { left:10px; top:10px }
        #second { left:90px; top:50px }
        .part { width:10px; height:10px; view-transition-name:item }
        #first .part { background:red }
        #second .part { background:blue }
        .scope::view-transition-group(item) { animation:move 100ms linear both }
        .scope::view-transition-old(item) { animation:none; opacity:0 }
        .scope::view-transition-new(item) { animation:none; opacity:1 }
        @keyframes move {
            from { transform:translateX(0) }
            to { transform:translateX(40px) }
        }
        </style><div id=first class=scope><div class=part></div></div>
        <div id=second class=scope><div class=part></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 180.0, 100.0);
    let first = doc.get_element_by_id("first").unwrap();
    let second = doc.get_element_by_id("second").unwrap();
    let epoch = std::time::Instant::now();
    let clock = Clock::at(epoch);
    let prepare = |renderer: &mut Renderer, doc: &mut crate::types::Document, owner| {
        let (id, _) = doc.start_element_view_transition(owner, vec![]);
        assert_eq!(renderer.capture_element_view_transition_old(doc, owner, id), None);
        assert_eq!(doc.capture_element_view_transition_new(owner, id, renderer.layout_engine()), None);
        assert_eq!(renderer.publish_element_view_transition_layer(doc, owner, id), None);
        id
    };
    let first_id = prepare(&mut renderer, &mut doc, first);
    clock.set(epoch + std::time::Duration::from_millis(30));
    let second_id = prepare(&mut renderer, &mut doc, second);
    let target = |doc: &crate::types::Document, owner, id| {
        doc.scoped_view_transition_pseudo_id(owner, id, Some(0), crate::css::view_transition::VtPseudo::Group).unwrap()
    };
    let first_target = target(&doc, first, first_id);
    let second_target = target(&doc, second, second_id);
    for id in [first_target, second_target] {
        assert!(doc.active_animations.iter().any(|state| state.element_id == id && state.animation.name == "move"));
    }

    clock.set(epoch + std::time::Duration::from_millis(50));
    doc.tick_animations(crate::dom::view_transition::now());
    let mut surface = Pixmap::new(180, 100).unwrap();
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 13, 13), WHITE);
    assert_eq!(pixel(&surface, 35, 13), RED);
    assert_eq!(pixel(&surface, 93, 53), WHITE);
    assert_eq!(pixel(&surface, 103, 53), BLUE);

    assert_eq!(doc.skip_element_view_transition(first, first_id, "AbortError"), Some(VtEnd::Skipped(first_id, "AbortError")));
    clock.set(epoch + std::time::Duration::from_millis(70));
    doc.tick_animations(crate::dom::view_transition::now());
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 13, 13), RED);
    assert_eq!(pixel(&surface, 35, 13), WHITE);
    assert_eq!(pixel(&surface, 111, 53), BLUE);
    assert_eq!(target(&doc, second, second_id), second_target);
}

#[test]
fn scoped_pseudo_cssom_reads_the_exact_active_owner() {
    let html = "<!doctype html><style>
        .scope { width:60px; height:24px; view-transition-name:none }
        .part { width:12px; height:10px; view-transition-name:part }
        #first::view-transition-group(part) { color:red; animation:none }
        #second::view-transition-group(part) { color:blue; animation:none }
        #first::view-transition-old(part), #first::view-transition-new(part),
        #second::view-transition-old(part), #second::view-transition-new(part) { animation:none }
        </style><div id=first class=scope><div class=part></div></div>
        <div id=second class=scope><div class=part></div></div><div id=unrelated></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 180.0, 110.0);
    let first = doc.get_element_by_id("first").unwrap();
    let second = doc.get_element_by_id("second").unwrap();
    let unrelated = doc.get_element_by_id("unrelated").unwrap();
    let color = |doc: &crate::types::Document, owner, name| {
        doc.computed_style_pseudo_property_current(owner, name, "color")
    };
    let group = "::view-transition-group(part)";
    let prepare = |renderer: &mut Renderer, doc: &mut crate::types::Document, owner| {
        let (id, _) = doc.start_element_view_transition(owner, vec![]);
        assert_eq!(renderer.capture_element_view_transition_old(doc, owner, id), None);
        assert_eq!(doc.capture_element_view_transition_new(owner, id, renderer.layout_engine()), None);
        assert_eq!(color(doc, owner, group), "");
        assert_eq!(renderer.publish_element_view_transition_layer(doc, owner, id), None);
        id
    };
    let id = prepare(&mut renderer, &mut doc, first);
    let second_id = prepare(&mut renderer, &mut doc, second);
    assert_eq!(color(&doc, first, group), "rgb(255, 0, 0)");
    assert_eq!(color(&doc, second, group), "rgb(0, 0, 255)");
    assert_eq!(color(&doc, unrelated, group), "");
    assert_eq!(color(&doc, first, "::view-transition-group(missing)"), "");

    let (replacement, skipped) = doc.start_element_view_transition(first, vec![]);
    assert_eq!(skipped, Some(VtEnd::Skipped(id, "AbortError")));
    assert_ne!(replacement, id);
    assert_eq!(color(&doc, first, group), "");
    assert_eq!(color(&doc, second, group), "rgb(0, 0, 255)");
    assert_eq!(doc.skip_element_view_transition(second, second_id, "AbortError"), Some(VtEnd::Skipped(second_id, "AbortError")));
    assert_eq!(color(&doc, second, group), "");
}

#[test]
fn scoped_transition_frame_waits_for_its_own_effects_and_lifetime_hold() {
    let html = "<!doctype html><style>
        .scope { width:60px; height:26px; view-transition-name:none }
        .part { width:12px; height:10px; background:blue; view-transition-name:item }
        .scope::view-transition-group(item) { animation:watch 100ms linear both }
        .scope::view-transition-old(item), .scope::view-transition-new(item) { animation:none }
        @keyframes watch { from { opacity:.6 } to { opacity:1 } }
        </style><div id=first class=scope><div class=part></div></div>
        <div id=second class=scope><div class=part></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 180.0, 110.0);
    let first = doc.get_element_by_id("first").unwrap();
    let second = doc.get_element_by_id("second").unwrap();
    let epoch = std::time::Instant::now();
    let clock = Clock::at(epoch);
    let prepare = |renderer: &mut Renderer, doc: &mut crate::types::Document, owner| {
        let (id, _) = doc.start_element_view_transition(owner, vec![]);
        assert_eq!(renderer.capture_element_view_transition_old(doc, owner, id), None);
        assert_eq!(doc.capture_element_view_transition_new(owner, id, renderer.layout_engine()), None);
        assert_eq!(renderer.publish_element_view_transition_layer(doc, owner, id), None);
        id
    };
    let first_id = prepare(&mut renderer, &mut doc, first);
    doc.active_scoped_view_transition_mut(first, first_id).unwrap().lifetime_holds = 1;
    clock.set(epoch + std::time::Duration::from_millis(30));
    let second_id = prepare(&mut renderer, &mut doc, second);
    let cancellations = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = std::sync::Arc::clone(&cancellations);
    doc.event_targets.add_event_listener(second, "animationcancel", Box::new(move |_, _| {
        observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }), false);

    clock.set(epoch + std::time::Duration::from_millis(110));
    doc.tick_animations(crate::dom::view_transition::now());
    assert_eq!(doc.element_view_transition_frame(first, first_id), None);
    assert_eq!(doc.element_view_transition_frame(second, first_id), None);
    assert_eq!(doc.element_view_transition_frame(second, second_id), None);
    doc.active_scoped_view_transition_mut(first, first_id).unwrap().lifetime_holds = 0;
    assert_eq!(doc.element_view_transition_frame(first, first_id), Some(VtEnd::Finished(first_id)));
    assert!(doc.active_element_view_transition(first).is_none());
    assert_eq!(doc.active_element_view_transition(second).unwrap().id, second_id);

    clock.set(epoch + std::time::Duration::from_millis(140));
    assert_eq!(doc.element_view_transition_frame(second, second_id), Some(VtEnd::Finished(second_id)));
    assert!(doc.active_element_view_transition(second).is_none());
    assert_eq!(cancellations.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[test]
fn scoped_pointer_hits_skip_live_participants_until_each_owner_exits() {
    let html = "<!doctype html><style>
        body { margin:0 }
        .scope { position:absolute; width:100px; height:60px; view-transition-name:none }
        #one { left:10px; top:10px }
        #two { left:130px; top:10px }
        .behind, .part { position:absolute; top:8px; left:8px; width:24px; height:24px }
        .behind { z-index:1; background:orange }
        .part { z-index:2; background:blue; view-transition-name:part }
        .scope::view-transition { pointer-events:none }
        .scope::view-transition-group(part) { animation:none; transform:translateX(60px) }
        .scope::view-transition-new(part) { animation:none; opacity:1 }
        .scope::view-transition-old(part) { animation:none; opacity:0 }
        </style><div id=one class=scope><div id=behind-one class=behind></div><div id=part-one class=part></div></div>
        <div id=two class=scope><div id=behind-two class=behind></div><div id=part-two class=part></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 260.0, 100.0);
    let id = |name| doc.get_element_by_id(name).unwrap();
    let one = id("one");
    let two = id("two");
    let behind_one = id("behind-one");
    let behind_two = id("behind-two");
    let part_one = id("part-one");
    let part_two = id("part-two");
    assert_eq!(doc.pointer_hit((20.0, 20.0), 0), Some(part_one));
    assert_eq!(doc.pointer_hit((140.0, 20.0), 0), Some(part_two));
    let prepare = |renderer: &mut Renderer, doc: &mut crate::types::Document, owner| {
        let (id, _) = doc.start_element_view_transition(owner, vec![]);
        assert_eq!(renderer.capture_element_view_transition_old(doc, owner, id), None);
        assert_eq!(doc.capture_element_view_transition_new(owner, id, renderer.layout_engine()), None);
        assert_eq!(renderer.publish_element_view_transition_layer(doc, owner, id), None);
        id
    };
    let first = prepare(&mut renderer, &mut doc, one);
    let second = prepare(&mut renderer, &mut doc, two);
    assert_eq!(doc.pointer_hit((20.0, 20.0), 0), Some(behind_one));
    assert_eq!(doc.pointer_hit((140.0, 20.0), 0), Some(behind_two));

    assert_eq!(doc.skip_element_view_transition(one, second, "AbortError"), None);
    assert_eq!(doc.pointer_hit((20.0, 20.0), 0), Some(behind_one));
    assert_eq!(doc.skip_element_view_transition(one, first, "AbortError"), Some(VtEnd::Skipped(first, "AbortError")));
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.pointer_hit((20.0, 20.0), 0), Some(part_one));
    assert_eq!(doc.pointer_hit((140.0, 20.0), 0), Some(behind_two));
}

#[test]
fn scoped_overlay_pointer_hits_keep_the_owners_stacking_and_ancestor_clips() {
    let html = "<!doctype html><style>
        body { margin:0 }
        #ancestor { position:absolute; left:8px; top:10px; width:105px; height:50px;
            overflow:hidden; pointer-events:none }
        #scope { position:absolute; left:10px; top:12px; width:40px; height:20px;
            transform:translateX(8px); overflow:hidden; pointer-events:auto; background:blue }
        #scope::view-transition { inset:0 auto auto 0; width:100px; height:42px;
            pointer-events:auto; background:lime; animation:none }
        #scope::view-transition-group(root), #scope::view-transition-old(root),
        #scope::view-transition-new(root) { animation:none }
        #foreground { position:absolute; z-index:2; left:52px; top:25px; width:18px; height:20px; background:red }
        #below { position:absolute; left:0; top:0; width:160px; height:100px; background:white }
        </style><div id=below></div><div id=ancestor><div id=scope></div></div><div id=foreground></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 160.0, 100.0);
    let scope = doc.get_element_by_id("scope").unwrap();
    let below = doc.get_element_by_id("below").unwrap();
    let foreground = doc.get_element_by_id("foreground").unwrap();
    assert_eq!(doc.pointer_hit((80.0, 52.0), 0), Some(below));
    let (id, _) = doc.start_element_view_transition(scope, vec![]);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, scope, id), None);
    assert_eq!(doc.capture_element_view_transition_new(scope, id, renderer.layout_engine()), None);
    assert_eq!(renderer.publish_element_view_transition_layer(&mut doc, scope, id), None);
    let state = doc.active_element_view_transition(scope).unwrap();
    assert!(state.named.iter().any(|capture| capture.new_element == Some(scope)));

    assert_eq!(doc.pointer_hit((25.0, 28.0), 0), Some(below));
    assert_eq!(doc.pointer_hit((30.0, 28.0), 0), Some(scope));
    assert_eq!(doc.pointer_hit((80.0, 52.0), 0), Some(scope));
    assert_eq!(doc.pointer_hit((58.0, 28.0), 0), Some(foreground));
    assert_eq!(doc.pointer_hit((116.0, 52.0), 0), Some(below));
    assert_eq!(doc.pointer_hit((80.0, 61.0), 0), Some(below));

    assert_eq!(doc.skip_element_view_transition(scope, id, "AbortError"), Some(VtEnd::Skipped(id, "AbortError")));
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.pointer_hit((80.0, 52.0), 0), Some(below));
}

struct ScopedLiveGeometryFixture {
    renderer: Renderer,
    doc: crate::Document,
    owner: u32,
    part: u32,
    wrapper: u32,
    peer: u32,
    id: u32,
    peer_id: u32,
    surface: Pixmap,
}

fn scoped_live_geometry_fixture() -> ScopedLiveGeometryFixture {
    let html = "<!doctype html><style>
        body { margin:0; background:white }
        #scope { width:90px; height:44px; view-transition-name:none }
        #part { width:12px; height:14px; background:blue; view-transition-name:part }
        #peer { width:20px; height:14px; background:red }
        #scope::view-transition { background:green }
        #scope::view-transition-group(part), #scope::view-transition-image-pair(part) { animation:none }
        #scope::view-transition-old(part) { animation:none; opacity:0 }
        #scope::view-transition-new(part) { animation:none; opacity:1 }
        </style><div id=scope><div id=wrapper><div id=part></div></div></div><div id=peer></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 180.0, 110.0);
    let owner = doc.get_element_by_id("scope").unwrap();
    let part = doc.get_element_by_id("part").unwrap();
    let wrapper = doc.get_element_by_id("wrapper").unwrap();
    let peer = doc.get_element_by_id("peer").unwrap();
    let id = doc.start_element_view_transition(owner, vec![]).0;
    let peer_id = doc.start_element_view_transition(peer, vec![]).0;
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, peer, peer_id), None);
    assert_eq!(renderer.activate_element_view_transition(&mut doc, owner, id), None);
    doc.active_scoped_view_transition_mut(owner, id).unwrap().lifetime_holds = 1;
    let mut surface = Pixmap::new(180, 110).unwrap();
    renderer.render(&mut doc, &mut surface, 1.0);
    ScopedLiveGeometryFixture { renderer, doc, owner, part, wrapper, peer, id, peer_id, surface }
}

#[test]
fn scoped_live_geometry_follows_part_and_owner_in_different_coordinate_spaces() {
    let ScopedLiveGeometryFixture { mut renderer, mut doc, owner, part, id, mut surface, .. } =
        scoped_live_geometry_fixture();
    assert_eq!(pixel(&surface, 4, 6), BLUE);
    assert_eq!(pixel(&surface, 24, 6), GREEN);
    assert_eq!(pixel(&surface, 4, 50), RED);

    doc.set_attribute(part, "style", "margin-left:20px");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.element_view_transition_frame(owner, id), None);
    let geometry = doc.active_element_view_transition(owner).unwrap().named[0].new.as_ref().unwrap();
    assert_eq!(geometry.transform[4], 20.0);
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 4, 6), GREEN);
    assert_eq!(pixel(&surface, 24, 6), BLUE);

    doc.set_attribute(owner, "style", "margin-left:8px");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.element_view_transition_frame(owner, id), None);
    let geometry = doc.active_element_view_transition(owner).unwrap().named[0].new.as_ref().unwrap();
    assert_eq!(geometry.transform[4], 20.0);
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 24, 6), GREEN);
    assert_eq!(pixel(&surface, 34, 6), BLUE);
    assert_eq!(pixel(&surface, 4, 50), RED);
}

#[test]
fn scoped_live_geometry_resizes_the_unnamed_owners_layer() {
    let ScopedLiveGeometryFixture { mut renderer, mut doc, owner, id, mut surface, .. } =
        scoped_live_geometry_fixture();
    assert_eq!(pixel(&surface, 104, 36), WHITE);
    let geometry = doc.active_element_view_transition(owner).unwrap().named[0].new.clone();
    doc.set_attribute(owner, "style", "width:120px");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.element_view_transition_frame(owner, id), None);
    assert_eq!(doc.active_element_view_transition(owner).unwrap().named[0].new, geometry);
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 104, 36), GREEN);
    assert_eq!(pixel(&surface, 4, 50), RED);
}

#[test]
fn scoped_live_geometry_rejects_a_hidden_ancestor_for_its_exact_owner() {
    let ScopedLiveGeometryFixture { mut renderer, mut doc, owner, wrapper, peer, id, peer_id, mut surface, .. } =
        scoped_live_geometry_fixture();
    assert_eq!(pixel(&surface, 4, 6), BLUE);
    doc.set_attribute(wrapper, "style", "content-visibility:hidden");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.element_view_transition_frame(owner, id), Some(VtEnd::Skipped(id, "InvalidStateError")));
    assert_eq!(doc.active_element_view_transition(peer).unwrap().id, peer_id);
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 4, 6), WHITE);
    assert_eq!(pixel(&surface, 4, 50), RED);
}

#[test]
fn scoped_live_incoming_capture_repaints_during_an_independent_hold() {
    let html = "<!doctype html><style>
        body { margin:0; background:white }
        #scope { width:90px; height:44px; view-transition-name:none }
        #part { margin-left:5px; width:16px; height:15px; background:red; view-transition-name:part }
        #peer { width:20px; height:20px; background:blue }
        #scope::view-transition-group(part), #scope::view-transition-image-pair(part),
        #scope::view-transition-old(part), #scope::view-transition-new(part) { animation:none }
        #scope::view-transition-old(part) { opacity:1; transform:translateX(26px) }
        #scope::view-transition-new(part) { opacity:1 }
        </style><div id=scope><div id=part></div></div><div id=peer></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 180.0, 110.0);
    let owner = doc.get_element_by_id("scope").unwrap();
    let peer = doc.get_element_by_id("peer").unwrap();
    let part = doc.get_element_by_id("part").unwrap();
    let first = doc.start_element_view_transition(owner, vec![]).0;
    let second = doc.start_element_view_transition(peer, vec![]).0;
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, first), None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, peer, second), None);
    doc.set_attribute(part, "style", "background:blue");
    doc.set_attribute(peer, "style", "background:yellow");
    assert_eq!(renderer.activate_element_view_transition(&mut doc, owner, first), None);
    doc.active_scoped_view_transition_mut(owner, first).unwrap().lifetime_holds = 1;
    let mut surface = Pixmap::new(180, 110).unwrap();
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 9, 8), BLUE);
    assert_eq!(pixel(&surface, 36, 8), RED);
    assert_eq!(pixel(&surface, 9, 52), BLUE);
    let original_geometry = doc.active_element_view_transition(owner).unwrap().named[0].new.clone();

    doc.set_attribute(part, "style", "background:green");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.element_view_transition_frame(owner, first), None);
    assert_eq!(doc.active_element_view_transition(owner).unwrap().named[0].new, original_geometry);
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 9, 8), GREEN);
    assert_eq!(pixel(&surface, 36, 8), RED);
    assert_eq!(pixel(&surface, 9, 52), BLUE);
    assert_eq!(doc.active_element_view_transition(peer).unwrap().id, second);

    // A source can disappear between checking its frame and recording it.
    // Preserve the complete prior layer and leave the request recoverable.
    let (_, _, commands) = doc.scoped_view_transition_layers().find(|(id, _, _)| *id == owner).unwrap();
    let recorded = std::sync::Arc::clone(commands);
    let state = doc.active_element_view_transition(owner).unwrap();
    let previous_incoming = std::sync::Arc::clone(&state.named[0].new_image.as_ref().unwrap().pixels);
    assert_eq!(doc.element_view_transition_frame(owner, first), None);
    doc.remove_child(part);
    doc.update_computed_style(renderer.layout_engine());
    renderer.render(&mut doc, &mut surface, 1.0);
    let (_, _, commands) = doc.scoped_view_transition_layers().find(|(id, _, _)| *id == owner).unwrap();
    assert!(std::sync::Arc::ptr_eq(&recorded, commands));
    let state = doc.active_element_view_transition(owner).unwrap();
    assert!(std::sync::Arc::ptr_eq(&previous_incoming, &state.named[0].new_image.as_ref().unwrap().pixels));
    assert!(doc.scoped_view_transition_frames_pending());
    assert_eq!(pixel(&surface, 9, 8), GREEN);
    assert_eq!(pixel(&surface, 36, 8), RED);
    assert_eq!(pixel(&surface, 9, 52), BLUE);

    doc.append_child(owner, part);
    doc.set_attribute(part, "style", "background:yellow");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.element_view_transition_frame(owner, first), None);
    renderer.render(&mut doc, &mut surface, 1.0);
    assert!(!doc.scoped_view_transition_frames_pending());
    assert_eq!(pixel(&surface, 9, 8), [255, 255, 0, 255]);
    assert_eq!(pixel(&surface, 36, 8), RED);
    assert_eq!(pixel(&surface, 9, 52), BLUE);
}

#[test]
fn scoped_live_incoming_capture_uses_the_nested_owners_current_frame() {
    let html = "<!doctype html><style>
        body { margin:0; background:white }
        #outer { width:90px; height:60px; background:white }
        #inner { margin-left:6px; width:20px; height:18px; background:red }
        ::view-transition-group(root), ::view-transition-image-pair(root),
        ::view-transition-old(root), ::view-transition-new(root) { animation:none }
        ::view-transition-old(root) { opacity:0 }
        ::view-transition-new(root) { opacity:1 }
        </style><div id=outer><div id=inner></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 170.0, 110.0);
    let outer = doc.get_element_by_id("outer").unwrap();
    let inner = doc.get_element_by_id("inner").unwrap();
    let outer_id = doc.start_element_view_transition(outer, vec![]).0;
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, outer, outer_id), None);
    let inner_id = doc.start_element_view_transition(inner, vec![]).0;
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, inner, inner_id), None);
    doc.set_attribute(inner, "style", "background:blue");
    assert_eq!(renderer.activate_element_view_transition(&mut doc, inner, inner_id), None);
    assert_eq!(renderer.activate_element_view_transition(&mut doc, outer, outer_id), None);
    doc.active_scoped_view_transition_mut(inner, inner_id).unwrap().lifetime_holds = 1;
    doc.active_scoped_view_transition_mut(outer, outer_id).unwrap().lifetime_holds = 1;
    let mut surface = Pixmap::new(170, 110).unwrap();
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 11, 8), BLUE);

    doc.set_attribute(inner, "style", "background:green");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.element_view_transition_frame(outer, outer_id), None);
    assert_eq!(doc.element_view_transition_frame(inner, inner_id), None);
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 11, 8), GREEN);
    assert_eq!(doc.active_element_view_transition(outer).unwrap().id, outer_id);
    assert_eq!(doc.active_element_view_transition(inner).unwrap().id, inner_id);
}

#[test]
fn scoped_overlay_keeps_the_owners_projective_plane() {
    let html = "<!doctype html><style>
        body { margin:0; background:white }
        #owner { margin:14px 0 0 20px; width:100px; height:60px;
            transform:perspective(125px) rotateY(46deg); transform-origin:left center;
            view-transition-name:none }
        #part { margin-left:8px; width:64px; height:38px; background:blue;
            view-transition-name:part }
        #owner::view-transition-group(part), #owner::view-transition-image-pair(part),
        #owner::view-transition-old(part), #owner::view-transition-new(part) { animation:none }
        #owner::view-transition-old(part) { opacity:0 }
        #owner::view-transition-new(part) { opacity:1 }
        </style><div id=owner><div id=part></div></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 180.0, 110.0);
    let owner = doc.get_element_by_id("owner").unwrap();
    let part = doc.get_element_by_id("part").unwrap();
    let original = doc.get_bounding_client_rect(part).unwrap();
    let mut reference = Pixmap::new(180, 110).unwrap();
    renderer.render(&mut doc, &mut reference, 1.0);
    let (id, _) = doc.start_element_view_transition(owner, vec![]);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);
    assert_eq!(renderer.activate_element_view_transition(&mut doc, owner, id), None);
    let mut actual = reference.clone();
    renderer.render(&mut doc, &mut actual, 1.0);

    // Compare interior corners with the ordinary CSS paint path. The
    // projective far edge shrinks and differs from an affine approximation.
    let mut interior = 0;
    let mut exterior = 0;
    for y in (original.y as u32 + 1)..(original.bottom() as u32 - 1) {
        for x in (original.x as u32 + 1)..(original.right() as u32 - 1) {
            let original = pixel(&reference, x, y);
            if ![(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)].into_iter()
                .all(|(x, y)| pixel(&reference, x, y) == original)
            {
                continue;
            }
            let paint = pixel(&actual, x, y);
            if original == BLUE {
                interior += 1;
                assert!(paint[0] < 64 && paint[2] == 255, "({x}, {y}): {paint:?}");
            } else if original == WHITE {
                exterior += 1;
                assert!(paint[0] > 191 && paint[2] == 255, "({x}, {y}): {paint:?}");
            }
        }
    }
    assert!(interior > 200 && exterior > 10);

    let command_publications = renderer.animation_command_work_for_test()[1];
    let mut retained = Pixmap::new(180, 110).unwrap();
    renderer.render(&mut doc, &mut retained, 1.0);
    assert_eq!(renderer.animation_command_work_for_test()[1], command_publications);
    assert_eq!(retained.data(), actual.data());
}

#[test]
fn scoped_projective_overlay_keeps_ancestor_clip_and_held_peer() {
    let html = "<!doctype html><style>
        body { margin:0; background:white }
        #clip { position:relative; width:110px; height:52px; overflow:hidden; opacity:.5 }
        #owner { margin-left:20px; width:75px; height:22px; overflow:hidden; opacity:.25;
            transform:perspective(140px) rotateY(39deg); transform-origin:left top; view-transition-name:none }
        #part { width:70px; height:64px; background:blue; view-transition-name:part }
        #peer { position:absolute; top:64px; width:20px; height:16px; background:red }
        #owner::view-transition-group(part), #owner::view-transition-image-pair(part),
        #owner::view-transition-old(part), #owner::view-transition-new(part) { animation:none }
        #owner::view-transition-old(part) { opacity:0 }
        #owner::view-transition-new(part) { opacity:1 }
        </style><div id=clip><div id=owner><div id=part></div></div></div><div id=peer></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 180.0, 110.0);
    let owner = doc.get_element_by_id("owner").unwrap();
    let peer = doc.get_element_by_id("peer").unwrap();
    let first = doc.start_element_view_transition(owner, vec![]).0;
    let second = doc.start_element_view_transition(peer, vec![]).0;
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, first), None);
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, peer, second), None);
    doc.set_attribute(peer, "style", "background:yellow");
    assert_eq!(renderer.activate_element_view_transition(&mut doc, owner, first), None);
    let mut surface = Pixmap::new(180, 110).unwrap();
    renderer.render(&mut doc, &mut surface, 1.0);
    let visible = pixel(&surface, 30, 36);
    assert!((126..=129).contains(&visible[0]) && visible[0] == visible[1] && visible[2] == 255,
        "the ancestor opacity applies outside the owner's own clip: {visible:?}");
    assert_eq!(pixel(&surface, 30, 58), WHITE);
    assert_eq!(pixel(&surface, 4, 70), RED);
    assert_eq!(doc.element_view_transition_frame(owner, first), Some(VtEnd::Finished(first)));
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 30, 36), WHITE);
    assert_eq!(pixel(&surface, 4, 70), RED);
    assert_eq!(doc.active_element_view_transition(peer).unwrap().id, second);
}

#[test]
fn document_view_transition_geometry_skips_a_hidden_flat_tree_ancestor() {
    let html = "<!doctype html><style>
        html { view-transition-name:none }
        body { margin:0; background:white }
        #part { width:35px; height:16px; background:blue; view-transition-name:part }
        #peer { position:absolute; top:35px; width:22px; height:14px; background:red }
        ::view-transition-group(part) { animation-play-state:paused }
        </style><div id=wrapper><div id=part></div></div><div id=peer></div>";
    let (mut renderer, mut doc, mut surface) = started(html);
    let id = doc.active_view_transition().unwrap().id;
    let wrapper = doc.get_element_by_id("wrapper").unwrap();
    let source = doc.get_element_by_id("part").unwrap();
    let peer = doc.get_element_by_id("peer").unwrap();
    let peer_id = doc.start_element_view_transition(peer, vec![]).0;
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, peer, peer_id), None);
    doc.set_attribute(peer, "style", "background:yellow");
    doc.update_computed_style(renderer.layout_engine());
    assert_eq!(doc.activate_view_transition(), None);
    assert_eq!(doc.active_view_transition().unwrap().named[0].new_element, Some(source));
    assert!(doc.find_webcore(source).unwrap().captured_in_view_transition());
    assert_eq!(doc.view_transition_frame(), None);
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 4, 39), RED);

    doc.set_attribute(wrapper, "style", "content-visibility:hidden");
    doc.update_computed_style(renderer.layout_engine());
    assert!(doc.is_connected(source));
    assert_eq!(doc.view_transition_frame(), Some(VtEnd::Skipped(id, "InvalidStateError")));
    assert!(doc.active_view_transition().is_none());
    assert!(!doc.find_webcore(source).unwrap().captured_in_view_transition());
    let held_peer = doc.active_element_view_transition(peer).unwrap();
    assert_eq!(held_peer.id, peer_id);
    assert_eq!(held_peer.phase, VtPhase::UpdateCallbackCalled);
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 4, 39), RED);
}

#[test]
fn scoped_overlay_projects_once_within_an_inherited_3d_context() {
    compare_scoped_overlay_in_3d_context("transform:translateZ(18px) rotateY(45deg)");
}

#[test]
fn scoped_overlay_without_its_own_plane_stays_in_the_parents_open_plane() {
    compare_scoped_overlay_in_3d_context("");
}

fn compare_scoped_overlay_in_3d_context(owner_transform: &str) {
    let html = "<!doctype html><style>
        body { margin:0; background:white }
        #scene { position:relative; margin:20px 0 0 28px; width:130px; height:100px;
            transform:perspective(290px) rotateX(28deg); transform-origin:left top; transform-style:preserve-3d }
        #owner { margin-left:10px; width:100px; height:70px; __owner_transform__;
            transform-origin:left center; view-transition-name:none }
        #part { margin-left:5px; width:72px; height:46px; background:blue; view-transition-name:part }
        #front { position:absolute; left:36px; top:15px; width:18px; height:16px;
            background:red; transform:translateZ(72px) }
        #owner::view-transition-group(part), #owner::view-transition-image-pair(part),
        #owner::view-transition-old(part), #owner::view-transition-new(part) { animation:none }
        #owner::view-transition-old(part) { opacity:0 }
        #owner::view-transition-new(part) { opacity:1 }
        </style><div id=scene><div id=owner><div id=part></div></div><div id=front></div></div>";
    let mut renderer = Renderer::new();
    let html = html.replace("__owner_transform__", owner_transform);
    let mut doc = renderer.load_html_vp(&html, 190.0, 140.0);
    let owner = doc.get_element_by_id("owner").unwrap();
    let mut reference = Pixmap::new(190, 140).unwrap();
    renderer.render(&mut doc, &mut reference, 1.0);
    let id = doc.start_element_view_transition(owner, vec![]).0;
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, owner, id), None);
    assert_eq!(renderer.activate_element_view_transition(&mut doc, owner, id), None);
    let mut overlay = Pixmap::new(190, 140).unwrap();
    renderer.render(&mut doc, &mut overlay, 1.0);

    // Interior pixels leave antialiasing out of the comparison while still
    // checking projected area, depth order, and unexpected painted pixels.
    let mut blue = 0;
    let mut red = 0;
    let mut white = 0;
    for y in 1..139 {
        for x in 1..189 {
            let expected = pixel(&reference, x, y);
            if ![(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)].into_iter()
                .all(|(x, y)| pixel(&reference, x, y) == expected)
            {
                continue;
            }
            let actual = pixel(&overlay, x, y);
            match expected {
                BLUE => { blue += 1; assert!(actual[0] < 64 && actual[2] == 255, "{x},{y}: {actual:?}"); }
                RED => { red += 1; assert_eq!(actual, RED, "{x},{y}"); }
                WHITE => { white += 1; assert!(actual[0] > 191 && actual[1] > 191, "{x},{y}: {actual:?}"); }
                _ => {}
            }
        }
    }
    assert!(blue > 200 && red > 50 && white > 400);
}

#[test]
fn document_view_transition_skips_when_a_live_capture_fragments() {
    use crate::dom::view_transition::CaptureSubject;

    let html = "<!doctype html><style>
        html { view-transition-name:none }
        body { margin:0; background:white }
        #spacer { width:100px; height:950px }
        #container { width:500px; height:500px }
        #container.fragmented { columns:2 }
        #target { width:200px; height:200px; background:green; view-transition-name:target }
        #other { width:100px; height:100px; background:blue; view-transition-name:other }
        #peer { position:absolute; left:650px; top:15px; width:22px; height:14px; background:red }
        ::view-transition-group(*) { animation-play-state:paused }
        </style><div id=container><div id=spacer></div><div id=target></div></div><div id=other></div><div id=peer></div>";
    let mut renderer = Renderer::new();
    let mut doc = renderer.load_html_vp(html, 800.0, 600.0);
    let root = doc.document_element().unwrap();
    let target = doc.get_element_by_id("target").unwrap();
    let other = doc.get_element_by_id("other").unwrap();
    let container = doc.get_element_by_id("container").unwrap();
    let peer = doc.get_element_by_id("peer").unwrap();
    let mut surface = Pixmap::new(800, 600).unwrap();

    let (id, _) = doc.start_view_transition(vec![]);
    assert_eq!(renderer.capture_view_transition_old(&mut doc), None);
    let peer_id = doc.start_element_view_transition(peer, vec![]).0;
    assert_eq!(renderer.capture_element_view_transition_old(&mut doc, peer, peer_id), None);
    doc.set_attribute(peer, "style", "background:yellow");
    assert_eq!(renderer.activate_element_view_transition(&mut doc, root, id), None);
    let state = doc.active_view_transition().unwrap();
    assert_eq!(state.phase, VtPhase::Animating);
    assert_eq!(state.named.len(), 2);
    for element in [target, other] {
        assert!(state.named.iter().any(|capture| capture.new_element == Some(element) && capture.old_image.is_some()));
        assert!(doc.capture_still_rendered(root, element));
        assert!(doc.layout_box_node(element).unwrap().captured_in_view_transition());
    }
    assert_eq!(doc.view_transition_frame(), None);
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 655, 20), RED);

    doc.set_attribute(container, "class", "fragmented");
    doc.update_computed_style(renderer.layout_engine());
    let fragments = &doc.layout_box_node(target).unwrap().layout.box_fragments;
    assert_eq!(fragments.len(), 2, "{fragments:?}");
    assert!(doc.is_connected(target));
    assert!(!doc.capture_still_rendered(root, target));
    assert!(doc.capture_still_rendered(root, other));
    let discovered = doc.discover_view_transition_captures(None, Some(id)).unwrap();
    assert_eq!(discovered.len(), 1);
    assert_eq!(discovered[0].subject, CaptureSubject::Element(other));
    assert_eq!(doc.view_transition_frame(), Some(VtEnd::Skipped(id, "InvalidStateError")));
    assert!(doc.active_view_transition().is_none());
    for element in [target, other] {
        assert!(!doc.layout_box_node(element).unwrap().captured_in_view_transition());
    }
    let held_peer = doc.active_element_view_transition(peer).unwrap();
    assert_eq!((held_peer.id, held_peer.phase), (peer_id, VtPhase::UpdateCallbackCalled));
    renderer.render(&mut doc, &mut surface, 1.0);
    assert_eq!(pixel(&surface, 655, 20), RED);
}
