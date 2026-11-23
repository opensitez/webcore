//! Mouse input: hit-testing a point and dispatching the events it implies.

#![allow(unused_imports)]
use crate::renderer::raster_guard::CheckedInvert;
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

/// Stable active-pointer identity of the native mouse input stream.
pub(crate) const MOUSE_POINTER_ID: u32 = 1;

#[derive(Clone, Copy)]
pub(crate) struct PointerSnapshot {
    pub(crate) target: u32,
    doc_pos: (f32, f32),
    client_pos: (f32, f32),
    button: u8,
    pub(crate) capture: PointerCaptureTargets,
    captured_up_pending: bool,
}

#[derive(Clone, Copy)]
enum MouseEventTarget {
    Sample,
    Hit(u32),
    SampledMotion(u32),
    CapturedRelease(u32),
}

#[derive(Clone, Copy, Default)]
pub(crate) struct PointerCaptureTargets {
    pub(crate) current: u32,
    pub(crate) pending: u32,
}

impl Document {
    pub(crate) fn has_pointer_capture(&self, target: u32, pointer: u32) -> bool {
        pointer == MOUSE_POINTER_ID && self.pointer_snapshot.is_some_and(|snapshot| {
            target != 0 && snapshot.capture.pending == target
        })
    }

    pub(crate) fn set_pointer_capture(
        &mut self, target: u32, pointer: u32,
    ) -> Result<(), &'static str> {
        if pointer != MOUSE_POINTER_ID || self.pointer_snapshot.is_none() {
            return Err("NotFoundError");
        }
        if !self.is_connected(target) {
            return Err("InvalidStateError");
        }
        if self.pointer_buttons != 0 {
            if let Some(snapshot) = self.pointer_snapshot.as_mut() {
                snapshot.capture.pending = target;
            }
        }
        Ok(())
    }

    pub(crate) fn release_pointer_capture(
        &mut self, target: u32, pointer: u32,
    ) -> Result<(), &'static str> {
        let Some(snapshot) = self.pointer_snapshot.as_mut().filter(|_| pointer == MOUSE_POINTER_ID) else {
            return Err("NotFoundError");
        };
        if snapshot.capture.pending == target {
            snapshot.capture.pending = 0;
        }
        Ok(())
    }

    pub(crate) fn capture_target_disconnected(&mut self, subtree: u32) {
        use crate::dom::events::DOCUMENT_TARGET;

        let Some(snapshot) = self.pointer_snapshot else { return };
        let capture = snapshot.capture;
        let removes = |target| target != 0 && target != DOCUMENT_TARGET
            && self.input_propagation_path(target).into_iter().any(|(id, _)| id == subtree);
        let current_removed = removes(capture.current);
        let pending_removed = removes(capture.pending);
        let capture = &mut self.pointer_snapshot.as_mut().unwrap().capture;
        if current_removed {
            capture.current = DOCUMENT_TARGET;
        }
        if pending_removed {
            capture.pending = 0;
        }
    }

    fn emit_mouse_capture_event(&mut self, kind: &str, target: u32, source: &HtmlEvent) -> bool {
        let mut event = crate::dom::events::DomEvent::new(kind, target);
        event.client_x = source.client_pos.0;
        event.client_y = source.client_pos.1;
        event.button = source.button;
        event.set_buttons(self.pointer_buttons);
        event.ctrl_key = source.ctrl_key;
        event.shift_key = source.shift_key;
        event.alt_key = source.alt_key;
        event.meta_key = source.meta_key;
        event.mouse_pointer_id = std::num::NonZeroU32::new(MOUSE_POINTER_ID);
        event.set_scroll_offset(self.scroll_x, self.scroll_y);
        self.dispatch_dom_event(&mut event)
    }

    fn process_pending_mouse_capture(&mut self, event: &HtmlEvent) -> bool {
        use crate::dom::events::DOCUMENT_TARGET;

        let Some(snapshot) = self.pointer_snapshot else { return false };
        let mut capture = snapshot.capture;
        if capture.current == 0 && capture.pending == 0 {
            return false;
        }
        if capture.pending != 0 && !self.is_connected(capture.pending) {
            capture.pending = 0;
        }
        // The removed owner's loss still belongs to its Document. Publish
        // the pending change for native listeners querying hasPointerCapture.
        self.pointer_snapshot.as_mut().unwrap().capture.pending = capture.pending;
        if capture.current == capture.pending {
            return false;
        }
        let mut handled = false;
        if capture.current != 0 {
            let previous = if self.is_connected(capture.current) {
                capture.current
            } else {
                DOCUMENT_TARGET
            };
            handled |= self.emit_mouse_capture_event("lostpointercapture", previous, event);
        }

        let Some(snapshot) = self.pointer_snapshot.as_mut() else { return handled };
        let pending = snapshot.capture.pending;
        // Only the actual input route observes current. HasPointerCapture
        // reads pending, which a native listener can replace during got.
        // Publishing current also lets synchronous removal retarget its loss
        // to the Document and leave a new pending owner intact.
        snapshot.capture.current = pending;
        if pending != 0 && pending != capture.current {
            handled |= self.emit_mouse_capture_event("gotpointercapture", pending, event);

            // A native got handler can remove the new owner. Reconcile that
            // removal before the same physical sample fires a boundary or
            // motion event. Preserve any separately requested pending owner.
            let acquired_was_removed = self.pointer_snapshot.is_some_and(|snapshot| {
                snapshot.capture.current == DOCUMENT_TARGET
                    || (snapshot.capture.current == pending && !self.is_connected(pending))
            });
            if acquired_was_removed {
                let capture = &mut self.pointer_snapshot.as_mut().unwrap().capture;
                capture.current = 0;
                if capture.pending == pending {
                    capture.pending = 0;
                }
                handled |= self.emit_mouse_capture_event("lostpointercapture", DOCUMENT_TARGET, event);
            }
        }
        handled
    }

    fn mouse_capture_target(&self) -> Option<u32> {
        let target = self.pointer_snapshot?.capture.current;
        self.is_connected(target).then_some(target)
    }

    fn mouse_motion_event(&self, doc_point: (f32, f32)) -> HtmlEvent {
        let mut event = HtmlEvent::new(HtmlEventType::PointerMove);
        event.doc_pos = doc_point;
        event.client_pos = (doc_point.0 - self.scroll_x, doc_point.1 - self.scroll_y);
        event
    }

    pub(crate) fn prepare_replay_capture_motion(&mut self, client: (f32, f32)) -> bool {
        if !self.pointer_snapshot.is_some_and(|snapshot| {
            snapshot.capture.current != snapshot.capture.pending
        }) {
            return false;
        }
        let point = (client.0 + self.scroll_x, client.1 + self.scroll_y);
        let event = self.mouse_motion_event(point);
        self.process_pending_mouse_capture(&event);
        true
    }

    /// Returns true when another notification must be delivered before motion.
    pub(crate) fn resume_replay_capture_motion(&mut self, client: (f32, f32)) -> bool {
        use crate::dom::events::DOCUMENT_TARGET;

        let Some(snapshot) = self.pointer_snapshot else {
            return false;
        };
        let point = (client.0 + self.scroll_x, client.1 + self.scroll_y);
        if snapshot.capture.current == DOCUMENT_TARGET {
            self.pointer_snapshot.as_mut().unwrap().capture.current = 0;
            let event = self.mouse_motion_event(point);
            self.emit_mouse_capture_event("lostpointercapture", DOCUMENT_TARGET, &event);
            return true;
        }
        self.process_pointer_motion_sample(point, None, true);
        false
    }
}

#[cfg(test)]
mod native_pointer_capture_tests {
    use super::*;

    #[test]
    fn native_mouse_capture_retargets_motion_and_releases_after_up_or_cancel() {
        use crate::dom::{
            events::{ListenerOptions, WINDOW_TARGET},
            HtmlEventType,
        };
        use std::sync::{Arc, Mutex};

        for terminal in [HtmlEventType::PointerUp, HtmlEventType::PointerCancel] {
            let mut doc = crate::parse_html(
                "<style>body{margin:0}div{position:absolute;top:0;width:80px;height:50px}             #owner{left:0}#peer{left:100px}</style><div id=owner></div><div id=peer></div>",
            );
            let mut layout = crate::layout::LayoutEngine::new();
            layout.viewport_h = 100.0;
            layout.layout(&mut doc, 200.0);
            let owner = doc.get_element_by_id("owner").unwrap();
            let peer = doc.get_element_by_id("peer").unwrap();
            let pointer = MOUSE_POINTER_ID;
            let trace = Arc::new(Mutex::new(Vec::new()));

            doc.add_event_listener(owner, "pointerdown", Box::new(move |event, doc| {
                assert_eq!(event.mouse_pointer_id.map(std::num::NonZeroU32::get), Some(pointer));
                assert_eq!(doc.set_pointer_capture(owner, pointer), Ok(()));
                assert!(doc.has_pointer_capture(owner, pointer));
            }), ListenerOptions::default());

            for kind in ["gotpointercapture", "pointermove", terminal.as_str(), "lostpointercapture"] {
                let trace = trace.clone();
                doc.add_event_listener(WINDOW_TARGET, kind, Box::new(move |event, doc| {
                    assert!(event.is_trusted);
                    assert_eq!(event.mouse_pointer_id.map(std::num::NonZeroU32::get), Some(pointer));
                    trace.lock().unwrap().push((
                        event.event_type.clone(),
                        event.target,
                        event.buttons(),
                        doc.has_pointer_capture(owner, pointer),
                    ));
                }), ListenerOptions::capture(true));
            }

            doc.process_mouse_event(HtmlEventType::PointerDown, (12.0, 9.0), 0);
            assert!(doc.has_pointer_capture(owner, pointer));
            doc.process_pointer_motion((112.0, 11.0));
            assert_eq!(doc.element_from_point(112.0, 11.0), Some(peer));
            doc.process_mouse_event(terminal, (112.0, 11.0), 0);
            assert!(!doc.has_pointer_capture(owner, pointer));
            assert_eq!(*trace.lock().unwrap(), vec![
                ("gotpointercapture".to_owned(), owner, 1, true),
                ("pointermove".to_owned(), owner, 1, true),
                (terminal.as_str().to_owned(), owner, 0, true),
                ("lostpointercapture".to_owned(), owner, 0, false),
            ]);
        }
    }

    #[test]
    fn native_mouse_capture_revalidates_owner_after_got_notification() {
        use crate::dom::{
            events::{DOCUMENT_TARGET, ListenerOptions, WINDOW_TARGET},
            HtmlEventType,
        };
        use std::sync::{Arc, Mutex};

        let mut doc = crate::parse_html(
            concat!(
                "<style>body{margin:0}div{position:absolute;top:0;width:80px;height:50px}",
                "#owner{left:0}#peer,#cover{left:100px}</style>",
                "<div id=owner></div><div id=peer></div><div id=cover></div>",
            ),
        );
        let mut layout = crate::layout::LayoutEngine::new();
        layout.viewport_h = 100.0;
        layout.layout(&mut doc, 200.0);
        let owner = doc.get_element_by_id("owner").unwrap();
        let peer = doc.get_element_by_id("peer").unwrap();
        let cover = doc.get_element_by_id("cover").unwrap();
        let body = doc.body().unwrap();
        doc.process_pointer_motion((12.0, 9.0));

        let trace = Arc::new(Mutex::new(Vec::new()));
        for kind in ["gotpointercapture", "lostpointercapture", "pointerout", "pointermove"] {
            let trace = trace.clone();
            doc.add_event_listener(WINDOW_TARGET, kind, Box::new(move |event, _| {
                trace.lock().unwrap().push((event.event_type.clone(), event.target));
            }), ListenerOptions::capture(true));
        }
        doc.add_event_listener(owner, "pointerdown", Box::new(move |_, doc| {
            assert_eq!(doc.set_pointer_capture(owner, MOUSE_POINTER_ID), Ok(()));
        }), ListenerOptions::default());
        let observed = trace.clone();
        doc.add_event_listener(owner, "gotpointercapture", Box::new(move |_, doc| {
            doc.remove_child(owner);
            doc.remove_child(cover);
            doc.append_child(body, owner);
            assert!(!doc.has_pointer_capture(owner, MOUSE_POINTER_ID));
            assert_eq!(*observed.lock().unwrap(), vec![("gotpointercapture".to_owned(), owner)]);
        }), ListenerOptions::default());

        doc.process_mouse_event(HtmlEventType::PointerDown, (12.0, 9.0), 0);
        let cached_hit = doc.element_from_point(112.0, 11.0);
        assert_eq!(cached_hit, Some(cover));
        doc.process_pointer_motion_with_hit((112.0, 11.0), cached_hit);
        assert_eq!(*trace.lock().unwrap(), vec![
            ("gotpointercapture".to_owned(), owner),
            ("lostpointercapture".to_owned(), DOCUMENT_TARGET),
            ("pointerout".to_owned(), owner),
            ("pointermove".to_owned(), peer),
        ]);
    }
}

#[cfg(test)]
mod title_descendant_activation_oracle_tests {
    use super::*;

    #[test]
    fn title_link_subpixel_descendant_boundary_preserves_activation_after_scroll() {
        for scroll in [0.0, 200.0] {
            for cross_boundary in [false, true] {
                let mut doc = crate::parse_html("<style>body{margin:0}header{position:sticky;top:0;height:32px;z-index:5;background:white}a{display:block;width:200px;padding:4px}span{display:inline-block;width:80px;height:24px}</style><header>header</header><div style='height:400px'></div><h3><a id=link href='https://example.test/article'><span id=title>Neutral title</span></a></h3><div style='height:800px'></div>");
                let mut engine = crate::layout::LayoutEngine::new();
                engine.viewport_h = 600.0;
                engine.layout(&mut doc, 400.0);
                doc.scroll_y = scroll;
                let link = doc.get_element_by_id("link").unwrap();
                let title = doc.get_element_by_id("title").unwrap();
                let rect = doc.get_node(title).unwrap().layout.border_rect;
                let press = (rect.right() - 0.5, rect.y + rect.h * 0.5);
                let release = if cross_boundary { (rect.right() + 0.5, press.1) } else { press };
                assert_eq!(doc.pointer_hit(press, 0), Some(title), "press title fragment");
                assert_eq!(doc.pointer_hit(release, 0), Some(if cross_boundary { link } else { title }),
                    "release inside same anchor; scroll={scroll}");
                let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                let observed = calls.clone();
                doc.on_navigate = Some(Box::new(move |url| {
                    observed.lock().unwrap().push(url.to_owned()); true
                }));
                doc.process_mouse_event(crate::dom::HtmlEventType::MouseDown, press, 0);
                assert_eq!(doc.mousedown_target, title);
                // No drag or selection; only the one-pixel target boundary
                // differs from the identical-target control.
                doc.process_mouse_event(crate::dom::HtmlEventType::MouseUp, release, 0);
                assert!(!doc.drag_active && !doc.editor.has_selection());
                assert_eq!(*calls.lock().unwrap(), vec!["https://example.test/article".to_owned()],
                    "scroll={scroll}, cross_boundary={cross_boundary}, activation={:?}: nearest common ancestor remains the same anchor",
                    doc.pointer_activation_target);
            }
        }
    }
}

#[cfg(test)]
mod common_click_target_tests {
    use super::*;
    use crate::dom::{HtmlEventType as E, events::ListenerOptions};
    use std::sync::{Arc, Mutex};

    fn document(body: &str) -> Document {
        let mut doc = crate::parse_html(&format!("<style>body{{margin:0}}a,label{{display:inline-block;padding:4px}}span{{display:inline-block;width:40px;height:24px}}</style>{body}"));
        let mut engine = crate::layout::LayoutEngine::new();
        engine.viewport_h = 300.0;
        engine.layout(&mut doc, 500.0);
        doc
    }
    fn node(doc: &Document, name: &str) -> u32 { doc.get_element_by_id(name).unwrap() }
    fn send(doc: &mut Document, event: E, target: u32) {
        // Explicit targets model one authenticated physical sample and keep
        // these event-routing tests independent of fragment geometry. The
        // companion title oracle uses actual geometric hit sampling.
        doc.process_mouse_event_at_target(event, (10.0, 10.0), 0,
            false, false, false, false, Some(target));
    }
    fn navigation(doc: &mut Document) -> Arc<Mutex<Vec<String>>> {
        let result = Arc::new(Mutex::new(Vec::new()));
        let capture = result.clone();
        doc.on_navigate = Some(Box::new(move |url| { capture.lock().unwrap().push(url.to_owned()); true }));
        result
    }

    #[test]
    fn common_click_target_different_links_do_not_activate_release_link() {
        let mut doc = document("<div id=scope><a href='/one'><span id=a>A</span></a><a href='/two'><span id=b>B</span></a></div>");
        let a = node(&doc, "a"); let b = node(&doc, "b"); let scope = node(&doc, "scope");
        assert_eq!(doc.common_pointer_click_target(a, b), Some(scope));
        let observed = Arc::new(Mutex::new(Vec::new())); let capture = observed.clone();
        doc.add_event_listener(scope, "click", Box::new(move |event, _| {
            capture.lock().unwrap().push(event.target);
        }), ListenerOptions::default());
        let navigated = navigation(&mut doc);
        send(&mut doc, E::MouseDown, a); send(&mut doc, E::MouseUp, b);
        assert_eq!(*observed.lock().unwrap(), vec![scope]);
        assert!(navigated.lock().unwrap().is_empty());
        assert_eq!(doc.pointer_activation_target, Some(scope));
    }

    #[test]
    fn common_click_target_popup_outside_document_zero_hit_preserves_selection() {
        let mut doc = document("<style>html,body{pointer-events:none}select{pointer-events:auto}</style><select id=s style='position:absolute;top:0;left:0;width:120px;height:24px'><option>A</option><option>B</option><option>C</option></select>");
        let select = node(&doc, "s");
        assert_eq!(doc.common_pointer_click_target(0, 0), None);
        assert_eq!(doc.common_pointer_click_target(0, select), None);
        assert_eq!(doc.common_pointer_click_target(select, 0), None);
        let navigated = navigation(&mut doc);
        let page_clicks = Arc::new(Mutex::new(0usize)); let observed = page_clicks.clone();
        doc.add_event_listener(crate::dom::events::DOCUMENT_TARGET, "click",
            Box::new(move |_, _| *observed.lock().unwrap() += 1), ListenerOptions::default());
        doc.open_select = select;
        let point = {
            let popup = doc.select_popup().unwrap();
            let row = &popup.rows[1];
            (popup.rect.x + 10.0, popup.rect.y + 4.0 + row.top + row.height / 2.0)
        };
        assert_eq!(doc.pointer_hit(point, 0), None,
            "the native popup row must lie outside all page hit areas");
        doc.process_mouse_event(E::MouseDown, point, 0);
        doc.process_mouse_event(E::MouseUp, point, 0);
        assert_eq!(doc.selected_index(select), 1);
        assert_eq!(doc.open_select, 0);
        assert_eq!(doc.pointer_activation_target, None, "never publish Some(0)");
        assert!(navigated.lock().unwrap().is_empty());
        assert_eq!(*page_clicks.lock().unwrap(), 0, "popup owns the input");
    }

    #[test]
    fn common_click_target_capture_cancel_and_mouseup_target_remain_exact() {
        for cancel in [false, true] {
            let mut doc = document("<div id=scope><a id=link href='/article'><span id=a>A</span><span id=b>B</span></a></div>");
            let scope = node(&doc, "scope"); let link = node(&doc, "link");
            let a = node(&doc, "a"); let b = node(&doc, "b");
            let trace = Arc::new(Mutex::new(Vec::new()));
            for (id, capture_phase) in [(scope, true), (link, false), (scope, false)] {
                let trace = trace.clone();
                doc.add_event_listener(id, "click", Box::new(move |event, _| {
                    trace.lock().unwrap().push((event.current_target, event.target));
                    if cancel && capture_phase { event.prevent_default(); }
                }), ListenerOptions::capture(capture_phase));
            }
            let ups = Arc::new(Mutex::new(Vec::new())); let capture = ups.clone();
            doc.add_event_listener(scope, "mouseup", Box::new(move |event, _| {
                capture.lock().unwrap().push(event.target);
            }), ListenerOptions::default());
            let navigated = navigation(&mut doc);
            send(&mut doc, E::MouseDown, a); send(&mut doc, E::MouseUp, b);
            assert_eq!(*trace.lock().unwrap(), vec![(scope, link), (link, link), (scope, link)]);
            assert_eq!(*ups.lock().unwrap(), vec![b], "only Click is retargeted");
            assert_eq!(navigated.lock().unwrap().len(), usize::from(!cancel));
            assert_eq!(doc.pointer_activation_target, (!cancel).then_some(link));
        }
    }

    #[test]
    fn common_click_target_removed_endpoint_or_click_owner_cannot_activate() {
        for remove_during_click in [false, true] {
            let mut doc = document("<a id=link href='/article'><span id=a>A</span><span id=b>B</span></a>");
            let link = node(&doc, "link"); let a = node(&doc, "a"); let b = node(&doc, "b");
            let navigated = navigation(&mut doc);
            let clicks = Arc::new(Mutex::new(0usize)); let count = clicks.clone();
            doc.add_event_listener(link, "click", Box::new(move |_, doc| {
                *count.lock().unwrap() += 1;
                if remove_during_click { doc.remove(link); }
            }), ListenerOptions::default());
            send(&mut doc, E::MouseDown, a);
            if !remove_during_click { doc.remove(a); }
            send(&mut doc, E::MouseUp, b);
            assert_eq!(*clicks.lock().unwrap(), usize::from(remove_during_click));
            assert!(navigated.lock().unwrap().is_empty());
            assert_eq!(doc.pointer_activation_target, None);
        }
    }

    #[test]
    fn common_click_target_drag_cancel_and_native_controls_preserve_routing() {
        for cancel in [false, true] {
            let mut doc = document("<a id=link href='/article'><span id=a>A</span><span id=b>B</span></a>");
            let a = node(&doc, "a"); let b = node(&doc, "b");
            let navigated = navigation(&mut doc);
            send(&mut doc, E::MouseDown, a);
            if cancel { send(&mut doc, E::PointerCancel, a); }
            else {
                doc.process_mouse_event_at_target(E::MouseMove, (30.0, 10.0), 0,
                    false, false, false, false, Some(b));
                assert!(doc.drag_active);
            }
            send(&mut doc, E::MouseUp, b);
            assert!(navigated.lock().unwrap().is_empty());
            assert_eq!(doc.pointer_activation_target, None);
        }
        for cancel in [false, true] {
            let mut doc = document("<input id=c type=checkbox><label id=label for=c><span id=a>A</span><span id=b>B</span></label>");
            let c = node(&doc, "c"); let label = node(&doc, "label");
            let a = node(&doc, "a"); let b = node(&doc, "b");
            if cancel {
                doc.add_event_listener(label, "click", Box::new(|event, _| event.prevent_default()), ListenerOptions::default());
            }
            send(&mut doc, E::MouseDown, a); send(&mut doc, E::MouseUp, b);
            assert_eq!(doc.checked(c), !cancel, "label activation remains canonical");
        }
        let mut doc = document("<input id=range type=range min=0 max=100 value=20 style='width:200px'>");
        let range = node(&doc, "range");
        let root = doc.root.node_id;
        send(&mut doc, E::MouseDown, range);
        assert_eq!(doc.dragging_range, range);
        // Range release outside the control still takes its original commit
        // branch before generic common-ancestor click routing.
        send(&mut doc, E::MouseUp, root);
        assert_eq!(doc.dragging_range, 0);
        assert_ne!(doc.pointer_activation_target, Some(range));
        let mut doc = document("<a href='/article'><span id=a>A</span><span id=b>B</span></a>");
        let a = node(&doc, "a"); let b = node(&doc, "b");
        let navigated = navigation(&mut doc);
        send(&mut doc, E::MouseDown, a);
        doc.editor.sel_start = 0; doc.editor.sel_end = 1;
        send(&mut doc, E::MouseUp, b);
        assert!(doc.editor.has_selection());
        assert!(navigated.lock().unwrap().is_empty(), "selection still suppresses link default");
        for disabled in [false, true] {
            let mut doc = document(&format!("<button id=button {}><span id=a>A</span><span id=b>B</span></button>",
                if disabled { "disabled" } else { "" }));
            let button = node(&doc, "button"); let a = node(&doc, "a"); let b = node(&doc, "b");
            send(&mut doc, E::MouseDown, a); send(&mut doc, E::MouseUp, b);
            assert_eq!(doc.pointer_activation_target, (!disabled).then_some(button));
        }
    }

    #[test]
    fn common_click_target_shadow_ancestry_uses_existing_event_retargeting() {
        for mode in [ShadowMode::Open, ShadowMode::Closed] {
        let mut doc = crate::parse_html("<div id=host></div>");
        let host = node(&doc, "host");
        doc.attach_shadow(host, mode).unwrap();
        assert!(doc.set_shadow_inner_html(host, "<a href='/article'><span>A</span><span>B</span></a>"));
        let anchor = &doc.get_node(host).unwrap().shadow_root.as_ref().unwrap().children[0];
        let link = anchor.node_id; let a = anchor.children[0].node_id; let b = anchor.children[1].node_id;
        assert_eq!(doc.common_pointer_click_target(a, b), Some(link));
        let trace = Arc::new(Mutex::new(Vec::new()));
        for (id, capture_phase) in [(host, true), (link, false), (host, false)] {
            let trace = trace.clone();
            doc.add_event_listener(id, "click", Box::new(move |event, _| {
                trace.lock().unwrap().push((event.current_target, event.target));
            }), ListenerOptions::capture(capture_phase));
        }
        send(&mut doc, E::MouseDown, a); send(&mut doc, E::MouseUp, b);
        assert_eq!(*trace.lock().unwrap(), vec![(host, host), (link, link), (host, host)]);
        assert_eq!(doc.pointer_activation_target, Some(link));
        trace.lock().unwrap().clear();
        let navigated = navigation(&mut doc);
        assert_eq!(doc.common_pointer_click_target(a, host), Some(host));
        send(&mut doc, E::MouseDown, a); send(&mut doc, E::MouseUp, host);
        assert_eq!(*trace.lock().unwrap(), vec![(host, host), (host, host)]);
        assert!(navigated.lock().unwrap().is_empty(), "host release must not activate the internal link");
        }
    }
}

impl Document {
    pub(crate) fn set_active_target(&mut self, target: u32) -> bool {
        crate::css::change_active_target(self, target)
    }

    fn cancel_pointer_input(&mut self) -> bool {
        let mut changed = self.mousedown_target != 0
            || self.drag_source != 0
            || self.drag_active
            || self.dragging_range != 0
            || self.editor.mouse_down
            || self.scrollbar_drag.is_some()
            || self.resize_drag.is_some();
        if self.keyboard_space_target == 0 {
            changed |= self.set_active_target(0);
        }
        self.mousedown_target = 0;
        self.set_svg_use_press_path(None);
        self.pointer_activation_target = None;
        self.pointer_snapshot = None;
        self.pointer_buttons = 0;
        self.drag_source = 0;
        self.drag_active = false;
        self.editor.mouse_down = false;
        self.scrollbar_drag = None;
        self.resize_drag = None;
        changed |= self.commit_range_drag();
        changed
    }

    pub(crate) fn cancel_pending_input(&mut self) -> bool {
        let touch_canceled = self.cancel_touch_contacts();
        let armed = self.keyboard_space_target != 0 || self.keyboard_activation_target.is_some();
        self.keyboard_space_target = 0;
        self.keyboard_activation_target = None;
        if let Some(snapshot) = self.pointer_snapshot.filter(|snapshot|
            snapshot.capture.current != 0 || snapshot.capture.pending != 0
        ) {
            return self.process_mouse_event(crate::dom::HtmlEventType::PointerCancel, snapshot.doc_pos, snapshot.button)
                || armed || touch_canceled;
        }
        self.cancel_pointer_input() || armed || touch_canceled
    }

    /// A pointer event with no modifier keys held.
    ///
    /// The plain spelling, kept because almost every caller has no modifiers to
    /// report and a `false, false, false, false` tail at each of them says
    /// nothing. `process_mouse_event_with_modifiers` is the full event.
    pub fn process_mouse_event(
        &mut self,
        etype: crate::dom::HtmlEventType,
        doc_pt: (f32, f32),
        button: u8,
    ) -> bool {
        self.process_mouse_event_with_modifiers(etype, doc_pt, button, false, false, false, false)
    }

    /// A pointer event, with the modifier keys that were held.
    ///
    /// Modifiers are part of a pointer event, not decoration: HTML's list box
    /// asks the user agent to "allow the user to request that the option whose
    /// selectedness is true, if any, be unselected", and every platform spells
    /// that request as a modified click. Without them the control had a correct
    /// algorithm and no way to reach it.
    ///
    /// Four bools rather than a struct, matching `process_key_event`, which
    /// already carries its modifiers this way — one convention for both halves
    /// of the input surface.
    pub fn process_mouse_event_with_modifiers(
        &mut self,
        etype: crate::dom::HtmlEventType,
        doc_pt: (f32, f32),
        button: u8,
        ctrl: bool,
        shift: bool,
        _alt: bool,
        meta: bool,
    ) -> bool {
        self.process_mouse_event_at_target(etype, doc_pt, button, ctrl, shift, _alt, meta, None)
    }

    /// One physical sample supplies both pointer and compatibility mouse events.
    pub(crate) fn process_pointer_motion(&mut self, doc_pt: (f32, f32)) -> bool {
        self.process_pointer_motion_with_hit(doc_pt, None)
    }

    /// Reuse an immediately preceding immutable hit sample; zero means no hit.
    pub(crate) fn process_pointer_motion_with_hit(
        &mut self, doc_pt: (f32, f32), sampled_hit: Option<u32>,
    ) -> bool {
        self.process_pointer_motion_sample(doc_pt, sampled_hit, false)
    }

    fn process_pointer_motion_sample(
        &mut self, doc_pt: (f32, f32), sampled_hit: Option<u32>, capture_prepared: bool,
    ) -> bool {
        use crate::dom::HtmlEventType;
        if self.open_picker != 0 || self.select_popup().is_some_and(|popup| popup.contains(doc_pt)) {
            let mut changed = self.process_mouse_event(HtmlEventType::MouseMove, doc_pt, 0);
            changed |= self.process_mouse_event(HtmlEventType::PointerMove, doc_pt, 0);
            return changed;
        }
        let event = self.mouse_motion_event(doc_pt);
        // The earlier BrowserView hit cannot survive author mutations from
        // notifying a capture change.
        let can_reuse_hit = self.pointer_snapshot.is_none_or(|snapshot| {
            snapshot.capture.current == 0 && snapshot.capture.pending == 0
        });
        let sampled_hit = sampled_hit.filter(|_| can_reuse_hit);
        let mut changed = !capture_prepared && self.process_pending_mouse_capture(&event);
        let (target, svg_path) = if let Some(target) = self.mouse_capture_target() {
            (target, None)
        } else {
            self.sample_pointer_event_target(doc_pt, 0, sampled_hit)
        };
        let path = self.input_propagation_path(target);
        changed |= self.dispatch_pointer_boundary(doc_pt, target, svg_path.as_deref());
        changed |= self.update_pointer_hover(target);
        let surviving_target = |doc: &Document| {
            if doc.is_connected(target) { target } else {
                path.iter().rev().find_map(|(id, _)| doc.is_connected(*id).then_some(*id)).unwrap_or(0)
            }
        };
        for event in [HtmlEventType::PointerMove, HtmlEventType::MouseMove] {
            let surviving = surviving_target(self);
            let svg_path = svg_path.as_deref().filter(|_| surviving == target);
            changed |= self.process_mouse_event_with_result(
                event, doc_pt, 0, false, false, false, false, MouseEventTarget::SampledMotion(surviving), None, svg_path,
            );
        }
        changed
    }

    fn update_pointer_hover(&mut self, target: u32) -> bool {
        if self.hovered_box == target { return false; }
        if !self.hover_changed { self.prev_hovered_box = self.hovered_box; }
        self.hovered_box = target;
        self.hover_changed = true;
        true
    }

    pub(crate) fn track_pointer_hover(&mut self, doc_pt: (f32, f32)) -> bool {
        let hit = self.pointer_hit_with_instance(doc_pt, 0);
        let target = self.normalize_pointer_target(hit.as_ref().map_or(0, |hit| hit.target));
        let hover = hit.filter(|hit| hit.target == target).and_then(|hit| hit.svg_use)
            .and_then(|hit| self.resolve_svg_use_event_path(&hit));
        let old_leaf = self.svg_use_hover_path().last().map(|leaf| leaf.id);
        let new_leaf = hover.as_deref().and_then(<[_]>::last).map(|leaf| leaf.id);
        let instance_changed = old_leaf != new_leaf && self.stylesheet.has_hover_selectors();
        self.set_svg_use_hover_path(hover);
        let changed = self.update_pointer_hover(target);
        if instance_changed && !self.hover_changed {
            self.prev_hovered_box = self.hovered_box;
            self.hover_changed = true;
        }
        changed || instance_changed
    }

    fn process_mouse_event_at_target(
        &mut self,
        etype: crate::dom::HtmlEventType,
        doc_pt: (f32, f32),
        button: u8,
        ctrl: bool,
        shift: bool,
        alt: bool,
        meta: bool,
        target: Option<u32>,
    ) -> bool {
        self.process_mouse_event_with_result(etype, doc_pt, button, ctrl, shift, alt, meta,
            target.map_or(MouseEventTarget::Sample, MouseEventTarget::Hit), None, None)
    }

    /// Dispatch the pointer half first when a mouse release can affect capture.
    /// Replay completes the compatibility half after the native pointerup listener.
    pub(crate) fn begin_captured_pointer_up(
        &mut self, point: (f32, f32), button: u8, ctrl: bool, shift: bool, alt: bool, meta: bool,
    ) -> Option<bool> {
        let snapshot = self.pointer_snapshot.as_mut()?;
        if snapshot.capture.current == 0 && snapshot.capture.pending == 0 {
            return None;
        }
        snapshot.captured_up_pending = true;
        let mut changed = self.process_mouse_event_with_modifiers(
            crate::dom::HtmlEventType::PointerUp, point, button, ctrl, shift, alt, meta);
        if self.pointer_snapshot.is_some_and(|snapshot|
            snapshot.captured_up_pending && !self.is_connected(snapshot.target))
        {
            // A pointerup with no connected target cannot reach the Replay
            // window observer. Finish the paired release at this entry point.
            changed |= self.complete_captured_pointer_up(ctrl, shift, alt, meta);
        }
        Some(changed)
    }

    pub(crate) fn complete_captured_pointer_up(
        &mut self, ctrl: bool, shift: bool, alt: bool, meta: bool,
    ) -> bool {
        use crate::dom::{HtmlEvent, HtmlEventType};
        let Some(snapshot) = self.pointer_snapshot.filter(|snapshot| snapshot.captured_up_pending) else {
            return false;
        };
        self.pointer_snapshot.as_mut().unwrap().captured_up_pending = false;
        let override_target = (snapshot.capture.current != 0 && self.is_connected(snapshot.target))
            .then_some(snapshot.target);
        let mut changed = false;
        if self.pointer_buttons == 0 {
            let mut event = HtmlEvent::new(HtmlEventType::PointerUp);
            event.target = snapshot.target;
            event.doc_pos = snapshot.doc_pos;
            event.client_pos = snapshot.client_pos;
            event.button = snapshot.button;
            event.ctrl_key = ctrl;
            event.shift_key = shift;
            event.alt_key = alt;
            event.meta_key = meta;
            changed |= self.finish_mouse_capture(&event);
        }
        changed | self.process_mouse_event_with_result(
            HtmlEventType::MouseUp, snapshot.doc_pos, snapshot.button, ctrl, shift, alt, meta,
            override_target.map_or(MouseEventTarget::Sample, MouseEventTarget::CapturedRelease), None, None,
        )
    }

    pub(crate) fn process_context_menu(
        &mut self, doc_pt: (f32, f32), ctrl: bool, shift: bool, alt: bool, meta: bool,
    ) -> (bool, crate::dom::HtmlEvent) {
        let mut event = crate::dom::HtmlEvent::new(crate::dom::HtmlEventType::ContextMenu);
        let changed = self.process_mouse_event_with_result(
            crate::dom::HtmlEventType::ContextMenu, doc_pt, 2, ctrl, shift, alt, meta,
            MouseEventTarget::Sample, Some(&mut event), None,
        );
        (changed, event)
    }

    fn process_mouse_event_with_result(
        &mut self,
        etype: crate::dom::HtmlEventType,
        doc_pt: (f32, f32),
        button: u8,
        ctrl: bool,
        shift: bool,
        _alt: bool,
        meta: bool,
        target: MouseEventTarget,
        result: Option<&mut crate::dom::HtmlEvent>,
        sampled_svg_path: Option<&[crate::svg::instance::SvgUseEventHandle]>,
    ) -> bool {
        // Ctrl on the platforms that use it, ⌘ on the one that does not — the
        // same pair every other modified gesture answers to.
        let unselect_request = ctrl || meta;
        use crate::dom::{HtmlEvent, HtmlEventType};
        let button_mask = match button {
            0 => 1,
            1 => 4,
            2 => 2,
            3 => 8,
            4 => 16,
            _ => 0,
        };
        match etype {
            HtmlEventType::MouseDown | HtmlEventType::PointerDown => self.pointer_buttons |= button_mask,
            HtmlEventType::MouseUp | HtmlEventType::PointerUp => self.pointer_buttons &= !button_mask,
            HtmlEventType::PointerCancel => self.pointer_buttons = 0,
            _ => {}
        }
        // Cancellation bypasses popup/default-click routing and retains the
        // last event's target/coordinates instead of hit-testing a new point.
        if etype == HtmlEventType::PointerCancel {
            let snapshot = self.pointer_snapshot;
            if let Some(snapshot) = snapshot.filter(|snapshot|
                snapshot.capture.current != 0 || snapshot.capture.pending != 0
            ) {
                let mut event = HtmlEvent::new(etype);
                event.doc_pos = snapshot.doc_pos;
                event.client_pos = snapshot.client_pos;
                event.button = snapshot.button;
                let mut changed = self.process_pending_mouse_capture(&event);
                event.target = self.mouse_capture_target().unwrap_or(snapshot.target);
                changed |= self.svg_trigger_event(event.target, etype.as_str());
                let (handled, event) = self.dispatch_input_event(event);
                changed |= handled | self.finish_mouse_capture(&event);
                changed |= self.cancel_pointer_input();
                return changed;
            }
            let target = snapshot.map_or(0, |snapshot| snapshot.target);
            let mut event = HtmlEvent::new(etype);
            event.target = target;
            if let Some(snapshot) = snapshot {
                event.doc_pos = snapshot.doc_pos;
                event.client_pos = snapshot.client_pos;
                event.button = snapshot.button;
            }
            let mut changed = self.cancel_pointer_input();
            if target != 0 {
                changed |= self.svg_trigger_event(target, etype.as_str());
                changed |= self.dispatch_input_event(event).0;
            }
            return changed;
        }
        if matches!(etype, HtmlEventType::MouseDown | HtmlEventType::MouseUp) {
            self.pointer_activation_target = None;
        }
        if let Some(redraw) = self.select_popup_pointer(etype, doc_pt) {
            return redraw;
        }
        // UA picker surfaces own pointer input; page nodes beneath cannot steal focus.
        if self.open_picker != 0
            && matches!(
                etype,
                HtmlEventType::MouseDown | HtmlEventType::PointerDown | HtmlEventType::MouseMove
            )
        {
            return etype != HtmlEventType::MouseMove;
        }
        // client_pos = screen-space logical coordinates (doc coords minus scroll).
        let client_pos = (doc_pt.0 - self.scroll_x, doc_pt.1 - self.scroll_y);

        let mut evt = HtmlEvent::new(etype);
        evt.doc_pos = doc_pt;
        evt.client_pos = client_pos;
        evt.button = button;
        evt.ctrl_key = ctrl;
        evt.shift_key = shift;
        evt.alt_key = _alt;
        evt.meta_key = meta;
        let pointer_event = matches!(etype,
            HtmlEventType::PointerDown | HtmlEventType::PointerMove | HtmlEventType::PointerUp);
        let mouse_event = matches!(etype,
            HtmlEventType::MouseDown | HtmlEventType::MouseMove | HtmlEventType::MouseUp);
        let mut redraw = pointer_event && !matches!(target, MouseEventTarget::SampledMotion(_))
            && self.process_pending_mouse_capture(&evt);
        let captured_release = match target {
            MouseEventTarget::CapturedRelease(target) => Some(target),
            _ => None,
        };
        let capture_target = captured_release.or_else(|| {
            if pointer_event || mouse_event { self.mouse_capture_target() } else { None }
        });
        let (hit_node_id, svg_path) = if let Some(captured) = capture_target {
            (captured, None)
        } else if let MouseEventTarget::Hit(target) | MouseEventTarget::SampledMotion(target) = target {
            (self.pointer_event_target(doc_pt, target), None)
        } else {
            self.sample_pointer_event_target(doc_pt, button, None)
        };
        let svg_path = if capture_target.is_none() { svg_path.as_deref().or(sampled_svg_path) } else { None };
        evt.target = hit_node_id;
        if pointer_event || mouse_event {
            self.pointer_snapshot = Some(PointerSnapshot {
                target: hit_node_id,
                doc_pos: evt.doc_pos,
                client_pos: evt.client_pos,
                button,
                capture: self.pointer_snapshot.map_or_else(PointerCaptureTargets::default, |snapshot| snapshot.capture),
                captured_up_pending: self.pointer_snapshot.is_some_and(|snapshot| snapshot.captured_up_pending),
            });
        }
        match etype {
            HtmlEventType::MouseMove => {
                redraw |= self.dispatch_pointer_boundary(doc_pt, hit_node_id, svg_path);
                if hit_node_id != 0 && self.svg_trigger_event(hit_node_id, etype.as_str()) {
                    redraw = true;
                }
                // A held knob follows the pointer, wherever it has got to —
                // including outside the control, which is why this is keyed on
                // the element being HELD and not on what the move hit.
                if self.dragging_range != 0 {
                    let range_id = self.dragging_range;
                    if self.drag_range_to(range_id, doc_pt) {
                        redraw = true;
                    }
                }
                if self.hover_suppress_count > 0 {
                    self.hover_suppress_count -= 1;
                }
                redraw |= self.update_pointer_hover(hit_node_id);
                // Drag: if mouse button held and moved past threshold, fire DragStart/Drag.
                if self.drag_source != 0 {
                    let dx = doc_pt.0 - self.drag_start_doc_pt.0;
                    let dy = doc_pt.1 - self.drag_start_doc_pt.1;
                    if !self.drag_active && (dx * dx + dy * dy) > 25.0 {
                        // DragStart
                        self.drag_active = true;
                        let mut e = HtmlEvent::new(HtmlEventType::DragStart);
                        e.target = self.drag_source;
                        e.doc_pos = self.drag_start_doc_pt;
                        e.client_pos = (
                            self.drag_start_doc_pt.0 - self.scroll_x,
                            self.drag_start_doc_pt.1 - self.scroll_y,
                        );
                        if self.dispatch_input_event(e).0 {
                            redraw = true;
                        }
                    }
                    if self.drag_active {
                        let mut e = HtmlEvent::new(HtmlEventType::Drag);
                        e.target = self.drag_source;
                        e.doc_pos = doc_pt;
                        e.client_pos = client_pos;
                        if self.dispatch_input_event(e).0 {
                            redraw = true;
                        }
                    }
                }
            }
            HtmlEventType::MouseDown | HtmlEventType::PointerDown => {
                if hit_node_id != 0 && self.svg_trigger_event(hit_node_id, etype.as_str()) {
                    redraw = true;
                }
                if button == 0 {
                    redraw |= self.set_active_target(hit_node_id);
                }
                if etype == HtmlEventType::MouseDown && button == 0 {
                    self.keyboard_space_target = 0;
                    self.mousedown_target = hit_node_id;
                    self.set_svg_use_press_path(svg_path.map(<[_]>::to_vec));
                    // Arm drag state machine.
                    self.drag_source = hit_node_id;
                    self.drag_start_doc_pt = doc_pt;
                    self.drag_active = false;
                }
                // Focus change on click.
                // Only interactive (focusable) elements receive focus on click.
                // Clicking a non-focusable element blurs the current focus.
                if etype == HtmlEventType::MouseDown && button == 0 {
                    // Walk up from hit target to find the nearest focusable ancestor
                    let focus_target_id = if hit_node_id != 0 {
                        if let Some(hit) = self.get_node(hit_node_id) {
                            if is_focusable_node(hit) {
                                hit_node_id
                            } else {
                                find_form_parent_id(&self.root, hit_node_id)
                            }
                        } else {
                            0u32
                        }
                    } else {
                        0u32
                    };
                    let click_focusable = focus_target_id != 0
                        && !self.is_actually_disabled(focus_target_id)
                        && !self.is_inert(focus_target_id)
                        && self
                            .get_node(focus_target_id)
                            .map(|fp| is_focusable_node(fp))
                            .unwrap_or(false);
                    let new_focus = if click_focusable {
                        focus_target_id
                    } else {
                        self.active_modal_dialog().unwrap_or(0)
                    };
                    if self.set_focus_target(new_focus, false) {
                        redraw = true;
                    }
                }
                // **Grabbing a slider's knob.** A range is driven from the
                // PRESS, unlike every other control here, because its
                // interaction continues while the pointer moves — see
                // `Document::dragging_range`. The press itself already moves
                // the value: pressing anywhere on the track jumps the knob
                // there, which is what makes the first `input` fire before any
                // movement at all.
                let range_id = find_form_parent_id(&self.root, hit_node_id);
                if button == 0 && self.is_range_input(range_id) && !self.is_actually_disabled(range_id) {
                    self.range_drag_origin = self
                        .find_webcore(range_id)
                        .map(input_value)
                        .unwrap_or_default();
                    self.dragging_range = range_id;
                    if self.drag_range_to(range_id, doc_pt) {
                        redraw = true;
                    }
                }
            }
            HtmlEventType::MouseUp | HtmlEventType::PointerUp => {
                if hit_node_id != 0 && self.svg_trigger_event(hit_node_id, etype.as_str()) {
                    redraw = true;
                }
                // Letting go of a knob. FIRST, so the last position the
                // pointer reached is the value that gets committed — and
                // before any of the click routing below, which must not see a
                // range at all.
                if button == 0 && self.dragging_range != 0 {
                    let range_id = self.dragging_range;
                    if self.drag_range_to(range_id, doc_pt) {
                        redraw = true;
                    }
                    self.commit_range_drag();
                }
                if button == 0 {
                    redraw |= self.set_active_target(0);
                }
                if etype == HtmlEventType::MouseUp {
                    let pressed_svg_path = self.take_svg_use_press_path();
                    // DragEnd if drag was active; save flag before resetting.
                    let was_dragging = self.drag_active;
                    if was_dragging {
                        let mut e = HtmlEvent::new(HtmlEventType::DragEnd);
                        e.target = self.drag_source;
                        e.doc_pos = doc_pt;
                        e.client_pos = client_pos;
                        if self.dispatch_input_event(e).0 {
                            redraw = true;
                        }
                    }
                    self.drag_source = 0;
                    self.drag_active = false;

                    // ⛔ **An open popup takes the click FIRST.**
                    //
                    // It is drawn over the page and is not in the tree, so the
                    // hit test below finds whatever happens to be UNDER it —
                    // and finds nothing at all where no element lies, which is
                    // most of the page. Gating a popup's click on that dropped
                    // every pick that landed past the end of the content.
                    //
                    // Either outcome closes it: a swatch picks, anywhere else
                    // dismisses, and neither reaches the page beneath.
                    if self.open_picker != 0 {
                        if button != 0 {
                            return true;
                        }
                        let picker_id = self.open_picker;
                        if self.picker_kind(picker_id) == Some(PickerKind::Time)
                            || self
                                .time_picker_rect(picker_id)
                                .is_some_and(|(x, y, w, h)| {
                                    doc_pt.0 >= x
                                        && doc_pt.0 < x + w
                                        && doc_pt.1 >= y
                                        && doc_pt.1 < y + h
                                })
                        {
                            if let Some((x, y, _, _)) = self.time_picker_rect(picker_id) {
                                let action = crate::widgets::TimePicker::action_at((
                                    doc_pt.0 - x,
                                    doc_pt.1 - y,
                                ));
                                match action {
                                    Some(crate::widgets::TimeAction::Adjust(column, delta)) => {
                                        if let Some(draft) = self.picker_time.as_mut() {
                                            draft.adjust(column, delta);
                                        }
                                        return true;
                                    }
                                    Some(crate::widgets::TimeAction::Select(column)) => {
                                        if let Some(draft) = self.picker_time.as_mut() {
                                            draft.select(column);
                                        }
                                        return true;
                                    }
                                    Some(crate::widgets::TimeAction::Commit) => {
                                        if let Some(value) = self.time_picker_value(picker_id) {
                                            if !self.picker_value_allowed(picker_id, &value) {
                                                return true;
                                            }
                                            self.commit_picker_value(picker_id, &value);
                                        }
                                    }
                                    Some(crate::widgets::TimeAction::Clear) => {
                                        self.commit_picker_value(picker_id, "");
                                    }
                                    None if doc_pt.0 >= x
                                        && doc_pt.0 < x + crate::widgets::Calendar::width()
                                        && doc_pt.1 >= y
                                        && doc_pt.1 < y + crate::widgets::TimePicker::HEIGHT =>
                                    {
                                        return true;
                                    }
                                    None => {}
                                }
                            }
                            self.open_picker = 0;
                            self.picker_time = None;
                            self.mousedown_target = 0;
                            return true;
                        }
                        if self.navigate_picker(picker_id, doc_pt) {
                            self.mousedown_target = 0;
                            return true;
                        }
                        if self.picker_clear_hit(picker_id, doc_pt) {
                            self.commit_picker_value(picker_id, "");
                            self.open_picker = 0;
                            self.mousedown_target = 0;
                            return true;
                        }
                        // What a pick MEANS depends on the control: a swatch is
                        // a colour, a cell is a date. Both write a value in the
                        // format that control's spec requires, and both close.
                        let picked = match self.picker_kind(picker_id) {
                            Some(PickerKind::Calendar) => self
                                .calendar_hit(picker_id, doc_pt)
                                .and_then(|(y, m, d)| self.calendar_value(picker_id, y, m, d)),
                            Some(PickerKind::Month) => self.month_hit(picker_id, doc_pt),
                            _ => self
                                .picker_hit(picker_id, doc_pt)
                                .map(crate::widgets::to_simple_colour),
                        };
                        if let Some(value) = picked {
                            if !self.picker_value_allowed(picker_id, &value) {
                                self.mousedown_target = 0;
                                return true;
                            }
                            self.commit_picker_value(picker_id, &value);
                        }
                        self.open_picker = 0;
                        self.mousedown_target = 0;
                        return true;
                    }
                    // Descendant boundaries within one control/link do not
                    // cancel a click. Resolve its current common ancestor;
                    // MouseUp itself retains the independently sampled target.
                    let click_target = captured_release.or_else(||
                        self.common_pointer_click_target(self.mousedown_target, hit_node_id));
                    //
                    // ⚠ An OPEN DROPDOWN relaxes the first half, for the reason
                    // the picker above is handled before this gate at all: the
                    // list is drawn over the page and is not in the tree, so a
                    // row that happens to hang past the end of the content had
                    // nothing under it, `hit_node_id` was 0, and the pick was
                    // dropped. It worked only where an element lay beneath.
                    //
                    // The branch it guards reads the click's Y against the
                    // select's own geometry and never consults `hit_node_id`,
                    // so letting it through costs nothing when the list is up.
                    if (click_target.is_some() || self.open_select != 0)
                        && !was_dragging
                        && !self.is_actually_disabled(find_form_parent_id(&self.root, click_target.unwrap_or(hit_node_id)))
                    {
                        let hit_node_id = click_target.unwrap_or(hit_node_id);
                        let mut click = HtmlEvent::new(HtmlEventType::Click);
                        click.target = hit_node_id;
                        click.doc_pos = doc_pt;
                        click.client_pos = client_pos;
                        click.button = button;
                        let click_svg_path = if hit_node_id == evt.target && self.mousedown_target == hit_node_id {
                            pressed_svg_path.as_deref().zip(svg_path).and_then(|(pressed, released)| {
                                let end = pressed.iter().zip(released).take_while(|(a, b)| a.id == b.id)
                                    .enumerate().filter_map(|(index, (a, _))| a.corresponding.is_some().then_some(index)).last()?;
                                Some(&released[..=end])
                            })
                        } else {
                            None
                        };
                        let (click_handled, click) =
                            self.dispatch_input_event_with_svg_use(click, click_svg_path, None);
                        if click_handled {
                            redraw = true;
                        }
                        let click_default_allowed = !click.default_prevented
                            && (self.open_select != 0
                                || (self.get_node(hit_node_id).is_some()
                                    && !self.is_inert(hit_node_id)));
                        if button == 0 && click_default_allowed && hit_node_id != 0
                            && self.get_node(hit_node_id).is_some() && !self.is_inert(hit_node_id)
                        {
                            self.pointer_activation_target = Some(hit_node_id);
                        }

                        // Form element interactions
                        // The second half of the popup rule: an OPEN DROPDOWN
                        // is handled in here, and this gate excluded it for the
                        // same reason the outer one did — a row with no element
                        // beneath it has `hit_node_id == 0`. The form-click call
                        // still needs a real node and keeps its own check.
                        if (hit_node_id != 0 || self.open_select != 0)
                            && button == 0
                            && click_default_allowed
                        {
                            if hit_node_id != 0 && self.activate_control_click(hit_node_id) {
                                redraw = true;
                            }
                            if hit_node_id != 0 && button == 0 && self.is_media_element(hit_node_id)
                            {
                                if let Some(muted) = self.media_mute_for_point(hit_node_id, doc_pt)
                                {
                                    if self.media_set_muted(hit_node_id, muted) {
                                        redraw = true;
                                    }
                                } else if let Some(time) =
                                    self.media_seek_time_for_point(hit_node_id, doc_pt)
                                {
                                    if self.media_set_current_time(hit_node_id, time) {
                                        redraw = true;
                                    }
                                } else if self.media_toggle_playback(hit_node_id) {
                                    redraw = true;
                                }
                            }
                            {
                                // Check if clicking a select to open it
                                let effective_id = find_form_parent_id(&self.root, hit_node_id);
                                let is_select = self
                                    .get_node(effective_id)
                                    .map(|n| n.tag == "select")
                                    .unwrap_or(false);
                                // ⛔ A LIST BOX HAS NO POPUP. Its rows are drawn
                                // inside the control, so a click picks one
                                // directly — routing it through `open_select`
                                // opened a phantom list over the page and
                                // selected nothing, ever.
                                let list_box = is_select
                                    && self
                                        .get_node(effective_id)
                                        .map(crate::html::forms::is_list_box)
                                        .unwrap_or(false);
                                if list_box {
                                    // ⛔ NO click event here. Every element gets
                                    // one from `fire_element_click` above —
                                    // `handle_form_click` returns `None` for a
                                    // `<select>`, so the generic path already
                                    // covered it. Firing a second would report
                                    // two clicks for one press.
                                    if self.click_list_box_row(
                                        effective_id,
                                        doc_pt.1,
                                        unselect_request,
                                        shift,
                                    ) {
                                        // Selectedness is a SELECTOR
                                        // (`option:checked`), so the cascade has
                                        // to be told, exactly as ticking a
                                        // checkbox does.
                                        redraw = true;
                                    }
                                } else if is_select {
                                    self.open_select = effective_id;
                                    self.dropdown_scroll = 0.0;
                                    self.dropdown_hover_idx = -1;
                                    self.reveal_select_popup_selection();
                                    redraw = true;
                                } else if self.is_range_input(effective_id) {
                                    // ⛔ NOTHING on release. A range is the one
                                    // control driven from the press, because a
                                    // drag is a press, a path and a release —
                                    // handling it here as well would move the
                                    // knob a second time to wherever the
                                    // pointer happened to end.
                                } else if let Some(rect) = self
                                    .find_webcore(effective_id)
                                    .filter(|node| {
                                        node.tag == "input"
                                            && node.attributes.get("type").map(String::as_str)
                                                == Some("number")
                                    })
                                    .map(|node| node.layout.content_rect)
                                {
                                    let well = crate::widgets::Stepper::well_width(rect.h);
                                    // The painted well follows ancestor scrolling and transforms.
                                    let local_point = self
                                        .client_rect_transform(effective_id)
                                        .and_then(|transform| transform.checked_invert())
                                        .map(|inverse| {
                                            let mut point = tiny_skia::Point::from_xy(
                                                client_pos.0,
                                                client_pos.1,
                                            );
                                            inverse.map_point(&mut point);
                                            point
                                        });
                                    if let Some(point) = local_point
                                        && point.x >= rect.x + rect.w - well
                                        && point.x < rect.x + rect.w
                                        && point.y >= rect.y
                                        && point.y < rect.y + rect.h
                                        && self.step_number_input(
                                            effective_id,
                                            point.y < rect.y + rect.h / 2.0,
                                        )
                                    {
                                        redraw = true;
                                    }
                                } else if self.picker_kind(effective_id).is_some() {
                                    // Activating the control opens its picker —
                                    // HTML leaves each picker's FORM to the
                                    // user agent and says only that one is
                                    // offered.
                                    self.open_picker = effective_id;
                                    self.picker_calendar = None;
                                    self.picker_time = self
                                        .get_node(effective_id)
                                        .filter(|node| {
                                            node.attributes.get("type").is_some_and(|kind| {
                                                matches!(
                                                    crate::html::forms::normalized_input_type(kind),
                                                    "time" | "datetime-local"
                                                )
                                            })
                                        })
                                        .map(|node| {
                                            let value = input_value(node);
                                            crate::widgets::TimePicker::new(
                                                value
                                                    .split_once('T')
                                                    .map_or(value.as_str(), |(_, time)| time),
                                            )
                                        });
                                    redraw = true;
                                }
                            }
                        }

                        // DblClick: same target within 400 ms.
                        let click_identity = click_svg_path.and_then(|path| path.last())
                            .map_or(hit_node_id, |leaf| leaf.id);
                        if self.get_node(hit_node_id).is_none() {
                            self.last_click_target = 0;
                            self.last_click_time = None;
                        } else {
                        let now = std::time::Instant::now();
                        let is_dbl = self.last_click_target == click_identity
                            && self
                                .last_click_time
                                .map(|t| t.elapsed().as_millis() < 400)
                                .unwrap_or(false);
                        if is_dbl {
                            let mut dbl = HtmlEvent::new(HtmlEventType::DblClick);
                            dbl.target = hit_node_id;
                            dbl.doc_pos = doc_pt;
                            dbl.client_pos = client_pos;
                            dbl.button = button;
                            if self.dispatch_input_event_with_svg_use(dbl, click_svg_path, None).0 {
                                redraw = true;
                            }
                            // Reset so triple-click doesn't re-trigger.
                            self.last_click_target = 0;
                            self.last_click_time = None;
                        } else {
                            self.last_click_target = click_identity;
                            self.last_click_time = Some(now);
                        }
                        }
                    }
                    self.mousedown_target = 0;
                    if self.pointer_activation_target.is_some_and(|id|
                        self.get_node(id).is_none() || self.is_inert(id))
                    {
                        self.pointer_activation_target = None;
                    }
                    // Track visited links + fire on_navigate callback.
                    if button == 0
                        && self.pointer_activation_target.is_some()
                        && !was_dragging
                        && !self.editor.has_selection()
                    {
                        if let Some(href) = crate::layout::hit_test::link_for_pointer_target(
                            &self.root, self.pointer_activation_target.unwrap()) {
                            self.visited_urls.insert(href.clone());
                            if let Some(ref mut cb) = self.on_navigate {
                                cb(&href);
                            }
                        }
                    }
                }
            }
            _ => {}
        }

        let (handled, evt) = self.dispatch_input_event_with_svg_use(evt, svg_path, None);
        if handled {
            redraw = true;
        }

        // Only perform editor/default behavior if not prevented by handlers.
        if !evt.default_prevented && !self.is_inert(hit_node_id) {
            if self.editor.handle_mouse_event_scrolled_with_modifiers(
                &self.root,
                etype,
                doc_pt,
                (self.scroll_x, self.scroll_y),
                button,
                shift,
            ) {
                redraw = true;
            }
        }

        if etype == HtmlEventType::PointerUp && self.pointer_buttons == 0
            && !self.pointer_snapshot.is_some_and(|snapshot| snapshot.captured_up_pending)
        {
            redraw |= self.finish_mouse_capture(&evt);
        }
        if let Some(result) = result { *result = evt; }
        redraw
    }

    fn finish_mouse_capture(&mut self, event: &HtmlEvent) -> bool {
        let Some(snapshot) = self.pointer_snapshot.as_mut() else { return false };
        if snapshot.capture.pending == 0 && snapshot.capture.current == 0 {
            return false;
        }
        snapshot.capture.pending = 0;
        let mut changed = self.process_pending_mouse_capture(event);
        let point = event.doc_pos;
        let (target, svg_path) = self.sample_pointer_event_target(point, event.button, None);
        changed |= self.dispatch_pointer_boundary(point, target, svg_path.as_deref());
        changed | self.update_pointer_hover(target)
    }

    /// Dispatch `MouseOver` on the new hover target and `MouseOut` on the previous one.
    /// Called from the renderer on every `CursorMoved` event.
    /// Returns `true` if listeners were fired (caller should redraw).
    pub fn dispatch_over_out(&mut self, doc_pt: (f32, f32)) -> bool {
        let (new_id, svg_path) = self.sample_pointer_event_target(doc_pt, 0, None);
        self.dispatch_pointer_boundary(doc_pt, new_id, svg_path.as_deref())
    }

    pub(crate) fn leave_pointer(&mut self) -> bool {
        let changed = self.hovered_box != 0;
        let redraw = self.dispatch_pointer_boundary((-1.0, -1.0), 0, None);
        if changed {
            if !self.hover_changed {
                self.prev_hovered_box = self.hovered_box;
            }
            self.hovered_box = 0;
            self.hover_changed = true;
        }
        redraw || changed
    }

    fn dispatch_pointer_boundary(
        &mut self,
        doc_pt: (f32, f32),
        new_id: u32,
        new_svg_path: Option<&[crate::svg::instance::SvgUseEventHandle]>,
    ) -> bool {
        use crate::dom::{HtmlEvent, HtmlEventType};
        let client_pos = (doc_pt.0 - self.scroll_x, doc_pt.1 - self.scroll_y);
        let old_id = self.hovered_box;
        let stored_svg_path = self.take_svg_use_hover_path();
        let old_svg_path = stored_svg_path.as_deref().filter(|path| {
            path.last().is_some_and(|leaf| leaf.outer_host == old_id)
        });
        let leaf_id = |path: Option<&[crate::svg::instance::SvgUseEventHandle]>| {
            path.and_then(|path| path.last().map(|leaf| leaf.id))
        };
        if new_id == old_id && leaf_id(new_svg_path) == leaf_id(old_svg_path) {
            self.set_svg_use_hover_path(stored_svg_path);
            return false;
        }
        self.set_svg_use_hover_path(new_svg_path.map(<[_]>::to_vec));

        // Snapshot both paths before listeners can mutate the tree. Only the
        // differing suffixes cross a boundary; shared ancestors stay hovered.
        let path = |target| {
            if target == 0 {
                return Vec::new();
            }
            self.input_propagation_path(target)
                .into_iter()
                .filter_map(|(id, _)| {
                    self.get_node(id)
                        .filter(|node| node.is_element())
                        .map(|_| id)
                })
                .collect::<Vec<_>>()
        };
        let mut old_path = path(old_id);
        let mut new_path = path(new_id);
        for (path, instances) in [(&mut old_path, old_svg_path), (&mut new_path, new_svg_path)] {
            if let Some(instances) = instances {
                path.extend(instances.iter().filter(|entry| entry.corresponding.is_some()).map(|entry| entry.id));
            }
        }
        let shared = old_path
            .iter()
            .zip(&new_path)
            .take_while(|(old, new)| old == new)
            .count();
        let leaving = &old_path[shared..];
        let entering = &new_path[shared..];

        let mut redraw = leaf_id(new_svg_path) != leaf_id(old_svg_path)
            && self.stylesheet.has_hover_selectors();
        macro_rules! ev {
            ($t:expr_2021, $tgt:expr_2021, $rel:expr_2021, $path:expr_2021, $related:expr_2021) => {{
                let mut e = HtmlEvent::new($t);
                let svg_target = $path.and_then(|path| {
                    path.iter().position(|entry| entry.id == $tgt).map(|end| &path[..=end])
                });
                e.target = svg_target.map_or($tgt, |path| path[0].outer_host);
                e.related_target = $rel;
                e.doc_pos = doc_pt;
                e.client_pos = client_pos;
                // Event type controls bubbling; capture still uses the common
                // propagation helper for each ancestor-targeted enter/leave.
                self.dispatch_input_event_with_svg_use(e, svg_target, $related).0
            }};
        }
        // Pointer Events §"Mapping for devices that support hover": the whole
        // pointer boundary sequence (out, leave*, over, enter*) precedes the
        // compatibility mouse boundary sequence, as in Blink's two dispatchers.
        for [out, leave, over, enter] in [
            [HtmlEventType::PointerOut, HtmlEventType::PointerLeave,
                HtmlEventType::PointerOver, HtmlEventType::PointerEnter],
            [HtmlEventType::MouseOut, HtmlEventType::MouseLeave,
                HtmlEventType::MouseOver, HtmlEventType::MouseEnter],
        ] {
            if old_id != 0 {
                redraw |= ev!(out, leaf_id(old_svg_path).unwrap_or(old_id), new_id, old_svg_path, new_svg_path);
            }
            for &id in leaving.iter().rev() {
                redraw |= ev!(leave, id, new_id, old_svg_path, new_svg_path);
            }
            if new_id != 0 {
                redraw |= ev!(over, leaf_id(new_svg_path).unwrap_or(new_id), old_id, new_svg_path, old_svg_path);
            }
            for &id in entering {
                redraw |= ev!(enter, id, old_id, new_svg_path, old_svg_path);
            }
        }

        // Also dispatch through NodeId-based event system
        if old_id != 0 {
            if self.svg_trigger_event(old_id, "mouseout") {
                redraw = true;
            }
            if self.svg_trigger_event(old_id, "pointerout") {
                redraw = true;
            }
        }
        for &id in leaving.iter().rev() {
            redraw |= self.svg_trigger_event(id, "mouseleave");
            redraw |= self.svg_trigger_event(id, "pointerleave");
        }
        if new_id != 0 {
            if self.svg_trigger_event(new_id, "mouseover") {
                redraw = true;
            }
            if self.svg_trigger_event(new_id, "pointerover") {
                redraw = true;
            }
        }
        for &id in entering {
            redraw |= self.svg_trigger_event(id, "mouseenter");
            redraw |= self.svg_trigger_event(id, "pointerenter");
        }
        redraw
    }
}

impl Document {
    pub(crate) fn sample_touch_start_target(&mut self, client: (f32, f32)) -> Option<u32> {
        let (width, height) = self.viewport();
        if !(0.0..=width).contains(&client.0) || !(0.0..=height).contains(&client.1) {
            return None;
        }
        let point = (client.0 + self.scroll_x, client.1 + self.scroll_y);
        let (target, _) = self.sample_pointer_event_target(point, 0, None);
        self.is_element(target).then_some(target)
    }

    fn sample_pointer_event_target(
        &mut self,
        point: (f32, f32),
        button: u8,
        sampled_hit: Option<u32>,
    ) -> (u32, Option<Vec<crate::svg::instance::SvgUseEventHandle>>) {
        if let Some(id) = sampled_hit.filter(|&id| self.tag_name(id) != Some("use")) {
            return (self.pointer_event_target(point, id), None);
        }
        let hit = self.pointer_hit_with_instance(point, button);
        let id = sampled_hit.or_else(|| hit.as_ref().map(|hit| hit.target)).unwrap_or(0);
        let target = self.pointer_event_target(point, id);
        let path = hit.filter(|hit| hit.target == target).and_then(|hit| hit.svg_use)
            .and_then(|hit| self.resolve_svg_use_event_path(&hit));
        (target, path)
    }

    fn common_pointer_click_target(&self, pressed: u32, released: u32) -> Option<u32> {
        if pressed == 0 || released == 0 { return None; }
        // get_node authenticates membership in the live tree, including shadow
        // nodes and embedders without an arena. Detached pending nodes cannot
        // produce a click merely because their old ancestor still survives.
        if pressed == released { return self.get_node(released).map(|_| released); }
        self.get_node(pressed)?;
        self.get_node(released)?;
        let press_path = self.input_propagation_path(pressed);
        let release_path = self.input_propagation_path(released);
        press_path.iter().zip(&release_path)
            .take_while(|(a, b)| a.0 == b.0)
            .filter_map(|(entry, _)| self.get_node(entry.0)
                .filter(|node| node.is_element()).map(|node| node.node_id))
            .last()
    }

    fn pointer_event_target(&self, point: (f32, f32), hit: u32) -> u32 {
        let target = self.normalize_pointer_target(hit);
        // Preserve the required root target during rendering suppression,
        // including when an open modal would make that root inert.
        if self.is_inert(target) && self.render_suppressed_pointer_target() != Some(target) {
            self.backdrop_hit_target(point).unwrap_or(0)
        } else {
            target
        }
    }

    fn normalize_pointer_target(&self, target_id: u32) -> u32 {
        if self.get_node(target_id).is_some_and(WebCore::is_element) {
            return target_id;
        }
        normalize_pointer_target(&self.root, target_id)
    }
}

fn normalize_pointer_target(root: &WebCore, target_id: u32) -> u32 {
    if target_id == 0 {
        return 0;
    }

    fn walk(node: &WebCore, target_id: u32, nearest_element: u32) -> Option<u32> {
        let current_element = if node.is_element() && node.node_id != 0 {
            node.node_id
        } else {
            nearest_element
        };
        if node.node_id == target_id {
            return Some(if current_element != 0 {
                current_element
            } else {
                target_id
            });
        }
        for child in &node.children {
            if let Some(found) = walk(child, target_id, current_element) {
                return Some(found);
            }
        }
        None
    }

    walk(root, target_id, 0).unwrap_or(target_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexed_input_paths_match_traversal_across_layouts_and_stale_indexes() {
        for display in ["block", "flex", "grid", "table"] {
            let mut doc = crate::parse_html(&format!(
                "<style>section{{display:{display}}}</style><body><section id=outer><div id=first><button id=target>Click</button></div><div id=second></div></section></body>"));
            crate::layout::LayoutEngine::new().layout(&mut doc, 640.0);
            let target = doc.get_element_by_id("target").unwrap();
            let expected = || crate::dom::events::EventTargetMap::propagation_path(&doc.root, target);
            assert_eq!(doc.input_propagation_path(target), expected(), "{display}");
            assert_eq!(doc.normalize_pointer_target(target), target);

            let second = doc.get_element_by_id("second").unwrap();
            let old_index = doc.node_index.clone();
            doc.append_child(second, target);
            doc.node_index = old_index;
            assert_eq!(doc.input_propagation_path(target),
                crate::dom::events::EventTargetMap::propagation_path(&doc.root, target),
                "stale/{display}");
            doc.node_index.clear();
            assert_eq!(doc.input_propagation_path(target),
                crate::dom::events::EventTargetMap::propagation_path(&doc.root, target),
                "unindexed/{display}");
            assert_eq!(doc.input_propagation_path(u32::MAX - 10), Vec::new());
        }
    }

    #[test]
    fn indexed_input_paths_preserve_shadow_retargeting_and_text_owners() {
        let mut doc = crate::parse_html("<body><div id=host></div><button id=light>Click</button></body>");
        let host = doc.get_element_by_id("host").unwrap();
        doc.attach_shadow(host, ShadowMode::Open).unwrap();
        assert!(doc.set_shadow_inner_html(host, "<button>Shadow</button>"));
        doc.rebuild_node_index();
        let shadow = doc.get_node(host).unwrap().shadow_root.as_ref().unwrap().children[0].node_id;
        let path = doc.input_propagation_path(shadow);
        assert_eq!(path, crate::dom::events::EventTargetMap::propagation_path(&doc.root, shadow));
        assert_eq!(path.last().unwrap().1, host);
        let light = doc.get_element_by_id("light").unwrap();
        let text = doc.get_node(light).unwrap().children[0].node_id;
        assert_eq!(doc.normalize_pointer_target(text), light);
    }

    #[test]
    fn number_spinner_hit_region_tracks_nested_and_viewport_scroll() {
        for scrolled in [false, true] {
            let mut doc = crate::parse_html(
                r#"<style>
                html, body { margin: 0; min-height: 700px }
                #outer { width: 280px; height: 260px; overflow: scroll }
                #inner { width: 240px; height: 200px; overflow: scroll; margin-top: 40px; margin-left: 30px }
                #space { height: 100px }
                #n { width: 120px; height: 32px; margin-left: 60px; padding: 4px }
                #tail { width: 500px; height: 500px }
                </style><div id=outer><div id=inner><div id=space></div>
                <input id=n type=number value=3><div id=tail></div></div></div>"#,
            );
            crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
            let id = doc.get_element_by_id("n").unwrap();
            let rect = doc.get_node(id).unwrap().layout.content_rect;
            let (sx, sy) = if scrolled {
                for (name, left, top) in [("outer", 10.0, 20.0), ("inner", 15.0, 50.0)] {
                    let scroller = doc.get_element_by_id(name).unwrap();
                    let node = doc.find_webcore_mut(scroller).unwrap();
                    node.layout.scroll_left = left;
                    node.layout.scroll_top = top;
                }
                doc.scroll_x = 11.0;
                doc.scroll_y = 17.0;
                (25.0, 70.0)
            } else {
                (0.0, 0.0)
            };
            let well = crate::widgets::Stepper::well_width(rect.h);
            for (x, fraction, expected) in [
                (rect.right() - well / 2.0, 0.25, "4"),
                (rect.right() - well / 2.0, 0.75, "3"),
                (rect.x + 8.0, 0.25, "3"),
            ] {
                let point = (x - sx, rect.y + rect.h * fraction - sy);
                assert_eq!(
                    doc.pointer_hit(point, 0),
                    Some(id),
                    "scrolled={scrolled} fraction={fraction} point={point:?} content={rect:?}"
                );
                doc.process_mouse_event(HtmlEventType::MouseDown, point, 0);
                doc.process_mouse_event(HtmlEventType::MouseUp, point, 0);
                assert_eq!(doc.value(id), expected, "scrolled={scrolled}");
            }
        }
    }

    #[test]
    fn number_spinner_hit_region_tracks_transforms_and_fixed_position() {
        for fixed in [false, true] {
            let position = if fixed {
                "position:fixed;left:20px;top:40px;transform:translate(50px,30px)"
            } else {
                ""
            };
            let wrapper_transform = if fixed {
                "none"
            } else {
                "translate(50px,30px)"
            };
            let mut doc = crate::parse_html(&format!(
                r#"<style>html, body {{ margin:0;min-height:700px }} #wrapper {{ transform:{wrapper_transform} }}
                #n {{ width:120px;height:32px;padding:4px;{position} }}
                </style><div id=wrapper><input id=n type=number value=3></div>"#,
            ));
            crate::layout::LayoutEngine::new().layout(&mut doc, 400.0);
            doc.scroll_x = 7.0;
            doc.scroll_y = 19.0;
            let id = doc.get_element_by_id("n").unwrap();
            let rect = doc.get_node(id).unwrap().layout.content_rect;
            let well = crate::widgets::Stepper::well_width(rect.h);
            for (fraction, expected) in [(0.25, "4"), (0.75, "3")] {
                // Viewport-fixed boxes need viewport-to-document scroll added;
                // the ordinary box already has document-space coordinates.
                let scroll = if fixed {
                    (doc.scroll_x, doc.scroll_y)
                } else {
                    (0.0, 0.0)
                };
                let point = (
                    rect.right() - well / 2.0 + 50.0 + scroll.0,
                    rect.y + rect.h * fraction + 30.0 + scroll.1,
                );
                assert_eq!(
                    doc.pointer_hit(point, 0),
                    Some(id),
                    "fixed={fixed} fraction={fraction} point={point:?} content={rect:?}"
                );
                doc.process_mouse_event(HtmlEventType::MouseDown, point, 0);
                doc.process_mouse_event(HtmlEventType::MouseUp, point, 0);
                assert_eq!(doc.value(id), expected, "fixed={fixed}");
            }
        }
    }
}
