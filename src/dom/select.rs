//! `HTMLSelectElement` and `HTMLOptionElement` — HTML §4.10.7–§4.10.10.

use crate::types::Document;

// ─── HTMLSelectElement / HTMLOptionElement ──────────────────────────────────
//
// The items of a `<select>` are its `<option>` CHILDREN — HTML has no separate
// item list, and webcore's own renderer already reads them that way (it walks
// `sel.children` collecting `option` and flattening `optgroup`). So these are
// ordinary tree operations, and an item added here is one the renderer draws
// and the serializer round-trips, with nothing to keep in sync.
//
// Selection lives on the OPTIONS, as `selectedness` — the state HTML defines
// and the state webcore's mouse and keyboard paths write. Reading and writing
// THAT is what makes a programmatic selection and a user's click mean the same
// thing. `html::forms` holds the algorithms over it.

impl Document {
    /// Option node_ids in tree order, flattening `<optgroup>` — HTML counts
    /// options through a group, not around it, so `selectedIndex` does too.
    fn option_ids(&self, select: u32) -> Vec<u32> {
        // Delegates rather than walking again: two copies of "which options
        // does this select have" drift, and this one already differed from the
        // spec's — it descended into a NESTED `<optgroup>`, which the list of
        // options excludes.
        self.find_webcore(select)
            .map(crate::html::forms::option_ids)
            .unwrap_or_default()
    }

    /// `select.options.length`.
    pub fn item_count(&self, select: u32) -> usize {
        self.option_ids(select).len()
    }

    /// `select.add(new Option(text))` — append an `<option>` carrying `text`.
    pub fn add_item(&mut self, select: u32, text: &str) {
        if select == 0 {
            return;
        }
        let option = self.create_element("option");
        let label = self.create_text_node(text);
        self.append_child(option, label);
        self.append_child(select, option);
        self.notify_select_changed(select);
    }

    /// `select.remove(index)`. Out of range removes nothing, as the IDL says.
    pub fn remove_item(&mut self, select: u32, index: usize) {
        if let Some(&id) = self.option_ids(select).get(index) {
            self.remove_child(id);
            // Removing the selected option leaves a drop-down with none, and
            // the algorithm is what picks its replacement.
            self.notify_select_changed(select);
        }
    }

    /// Drop every option. `select.length = 0` in the IDL.
    pub fn clear_items(&mut self, select: u32) {
        for id in self.option_ids(select) {
            self.remove_child(id);
        }
        self.notify_select_changed(select);
    }

    /// The label of the option at `index` — its text content.
    pub fn item_text(&self, select: u32, index: usize) -> String {
        match self.option_ids(select).get(index) {
            Some(&id) => self.text_content(id).trim().to_string(),
            None => String::new(),
        }
    }

    pub fn set_item_text(&mut self, select: u32, index: usize, text: &str) {
        if let Some(&id) = self.option_ids(select).get(index) {
            self.set_text_content(id, text);
            // A closed drop-down shows the LABEL, so renaming the selected
            // option has to move the shown text with it.
            self.notify_select_changed(select);
        }
    }

    /// `select.selectedIndex` — "the index of the first option element in the
    /// list of options that has its selectedness set to true. If there isn't
    /// one, then it is −1."
    ///
    /// ⛔ −1 is not only the empty-select answer. A LIST BOX rests with nothing
    /// selected, because the selectedness setting algorithm auto-selects only
    /// at a display size of 1. This used to fall back to 0 whenever any option
    /// existed, so a fresh list box claimed a selection it did not have.
    pub fn selected_index(&self, select: u32) -> i32 {
        self.find_webcore(select)
            .map(crate::html::forms::selected_index)
            .unwrap_or(-1)
    }

    /// `select.selectedIndex = i`.
    ///
    /// Writes SELECTEDNESS — the same state a click and an arrow key write, so
    /// a programmatic selection and a user's are indistinguishable afterwards.
    ///
    /// "Set the selectedness of all the option elements ... to false, and then
    /// set the selectedness of the option element ... with index `index` to
    /// true", and the IDL setter raises DIRTINESS, which is what stops a
    /// subsequent form reset from being a no-op.
    ///
    /// ⛔ It does NOT touch the `selected` content attribute. That attribute is
    /// `defaultSelected` — the author's default and the reset target — and
    /// writing it here is why a reset used to restore the last programmatic
    /// selection instead of the markup's.
    pub fn set_selected_index(&mut self, select: u32, index: i32) {
        let options = crate::html::forms::option_ids(match self.find_webcore(select) {
            Some(n) => n,
            None => return,
        });
        // A negative index — or any out-of-range one — means "nothing
        // selected", which selectedness can now actually express.
        let chosen = usize::try_from(index)
            .ok()
            .filter(|i| *i < options.len())
            .map(|i| options[i]);
        if let Some(sel) = self.find_webcore_for_layout_mut(select) {
            crate::html::forms::for_each_option_mut(sel, &mut |option, _| {
                option.selectedness = Some(option.node_id) == chosen;
                option.dirty_selectedness = true;
            });
            sel.layout.layout_dirty = true;
        }
        // The control painter reads selectedness directly. `option:checked`
        // is a selector, so this is a style change too.
        self.style_dirty = true;
    }

    /// `element.value` — which means three different things, exactly as HTML
    /// says it does.
    ///
    /// A `<textarea>`'s value is its text content; a `<select>`'s is the VALUE
    /// OF ITS SELECTED OPTION (falling back to that option's label, per
    /// `option.value`); everything else reads the `value` attribute. webcore's
    /// `input_value` covers the first and last but answers a `<select>` from a
    /// `value` attribute a select does not have.
    pub fn value(&self, id: u32) -> String {
        if id == 0 {
            return String::new();
        }
        let Some(node) = self.find_webcore(id) else {
            return String::new();
        };
        let tag = node.tag.clone();
        let input_mode = crate::html::forms::value_mode(node);
        match tag.as_str() {
            // The VALUE, which is the raw value once anything has set it and
            // the child text (the default value) until then.
            "textarea" => self
                .find_webcore(id)
                .map(crate::types::input_value)
                .unwrap_or_default(),
            "select" => self
                .find_webcore(id)
                .map(crate::html::forms::select_value)
                .unwrap_or_default(),
            // ⛔ WHICH MODE the `value` IDL attribute is in decides where to
            // read from (HTML §4.10.5.4). A checkbox's value is its `value`
            // ATTRIBUTE, defaulting to `"on"` — its STATE is checkedness. Only
            // a mode-`Value` control holds a value of its own.
            "input" if input_mode != crate::html::forms::ValueMode::Value => {
                match self.get_attribute(id, "value") {
                    Some(v) => v,
                    None if input_mode == crate::html::forms::ValueMode::DefaultOn => {
                        "on".to_string()
                    }
                    None => String::new(),
                }
            }
            // Everything else answers with its VALUE. Reading the `value`
            // ATTRIBUTE here made `input.value` report the author's default
            // rather than what the control holds — so a field the user had
            // typed into read back empty.
            _ => self
                .find_webcore(id)
                .map(crate::types::input_value)
                .unwrap_or_default(),
        }
    }

    /// `element.value = v`, the setter half of the above.
    pub fn set_value(&mut self, id: u32, value: &str) {
        if id == 0 {
            return;
        }
        let tag = self
            .find_webcore(id)
            .map(|n| n.tag.clone())
            .unwrap_or_default();
        match tag.as_str() {
            // The IDL setter sets the VALUE and raises the dirty value flag
            // (HTML §4.10.5.4) — it does not rewrite the markup, which is what
            // `set_text_content` and `set_attribute` were doing here. A reset
            // after a programmatic write used to restore the written value.
            "textarea" => self.set_control_value(id, value),
            // Assigning to `select.value` selects the option WITH that value —
            // it does not store a string. An unmatched value selects nothing.
            "select" => {
                let options = self.option_ids(id);
                let found = options.iter().position(|o| {
                    let v = self
                        .get_attribute(*o, "value")
                        .unwrap_or_else(|| self.text_content(*o).trim().to_string());
                    v == value
                });
                self.set_selected_index(id, found.map_or(-1, |i| i as i32));
            }
            _ => self.set_control_value(id, value),
        }
    }

    /// The `value` IDL setter, per the control's MODE (HTML §4.10.5.4).
    ///
    /// ⛔ Only mode `Value` writes the value state. A checkbox, a radio and a
    /// button write the `value` CONTENT ATTRIBUTE — that attribute IS their
    /// value, so routing them through the state made `checkbox.value = "true"`
    /// read back as `"on"`.
    fn set_control_value(&mut self, id: u32, value: &str) {
        let mode = match self.find_webcore(id) {
            Some(n) => crate::html::forms::value_mode(n),
            None => return,
        };
        // "If the new value is different from the old, move the text entry
        // cursor to the end and unselect" (HTML §4.10.5.4). Assigning the SAME
        // string leaves the selection where it was — measured both ways:
        // a (2,4) selection survives `value = "abcdef"` on a value that already
        // reads `"abcdef"`, and collapses to `[6,6]` when it does not.
        let previous_value = self.value(id);
        let value_changed = previous_value != value;
        if mode != crate::html::forms::ValueMode::Value {
            self.set_attribute(id, "value", value);
            return;
        }
        // Capture before dirty_value changes: assigning the same value can
        // change user-validity selectors. Keep the conservative finish path.
        // Already-global/unstaged documents retain the old invalidation path
        // without paying for a native-state probe that cannot replace it.
        let change = (!self.style_dirty && self.viewport_w > 0.0).then(||
            crate::css::capture_native_state_change_with_targets(
                self, crate::css::NativeSelectorState::Value, &[id]));
        if let Some(node) = self.find_webcore_for_layout_mut(id) {
            node.value_state = Some(value.to_string());
            node.dirty_value = true;
            node.layout.layout_dirty = true;
            // "Invoke the value sanitization algorithm, if the element's type
            // attribute's current state defines one" — a range assigned an
            // off-step number snaps, exactly as it does from the markup.
            let sanitized = crate::html::forms::sanitize_input_value(node, value);
            if let Some(v) = sanitized {
                node.value_state = Some(v);
            }
        }
        if value_changed {
            let end = self.value(id).chars().count();
            if let Some(node) = self.find_webcore_mut(id) {
                node.input_cursor = end;
                node.input_sel_anchor = end;
                node.input_sel_direction = crate::types::SelectionDirection::None;
            }
        }
        if previous_value != self.value(id) {
            self.mark_font_usage_changed_for_node(id);
        }
        if let Some(change) = change {
            crate::css::finish_native_state_change(self, change);
        } else {
            self.style_dirty = true;
        }
    }
}

#[cfg(test)]
mod value_mode_native_restyle_tests {
    use super::*;
    use crate::types::*;
    use std::sync::{Arc, Mutex};

    // Original setter, including its blanket invalidation, is the semantic oracle.
    fn original(doc: &mut Document, id: u32, value: &str) {
        let mode = match doc.find_webcore(id) {
            Some(node) => crate::html::forms::value_mode(node), None => return,
        };
        let previous_value = doc.value(id);
        let value_changed = previous_value != value;
        if mode != crate::html::forms::ValueMode::Value {
            doc.set_attribute(id, "value", value);
            return;
        }
        if let Some(node) = doc.find_webcore_mut(id) {
            node.value_state = Some(value.to_string());
            node.dirty_value = true;
            node.layout.layout_dirty = true;
            if let Some(sanitized) = crate::html::forms::sanitize_input_value(node, value) {
                node.value_state = Some(sanitized);
            }
        }
        if value_changed {
            let end = doc.value(id).chars().count();
            if let Some(node) = doc.find_webcore_mut(id) {
                node.input_cursor = end;
                node.input_sel_anchor = end;
                node.input_sel_direction = SelectionDirection::None;
            }
        }
        if previous_value != doc.value(id) { doc.mark_font_usage_changed_for_node(id); }
        doc.style_dirty = true;
    }

    fn assert_state(actual: &Document, expected: &Document, id: u32) {
        assert_eq!(actual.value(id), expected.value(id));
        let (a, b) = (actual.find_webcore(id).unwrap(), expected.find_webcore(id).unwrap());
        assert_eq!(a.attributes, b.attributes);
        assert_eq!(a.value_state, b.value_state);
        assert_eq!((a.dirty_value, a.input_cursor, a.input_sel_anchor, a.input_sel_direction),
            (b.dirty_value, b.input_cursor, b.input_sel_anchor, b.input_sel_direction));
        assert_eq!(a.layout.layout_dirty, b.layout.layout_dirty);
        assert_eq!(actual.font_usage_generation, expected.font_usage_generation);
        assert_eq!(actual.font_usage_changed_nodes, expected.font_usage_changed_nodes);
    }
    fn assert_tree(actual: &WebCore, expected: &WebCore) {
        assert_eq!((actual.node_id, &actual.tag, &actual.text), (expected.node_id, &expected.tag, &expected.text));
        assert!(actual.style == expected.style, "computed style of node {}", actual.node_id);
        assert_eq!((actual.layout.content_rect, actual.layout.padding_rect, actual.layout.border_rect,
            actual.layout.margin_rect, actual.layout.baseline.to_bits()),
            (expected.layout.content_rect, expected.layout.padding_rect, expected.layout.border_rect,
                expected.layout.margin_rect, expected.layout.baseline.to_bits()), "geometry of node {}", actual.node_id);
        assert_eq!((actual.layout.scroll_width, actual.layout.scroll_height, &actual.layout.box_fragments),
            (expected.layout.scroll_width, expected.layout.scroll_height, &expected.layout.box_fragments));
        assert_eq!(actual.layout.line_cache.len(), expected.layout.line_cache.len());
        for (a, b) in actual.layout.line_cache.iter().zip(&expected.layout.line_cache) {
            assert_eq!((a.text_start, a.text_length), (b.text_start, b.text_length));
            assert_eq!([a.x, a.y, a.width, a.height, a.ascent, a.descent].map(f32::to_bits),
                [b.x, b.y, b.width, b.height, b.ascent, b.descent].map(f32::to_bits));
            assert_eq!(a.char_x, b.char_x);
        }
        assert_eq!(actual.children.len(), expected.children.len());
        for (a, b) in actual.children.iter().zip(&expected.children) { assert_tree(a, b); }
    }

    #[test]
    fn value_mode_native_restyle_same_value_dirtiness_validity_selection_and_reset() {
        let source = "<style>input:user-valid{color:green}input:user-invalid{color:red}section:has(input:user-valid)>span{padding:5px}input:user-valid+span{background:blue}</style><form id=form><section><input id=edit required value=abcdef><span>State</span></section></form>";
        let mut doc = crate::parse_html(source);
        let mut expected = crate::parse_html(source);
        let mut engine = crate::layout::LayoutEngine::new();
        let mut full = crate::layout::LayoutEngine::new();
        engine.layout(&mut doc, 320.0); full.layout(&mut expected, 320.0);
        let id = doc.get_element_by_id("edit").unwrap();
        assert!(!doc.find_webcore(id).unwrap().dirty_value);
        doc.set_selection_range(id, 1, 4, Some("backward"));
        expected.set_selection_range(id, 1, 4, Some("backward"));
        let fonts = doc.font_usage_generation;
        doc.set_value(id, "abcdef"); original(&mut expected, id, "abcdef");
        assert_state(&doc, &expected, id);
        assert!(!doc.style_dirty, "ordinary mode-Value assignment must not request global restyling");
        assert!(doc.native_state_dirty, "first same-value assignment changes dirty/user-validity state");
        assert!(doc.find_webcore(id).unwrap().layout.layout_dirty, "retain original layout dirtiness");
        assert_eq!(doc.font_usage_generation, fonts);
        assert_eq!((doc.selection_start(id), doc.selection_end(id), doc.selection_direction(id)),
            (Some(1), Some(4), Some("backward")));
        engine.layout(&mut doc, 320.0); full.layout(&mut expected, 320.0);
        assert_tree(&doc.root, &expected.root);
        assert!(doc.query_selector_all("input:user-valid").contains(&id));
        for value in ["", "\u{754c}\nvalue", "abcdef"] {
            doc.set_value(id, value); original(&mut expected, id, value);
            assert_state(&doc, &expected, id);
            engine.layout(&mut doc, 320.0); full.layout(&mut expected, 320.0);
            assert_tree(&doc.root, &expected.root);
        }
        let form = doc.get_element_by_id("form").unwrap();
        crate::types::reset_form(&mut doc.root, form);
        crate::types::reset_form(&mut expected.root, form);
        doc.style_dirty = true; expected.style_dirty = true;
        engine.layout(&mut doc, 320.0); full.layout(&mut expected, 320.0);
        assert_state(&doc, &expected, id);
        assert_eq!(doc.value(id), "abcdef");
        assert!(!doc.find_webcore(id).unwrap().dirty_value);
        assert_tree(&doc.root, &expected.root);
    }

    #[test]
    fn value_mode_native_restyle_sanitization_geometry_control_pixels_dpr_1_2() {
        for scale in [1.0, 2.0] {
            for control in [
                "<input id=edit value=abc placeholder=Prompt required>",
                "<input id=edit type=number min=0 max=10 value=2>",
                "<input id=edit type=range min=0 max=100 step=20 value=50>",
                "<input id=edit type=date value=2026-01-02>",
                "<textarea id=edit>original\ntext</textarea>",
                "<textarea id=edit style='writing-mode:vertical-rl'>original</textarea>",
                "<input id=edit style='field-sizing:content;width:auto' placeholder=Prompt>",
            ] {
                let source = format!("<style>body{{margin:0;background:white;font-family:'Rune Cache Fixture'}}\
                    #edit{{width:120px;height:40px}}#edit:placeholder-shown{{color:red}}\
                    form:invalid>.status{{background:yellow}}section:has(#edit:invalid)>.status{{padding:3px}}\
                    #edit:user-valid~.status{{color:green}}.status:nth-child(2 of :is(:invalid,.status)){{border:1px solid blue}}\
                    </style><form><section>{control}<span class=status>Status</span></section></form><aside>Unrelated</aside>");
                let run = |old| {
                    let mut renderer = crate::Renderer::from_font_system(crate::layout::inline_layout::cache_test_font_system(false));
                    let mut doc = crate::parse_html(&source);
                    let mut engine = crate::layout::LayoutEngine::new();
                    engine.font_system = Some(&mut renderer.font_system);
                    engine.scale = scale; engine.viewport_h = 200.0;
                    engine.layout(&mut doc, 320.0);
                    let id = doc.get_element_by_id("edit").unwrap();
                    let mut snapshots = Vec::new();
                    for value in ["", "\u{754c}\nvalue", "abc", "abc\n", "51", "2026-02-03"] {
                        if old { original(&mut doc, id, value); } else { doc.set_value(id, value); }
                        let state = (doc.value(id), doc.find_webcore(id).unwrap().dirty_value,
                            doc.find_webcore(id).unwrap().input_cursor, doc.find_webcore(id).unwrap().input_sel_anchor,
                            doc.find_webcore(id).unwrap().input_sel_direction, doc.font_usage_generation,
                            doc.font_usage_changed_nodes.clone());
                        engine.layout(&mut doc, 320.0);
                        renderer.invalidate_display_list();
                        let mut pixels = tiny_skia::Pixmap::new((320.0 * scale) as u32, (200.0 * scale) as u32).unwrap();
                        renderer.render(&mut doc, &mut pixels, scale);
                        snapshots.push((state, doc.root.clone(), pixels.data().to_vec()));
                    }
                    snapshots
                };
                let actual = run(false); let expected = run(true);
                for (phase, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
                    assert_eq!(actual.0, expected.0, "DPR={scale} control={control} phase={phase}");
                    assert_tree(&actual.1, &expected.1);
                    assert!(actual.2 == expected.2, "DPR={scale} control={control} phase={phase} first differing byte={:?}",
                        actual.2.iter().zip(&expected.2).position(|(a, b)| a != b));
                }
            }
        }
    }

    #[test]
    fn value_mode_native_restyle_pending_global_scoped_shadow_and_attribute_modes() {
        for css in ["", "@scope (section){input:blank{color:red}}", "@container(min-width:1px){input:blank{color:red}}"] {
            let mut doc = crate::parse_html(&format!("<style>{css}</style><section><input id=edit value=abc></section>"));
            let mut engine = crate::layout::LayoutEngine::new(); engine.layout(&mut doc, 320.0);
            let id = doc.get_element_by_id("edit").unwrap();
            doc.style_dirty = true; doc.native_state_dirty = true;
            doc.native_state_geometry_reusable = false;
            doc.set_value(id, "abc");
            assert!(doc.style_dirty && doc.native_state_dirty);
            assert!(!doc.native_state_geometry_reusable);
            assert!(doc.find_webcore(id).unwrap().layout.layout_dirty);
        }
        let mut doc = crate::parse_html("<input id=edit><div id=host><template shadowrootmode=closed><slot></slot></template></div>");
        crate::layout::LayoutEngine::new().layout(&mut doc, 320.0);
        let id = doc.get_element_by_id("edit").unwrap(); doc.set_value(id, "changed");
        assert!(doc.style_dirty, "existing scoped shadow fallback");
        for kind in ["checkbox", "radio", "hidden", "submit", "button", "file"] {
            let source = format!("<input id=edit type={kind} value=old>");
            let mut actual = crate::parse_html(&source); let mut expected = crate::parse_html(&source);
            let id = actual.get_element_by_id("edit").unwrap();
            actual.set_value(id, "new"); original(&mut expected, id, "new");
            assert_state(&actual, &expected, id);
            assert_eq!(actual.get_attribute(id, "value"), Some("new".into()));
            assert!(actual.style_dirty, "attribute mode still delegates to set_attribute");
        }
    }

    #[test]
    fn value_mode_native_restyle_idl_is_quiet_and_preserves_custom_attribute_reactions() {
        struct Definition(Arc<Mutex<Vec<String>>>);
        impl CustomElement for Definition {
            fn observed_attributes(&self) -> &[&str] { &["value"] }
            fn attribute_changed_callback(&self, _doc: &mut Document, _id: u32,
                _name: &str, old: Option<&str>, new: Option<&str>) {
                self.0.lock().unwrap().push(format!("{old:?}->{new:?}"));
            }
        }
        let mut doc = crate::parse_html("<input id=edit value=old><x-value id=custom value=original></x-value>");
        let log = Arc::new(Mutex::new(Vec::new()));
        doc.define_custom_element("x-value", Definition(log.clone())).unwrap();
        crate::layout::LayoutEngine::new().layout(&mut doc, 320.0);
        log.lock().unwrap().clear();
        let id = doc.get_element_by_id("edit").unwrap();
        let custom = doc.get_element_by_id("custom").unwrap();
        for kind in ["input", "change"] {
            let log = log.clone();
            doc.add_event_listener(id, kind, Box::new(move |_, _| log.lock().unwrap().push(kind.into())),
                crate::dom::events::ListenerOptions::capture(false));
        }
        let forms = log.clone();
        doc.on_form_event = Some(Box::new(move |_| forms.lock().unwrap().push("host".into())));
        doc.set_value(id, "new"); doc.set_value(custom, "live value");
        assert!(log.lock().unwrap().is_empty(), "IDL writes must not dispatch/pump callbacks");
        assert_eq!(doc.get_attribute(custom, "value"), Some("original".into()));
        doc.set_attribute(custom, "value", "attribute");
        assert_eq!(*log.lock().unwrap(), vec!["Some(\"original\")->Some(\"attribute\")".to_string()]);
    }
}

#[cfg(test)]
mod font_demand_tests {
    #[test]
    fn control_value_font_demand_tracks_sanitized_changes_only() {
        let mut doc = crate::parse_html("<input id=edit value=abc>");
        let id = doc.get_element_by_id("edit").unwrap();
        let generation = doc.font_usage_generation;
        doc.set_value(id, "abc");
        assert_eq!(doc.font_usage_generation, generation);
        doc.set_value(id, "界");
        assert_eq!(doc.font_usage_generation, generation + 1);
        doc.set_value(id, "界\n");
        assert_eq!(doc.value(id), "界");
        assert_eq!(doc.font_usage_generation, generation + 1);
    }
}
