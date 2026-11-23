//! Keyboard input.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use crate::layout::LayoutEngine;
use std::collections::{HashMap, HashSet};

impl Document {
    /// Dispatch a complete keyboard payload before applying control defaults.
    pub fn process_keyboard_event(&mut self, event: crate::dom::events::DomEvent) -> bool {
        let Some((handled, defaults)) = self.dispatch_keyboard_event(event) else { return false; };
        self.process_keyboard_defaults_with_native_navigation(defaults, handled, &mut |_, _, _| false)
    }

    pub(crate) fn dispatch_keyboard_event(&mut self, mut event: crate::dom::events::DomEvent)
        -> Option<(bool, crate::dom::HtmlEvent)> {
        let kind = match event.event_type.as_str() {
            "keydown" => HtmlEventType::KeyDown,
            "keyup" => HtmlEventType::KeyUp,
            "keypress" => HtmlEventType::KeyPress,
            _ => return None,
        };
        self.keyboard_activation_target = None;
        if event.target == 0 {
            event.target = if self.focused_box != 0 {
                self.focused_box
            } else {
                self.root.node_id
            };
        }
        let handled = self.dispatch_dom_event(&mut event);
        let mut defaults = crate::dom::HtmlEvent::new(kind);
        defaults.target = event.target;
        defaults.key_code = event.key_code;
        defaults.char_code = event.char_code;
        defaults.ctrl_key = event.ctrl_key;
        defaults.shift_key = event.shift_key;
        defaults.alt_key = event.alt_key;
        defaults.meta_key = event.meta_key;
        defaults.default_prevented = event.default_prevented();
        Some((handled, defaults))
    }

    /// High-level keyboard event entry point.
    pub fn process_key_event(
        &mut self,
        etype: crate::dom::HtmlEventType,
        key_code: u32,
        ch: Option<char>,
        ctrl: bool,
        shift: bool,
        alt: bool,
        meta: bool,
    ) -> bool {
        self.process_key_event_with_native_navigation(
            etype,
            key_code,
            ch,
            ctrl,
            shift,
            alt,
            meta,
            &mut |_, _, _| false,
        )
    }

    pub(crate) fn process_key_event_with_native_navigation(
        &mut self,
        etype: crate::dom::HtmlEventType,
        key_code: u32,
        ch: Option<char>,
        ctrl: bool,
        shift: bool,
        alt: bool,
        meta: bool,
        navigate: &mut dyn FnMut(&mut WebCore, u32, bool) -> bool,
    ) -> bool {
        let (handled, evt) =
            self.dispatch_keyboard_input(etype, key_code, ch, ctrl, shift, alt, meta);
        self.process_keyboard_defaults_with_native_navigation(evt, handled, navigate)
    }

    pub(crate) fn dispatch_keyboard_input(
        &mut self,
        etype: crate::dom::HtmlEventType,
        key_code: u32,
        ch: Option<char>,
        ctrl: bool,
        shift: bool,
        alt: bool,
        meta: bool,
    ) -> (bool, crate::dom::HtmlEvent) {
        self.keyboard_activation_target = None;
        let mut evt = crate::dom::HtmlEvent::new(etype);
        evt.key_code = key_code;
        evt.char_code = ch;
        evt.ctrl_key = ctrl;
        evt.shift_key = shift;
        evt.alt_key = alt;
        evt.meta_key = meta;

        evt.target = if self.focused_box != 0 {
            self.focused_box
        } else {
            self.root.node_id
        };
        self.dispatch_input_event(evt)
    }

    pub(crate) fn process_keyboard_defaults_with_native_navigation(
        &mut self,
        evt: crate::dom::HtmlEvent,
        handled: bool,
        navigate: &mut dyn FnMut(&mut WebCore, u32, bool) -> bool,
    ) -> bool {
        let etype = evt.event_type;
        let key_code = evt.key_code;
        let ch = evt.char_code;
        let (ctrl, shift, alt, meta) = (evt.ctrl_key, evt.shift_key, evt.alt_key, evt.meta_key);
        let target = evt.target;
        let mut redraw = handled;
        let space_release = if etype == HtmlEventType::KeyUp && key_code == 32 {
            let pressed = std::mem::take(&mut self.keyboard_space_target);
            if self.active_box == pressed && pressed != 0 {
                redraw |= self.set_active_target(0);
            }
            pressed == target && pressed != 0
        } else {
            false
        };

        if !evt.default_prevented {
            if etype == crate::dom::HtmlEventType::KeyDown
                && key_code == 27
                && self.open_picker != 0
            {
                self.open_picker = 0;
                self.picker_calendar = None;
                self.picker_time = None;
                return true;
            }
            if etype == crate::dom::HtmlEventType::KeyDown
                && self.open_picker != 0
                && self.picker_time.is_some()
                && !ctrl
                && !meta
                && !alt
            {
                if key_code == 13 {
                    let value = self.time_picker_value(self.open_picker).unwrap();
                    if self.picker_value_allowed(self.open_picker, &value) {
                        self.commit_picker_value(self.open_picker, &value);
                        self.open_picker = 0;
                        self.picker_time = None;
                    }
                    return true;
                }
                if key_code == 9 {
                    self.open_picker = 0;
                    self.picker_time = None;
                } else if let Some(draft) = self.picker_time.as_mut() {
                    match key_code {
                        37 => draft.move_active(-1),
                        39 => draft.move_active(1),
                        38 => draft.adjust(draft.active, 1),
                        40 => draft.adjust(draft.active, -1),
                        36 => draft.set_endpoint(false),
                        35 => draft.set_endpoint(true),
                        _ => {
                            if let Some(digit) = ch.and_then(|ch| ch.to_digit(10)) {
                                draft.digit(digit);
                            }
                        }
                    }
                    return true;
                }
            }
            if etype == crate::dom::HtmlEventType::KeyDown && (ctrl || meta) && !alt {
                if let Some(key) = ch.or_else(|| char::from_u32(key_code)) {
                    if let Some(changed) = self.clipboard_shortcut(key) {
                        return changed || redraw;
                    }
                }
            }
            let (enter_activates, space_activates) = self
                .get_node(target)
                .map(|node| match node.tag.as_str() {
                    "a" | "area" => (node.attributes.contains_key("href"), false),
                    "button" => (true, true),
                    "input" => match self.input_type(target).as_str() {
                        "button" | "submit" | "reset" | "image" => (true, true),
                        "checkbox" | "radio" => (false, true),
                        _ => (false, false),
                    },
                    _ => (false, false),
                })
                .unwrap_or((false, false));
            if !ctrl
                && !meta
                && !alt
                && self.focused_box == target
                && !self.is_actually_disabled(target)
                && !self.is_inert(target)
            {
                if space_activates && etype == HtmlEventType::KeyDown && key_code == 32 {
                    self.keyboard_space_target = target;
                    return self.set_active_target(target) || redraw;
                }
                if enter_activates && etype == HtmlEventType::KeyDown && key_code == 13
                    || space_activates && space_release
                {
                    let mut click = crate::dom::HtmlEvent::new(HtmlEventType::Click);
                    click.target = target;
                    let (handled, click) = self.dispatch_input_event(click);
                    if !click.default_prevented
                        && self.get_node(target).is_some()
                        && !self.is_actually_disabled(target)
                        && !self.is_inert(target)
                    {
                        self.keyboard_activation_target = Some(target);
                        self.activate_control_click(target);
                    }
                    return handled || redraw || !click.default_prevented;
                }
            }
            if etype == crate::dom::HtmlEventType::KeyDown
                && key_code == 27
                && self.open_select == 0
                && self.open_picker == 0
            {
                if let Some(modal) = self.active_modal_dialog() {
                    if self
                        .get_attribute(modal, "closedby")
                        .is_none_or(|value| !value.eq_ignore_ascii_case("none"))
                    {
                        return self.request_close_dialog(modal) || redraw;
                    }
                }
            }
            if etype == crate::dom::HtmlEventType::KeyDown
                && self.open_select != 0
                && matches!(key_code, 13 | 27 | 9)
            {
                self.open_select = 0;
                self.dropdown_hover_idx = -1;
                self.dropdown_scroll = 0.0;
                if key_code != 9 {
                    return true;
                }
                redraw = true;
            }
            if self.svg_trigger_event(target, etype.as_str()) {
                redraw = true;
            }
            if etype == crate::dom::HtmlEventType::KeyDown {
                if self.focused_box != 0
                    && self.is_media_element(self.focused_box)
                    && matches!(key_code, 13 | 32)
                {
                    if self.media_toggle_playback(self.focused_box) {
                        redraw = true;
                    }
                }
                let key = ch
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| crate::dom::events::key_name_for_code(key_code).to_string());
                if self.svg_trigger_access_key(&key) {
                    redraw = true;
                }
            }

            // Check if a form input is focused — route keys there first
            let value_state_target = self.focused_box;
            let value_index_prepared = etype == HtmlEventType::KeyDown
                && !self.style_dirty
                && ((ch.is_some() && !ctrl && !meta && !alt)
                    || matches!(key_code, 8 | 46))
                && self.get_node(value_state_target).is_some_and(is_text_input);
            if value_index_prepared {
                // Normalize derived rule metadata before deciding whether the
                // default action needs a before-state. Never clear listener dirtiness.
                self.stylesheet.rebuild_index();
            }
            let value_state_before = self.get_node(value_state_target)
                .map(native_value_selector_state);
            let previous_value_node = self.stylesheet.has_value_state_rules.then(||
                self.get_node(value_state_target).cloned()).flatten();
            let mut form_value_changed = false;
            let mut form_state_handled = false;
            let form_handled = if self.focused_box != 0
                && etype == crate::dom::HtmlEventType::KeyDown
                && !self.is_actually_disabled(self.focused_box)
                && !self.is_inert(self.focused_box)
            {
                let focused = self.get_node(self.focused_box).unwrap_or(&self.root);
                let select_all = focused.tag == "select"
                    && crate::html::forms::is_multiple(focused)
                    && (ctrl || meta)
                    && (key_code == 65 || ch.is_some_and(|ch| ch == 'a' || ch == 'A'));
                // Navigate the enabled options, retaining their DOM indices.
                if focused.tag == "select"
                    && (matches!(key_code, 35 | 36 | 38 | 40)
                        || select_all
                        || (key_code == 32 && crate::html::forms::is_list_box(focused)))
                {
                    let fid = self.focused_box;
                    let multiple = crate::html::forms::is_multiple(focused);
                    let listbox = crate::html::forms::is_list_box(focused);
                    // Keep the active row distinct from the first selected row,
                    // so successive Shift arrows extend the same range.
                    let mut options = Vec::new();
                    if let Some(select) = self.find_webcore(fid) {
                        if !self.is_actually_disabled(fid) {
                            let mut index = 0;
                            crate::html::forms::for_each_option(
                                select,
                                &mut |option, group_disabled| {
                                    if !crate::html::forms::option_is_disabled(
                                        option,
                                        group_disabled,
                                    ) {
                                        options.push((index, option.node_id));
                                    }
                                    index += 1;
                                },
                            );
                        }
                    }
                    if !options.is_empty() {
                        // With nothing selected — a list box's resting state —
                        // Down starts at the first option and Up at the last.
                        let cur = self
                            .listbox_active_options
                            .get(&fid)
                            .and_then(|id| {
                                options
                                    .iter()
                                    .find(|(_, option_id)| id == option_id)
                                    .map(|(index, _)| *index)
                            })
                            .unwrap_or_else(|| {
                                self.find_webcore(fid)
                                    .map(crate::html::forms::selected_index)
                                    .unwrap_or(-1)
                            });
                        let next = match key_code {
                            32 => options.iter().find(|(index, _)| *index == cur),
                            36 => options.first(),
                            35 => options.last(),
                            40 => options.iter().find(|(index, _)| *index > cur),
                            _ if cur < 0 => options.last(),
                            _ => options.iter().rev().find(|(index, _)| *index < cur),
                        };
                        let next = if select_all {
                            self.listbox_anchors.insert(fid, options[0].1);
                            options.last()
                        } else {
                            next
                        };
                        if let Some(&(_, option_id)) = next {
                            let move_only = listbox
                                && multiple
                                && (ctrl || meta)
                                && !shift
                                && !select_all
                                && key_code != 32;
                            let changed = if move_only {
                                self.listbox_active_options.insert(fid, option_id);
                                false
                            } else if listbox {
                                form_state_handled = true;
                                self.select_list_box_option(
                                    fid,
                                    option_id,
                                    multiple && key_code == 32 && (ctrl || meta),
                                    multiple && (shift || select_all),
                                )
                            } else {
                                let changed = self.find_webcore_mut(fid).is_some_and(|sel| {
                                    crate::html::forms::pick_option(sel, option_id)
                                });
                                if changed {
                                    self.style_dirty = true;
                                    self.send_select_update_notifications(fid);
                                }
                                changed
                            };
                            if changed {
                                form_value_changed = true;
                            }
                            if listbox {
                                self.reveal_list_box_option(fid, option_id);
                            }
                        }
                        self.reveal_select_popup_selection();
                    }
                    true
                }
                else if self.is_range_input(self.focused_box)
                    && matches!(key_code, 33..=40)
                    && !ctrl && !meta && !alt
                {
                    form_state_handled = true;
                    form_value_changed = self.adjust_range_key(self.focused_box, key_code);
                    true
                }
                // Number input: arrow up/down increments/decrements
                else if focused.tag == "input"
                    && focused.attributes.get("type").map(|s| s.as_str()) == Some("number")
                    && (key_code == 38 || key_code == 40)
                {
                    form_state_handled = true;
                    form_value_changed = self.step_number_input(self.focused_box, key_code == 38);
                    true
                } else if is_text_input(focused) {
                    let fid = self.focused_box;
                    let notify = self.on_form_event.is_some();
                    let result = self.find_webcore_mut(fid).map(|input| {
                        let old_value = input_value(input);
                        let changed = if input.tag == "textarea"
                            && matches!(key_code, 38 | 40)
                            && !ctrl
                            && !meta
                            && !alt
                        {
                            navigate(input, key_code, shift)
                        } else {
                            let (key_code, ctrl) = platform_caret_key(
                                CaretKeyPlatform::current(), key_code, ctrl, alt, meta);
                            process_form_input_key(input, key_code, ch, ctrl, shift)
                        };
                        let value_changed = old_value != input_value(input);
                        let event = (value_changed && notify).then(|| FormEvent {
                            tag: input.tag.clone(),
                            id: input.attributes.get("id").cloned().unwrap_or_default(),
                            name: input.attributes.get("name").cloned().unwrap_or_default(),
                            kind: FormEventKind::Input(input_value(input)),
                            element: fid,
                        });
                        (changed, value_changed, event)
                    });
                    if self.find_webcore(fid).is_some_and(|input| input.layout.layout_dirty) {
                        self.propagate_dirty_layout(fid);
                    }
                    if let Some((changed, value_changed, event)) = result {
                        form_value_changed = value_changed;
                        // Reset caret blink so it stays visible while typing
                        self.caret_blink_epoch = std::time::Instant::now();
                        self.editor.caret_visible = true;
                        self.editor.last_blink = self.caret_blink_epoch;
                        if let Some(event) = event
                            && let Some(cb) = &mut self.on_form_event
                        {
                            cb(&event);
                        }
                        changed
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            };

            if form_handled {
                redraw = true;
                if form_value_changed && !form_state_handled {
                    self.mark_font_usage_changed_for_node(value_state_target);
                    // A form callback can run during the default action. Keep its
                    // post-action refresh; otherwise reuse the pre-action refresh.
                    if !value_index_prepared || self.on_form_event.is_some() {
                        self.stylesheet.rebuild_index();
                    }
                    if self.stylesheet.has_value_state_rules
                        && value_state_before != self.get_node(value_state_target)
                            .map(native_value_selector_state)
                    {
                        if !self.style_dirty {
                            if let Some(previous) = previous_value_node {
                                // Only the default action's control state is temporarily
                                // restored. Script DOM/CSSOM changes keep their full cascade.
                                if let Some(node) = self.find_webcore_mut(value_state_target) {
                                    let current = std::mem::replace(node, previous);
                                    let change = crate::css::capture_native_state_change_with_targets(self,
                                        crate::css::NativeSelectorState::Value, &[value_state_target]);
                                    *self.find_webcore_mut(value_state_target).unwrap() = current;
                                    crate::css::finish_native_state_change(self, change);
                                }
                            } else {
                                self.style_dirty = true;
                            }
                        }
                    }
                }
            } else if {
                if !editor_fallback_may_edit(&self.root, &self.editor, self.focused_box) {
                    false
                } else {
                    // ⛔ The editor mutates the render tree with no arena in
                    // scope, so the DOM has to be told afterwards — see
                    // `resync_subtree`.
                    let mut editor = std::mem::take(&mut self.editor);
                    let handled = editor.handle_key_event_with_modifiers(
                        &mut self.root,
                        etype,
                        key_code,
                        ch,
                        ctrl || meta,
                        shift,
                    );
                    self.editor = editor;
                    // Horizontal navigation changes only Editor state, not nodes.
                    if handled && !matches!(key_code, 37 | 39) {
                        let mut root =
                            std::mem::replace(&mut self.root, WebCore::new("#placeholder"));
                        crate::html::arena_wiring::resync_subtree(&mut self.arena, &mut root);
                        self.root = root;
                    }
                    handled
                }
            } {
                redraw = true;
            } else if etype == HtmlEventType::KeyDown
                && !ctrl
                && !meta
                && !alt
                && !editor_fallback_may_edit(&self.root, &self.editor, self.focused_box)
                && !self.focused_box_consumes_scroll_keys()
                && self.keyboard_scroll(key_code, shift)
            {
                redraw = true;
            }
        }

        redraw
    }

    /// Whether the focused element keeps the scrolling keys for itself: text
    /// fields, controls with their own key handling, media and editable
    /// content.
    fn focused_box_consumes_scroll_keys(&self) -> bool {
        let id = self.focused_box;
        if id == 0 {
            return false;
        }
        let Some(node) = self.get_node(id) else { return false; };
        matches!(node.tag.as_str(), "input" | "textarea" | "select" | "audio" | "video")
            || crate::dom::is_in_contenteditable_by_id(&self.root, id)
    }

    pub(crate) fn adjust_range_key(&mut self, id: u32, key: u32) -> bool {
        if !matches!(key, 33..=40) || !self.is_range_input(id)
            || self.is_actually_disabled(id) || self.is_inert(id) { return false; }
        let Some(input) = self.get_node(id) else { return false; };
        let min = crate::html::forms::range_minimum(input);
        let max = crate::html::forms::range_maximum(input).max(min);
        let current = input_value(input);
        let old = crate::html::forms::sanitize_range_value(input, &current);
        let step = crate::html::forms::allowed_value_step(input)
            .unwrap_or_else(|| max / 100.0 - min / 100.0);
        let (vertical, reversed) = input.style.rare().slider_orientation.axes(
            input.style.text.writing_mode != WritingMode::HorizontalTB, input.style.text.direction);
        let increasing = match key {
            37 | 39 if !vertical => (key == 39) != reversed,
            38 | 40 if vertical => (key == 40) != reversed,
            37 | 39 => key == 39,
            _ => key == 38 || key == 33,
        };
        let amount = if matches!(key, 33 | 34) {
            step.max(max / 10.0 - min / 10.0)
        } else { step };
        let next = match key {
            36 => min,
            35 => max,
            _ => (old + if increasing { amount } else { -amount }).clamp(min, max),
        };
        let value = crate::html::forms::best_representation(
            crate::html::forms::sanitize_range_value(input,
                &crate::html::forms::best_representation(next)));
        if value == current { return false; }
        let field_id = input.attributes.get("id").cloned().unwrap_or_default();
        let name = input.attributes.get("name").cloned().unwrap_or_default();
        let change = crate::css::capture_native_state_change_with_targets(self,
            crate::css::NativeSelectorState::Value, &[id]);
        let Some(input) = self.find_webcore_mut(id) else { return false; };
        input.value_state = Some(value.clone());
        input.dirty_value = true;
        crate::css::finish_native_state_change(self, change);
        // A key commits its new value; pointer movement commits only on release.
        for event_type in ["input", "change"] {
            let mut event = crate::dom::events::DomEvent::new(event_type, id);
            event.composed = event_type == "input";
            self.dispatch_dom_event(&mut event);
            if let Some(callback) = &mut self.on_form_event {
                callback(&FormEvent {
                    tag: "input".into(), id: field_id.clone(), name: name.clone(),
                    kind: if event_type == "input" { FormEventKind::Input(value.clone()) }
                        else { FormEventKind::Change(value.clone()) }, element: id,
                });
            }
        }
        true
    }

    pub(crate) fn step_number_input(&mut self, id: u32, up: bool) -> bool {
        if self.is_actually_disabled(id) {
            return false;
        }
        let state_change = crate::css::capture_native_state_change(self,
            crate::css::NativeSelectorState::Value);
        let changed = {
            let Some(input) = self.find_webcore_mut(id) else {
                return false;
            };
            if input.attributes.contains_key("disabled")
                || input.attributes.contains_key("readonly")
            {
                return false;
            }
            let old = crate::html::forms::parse_floating_point(&input_value(input)).unwrap_or(0.0);
            let step = input
                .attributes
                .get("step")
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value > 0.0)
                .unwrap_or(1.0);
            let min = input
                .attributes
                .get("min")
                .and_then(|value| crate::html::forms::parse_floating_point(value));
            let max = input
                .attributes
                .get("max")
                .and_then(|value| crate::html::forms::parse_floating_point(value));
            let mut next = old + if up { step } else { -step };
            if let Some(max) = max {
                next = next.min(max);
            }
            if let Some(min) = min {
                next = next.max(min);
            }
            if next == old {
                None
            } else {
                let value = crate::html::forms::best_representation(next);
                input.value_state = Some(value.clone());
                input.dirty_value = true;
                if vertical_text_control_extent_changes_with_value(input)
                    || input.style.field_sizing.eq_ignore_ascii_case("content")
                {
                    input.layout.layout_dirty = true;
                }
                Some((
                    input.attributes.get("id").cloned().unwrap_or_default(),
                    input.attributes.get("name").cloned().unwrap_or_default(),
                    value,
                ))
            }
        };
        if changed.is_some() && self.find_webcore(id).is_some_and(|input| input.layout.layout_dirty) {
            self.propagate_dirty_layout(id);
        }
        if let Some((field_id, name, value)) = changed {
            if let Some(callback) = &mut self.on_form_event {
                callback(&FormEvent {
                    tag: "input".to_string(),
                    id: field_id,
                    name,
                    kind: FormEventKind::Input(value),
                    element: id,
                });
            }
            crate::css::finish_native_state_change(self, state_change);
            self.mark_font_usage_changed_for_node(id);
            true
        } else {
            false
        }
    }
}

fn native_value_selector_state(node: &WebCore) -> u8 {
    // Ask the shared selector matcher: unchanged answers cannot change nested
    // :has/:not/:is/nth membership when the default edit changes only live value.
    let empty = HashSet::new();
    let context = crate::css::MatchContext {
        focused_box: 0,
        keyboard_focus: false,
        type_child_index: 0,
        type_sibling_count: 1,
        html_box: Some(node),
        namespaces: Some(&node.namespaces),
        ancestor_nodes: &[],
        hover_chain: &empty,
        focus_within_chain: &empty,
        active_chain: &empty,
        element_id: node.node_id,
        scope_root_id: 0,
        anonymous_scope_anchor: None,
        target_id: 0,
        document_url: "",
        prev_siblings: &[],
        siblings: &[],
        next_siblings: &[],
        next_sibling_nodes: &[],
    };
    ["placeholder-shown", "blank", "valid", "invalid", "in-range",
        "out-of-range", "user-valid", "user-invalid"].iter().enumerate()
        .fold(0, |state, (index, name)| {
            let matches = crate::css::matches_selector_with_ancestors(
                &[crate::css::SelectorPart::PseudoClass((*name).into())],
                &node.tag, &node.attributes, 0, 1, &[], &context);
            state | (u8::from(matches) << index)
        })
}

fn editor_fallback_may_edit(root: &WebCore, editor: &Editor, focused_id: u32) -> bool {
    if focused_id != 0 && is_native_form_control_descendant(root, focused_id) {
        return false;
    }
    editor
        .caret_info()
        .map(|(caret_id, _)| {
            !editor.read_only || crate::dom::is_in_contenteditable_by_id(root, caret_id)
        })
        .unwrap_or(false)
}

fn is_native_form_control_descendant(root: &WebCore, id: u32) -> bool {
    fn walk(node: &WebCore, id: u32, in_control: bool) -> Option<bool> {
        let owns_control = matches!(
            node.tag.as_str(),
            "input" | "select" | "textarea" | "button" | "option"
        );
        if node.node_id == id {
            return Some(in_control || owns_control);
        }
        let next_in_control = in_control || owns_control;
        for child in &node.children {
            if let Some(found) = walk(child, id, next_in_control) {
                return Some(found);
            }
        }
        None
    }
    walk(root, id, false).unwrap_or(false)
}

#[cfg(test)]
mod value_state_tests {
    use super::*;

    fn focused_document(html: &str, css: &str) -> (Document, u32) {
        let mut doc = crate::parse_html(html);
        doc.stylesheet.parse_and_add_author(css);
        doc.stylesheet.rebuild_index();
        assert!(doc.stylesheet.has_value_state_rules);
        let id = doc.get_element_by_id("edit").unwrap();
        doc.focused_box = id;
        doc.style_dirty = false;
        (doc, id)
    }

    fn type_character(doc: &mut Document, character: char) {
        assert!(doc.process_key_event(HtmlEventType::KeyDown, character as u32,
            Some(character), false, false, false, false));
    }

    #[test]
    fn indexed_focused_keyboard_keeps_values_callbacks_and_stale_path_fallback() {
        for tag in ["input", "textarea"] {
            let prefix = "<section><p>Unrelated</p></section>".repeat(256);
            let html = format!("<!doctype html>{prefix}<{tag} id=edit name=query></{tag}>");
            let (mut doc, id) = focused_document(&html, ".other:invalid{color:red}");
            doc.rebuild_node_index();
            assert!(doc.node_index.contains_key(&id));
            let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let received = events.clone();
            doc.on_form_event = Some(Box::new(move |event| {
                if let FormEventKind::Input(value) = &event.kind {
                    received.lock().unwrap().push((event.element, event.tag.clone(),
                        event.id.clone(), event.name.clone(), value.clone()));
                }
            }));
            type_character(&mut doc, 'a');
            doc.node_index.insert(id, vec![u32::MAX]);
            type_character(&mut doc, 'b');
            doc.node_index.clear();
            type_character(&mut doc, 'c');
            let input = doc.get_node(id).unwrap();
            assert_eq!(input_value(input), "abc");
            assert_eq!(input.input_cursor, 3);
            assert_eq!(input.input_sel_anchor, 3);
            assert!(doc.editor.caret_visible);
            assert_eq!(*events.lock().unwrap(), ["a", "ab", "abc"].map(|value|
                (id, tag.into(), "edit".into(), "query".into(), value.into())));
        }
    }

    #[test]
    fn typing_unchanged_value_states_does_not_force_full_cascade() {
        let (mut doc, id) = focused_document("<input id=edit placeholder=Search>",
            ".host:has(input:not(:placeholder-shown)) .label{color:red}.other:invalid{color:red}.other:nth-child(2 of :blank){color:red}");
        type_character(&mut doc, 'a');
        assert!(doc.style_dirty, "first edit must preserve placeholder/user-state changes");
        doc.style_dirty = false;
        type_character(&mut doc, 'b');
        assert!(!doc.style_dirty, "nonempty valid user-edited text keeps every value-state answer");
        assert_eq!(input_value(doc.get_node(id).unwrap()), "ab");
        doc.style_dirty = true;
        type_character(&mut doc, 'c');
        assert!(doc.style_dirty, "existing DOM/CSSOM invalidation must not be cleared");
    }

    #[test]
    fn typing_unicode_marks_font_usage_without_caret_or_selection_demand() {
        let (mut doc, _) = focused_document("<input id=edit value=a>", ".other:invalid{color:red}");
        let before = doc.font_usage_generation;
        type_character(&mut doc, '\u{03bb}');
        assert_eq!(doc.font_usage_generation, before.wrapping_add(1));
        doc.style_dirty = false;
        type_character(&mut doc, '\u{0416}');
        assert_eq!(doc.font_usage_generation, before.wrapping_add(2));
        assert!(!doc.style_dirty, "new Unicode must not force CSS invalidation when value states stay unchanged");
        let after_typing = doc.font_usage_generation;
        assert!(doc.process_key_event(HtmlEventType::KeyDown, 37, None, false, false, false, false));
        assert!(doc.process_key_event(HtmlEventType::KeyDown, 65, None, true, false, false, false));
        assert_eq!(doc.font_usage_generation, after_typing, "caret and selection do not change font demand");
    }

    #[test]
    fn typing_value_state_transitions_keep_relational_and_nth_invalidation() {
        let (mut doc, id) = focused_document("<input id=edit required placeholder=Search>",
            ".host:has(input:is(:invalid,:user-invalid)){color:red}input:nth-child(1 of :valid){color:blue}input:blank{background:red}");
        type_character(&mut doc, 'a');
        assert!(doc.style_dirty);
        doc.style_dirty = false;
        type_character(&mut doc, 'b');
        assert!(!doc.style_dirty);
        assert!(doc.process_key_event(HtmlEventType::KeyDown, 65, Some('a'), true, false, false, false));
        assert!(doc.process_key_event(HtmlEventType::KeyDown, 8, None, false, false, false, false));
        assert!(doc.style_dirty, "empty/invalid/user-invalid/nth membership must update");
        assert_eq!(input_value(doc.get_node(id).unwrap()), "");
    }

    #[test]
    fn typing_range_state_changes_keep_cascade() {
        let (mut doc, id) = focused_document("<input id=edit type=number min=0 max=9 value=1>",
            ".host:has(input:out-of-range){color:red}input:in-range{color:blue}");
        let node = doc.find_webcore_mut(id).unwrap();
        node.dirty_value = true;
        node.input_cursor = 1;
        node.input_sel_anchor = 1;
        type_character(&mut doc, '0');
        assert_eq!(input_value(doc.get_node(id).unwrap()), "10");
        assert!(doc.style_dirty, "range/validity transitions remain observable");
    }

    #[test]
    fn typing_with_value_rules_repaints_without_geometry_at_each_dpr() {
        for scale in [1.0, 2.0] {
            let mut view = crate::BrowserView::new(360.0, 180.0, crate::PageLoadOptions::default());
            view.attach_document(crate::browser::BrowserDocument::new(crate::parse_html(
                "<style>#host:has(input:not(:placeholder-shown)) .label{color:red}.other:invalid{color:red}.other:nth-child(2 of :blank){color:blue}</style><div id=host><input id=edit placeholder=Search><span class=label>Search</span></div>",
            )));
            let id = view.document().unwrap().get_element_by_id("edit").unwrap();
            let rect = view.document().unwrap().get_node(id).unwrap().layout.border_rect;
            view.handle_mouse_button(HtmlEventType::MouseDown, rect.x + 4.0, rect.y + 4.0, 0);
            view.handle_mouse_button(HtmlEventType::MouseUp, rect.x + 4.0, rect.y + 4.0, 0);
            let mut image = tiny_skia::Pixmap::new((360.0 * scale) as u32, (180.0 * scale) as u32).unwrap();
            view.handle_key(HtmlEventType::KeyDown, 65, Some('a'), false, false, false, false);
            view.paint_into(&mut image, 0, 0, scale);
            let before = image.data().to_vec();
            let generation = view.document().unwrap().layout_generation;
            let previous_local_updates = view.document_and_renderer_current_mut()
                .unwrap().1.native_control_paint_statistics().0;
            assert!(view.handle_key(HtmlEventType::KeyDown, 66, Some('b'), false, false, false, false));
            assert!(!view.document().unwrap().style_dirty);
            view.paint_into(&mut image, 0, 0, scale);
            assert_eq!(view.document().unwrap().layout_generation, generation);
            assert_eq!(input_value(view.document().unwrap().get_node(id).unwrap()), "ab");
            assert_ne!(image.data(), before.as_slice(), "live input glyphs must repaint immediately at DPR={scale}");
            let local_updates = view.document_and_renderer_current_mut()
                .unwrap().1.native_control_paint_statistics().0;
            assert_eq!(local_updates, previous_local_updates + 1,
                "BrowserView must reach bounded native-control replay at DPR={scale}");
        }
    }
}
