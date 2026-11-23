//! The form-control runtime: clicking a control, collecting and encoding a
//! form's data, and resetting it.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

impl Document {
    /// Runs local defaults after an accepted click; navigation stays with the browser.
    pub(crate) fn activate_control_click(&mut self, target: u32) -> bool {
        let effective = if self.get_node(target).is_some_and(is_direct_form_control) {
            target
        } else {
            form_click_effective_target(&self.root, target).unwrap_or(target)
        };
        let control = if self.get_node(effective).is_some_and(|node| node.tag == "label") {
            find_label_control_id(&self.root, effective).unwrap_or(effective)
        } else { effective };
        let native_checked = self.get_node(control).is_some_and(|node| node.tag == "input"
            && matches!(normalize_input_type(node.attributes.get("type").map(String::as_str)
                .unwrap_or("text")).as_str(), "checkbox" | "radio"));
        let cursor_only = self.get_node(control).is_some_and(|node| node.tag == "input"
            && (is_text_input(node) || normalize_input_type(node.attributes.get("type")
                .map(String::as_str).unwrap_or("text")) == "text"));
        let state_change = native_checked.then(||
            crate::css::capture_native_state_change(self, crate::css::NativeSelectorState::Checked));
        let was_checked = self.checked(control);
        let form_click = handle_form_click_resolved(&mut self.root, control, &mut self.on_form_event);
        if form_click.is_none() {
            self.fire_element_click(target);
        }
        let changed = form_click.unwrap_or(false);
        if changed {
            if let Some(change) = state_change {
                crate::css::finish_native_state_change(self, change);
            } else if !cursor_only {
                self.style_dirty = true;
            }
        }
        if native_checked && was_checked != self.checked(control) {
            for event_type in ["input", "change"] {
                let mut event = crate::dom::events::DomEvent::new(event_type, control);
                event.composed = event_type == "input";
                self.dispatch_dom_event(&mut event);
            }
        }
        let source = find_form_parent_id(&self.root, target);
        self.activate_dialog_command(source)
            || self.activate_popover_target(source)
            || self.activate_summary(target)
            || changed
    }

    fn activate_summary(&mut self, target: u32) -> bool {
        let Some(details) = self.summary_details(target) else { return false };
        if self.has_attribute(details, "open") {
            self.remove_attribute(details, "open");
        } else {
            self.set_attribute(details, "open", "");
        }
        true
    }
}

/// Returns true if `node` is a focusable element (native or via tabindex/contenteditable).
/// tabindex=-1 elements return true (focusable by script/click) but are excluded from
/// the *tab* order by `collect_focusable_ordered`.
/// Handle a click on a form element: toggle checkbox, select radio, fire form events.
/// Returns Some(true) if a redraw is needed, Some(false) if handled but no redraw, None if not a form element.
pub fn handle_form_click(
    root: &mut WebCore,
    target: u32,
    callback: &mut Option<FormEventCallback>,
) -> Option<bool> {
    let effective = form_click_effective_target(root, target)?;
    let control = if find_node(root, effective)?.tag == "label" {
        find_label_control_id(root, effective)?
    } else { effective };
    handle_form_click_resolved(root, control, callback)
}

fn handle_form_click_resolved(
    root: &mut WebCore,
    target: u32,
    callback: &mut Option<FormEventCallback>,
) -> Option<bool> {
    // Find a node by node_id in the tree (immutable)
    fn find_ref<'a>(node: &'a WebCore, t: u32) -> Option<&'a WebCore> {
        if node.node_id == t {
            return Some(node);
        }
        for child in &node.children {
            if let Some(found) = find_ref(child, t) {
                return Some(found);
            }
        }
        None
    }
    // Find a node by node_id in the tree (mutable)
    fn find_mut<'a>(node: &'a mut WebCore, t: u32) -> Option<&'a mut WebCore> {
        if node.node_id == t {
            return Some(node);
        }
        for child in &mut node.children {
            if let Some(found) = find_mut(child, t) {
                return Some(found);
            }
        }
        None
    }
    // Disabled elements don't respond to clicks, including controls disabled
    // by a containing fieldset except through its first legend.
    let target_node = find_ref(root, target)?;
    if is_actually_disabled(root, target) {
        return None;
    }

    // Read target info before mutation
    let (tag, input_type, name, id, value) = {
        let tag = target_node.tag.clone();
        let input_type = normalize_input_type(
            target_node
                .attributes
                .get("type")
                .map(|ty| ty.as_str())
                .unwrap_or("text"),
        );
        let name = target_node
            .attributes
            .get("name")
            .cloned()
            .unwrap_or_default();
        let id = target_node
            .attributes
            .get("id")
            .cloned()
            .unwrap_or_default();
        let value = target_node
            .attributes
            .get("value")
            .cloned()
            .unwrap_or_default();
        (tag, input_type, name, id, value)
    };

    match tag.as_str() {
        "input" => {
            match input_type.as_str() {
                "checkbox" => {
                    let node = find_mut(root, target)?;
                    // **A click changes STATE, not markup** (HTML §4.10.5.3).
                    // This used to add and remove the `checked` ATTRIBUTE, so
                    // ticking a box edited the document and
                    // `getAttribute("checked")` answered the user's last click
                    // instead of the author's default.
                    let was_checked = node.checkedness;
                    node.checkedness = !was_checked;
                    // "must be set to true whenever the user interacts with the
                    // control in a way that changes the checkedness."
                    node.dirty_checked = true;
                    let new_checked = !was_checked;
                    if let Some(cb) = callback {
                        cb(&FormEvent {
                            tag: tag.clone(),
                            id,
                            name,
                            kind: FormEventKind::Toggle(new_checked),
                            element: target,
                        });
                    }
                    Some(true)
                }
                "radio" => {
                    // Uncheck other radios with the same name, check this one
                    if !name.is_empty() {
                        let owner = form_owner_id(root, target);
                        let same_owner_ids = radio_ids_with_owner(root, owner);
                        fn uncheck_radios_by_id(
                            node: &mut WebCore,
                            name: &str,
                            ids: &HashSet<u32>,
                            except_id: u32,
                        ) {
                            if ids.contains(&node.node_id)
                                && node.attributes.get("name").map(|s| s.as_str()) == Some(name)
                                && node.node_id != except_id
                            {
                                node.checkedness = false;
                                node.dirty_checked = true;
                            }
                            for child in &mut node.children {
                                uncheck_radios_by_id(child, name, ids, except_id);
                            }
                        }
                        uncheck_radios_by_id(root, &name, &same_owner_ids, target);
                    }
                    let node = find_mut(root, target)?;
                    node.checkedness = true;
                    node.dirty_checked = true;
                    if let Some(cb) = callback {
                        cb(&FormEvent {
                            tag: tag.clone(),
                            id,
                            name,
                            kind: FormEventKind::Change(value),
                            element: target,
                        });
                    }
                    Some(true)
                }
                "submit" | "button" | "reset" | "image" => {
                    // Reset button: reset the parent form
                    if input_type == "reset" {
                        if let Some(form_id) = form_owner_id(root, target) {
                            reset_form(root, form_id);
                        }
                    }
                    if let Some(cb) = callback {
                        cb(&FormEvent {
                            tag: tag.clone(),
                            id,
                            name,
                            kind: FormEventKind::Click(value),
                            element: target,
                        });
                        if matches!(input_type.as_str(), "submit" | "image")
                            && form_owner_id(root, target).is_some()
                        {
                            let action = submitter_form_action(root, target);
                            cb(&FormEvent {
                                tag: "form".into(),
                                id: String::new(),
                                name: String::new(),
                                kind: FormEventKind::Submit(action),
                                element: target,
                            });
                        }
                    }
                    Some(input_type == "reset")
                }
                "text" | "password" | "email" | "search" | "url" | "tel" | "number" | "date"
                | "month" | "week" | "time" | "datetime-local" => {
                    // Text input clicked — set cursor to end of value
                    let node = find_mut(root, target)?;
                    let len = input_value(node).chars().count();
                    node.input_cursor = len;
                    node.input_sel_anchor = len;
                    Some(true)
                }
                "hidden" => None,
                "range" | "color" | "file" => None,
                _ => {
                    // Unknown input types are in the Text state.
                    let node = find_mut(root, target)?;
                    let len = input_value(node).chars().count();
                    node.input_cursor = len;
                    node.input_sel_anchor = len;
                    Some(true)
                }
            }
        }
        "button" => {
            let target_node2 = find_ref(root, target);
            let btn_type = normalize_button_type(
                target_node2
                    .and_then(|n| n.attributes.get("type").cloned())
                    .as_deref()
                    .unwrap_or("submit"),
            );
            if let Some(cb) = callback {
                let text = target_node2.map(|n| n.text.clone()).unwrap_or_default();
                cb(&FormEvent {
                    tag: tag.clone(),
                    id: id.clone(),
                    name: name.clone(),
                    kind: FormEventKind::Click(if value.is_empty() {
                        text
                    } else {
                        value.clone()
                    }),
                    element: target,
                });
                // Submit buttons trigger form submission only when they have a
                // form owner. A standalone demo toolbar `<button>` still has
                // a missing-value default type of submit, but it has no form
                // to submit and must not navigate the current document.
                if btn_type == "submit" && form_owner_id(root, target).is_some() {
                    let action = submitter_form_action(root, target);
                    cb(&FormEvent {
                        tag: "form".into(),
                        id: String::new(),
                        name: String::new(),
                        kind: FormEventKind::Submit(action),
                        element: target,
                    });
                }
            }
            // Reset buttons reset the form
            if btn_type == "reset" {
                if let Some(fid) = form_owner_id(root, target) {
                    reset_form(root, fid);
                }
            }
            Some(btn_type == "reset") // redraw if reset
        }
        // ⛔ `<select>` and `<input type=range>` are both absent on purpose:
        // where the click LANDED decides what they do, and this function is
        // handed a target without a point. Both live in `process_mouse_event`,
        // which has `doc_pt` — a list box picks a row, a range picks a value
        // along its track, and a drop-down opens its popup.
        "select" => None,
        _ => None,
    }
}

fn is_direct_form_control(node: &WebCore) -> bool {
    matches!(node.tag.as_str(), "input" | "select" | "textarea" | "button")
}

pub(super) fn is_interactive_click_descendant(node: &WebCore) -> bool {
    match node.tag.as_str() {
        "button" | "details" | "embed" | "iframe" | "label" | "select" | "textarea" => true,
        "a" => node.attributes.contains_key("href"),
        "audio" | "video" => node.attributes.contains_key("controls"),
        "img" | "object" => node.attributes.contains_key("usemap"),
        "input" => normalize_input_type(node.attributes.get("type")
            .map(String::as_str).unwrap_or("text")) != "hidden",
        _ => false,
    }
}

#[cfg(test)]
thread_local! {
    static LABEL_ANCESTRY_SEARCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static LABEL_ASSOCIATION_SEARCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn form_click_effective_target(root: &WebCore, target: u32) -> Option<u32> {
    let node = find_node(root, target)?;
    if is_direct_form_control(node) { return Some(target); }
    #[cfg(test)]
    LABEL_ANCESTRY_SEARCHES.with(|count| count.set(count.get() + 1));
    enum Search {
        Missing,
        Pending,
        Label(u32),
        Interactive,
    }
    // Resolve the nearest label while unwinding the target's ancestry. Links
    // and other interactive descendants stop label forwarding, including text
    // and spans inside those descendants.
    fn search(node: &WebCore, target: u32) -> Search {
        let found = if node.node_id == target {
            Search::Pending
        } else {
            node.children.iter().map(|child| search(child, target))
                .find(|found| !matches!(found, Search::Missing))
                .unwrap_or(Search::Missing)
        };
        if matches!(found, Search::Pending) {
            if node.tag == "label" { Search::Label(node.node_id) }
            else if is_interactive_click_descendant(node) { Search::Interactive }
            else { Search::Pending }
        } else { found }
    }
    if let Search::Label(id) = search(root, target) { return Some(id); }
    if node.tag != "#text" { return Some(target); }
    fn parent(node: &WebCore, target: u32) -> Option<u32> {
        node.children.iter().find_map(|child| {
            if child.node_id == target { Some(node.node_id) }
            else { parent(child, target) }
        })
    }
    Some(parent(root, target).unwrap_or(target))
}

fn find_label_control_id(root: &WebCore, label_id: u32) -> Option<u32> {
    #[cfg(test)]
    LABEL_ASSOCIATION_SEARCHES.with(|count| count.set(count.get() + 1));
    fn is_labelable(node: &WebCore) -> bool {
        matches!(node.tag.as_str(), "button" | "input" | "meter" | "output"
            | "progress" | "select" | "textarea")
            && node.attributes.get("type").is_none_or(|ty| !ty.eq_ignore_ascii_case("hidden"))
    }
    fn find_by_html_id<'a>(node: &'a WebCore, id: &str) -> Option<&'a WebCore> {
        if node.attributes.get("id").is_some_and(|value| value == id) {
            return Some(node);
        }
        node.children.iter().find_map(|child| find_by_html_id(child, id))
    }
    fn first_labelable_descendant(node: &WebCore) -> Option<u32> {
        node.children.iter().find_map(|child| {
            if is_labelable(child) { Some(child.node_id) }
            else { first_labelable_descendant(child) }
        })
    }
    let label = find_node(root, label_id)?;
    if label.tag != "label" { return None; }
    if let Some(for_id) = label.attributes.get("for") {
        return find_by_html_id(root, for_id)
            .filter(|node| is_labelable(node)).map(|node| node.node_id);
    }
    first_labelable_descendant(label)
}

fn normalize_input_type(raw: &str) -> String {
    crate::html::forms::normalized_input_type(raw).to_string()
}

fn normalize_button_type(raw: &str) -> String {
    let ty = raw.trim().to_ascii_lowercase();
    match ty.as_str() {
        "button" | "reset" | "submit" => ty,
        _ => "submit".to_string(),
    }
}

fn form_associated(node: &WebCore) -> bool {
    matches!(
        node.tag.as_str(),
        "button" | "fieldset" | "input" | "object" | "output" | "select" | "textarea" | "img"
    )
}

fn listed_element(node: &WebCore) -> bool {
    matches!(
        node.tag.as_str(),
        "button" | "fieldset" | "input" | "object" | "output" | "select" | "textarea"
    )
}

fn find_node(root: &WebCore, target_id: u32) -> Option<&WebCore> {
    if root.node_id == target_id {
        return Some(root);
    }
    for child in &root.children {
        if let Some(found) = find_node(child, target_id) {
            return Some(found);
        }
    }
    None
}

fn find_node_mut(root: &mut WebCore, target_id: u32) -> Option<&mut WebCore> {
    if root.node_id == target_id {
        return Some(root);
    }
    for child in &mut root.children {
        if let Some(found) = find_node_mut(child, target_id) {
            return Some(found);
        }
    }
    None
}

fn find_by_html_id<'a>(root: &'a WebCore, html_id: &str) -> Option<&'a WebCore> {
    if root
        .attributes
        .get("id")
        .is_some_and(|value| value == html_id)
    {
        return Some(root);
    }
    for child in &root.children {
        if let Some(found) = find_by_html_id(child, html_id) {
            return Some(found);
        }
    }
    None
}

fn parent_id(root: &WebCore, target_id: u32) -> Option<u32> {
    for child in &root.children {
        if child.node_id == target_id {
            return Some(root.node_id);
        }
        if let Some(found) = parent_id(child, target_id) {
            return Some(found);
        }
    }
    None
}

fn ancestor_form_id(root: &WebCore, target_id: u32) -> Option<u32> {
    let mut cursor = parent_id(root, target_id);
    while let Some(id) = cursor {
        let node = find_node(root, id)?;
        if node.tag == "form" {
            return Some(id);
        }
        cursor = parent_id(root, id);
    }
    None
}

pub fn form_owner_id(root: &WebCore, target_id: u32) -> Option<u32> {
    let node = find_node(root, target_id)?;
    if !form_associated(node) {
        return None;
    }
    if let Some(form_id) = node.attributes.get("form") {
        return find_by_html_id(root, form_id)
            .filter(|form| form.tag == "form")
            .map(|form| form.node_id);
    }
    ancestor_form_id(root, target_id)
}

pub(crate) fn is_submit_button(node: &WebCore) -> bool {
    let kind = node.attributes.get("type").map(String::as_str).unwrap_or("");
    match node.tag.as_str() {
        "button" => !kind.eq_ignore_ascii_case("button") && !kind.eq_ignore_ascii_case("reset"),
        "input" => kind.eq_ignore_ascii_case("submit") || kind.eq_ignore_ascii_case("image"),
        _ => false,
    }
}

/// The first owned submit button, including disabled buttons (HTML default button).
pub(crate) fn default_submit_button(root: &WebCore, form_id: u32) -> Option<u32> {
    let form = find_node(root, form_id).filter(|node| node.tag == "form")?;
    let explicit_id = form.attributes.get("id").filter(|id|
        !id.is_empty() && find_by_html_id(root, id).is_some_and(|node| node.node_id == form_id));
    let mut pending = vec![(root, None)];
    while let Some((node, inherited_owner)) = pending.pop() {
        let owner = if node.tag == "form" { Some(node.node_id) } else { inherited_owner };
        if is_submit_button(node) {
            let owned = match node.attributes.get("form") {
                Some(named) => explicit_id.is_some_and(|id| id == named),
                None => owner == Some(form_id),
            };
            if owned { return Some(node.node_id); }
        }
        pending.extend(node.children.iter().rev().map(|child| (child, owner)));
    }
    None
}

fn first_legend_child_id(fieldset: &WebCore) -> Option<u32> {
    fieldset
        .children
        .iter()
        .find(|child| child.tag == "legend")
        .map(|child| child.node_id)
}

pub(crate) fn is_actually_disabled(root: &WebCore, target_id: u32) -> bool {
    if find_node(root, target_id).is_some_and(|node| node.attributes.contains_key("disabled")) {
        return true;
    }
    let mut child_id = target_id;
    let mut cursor = parent_id(root, target_id);
    while let Some(id) = cursor {
        let Some(node) = find_node(root, id) else {
            return false;
        };
        if node.tag == "fieldset" && node.attributes.contains_key("disabled") {
            if first_legend_child_id(node) != Some(child_id) {
                return true;
            }
        }
        child_id = id;
        cursor = parent_id(root, id);
    }
    false
}

fn radio_ids_with_owner(root: &WebCore, owner: Option<u32>) -> HashSet<u32> {
    let mut ids = HashSet::new();
    fn walk(root: &WebCore, node: &WebCore, owner: Option<u32>, ids: &mut HashSet<u32>) {
        if node.tag == "input"
            && normalize_input_type(
                node.attributes
                    .get("type")
                    .map(|s| s.as_str())
                    .unwrap_or("text"),
            ) == "radio"
            && form_owner_id(root, node.node_id) == owner
        {
            ids.insert(node.node_id);
        }
        for child in &node.children {
            walk(root, child, owner, ids);
        }
    }
    walk(root, root, owner, &mut ids);
    ids
}

fn submitter_form_action(root: &WebCore, submitter_id: u32) -> String {
    if let Some(form) = find_node(root, submitter_id).filter(|node| node.tag == "form") {
        return form.attributes.get("action").cloned().unwrap_or_default();
    }
    let Some(form_id) = form_owner_id(root, submitter_id) else {
        return String::new();
    };
    if let Some(submitter) = find_node(root, submitter_id) {
        if let Some(action) = submitter.attributes.get("formaction") {
            return action.clone();
        }
    }
    find_node(root, form_id)
        .and_then(|form| form.attributes.get("action").cloned())
        .unwrap_or_default()
}

pub fn submitter_form_method(root: &WebCore, submitter_id: u32) -> String {
    let is_form = find_node(root, submitter_id).is_some_and(|node| node.tag == "form");
    let Some(form_id) = (if is_form {
        Some(submitter_id)
    } else {
        form_owner_id(root, submitter_id)
    }) else {
        return "get".to_string();
    };
    let raw = find_node(root, submitter_id)
        .filter(|_| !is_form)
        .and_then(|submitter| submitter.attributes.get("formmethod"))
        .or_else(|| find_node(root, form_id).and_then(|form| form.attributes.get("method")))
        .map(|method| method.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "get".to_string());
    match raw.as_str() {
        "post" | "dialog" => raw,
        _ => "get".to_string(),
    }
}

/// Find the form element parent of a target (walks up from #text to select/input/button).
pub(crate) fn find_form_parent_id(root: &WebCore, target_id: u32) -> u32 {
    fn find_ref<'a>(node: &'a WebCore, t: u32) -> Option<&'a WebCore> {
        if node.node_id == t {
            return Some(node);
        }
        for child in &node.children {
            if let Some(f) = find_ref(child, t) {
                return Some(f);
            }
        }
        None
    }
    if let Some(node) = find_ref(root, target_id) {
        if matches!(
            node.tag.as_str(),
            "input" | "select" | "textarea" | "button"
        ) {
            return target_id;
        }
    }
    // Walk tree to find parent
    fn walk(node: &WebCore, target_id: u32) -> Option<u32> {
        for child in &node.children {
            if child.node_id == target_id {
                if matches!(
                    node.tag.as_str(),
                    "input" | "select" | "textarea" | "button" | "label"
                ) {
                    return Some(node.node_id);
                }
            }
            if let Some(p) = walk(child, target_id) {
                return Some(p);
            }
        }
        None
    }
    walk(root, target_id).unwrap_or(target_id)
}

/// Find the action URL of a submitter's form owner.
pub fn find_parent_form_action(root: &WebCore, target_id: u32) -> String {
    submitter_form_action(root, target_id)
}

/// **Constructing the entry list** (HTML §4.10.21.4) for a `<form>`.
///
/// A LIST of name/value entries in tree order, not a map. HTML appends one
/// entry per contributing control and never says two entries may not share a
/// name — which is the whole shape of a `multiple` select and of a checkbox
/// group, both of which submit several values under one name. Returned as a
/// map, the last write silently won and every value but one vanished at the
/// point of submission, where nothing downstream could tell it had happened.
///
/// The rules each control follows, and where each one is written, stay exactly
/// where they were; this is only the container being able to hold the answer.
/// - Text/password/hidden/email/…: the control's VALUE, not its attribute
/// - Checkbox / radio: only when checked; `"on"` when no value is given
/// - Select: one entry per selected, non-disabled option
/// - Textarea: its value
/// - Disabled elements, and everything inside them, contribute nothing
/// - Elements without a name contribute nothing
pub fn collect_form_data(form: &WebCore) -> Vec<(String, String)> {
    let mut data = Vec::new();
    collect_form_data_inner(form, form, &mut data);
    data
}

pub fn collect_form_data_for_form(root: &WebCore, form_id: u32) -> Vec<(String, String)> {
    collect_form_data_with_submitter(root, form_id, None)
}

#[derive(Clone, Copy)]
pub struct FormSubmitter {
    pub node_id: u32,
    pub image_coordinates: (u32, u32),
}

pub fn collect_form_data_with_submitter(
    root: &WebCore,
    form_id: u32,
    submitter: Option<FormSubmitter>,
) -> Vec<(String, String)> {
    let submitter = submitter.filter(|submitter| {
        form_owner_id(root, submitter.node_id) == Some(form_id)
            && !is_actually_disabled(root, submitter.node_id)
    });
    let mut data = Vec::new();
    let mut seen = HashSet::new();
    collect_owned_form_data(root, root, form_id, &mut seen, &mut data, submitter);
    collect_following_orphan_form_data(root, form_id, &mut seen, &mut data, submitter);
    data
}

fn collect_owned_form_data(
    root: &WebCore,
    node: &WebCore,
    form_id: u32,
    seen: &mut HashSet<u32>,
    data: &mut Vec<(String, String)>,
    submitter: Option<FormSubmitter>,
) {
    if (listed_element(node) || submitter.is_some_and(|s| s.node_id == node.node_id))
        && !seen.contains(&node.node_id)
        && form_owner_id(root, node.node_id) == Some(form_id)
        && !is_actually_disabled(root, node.node_id)
    {
        seen.insert(node.node_id);
        append_submission_control(node, data, submitter);
    }
    for child in &node.children {
        collect_owned_form_data(root, child, form_id, seen, data, submitter);
    }
}

fn collect_following_orphan_form_data(
    root: &WebCore,
    form_id: u32,
    seen: &mut HashSet<u32>,
    data: &mut Vec<(String, String)>,
    submitter: Option<FormSubmitter>,
) {
    fn walk(
        root: &WebCore,
        node: &WebCore,
        form_id: u32,
        after_form: &mut bool,
        seen: &mut HashSet<u32>,
        data: &mut Vec<(String, String)>,
        submitter: Option<FormSubmitter>,
    ) {
        if node.node_id == form_id {
            *after_form = true;
        } else if *after_form && node.tag == "form" {
            *after_form = false;
        } else if *after_form
            && (listed_element(node) || submitter.is_some_and(|s| s.node_id == node.node_id))
            && !seen.contains(&node.node_id)
            && node.attributes.get("form").is_none()
            && ancestor_form_id(root, node.node_id).is_none()
            && !is_actually_disabled(root, node.node_id)
        {
            seen.insert(node.node_id);
            append_submission_control(node, data, submitter);
        }

        for child in &node.children {
            walk(root, child, form_id, after_form, seen, data, submitter);
        }
    }

    let mut after_form = false;
    walk(root, root, form_id, &mut after_form, seen, data, submitter);
}

fn append_submission_control(
    node: &WebCore,
    data: &mut Vec<(String, String)>,
    submitter: Option<FormSubmitter>,
) {
    if let Some(submitter) = submitter.filter(|s| s.node_id == node.node_id) {
        let raw_type =
            node.attributes
                .get("type")
                .map(String::as_str)
                .unwrap_or(if node.tag == "button" {
                    "submit"
                } else {
                    "text"
                });
        let input_type = if node.tag == "button" {
            normalize_button_type(raw_type)
        } else {
            normalize_input_type(raw_type)
        };
        let name = node
            .attributes
            .get("name")
            .map(String::as_str)
            .unwrap_or("");
        if node.tag == "input" && input_type == "image" {
            let prefix = if name.is_empty() {
                String::new()
            } else {
                format!("{name}.")
            };
            data.push((
                format!("{prefix}x"),
                submitter.image_coordinates.0.to_string(),
            ));
            data.push((
                format!("{prefix}y"),
                submitter.image_coordinates.1.to_string(),
            ));
            return;
        }
        if matches!(node.tag.as_str(), "button" | "input")
            && input_type == "submit"
            && !name.is_empty()
        {
            data.push((
                name.to_owned(),
                node.attributes.get("value").cloned().unwrap_or_default(),
            ));
            return;
        }
    }
    append_successful_control(node, data);
}

fn collect_form_data_inner(node: &WebCore, root: &WebCore, data: &mut Vec<(String, String)>) {
    if listed_element(node) && !is_actually_disabled(root, node.node_id) {
        append_successful_control(node, data);
    }
    for child in &node.children {
        collect_form_data_inner(child, root, data);
    }
}

fn append_successful_control(node: &WebCore, data: &mut Vec<(String, String)>) {
    if matches!(
        node.tag.as_str(),
        "button" | "fieldset" | "object" | "output"
    ) {
        return;
    }
    let name = match node.attributes.get("name") {
        Some(n) if !n.is_empty() => n.clone(),
        _ => return,
    };
    match node.tag.as_str() {
        "input" => {
            let input_type = normalize_input_type(
                node.attributes
                    .get("type")
                    .map(|s| s.as_str())
                    .unwrap_or("text"),
            );
            match input_type.as_str() {
                "checkbox" => {
                    // What gets SUBMITTED is the current checkedness, not the
                    // author's default — a box the user unticked must not be
                    // in the form data because the markup still says `checked`.
                    if node.checkedness {
                        let val = node
                            .attributes
                            .get("value")
                            .cloned()
                            .unwrap_or_else(|| "on".to_string());
                        data.push((name, val));
                    }
                }
                "radio" => {
                    if node.checkedness {
                        let val = node
                            .attributes
                            .get("value")
                            .cloned()
                            .unwrap_or_else(|| "on".to_string());
                        data.push((name, val));
                    }
                }
                "submit" | "button" | "reset" | "image" => {
                    // Submit buttons are not included in form data by default
                }
                "file" => {
                    // File inputs would need special handling — skip for now
                }
                _ => {
                    // ⛔ The VALUE. Reading the `value` ATTRIBUTE here meant a
                    // form submitted the author's default instead of what the
                    // user typed — and every existing test passed, because none
                    // of them types before collecting.
                    data.push((name, input_value(node)));
                }
            }
        }
        "select" => {
            // "For each option element ... whose selectedness is true and that
            // is not disabled, append an entry" — SELECTEDNESS, so what is
            // submitted is what the user picked rather than what the markup
            // defaulted to, and a control with nothing selected contributes
            // nothing at all.
            //
            // One entry PER selected option, which is how a `multiple` select
            // submits several values under one name.
            crate::html::forms::for_each_option(node, &mut |option, group_disabled| {
                if option.selectedness
                    && !crate::html::forms::option_is_disabled(option, group_disabled)
                {
                    data.push((name.clone(), crate::html::forms::option_value(option)));
                }
            });
        }
        "textarea" => {
            let val = input_value(node);
            data.push((name, val));
        }
        _ => {}
    }
}

/// Reset all form fields inside a <form> to their default values.
/// Text inputs reset to their original value attribute (from defaultValue).
/// Checkboxes/radios reset to their initial checked state.
/// Selects reset to the initially selected option.
pub fn reset_form(root: &mut WebCore, form_id: u32) {
    let control_ids = form_control_ids(root, form_id);
    for control_id in control_ids {
        if let Some(control) = find_node_mut(root, control_id) {
            reset_control(control);
        }
    }
}

fn form_control_ids(root: &WebCore, form_id: u32) -> Vec<u32> {
    let mut ids = Vec::new();
    fn walk(root: &WebCore, node: &WebCore, form_id: u32, ids: &mut Vec<u32>) {
        if listed_element(node)
            && !(node.tag == "input"
                && normalize_input_type(
                    node.attributes
                        .get("type")
                        .map(|s| s.as_str())
                        .unwrap_or("text"),
                ) == "image")
            && form_owner_id(root, node.node_id) == Some(form_id)
        {
            ids.push(node.node_id);
        }
        for child in &node.children {
            walk(root, child, form_id, ids);
        }
    }
    walk(root, root, form_id, &mut ids);
    ids
}

/// The **reset algorithm** for one control (HTML §4.10.23).
///
/// Every arm is now the same sentence: drop the STATE, clear its dirty flag,
/// and let the content attribute speak again. Nothing is copied anywhere,
/// because the default was never overwritten in the first place.
fn reset_control(node: &mut WebCore) {
    node.data.remove(crate::dom::validation_api::SUBMISSION_USER_VALIDITY);
    match node.tag.as_str() {
        "input" => {
            let input_type = node
                .attributes
                .get("type")
                .cloned()
                .unwrap_or_else(|| "text".to_string());
            match input_type.as_str() {
                "checkbox" | "radio" => {
                    // Verbatim: "set its ... dirty checkedness flag back to
                    // false, ... set the checkedness of the element to true if
                    // the element has a `checked` content attribute and false
                    // if it does not".
                    node.checkedness = node.attributes.contains_key("checked");
                    node.dirty_checked = false;
                }
                // Buttons and file inputs have no resettable value here; every
                // other state carries one.
                "submit" | "reset" | "button" | "image" | "hidden" | "file" => {}
                _ => {
                    // "Set the dirty value flag to false", after which the
                    // value falls back to the `value` content attribute on its
                    // own — dropping the state IS the reset.
                    //
                    // ⛔ This used to read a `defaultValue` ATTRIBUTE, which is
                    // not a content attribute at all but the IDL name FOR
                    // `value`. Nothing ever wrote it, so the fallback did the
                    // work and reset restored the field to whatever the user
                    // had last typed — the identical bug `defaultChecked` had.
                    node.value_state = None;
                    node.dirty_value = false;
                    node.input_cursor = 0;
                    node.input_sel_anchor = 0;
                    // "Invoke the value sanitization algorithm, if the type
                    // attribute's current state defines one" — the reset
                    // algorithm's own last step, and the reason a range does
                    // not come back holding a step-mismatched default.
                    crate::html::forms::seed_input_value(node);
                }
            }
        }
        "textarea" => {
            // A `<textarea>`'s default value is its CHILD TEXT, so the same
            // move restores it: typing no longer edits those children.
            node.value_state = None;
            node.dirty_value = false;
            node.input_cursor = 0;
            node.input_sel_anchor = 0;
        }
        "select" => {
            // "Set the selectedness of all the option elements ... to true if
            // the option element has a `selected` attribute, and false
            // otherwise; set the dirtiness of all ... to false; and then have
            // the select element run the selectedness setting algorithm."
            crate::html::forms::reset_select(node);
        }
        _ => {}
    }
}

/// Encode form data as application/x-www-form-urlencoded string.
pub fn encode_form_urlencoded(data: &[(String, String)]) -> String {
    // ⛔ IN ENTRY ORDER, not sorted. HTML runs the serializer over "a list of
    // name-value pairs", and a list's order is part of the answer: a server
    // reading repeated names sees them in the order the controls appear.
    // Sorting was here to make a `HashMap`'s arbitrary iteration order
    // repeatable for tests — the wrong fix for a container that could not hold
    // the data in the first place.
    data.iter()
        .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push_str(&format!("{:02X}", b));
            }
        }
    }
    out
}

/// Build the submission URL for a form.
/// GET: appends encoded data as query string.
/// POST: returns action URL unchanged (data goes in body).
pub fn build_form_submit_url(action: &str, method: &str, data: &[(String, String)]) -> String {
    if method.eq_ignore_ascii_case("post") {
        action.to_string()
    } else {
        let encoded = encode_form_urlencoded(data);
        if encoded.is_empty() {
            action.to_string()
        } else {
            let sep = if action.contains('?') { "&" } else { "?" };
            format!("{}{}{}", action, sep, encoded)
        }
    }
}

/// Apply autofocus: find the first element with the `autofocus` attribute and focus it.
pub fn apply_autofocus(doc: &mut Document) {
    fn find_autofocus(doc: &Document, node: &WebCore) -> Option<u32> {
        if node.attributes.contains_key("autofocus")
            && is_focusable_node(node)
            && !doc.is_actually_disabled(node.node_id)
            && !doc.is_inert(node.node_id)
        {
            return Some(node.node_id);
        }
        for child in &node.children {
            if let Some(id) = find_autofocus(doc, child) {
                return Some(id);
            }
        }
        None
    }
    if let Some(id) = find_autofocus(doc, &doc.root) {
        doc.focused_box = id;
    }
}

#[cfg(test)]
mod label_activation_tests {
    use super::*;

    #[test]
    fn direct_control_skips_label_search_and_nested_target_resolves_once() {
        let mut doc = crate::parse_html("<input id=toggle type=checkbox><label for=toggle><span id=leaf>Consent</span></label>");
        let toggle = doc.get_element_by_id("toggle").unwrap();
        let leaf = doc.get_element_by_id("leaf").unwrap();
        for target in [toggle, leaf] {
            LABEL_ANCESTRY_SEARCHES.with(|count| count.set(0));
            LABEL_ASSOCIATION_SEARCHES.with(|count| count.set(0));
            assert!(doc.activate_control_click(target));
            let expected = usize::from(target == leaf);
            assert_eq!(LABEL_ANCESTRY_SEARCHES.with(|count| count.get()), expected);
            assert_eq!(LABEL_ASSOCIATION_SEARCHES.with(|count| count.get()), expected);
            LABEL_ANCESTRY_SEARCHES.with(|count| count.set(0));
            LABEL_ASSOCIATION_SEARCHES.with(|count| count.set(0));
            assert_eq!(handle_form_click(&mut doc.root, target, &mut None), Some(true));
            assert_eq!(LABEL_ANCESTRY_SEARCHES.with(|count| count.get()), expected);
            assert_eq!(LABEL_ASSOCIATION_SEARCHES.with(|count| count.get()), expected);
        }
    }

    #[test]
    fn explicit_for_never_falls_back_to_nested_control() {
        for for_id in ["missing", "", "nonlabelable", "hidden"] {
            let mut doc = crate::parse_html(&format!(
                "<div id=nonlabelable></div><input id=hidden type=hidden><label id=label for='{for_id}'><input id=toggle type=checkbox><span id=leaf>Consent</span></label>"
            ));
            let label = doc.get_element_by_id("label").unwrap();
            let leaf = doc.get_element_by_id("leaf").unwrap();
            let toggle = doc.get_element_by_id("toggle").unwrap();
            assert_eq!(find_label_control_id(&doc.root, label), None, "{for_id}");
            assert!(!doc.activate_control_click(leaf), "{for_id}");
            assert!(!doc.get_node(toggle).unwrap().checkedness);
            assert_eq!(handle_form_click(&mut doc.root, leaf, &mut None), None);
            assert!(!doc.get_node(toggle).unwrap().checkedness);
            assert!(doc.activate_control_click(toggle), "an invalid label must not disable its input");
        }
    }

    #[test]
    fn explicit_for_uses_first_duplicate_id_even_when_not_labelable() {
        for first in ["<div id=duplicate></div>", "<input id=duplicate type=hidden>"] {
            let mut doc = crate::parse_html(&format!(
                "{first}<input id=duplicate type=checkbox><label id=label for=duplicate><span id=leaf>Consent</span></label>"
            ));
            let label = doc.get_element_by_id("label").unwrap();
            let leaf = doc.get_element_by_id("leaf").unwrap();
            assert_eq!(find_label_control_id(&doc.root, label), None);
            assert!(!doc.activate_control_click(leaf));
            for id in doc.query_selector_all("input[type=checkbox]") {
                assert!(!doc.get_node(id).unwrap().checkedness);
            }
        }
        let mut doc = crate::parse_html("<input id=duplicate type=checkbox><input id=duplicate type=checkbox><label for=duplicate><span id=leaf>Consent</span></label>");
        let leaf = doc.get_element_by_id("leaf").unwrap();
        assert!(doc.activate_control_click(leaf));
        let controls = doc.query_selector_all("input[type=checkbox]");
        assert_eq!(controls.len(), 2);
        assert!(doc.get_node(controls[0]).unwrap().checkedness);
        assert!(!doc.get_node(controls[1]).unwrap().checkedness);
    }

    #[test]
    fn nested_label_descendants_use_native_checkedness_and_selector_invalidation() {
        for label in [
            "<label for=toggle><span><strong id=leaf>Consent</strong></span></label>",
            "<label><input id=toggle type=checkbox><span><strong id=leaf>Consent</strong></span></label>",
        ] {
            let input = if label.contains("for=") { "<input id=toggle type=checkbox>" } else { "" };
            let mut doc = crate::parse_html(&format!(
                "<style>input:checked{{color:red}}label{{display:block}}</style>{input}{label}"
            ));
            let mut engine = crate::layout::LayoutEngine::new();
            engine.layout(&mut doc, 400.0);
            let toggle = doc.get_element_by_id("toggle").unwrap();
            let leaf = doc.get_element_by_id("leaf").unwrap();
            let text = doc.get_node(leaf).unwrap().children[0].node_id;
            for target in [leaf, text] {
                assert!(doc.activate_control_click(target));
                assert!(doc.get_node(toggle).unwrap().checkedness);
                engine.layout(&mut doc, 400.0);
                assert_eq!(doc.query_selector_all("input:checked"), vec![toggle]);
                assert_eq!(doc.get_node(toggle).unwrap().style.text.color, crate::css::parse_color("red").unwrap());
                assert!(doc.activate_control_click(target));
                assert!(!doc.get_node(toggle).unwrap().checkedness);
                assert!(doc.get_node(toggle).unwrap().dirty_checked);
                assert!(!doc.get_node(toggle).unwrap().attributes.contains_key("checked"));
                engine.layout(&mut doc, 400.0);
                assert!(doc.query_selector_all("input:checked").is_empty());
            }
        }
    }

    #[test]
    fn nested_label_radio_matches_direct_control_activation() {
        let html = "<input id=peer type=radio name=choice checked><input id=toggle type=radio name=choice><label for=toggle><span><em id=leaf>Choose</em></span></label>";
        let mut nested = crate::parse_html(html);
        let mut direct = crate::parse_html(html);
        let leaf = nested.get_element_by_id("leaf").unwrap();
        let toggle = direct.get_element_by_id("toggle").unwrap();
        assert!(nested.activate_control_click(leaf));
        assert!(direct.activate_control_click(toggle));
        for name in ["peer", "toggle"] {
            let a = nested.get_node(nested.get_element_by_id(name).unwrap()).unwrap();
            let b = direct.get_node(direct.get_element_by_id(name).unwrap()).unwrap();
            assert_eq!((a.checkedness, a.dirty_checked), (b.checkedness, b.dirty_checked));
            assert_eq!(a.attributes.get("checked"), b.attributes.get("checked"));
        }
    }

    #[test]
    fn interactive_label_descendants_do_not_forward_to_checkbox() {
        for descendant in [
            "<a href=/privacy><span id=leaf>Privacy</span></a>",
            "<button type=button><span id=leaf>Button</span></button>",
            "<select><option id=leaf>Choice</option></select>",
            "<video controls><span id=leaf>Video</span></video>",
            "<a href=/privacy id=leaf>Privacy</a>",
        ] {
            let mut doc = crate::parse_html(&format!(
                "<input id=toggle type=checkbox><label for=toggle>{descendant}</label>"
            ));
            let leaf = doc.get_element_by_id("leaf").unwrap();
            let toggle = doc.get_element_by_id("toggle").unwrap();
            doc.activate_control_click(leaf);
            assert!(!doc.get_node(toggle).unwrap().checkedness, "{descendant}");
            assert!(!doc.get_node(toggle).unwrap().dirty_checked, "{descendant}");
        }
    }

    #[test]
    fn nested_labels_preserve_disabled_control_and_first_legend_rules() {
        for (html, expected) in [
            ("<input id=toggle type=checkbox disabled><label for=toggle><span id=leaf>Consent</span></label>", false),
            ("<fieldset disabled><input id=toggle type=checkbox></fieldset><label for=toggle><span id=leaf>Consent</span></label>", false),
            ("<fieldset disabled><legend><label><input id=toggle type=checkbox><span id=leaf>Consent</span></label></legend></fieldset>", true),
        ] {
            let mut doc = crate::parse_html(html);
            let leaf = doc.get_element_by_id("leaf").unwrap();
            let toggle = doc.get_element_by_id("toggle").unwrap();
            assert_eq!(doc.activate_control_click(leaf), expected);
            assert_eq!(doc.get_node(toggle).unwrap().checkedness, expected);
        }
    }

    #[test]
    fn scrolled_transformed_nested_label_pointer_click_respects_cancellation() {
        for cancel in [false, true] {
            let mut doc = crate::parse_html("<style>body{margin:0}label{display:block}#leaf{display:block;width:120px;height:30px;transform:translate(15px,10px)}</style><div style='height:200px'></div><input id=toggle type=checkbox><label id=label for=toggle><span><strong id=leaf>Consent</strong></span></label><div style='height:1000px'></div>");
            doc.device_pixel_ratio = 2.0;
            let mut engine = crate::layout::LayoutEngine::new();
            engine.viewport_h = 300.0;
            engine.layout(&mut doc, 400.0);
            doc.scroll_y = 100.0;
            let leaf = doc.get_element_by_id("leaf").unwrap();
            let label = doc.get_element_by_id("label").unwrap();
            let toggle = doc.get_element_by_id("toggle").unwrap();
            let positions = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let captured = positions.clone();
            doc.add_event_listener(leaf, "click", Box::new(move |event, _| {
                captured.lock().unwrap().push((event.client_x, event.client_y));
            }), crate::dom::events::ListenerOptions::capture(false));
            if cancel {
                doc.add_event_listener(label, "click", Box::new(|event, _| event.prevent_default()),
                    crate::dom::events::ListenerOptions::capture(false));
            }
            let rect = doc.get_node(leaf).unwrap().layout.border_rect;
            let point = (rect.x + 25.0, rect.y + 20.0);
            let hit = doc.pointer_hit(point, 0).expect("translated label must be hit");
            assert_eq!(form_click_effective_target(&doc.root, hit), Some(label));
            for event in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                doc.process_mouse_event(event, point, 0);
            }
            assert_eq!(doc.get_node(toggle).unwrap().checkedness, !cancel);
            assert_eq!(doc.get_node(toggle).unwrap().dirty_checked, !cancel);
            assert_eq!(*positions.lock().unwrap(), vec![(point.0 - doc.scroll_x, point.1 - doc.scroll_y)]);
            engine.layout(&mut doc, 400.0);
            assert_eq!(doc.query_selector_all("input:checked").len(), usize::from(!cancel));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn checked_control_notifications_bubble_once_after_native_state_changes() {
        let mut doc = crate::parse_html("<div id=parent><input id=check type=checkbox><input id=radio type=radio name=mode><input id=disabled type=checkbox disabled></div>");
        let events = Arc::new(Mutex::new(Vec::new()));
        let parent = doc.get_element_by_id("parent").unwrap();
        for kind in ["input", "change"] {
            let events = events.clone();
            doc.add_event_listener(parent, kind, Box::new(move |event, doc| {
                events.lock().unwrap().push((kind, event.target, doc.checked(event.target)));
            }), crate::dom::events::ListenerOptions::default());
        }
        let check = doc.get_element_by_id("check").unwrap();
        doc.activate_control_click(check);
        assert_eq!(*events.lock().unwrap(), [("input", check, true), ("change", check, true)]);
        events.lock().unwrap().clear();
        let radio = doc.get_element_by_id("radio").unwrap();
        doc.activate_control_click(radio);
        doc.activate_control_click(radio);
        let disabled = doc.get_element_by_id("disabled").unwrap();
        doc.activate_control_click(disabled);
        assert_eq!(*events.lock().unwrap(), [("input", radio, true), ("change", radio, true)]);
    }

    #[test]
    fn native_text_control_click_preserves_bounded_focus_and_cursor_state() {
        for kind in ["text", "search", "unknown-type"] {
            let html = format!("<style>body{{margin:0}}input{{display:block;width:180px;height:30px}}input:focus+label{{color:blue}}</style><input id=edit type='{kind}' value=abc><label id=status>Status</label><div id=other>Other</div><div><template shadowrootmode=closed><iframe></iframe></template></div>");
            let mut doc = crate::parse_html(&html);
            let mut oracle = crate::parse_html(&html);
            let mut engine = crate::layout::LayoutEngine::new();
            let mut full = crate::layout::LayoutEngine::new();
            engine.viewport_h = 300.0;
            full.viewport_h = 300.0;
            engine.layout(&mut doc, 400.0);
            full.layout(&mut oracle, 400.0);
            let id = doc.get_element_by_id("edit").unwrap();
            let other = doc.get_element_by_id("other").unwrap();
            let unchanged = doc.get_node(other).unwrap().style.clone();
            let rect = doc.get_node(id).unwrap().layout.border_rect;
            let point = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
            for event in [HtmlEventType::MouseDown, HtmlEventType::MouseUp] {
                doc.process_mouse_event(event, point, 0);
                oracle.process_mouse_event(event, point, 0);
                assert!(!doc.style_dirty, "{kind}: cursor-only click must not replace bounded focus with full cascade");
                engine.layout(&mut doc, 400.0);
                oracle.style_dirty = true;
                full.layout(&mut oracle, 400.0);
                for name in ["edit", "status", "other"] {
                    assert_eq!(doc.get_node(doc.get_element_by_id(name).unwrap()).unwrap().style.as_ref(),
                        oracle.get_node(oracle.get_element_by_id(name).unwrap()).unwrap().style.as_ref(),
                        "kind={kind} subject={name}");
                }
                assert!(Arc::ptr_eq(&unchanged, &doc.get_node(other).unwrap().style));
            }
            assert_eq!(doc.focused_box, id);
            assert_eq!(input_value(doc.get_node(id).unwrap()), "abc");
            assert_eq!(doc.get_node(id).unwrap().input_cursor, 3);
            assert_eq!(doc.get_node(id).unwrap().input_sel_anchor, 3);
            doc.style_dirty = true;
            assert!(doc.activate_control_click(id));
            assert!(doc.style_dirty, "cursor redraw must not clear independent DOM/CSSOM dirtiness");
        }
    }

    #[test]
    fn native_text_control_cursor_click_without_state_rules_does_not_dirty_style() {
        let mut doc = crate::parse_html("<input id=edit value=abc>");
        doc.style_dirty = false;
        let id = doc.get_element_by_id("edit").unwrap();
        assert!(doc.activate_control_click(id));
        assert!(!doc.style_dirty && !doc.native_state_dirty);
        assert_eq!(doc.get_node(id).unwrap().input_cursor, 3);
        assert_eq!(doc.get_node(id).unwrap().input_sel_anchor, 3);
    }

    #[test]
    fn standalone_button_does_not_submit_current_page() {
        let mut doc = crate::parse_html("<button id='dark'>☽</button>");
        let button = doc.get_element_by_id("dark").unwrap();
        let events = Arc::new(Mutex::new(Vec::<String>::new()));
        let captured = events.clone();
        let mut callback: Option<FormEventCallback> = Some(Box::new(move |event| {
            let name = match &event.kind {
                FormEventKind::Click(_) => "click",
                FormEventKind::Submit(_) => "submit",
                _ => "other",
            };
            captured.lock().unwrap().push(name.to_string());
        }));

        assert!(handle_form_click(&mut doc.root, button, &mut callback).is_some());
        assert_eq!(events.lock().unwrap().as_slice(), ["click"]);
    }

    #[test]
    fn submit_button_inside_form_still_submits() {
        let mut doc =
            crate::parse_html("<form action='/send'><button id='send'>Send</button></form>");
        let button = doc.get_element_by_id("send").unwrap();
        let events = Arc::new(Mutex::new(Vec::<String>::new()));
        let captured = events.clone();
        let mut callback: Option<FormEventCallback> = Some(Box::new(move |event| {
            let name = match &event.kind {
                FormEventKind::Click(_) => "click".to_string(),
                FormEventKind::Submit(action) => format!("submit:{action}"),
                _ => "other".to_string(),
            };
            captured.lock().unwrap().push(name);
        }));

        assert!(handle_form_click(&mut doc.root, button, &mut callback).is_some());
        assert_eq!(events.lock().unwrap().as_slice(), ["click", "submit:/send"]);
    }
}
