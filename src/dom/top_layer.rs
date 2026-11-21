//! The top layer and the popover API — HTML §6.12, CSS Position §6.
//!
//! Split out of `api.rs`, which had grown to twenty-five `impl Document`
//! blocks. The state lives on `Document`; this is the behaviour over it.

use crate::types::Document;
use crate::svg::instance::SvgUseHit;

/// A native input hit. The public DOM target hides any SVG use instance.
pub(crate) struct PointerHit {
    pub(crate) target: u32,
    pub(crate) svg_use: Option<SvgUseHit>,
}

impl PointerHit {
    pub(crate) fn element(target: u32) -> Self { Self { target, svg_use: None } }
}

#[cfg(test)]
thread_local! {
    static POINTER_HIT_SAMPLES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn pointer_hit_samples() -> usize {
    POINTER_HIT_SAMPLES.with(std::cell::Cell::get)
}

// ─── The top layer, and the popover API (HTML §6.12, CSS Position §6) ───────
//
// One ordered list on the document plus a mirror field on each node, written
// by the two functions below and nowhere else — `:modal` and `:popover-open`
// read the node, and light dismiss reads the order.
//
// The light-dismiss rule is narrower than "popovers close each other", and all
// four rows were measured:
//
//   opening `auto`   → closes every other `auto` AND `hint`
//   opening `hint`   → closes other `hint`s only, and leaves `auto` alone
//   opening `manual` → closes nothing
//   `manual`         → is closed by nothing
//
// `beforetoggle` is CANCELABLE and honoured: `preventDefault()` in it stops the
// popover opening (measured — `:popover-open` stays false afterwards).

/// The list item whose `::marker` box is `id`.
fn marker_owner(root: &crate::types::WebCore, id: u32) -> Option<u32> {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        let children = node.effective_children();
        if children.iter().any(|child| child.node_id == id && child.tag == "::marker") { return Some(node.node_id); }
        stack.extend(children.iter());
    }
    None
}

impl Document {
    #[cfg(test)]
    pub(crate) fn pointer_root(
        &self,
        point: (f32, f32),
        button: u8,
    ) -> Option<&crate::types::WebCore> {
        let context = crate::layout::hit_test::HitTestContext::for_document(self);
        self.pointer_root_with_context(point, button, &context)
    }

    fn pointer_root_with_context(
        &self,
        point: (f32, f32),
        button: u8,
        context: &crate::layout::hit_test::HitTestContext,
    ) -> Option<&crate::types::WebCore> {
        let scroll = (self.scroll_x, self.scroll_y);
        for id in self.top_layer.iter().rev() {
            let Some(node) = self.find_webcore(*id) else {
                continue;
            };
            if !self.is_inert(*id)
                && crate::layout::hit_test::point_to_hit_scrolled_with_context(
                    node,
                    point,
                    scroll,
                    button,
                    Some(context),
                )
                .is_some()
            {
                return Some(node);
            }
        }
        self.active_modal_dialog().is_none().then_some(&self.root)
    }

    pub(crate) fn pointer_hit(
        &self,
        point: (f32, f32),
        button: u8,
    ) -> Option<u32> {
        self.resolve_pointer_hit(point, button, false).map(|hit| hit.target)
    }

    pub(crate) fn pointer_hit_with_instance(
        &self,
        point: (f32, f32),
        button: u8,
    ) -> Option<PointerHit> {
        self.resolve_pointer_hit(point, button, true)
    }

    fn resolve_pointer_hit(
        &self,
        point: (f32, f32),
        button: u8,
        retain_svg_instance: bool,
    ) -> Option<PointerHit> {
        #[cfg(test)]
        POINTER_HIT_SAMPLES.with(|count| count.set(count.get() + 1));
        // css-view-transitions-1 §4.2 and §7.1.1: target the document element
        // while rendering is suppressed or when the transition layer is hit.
        if let Some(root) = self.view_transition_hit(point, button) { return Some(PointerHit::element(root)); }
        let _profile = crate::profile::span(crate::profile::Phase::InputHitTest);
        let context = {
            let _profile = crate::profile::span(crate::profile::Phase::InputHitContext);
            crate::layout::hit_test::HitTestContext::for_document(self)
        };
        let target = {
            let _profile = crate::profile::span(crate::profile::Phase::InputHitTraversal);
            crate::layout::hit_test::pointer_target_scrolled_with_context(
                self.pointer_root_with_context(point, button, &context)?,
                point,
                (self.scroll_x, self.scroll_y),
                button,
                Some(&context),
            )?
        };
        // SVG content is one replaced box to layout; its shapes are the
        // targets inside it (SVG 2 §8.1).
        let hit = self.svg_descendant_at(target, (point.0 - self.scroll_x, point.1 - self.scroll_y),
            retain_svg_instance).unwrap_or_else(|| PointerHit::element(target));
        // A `::marker` box is no event target: a hit on it targets its list
        // item, as in Chrome 157 (clicking an outside marker hits the `<li>`).
        let hit = if crate::dom::arena::is_shadow_node_id(hit.target)
            && let Some(owner) = marker_owner(&self.root, hit.target)
        {
            PointerHit::element(owner)
        } else { hit };
        let _profile = crate::profile::span(crate::profile::Phase::InputInertFilter);
        (!self.is_inert(hit.target)).then_some(hit)
    }

    #[cfg(test)]
    pub(crate) fn pointer_link(&self, point: (f32, f32), button: u8) -> Option<String> {
        let target = self.pointer_hit(point, button)?;
        crate::layout::hit_test::link_for_pointer_target(&self.root, target)
    }

    /// Put `id` into the top layer, or move it to the top if already there.
    ///
    /// The single write point for both halves of the state.
    pub fn add_to_top_layer(&mut self, id: u32, kind: crate::types::TopLayerKind) {
        if id == 0 {
            return;
        }
        self.top_layer.retain(|n| *n != id);
        self.top_layer.push(id);
        if let Some(node) = self.find_webcore_for_layout_mut(id) {
            node.top_layer_kind = Some(kind);
            node.layout.layout_dirty = true;
            node.cascade_dirty = true;
            // `:popover-open`/`:modal`/`:fullscreen` match from this state
            // (`matching::subject_state_mask`), so the next update must
            // restyle like an attribute change does (WPT css-contain
            // `content-visibility-with-popover-top-layer-*` references:
            // `showPopover()` with no attribute change).
            self.style_dirty = true;
        }
    }

    /// Take `id` out of the top layer. A no-op when it was not in it.
    pub fn remove_from_top_layer(&mut self, id: u32) {
        if id == 0 {
            return;
        }
        self.top_layer.retain(|n| *n != id);
        if let Some(node) = self.find_webcore_for_layout_mut(id) {
            node.top_layer_kind = None;
            node.layout.layout_dirty = true;
            node.cascade_dirty = true;
            self.style_dirty = true;
        }
    }

    /// HTML "request an element to be removed from the top layer": the
    /// element stays in the top layer, pending removal, with the UA's
    /// `overlay: auto !important` withdrawn, so an `overlay … allow-discrete`
    /// transition can keep it rendered there (css-position-4 §3.4).
    /// `process_top_layer_removals` removes it once `overlay` is `none` or it
    /// is not rendered.
    ///
    /// ⛔ Pending only when an `overlay` transition can exist: the element's
    /// style selects `overlay` (`all` does not) with `allow-discrete` and a
    /// positive combined duration, or — because a class added in the same
    /// task is not restyled yet (WPT `overlay-transition-dialog`) — some
    /// author rule or the `style` attribute names `overlay` in a
    /// `transition` declaration. Without one `overlay` is `none` at the next
    /// update anyway, and removing at once keeps every other caller (and
    /// `top_layer_nodes()` right after the call) exactly as before.
    pub(crate) fn request_top_layer_removal(&mut self, id: u32) {
        let closing = match self.find_webcore(id).and_then(|node| node.top_layer_kind) {
            Some(crate::types::TopLayerKind::ModalDialog) => crate::types::TopLayerKind::ClosingModalDialog,
            Some(crate::types::TopLayerKind::Popover) => crate::types::TopLayerKind::ClosingPopover,
            _ => return self.remove_from_top_layer(id),
        };
        let transitions_overlay = self.find_webcore(id).is_some_and(|node|
            node.style.rare().transitions.iter().any(|tr| tr.allow_discrete
                && tr.property != "all"
                && crate::types::animation_helpers::transition_property_matches(&tr.property, "overlay")
                && tr.duration_ms.max(0.0) + tr.delay_ms > 0.0));
        let names_overlay = |name: &str, value: &str| name.starts_with("transition")
            && value.to_ascii_lowercase().contains("overlay");
        let transitions_overlay = transitions_overlay
            || self.get_attribute(id, "style").is_some_and(|style| style.to_ascii_lowercase()
                .split(';').any(|decl| decl.split_once(':').is_some_and(|(n, v)| names_overlay(n.trim(), v))))
            || self.stylesheet.rules.iter().any(|rule| rule.declarations.iter()
                .chain(rule.important_declarations.iter()).any(|(n, v)| names_overlay(n, v)));
        if !transitions_overlay {
            return self.remove_from_top_layer(id);
        }
        if let Some(node) = self.find_webcore_for_layout_mut(id) {
            node.top_layer_kind = Some(closing);
            node.layout.layout_dirty = true;
            node.cascade_dirty = true;
            self.style_dirty = true;
        }
    }

    /// HTML "process top layer removals", run after each frame's animation
    /// samples: a pending element leaves the top layer once its `overlay`
    /// is `none` or it is not rendered. Also stamps every top-layer style
    /// with its 1-based position (`EffectsGroup::top_layer_order`) for paint.
    pub(crate) fn process_top_layer_removals(&mut self) {
        let mut remove = Vec::new();
        for &id in &self.top_layer {
            let Some(node) = self.find_webcore(id) else { continue; };
            if !node.top_layer_kind.is_some_and(|kind| kind.is_closing()) { continue; }
            let samples = self.animation_overrides.get(&id);
            let sample = |name: &str| samples.and_then(|samples|
                samples.iter().rev().find(|(property, _)| property == name).map(|(_, value)| value.trim()));
            let overlay_auto = sample("overlay").is_some_and(|value| value.eq_ignore_ascii_case("auto"));
            let rendered = match sample("display") {
                Some(display) => !display.eq_ignore_ascii_case("none"),
                None => node.style.box_.display != crate::types::Display::None,
            } && !self.ancestors_hide(id);
            if !overlay_auto || !rendered { remove.push(id); }
        }
        for id in remove { self.remove_from_top_layer(id); }
        let order: Vec<u32> = self.top_layer.clone();
        for (index, id) in order.into_iter().enumerate() {
            let stamp = u16::try_from(index + 1).unwrap_or(u16::MAX);
            if let Some(node) = self.find_webcore_for_layout_mut(id)
                && node.style.effects.top_layer_order != stamp
            {
                std::sync::Arc::make_mut(&mut node.style).effects.top_layer_order = stamp;
            }
        }
    }

    /// Whether an ancestor of `id` is `display: none`.
    fn ancestors_hide(&self, id: u32) -> bool {
        let mut current = self.parent_node(id);
        while current != 0 {
            if self.find_webcore(current).is_some_and(|node| node.style.box_.display == crate::types::Display::None) {
                return true;
            }
            current = self.parent_node(current);
        }
        false
    }

    /// The top layer, bottom-first.
    pub fn top_layer_nodes(&self) -> &[u32] {
        &self.top_layer
    }

    /// `element.popover` — `None` is the IDL's `null`, for an element with no
    /// `popover` attribute at all.
    ///
    /// ⛔ The invalid-value default is `"manual"`, not `"auto"`: a bare
    /// `popover` attribute is `auto` and `popover="bogus"` is `manual`
    /// (measured). The two are opposite ends of the light-dismiss rule, so
    /// collapsing them is not cosmetic.
    pub fn popover(&self, id: u32) -> Option<String> {
        let raw = self.get_attribute(id, "popover")?;
        let v = raw.to_ascii_lowercase();
        Some(match v.as_str() {
            "" | "auto" => "auto".to_string(),
            "hint" => "hint".to_string(),
            _ => "manual".to_string(),
        })
    }

    /// `element.popover = …`. `None` removes the attribute.
    pub fn set_popover(&mut self, id: u32, value: Option<&str>) {
        match value {
            Some(v) => self.set_attribute(id, "popover", v),
            None => self.remove_attribute(id, "popover"),
        }
    }

    /// Is this element currently showing as a popover?
    pub fn popover_open(&self, id: u32) -> bool {
        self.find_webcore(id).and_then(|n| n.top_layer_kind)
            == Some(crate::types::TopLayerKind::Popover)
    }

    /// `element.showPopover()`.
    ///
    /// `false` stands for both throws: `NotSupportedError` when the element is
    /// not a popover, and `InvalidStateError` when it is not connected. Showing
    /// one that is ALREADY showing is neither — it succeeds and changes
    /// nothing (measured in isolation).
    pub fn show_popover(&mut self, id: u32) -> bool {
        let Some(state) = self.popover(id) else {
            return false;
        };
        if !self.is_connected(id) {
            return false;
        }
        if self.popover_open(id) {
            return true;
        }
        // `showPopover()` has no invoker; `activate_popover_target` records
        // its button after showing.
        self.popover_invokers.remove(&id);
        // Cancelable, and honoured.
        if !self.fire_before_toggle(id, "closed", "open") {
            return false;
        }
        self.light_dismiss_for(&state, id);
        self.add_to_top_layer(id, crate::types::TopLayerKind::Popover);
        true
    }

    /// `element.hidePopover()`. Hiding one that is already hidden succeeds.
    pub fn hide_popover(&mut self, id: u32) -> bool {
        if self.popover(id).is_none() {
            return false;
        }
        if !self.is_connected(id) {
            return false;
        }
        if !self.popover_open(id) {
            return true;
        }
        if !self.fire_before_toggle(id, "open", "closed") {
            return false;
        }
        self.request_top_layer_removal(id);
        true
    }

    /// HTML §6.12.2 popover target attribute activation behavior: a button
    /// (or a button-like `input`) naming a popover in `popovertarget`
    /// toggles it, or with `popovertargetaction` shows or hides it. Showing
    /// records the button as the popover's invoker, its implicit anchor
    /// (css-anchor-position-1 §2.1; WPT `anchor-scroll-implicit-001/002`).
    /// A submit button with a form owner submits instead. Returns whether
    /// `source` is such a button.
    pub(crate) fn activate_popover_target(&mut self, source: u32) -> bool {
        let submit = match self.tag_name(source) {
            Some("button") => self.button_type(source) == "submit",
            Some("input") => match self.input_type(source).as_str() {
                "submit" | "image" => true,
                "button" | "reset" => false,
                _ => return false,
            },
            _ => return false,
        };
        if self.is_actually_disabled(source) || self.is_inert(source)
            || (submit && crate::types::form_owner_id(&self.root, source).is_some()) {
            return false;
        }
        let Some(target) = self.get_attribute(source, "popovertarget")
            .and_then(|target| self.get_element_by_id(&target)) else { return false };
        if self.popover(target).is_none() { return false; }
        let action = self.get_attribute(source, "popovertargetaction").unwrap_or_default().to_ascii_lowercase();
        if self.popover_open(target) {
            if action != "show" { self.hide_popover(target); }
        } else if action != "hide" && self.show_popover(target) && self.popover_open(target) {
            self.popover_invokers.insert(target, source);
        }
        true
    }

    /// The showing popovers' invokers, as (popover, invoker) pairs.
    pub(crate) fn showing_popover_invokers(&self) -> Vec<(u32, u32)> {
        let mut pairs: Vec<(u32, u32)> = self.popover_invokers.iter()
            .filter(|(popover, _)| self.popover_open(**popover)).map(|(&popover, &invoker)| (popover, invoker)).collect();
        pairs.sort_unstable();
        pairs
    }

    /// `element.togglePopover(force)` — returns whether it ends up SHOWING.
    pub fn toggle_popover(&mut self, id: u32, force: Option<bool>) -> bool {
        let want = force.unwrap_or(!self.popover_open(id));
        if want {
            self.show_popover(id);
        } else {
            self.hide_popover(id);
        }
        self.popover_open(id)
    }

    /// Close the popovers that opening a `state` popover dismisses.
    fn light_dismiss_for(&mut self, state: &str, opening: u32) {
        // `manual` dismisses nothing, and nothing dismisses a `manual`.
        let closes: &[&str] = match state {
            "auto" => &["auto", "hint"],
            "hint" => &["hint"],
            _ => return,
        };
        // The opener is not in the list yet — `show_popover` dismisses BEFORE
        // it adds, and returns early for one that is already showing. A guard
        // for `node == opening` here would be unreachable, which a mutation
        // confirmed.
        let _ = opening;
        let open: Vec<u32> = self.top_layer.clone();
        for node in open {
            if self.find_webcore(node).and_then(|n| n.top_layer_kind)
                != Some(crate::types::TopLayerKind::Popover)
            {
                continue;
            }
            let Some(other) = self.popover(node) else {
                continue;
            };
            if closes.contains(&other.as_str()) {
                self.hide_popover(node);
            }
        }
    }

    /// Fire `beforetoggle`. Returns false when a listener cancelled it.
    ///
    /// ⛔ The spec also queues a `toggle` event after the change. There is no
    /// task queue here — the same trade `fire_invalid_event` and the `select`
    /// event already make — and firing `toggle` synchronously would put it
    /// BEFORE the state change that `beforetoggle` is defined to precede. It
    /// is not fired at all rather than fired at the wrong moment.
    pub(crate) fn fire_before_toggle(&mut self, id: u32, old_state: &str, new_state: &str) -> bool {
        let mut event = crate::dom::events::DomEvent::new("beforetoggle", id);
        event.cancelable = true;
        event.old_state = old_state.to_string();
        event.new_state = new_state.to_string();
        self.dispatch_event(&mut event);
        !event.default_prevented()
    }
}
