//! css-writing-modes-4 §8 "The Principal Writing Mode": in an HTML document
//! whose root element has a `body` child, the root's *used* `writing-mode`
//! and `direction` are the body's computed values; the viewport takes the
//! root's used values. Chrome 155 (`wm5/bodywm.html`): with a vertical-rl,
//! rtl body the html box lays out vertical-rl (right edge of the ICB, height
//! of the viewport, its block-end margin collapsing with body's) while
//! `getComputedStyle(html).writingMode` stays `horizontal-tb`.
//!
//! Layout and paint read the writing mode from the element's style, so the
//! used values are written into the root's style after every cascade and its
//! own computed values are kept in `RareStyle::root_own_writing`. CSSOM
//! serialization and inheritance (`ComputedStyle::inherit_from`, the
//! `inherit` keyword) read the kept values, so descendants and scripts see
//! the computed ones.

use crate::types::{Direction, WebCore, WritingMode};

/// The root element's own computed `writing-mode`/`direction`.
pub(crate) fn own_writing(style: &crate::types::ComputedStyle) -> (WritingMode, Direction) {
    style.rare().root_own_writing.unwrap_or((style.text.writing_mode, style.text.direction))
}

/// Writes the body's writing mode and direction into the root element's
/// style as its used values. Returns whether the root's used values changed
/// (its subtree is then marked for layout).
pub(crate) fn propagate_body_writing_mode(root: &mut WebCore) -> bool {
    let html = if root.tag == "html" {
        root
    } else {
        match root.children.iter_mut().find(|child| child.tag == "html") {
            Some(html) => html,
            None => return false,
        }
    };
    let own = own_writing(&html.style);
    // A contained root or body does not propagate (WPT
    // `wm-propagation-body-contain-root`, `direction-propagation-body-contain-root`).
    let used = html.children.iter()
        .find(|child| child.tag == "body")
        .filter(|body| !html.has_containment() && !body.has_containment())
        .map_or(own, |body| (body.style.text.writing_mode, body.style.text.direction));
    let current = (html.style.text.writing_mode, html.style.text.direction);
    let marker = (used != own).then_some(own);
    // The initial containing block has the principal writing mode too, so
    // the root is never an orthogonal flow.
    let parent_mode_stale = html.style.box_parent_writing_mode != used.0;
    // The root's generated inline boxes sit in its anonymous block, so they
    // take its used writing mode (WPT `wm-propagation-body-042`/`047`/`049`/
    // `054`: `html::after` text follows the principal writing mode, and
    // `text-orientation: upright` is then moot in a sideways one); a block
    // `::after` keeps the inherited value as its own flow (`044`).
    let mut pseudo_changed = false;
    let retarget = |style: &crate::types::ComputedStyle| style.box_.display == crate::types::Display::Inline
        && used != own && (style.text.writing_mode, style.text.direction) == own;
    let stale = [html.style.before_style.as_deref(), html.style.after_style.as_deref()]
        .map(|style| style.is_some_and(|style| retarget(style)));
    if stale.contains(&true) {
        let owner = std::sync::Arc::make_mut(&mut html.style);
        for (slot, stale) in [&mut owner.before_style, &mut owner.after_style].into_iter().zip(stale) {
            if let (true, Some(style)) = (stale, slot.as_mut()) {
                let style = std::sync::Arc::make_mut(style);
                style.text.writing_mode = used.0;
                style.text.direction = used.1;
                style.box_parent_writing_mode = used.0;
            }
        }
        pseudo_changed = true;
    }
    for child in &mut html.children {
        if matches!(child.tag.as_str(), "::before" | "::after")
            && retarget(&child.style)
        {
            let style = std::sync::Arc::make_mut(&mut child.style);
            style.text.writing_mode = used.0;
            style.text.direction = used.1;
            style.box_parent_writing_mode = used.0;
            for text in &mut child.children {
                if text.is_text_node() {
                    let text_style = std::sync::Arc::make_mut(&mut text.style);
                    text_style.text.writing_mode = used.0;
                    text_style.text.direction = used.1;
                    text_style.box_parent_writing_mode = used.0;
                }
            }
            super::cascade::mark_layout_subtree_dirty(child);
            pseudo_changed = true;
        }
    }
    if current == used && html.style.rare().root_own_writing == marker && !parent_mode_stale {
        return pseudo_changed;
    }
    let style = std::sync::Arc::make_mut(&mut html.style);
    if current != used {
        let text = &mut style.text;
        text.writing_mode = used.0;
        text.direction = used.1;
    }
    if style.rare().root_own_writing != marker {
        style.rare_mut().root_own_writing = marker;
    }
    if parent_mode_stale {
        style.box_parent_writing_mode = used.0;
    }
    if current == used && !parent_mode_stale {
        return false;
    }
    let child_mode = html.style.child_box_writing_mode();
    for child in &mut html.children {
        if child.style.box_parent_writing_mode != child_mode {
            std::sync::Arc::make_mut(&mut child.style).box_parent_writing_mode = child_mode;
        }
    }
    super::cascade::mark_layout_subtree_dirty(html);
    true
}
