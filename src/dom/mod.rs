//! DOM manipulation, events API, and editing utilities.
//!
//! This module ports the C++ `wxHtmlEditWidget` DOM/events/editing API to Rust.

/// The HTML namespace — DOM §1.5. An element created without a namespace in an
/// HTML document is in it, which is why `namespace: None` counts as HTML.
///
/// Named here because two rules turn on it: `nodeName` uppercases only for HTML
/// elements, and `createElementNS` with this URI is an ordinary HTML element.
pub const HTML_NAMESPACE: &str = "http://www.w3.org/1999/xhtml";

pub mod api;
pub mod arena;
pub mod attr_nodes;
pub mod attrs;
pub mod canvas_api;
pub mod clipboard;
pub mod cssom_sheets;
pub mod computed_style;
pub mod custom_elements;
pub mod dialog;
pub mod document_meta;
pub mod event_handlers;
pub mod events;
pub mod form_association;
pub mod fullscreen;
pub mod gauges;
pub mod highlight_registry;
pub mod html_element;
pub mod query;
pub mod range;
pub mod reclaim;
pub mod reflect;
pub mod resize_observer;
pub mod registry;
pub mod select;
pub mod selection;
pub mod selection_api;
pub mod svg_geometry;
pub(crate) mod style_declaration;
pub(crate) use style_declaration::expand_shorthand_pairs;
pub(crate) use style_declaration::Block as InlineDeclarationBlock;
pub mod tables;
pub mod template;
pub mod token_list;
pub mod token_list_api;
pub mod top_layer;
pub mod traversal;
pub mod url;
pub mod validation_api;
pub mod view_transition;
pub mod paint_worklet;
pub mod layout_worklet;
pub mod worklets;
pub mod xml;
pub mod xml_serializer;

// Re-exported at `dom::` so the path matches the other engine's:
// `webcore::dom::new_document` and `vybe_widgets::dom::new_document` are the
// same call under a different browser.
pub use registry::{
    DocumentId, close_document, is_open, new_document, new_xml_document, with_document,
};

use crate::css::apply_property;
use crate::types::{
    Color, CssLength, Display, Document, FontStyle, FontWeight, Position, UserSelect, WebCore,
};
use std::time::{Duration, Instant};

const CARET_BLINK_MS: u64 = 500;

// ─── Event types ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HtmlEventType {
    // Mouse
    Click,
    DblClick,
    MouseDown,
    MouseUp,
    MouseMove,
    /// Fires when cursor enters element or any descendant (bubbles). Mirror of CSS :hover.
    MouseOver,
    /// Fires when cursor leaves element or any descendant (bubbles).
    MouseOut,
    /// Fires when cursor enters element boundary (does not bubble).
    MouseEnter,
    /// Fires when cursor leaves element boundary (does not bubble).
    MouseLeave,
    ContextMenu,
    // Pointer (unified mouse/touch/stylus — fired alongside mouse events on desktop)
    PointerDown,
    PointerUp,
    PointerMove,
    PointerCancel,
    PointerEnter,
    PointerLeave,
    PointerOver,
    PointerOut,
    // Drag
    DragStart,
    Drag,
    DragEnter,
    DragOver,
    DragLeave,
    Drop,
    DragEnd,
    // Keyboard
    KeyDown,
    KeyUp,
    KeyPress,
    // Wheel / scroll
    /// Raw wheel input from mouse or trackpad (fires before Scroll).
    Wheel,
    Scroll,
    // Content / form / focus
    Input,
    Change,
    /// Fires on the focused element (does not bubble).
    Focus,
    /// Fires on the focused element when it loses focus (does not bubble).
    Blur,
    /// Bubbling version of Focus.
    FocusIn,
    /// Bubbling version of Blur.
    FocusOut,
    SelectionChange,
    // Document / window lifecycle
    /// Fires on the document root after parsing and layout complete.
    DOMContentLoaded,
    /// Fires on the document root when the document is about to be replaced or the window closed.
    Unload,
    /// Fires on the document root when the viewport is resized.
    Resize,
}

impl HtmlEventType {
    /// DOM event type string (e.g. "click", "mousedown", "keydown").
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Click => "click",
            Self::DblClick => "dblclick",
            Self::MouseDown => "mousedown",
            Self::MouseUp => "mouseup",
            Self::MouseMove => "mousemove",
            Self::MouseOver => "mouseover",
            Self::MouseOut => "mouseout",
            Self::MouseEnter => "mouseenter",
            Self::MouseLeave => "mouseleave",
            Self::ContextMenu => "contextmenu",
            Self::PointerDown => "pointerdown",
            Self::PointerUp => "pointerup",
            Self::PointerMove => "pointermove",
            Self::PointerCancel => "pointercancel",
            Self::PointerEnter => "pointerenter",
            Self::PointerLeave => "pointerleave",
            Self::PointerOver => "pointerover",
            Self::PointerOut => "pointerout",
            Self::DragStart => "dragstart",
            Self::Drag => "drag",
            Self::DragEnter => "dragenter",
            Self::DragOver => "dragover",
            Self::DragLeave => "dragleave",
            Self::Drop => "drop",
            Self::DragEnd => "dragend",
            Self::KeyDown => "keydown",
            Self::KeyUp => "keyup",
            Self::KeyPress => "keypress",
            Self::Wheel => "wheel",
            Self::Scroll => "scroll",
            Self::Input => "input",
            Self::Change => "change",
            Self::Focus => "focus",
            Self::Blur => "blur",
            Self::FocusIn => "focusin",
            Self::FocusOut => "focusout",
            Self::SelectionChange => "selectionchange",
            Self::DOMContentLoaded => "DOMContentLoaded",
            Self::Unload => "unload",
            Self::Resize => "resize",
        }
    }
}

// ─── HtmlEvent ────────────────────────────────────────────────────────────────

pub struct HtmlEvent {
    pub event_type: HtmlEventType,
    /// Stable node_id of the deepest box hit.
    pub target: u32,
    /// Stable node_id of the current listener's element.
    pub current_target: u32,
    /// Position in window coordinates.
    pub client_pos: (f32, f32),
    /// Position in document coordinates.
    pub doc_pos: (f32, f32),
    /// Mouse button: 0=left, 1=middle, 2=right.
    pub button: u8,
    pub key_code: u32,
    pub char_code: Option<char>,
    pub ctrl_key: bool,
    pub shift_key: bool,
    pub alt_key: bool,
    pub meta_key: bool,
    /// Wheel scroll delta in logical pixels (positive = scroll down/right).
    pub delta_x: f32,
    pub delta_y: f32,
    /// Source node_id for drag events.
    pub drag_source: u32,
    /// Related target node_id (e.g. focus/blur counterpart).
    pub related_target: u32,
    pub default_prevented: bool,
    pub propagation_stopped: bool,
}

impl HtmlEvent {
    pub fn new(event_type: HtmlEventType) -> Self {
        Self {
            event_type,
            target: 0,
            current_target: 0,
            client_pos: (0.0, 0.0),
            doc_pos: (0.0, 0.0),
            button: 0,
            key_code: 0,
            char_code: None,
            ctrl_key: false,
            shift_key: false,
            alt_key: false,
            meta_key: false,
            delta_x: 0.0,
            delta_y: 0.0,
            drag_source: 0,
            related_target: 0,
            default_prevented: false,
            propagation_stopped: false,
        }
    }

    pub fn stop_propagation(&mut self) {
        self.propagation_stopped = true;
    }
    pub fn prevent_default(&mut self) {
        self.default_prevented = true;
    }
}

// ─── Event listener registry ──────────────────────────────────────────────────

/// Event handler callback. Receives the event and a mutable reference to the
/// DOM root so handlers can query/mutate the tree without unsafe pointer casts.
// ─── Internal helpers ─────────────────────────────────────────────────────────

fn used_user_select(root: &WebCore, node: &WebCore, parent: UserSelect) -> UserSelect {
    let editing_host = node.attributes.get("contenteditable").is_some_and(|value| {
        value.is_empty()
            || value.eq_ignore_ascii_case("true")
            || value.eq_ignore_ascii_case("plaintext-only")
    });
    let mutable_text_control = (node.tag == "textarea"
        || (node.tag == "input" && crate::types::is_text_input(node)))
        && !node.attributes.contains_key("readonly")
        && !crate::types::form_runtime::is_actually_disabled(root, node.node_id);
    if editing_host || mutable_text_control {
        return UserSelect::Contain;
    }
    match node.style.user_select {
        UserSelect::Auto if matches!(node.tag.as_str(), "::before" | "::after") => UserSelect::None,
        UserSelect::Auto if matches!(parent, UserSelect::None | UserSelect::All) => parent,
        UserSelect::Auto => UserSelect::Text,
        value => value,
    }
}

/// The used `user-select`, the outermost `all` element, and the innermost
/// authored `contain` element around a selection point.
type SelectContext<'a> = (UserSelect, Option<&'a WebCore>, Option<&'a WebCore>);

/// css-ui-4 §5.1: an authored `contain` element bounds selections started in
/// it. Editing hosts and text controls bound theirs through the caret box.
fn select_contain<'a>(node: &'a WebCore, used: UserSelect, contain: Option<&'a WebCore>)
    -> Option<&'a WebCore> {
    if used == UserSelect::Contain && node.style.user_select == UserSelect::Contain {
        Some(node)
    } else {
        contain
    }
}

fn inline_user_select_context<'a>(
    root: &'a WebCore,
    node: &'a WebCore,
    path: &[usize],
    mut used: UserSelect,
    mut all: Option<&'a WebCore>,
    mut contain: Option<&'a WebCore>,
) -> SelectContext<'a> {
    let mut descendant = node;
    for &index in path {
        let Some(child) = descendant.children.get(index) else {
            break;
        };
        descendant = child;
        if descendant.node_id == 0 {
            continue;
        }
        used = used_user_select(root, descendant, used);
        all = if used == UserSelect::All {
            all.or(Some(descendant))
        } else {
            None
        };
        contain = select_contain(descendant, used, contain);
    }
    (used, all, contain)
}

fn fragment_user_select_context<'a>(
    root: &'a WebCore,
    node: &'a WebCore,
    offset: usize,
    used: UserSelect,
    all: Option<&'a WebCore>,
    contain: Option<&'a WebCore>,
) -> SelectContext<'a> {
    if let Some(run) = node
        .layout
        .inline_runs
        .iter()
        .find(|run| offset >= run.text_offset && offset < run.text_offset + run.length)
    {
        return inline_user_select_context(root, node, &run.path, used, all, contain);
    }
    for child in node.children.iter().filter(|child| child.node_id == 0) {
        let Some((start, end)) = crate::layout::inline_layout::flat_text_child_range(node, child)
        else {
            continue;
        };
        if offset >= start && offset < end {
            return fragment_user_select_context(root, child, offset - start, used, all, contain);
        }
    }
    (used, all, contain)
}

fn append_selectable_text_ranges(
    root: &WebCore,
    node: &WebCore,
    used: UserSelect,
    base: usize,
    len: usize,
    ranges: &mut Vec<(usize, usize)>,
) {
    let mut cursor = 0;
    if !node.layout.inline_runs.is_empty() {
        for run in &node.layout.inline_runs {
            let start = run.text_offset.min(len);
            let end = (run.text_offset + run.length).min(len);
            if used != UserSelect::None && cursor < start {
                ranges.push((base + cursor, base + start));
            }
            let (run_used, ..) = inline_user_select_context(root, node, &run.path, used, None, None);
            if run_used != UserSelect::None && start < end {
                ranges.push((base + start, base + end));
            }
            cursor = cursor.max(end);
        }
    } else {
        for child in node.children.iter().filter(|child| child.node_id == 0) {
            let Some((start, end)) =
                crate::layout::inline_layout::flat_text_child_range(node, child)
            else {
                continue;
            };
            let (start, end) = (start.min(len), end.min(len));
            if used != UserSelect::None && cursor < start {
                ranges.push((base + cursor, base + start));
            }
            append_selectable_text_ranges(root, child, used, base + start, end - start, ranges);
            cursor = cursor.max(end);
        }
    }
    if used != UserSelect::None && cursor < len {
        ranges.push((base + cursor, base + len));
    }
}

fn user_select_context(
    root: &WebCore,
    target_id: u32,
    offset: usize,
) -> Option<SelectContext<'_>> {
    fn find<'a>(
        root: &'a WebCore,
        node: &'a WebCore,
        target: u32,
        offset: usize,
        parent: UserSelect,
        all: Option<&'a WebCore>,
        contain: Option<&'a WebCore>,
    ) -> Option<SelectContext<'a>> {
        let used = used_user_select(root, node, parent);
        let all = if used == UserSelect::All {
            all.or(Some(node))
        } else {
            None
        };
        let contain = select_contain(node, used, contain);
        if node.node_id == target {
            return Some(fragment_user_select_context(root, node, offset, used, all, contain));
        }
        node.children
            .iter()
            .find_map(|child| find(root, child, target, offset, used, all, contain))
    }
    find(root, root, target_id, offset, UserSelect::Text, None, None)
}

/// Simple CSS selector matching: `tag`, `#id`, `.class`, `*`.
pub fn matches_simple_selector(b: &WebCore, selector: &str) -> bool {
    if selector == "*" {
        return true;
    }
    if let Some(id_sel) = selector.strip_prefix('#') {
        return b.attributes.get("id").map(|s| s == id_sel).unwrap_or(false);
    }
    if let Some(cls_sel) = selector.strip_prefix('.') {
        return b
            .attributes
            .get("class")
            .map(|s| s.split_whitespace().any(|c| c == cls_sel))
            .unwrap_or(false);
    }
    b.tag == selector
}

// ─── DOM class manipulation ───────────────────────────────────────────────────

/// Add a CSS class to a box.
pub fn add_class(b: &mut WebCore, cls: &str) {
    if has_class(b, cls) {
        return;
    }
    let entry = b.attributes.entry_or_default("class");
    if entry.is_empty() {
        *entry = cls.to_string();
    } else {
        entry.push(' ');
        entry.push_str(cls);
    }
}

/// Remove a CSS class from a box.
pub fn remove_class(b: &mut WebCore, cls: &str) {
    if let Some(val) = b.attributes.get_mut("class") {
        let new: Vec<&str> = val.split_whitespace().filter(|&c| c != cls).collect();
        *val = new.join(" ");
    }
}

/// Toggle a CSS class on a box.
pub fn toggle_class(b: &mut WebCore, cls: &str) {
    if has_class(b, cls) {
        remove_class(b, cls);
    } else {
        add_class(b, cls);
    }
}

/// Returns true if the box has the given CSS class.
pub fn has_class(b: &WebCore, cls: &str) -> bool {
    b.attributes
        .get("class")
        .map(|s| s.split_whitespace().any(|c| c == cls))
        .unwrap_or(false)
}

// ─── DOM attribute manipulation ───────────────────────────────────────────────

/// Set an attribute on a box.  Handles `id`, `class`, `style`, `href` specially.
pub fn set_attribute(b: &mut WebCore, attr: &str, value: &str) {
    match attr {
        "id" => {
            b.attributes.insert("id", value);
        }
        "class" => {
            b.attributes.insert("class", value);
        }
        "style" => {
            apply_inline_style_str(b, value);
        }
        _ => {
            b.attributes.insert(attr, value);
        }
    }
}

/// Get an attribute from a box.  Returns `None` if not present.
pub fn get_attribute<'a>(b: &'a WebCore, attr: &str) -> Option<&'a str> {
    match attr {
        "tag" => Some(b.tag.as_str()),
        _ => b.attributes.get(attr).map(|s| s.as_str()),
    }
}

/// Remove an attribute from a box.
pub fn remove_attribute(b: &mut WebCore, attr: &str) {
    match attr {
        "id" => {
            b.attributes.remove("id");
        }
        "class" => {
            b.attributes.remove("class");
        }
        _ => {
            b.attributes.remove(attr);
        }
    }
}

// ─── Custom data ─────────────────────────────────────────────────────────────

pub fn set_data(b: &mut WebCore, key: &str, value: &str) {
    b.data.insert(key.to_string(), value.to_string());
}

pub fn get_data<'a>(b: &'a WebCore, key: &str) -> Option<&'a str> {
    b.data.get(key).map(|s| s.as_str())
}

pub fn has_data(b: &WebCore, key: &str) -> bool {
    b.data.contains_key(key)
}

pub fn remove_data(b: &mut WebCore, key: &str) {
    b.data.remove(key);
}

// ─── Visibility ───────────────────────────────────────────────────────────────

/// Hide a box (sets `display: none`).
pub fn hide(b: &mut WebCore) {
    std::sync::Arc::make_mut(&mut b.style).box_.display = Display::None;
}

/// Show a box (restores block display if hidden).
pub fn show(b: &mut WebCore) {
    if b.style.box_.display == Display::None {
        std::sync::Arc::make_mut(&mut b.style).box_.display = Display::Block;
    }
}

pub fn is_visible(b: &WebCore) -> bool {
    b.style.box_.display != Display::None
}

// ─── Inline style property ───────────────────────────────────────────────────

/// Apply a single CSS property to a box's computed style.
/// Also persists the value in the `style` attribute so that a CSS re-cascade
/// (e.g. after class toggling) does not overwrite the change.
pub fn set_style_property(b: &mut WebCore, prop: &str, value: &str) {
    apply_property(std::sync::Arc::make_mut(&mut b.style), prop, value);
    let style_str = b.attributes.entry_or_default("style");
    upsert_style_attr_prop(style_str, prop, value);
    mark_layout_dirty(b);
}

/// Upsert a single `prop: value` declaration inside an inline style string.
fn upsert_style_attr_prop(style_str: &mut String, prop: &str, value: &str) {
    let prop_lc = prop.trim().to_ascii_lowercase();
    let mut replaced = false;
    let rebuilt: String = crate::css::parser::split_declarations(style_str)
        .into_iter()
        .filter_map(|decl| {
            let t = decl.trim();
            if t.is_empty() {
                return None;
            }
            if let Some(colon) = t.find(':') {
                if t[..colon].trim().to_ascii_lowercase() == prop_lc {
                    replaced = true;
                    return Some(format!("{}: {}", prop, value));
                }
            }
            Some(t.to_string())
        })
        .collect::<Vec<_>>()
        .join("; ");
    if replaced {
        *style_str = rebuilt;
    } else if style_str.is_empty() {
        *style_str = format!("{}: {}", prop, value);
    } else {
        style_str.push_str(&format!("; {}: {}", prop, value));
    }
}

/// Apply a `key: val; key: val` style string to a box.
/// Also persists each property in the `style` attribute so re-cascade is lossless.
pub fn apply_inline_style_str(b: &mut WebCore, css: &str) {
    for decl in crate::css::parser::split_declarations(css) {
        let decl = decl.trim();
        if decl.is_empty() {
            continue;
        }
        if let Some(colon) = decl.find(':') {
            let prop = decl[..colon].trim();
            let val = decl[colon + 1..].trim();
            if !prop.is_empty() && !val.is_empty() {
                apply_property(std::sync::Arc::make_mut(&mut b.style), prop, val);
                let style_str = b.attributes.entry_or_default("style");
                upsert_style_attr_prop(style_str, prop, val);
            }
        }
    }
}

// ─── Query selector ───────────────────────────────────────────────────────────

// All four go through `api::matching_ids_from`, the one complete selector
// query. They used to run `matches_simple_selector` per node, which understood
// `#id`, `.class`, `tag` and `*` and answered "no" to everything else — so
// `query_selector_all(root, "table tbody")` returned nothing on a document
// that had one, and the headless browser's `find` command inherited that.

/// Returns the first box matching the selector, searching depth-first.
pub fn query_selector<'a>(root: &'a WebCore, selector: &str) -> Option<&'a WebCore> {
    let id = *crate::dom::query::matching_ids_from(root, selector, true).first()?;
    fn find<'a>(node: &'a WebCore, id: u32) -> Option<&'a WebCore> {
        if node.node_id == id {
            return Some(node);
        }
        node.children.iter().find_map(|c| find(c, id))
    }
    find(root, id)
}

/// Mutable version of `query_selector`.
pub fn query_selector_mut<'a>(root: &'a mut WebCore, selector: &str) -> Option<&'a mut WebCore> {
    let id = *crate::dom::query::matching_ids_from(root, selector, true).first()?;
    find_box_mut(root, id)
}

/// Returns all boxes matching the selector, in document order.
pub fn query_selector_all<'a>(root: &'a WebCore, selector: &str) -> Vec<&'a WebCore> {
    let ids: std::collections::HashSet<u32> =
        crate::dom::query::matching_ids_from(root, selector, false)
            .into_iter()
            .collect();
    let mut out = Vec::new();
    fn collect<'a>(
        node: &'a WebCore,
        ids: &std::collections::HashSet<u32>,
        out: &mut Vec<&'a WebCore>,
    ) {
        if node.node_id != 0 && ids.contains(&node.node_id) {
            out.push(node);
        }
        for child in &node.children {
            collect(child, ids, out);
        }
    }
    collect(root, &ids, &mut out);
    out
}

/// Returns node_ids of all boxes matching the selector.
/// Callers use `find_box_mut(root, id)` to get `&mut` references one at a time.
pub fn query_selector_all_ids(root: &WebCore, selector: &str) -> Vec<u32> {
    crate::dom::query::matching_ids_from(root, selector, false)
}

// ─── Tree traversal ───────────────────────────────────────────────────────────

pub fn get_first_child(b: &WebCore) -> Option<&WebCore> {
    b.children.first()
}

pub fn get_last_child(b: &WebCore) -> Option<&WebCore> {
    b.children.last()
}

// ─── DOM tree mutation ────────────────────────────────────────────────────────

/// Append `child` as the last child of `parent`, in the RENDER tree.
///
/// Order here is the `Vec`'s order, and that is the whole of it: the DOM's
/// answer to `appendChild` comes from `DomArena`, which `Document::append_child`
/// drives. This is the box that gets laid out.
pub fn append_child(parent: &mut WebCore, child: WebCore) {
    parent.children.push(child);
    mark_layout_dirty(parent);
}

/// Insert `new_node` after the child with `reference_id`, in the RENDER tree.
///
/// Position comes from the `Vec` — there is no other order here. The DOM's
/// `insertBefore`/`after` are `Document`'s, and go through `DomArena`.
pub fn insert_after(parent: &mut WebCore, reference_id: u32, new_node: WebCore) -> bool {
    match parent
        .children
        .iter()
        .position(|c| c.node_id == reference_id)
    {
        Some(idx) => {
            parent.children.insert(idx + 1, new_node);
            true
        }
        None => false,
    }
}

/// Remove the child identified by node_id from `parent`, returning it.
pub fn remove_child(parent: &mut WebCore, node_id: u32) -> Option<WebCore> {
    let idx = parent.children.iter().position(|c| c.node_id == node_id)?;
    Some(parent.children.remove(idx))
}
/// Deep-clone an element (WebCore implements Clone).
pub fn clone_element(b: &WebCore) -> WebCore {
    b.clone()
}

/// Create a new element with the given tag name.
pub fn create_element(tag: &str) -> WebCore {
    WebCore::new(tag)
}

// ─── Dirty flag helpers ───────────────────────────────────────────────────────

/// Mark a node as needing re-layout. Call after any mutation that changes
/// geometry (text content, style, children added/removed).
pub fn mark_layout_dirty(node: &mut WebCore) {
    node.layout.layout_dirty = true;
    node.layout.intrinsic_dirty = true;
    node.layout.line_cache.clear();
}

/// Mark a node as dirty AND propagate `has_dirty_descendant` up from a child
/// to the root. Call on the root after marking a descendant dirty.
pub fn propagate_dirty_to_root(root: &mut WebCore, target_id: u32) -> bool {
    if root.node_id == target_id {
        root.layout.layout_dirty = true;
        root.layout.intrinsic_dirty = true;
        return true;
    }
    for child in &mut root.children {
        if propagate_dirty_to_root(child, target_id) {
            root.has_dirty_descendant = true;
            root.has_dirty_layout_descendant = true;
            root.layout.intrinsic_dirty = true;
            return true;
        }
    }
    false
}

// ─── Text content ─────────────────────────────────────────────────────────────

/// Get the concatenated text content of a box and all descendants.
pub fn get_text_content(b: &WebCore) -> String {
    b.text_content()
}

/// Replace all children with a single `#text` child containing the given text.
pub fn set_text_content(b: &mut WebCore, text: &str) {
    // If there's already exactly one #text child, just update its text in place.
    if b.children.len() == 1 && b.children[0].tag == "#text" {
        b.children[0].text = text.to_string();
        b.children[0].layout.line_cache.clear();
        b.layout.line_cache.clear();
        mark_layout_dirty(b);
        return;
    }
    b.children.clear();
    b.layout.inline_runs.clear();
    b.layout.line_cache.clear();
    let mut tn = WebCore::new("#text");
    tn.text = text.to_string();
    // Inherit style from parent so text rendering picks up font/color.
    tn.style = b.style.clone();
    std::sync::Arc::make_mut(&mut tn.style).box_.display = Display::Inline; // #text nodes must remain inline
    std::sync::Arc::make_mut(&mut tn.style).hover_style = None;
    std::sync::Arc::make_mut(&mut tn.style).active_style = None;
    std::sync::Arc::make_mut(&mut tn.style).visited_style = None;
    b.children.push(tn);
    mark_layout_dirty(b);
}

// ─── Editing: toggle formatting on selection ──────────────────────────────────

/// Describes a text range within a single `WebCore` (local byte offsets).
pub struct TextRange {
    pub start: usize,
    pub end: usize,
}

/// Toggle `font-weight: bold` on the inline runs that overlap `range`.
pub fn toggle_bold(b: &mut WebCore, range: &TextRange) {
    let mut changed = false;
    let was_bold = b
        .layout
        .inline_runs
        .iter()
        .filter(|r| r.text_offset < range.end && r.text_offset + r.length > range.start)
        .all(|r| r.style.font.font_weight.is_bold());

    for run in &mut b.layout.inline_runs {
        if run.text_offset < range.end && run.text_offset + run.length > range.start {
            run.style.font.font_weight = if was_bold {
                FontWeight::Normal
            } else {
                FontWeight::Bold
            };
            run.metrics = None;
            changed = true;
        }
    }
    if changed {
        mark_layout_dirty(b);
    }
}

/// Toggle `font-style: italic` on the inline runs that overlap `range`.
pub fn toggle_italic(b: &mut WebCore, range: &TextRange) {
    let mut changed = false;
    let was_italic = b
        .layout
        .inline_runs
        .iter()
        .filter(|r| r.text_offset < range.end && r.text_offset + r.length > range.start)
        .all(|r| r.style.font.font_style == FontStyle::Italic);

    for run in &mut b.layout.inline_runs {
        if run.text_offset < range.end && run.text_offset + run.length > range.start {
            run.style.font.font_style = if was_italic {
                FontStyle::Normal
            } else {
                FontStyle::Italic
            };
            run.metrics = None;
            changed = true;
        }
    }
    if changed {
        mark_layout_dirty(b);
    }
}

/// Toggle `text-decoration: underline` on overlapping runs.
pub fn toggle_underline(b: &mut WebCore, range: &TextRange) {
    let was_underline = b
        .layout
        .inline_runs
        .iter()
        .filter(|r| r.text_offset < range.end && r.text_offset + r.length > range.start)
        .all(|r| r.style.box_.text_decoration.underline);

    for run in &mut b.layout.inline_runs {
        if run.text_offset < range.end && run.text_offset + run.length > range.start {
            run.style.box_.text_decoration.underline = !was_underline;
        }
    }
}

/// Toggle `text-decoration: line-through` on overlapping runs.
pub fn toggle_strikethrough(b: &mut WebCore, range: &TextRange) {
    let was = b
        .layout
        .inline_runs
        .iter()
        .filter(|r| r.text_offset < range.end && r.text_offset + r.length > range.start)
        .all(|r| r.style.box_.text_decoration.strikethrough);

    for run in &mut b.layout.inline_runs {
        if run.text_offset < range.end && run.text_offset + run.length > range.start {
            run.style.box_.text_decoration.strikethrough = !was;
        }
    }
}

/// Set font size (in px) on overlapping runs.
pub fn set_font_size(b: &mut WebCore, range: &TextRange, size_px: f32) {
    let mut changed = false;
    for run in &mut b.layout.inline_runs {
        if run.text_offset < range.end && run.text_offset + run.length > range.start {
            run.style.font.font_size = CssLength::Px(size_px);
            run.metrics = None;
            changed = true;
        }
    }
    if changed {
        mark_layout_dirty(b);
    }
}

/// Set font family on overlapping runs.
pub fn set_font_family(b: &mut WebCore, range: &TextRange, family: &str) {
    let mut changed = false;
    for run in &mut b.layout.inline_runs {
        if run.text_offset < range.end && run.text_offset + run.length > range.start {
            run.style.font.font_family = family.to_string();
            run.metrics = None;
            changed = true;
        }
    }
    if changed {
        mark_layout_dirty(b);
    }
}

/// Set text color on overlapping runs.
pub fn set_text_color(b: &mut WebCore, range: &TextRange, color: Color) {
    for run in &mut b.layout.inline_runs {
        if run.text_offset < range.end && run.text_offset + run.length > range.start {
            run.style.text.color = color;
        }
    }
}

/// Set background color on overlapping runs.
pub fn set_bg_color(b: &mut WebCore, range: &TextRange, color: Color) {
    for run in &mut b.layout.inline_runs {
        if run.text_offset < range.end && run.text_offset + run.length > range.start {
            run.style.background.background_color = color;
        }
    }
}

// ─── Undo/Redo ────────────────────────────────────────────────────────────────

/// A snapshot for undo/redo (clones the whole document tree).
pub struct UndoEntry {
    /// Serialized snapshot (caret/selection positions baked in as metadata).
    pub doc: Document,
    pub caret_pos: usize,
    pub sel_start: usize,
    pub sel_end: usize,
}

/// Simple undo/redo stack (max 500 entries).
pub struct UndoStack {
    undo: Vec<UndoEntry>,
    redo: Vec<UndoEntry>,
}

impl Default for UndoStack {
    fn default() -> Self {
        Self::new()
    }
}

impl UndoStack {
    pub fn new() -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// Snapshot the current document state before a mutation.
    pub fn push(&mut self, doc: Document, caret_pos: usize, sel_start: usize, sel_end: usize) {
        self.undo.push(UndoEntry {
            doc,
            caret_pos,
            sel_start,
            sel_end,
        });
        if self.undo.len() > 500 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Undo: moves current doc → redo, returns previous entry.
    pub fn undo(
        &mut self,
        current_doc: Document,
        current_caret: usize,
        current_sel_start: usize,
        current_sel_end: usize,
    ) -> Option<UndoEntry> {
        let entry = self.undo.pop()?;
        self.redo.push(UndoEntry {
            doc: current_doc,
            caret_pos: current_caret,
            sel_start: current_sel_start,
            sel_end: current_sel_end,
        });
        Some(entry)
    }

    /// Redo: moves current doc → undo, returns next entry.
    pub fn redo(
        &mut self,
        current_doc: Document,
        current_caret: usize,
        current_sel_start: usize,
        current_sel_end: usize,
    ) -> Option<UndoEntry> {
        let entry = self.redo.pop()?;
        self.undo.push(UndoEntry {
            doc: current_doc,
            caret_pos: current_caret,
            sel_start: current_sel_start,
            sel_end: current_sel_end,
        });
        Some(entry)
    }
}

// ─── Editor ──────────────────────────────────────────────────────────────────

/// High-level editor state and operations.
#[derive(Debug, Clone)]
pub struct Editor {
    pub caret_box: Option<u32>,
    pub caret_local: usize,
    pub sel_anchor: usize,
    selection_anchor_box: Option<u32>,
    pub sel_start: usize,
    pub sel_end: usize,
    pub caret_visible: bool,
    pub last_blink: Instant,
    pub mouse_down: bool,
    pub has_focus: bool,
    pub read_only: bool,
    pub(crate) design_mode: bool,
    selection_only: bool,
    /// css-ui-4 §5.1: the `(owner, start, end)` text range of the
    /// `user-select: contain` element a mouse selection started in, after
    /// that element's id.
    selection_contain: Option<(u32, u32, usize, usize)>,
    /// Set to `true` immediately after `insert_br` so that:
    /// (a) rendering prefers the start of the next line over the end of
    ///     the previous one when the caret sits at an exact line boundary,
    /// (b) `insert_char` skips past the pre-`<br>` text node and inserts
    ///     into the text node that follows the `<br>`.
    /// Cleared by any other caret movement or character insertion.
    pub caret_at_line_start: bool,
    /// The previous primary press `(time, point, count)`, for the platform
    /// multi-click convention: a second press within 500 ms and 4 px selects
    /// a word, a third a paragraph (not specified by CSS or HTML).
    click_streak: Option<(Instant, (f32, f32), u8)>,
    /// The granularity a mouse selection extends by while dragging, with the
    /// `(owner, start, end)` unit the press selected.
    drag_unit: Option<(SelectionUnit, u32, usize, usize)>,
    /// The document's `Selection` in DOM boundary points (`selection_api`).
    pub(crate) dom_selection: selection_api::DomSelection,
}

/// The unit a multi-click selects and its drag extends by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectionUnit {
    Word,
    Paragraph,
}

impl SelectionUnit {
    fn for_clicks(count: u8) -> Option<Self> {
        match count {
            0 | 1 => None,
            2 => Some(Self::Word),
            _ => Some(Self::Paragraph),
        }
    }

    /// The unit's `[start, end)` byte range in `text` around `offset`.
    /// A word is a Unicode word-boundary segment (UAX #29), so a press on a
    /// space selects that run of spaces. A paragraph ends at preserved line
    /// feeds and at the zero-width `breaks` of `<br>` elements; an offset on
    /// a `<br>` belongs to the paragraph after it when `after_break`. Words
    /// also end at `breaks`.
    fn range(self, text: &str, offset: usize, breaks: &[usize], after_break: bool)
        -> (usize, usize) {
        use unicode_segmentation::UnicodeSegmentation;
        let offset = offset.min(text.len());
        match self {
            Self::Word => {
                // A press past a line's end (on its line feed or the text's
                // end) selects the word before it, as browsers do.
                let mut previous = (offset, offset);
                for (start, word) in text.split_word_bound_indices() {
                    let end = start + word.len();
                    if offset < end {
                        if word.starts_with(['\n', '\r']) && start > 0 {
                            return previous;
                        }
                        // A `<br>` is a word boundary: text either side of it
                        // never joins into one word.
                        let (mut lo, mut hi) = (start, end);
                        for &at in breaks {
                            if at > lo && at < hi {
                                if offset < at || (offset == at && !after_break) {
                                    hi = at;
                                } else {
                                    lo = at;
                                }
                            }
                        }
                        return (lo, hi);
                    }
                    previous = (start, end);
                }
                previous
            }
            Self::Paragraph => {
                // (end of a paragraph, start of the next) at each break.
                let mut bounds: Vec<(usize, usize)> = breaks.iter().map(|&at| (at, at))
                    .chain(text.match_indices('\n').map(|(at, _)| (at, at + 1)))
                    .collect();
                bounds.sort_unstable();
                let (mut start, mut end) = (0, text.len());
                for (stop, next) in bounds {
                    if next < offset || (next == offset && (after_break || stop < next)) {
                        start = next;
                    } else if stop >= offset {
                        end = stop;
                        break;
                    }
                }
                (start, end.max(start))
            }
        }
    }
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            caret_box: None,
            caret_local: 0,
            sel_anchor: 0,
            selection_anchor_box: None,
            sel_start: 0,
            sel_end: 0,
            caret_visible: true,
            last_blink: Instant::now(),
            mouse_down: false,
            has_focus: false,
            read_only: true,
            design_mode: false,
            selection_only: false,
            dom_selection: Default::default(),
            selection_contain: None,
            caret_at_line_start: false,
            click_streak: None,
            drag_unit: None,
        }
    }
}

impl Editor {
    pub fn new() -> Self {
        Self::default()
    }

    fn is_editable(&self, root: &WebCore, id: u32) -> bool {
        editable_in_document_tree(root, id, self.design_mode)
    }

    pub fn has_selection(&self) -> bool {
        self.sel_start < self.sel_end
            || self
                .selection_anchor_box
                .is_some_and(|id| Some(id) != self.caret_box)
    }

    /// Ranges in rendered-text byte offsets, grouped by the layout container
    /// that owns their line geometry. These are not DOM Range UTF-16 offsets.
    pub(crate) fn selection_segments(&self, root: &WebCore) -> Vec<(u32, usize, usize)> {
        let Some(focus) = self.caret_box else {
            return Vec::new();
        };
        let anchor = self.selection_anchor_box.unwrap_or(focus);
        if !self.has_selection() {
            return Vec::new();
        }
        fn collect(
            root: &WebCore,
            node: &WebCore,
            parent: UserSelect,
            only: Option<u32>,
            boxes: &mut Vec<(u32, usize, Vec<(usize, usize)>)>,
        ) {
            // An outside `::marker` box lays out its own lines, but marker
            // text is never selected or copied (css-lists-3 §3.1; Chrome 157
            // copies none).
            if node.style.box_.display == crate::types::Display::None || node.tag == "::marker" {
                return;
            }
            let used = used_user_select(root, node, parent);
            if node.node_id != 0
                && only.is_none_or(|id| node.node_id == id)
                && (only == Some(node.node_id)
                    || !node.layout.line_cache.is_empty()
                    || node
                        .children
                        .iter()
                        .any(|child| child.node_id == 0 && !child.layout.line_cache.is_empty()))
            {
                let len = crate::layout::inline_layout::collect_flat_text(node).len();
                let mut ranges = Vec::new();
                append_selectable_text_ranges(root, node, used, 0, len, &mut ranges);
                let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
                for (start, end) in ranges {
                    if let Some(last) = merged.last_mut().filter(|last| last.1 == start) {
                        last.1 = end;
                    } else {
                        merged.push((start, end));
                    }
                }
                boxes.push((node.node_id, len, merged));
            }
            for child in &node.children {
                collect(root, child, used, only, boxes);
            }
        }
        let mut boxes = Vec::new();
        collect(
            root,
            root,
            UserSelect::Text,
            (anchor == focus).then_some(focus),
            &mut boxes,
        );
        let Some(a) = boxes.iter().position(|(id, _, _)| *id == anchor) else {
            return Vec::new();
        };
        let Some(f) = boxes.iter().position(|(id, _, _)| *id == focus) else {
            return Vec::new();
        };
        let (start, end, start_offset, end_offset) = if a == f {
            (a, f, self.sel_start, self.sel_end)
        } else if a < f {
            (a, f, self.sel_anchor, self.caret_local)
        } else {
            (f, a, self.caret_local, self.sel_anchor)
        };
        boxes[start..=end]
            .iter()
            .enumerate()
            .flat_map(|(index, (id, len, ranges))| {
                let len = *len;
                let lo = if index == 0 { start_offset.min(len) } else { 0 };
                let hi = if start + index == end {
                    end_offset.min(len)
                } else {
                    len
                };
                ranges.iter().filter_map(move |&(range_start, range_end)| {
                    let start = lo.max(range_start);
                    let end = hi.min(range_end);
                    (start < end).then_some((*id, start, end))
                })
            })
            .collect()
    }

    pub fn caret_info(&self) -> Option<(u32, usize)> {
        if self.selection_only {
            None
        } else {
            self.caret_box.map(|id| (id, self.caret_local))
        }
    }

    pub fn sel_args(&self) -> (Option<usize>, Option<usize>) {
        if self.has_selection() {
            (Some(self.sel_start), Some(self.sel_end))
        } else {
            (None, None)
        }
    }

    pub fn set_caret_from_hit(&mut self, node_id: u32, local: usize, extend: bool) {
        self.selection_only = false;
        let extend = extend && self.caret_box == Some(node_id);
        if !extend {
            self.sel_anchor = local;
            self.selection_anchor_box = Some(node_id);
            self.sel_start = local;
            self.sel_end = local;
        }
        self.caret_box = Some(node_id);
        self.caret_local = local;
        if extend && self.caret_box == Some(node_id) {
            self.sel_start = self.sel_anchor.min(local);
            self.sel_end = self.sel_anchor.max(local);
        }
        self.caret_visible = true;
        self.last_blink = Instant::now();
    }

    pub fn move_left(&mut self, flat: &str, extend: bool) {
        let pos = self.caret_local;
        if !extend && self.has_selection() {
            let new = self.sel_start;
            self.collapse_to(new);
            return;
        }
        let new = adjacent_grapheme_boundary(flat, pos, false);
        self.move_to(new, extend);
    }

    pub fn move_right(&mut self, flat: &str, extend: bool) {
        let pos = self.caret_local;
        if !extend && self.has_selection() {
            let new = self.sel_end;
            self.collapse_to(new);
            return;
        }
        let new = adjacent_grapheme_boundary(flat, pos, true);
        self.move_to(new, extend);
    }

    pub fn move_to(&mut self, new_pos: usize, extend: bool) {
        self.caret_local = new_pos;
        if !extend {
            self.sel_anchor = new_pos;
            self.sel_start = new_pos;
            self.sel_end = new_pos;
        } else {
            self.sel_start = self.sel_anchor.min(new_pos);
            self.sel_end = self.sel_anchor.max(new_pos);
        }
        self.caret_visible = true;
        self.last_blink = Instant::now();
    }

    pub fn collapse_to(&mut self, pos: usize) {
        self.caret_local = pos;
        self.selection_anchor_box = self.caret_box;
        self.sel_anchor = pos;
        self.sel_start = pos;
        self.sel_end = pos;
        self.caret_visible = true;
        self.last_blink = Instant::now();
        self.caret_at_line_start = false;
    }

    /// The multi-click `unit` around `offset` in `owner`'s flat text, kept
    /// inside a started-in `user-select: contain` range. `None` when the unit
    /// is empty.
    fn unit_range(&self, root: &WebCore, unit: SelectionUnit, owner: u32, offset: usize,
        doc_y: Option<f32>) -> Option<(usize, usize)> {
        fn find(node: &WebCore, id: u32) -> Option<&WebCore> {
            if node.node_id == id { return Some(node); }
            node.children.iter().find_map(|child| find(child, id))
        }
        fn brs<'a>(node: &'a WebCore, out: &mut Vec<&'a WebCore>) {
            for child in &node.children {
                if child.tag == "br" { out.push(child); } else { brs(child, out); }
            }
        }
        let owner_node = find(root, owner)?;
        let text = crate::layout::inline_layout::collect_flat_text(owner_node);
        let mut breaks = Vec::new();
        {
            let mut nodes = Vec::new();
            brs(owner_node, &mut nodes);
            breaks.extend(nodes.into_iter().take(1024).filter_map(|br|
                crate::layout::inline_layout::flat_text_child_range(owner_node, br)
                    .map(|(start, _)| start)));
        }
        // A press on a line that starts at a `<br>` offset is after it.
        let after_break = doc_y.is_some_and(|y| owner_node.layout.line_cache.iter().any(|line|
            line.text_start == offset && y >= line.y && y < line.y + line.height));
        let (mut start, mut end) = unit.range(&text, offset, &breaks, after_break);
        if let Some((_, contain_owner, lo, hi)) = self.selection_contain
            && contain_owner == owner
        {
            start = start.clamp(lo, hi);
            end = end.clamp(lo, hi);
        }
        (start < end).then_some((start, end))
    }

    /// Forget the previous press, so the next one counts as a first click.
    pub fn click_streak_reset(&mut self) {
        self.click_streak = None;
    }

    fn select_entire_node(&mut self, root: &WebCore, node: &WebCore) {
        let (owner, start, end) = node_selection_range(root, node);
        self.selection_only = false;
        self.caret_box = Some(owner);
        self.selection_anchor_box = Some(owner);
        self.caret_local = end;
        self.sel_anchor = start;
        self.sel_start = start;
        self.sel_end = end;
        self.caret_visible = true;
        self.last_blink = Instant::now();
        self.caret_at_line_start = false;
    }

    /// Clamp a drag point to the started-in `contain` element's text range.
    /// A point in another box clamps to the edge it lies beyond.
    fn contain_drag_point(&self, root: &WebCore, hit_node: u32, offset: usize,
        doc_pt: (f32, f32)) -> Option<(u32, usize)> {
        fn find(node: &WebCore, id: u32) -> Option<&WebCore> {
            if node.node_id == id { return Some(node); }
            node.children.iter().find_map(|child| find(child, id))
        }
        let (contain, owner, start, end) = self.selection_contain?;
        if hit_node == owner {
            return Some((owner, offset.clamp(start, end)));
        }
        let rect = find(root, contain).map(|node| node.layout.border_rect)?;
        let before = doc_pt.1 < rect.y || doc_pt.1 <= rect.y + rect.h && doc_pt.0 < rect.x + rect.w * 0.5;
        Some((owner, if before { start } else { end }))
    }
}

/// The `(owner, start, end)` text range selecting all of `node`: its range in
/// the inline formatting context owning it, or its own flat text.
fn node_selection_range(root: &WebCore, node: &WebCore) -> (u32, usize, usize) {
        fn inline_range(
            owner: &WebCore,
            target: u32,
            inherited: (u32, usize),
        ) -> Option<(u32, usize, usize)> {
            let (owner_id, base) = if owner.node_id == 0 {
                inherited
            } else {
                (owner.node_id, 0)
            };
            if owner_id != 0 && !owner.layout.line_cache.is_empty() {
                let mut range: Option<(usize, usize)> = None;
                for run in &owner.layout.inline_runs {
                    let mut descendant = owner;
                    let belongs = run.path.iter().any(|&index| {
                        let Some(child) = descendant.children.get(index) else {
                            return false;
                        };
                        descendant = child;
                        descendant.node_id == target
                    });
                    if belongs {
                        let end = run.text_offset + run.length;
                        range = Some(range.map_or((run.text_offset, end), |(lo, hi)| {
                            (lo.min(run.text_offset), hi.max(end))
                        }));
                    }
                }
                if let Some((start, end)) = range {
                    return Some((owner_id, base + start, base + end));
                }
            }
            owner.children.iter().find_map(|child| {
                let child_base = if child.node_id == 0 {
                    crate::layout::inline_layout::flat_text_child_range(owner, child)
                        .map_or(base, |(start, _)| base + start)
                } else {
                    0
                };
                inline_range(child, target, (owner_id, child_base))
            })
        }
        if node.style.box_.display == crate::types::Display::Inline {
            inline_range(root, node.node_id, (0, 0))
        } else {
            None
        }
        .unwrap_or_else(|| {
            (
                node.node_id,
                0,
                crate::layout::inline_layout::collect_flat_text(node).len(),
            )
        })
}

impl Editor {

    pub fn blink_update(&mut self) -> bool {
        if self.last_blink.elapsed() >= Duration::from_millis(CARET_BLINK_MS) {
            self.caret_visible = !self.caret_visible;
            self.last_blink = Instant::now();
            true
        } else {
            false
        }
    }

    pub fn next_blink_deadline(&self) -> Instant {
        self.last_blink + Duration::from_millis(CARET_BLINK_MS)
    }

    /// Primary mouse event handler for selection/caret.
    pub fn handle_mouse_event(
        &mut self,
        root: &WebCore,
        etype: HtmlEventType,
        doc_pt: (f32, f32),
        button: u8,
    ) -> bool {
        self.handle_mouse_event_scrolled(root, etype, doc_pt, (0.0, 0.0), button)
    }

    pub fn handle_mouse_event_scrolled(
        &mut self,
        root: &WebCore,
        etype: HtmlEventType,
        doc_pt: (f32, f32),
        scroll: (f32, f32),
        button: u8,
    ) -> bool {
        self.handle_mouse_event_scrolled_with_modifiers(root, etype, doc_pt, scroll, button, false)
    }

    pub(crate) fn handle_mouse_event_scrolled_with_modifiers(
        &mut self,
        root: &WebCore,
        etype: HtmlEventType,
        doc_pt: (f32, f32),
        scroll: (f32, f32),
        button: u8,
        shift: bool,
    ) -> bool {
        if button != 0 {
            return false;
        }
        match etype {
            HtmlEventType::MouseDown => {
                self.mouse_down = true;
                self.has_focus = true;
                self.drag_unit = None;
                let now = Instant::now();
                let clicks = match self.click_streak {
                    Some((at, point, count))
                        if !shift
                            && now.duration_since(at) <= Duration::from_millis(500)
                            && (point.0 - doc_pt.0).abs() <= 4.0
                            && (point.1 - doc_pt.1).abs() <= 4.0 =>
                    {
                        count.saturating_add(1).min(3)
                    }
                    _ => 1,
                };
                self.click_streak = Some((now, doc_pt, clicks));
                if let Some(hit) =
                    crate::layout::hit_test::point_to_hit_scrolled(root, doc_pt, scroll, button)
                {
                    let (used, all_node, contain) = user_select_context(root, hit.node_id, hit.local_offset)
                        .unwrap_or((UserSelect::Text, None, None));
                    if used == UserSelect::None {
                        self.mouse_down = false;
                        return false;
                    }
                    if !shift {
                        // Selections are single-box, so only a `contain` range in the
                        // hit's own text can bound the drag.
                        self.selection_contain = contain.and_then(|node| {
                            let (owner, start, end) = node_selection_range(root, node);
                            (owner == hit.node_id).then_some((node.node_id, owner, start, end))
                        });
                    }
                    let selection_only = self.read_only && !self.is_editable(root, hit.node_id);
                    if let Some(all_node) = all_node {
                        self.select_entire_node(root, all_node);
                        self.selection_only = selection_only;
                        return true;
                    }
                    if shift && self.caret_box.is_some() {
                        self.caret_box = Some(hit.node_id);
                        self.caret_local = hit.local_offset;
                        self.sel_start = self.sel_anchor.min(hit.local_offset);
                        self.sel_end = self.sel_anchor.max(hit.local_offset);
                    } else if let Some((unit, (start, end))) = SelectionUnit::for_clicks(clicks)
                        .and_then(|unit| {
                            self.unit_range(root, unit, hit.node_id, hit.local_offset, Some(doc_pt.1))
                                .map(|range| (unit, range))
                        })
                    {
                        self.set_caret_from_hit(hit.node_id, start, false);
                        self.set_caret_from_hit(hit.node_id, end, true);
                        self.drag_unit = Some((unit, hit.node_id, start, end));
                    } else {
                        self.set_caret_from_hit(hit.node_id, hit.local_offset, false);
                    }
                    self.selection_only = selection_only;
                    return true;
                }
            }
            HtmlEventType::MouseMove => {
                if self.mouse_down {
                    // A press that turned into a drag is not a click.
                    if self.click_streak.is_some_and(|(_, point, _)|
                        (point.0 - doc_pt.0).abs() > 4.0 || (point.1 - doc_pt.1).abs() > 4.0)
                    {
                        self.click_streak = None;
                    }
                    if let Some(hit) =
                        crate::layout::hit_test::point_to_hit_scrolled(root, doc_pt, scroll, button)
                    {
                        if let Some((owner, offset)) =
                            self.contain_drag_point(root, hit.node_id, hit.local_offset, doc_pt)
                        {
                            self.caret_box = Some(owner);
                            self.caret_local = offset;
                            self.sel_start = self.sel_anchor.min(offset);
                            self.sel_end = self.sel_anchor.max(offset);
                            self.caret_visible = true;
                            return true;
                        }
                        let (used, all_node, _) =
                            user_select_context(root, hit.node_id, hit.local_offset)
                                .unwrap_or((UserSelect::Text, None, None));
                        if used == UserSelect::None {
                            return false;
                        }
                        if let Some(all_node) = all_node {
                            self.select_entire_node(root, all_node);
                            return true;
                        }
                        if let Some((unit, owner, start, end)) = self.drag_unit
                            .filter(|unit| unit.1 == hit.node_id)
                        {
                            // A multi-click drag grows by whole units from the
                            // unit first selected, in the drag's direction.
                            if let Some((lo, hi)) =
                                self.unit_range(root, unit, owner, hit.local_offset, Some(doc_pt.1))
                            {
                                let (anchor, focus) = if lo < start {
                                    (end, lo)
                                } else {
                                    (start, hi.max(end))
                                };
                                self.selection_anchor_box = Some(owner);
                                self.caret_box = Some(owner);
                                self.sel_anchor = anchor;
                                self.caret_local = focus;
                                self.sel_start = anchor.min(focus);
                                self.sel_end = anchor.max(focus);
                                self.caret_visible = true;
                                return true;
                            }
                        }
                        if self.caret_box.is_some() {
                            self.caret_box = Some(hit.node_id);
                            self.caret_local = hit.local_offset;
                            self.sel_start = self.sel_anchor.min(hit.local_offset);
                            self.sel_end = self.sel_anchor.max(hit.local_offset);
                            self.caret_visible = true;
                            return true;
                        }
                    }
                }
            }
            HtmlEventType::MouseUp => {
                self.mouse_down = false;
            }
            _ => {}
        }
        false
    }

    /// Primary keyboard event handler. Returns true if redraw needed.
    pub fn handle_key_event(
        &mut self,
        root: &mut WebCore,
        etype: HtmlEventType,
        key_code: u32,
        ch: Option<char>,
        ctrl: bool,
    ) -> bool {
        self.handle_key_event_with_modifiers(root, etype, key_code, ch, ctrl, false)
    }

    pub fn handle_key_event_with_modifiers(
        &mut self,
        root: &mut WebCore,
        etype: HtmlEventType,
        key_code: u32,
        ch: Option<char>,
        _ctrl: bool,
        shift: bool,
    ) -> bool {
        let selecting_with_keyboard = shift && matches!(key_code, 37 | 39);
        if self
            .selection_anchor_box
            .is_some_and(|id| Some(id) != self.caret_box)
            && !matches!(key_code, 37 | 39)
        {
            // Mutations need DOM-source boundaries, not offsets belonging to
            // different rendered containers. Do not apply a foreign offset.
            return false;
        }
        if self.selection_only && !selecting_with_keyboard {
            return false;
        }
        if self.read_only {
            // A caret in a descendant inherits its editing permission.
            let is_editable = self
                .caret_box
                .is_some_and(|id| self.is_editable(root, id));
            if !is_editable && !selecting_with_keyboard {
                return false;
            }
        }
        if etype != HtmlEventType::KeyDown && etype != HtmlEventType::KeyPress {
            return false;
        }

        let caret_id = match self.caret_box {
            Some(id) => id,
            None => return false,
        };

        match key_code {
            37 => {
                // ArrowLeft
                if let Some(b) = find_box_mut(root, caret_id) {
                    let flat = crate::layout::inline_layout::collect_flat_text(b);
                    self.move_left(&flat, shift);
                    return true;
                }
                return false;
            }
            39 => {
                // ArrowRight
                if let Some(b) = find_box_mut(root, caret_id) {
                    let flat = crate::layout::inline_layout::collect_flat_text(b);
                    self.move_right(&flat, shift);
                    return true;
                }
                return false;
            }
            8 => {
                // Backspace
                self.delete_selection_or_before(root);
                return true;
            }
            46 => {
                // Delete
                self.delete_selection_or_at(root);
                return true;
            }
            13 => {
                // Enter — split the current block into two siblings
                self.insert_newline(root);
                return true;
            }
            _ => {
                if let Some(c) = ch {
                    if !c.is_control() {
                        self.insert_char(root, c);
                        return true;
                    }
                }
            }
        }
        false
    }

    pub fn insert_char(&mut self, root: &mut WebCore, ch: char) {
        let mut encoded = [0; 4];
        self.insert_text(root, ch.encode_utf8(&mut encoded));
    }

    pub fn insert_text(&mut self, root: &mut WebCore, text: &str) {
        let caret_nid = match self.caret_box {
            Some(id) => id,
            None => return,
        };
        // Consume the line-start flag before any mutation (collapse_to will clear it too).
        let at_line_start = self.caret_at_line_start;
        if let Some(container) = find_box_mut(root, caret_nid) {
            if self.has_selection() {
                let s = self.sel_start;
                let e = self.sel_end;
                delete_range_full(container, s, e);
                self.collapse_to(s);
            }
            // When the caret was placed at the start of a new visual line (right after
            // a <br>), use strict mode: text nodes at their exact end are skipped so
            // that the character lands in the node *after* the <br>, not before it.
            let result = if at_line_start {
                find_node_offset_after_br(container, self.caret_local)
            } else {
                find_node_offset_mut(container, self.caret_local)
            };
            match result {
                Ok((leaf, local)) => {
                    leaf.text.insert_str(local, text);
                    self.caret_local += text.len();
                    self.collapse_to(self.caret_local);
                }
                Err(_) => {
                    let ins = self.caret_local.min(container.text.len());
                    container.text.insert_str(ins, text);
                    self.caret_local += text.len();
                    self.collapse_to(self.caret_local);
                }
            }
            mark_layout_dirty(container);
        }
        propagate_dirty_to_root(root, caret_nid);
    }

    pub fn delete_selection_or_before(&mut self, root: &mut WebCore) {
        let caret_nid = match self.caret_box {
            Some(id) => id,
            None => return,
        };
        if let Some(node) = find_box_mut(root, caret_nid) {
            if self.has_selection() {
                let s = self.sel_start;
                let e = self.sel_end;
                delete_range_full(node, s, e);
                self.collapse_to(s);
                mark_layout_dirty(node);
            } else if self.caret_local > 0 {
                let flat = crate::layout::inline_layout::collect_flat_text(node);
                let new_off = prev_char_boundary(&flat, self.caret_local);
                delete_range_full(node, new_off, self.caret_local);
                self.collapse_to(new_off);
                mark_layout_dirty(node);
            }
        }
        propagate_dirty_to_root(root, caret_nid);
    }

    pub fn delete_selection_or_at(&mut self, root: &mut WebCore) {
        let caret_nid = match self.caret_box {
            Some(id) => id,
            None => return,
        };
        if let Some(node) = find_box_mut(root, caret_nid) {
            if self.has_selection() {
                let s = self.sel_start;
                let e = self.sel_end;
                delete_range_full(node, s, e);
                self.collapse_to(s);
                mark_layout_dirty(node);
            } else {
                let flat = crate::layout::inline_layout::collect_flat_text(node);
                if self.caret_local < flat.len() {
                    let next_off = next_char_boundary(&flat, self.caret_local);
                    delete_range_full(node, self.caret_local, next_off);
                    self.collapse_to(self.caret_local);
                    mark_layout_dirty(node);
                }
            }
        }
        propagate_dirty_to_root(root, caret_nid);
    }

    /// Split the current block element at the caret position, creating a new sibling block.
    /// Uses the DOM API (create_element, insert_after, set_text_content) instead of
    /// direct Vec manipulation.
    pub fn insert_newline(&mut self, root: &mut WebCore) {
        let caret_nid = match self.caret_box {
            Some(id) => id,
            None => return,
        };

        // Delete selection first.
        if self.has_selection() {
            let (s, e) = (self.sel_start, self.sel_end);
            if let Some(b) = find_box_mut(root, caret_nid) {
                delete_range_full(b, s, e);
            }
            self.collapse_to(s);
        }

        // Peek at the tag.
        let block_tag = match find_box_mut(root, caret_nid) {
            Some(b) => b.tag.clone(),
            None => return,
        };

        // Non-prose containers get a <br> instead.
        if !is_prose_tag(&block_tag) {
            self.insert_br(root);
            return;
        }

        let split_at = self.caret_local;

        // Get text after the split point, then remove it from the current block.
        let (tag, after_text) = match find_box_mut(root, caret_nid) {
            Some(b) => {
                let flat = crate::layout::inline_layout::collect_flat_text(b);
                let split = split_at.min(flat.len());
                let after = flat[split..].to_string();
                let flen = flat.len();
                delete_range_full(b, split, flen);
                mark_layout_dirty(b);
                (b.tag.clone(), after)
            }
            None => return,
        };

        // Create new sibling block via DOM API, inheriting style from the original.
        let new_tag = if is_block_tag(&tag) {
            tag.as_str()
        } else {
            "p"
        };
        let mut new_block = create_element(new_tag);
        // Copy the computed style from the source block so the new block inherits
        // font, color, etc. without needing a full cascade.
        if let Some(src) = find_box_mut(root, caret_nid) {
            new_block.style = src.style.clone();
            std::sync::Arc::make_mut(&mut new_block.style).hover_style = None;
            std::sync::Arc::make_mut(&mut new_block.style).active_style = None;
            std::sync::Arc::make_mut(&mut new_block.style).visited_style = None;
        }
        mark_layout_dirty(&mut new_block);

        // Add text content to the new block.
        if !after_text.is_empty() {
            set_text_content(&mut new_block, &after_text);
        }
        let new_block_id = new_block.node_id;

        // Insert after the current block using the parent.
        if let Some(parent) = find_parent_mut_by_id(root, caret_nid) {
            insert_after(parent, caret_nid, new_block);
            mark_layout_dirty(parent);
        }

        // Move caret to start of new block.
        self.caret_box = Some(new_block_id);
        self.collapse_to(0);
        propagate_dirty_to_root(root, new_block_id);
    }

    /// Insert a `<br>` at the caret position (soft line break within the current block).
    /// Insert a `<br>` at the caret position. Uses DOM API.
    pub fn insert_br(&mut self, root: &mut WebCore) {
        let caret_nid = match self.caret_box {
            Some(id) => id,
            None => return,
        };

        if self.has_selection() {
            let (s, e) = (self.sel_start, self.sel_end);
            if let Some(b) = find_box_mut(root, caret_nid) {
                delete_range_full(b, s, e);
            }
            self.collapse_to(s);
        }

        let caret = self.caret_local;

        // Find the leaf text node and split at the caret position.
        let leaf_nid;
        let local_off;
        {
            let container = match find_box_mut(root, caret_nid) {
                Some(c) => c,
                None => return,
            };
            match find_node_offset_mut(container, caret) {
                Ok((leaf, local)) => {
                    leaf_nid = leaf.node_id;
                    local_off = local;
                }
                Err(_) => {
                    // Caret is past end — append <br> via DOM API
                    let br = create_element("br");
                    append_child(container, br);
                    mark_layout_dirty(container);
                    self.collapse_to(caret);
                    self.caret_at_line_start = true;
                    propagate_dirty_to_root(root, caret_nid);
                    return;
                }
            }
        }

        // Split the text node at the caret and insert <br> between the halves.
        split_node_with_br(root, leaf_nid, local_off);
        if let Some(b) = find_box_mut(root, caret_nid) {
            mark_layout_dirty(b);
        }
        self.collapse_to(caret);
        self.caret_at_line_start = true;
        propagate_dirty_to_root(root, caret_nid);
    }

    /// Toggle the current block between a plain block (`<p>`) and a list item (`<ul><li>`).
    pub fn toggle_bullet_list(&mut self, root: &mut WebCore) {
        let caret_nid = match self.caret_box {
            Some(id) => id,
            None => return,
        };

        let is_li = find_box_mut(root, caret_nid)
            .map(|b| b.tag == "li")
            .unwrap_or(false);

        if is_li {
            // Unwrap: convert <li> back to <p>, remove <ul> wrapper if now empty.
            if let Some(ul) = find_parent_mut_by_id(root, caret_nid) {
                if ul.tag == "ul" || ul.tag == "ol" {
                    let ul_nid = ul.node_id;
                    if let Some(li_idx) = ul.children.iter().position(|c| c.node_id == caret_nid) {
                        ul.children[li_idx].tag = "p".to_string();
                        apply_property(
                            std::sync::Arc::make_mut(&mut ul.children[li_idx].style),
                            "display",
                            "block",
                        );
                        self.caret_box = Some(ul.children[li_idx].node_id);

                        // If the list now has only this one element, unwrap the <ul>
                        if ul.children.len() == 1 {
                            if let Some(gp) = find_parent_mut_by_id(root, ul_nid) {
                                if let Some(ul_idx) =
                                    gp.children.iter().position(|c| c.node_id == ul_nid)
                                {
                                    let mut ul_box = gp.children.remove(ul_idx);
                                    let p_box = ul_box.children.remove(0);
                                    gp.children.insert(ul_idx, p_box);

                                    self.caret_box = Some(gp.children[ul_idx].node_id);
                                }
                            }
                        }
                    }
                }
            }
        } else {
            // Wrap block in <ul><li>.
            if let Some(parent) = find_parent_mut_by_id(root, caret_nid) {
                if let Some(idx) = parent.children.iter().position(|c| c.node_id == caret_nid) {
                    let block = parent.children.remove(idx);
                    let mut li = WebCore::new("li");
                    apply_property(
                        std::sync::Arc::make_mut(&mut li.style),
                        "display",
                        "list-item",
                    );
                    li.text = block.text;
                    li.children = block.children;
                    li.layout.inline_runs = block.layout.inline_runs;
                    let mut ul = WebCore::new("ul");
                    apply_property(std::sync::Arc::make_mut(&mut ul.style), "display", "block");
                    ul.children.push(li);
                    parent.children.insert(idx, ul);

                    self.caret_box = Some(parent.children[idx].children[0].node_id);
                }
            }
        }
    }

    /// Increase the left indent of the current block by `step_px` pixels.
    pub fn increase_indent(&mut self, root: &mut WebCore, step_px: f32) {
        let caret_nid = match self.caret_box {
            Some(id) => id,
            None => return,
        };
        if let Some(b) = find_box_mut(root, caret_nid) {
            let current = match b.style.spacing.margin_left {
                CssLength::Px(v) => v,
                _ => 0.0,
            };
            let new_val = format!("{}px", current + step_px);
            apply_property(
                std::sync::Arc::make_mut(&mut b.style),
                "margin-left",
                &new_val,
            );
            let style_str = b.attributes.entry_or_default("style");
            upsert_style_attr_prop(style_str, "margin-left", &new_val);
        }
    }

    /// Decrease the left indent of the current block by `step_px` pixels (minimum 0).
    pub fn decrease_indent(&mut self, root: &mut WebCore, step_px: f32) {
        let caret_nid = match self.caret_box {
            Some(id) => id,
            None => return,
        };
        if let Some(b) = find_box_mut(root, caret_nid) {
            let current = match b.style.spacing.margin_left {
                CssLength::Px(v) => v,
                _ => 0.0,
            };
            let new_val = format!("{}px", (current - step_px).max(0.0));
            apply_property(
                std::sync::Arc::make_mut(&mut b.style),
                "margin-left",
                &new_val,
            );
            let style_str = b.attributes.entry_or_default("style");
            upsert_style_attr_prop(style_str, "margin-left", &new_val);
        }
    }

    /// Wrap the current block in a `<blockquote>`.
    pub fn increase_quote_level(&mut self, root: &mut WebCore) {
        let caret_nid = match self.caret_box {
            Some(id) => id,
            None => return,
        };
        if let Some(parent) = find_parent_mut_by_id(root, caret_nid) {
            if let Some(idx) = parent.children.iter().position(|c| c.node_id == caret_nid) {
                let block = parent.children.remove(idx);
                let mut bq = WebCore::new("blockquote");
                apply_property(std::sync::Arc::make_mut(&mut bq.style), "display", "block");
                apply_property(
                    std::sync::Arc::make_mut(&mut bq.style),
                    "margin-left",
                    "40px",
                );
                bq.children.push(block);
                parent.children.insert(idx, bq);

                self.caret_box = Some(parent.children[idx].children[0].node_id);
            }
        }
    }

    /// Unwrap one level of `<blockquote>` around the current block.
    pub fn decrease_quote_level(&mut self, root: &mut WebCore) {
        let caret_nid = match self.caret_box {
            Some(id) => id,
            None => return,
        };

        // Confirm the immediate parent is a <blockquote>.
        let bq_nid = match find_parent_mut_by_id(root, caret_nid) {
            Some(p) if p.tag == "blockquote" => p.node_id,
            _ => return,
        };

        if let Some(gp) = find_parent_mut_by_id(root, bq_nid) {
            if let Some(bq_idx) = gp.children.iter().position(|c| c.node_id == bq_nid) {
                let bq_box = gp.children.remove(bq_idx);
                let n = bq_box.children.len();
                for (i, child) in bq_box.children.into_iter().enumerate() {
                    gp.children.insert(bq_idx + i, child);
                }
                if n > 0 {
                    // Point to the first extracted child (closest to original caret position).

                    self.caret_box = Some(gp.children[bq_idx].node_id);
                }
            }
        }
    }
}

// ─── Internal Editor helpers ──────────────────────────────────────────────────

pub(crate) fn adjacent_grapheme_boundary(text: &str, byte: usize, forward: bool) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    let byte = byte.min(text.len());
    if forward {
        text.grapheme_indices(true)
            .find_map(|(at, _)| (at > byte).then_some(at))
            .unwrap_or(text.len())
    } else {
        text.grapheme_indices(true)
            .rev()
            .find_map(|(at, _)| (at < byte).then_some(at))
            .unwrap_or(0)
    }
}

fn prev_char_boundary(s: &str, mut idx: usize) -> usize {
    if idx == 0 {
        return 0;
    }
    idx -= 1;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    let mut i = idx + 1;
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// Returns true if `tag` is a block-level element that the editor treats as a paragraph unit.
fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "div"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "li"
            | "blockquote"
            | "pre"
            | "address"
            | "article"
            | "aside"
            | "section"
            | "header"
            | "footer"
            | "main"
            | "figure"
            | "figcaption"
            | "dt"
            | "dd"
    )
}

/// Tags where Enter creates a new sibling of the same type (paragraph splitting).
/// Structural containers — `div`, table cells, flex/grid children, `blockquote`,
/// sectioning elements, etc. — are intentionally excluded: Enter inserts `<br>` there.
fn is_prose_tag(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "dt" | "dd" | "pre"
    )
}

pub fn find_box_mut<'a>(root: &'a mut WebCore, node_id: u32) -> Option<&'a mut WebCore> {
    if root.node_id == node_id {
        return Some(root);
    }
    for child in &mut root.children {
        if let Some(b) = find_box_mut(child, node_id) {
            return Some(b);
        }
    }
    None
}

/// Find the direct parent of a node by node_id.
pub fn find_parent_mut_by_id<'a>(root: &'a mut WebCore, child_id: u32) -> Option<&'a mut WebCore> {
    if root.children.iter().any(|c| c.node_id == child_id) {
        return Some(root);
    }
    for child in &mut root.children {
        if let Some(p) = find_parent_mut_by_id(child, child_id) {
            return Some(p);
        }
    }
    None
}

/// Resolves a global offset (from collect_flat_text) to a specific leaf node and local offset.
fn find_node_offset_mut(
    node: &mut WebCore,
    mut offset: usize,
) -> Result<(&mut WebCore, usize), usize> {
    if node.is_text_node() {
        if offset <= node.text.len() {
            return Ok((node, offset));
        } else {
            return Err(offset - node.text.len());
        }
    }
    if matches!(node.style.box_.display, Display::None) {
        return Err(offset);
    }
    if node.tag == "br" {
        return Err(offset);
    }

    if !node.text.is_empty() {
        if offset <= node.text.len() {
            return Ok((node, offset));
        } else {
            offset -= node.text.len();
        }
    }

    for child in &mut node.children {
        if matches!(child.style.box_.position, Position::Absolute | Position::Fixed) {
            continue;
        }
        match find_node_offset_mut(child, offset) {
            Ok(res) => return Ok(res),
            Err(rem) => offset = rem,
        }
    }
    Err(offset)
}

/// `contenteditable="true"`.  Used to allow key events inside contenteditable
/// elements when the document-level editor is otherwise read-only.
pub fn is_in_contenteditable_by_id(node: &WebCore, target_id: u32) -> bool {
    editable_in_document_tree(node, target_id, false)
}

fn editable_in_document_tree(node: &WebCore, target_id: u32, document_default: bool) -> bool {
    fn walk(node: &WebCore, target: u32, inherited: bool) -> Option<bool> {
        let editable = crate::html::forms::content_editable_override(&node.attributes).unwrap_or(inherited);
        if node.node_id == target {
            return Some(editable);
        }
        for child in &node.children {
            if let Some(value) = walk(child, target, editable) {
                return Some(value);
            }
        }
        None
    }
    walk(node, target_id, document_default).unwrap_or(false)
}

/// Like `find_node_offset_mut` but uses strict `<` for text nodes so that a
/// caret sitting exactly at the end of a text node (e.g. just before a `<br>`)
/// falls through to the next sibling.  Used by `insert_char` when
/// `caret_at_line_start` is true — i.e. after `insert_br` placed the caret at
/// the logical start of the new visual line.
fn find_node_offset_after_br(
    node: &mut WebCore,
    mut offset: usize,
) -> Result<(&mut WebCore, usize), usize> {
    if node.is_text_node() {
        // Strict: offset must be *inside* the text (< not <=).
        // offset == text.len() falls through so the caller can try the next sibling.
        if offset < node.text.len() {
            return Ok((node, offset));
        } else {
            return Err(offset - node.text.len());
        }
    }
    if matches!(node.style.box_.display, Display::None) {
        return Err(offset);
    }
    if node.tag == "br" {
        return Err(offset);
    }

    if !node.text.is_empty() {
        if offset < node.text.len() {
            return Ok((node, offset));
        } else {
            offset -= node.text.len();
        }
    }

    for child in &mut node.children {
        if matches!(child.style.box_.position, Position::Absolute | Position::Fixed) {
            continue;
        }
        match find_node_offset_after_br(child, offset) {
            Ok(res) => return Ok(res),
            Err(rem) => offset = rem,
        }
    }
    Err(offset)
}

/// Delete bytes `[start, end)` from the flat text of `container`.
/// Handles ranges that span multiple child text nodes (fixes the single-node bug).
fn delete_range_full(container: &mut WebCore, start: usize, end: usize) {
    if start >= end {
        return;
    }
    let mut pos = 0usize;
    delete_flat_range(container, &mut pos, start, end);
}

fn delete_flat_range(node: &mut WebCore, pos: &mut usize, start: usize, end: usize) {
    if *pos >= end {
        return;
    }

    if node.is_text_node() {
        let orig_len = node.text.len();
        let node_end = *pos + orig_len;
        if *pos < end && node_end > start {
            let local_s = if start > *pos { start - *pos } else { 0 };
            let local_e = if end < node_end { end - *pos } else { orig_len };
            if local_s < local_e {
                node.text.drain(local_s..local_e);
            }
        }
        *pos = node_end;
        return;
    }

    if matches!(node.style.box_.display, Display::None) || node.tag == "br" {
        return;
    }

    if !node.text.is_empty() {
        let orig_len = node.text.len();
        let node_end = *pos + orig_len;
        if *pos < end && node_end > start {
            let local_s = if start > *pos { start - *pos } else { 0 };
            let local_e = if end < node_end { end - *pos } else { orig_len };
            if local_s < local_e {
                node.text.drain(local_s..local_e);
            }
        }
        *pos = node_end;
    }

    for child in &mut node.children {
        if *pos >= end {
            break;
        }
        if matches!(child.style.box_.position, Position::Absolute | Position::Fixed) {
            continue;
        }
        delete_flat_range(child, pos, start, end);
    }
}

/// Split the text node at `leaf_nid` at `local_off`, inserting a `<br>` between the halves.
fn split_node_with_br(root: &mut WebCore, leaf_nid: u32, local_off: usize) {
    split_node_with_br_impl(root, leaf_nid, local_off);
}

fn split_node_with_br_impl(node: &mut WebCore, leaf_nid: u32, local_off: usize) -> bool {
    // Case A: the leaf is a direct *text-node* child of this node.
    // Only apply when the child is a pure text node (#text).  Element nodes
    // that happen to carry `.text` (e.g. <td>) must NOT be removed from their
    // parent — they are handled by Case B via recursion.
    if let Some(idx) = node.children.iter().position(|c| c.node_id == leaf_nid) {
        if node.children[idx].is_text_node() {
            let text = node.children[idx].text.clone();
            let old_id = node.children[idx].node_id;
            let split = local_off.min(text.len());
            let before = text[..split].to_string();
            let after = text[split..].to_string();

            // Remove the original leaf, then insert [before, br, after] via DOM API.
            remove_child(node, old_id);
            // Build the replacement nodes
            let mut new_children = Vec::new();
            if !before.is_empty() {
                let mut bn = WebCore::new("#text");
                bn.text = before;
                new_children.push(bn);
            }
            new_children.push(WebCore::new("br"));
            if !after.is_empty() {
                let mut an = WebCore::new("#text");
                an.text = after;
                new_children.push(an);
            }
            // Insert at the position where the old node was
            // Reversed and all inserted at `idx`, so each one lands in front
            // of the last — the index is not needed and never was.
            for child in new_children.into_iter().rev() {
                node.children.insert(idx, child);
            }
            return true;
        }
    }

    // Case B: the leaf is this node itself (has its own .text, no children)
    if node.node_id == leaf_nid && !node.text.is_empty() {
        let split = local_off.min(node.text.len());
        let after = node.text[split..].to_string();
        node.text = node.text[..split].to_string();
        let mut after_node = WebCore::new("#text");
        after_node.text = after;
        node.children.insert(0, after_node);
        node.children.insert(0, WebCore::new("br"));
        return true;
    }

    // Recurse
    for child in &mut node.children {
        if split_node_with_br_impl(child, leaf_nid, local_off) {
            return true;
        }
    }
    false
}

// ─── Block-level insertion helpers ────────────────────────────────────────────

/// Insert a `<hr>` element after the block that currently contains the caret.
pub fn insert_hr(editor: &Editor, root: &mut WebCore) {
    let caret_id = match editor.caret_box {
        Some(id) => id,
        None => return,
    };
    if let Some(parent) = find_parent_mut_by_id(root, caret_id) {
        if let Some(idx) = parent.children.iter().position(|c| c.node_id == caret_id) {
            let mut hr = WebCore::new("hr");
            apply_property(std::sync::Arc::make_mut(&mut hr.style), "display", "block");
            parent.children.insert(idx + 1, hr);
        }
    }
}
