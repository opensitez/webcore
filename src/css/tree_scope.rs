//! Tree-scoped names and references (css-scoping-1 §3.5).
//!
//! `@position-try` and `@keyframes` names, `anchor-name`,
//! `view-transition-name` (css-view-transitions-1 §3.1.1: a name set by a
//! shadow tree's sheet is ignored) and `view-transition-class`
//! (css-view-transitions-2, the same), and the references
//! to them (`position-try-fallbacks`, `animation-name`, `position-anchor`,
//! `anchor()`/`anchor-size()`) belong to the tree scope of the declaration
//! that set them: the document, or a shadow root, named here by its host's
//! node id. A reference resolves in its own tree scope first, then in each
//! shadow-including ancestor's, outward to the document. Chrome 155 agrees,
//! also when a document anchor follows the shadow tree's in tree order
//! (agent-tools/shadowr4/c/order2.html).
//!
//! **Storage.** Each tree-scoped value carries a raw scope: 0 until stamped
//! (read as the document), else the scope + 1. Values are parsed and
//! compiled without one; the applicator that applies a sheet's declarations
//! stamps the unstamped values with the sheet's `Stylesheet::tree_scope`
//! ([`settle`]). The document's own cascade never stamps, so pages without
//! shadow roots pay nothing. An applicator that applies another tree's
//! declarations on top of an element's own (`:host`, `::slotted()`,
//! `::part()`) first settles the element's own values with the element's
//! tree, then its own with its sheet's.
//!
//! **Lookup.** [`TreeScopes`] maps each scope to its parent scope and a
//! per-scope payload (a sheet's `@position-try` rules, its keyframes), and
//! [`TreeScopes::resolve`] walks outward from a reference's scope.

use std::collections::HashMap;
use std::sync::Arc;

use crate::types::{ComputedStyle, CssLength, ViewTransitionGroupValue, WebCore};

/// `RareStyle::tree_scopes` slots.
pub(crate) const ANCHOR_NAME: usize = 0;
pub(crate) const POSITION_ANCHOR: usize = 1;
pub(crate) const ANIMATION_NAME: usize = 2;
pub(crate) const VIEW_TRANSITION_NAME: usize = 3;
pub(crate) const VIEW_TRANSITION_CLASS: usize = 4;

/// The scope a raw value names (unstamped reads as the document).
#[inline]
pub(crate) fn decode(raw: u32) -> u32 { raw.saturating_sub(1) }

#[inline]
pub(crate) fn encode(scope: u32) -> u32 { scope.saturating_add(1) }

/// The declaring tree scope of `style`'s value in `slot` (0 = the document).
pub(crate) fn of(style: &ComputedStyle, slot: usize) -> u32 { decode(style.rare().tree_scopes[slot]) }

fn lengths(style: &ComputedStyle) -> [&CssLength; 14] {
    let (b, s) = (&*style.box_, &*style.spacing);
    [&b.top, &b.right, &b.bottom, &b.left, &b.width, &b.height, &b.min_width, &b.min_height,
        &b.max_width, &b.max_height, &s.margin_top, &s.margin_right, &s.margin_bottom, &s.margin_left]
}

fn lengths_mut(style: &mut ComputedStyle) -> [&mut CssLength; 14] {
    let spacing = &mut *style.spacing;
    let b = &mut *style.box_;
    [&mut b.top, &mut b.right, &mut b.bottom, &mut b.left, &mut b.width, &mut b.height,
        &mut b.min_width, &mut b.min_height, &mut b.max_width, &mut b.max_height,
        &mut spacing.margin_top, &mut spacing.margin_right, &mut spacing.margin_bottom, &mut spacing.margin_left]
}

fn has_anchor_name(style: &ComputedStyle) -> bool { !matches!(style.anchor_name.as_str(), "" | "none") }
fn has_position_anchor(style: &ComputedStyle) -> bool { style.position_anchor.starts_with("--") }
fn has_view_transition_name(style: &ComputedStyle) -> bool {
    !matches!(style.view_transition_name.trim(), "" | "none")
}
fn has_view_transition_class(style: &ComputedStyle) -> bool {
    style.rare.as_deref().is_some_and(|rare| rare.view_transition_class().is_some())
}
fn unstamped_view_transition_group(style: &ComputedStyle) -> bool {
    style.rare().view_transition_values.as_deref().is_some_and(|values|
        values.group != ViewTransitionGroupValue::Normal && values.group_raw_scope == 0)
}

fn has_animation_name(style: &ComputedStyle) -> bool {
    style.rare.as_deref().is_some_and(|rare| rare.animations.iter().any(|animation| !animation.name.is_empty()))
}

/// Whether `style` (or its `::before`/`::after`) holds an unstamped
/// tree-scoped value.
fn unstamped(style: &ComputedStyle) -> bool {
    let rare = style.rare();
    lengths(style).iter().any(|length| matches!(length, CssLength::Anchor(anchor) if anchor.raw_scope() == 0))
        || rare.position_try_fallbacks.value().is_some_and(|value| value.raw_scope() == 0)
        || (has_anchor_name(style) && rare.tree_scopes[ANCHOR_NAME] == 0)
        || (has_position_anchor(style) && rare.tree_scopes[POSITION_ANCHOR] == 0)
        || (has_animation_name(style) && rare.tree_scopes[ANIMATION_NAME] == 0)
        || (has_view_transition_name(style) && rare.tree_scopes[VIEW_TRANSITION_NAME] == 0)
        || (has_view_transition_class(style) && rare.tree_scopes[VIEW_TRANSITION_CLASS] == 0)
        || unstamped_view_transition_group(style)
        || [&style.before_style, &style.after_style].into_iter().flatten().any(|pseudo| unstamped(pseudo))
}

fn stamp(style: &mut ComputedStyle, raw: u32) {
    for length in lengths_mut(style) {
        if let CssLength::Anchor(anchor) = length && anchor.raw_scope() == 0 { anchor.set_raw_scope(raw); }
    }
    if style.rare().position_try_fallbacks.value().is_some_and(|value| value.raw_scope() == 0)
        && let Some(value) = style.rare_mut().position_try_fallbacks.value_mut() {
        value.set_raw_scope(raw);
    }
    for (slot, present) in [(ANCHOR_NAME, has_anchor_name(style)), (POSITION_ANCHOR, has_position_anchor(style)),
        (ANIMATION_NAME, has_animation_name(style)), (VIEW_TRANSITION_NAME, has_view_transition_name(style)),
        (VIEW_TRANSITION_CLASS, has_view_transition_class(style))] {
        if present && style.rare().tree_scopes[slot] == 0 { style.rare_mut().tree_scopes[slot] = raw; }
    }
    if unstamped_view_transition_group(style) {
        style.edit_view_transition_values(|values| values.group_raw_scope = raw);
    }
    for pseudo in [&mut style.before_style, &mut style.after_style].into_iter().flatten() {
        if unstamped(pseudo) { stamp(Arc::make_mut(pseudo), raw); }
    }
}

/// Stamp `style`'s unstamped tree-scoped values with `scope`, the tree of the
/// declarations just applied. Clones a shared style only when it changes.
pub(crate) fn settle(style: &mut Arc<ComputedStyle>, scope: u32) {
    if unstamped(style) { stamp(Arc::make_mut(style), encode(scope)); }
}

/// [`settle`] on an owned style.
pub(crate) fn settle_owned(style: &mut ComputedStyle, scope: u32) {
    if unstamped(style) { stamp(style, encode(scope)); }
}

/// After `property: inherit` copied the parent's value: a parent value that
/// was never stamped came from the document's cascade, and keeps that tree
/// rather than taking the applying sheet's (css-scoping-1 §3.5: an inherited
/// reference keeps its tree).
pub(crate) fn keep_inherited_scope(style: &mut ComputedStyle, id: super::properties::PropertyId) {
    use super::properties::PropertyId::*;
    let document = encode(0);
    let slot = match id {
        AnchorName => Some(ANCHOR_NAME),
        PositionAnchor => Some(POSITION_ANCHOR),
        AnimationName | Animation => Some(ANIMATION_NAME),
        ViewTransitionName => Some(VIEW_TRANSITION_NAME),
        ViewTransitionClass => Some(VIEW_TRANSITION_CLASS),
        _ => None,
    };
    if let Some(slot) = slot {
        let present = match slot { ANCHOR_NAME => has_anchor_name(style), POSITION_ANCHOR => has_position_anchor(style),
            VIEW_TRANSITION_NAME => has_view_transition_name(style),
            VIEW_TRANSITION_CLASS => has_view_transition_class(style), _ => has_animation_name(style) };
        if present && style.rare().tree_scopes[slot] == 0 { style.rare_mut().tree_scopes[slot] = document; }
        return;
    }
    if id == ViewTransitionGroup {
        if unstamped_view_transition_group(style) {
            style.edit_view_transition_values(|values| values.group_raw_scope = document);
        }
        return;
    }
    if matches!(id, PositionTryFallbacks | PositionTry) {
        if style.rare().position_try_fallbacks.value().is_some_and(|value| value.raw_scope() == 0)
            && let Some(value) = style.rare_mut().position_try_fallbacks.value_mut() { value.set_raw_scope(document); }
        return;
    }
    let index = match id {
        Top => 0, Right => 1, Bottom => 2, Left => 3, Width => 4, Height => 5, MinWidth => 6, MinHeight => 7,
        MaxWidth => 8, MaxHeight => 9, MarginTop => 10, MarginRight => 11, MarginBottom => 12, MarginLeft => 13,
        _ => return,
    };
    if let CssLength::Anchor(anchor) = lengths_mut(style)[index] && anchor.raw_scope() == 0 {
        anchor.set_raw_scope(document);
    }
}

/// Copy `source`'s raw scope in `slot` with its value (`inherit`, `revert`).
pub(crate) fn copy_slot(d: &mut ComputedStyle, s: &ComputedStyle, slot: usize) {
    let raw = s.rare().tree_scopes[slot];
    if d.rare().tree_scopes[slot] != raw { d.rare_mut().tree_scopes[slot] = raw; }
}

/// A newly applied value in `slot` is unstamped until its applicator settles it.
pub(crate) fn clear_slot(style: &mut ComputedStyle, slot: usize) {
    if let Some(rare) = style.rare.as_deref_mut() && rare.tree_scopes[slot] != 0 { rare.tree_scopes[slot] = 0; }
}

/// Every tree scope of a document: the document (0) and one per shadow
/// root, with its parent scope and a payload taken from its stylesheet.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TreeScopes<T> {
    /// (scope, parent scope, payload); the document first.
    scopes: Vec<(u32, u32, T)>,
    index: HashMap<u32, usize>,
}

impl<T> TreeScopes<T> {
    /// The document alone.
    pub(crate) fn document(payload: T) -> Self {
        Self { scopes: vec![(0, 0, payload)], index: HashMap::new() }
    }

    /// The document and every shadow root under `root`, each shadow root's
    /// payload from `of` (its stylesheet).
    pub(crate) fn build<'a>(root: &'a WebCore, payload: T, of: &mut impl FnMut(&'a crate::css::Stylesheet) -> T) -> Self {
        fn walk<'a, T>(node: &'a WebCore, scope: u32, out: &mut TreeScopes<T>,
            of: &mut impl FnMut(&'a crate::css::Stylesheet) -> T) {
            if let Some(shadow) = node.shadow_root.as_deref()
                && node.node_id != 0 && !out.index.contains_key(&node.node_id) {
                out.index.insert(node.node_id, out.scopes.len());
                out.scopes.push((node.node_id, scope, of(&shadow.stylesheet)));
                for child in &shadow.children { walk(child, node.node_id, out, of); }
            }
            for child in &node.children { walk(child, scope, out, of); }
        }
        let mut scopes = Self::document(payload);
        walk(root, 0, &mut scopes, of);
        scopes
    }

    /// Whether this is the document alone, with `payload`.
    pub(crate) fn is_document_only<P: ?Sized>(&self, payload: &P) -> bool where T: PartialEq<P> {
        self.scopes.len() == 1 && self.scopes[0].2 == *payload
    }

    /// The scope around `scope`; `None` past the document. An unknown scope
    /// (a tree gone since the table was built) falls back to the document.
    pub(crate) fn parent(&self, scope: u32) -> Option<u32> {
        if scope == 0 { return None; }
        Some(self.index.get(&scope).map_or(0, |&at| self.scopes[at].1))
    }

    fn payload(&self, scope: u32) -> Option<&T> {
        if scope == 0 { return Some(&self.scopes[0].2); }
        self.index.get(&scope).map(|&at| &self.scopes[at].2)
    }

    /// The first answer walking outward from `from`, with the scope that gave it.
    pub(crate) fn resolve<'a, R>(&'a self, from: u32, mut find: impl FnMut(&'a T) -> Option<R>) -> Option<(u32, R)> {
        let mut scope = Some(from);
        while let Some(current) = scope {
            if let Some(found) = self.payload(current).and_then(&mut find) { return Some((current, found)); }
            scope = self.parent(current);
        }
        None
    }
}

/// The first answer of `find` over `from` and its ancestor scopes in
/// `scopes`, outward; the document alone when `from` is the document.
pub(crate) fn outward<T, R>(scopes: &TreeScopes<T>, from: u32, mut find: impl FnMut(u32) -> Option<R>) -> Option<R> {
    let mut scope = Some(from);
    while let Some(current) = scope {
        if let Some(found) = find(current) { return Some(found); }
        scope = scopes.parent(current);
    }
    None
}

/// A sheet's `@keyframes` rules by name.
pub(crate) type KeyframeMap = HashMap<String, Arc<Vec<crate::types::KeyframeStop>>>;

/// The one `@keyframes` lookup (css-scoping-1 §3.5, css-animations-1 §2):
/// an `animation-name` resolves in its declaration's tree scope, then
/// outward. The shadow trees' keyframes are gathered only when a scoped
/// name is looked up, so a document's own animations read its map directly.
pub(crate) struct Keyframes<'a> {
    document: &'a KeyframeMap,
    root: &'a WebCore,
    shadow: std::cell::OnceCell<TreeScopes<&'a KeyframeMap>>,
}

impl<'a> Keyframes<'a> {
    pub(crate) fn new(document: &'a KeyframeMap, root: &'a WebCore) -> Self {
        Self { document, root, shadow: std::cell::OnceCell::new() }
    }

    /// The keyframes `name` names from tree scope `scope`.
    pub(crate) fn get(&self, scope: u32, name: &str) -> Option<&'a Arc<Vec<crate::types::KeyframeStop>>> {
        let authored = if scope == 0 {
            self.document.get(name)
        } else {
            let scopes = self.shadow.get_or_init(|| TreeScopes::build(self.root, self.document, &mut |sheet| &sheet.keyframes));
            scopes.resolve(scope, |map| map.get(name)).map(|(_, stops)| stops)
        };
        authored.or_else(|| super::view_transition::global_ua_keyframes(name))
    }
}
