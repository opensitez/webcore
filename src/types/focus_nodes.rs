//! Which nodes can take focus, and in what order.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

pub fn is_focusable_node(node: &WebCore) -> bool {
    if matches!(node.used_display(), Display::None) {
        return false;
    }
    if !node.style.text.visibility {
        return false;
    }
    let tag = node.tag.as_str();
    if matches!(tag, "button" | "input" | "textarea" | "select")
        && node.attributes.contains_key("disabled")
    {
        return false;
    }
    if tag == "input"
        && node
            .attributes
            .get("type")
            .is_some_and(|kind| kind.eq_ignore_ascii_case("hidden"))
    {
        return false;
    }
    matches!(tag, "button" | "input" | "textarea" | "select")
        || (tag == "a" && node.attributes.contains_key("href"))
        || (matches!(tag, "audio" | "video") && node.attributes.contains_key("controls"))
        || node.attributes.get("tabindex")
            .and_then(|v| v.parse::<i32>().ok())
            .is_some()                          // any explicit tabindex (incl. -1)
        || node.attributes.get("contenteditable")
            .map(|v| v == "true" || v == "")
            .unwrap_or(false)
}

/// A scroll container the user can scroll (`overflow: auto | scroll` on an
/// axis whose content overflows). HTML lists scrollable regions among the
/// focusable areas; Chrome (KeyboardFocusableScrollers, 130+) lets
/// `focus()` reach any of them and puts one without a keyboard-focusable
/// descendant in the sequential focus order (`tabIndex` still reads -1).
/// The viewport's scrolling boxes (root, propagated body) are excluded by
/// the callers, which know the document.
pub(crate) fn is_user_scrollable_region(node: &WebCore) -> bool {
    if matches!(node.used_display(), Display::None | Display::Contents)
        || !node.style.text.visibility
        || node.is_atomic_inline_replaced()
        || matches!(node.tag.as_str(), "input" | "textarea" | "select" | "iframe" | "html")
    {
        return false;
    }
    let user = |overflow| matches!(overflow, Overflow::Auto | Overflow::Scroll);
    let (x, y) = node.used_overflow();
    let span = |(min, max): (f32, f32)| max - min > 0.5;
    (user(x) && span(node.scroll_range_x(node.scrollport_content_width())))
        || (user(y) && span(node.scroll_range_y(node.scrollport_content_height())))
}

/// Whether a descendant of `node` is keyboard focusable: in the tab order
/// natively or by `tabindex >= 0`, or itself a user-scrollable region
/// (which is either keyboard focusable or has such a descendant).
fn has_keyboard_focusable_descendant(node: &WebCore) -> bool {
    node.children.iter().any(|child| {
        if matches!(child.used_display(), Display::None) {
            return false;
        }
        let tabindex = child.attributes.get("tabindex").and_then(|v| v.parse::<i32>().ok());
        (is_focusable_node(child) && tabindex.map_or(is_natively_tabbable(child), |n| n >= 0))
            || is_user_scrollable_region(child)
            || (!child.has_css_replacement_image() && has_keyboard_focusable_descendant(child))
    })
}

fn is_natively_tabbable(node: &WebCore) -> bool {
    let tag = node.tag.as_str();
    matches!(tag, "button" | "input" | "textarea" | "select")
        || (tag == "a" && node.attributes.contains_key("href"))
        || (matches!(tag, "audio" | "video") && node.attributes.contains_key("controls"))
        || node.attributes.get("contenteditable").is_some_and(|v| v == "true" || v.is_empty())
}

/// Chrome's keyboard-focusable scroller: a user-scrollable region without a
/// keyboard-focusable descendant, focused by Tab as if `tabindex=0`.
pub(crate) fn is_keyboard_focusable_scroller(node: &WebCore) -> bool {
    !node.attributes.contains_key("tabindex")
        && !is_natively_tabbable(node)
        && is_user_scrollable_region(node)
        && !has_keyboard_focusable_descendant(node)
}

/// Walk the box tree and split focusable elements into two buckets for tab ordering:
/// - `positive`: elements with explicit `tabindex > 0`, paired with their index value
/// - `normal`:   native-focusable elements and `tabindex=0` elements, in document order
///
/// Elements with `tabindex=-1` are excluded (programmatically focusable only).
///
/// Keyboard-focusable scrollers join `normal`; `viewport` lists the boxes
/// whose scrolling is the viewport's, which never do.
pub(crate) fn collect_focusable_ordered(
    node: &WebCore,
    viewport: &[u32],
    positive: &mut Vec<(u32, i32)>,
    normal: &mut Vec<u32>,
) {
    if matches!(node.used_display(), Display::None) {
        return;
    }
    if !node.style.text.visibility {
        return;
    }
    let tag = node.tag.as_str();

    let tabindex = node
        .attributes
        .get("tabindex")
        .and_then(|v| v.parse::<i32>().ok());

    // Determine whether this element is in the tab order.
    let native = matches!(tag, "button" | "input" | "textarea" | "select")
        || (tag == "a" && node.attributes.contains_key("href"))
        || (matches!(tag, "audio" | "video") && node.attributes.contains_key("controls"))
        || node
            .attributes
            .get("contenteditable")
            .map(|v| v == "true" || v == "")
            .unwrap_or(false);

    let scroller = tabindex.is_none()
        && !native
        && !viewport.contains(&node.node_id)
        && is_keyboard_focusable_scroller(node);
    match tabindex {
        _ if scroller => normal.push(node.node_id),
        _ if !is_focusable_node(node) => {}
        Some(n) if n > 0 => positive.push((node.node_id, n)),
        Some(0) => normal.push(node.node_id),
        Some(_) => {} // tabindex < 0: excluded from tab order
        None if native => normal.push(node.node_id),
        None => {}
    }

    if node.has_css_replacement_image() { return; }
    for child in &node.children {
        collect_focusable_ordered(child, viewport, positive, normal);
    }
}
