//! Re-running the cascade and flushing layout.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use crate::layout::LayoutEngine;
use std::collections::{HashMap, HashSet};

impl Document {
    /// Re-apply the CSS cascade to the entire document tree.
    /// Call this after mutating class attributes (e.g. toggling dark mode) so
    /// that `ComputedStyle` on every box is updated before the next layout pass.
    pub fn recascade(&mut self) {
        self.flush_slot_assignments();
        self.stylesheet.rebuild_index();
        crate::css::scroll_state::activate(self);
        let target_id = self.fragment_target_id();
        let view_transition_state = self.active_view_transition_selector_state();
        let hover_chain = crate::css::build_hover_chain(&self.root, self.hovered_box);
        let custom_samples = self.enter_custom_property_samples();
        crate::css::cascade::apply_cascade_with_document_state(
            &mut self.root,
            &self.stylesheet,
            None,
            ComputedStyle::INITIAL_FONT_SIZE_PX,
            self.viewport_w,
            self.viewport_h,
            self.focused_box,
            self.keyboard_focus,
            &hover_chain,
            target_id,
            &self.base_url,
            self.active_box,
            &view_transition_state,
        );
        self.finish_custom_property_samples(custom_samples);
    }

    /// Re-apply cascade with an explicit focused element node_id.
    pub fn recascade_with_focus(&mut self, focused: u32) {
        self.focused_box = focused;
        self.recascade();
    }

    /// **Flush pending style and layout**, so a geometry question is answered
    /// about the tree as it is now.
    ///
    /// CSSOM View defines its geometry on BOXES, and a node inserted or
    /// restyled since the last layout does not have one yet. A browser hides
    /// that by flushing on demand — every geometry attribute is specified to
    /// return a box, and returning one means having laid it out. Here layout
    /// ran only in the paint path, so a program that appended a control and
    /// asked for its rect in the same turn was told 0×0, and the real answer
    /// arrived a frame later with nobody left to receive it.
    ///
    /// The width is the one the document was last laid out against — the
    /// viewport its shell gave it. A document that has never been laid out has
    /// no containing block to measure against, and no box to flush to, so it is
    /// left exactly as it is rather than measured against a guess.
    pub fn flush_layout(&mut self) {
        let width = self.root.layout.last_containing_width;
        if width <= 0.0 {
            return;
        }
        self.recascade();
        LayoutEngine::new().layout(self, width);
    }
}
