//! CSSOM §9 `getComputedStyle(element, '::before' | '::after')` for a
//! pseudo-element that generates no box (`content: none`), whose style the
//! cascade never builds (`ComputedStyle::before_style` is `None`).
//! css-pseudo-4 §2: such a pseudo-element still has computed values.
//!
//! The style is computed on demand, only by the CSSOM read: the element's
//! own tree's rules for the pseudo (`cascade::match_rules`), plus that
//! sheet's `@container` rules whose queries hold with the originating
//! element as the first container candidate and then its flat-tree
//! ancestors (css-conditional-5 §2.2; `container::holding_pseudo_container_rules`),
//! cascaded over the originating style as the generated-pseudo path does
//! (`cascade::pseudo_style_without_box`). Nothing is stored.
//!
//! Not covered: `::slotted(x)::before`, `:host(x)::before` and
//! `::part(p)::before` rules from other trees' sheets reach a content-less
//! pseudo only through the cascade, which skips it, so they do not apply
//! here (their tests give `content`, and pass through the cascade).

use std::collections::HashSet;
use std::sync::Arc;

use super::{AncestorInfo, MatchContext, PseudoElement, SiblingInfo, Stylesheet};
use crate::types::{ComputedStyle, Document, WebCore};

/// One step of the element's path in its tree: the node and the element
/// siblings it was found among (itself included).
struct Step<'a> {
    node: &'a WebCore,
    siblings: Vec<&'a WebCore>,
}

fn element_children(nodes: &[WebCore]) -> Vec<&WebCore> {
    let mut out = Vec::new();
    fn collect<'a>(nodes: &'a [WebCore], out: &mut Vec<&'a WebCore>) {
        for node in nodes {
            if crate::types::slots::is_projected_slot_subtree(node) || node.tag.starts_with("::") {
                continue;
            }
            if node.is_element() && node.node_id != 0 { out.push(node); }
            // Anonymous formatting boxes keep their DOM parent's children.
            else if node.node_id == 0 { collect(&node.children, out); }
        }
    }
    collect(nodes, &mut out);
    out
}

/// The path to `id` in the DOM trees (light children, and shadow trees
/// entered at their hosts), with the indices of the hosts whose shadow
/// tree the path enters.
fn tree_path<'a>(nodes: &'a [WebCore], id: u32, path: &mut Vec<Step<'a>>, hosts: &mut Vec<usize>) -> bool {
    let siblings = element_children(nodes);
    for &node in &siblings {
        path.push(Step { node, siblings: siblings.clone() });
        if node.node_id == id { return true; }
        if tree_path(&node.children, id, path, hosts) { return true; }
        if let Some(shadow) = node.shadow_root.as_deref() {
            hosts.push(path.len() - 1);
            if tree_path(&shadow.children, id, path, hosts) { return true; }
            hosts.pop();
        }
        path.pop();
    }
    false
}

/// The laid-out flat-tree path to `id` (shadow trees and projected copies),
/// outermost first, ending with the element's box.
fn flat_path<'a>(node: &'a WebCore, id: u32, path: &mut Vec<&'a WebCore>) -> bool {
    path.push(node);
    if node.node_id == id && node.is_element() { return true; }
    for child in node.effective_children() {
        if flat_path(child, id, path) { return true; }
    }
    path.pop();
    false
}

fn position(step: &Step<'_>) -> [usize; 4] {
    let index = step.siblings.iter().position(|sibling| std::ptr::eq(*sibling, step.node)).unwrap_or(0);
    let same: Vec<_> = step.siblings.iter().filter(|sibling| sibling.tag == step.node.tag).collect();
    let type_index = same.iter().position(|sibling| std::ptr::eq(**sibling, step.node)).unwrap_or(0);
    [index, step.siblings.len().max(1), type_index, same.len().max(1)]
}

/// The computed style of `id`'s `::before`/`::after` (`pseudo` "before" or
/// "after") when the cascade built none; `None` for other pseudos or an
/// unknown element.
pub(crate) fn style(doc: &Document, id: u32, pseudo: &str) -> Option<ComputedStyle> {
    let wanted = match pseudo {
        "before" => PseudoElement::Before,
        "after" => PseudoElement::After,
        _ => return None,
    };
    let mut path = Vec::new();
    let mut hosts = Vec::new();
    if !tree_path(std::slice::from_ref(&doc.root), id, &mut path, &mut hosts) {
        return None;
    }
    let mut flat = Vec::new();
    let flat_found = flat_path(&doc.root, id, &mut flat);
    // getComputedStyle reads the rendered (flat-tree) box: a slotted
    // element's projected copy.
    let origin: &WebCore = if flat_found { flat.pop().unwrap() } else { path.last().unwrap().node };
    let element = path.last().unwrap().node;
    // The element's tree: its sheet, and its ancestors in that tree, the
    // host first (featureless from inside, css-scoping-1 §3.2.1).
    let (stylesheet, first): (&Stylesheet, usize) = match hosts.last() {
        Some(&host) => (&path[host].node.shadow_root.as_deref()?.stylesheet, host),
        None => (&doc.stylesheet, 0),
    };
    let mut ancestors: Vec<AncestorInfo> = Vec::new();
    for (index, step) in path[..path.len() - 1].iter().enumerate() {
        if index < first { continue; }
        let [child_index, sibling_count, type_child_index, type_sibling_count] = position(step);
        let mut info = super::cascade::projected_ancestor_info(step.node);
        info.child_index = child_index;
        info.sibling_count = sibling_count;
        info.type_child_index = type_child_index;
        info.type_sibling_count = type_sibling_count;
        info.shadow_host = hosts.last() == Some(&index);
        ancestors.push(info);
    }
    let step = path.last().unwrap();
    let [child_index, sibling_count, type_child_index, type_sibling_count] = position(step);
    let siblings = Arc::new(step.siblings.iter().map(|sibling| SiblingInfo::from_node(sibling)).collect::<Vec<_>>());
    let (vw, vh) = (doc.viewport_w, doc.viewport_h);
    let root_font_px = doc.root_font_px();
    let empty = HashSet::new();
    let target_id = doc.fragment_target_id();
    let mut candidates = Vec::new();
    let sets = super::cascade::match_rules(element, stylesheet, &ancestors, &[], child_index, sibling_count,
        type_child_index, type_sibling_count, vw, vh, doc.focused_box, doc.keyboard_focus, &empty, &empty, &empty,
        target_id, &doc.base_url, &siblings[..child_index], &siblings,
        siblings.get(child_index + 1..).unwrap_or(&[]), &[], &mut candidates, None);
    let mut matched = if wanted == PseudoElement::Before { sets.before_matched } else { sets.after_matched };
    let ctx = MatchContext {
        focused_box: doc.focused_box, keyboard_focus: doc.keyboard_focus, type_child_index, type_sibling_count,
        html_box: Some(element), namespaces: Some(&element.namespaces), ancestor_nodes: &[],
        hover_chain: &empty, focus_within_chain: &empty, active_chain: &empty, element_id: element.node_id,
        scope_root_id: 0, anonymous_scope_anchor: None, target_id, document_url: &doc.base_url,
        prev_siblings: &siblings[..child_index], siblings: &siblings,
        next_siblings: siblings.get(child_index + 1..).unwrap_or(&[]), next_sibling_nodes: &[],
    };
    matched.extend(super::container::holding_pseudo_container_rules(stylesheet, origin, &flat,
        wanted, &mut |rule| rule.selectors.iter().any(|selector|
            selector.matches_with_ancestors_ctx(element, child_index, sibling_count, &ancestors, &ctx)),
        vw, vh, root_font_px));
    let font_px = origin.style.font_size_px(root_font_px, root_font_px);
    super::cascade::pseudo_style_without_box(&mut matched, &origin.style, &origin.attributes, stylesheet,
        font_px, root_font_px, vw, vh)
        .or_else(|| {
            // No rule: every property inherits or takes its initial value.
            let mut style = ComputedStyle::default();
            style.inherit_from(&origin.style);
            style.custom_props = origin.style.custom_props.clone();
            Some(style)
        })
}
