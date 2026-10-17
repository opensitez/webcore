// Test harness helpers — mirrors test_harness.h

use crate::css::apply_property;
use crate::html::parse_html;
use crate::layout::LayoutEngine;
use crate::types::*;

/// Parse HTML and run layout at given viewport width.
pub fn parse_and_layout(html: &str, viewport_width: f32) -> Document {
    let mut doc = parse_html(html);
    let mut engine = LayoutEngine::new();
    engine.layout(&mut doc, viewport_width);
    doc
}

/// Parse HTML + apply cascade (no layout).
pub fn parse(html: &str) -> Document {
    parse_html(html)
}

/// Complete asynchronous fixture fonts and commit one font-only geometry update.
pub fn finish_pending_document_fonts(
    renderer: &mut crate::Renderer,
    doc: &mut Document,
    viewport_width: f32,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let engine = renderer.layout_engine();
    let mut changed = false;
    while engine.has_pending_fonts() {
        changed |= engine.poll_pending_fonts_budgeted(32, std::time::Duration::ZERO);
        assert!(
            std::time::Instant::now() < deadline,
            "fixture font preparation did not finish"
        );
        if engine.has_pending_fonts() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    if changed {
        crate::frame::mark_font_layout_dirty(&mut doc.root);
        engine.layout_no_cascade(doc, viewport_width);
    }
}

/// Walk every box depth-first, calling visitor on each.
pub fn walk_boxes<F: FnMut(&WebCore)>(root: &WebCore, visitor: &mut F) {
    visitor(root);
    for child in &root.children {
        walk_boxes(child, visitor);
    }
}

/// Find first box matching predicate.
pub fn find_box<'a, F: Fn(&WebCore) -> bool>(root: &'a WebCore, pred: &F) -> Option<&'a WebCore> {
    if pred(root) {
        return Some(root);
    }
    for child in &root.children {
        if let Some(b) = find_box(child, pred) {
            return Some(b);
        }
    }
    None
}

/// Find all boxes matching predicate (depth-first).
pub fn find_all_boxes<'a, F: Fn(&WebCore) -> bool>(
    root: &'a WebCore,
    pred: &F,
) -> Vec<&'a WebCore> {
    let mut result = Vec::new();
    collect_matching(root, pred, &mut result);
    result
}

fn collect_matching<'a, F: Fn(&WebCore) -> bool>(
    node: &'a WebCore,
    pred: &F,
    out: &mut Vec<&'a WebCore>,
) {
    if pred(node) {
        out.push(node);
    }
    for child in &node.children {
        collect_matching(child, pred, out);
    }
}

/// Count boxes matching predicate.
pub fn count_boxes<F: Fn(&WebCore) -> bool>(root: &WebCore, pred: &F) -> usize {
    let mut n = if pred(root) { 1 } else { 0 };
    for child in &root.children {
        n += count_boxes(child, pred);
    }
    n
}

/// Get text content of the whole document.
pub fn doc_text(doc: &Document) -> String {
    doc.root.text_content()
}

/// Apply a CSS property to a fresh ComputedStyle and return it.
pub fn style_with(prop: &str, val: &str) -> ComputedStyle {
    let mut style = ComputedStyle::default();
    apply_property(&mut style, prop, val);
    style
}
