//! The Fullscreen API (WHATWG Fullscreen §4) on the document's top layer.
//!
//! An element made fullscreen joins the top layer as
//! [`TopLayerKind::Fullscreen`](crate::types::TopLayerKind), matches
//! `:fullscreen`, and is laid out by the UA sheet's `:fullscreen` rules over
//! the viewport with a black `::backdrop` below it. The engine has no
//! platform window to resize, so "fullscreen" is the page's viewport.
//!
//! Differences from the spec, recorded rather than hidden: there is no
//! transient-activation requirement (Chrome rejects `requestFullscreen()`
//! without a user gesture; there is no activation tracking here), and
//! `fullscreenchange` is dispatched synchronously at the element instead of
//! from the next animation frame's "run the fullscreen steps".

use crate::types::{Document, TopLayerKind};

impl Document {
    /// `document.fullscreenElement`: the topmost fullscreen element.
    pub fn fullscreen_element(&self) -> Option<u32> {
        self.top_layer.iter().rev().copied().find(|&id| self.is_fullscreen(id))
    }

    /// `document.fullscreenEnabled`.
    pub fn fullscreen_enabled(&self) -> bool {
        true
    }

    fn is_fullscreen(&self, id: u32) -> bool {
        self.find_webcore(id).is_some_and(|node| node.top_layer_kind == Some(TopLayerKind::Fullscreen))
    }

    /// `element.requestFullscreen()`. `false` is the rejected promise (and
    /// `fullscreenerror`): the element must be a connected element other
    /// than a `<dialog>`, and not a showing popover (the "fullscreen element
    /// ready check", §4).
    pub fn request_fullscreen(&mut self, id: u32) -> bool {
        let ready = self.node_type(id) == 1 && self.is_connected(id)
            && self.find_webcore(id).is_some_and(|node| node.tag != "dialog")
            && !self.popover_open(id);
        if !ready {
            self.fire_fullscreen_event("fullscreenerror", id);
            return false;
        }
        if self.fullscreen_element() == Some(id) {
            return true;
        }
        self.add_to_top_layer(id, TopLayerKind::Fullscreen);
        self.style_dirty = true;
        self.fire_fullscreen_event("fullscreenchange", id);
        true
    }

    /// `document.exitFullscreen()`: "fully exit fullscreen" — every
    /// fullscreen element leaves the top layer, topmost first, each getting
    /// `fullscreenchange`. `false` (a rejected promise) when nothing is
    /// fullscreen.
    pub fn exit_fullscreen(&mut self) -> bool {
        let elements: Vec<u32> = self.top_layer.iter().rev().copied()
            .filter(|&id| self.is_fullscreen(id)).collect();
        if elements.is_empty() {
            return false;
        }
        for id in elements {
            self.remove_from_top_layer(id);
            self.style_dirty = true;
            self.fire_fullscreen_event("fullscreenchange", id);
        }
        true
    }

    fn fire_fullscreen_event(&mut self, kind: &str, target: u32) {
        let mut event = crate::dom::events::DomEvent::new(kind, target);
        event.bubbles = true;
        event.composed = true;
        self.dispatch_event(&mut event);
    }
}
