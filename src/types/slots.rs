//! Assigning light-DOM children to shadow-tree slots.

#![allow(unused_imports)]
use super::*;
use crate::css::*;
use crate::dom::*;
use crate::html::*;
use std::collections::{HashMap, HashSet};

/// Resolve `<slot>` elements in a shadow tree by projecting light DOM children into them.
///
/// `enclosing` holds the stylesheets of the shadow trees around the light
/// children, innermost first: empty for a host in the document, and the
/// host's own tree (then that tree's host's, …) for a host inside a shadow
/// tree. A light child that is itself a `<slot>` of such a tree is replaced
/// by its own assigned nodes when matching `::slotted()` (DOM's "find
/// flattened slottables", css-scoping-1 §3.2.2), so a re-projected element
/// is styled by every slot it passes through.
pub(crate) fn resolve_slots_inner(
    host_node: Option<&AncestorInfo>,
    shadow_children: &mut Vec<WebCore>,
    light_children: &[WebCore],
    shadow_stylesheet: Option<&Stylesheet>,
    enclosing: &[&Stylesheet],
    viewport_w: f32,
    viewport_h: f32,
    slot_ancestors: &mut Vec<crate::css::matching::AncestorInfo>,
    own_children: &mut Vec<(u32, Vec<WebCore>)>,
    manual: Option<&[(u32, Vec<u32>)]>,
) {
    let mut seen = Vec::new();
    assign_in_tree(host_node, shadow_children, light_children, shadow_stylesheet, enclosing,
        viewport_w, viewport_h, slot_ancestors, &mut Vec::new(), own_children, &mut seen, manual);
    // A slot no longer in the tree takes its parked children with it.
    own_children.retain(|(slot, _)| seen.contains(slot));
}

/// The name a slottable is assigned by (DOM §4.2.2.3 "find a slot"): its
/// `slot` attribute, else "" (the default slot), for an element; "" for a
/// text node, white space too (the space between two slotted inline
/// controls keeps them apart, WPT css-shadow `slotted-placeholder`). A
/// comment is not a slottable.
pub(crate) fn slottable_name(node: &WebCore) -> Option<&str> {
    if node.is_element() {
        Some(node.attributes.get("slot").map(String::as_str).unwrap_or(""))
    } else if node.is_text_node() {
        Some("")
    } else {
        None
    }
}

/// The slot a host's light child is assigned to, in its shadow tree: the
/// first slot in tree order with the child's slottable name, or under
/// manual assignment the slot whose `assign()` list holds it (DOM §4.2.2.3
/// "find a slot"). It is the slot `assign_in_tree` projects it into
/// (`slots_in_tree_order`).
pub(crate) fn assigned_slot<'a>(shadow: &'a crate::types::ShadowRoot, light_child: &WebCore) -> Option<&'a WebCore> {
    let name = slottable_name(light_child)?;
    let slots = slots_in_tree_order(&shadow.children, &shadow.slot_own_children);
    match shadow.manual_assignments() {
        Some(manual) => slots.into_iter()
            .find(|slot| manual_slot_nodes(manual, slot.node_id).contains(&light_child.node_id)),
        None => slots.into_iter().find(|slot| slot_name(slot) == name),
    }
}

/// Every slot's assigned nodes, from one walk of the shadow tree: per slot
/// in tree order, the indices into `light_children` of its slottables in
/// DOM §4.2.2.4 "find slottables" order (tree order by name, assignment
/// order under manual assignment). The same answer as `assigned_slot` and
/// the projection in `assign_in_tree`; slots with nothing assigned are left
/// out.
pub(crate) fn slot_assignment(shadow: &crate::types::ShadowRoot, light_children: &[WebCore]) -> Vec<(u32, Vec<usize>)> {
    let slots = slots_in_tree_order(&shadow.children, &shadow.slot_own_children);
    if slots.is_empty() {
        return Vec::new();
    }
    let mut assigned: Vec<(u32, Vec<usize>)> = slots.iter().map(|slot| (slot.node_id, Vec::new())).collect();
    match shadow.manual_assignments() {
        Some(manual) => {
            for (slot, nodes) in &mut assigned {
                nodes.extend(manual_slot_nodes(manual, *slot).iter().filter_map(|id| light_children.iter()
                    .position(|child| child.node_id == *id && slottable_name(child).is_some())));
            }
        }
        None => {
            // DOM §4.2.2.3: the first slot in tree order with the name.
            let mut first: HashMap<&str, usize> = HashMap::new();
            for (index, slot) in slots.iter().enumerate() {
                first.entry(slot_name(slot)).or_insert(index);
            }
            for (index, child) in light_children.iter().enumerate() {
                if let Some(&slot) = slottable_name(child).and_then(|name| first.get(name)) {
                    assigned[slot].1.push(index);
                }
            }
        }
    }
    assigned.retain(|(_, nodes)| !nodes.is_empty());
    assigned
}

/// Per light child of a host, the computed style of the slot it is assigned
/// to (`slot_assignment`), `None` when it is assigned nowhere or to a slot in
/// a hidden fallback (parked in `ShadowRoot::slot_own_children`, so not in
/// the flat tree and not styled). css-scoping-1 §3.1: that slot is the
/// child's flat-tree parent, the style it inherits from
/// (`css/details_slot.rs` `FlatTreeParents`, which every cascade path asks).
pub(crate) fn assigned_slot_styles(shadow: &crate::types::ShadowRoot, light_children: &[WebCore])
    -> Vec<Option<std::sync::Arc<ComputedStyle>>>
{
    let mut styles = vec![None; light_children.len()];
    let assignment = slot_assignment(shadow, light_children);
    if assignment.is_empty() { return styles; }
    fn shown<'a>(nodes: &'a [WebCore], out: &mut Vec<&'a WebCore>) {
        for node in nodes {
            if is_projected_slot_subtree(node) { continue; }
            if node.tag == "slot" { out.push(node); }
            shown(&node.children, out);
        }
    }
    let mut slots = Vec::new();
    shown(&shadow.children, &mut slots);
    for (slot, nodes) in assignment {
        let Some(slot) = slots.iter().find(|candidate| candidate.node_id == slot) else { continue };
        for index in nodes {
            styles[index] = Some(slot.style.clone());
        }
    }
    styles
}

/// A shadow tree's shown slots (those `assigned_slot_styles` reads), each
/// with its ancestors in the tree, `host` (featureless, `shadow_host`)
/// first: what a slot-qualified `::slotted()` selector climbs
/// (`.wrap > ::slotted(x)`, as at projection in `assign_in_tree`).
pub(crate) fn shown_slots_with_ancestors(shadow: &crate::types::ShadowRoot, host: AncestorInfo)
    -> Vec<(&WebCore, Vec<AncestorInfo>)>
{
    fn walk<'a>(nodes: &'a [WebCore], chain: &mut Vec<AncestorInfo>, out: &mut Vec<(&'a WebCore, Vec<AncestorInfo>)>) {
        for node in nodes {
            if is_projected_slot_subtree(node) || !node.is_element() { continue; }
            if node.tag == "slot" { out.push((node, chain.clone())); }
            if node.children.is_empty() { continue; }
            chain.push(crate::css::cascade::projected_ancestor_info(node));
            walk(&node.children, chain, out);
            chain.pop();
        }
    }
    let mut out = Vec::new();
    let mut chain = vec![AncestorInfo { shadow_host: true, ..host }];
    walk(&shadow.children, &mut chain, &mut out);
    out
}

fn slot_name(slot: &WebCore) -> &str {
    slot.attributes.get("name").map(String::as_str).unwrap_or("")
}

/// A shadow tree's slots in tree order (DOM §4.2.2.3), a slot inside
/// another slot's own children (fallback) too, as in `assign_in_tree`.
/// Projected copies in a slot belong to other trees, and nested shadow
/// trees are not searched.
/// `parked`: `ShadowRoot::slot_own_children`, the own children of slots
/// that show assigned nodes, searched in their slot's place.
fn slots_in_tree_order<'a>(nodes: &'a [WebCore], parked: &'a [(u32, Vec<WebCore>)]) -> Vec<&'a WebCore> {
    fn walk<'a>(nodes: &'a [WebCore], parked: &'a [(u32, Vec<WebCore>)], out: &mut Vec<&'a WebCore>) {
        for node in nodes {
            if is_projected_slot_subtree(node) {
                continue;
            }
            if node.tag == "slot" {
                out.push(node);
                if let Some((_, own)) = parked.iter().find(|(slot, _)| *slot == node.node_id) {
                    walk(own, parked, out);
                    continue;
                }
            }
            walk(&node.children, parked, out);
        }
    }
    let mut out = Vec::new();
    walk(nodes, parked, &mut out);
    out
}

/// A slot's manually assigned nodes (empty when it has none).
fn manual_slot_nodes(manual: &[(u32, Vec<u32>)], slot: u32) -> &[u32] {
    manual.iter().find(|(id, _)| *id == slot).map_or(&[], |(_, nodes)| nodes.as_slice())
}

/// `resolve_slots_inner` over one shadow tree. `claimed` holds the slot
/// names already given their slottables: DOM §4.2.2.3 "find a slot" picks
/// the FIRST slot in tree order with the name, so a later slot of the same
/// name keeps its own children (WPT css-shadow `shadow-reassign-dynamic-004`).
fn assign_in_tree(
    host_node: Option<&AncestorInfo>,
    shadow_children: &mut Vec<WebCore>,
    light_children: &[WebCore],
    shadow_stylesheet: Option<&Stylesheet>,
    enclosing: &[&Stylesheet],
    viewport_w: f32,
    viewport_h: f32,
    slot_ancestors: &mut Vec<crate::css::matching::AncestorInfo>,
    claimed: &mut Vec<String>,
    own_children: &mut Vec<(u32, Vec<WebCore>)>,
    seen: &mut Vec<u32>,
    manual: Option<&[(u32, Vec<u32>)]>,
) {
    let mut candidates = Vec::new();
    for child in shadow_children.iter_mut() {
        if child.tag == "slot" {
            let slot_name = child.attributes.get("name").cloned().unwrap_or_default();
            seen.push(child.node_id);
            let first = !claimed.contains(&slot_name);
            // The light children whose slottable name is this slot's
            // (`slottable_name`; `assigned_slot` answers the same question
            // from the slottable's side). Under manual assignment, DOM
            // §4.2.2.4 "find slottables": the slot's manually assigned
            // nodes, in assignment order, that are still host children.
            let mut projected: Vec<WebCore> = if let Some(manual) = manual {
                manual_slot_nodes(manual, child.node_id)
                    .iter()
                    .filter_map(|id| light_children.iter().find(|lc| lc.node_id == *id && slottable_name(lc).is_some()))
                    .cloned()
                    .collect()
            } else if !first {
                Vec::new()
            } else {
                light_children
                    .iter()
                    .filter(|lc| slottable_name(lc) == Some(slot_name.as_str()))
                    .cloned()
                    .collect()
            };
            let parked = own_children.iter().position(|(slot, _)| *slot == child.node_id);
            let shows_own_children = projected.is_empty();
            if !projected.is_empty() {
                // The slot's own children leave its box while it shows
                // assigned nodes; a box already parked keeps its place and
                // the previous pass's copies are dropped.
                // An empty entry too: it tells the next pass that the
                // slot's children are copies, not its own.
                if parked.is_none() {
                    own_children.push((child.node_id, std::mem::take(&mut child.children)));
                }
                record_light_positions(&mut projected, light_children);
                for node in &mut projected {
                    mark_projected_slot_subtree(node);
                    if let Some(sheet) = shadow_stylesheet {
                        let mut outer = Vec::new();
                        style_flattened_slottable(
                            node,
                            &FlattenedSlotContext {
                                host_node,
                                slot: child,
                                slot_ancestors,
                                sheet,
                                viewport: (viewport_w, viewport_h),
                            },
                            enclosing,
                            &mut outer,
                            &mut candidates,
                        );
                    }
                }
                child.children = projected;
            } else if let Some(index) = parked {
                // Every restore must come through
                // `Document::flush_slot_assignments`, before the cascade: no
                // cascade runs between this layout and paint, so boxes
                // restored here would paint with the styles they had when
                // they were parked. Reaching this means a mutation entry
                // point the arena primitives did not record.
                debug_assert!(false, "slot {} restored its own children at layout: \
                    every restore must come through flush_slot_assignments", child.node_id);
                child.children = own_children.swap_remove(index).1;
                mark_restored_subtree(child);
            }
            if first {
                claimed.push(slot_name);
            }
            // If no matches, keep slot's own children as fallback. DOM
            // §4.2.2.3 "find a slot" takes every slot of the shadow tree in
            // tree order, one in another slot's fallback too (WPT shadow-dom
            // `slot-fallback-content-008`), so a shown fallback is searched.
            if shows_own_children {
                slot_ancestors.push(crate::css::cascade::projected_ancestor_info(child));
                assign_in_tree(host_node, &mut child.children, light_children, shadow_stylesheet, enclosing,
                    viewport_w, viewport_h, slot_ancestors, claimed, own_children, seen, manual);
                slot_ancestors.pop();
            } else if let Some((_, parked)) = own_children.iter().find(|(slot, _)| *slot == child.node_id) {
                // A hidden fallback's slots still take their names' slottables
                // (DOM; Chrome 155 agrees): those render nowhere, and a later
                // slot of the same name stays empty.
                for slot in slots_in_tree_order(parked, own_children) {
                    seen.push(slot.node_id);
                    let name = self::slot_name(slot).to_string();
                    if !claimed.contains(&name) { claimed.push(name); }
                }
            }
        } else {
            // Recurse into shadow tree children to find nested slots
            slot_ancestors.push(crate::css::cascade::projected_ancestor_info(child));
            assign_in_tree(
                host_node,
                &mut child.children,
                light_children,
                shadow_stylesheet,
                enclosing,
                viewport_w,
                viewport_h,
                slot_ancestors,
                claimed,
                own_children,
                seen,
                manual,
            );
            slot_ancestors.pop();
            // Also recurse into shadow roots of nested shadow hosts. Their
            // light children live in this shadow tree.
            let nested_host = crate::css::cascade::projected_ancestor_info(child);
            if let Some(ref mut sr) = child.shadow_root {
                let nested_enclosing: Vec<&Stylesheet> =
                    shadow_stylesheet.into_iter().chain(enclosing.iter().copied()).collect();
                let nested_manual = sr.manual_assignments().map(<[_]>::to_vec);
                let crate::types::ShadowRoot { children, stylesheet, slot_own_children, .. } = &mut **sr;
                resolve_slots_inner(
                    Some(&nested_host),
                    children,
                    &child.children,
                    Some(stylesheet),
                    &nested_enclosing,
                    viewport_w,
                    viewport_h,
                    &mut vec![crate::css::matching::AncestorInfo { shadow_host: true, ..nested_host.clone() }],
                    slot_own_children,
                    nested_manual.as_deref(),
                );
            }
        }
    }
}

struct FlattenedSlotContext<'a> {
    host_node: Option<&'a AncestorInfo>,
    slot: &'a WebCore,
    /// The slot's ancestors in its shadow tree, the host (featureless) first:
    /// what a slot selector with combinators (`:host ::slotted(x)`) climbs.
    slot_ancestors: &'a [AncestorInfo],
    sheet: &'a Stylesheet,
    viewport: (f32, f32),
}

/// A childless copy of a slot: what `::slotted()` slot-qualified selectors
/// and inheritance read from it.
fn shallow_slot(slot: &WebCore) -> WebCore {
    let mut copy = WebCore::new(&slot.tag);
    copy.node_id = slot.node_id;
    copy.attributes = slot.attributes.clone();
    copy.namespaces = slot.namespaces.clone();
    copy.style = slot.style.clone();
    copy
}

/// Apply this slot's `::slotted()` (and host-projected) rules to `node`, or,
/// when `node` is a slot of an enclosing shadow tree, to each of its own
/// assigned (or fallback) nodes in turn. Each element reached through outer
/// slots then has those slots' rules applied again, outermost tree last:
/// for normal declarations the tree earlier in shadow-including tree order
/// wins (css-cascade-5 §6.1 context), and the slot nearest the element
/// belongs to the earliest tree.
fn style_flattened_slottable<'a>(
    node: &mut WebCore,
    current: &FlattenedSlotContext<'_>,
    enclosing: &[&'a Stylesheet],
    outer: &mut Vec<(WebCore, &'a Stylesheet)>,
    candidates: &mut Vec<usize>,
) {
    let (viewport_w, viewport_h) = current.viewport;
    if node.tag == "slot" && !enclosing.is_empty() && outer.len() < 32 {
        outer.push((shallow_slot(node), enclosing[0]));
        for child in &mut node.children {
            style_flattened_slottable(child, current, &enclosing[1..], outer, candidates);
        }
        outer.pop();
        return;
    }
    let parent_style = outer.last().map_or(&current.slot.style, |(slot, _)| &slot.style).clone();
    if node.is_text_node() {
        inherit_from_assigned_slot(node, &parent_style);
        return;
    }
    crate::css::cascade::apply_host_projected_rules_to_projected(
        node,
        current.host_node,
        current.sheet,
        Some(&parent_style),
        viewport_w,
        viewport_h,
        candidates,
    );
    // A node slotted straight into this slot took the slot's `::slotted()`
    // rules in its own cascade (`cascade.rs` `apply_slotted_rules_to_light`),
    // as the copy's light original. Through further slots (re-projection)
    // every level is still applied here, in context order.
    if outer.is_empty() { return; }
    crate::css::cascade::apply_slotted_rules_to_projected(
        node,
        Some(current.slot),
        current.slot_ancestors,
        current.sheet,
        Some(&parent_style),
        viewport_w,
        viewport_h,
        candidates,
    );
    for (slot, sheet) in outer.iter() {
        crate::css::cascade::apply_slotted_rules_to_projected(
            node,
            Some(slot),
            &[],
            sheet,
            Some(&parent_style),
            viewport_w,
            viewport_h,
            candidates,
        );
    }
    // css-cascade-5 §6.1 context: important declarations reverse the order
    // of normal ones, so after every level's normal (and important)
    // declarations the important ones are applied again, outermost tree
    // first and the slot's own (innermost) tree last, where they win.
    for (slot, sheet) in outer.iter().rev() {
        crate::css::cascade::apply_slotted_rules_to_projected_phase(
            node, Some(slot), &[], sheet, Some(&parent_style), viewport_w, viewport_h, candidates, true);
    }
    crate::css::cascade::apply_slotted_rules_to_projected_phase(node, Some(current.slot),
        current.slot_ancestors, current.sheet, Some(&parent_style), viewport_w, viewport_h, candidates, true);
}

/// A slotted text node's style: css-scoping-1 §3.1 makes the slot its parent
/// in the flat tree, so it inherits from the slot it is assigned to, not
/// from the host it was cascaded under (WPT css-shadow
/// `reslot-text-inheritance`). A text node has no rules of its own, so
/// inheriting here, after every cascade path has run, gives the same style
/// as a flat-tree cascade would. The light copy's style is kept when the
/// values are the same, so a slot that changes nothing allocates nothing
/// that outlives this call.
fn inherit_from_assigned_slot(node: &mut WebCore, slot_style: &ComputedStyle) {
    let mut text = WebCore::new("#text");
    text.style = std::sync::Arc::new(ComputedStyle::default());
    crate::css::cascade::inherit_non_element_style(&mut text, Some(slot_style));
    if *text.style != *node.style {
        node.style = text.style;
    }
}

/// Put every slot's parked own children (`ShadowRoot::slot_own_children`)
/// back into its box, dropping the projected copies, and mark them for the
/// cascade: their styles were not updated while they were off the tree.
/// The next layout projects again. Returns whether anything was restored.
pub(crate) fn unproject_shadow_root(sr: &mut crate::types::ShadowRoot) -> bool {
    if sr.slot_own_children.is_empty() {
        return false;
    }
    fn restore(nodes: &mut [WebCore], own: &mut Vec<(u32, Vec<WebCore>)>) -> bool {
        let mut restored = false;
        for node in nodes {
            if own.is_empty() { break; }
            if node.tag == "slot" {
                if let Some(index) = own.iter().position(|(slot, _)| *slot == node.node_id) {
                    node.children = own.swap_remove(index).1;
                    mark_restored_subtree(node);
                    restored = true;
                    continue;
                }
            }
            if !is_projected_slot_subtree(node) && restore(&mut node.children, own) {
                node.has_dirty_descendant = true;
                node.has_dirty_layout_descendant = true;
                node.layout.layout_dirty = true;
                restored = true;
            }
        }
        restored
    }
    let mut own = std::mem::take(&mut sr.slot_own_children);
    restore(&mut sr.children, &mut own)
}

/// A slot whose own children came back: they and the slot restyle and lay
/// out afresh.
fn mark_restored_subtree(slot: &mut WebCore) {
    fn mark(node: &mut WebCore) {
        node.cascade_dirty = true;
        node.layout.layout_dirty = true;
        node.layout.intrinsic_dirty = true;
        node.layout.cached_intrinsic_w.set(f32::NAN);
        node.has_dirty_descendant = !node.children.is_empty();
        node.has_dirty_layout_descendant = !node.children.is_empty();
        for child in &mut node.children {
            mark(child);
        }
    }
    mark(slot);
}

pub(crate) const PROJECTED_SLOT_MARKER: &str = "__webcore_projected_slot";

/// css-values-5 §9: `sibling-index()`/`sibling-count()` in a `::slotted()`
/// rule count the slotted element's own DOM siblings. A re-projected copy
/// (styled again at each further slot) has no light siblings there, so its
/// first projection records `index,count` (0-based, element siblings) in the
/// copy's internal data, as `PROJECTED_SLOT_MARKER` is.
const LIGHT_POSITION_MARKER: &str = "__webcore_light_position";

fn record_light_positions(projected: &mut [WebCore], light_children: &[WebCore]) {
    let elements = light_children.iter().filter(|child| child.is_element()).map(|child| child.node_id);
    let count = elements.clone().count();
    for node in projected.iter_mut().filter(|node| node.is_element()) {
        if let Some(index) = elements.clone().position(|id| id == node.node_id) {
            node.data.insert(LIGHT_POSITION_MARKER.to_string(), format!("{index},{count}"));
        }
    }
}

/// The light-tree (index, count) [`record_light_positions`] stored on a
/// projected copy.
pub(crate) fn light_position(node: &WebCore) -> Option<(usize, usize)> {
    let (index, count) = node.data.get(LIGHT_POSITION_MARKER)?.split_once(',')?;
    Some((index.parse().ok()?, count.parse().ok()?))
}

pub(crate) fn is_projected_slot_subtree(node: &WebCore) -> bool {
    node.data.contains_key(PROJECTED_SLOT_MARKER)
}

/// A shadow-tree `<slot>` showing assigned nodes (their projected copies).
/// HTML "contained text auto directionality" skips a descendant slot whose
/// root is a shadow root: its assigned text belongs to the light tree. A
/// slot showing its fallback cannot be told from a light-tree `<slot>` here,
/// so its fallback text still counts.
pub(crate) fn is_slot_showing_assigned_nodes(node: &WebCore) -> bool {
    node.tag == "slot" && node.children.iter().any(is_projected_slot_subtree)
}

fn mark_projected_slot_subtree(node: &mut WebCore) {
    node.data
        .insert(PROJECTED_SLOT_MARKER.to_string(), "1".to_string());
    // These are replacement render nodes, not the laid-out projected copies.
    // Their light-tree source can be clean while its geometry was never used.
    node.layout.layout_dirty = true;
    node.layout.intrinsic_dirty = true;
    node.layout.cached_intrinsic_w.set(f32::NAN);
    for child in &mut node.children {
        mark_projected_slot_subtree(child);
    }
    if let Some(shadow) = node.shadow_root.as_mut() {
        for child in &mut shadow.children {
            mark_projected_slot_subtree(child);
        }
    }
}
