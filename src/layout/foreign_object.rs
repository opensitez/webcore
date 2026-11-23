//! `<foreignObject>` in the main document tree (SVG 2 §12.4 "Embedded
//! foreign object elements").
//!
//! An inline `<svg>` is one replaced box to layout: its projected SVG
//! descendants generate no CSS boxes (`is_layout_inert_svg_node`). A
//! projected `<foreignObject>` is the exception: it establishes a new
//! formatting context, a containing block for every positioned descendant
//! (fixed ones included) and a stacking context, so it is laid out here as
//! an independent layout root whose content box is the element's
//! `width` x `height` in user units.
//!
//! Coordinates: the foreignObject's subtree is laid out in document space
//! with its border box at the `<svg>` root's content-box origin. The local
//! (user-space viewport) coordinate of a point `p` in that subtree is
//! `p - foreignObject.border_rect.origin`, so every consumer recovers the
//! mapping from the element's own rect: whatever moves the `<svg>` box
//! (`shift_rects`) moves the subtree rigidly with it. Paint replays the
//! subtree's display list under the SVG CTM (`svg::paint`), hit testing and
//! `getBoundingClientRect` map through the same CTM (`dom::api`).
//!
//! The gate is not stored anywhere: [`has_foreign_object`] scans the
//! native tree. Pages without a foreignObject never enter this module.

use std::cell::Cell;

use crate::types::{Display, Namespace, WebCore};

use super::{Constraints, LayoutEngine};

/// The deepest foreignObject → svg → foreignObject nesting laid out
/// (and painted). Deeper content is inert: it generates no boxes.
pub(crate) const MAX_FOREIGN_OBJECT_NESTING: u32 = 4;

thread_local! {
    /// How many foreignObject layout/paint/finalize scopes enclose the
    /// current call. Inside one, only SVG-namespace elements are inert.
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// Entered while walking a foreignObject's subtree; restores the depth on
/// every exit path (early return or unwind).
pub(crate) struct ForeignObjectScope(u32);

impl ForeignObjectScope {
    pub(crate) fn enter() -> Self {
        Self(DEPTH.with(|depth| depth.replace(depth.get() + 1)))
    }

    /// A scope that holds the walk outside every foreignObject (a nested
    /// `<svg>` root's own content, which is inert to CSS again).
    pub(crate) fn leave() -> Self {
        Self(DEPTH.with(|depth| depth.replace(0)))
    }
}

impl Drop for ForeignObjectScope {
    fn drop(&mut self) {
        DEPTH.with(|depth| depth.set(self.0));
    }
}

#[inline]
pub(crate) fn foreign_object_depth() -> u32 {
    DEPTH.with(Cell::get)
}

/// A projected SVG `<foreignObject>` element of an inline `<svg>`.
#[inline]
pub(crate) fn is_foreign_object(node: &WebCore) -> bool {
    node.tag == "foreignObject" && node.svg_tree_path.is_some()
}

/// Inside a foreignObject scope, a projected node is inert only when it is
/// an SVG-namespace element (its content belongs to a nested `<svg>`).
#[inline]
pub(crate) fn inert_inside_foreign_object(node: &WebCore) -> bool {
    // A nested `<svg>` in the HTML content is a replaced box again; its own
    // SVG content stays inert below it.
    !is_foreign_object(node) && node.tag != "svg" && *node.namespaces.namespace() != Namespace::Html
}

/// Whether the native tree holds a `<foreignObject>` (the gate; an
/// iterative scan, so nesting depth costs heap, not stack).
pub(crate) fn has_foreign_object(document: &crate::svg::SvgDocument) -> bool {
    let mut pending = vec![&document.root];
    while let Some(node) = pending.pop() {
        if matches!(node.kind, crate::svg::SvgElementKind::ForeignObject) { return true; }
        pending.extend(node.children.iter());
    }
    false
}

#[cfg(test)]
thread_local! {
    /// Tests: the foreignObject path is switched off (the baseline the
    /// display-list equality tests compare against).
    pub(crate) static DISABLED: Cell<bool> = const { Cell::new(false) };
    /// Tests: how many times an svg root passed the gate.
    pub(crate) static GATE_PASSES: Cell<usize> = const { Cell::new(0) };
}

/// Whether an inline `<svg>` root holds a foreignObject in its native tree.
#[inline]
pub(crate) fn svg_root_has_foreign_object(node: &WebCore) -> bool {
    #[cfg(test)]
    if DISABLED.with(Cell::get) { return false; }
    let found = node.tag == "svg" && node.svg_document.as_deref().is_some_and(has_foreign_object);
    #[cfg(test)]
    if found { GATE_PASSES.with(|passes| passes.set(passes.get() + 1)); }
    found
}

/// Whether `node` is an inline `<svg>` whose foreignObjects are layout
/// roots: a document root holding one in its native tree, or an `<svg>`
/// nested in a foreignObject's content (it has no native tree of its own)
/// with a projected foreignObject below it.
pub(crate) fn svg_holds_foreign_object(node: &WebCore) -> bool {
    if node.svg_document.is_some() { return svg_root_has_foreign_object(node); }
    if node.tag != "svg" || node.svg_tree_path.is_none() || foreign_object_depth() == 0 { return false; }
    #[cfg(test)]
    if DISABLED.with(Cell::get) { return false; }
    let mut pending = vec![node];
    while let Some(node) = pending.pop() {
        for child in &node.children {
            if is_foreign_object(child) { return true; }
            if child.is_element() && *child.namespaces.namespace() == Namespace::Svg { pending.push(child); }
        }
    }
    false
}

/// A length attribute of an SVG element in user units: percentages of the
/// nearest viewport's width or height (SVG 2 §8.9).
fn svg_attribute_length(node: &WebCore, name: &str, basis: f32, font_px: f32, root_font_px: f32) -> Option<f32> {
    use crate::svg::geometry::SvgLength;
    let value = node.attributes.get(name)?;
    Some(match crate::svg::geometry::parse_svg_length(value.trim())? {
        SvgLength::Number(value) | SvgLength::Px(value) => value,
        SvgLength::Percent(value) => value / 100.0 * basis,
        SvgLength::Em(value) => value * font_px,
        SvgLength::Rem(value) => value * root_font_px,
        SvgLength::FontRelative(value, _) => value * font_px,
    })
}

/// The viewport size a nested `<svg>` establishes for its descendants.
fn nested_viewport(node: &WebCore, outer: (f32, f32), font_px: f32, root_font_px: f32) -> (f32, f32) {
    if let Some(view_box) = crate::svg::geometry::parse_view_box(node.attributes.get("viewBox").map(|v| v.as_str())) {
        return (view_box.width, view_box.height);
    }
    (svg_attribute_length(node, "width", outer.0, font_px, root_font_px).unwrap_or(outer.0),
        svg_attribute_length(node, "height", outer.1, font_px, root_font_px).unwrap_or(outer.1))
}

/// The foreignObject's viewport size in user units: its `width`/`height`
/// geometry properties (CSS when specified, else the attributes; SVG 2
/// §12.4, `auto` is 0).
pub(crate) fn foreign_object_size(node: &WebCore, viewport: (f32, f32), font_px: f32, root_font_px: f32,
    viewport_px: (f32, f32)) -> (f32, f32) {
    let css = |length: &crate::types::CssLength, basis: f32| (!length.is_auto())
        .then(|| length.resolve_vp(font_px, basis, root_font_px, viewport_px.0, viewport_px.1));
    let w = css(&node.style.box_.width, viewport.0)
        .or_else(|| svg_attribute_length(node, "width", viewport.0, font_px, root_font_px))
        .unwrap_or(0.0);
    let h = css(&node.style.box_.height, viewport.1)
        .or_else(|| svg_attribute_length(node, "height", viewport.1, font_px, root_font_px))
        .unwrap_or(0.0);
    (if w.is_finite() { w.max(0.0) } else { 0.0 }, if h.is_finite() { h.max(0.0) } else { 0.0 })
}

/// A foreignObject is a block container (SVG 2 §12.4: it establishes a new
/// block formatting context); its specified inline-level display is
/// blockified at layout time, as grid items are (`grid::blockify_grid_item`).
fn blockify(node: &mut WebCore) {
    let display = match node.style.box_.display {
        Display::Inline | Display::InlineBlock => Some(Display::Block),
        Display::InlineFlex => Some(Display::Flex),
        Display::InlineGrid => Some(Display::Grid),
        Display::InlineTable => Some(Display::Table),
        _ => None,
    };
    if let Some(display) = display { std::sync::Arc::make_mut(&mut node.style).box_.display = display; }
}

impl LayoutEngine {
    /// Lays out every projected foreignObject of the inline `<svg>` root
    /// `svg` (those inside `<defs>`/`<symbol>` too: a `<use>` instance
    /// replays the original's list). Runs after the root's box is placed,
    /// cache hits included; a clean foreignObject takes the ordinary cached
    /// path of `layout_box`.
    pub(super) fn layout_foreign_objects(&self, svg: &mut WebCore, font_px: f32) {
        if foreign_object_depth() >= MAX_FOREIGN_OBJECT_NESTING { return; }
        if !svg_holds_foreign_object(svg) { return; }
        if matches!(svg.used_display(), Display::None) { return; }
        let content = svg.layout.content_rect;
        let viewport = crate::svg::geometry::parse_view_box(svg.attributes.get("viewBox").map(|v| v.as_str()))
            .map_or((content.w, content.h), |view_box| (view_box.width, view_box.height));
        let root_font_px = self.root_font_px;
        // Index paths of the foreignObjects with their viewport and parent
        // font size, collected without recursion.
        let mut found: Vec<(Vec<usize>, (f32, f32), f32)> = Vec::new();
        let mut pending: Vec<(&WebCore, Vec<usize>, (f32, f32), f32)> = vec![(&*svg, Vec::new(), viewport, font_px)];
        while let Some((node, path, viewport, font_px)) = pending.pop() {
            for (index, child) in node.children.iter().enumerate() {
                if !child.is_element() { continue; }
                let mut child_path = path.clone();
                child_path.push(index);
                if is_foreign_object(child) {
                    found.push((child_path, viewport, font_px));
                    continue;
                }
                // SVG-namespace containers only: HTML is reached through a
                // foreignObject, and its own layout handles nested roots.
                if *child.namespaces.namespace() != Namespace::Svg { continue; }
                let child_font_px = child.style.font_size_px(font_px, root_font_px);
                let child_viewport = if child.tag == "svg" {
                    nested_viewport(child, viewport, child_font_px, root_font_px)
                } else { viewport };
                pending.push((child, child_path, child_viewport, child_font_px));
            }
        }
        if found.is_empty() { return; }
        // The foreignObjects lay out after the root left its own layout, so
        // its query container scope is opened again for their container
        // units (a foreignObject itself is none; Chrome 158: `10cqw` in a
        // 200px `container-type: size` svg is 20px).
        let _query = self.enter_query_container(svg, content.w, Some(content.h), font_px, root_font_px);
        let origin = (content.x, content.y);
        for (path, viewport, parent_font_px) in found {
            let mut node = &mut *svg;
            for index in path { node = &mut node.children[index]; }
            self.layout_foreign_object(node, origin, viewport, parent_font_px);
        }
    }

    fn layout_foreign_object(&self, node: &mut WebCore, origin: (f32, f32), viewport: (f32, f32),
        parent_font_px: f32) {
        let root_font_px = self.root_font_px;
        if matches!(node.style.box_.display, Display::None | Display::Contents) {
            super::clear_layout_subtree(node);
            return;
        }
        let font_px = node.style.font_size_px(parent_font_px, root_font_px);
        let (w, h) = foreign_object_size(node, viewport, font_px, root_font_px, (self.viewport_w, self.viewport_h));
        blockify(node);
        let _scope = ForeignObjectScope::enter();
        let old_fixed_cb = self.fixed_cb.get();
        let old_fixed_cb_owner = self.fixed_cb_owner.get();
        self.fixed_cb.set(crate::types::Rect::new(origin.0, origin.1, w, h));
        self.fixed_cb_owner.set(Some(node.node_id));
        let mut constraints = Constraints::with_height(w, h, origin.0, origin.1, parent_font_px, root_font_px);
        constraints.forced_width = Some(w);
        constraints.forced_height = Some(h);
        constraints.force_independent_formatting_context = true;
        self.layout_box(node, &constraints);
        self.fixed_cb.set(old_fixed_cb);
        self.fixed_cb_owner.set(old_fixed_cb_owner);
    }
}
