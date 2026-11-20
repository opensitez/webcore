//! Flat-tree inheritance: the style a child inherits from when its flat-tree
//! parent is a slot rather than its DOM parent.
//!
//! css-scoping-1 §3.1: inheritance follows the flat tree, so a shadow host's
//! light child that is assigned to a slot inherits from that slot (WPT
//! css-shadow `css-scoping-shadow-slot-style`), and its descendants inherit
//! from it as usual. A light child assigned to no slot is not in the flat
//! tree and keeps its DOM parent, the host.
//!
//! HTML §15.3.8 gives `details` a shadow tree of two slots: the first takes
//! the first child `summary`, the second (styled by `::details-content`,
//! css-pseudo-4 §6) takes every other child. Its slotted children inherit
//! from the `::details-content` box, which inherits from the details: `color`
//! on `::details-content` reaches the content (Chrome 155; WPT css-shadow
//! `slotted-details-content`). The details' own `::before`/`::after` and its
//! first `summary` keep inheriting from the details.
//!
//! Every cascade walk (the recursive cascade, the cursor, the incremental
//! descent, the container pass and the hover swap) asks
//! [`FlatTreeParents::parent_style`] for the style a child inherits from, so
//! they all give an element the same parent. A host's slots must be styled
//! before its light children: the recursive cascade cascades the shadow tree
//! first (`cascade.rs` `cascade_shadow_host`). An element that is neither a
//! `details` nor a shadow host costs one tag comparison and one pointer test.

use std::sync::Arc;

use crate::types::{ComputedStyle, WebCore};

/// Where a node's children inherit from when that is not the node itself.
pub(crate) enum FlatTreeParents {
    /// A `details` element's content slot.
    Details { style: Arc<ComputedStyle>, first_summary: Option<usize> },
    /// A shadow host: per light child (by index into its children), the
    /// style of the slot it is assigned to, `None` when it is unassigned.
    Slots(Vec<Option<Arc<ComputedStyle>>>),
}

impl FlatTreeParents {
    /// The flat-tree parents of `node`'s children: its slots' styles when it
    /// is a shadow host, its content slot when it is a `details` with a
    /// `::details-content` style (the UA sheet always gives one). Read the
    /// slots after the shadow tree has been cascaded.
    #[inline]
    pub(crate) fn of(node: &WebCore) -> Option<Self> {
        if let Some(shadow) = node.shadow_root.as_deref() {
            return Self::of_host(shadow, &node.children);
        }
        if node.tag != "details" { return None; }
        Self::of_details(&node.style, &node.children)
    }

    /// The slots a host's `light_children` are assigned to
    /// (`types/slots.rs` `assigned_slot_styles`), `None` when none is.
    #[inline(never)]
    fn of_host(shadow: &crate::types::ShadowRoot, light_children: &[WebCore]) -> Option<Self> {
        if light_children.is_empty() { return None; }
        let styles = crate::types::slots::assigned_slot_styles(shadow, light_children);
        styles.iter().any(Option::is_some).then_some(Self::Slots(styles))
    }

    /// [`Self::of`] for a `details` element, from its style and children.
    pub(crate) fn of_details(style: &ComputedStyle, children: &[WebCore]) -> Option<Self> {
        let style = style.details_content_style.clone()?;
        Some(Self::Details { style, first_summary: children.iter().position(|child| child.tag == "summary") })
    }

    /// The slot style the child at `index` inherits from, `None` when it
    /// inherits from its DOM parent. For a `details`: every child but the
    /// first `summary` and the details' own pseudo boxes is slotted (the
    /// layout-time slot box, an anonymous block, too, so its children
    /// inherit through it).
    #[inline]
    pub(crate) fn slot_style(&self, index: usize, child: &WebCore) -> Option<&Arc<ComputedStyle>> {
        match self {
            Self::Details { style, first_summary } => (Some(index) != *first_summary
                && !matches!(child.tag.as_str(), "::before" | "::after")).then_some(style),
            Self::Slots(styles) => styles.get(index).and_then(Option::as_ref),
        }
    }

    /// The style the child at `index` inherits from: its slot's when
    /// slotted, else `parent`.
    #[inline]
    pub(crate) fn parent_style<'a>(parents: Option<&'a Self>, parent: &'a Arc<ComputedStyle>, index: usize,
        child: &WebCore) -> &'a Arc<ComputedStyle> {
        parents.and_then(|parents| parents.slot_style(index, child)).unwrap_or(parent)
    }

    /// The custom properties the child at `index` inherits (`parent_vars`
    /// unless it is slotted).
    #[inline]
    pub(crate) fn parent_vars<'a>(parents: Option<&'a Self>, parent_vars: &'a crate::types::var_map::VarMap,
        index: usize, child: &WebCore) -> &'a crate::types::var_map::VarMap {
        match parents.and_then(|parents| parents.slot_style(index, child)) {
            Some(style) => &style.custom_props,
            None => parent_vars,
        }
    }
}

/// The slot a host's light child is assigned to, for its `::slotted()`
/// rules (`cascade.rs` `apply_slotted_rules_to_light`): the shadow tree's
/// sheet, the slot, and the slot's ancestors in the tree, host first.
pub(crate) struct SlottedFor<'a> {
    pub(crate) sheet: &'a crate::css::Stylesheet,
    pub(crate) slot: &'a WebCore,
    pub(crate) slot_ancestors: &'a [crate::css::matching::AncestorInfo],
}

/// Per light child of a shadow host, the slot whose `::slotted()` rules it
/// takes in its own cascade (css-scoping-1 §3.2.2), from the same
/// assignment `FlatTreeParents` inherits through. `None` when the host's
/// sheet has no `::slotted()` rule or nothing is assigned.
pub(crate) struct SlottedScope<'a> {
    sheet: &'a crate::css::Stylesheet,
    slots: Vec<(&'a WebCore, Vec<crate::css::matching::AncestorInfo>)>,
    per_child: Vec<Option<usize>>,
}

impl<'a> SlottedScope<'a> {
    /// `host`: the host's ancestor record (`projected_ancestor_info`).
    pub(crate) fn of(shadow: &'a crate::types::ShadowRoot, light_children: &[WebCore],
        host: crate::css::matching::AncestorInfo) -> Option<Self>
    {
        if light_children.is_empty() || !shadow.stylesheet.rules.iter().any(|rule| rule.is_slotted) {
            return None;
        }
        let assignment = crate::types::slots::slot_assignment(shadow, light_children);
        if assignment.is_empty() { return None; }
        let shown = crate::types::slots::shown_slots_with_ancestors(shadow, host);
        let mut slots = Vec::new();
        let mut per_child = vec![None; light_children.len()];
        for (slot, nodes) in assignment {
            let Some(entry) = shown.iter().find(|(candidate, _)| candidate.node_id == slot) else { continue };
            slots.push((entry.0, entry.1.clone()));
            // A `<slot>` slotted into another slot is re-projected: it stands
            // for its own assigned nodes, which take the rules at projection
            // (`types/slots.rs`), and `::slotted()` never matches it.
            for index in nodes.into_iter().filter(|&index| light_children[index].tag != "slot") {
                per_child[index] = Some(slots.len() - 1);
            }
        }
        (!slots.is_empty()).then_some(Self { sheet: &shadow.stylesheet, slots, per_child })
    }

    /// The slot the light child at `index` takes `::slotted()` rules from.
    pub(crate) fn for_child(&self, index: usize) -> Option<SlottedFor<'_>> {
        let (slot, ancestors) = &self.slots[(*self.per_child.get(index)?)?];
        Some(SlottedFor { sheet: self.sheet, slot, slot_ancestors: ancestors })
    }
}
