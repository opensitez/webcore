//! Anchor positioning (css-anchor-position-1): resolving `anchor()` and
//! `anchor-size()` against the anchor boxes of a containing block.
//!
//! The functions read laid-out boxes, so they cannot resolve while the
//! containing block is still laying out its in-flow content (an in-flow
//! anchor later in tree order is acceptable). Instead, once a containing
//! block's subtree is laid out, `place_anchored` collects its anchor boxes
//! and re-places only the absolutely positioned boxes whose insets or sizes
//! use the functions. Coordinates are recorded relative to the containing
//! block, so a later shift of the whole subtree keeps them valid.

use super::*;
use crate::css::anchor::{AnchorQuery, AnchorSide, AnchorSize};

#[derive(Clone, Debug)]
struct AnchorBox {
    name: String,
    rect: Rect,
    /// Pre-order index under the containing block.
    order: usize,
    /// The pre-order index of the outermost box between the containing block
    /// and this one (inclusive) that establishes a containing block, when it
    /// is absolutely positioned. Such anchors must precede the query box.
    absolute_gate: Option<usize>,
    node_id: u32,
    /// Scroll containers between the containing block and this box, with the
    /// scroll offsets the layout saw (§2.5).
    scrollers: Vec<ScrollDep>,
    /// Whether the viewport's scroll moves this box (no fixed ancestor).
    viewport: bool,
    visible: bool,
    /// The pre-order range of the nearest `anchor-scope` element covering
    /// this name: only queries inside it see the anchor (§2.3).
    scope: Option<(usize, usize)>,
    /// The accumulated transform of the boxes between the containing block
    /// and this box (exclusive), and the context its own transform's lengths
    /// resolve in, for `anchor_rect`.
    parent_transform: Xf,
    /// The parent block's content x-range: the line a block inside an inline
    /// anchor spans (`anchor_rect`).
    line: Option<(f32, f32)>,
    /// How far sticky positioning moved this box (its own and its sticky
    /// ancestors' offsets below the containing block): the anchor box is
    /// where it is stuck (WPT `anchor-scroll-to-sticky-*`).
    sticky: (f32, f32),
    /// The scroll container whose scroll moves this box by sticky
    /// positioning (its own or a sticky ancestor's), as seen by this
    /// layout: a scroll of it re-places the boxes anchored here (WPT
    /// `anchor-scroll-to-sticky-002`, where it is the containing block).
    sticky_dep: Option<ScrollDep>,
    /// The 1-based top-layer position of the top-layer element holding this
    /// box (0 outside the top layer).
    layer: u16,
    transform_ctx: crate::types::TransformCtx,
    /// The tree scope of the `anchor-name` declaration (css-scoping-1 §3.5;
    /// 0 for the document and for implicit anchors).
    tree_scope: u32,
}

/// An anchor name with the tree scope of the reference naming it.
type ScopedName = (String, u32);

type Homography = crate::renderer::transform_3d::Homography;

/// `node`'s own transform about `rect` as a homography, when it has one.
fn own_transform(node: &WebCore, rect: &Rect, ctx: &crate::types::TransformCtx) -> Option<crate::types::Matrix4> {
    if !node.transform_applies() || !node.style.has_transform() { return None; }
    Some(crate::renderer::transform_3d::local_matrix4(node, &node.style, rect, ctx))
}

/// The transforms between a box and the containing block: those already
/// flattened into the plane, then the open 3D rendering context's matrix,
/// which `preserve-3d` boxes extend without flattening (WPT `transform-005`:
/// two opposite `rotate3d()` turns cancel).
#[derive(Clone, Copy, Debug, Default)]
struct Xf { flat: Option<Homography>, open: Option<crate::types::Matrix4> }

fn then_3d(open: Option<crate::types::Matrix4>, own: Option<crate::types::Matrix4>) -> Option<crate::types::Matrix4> {
    match (open, own) {
        (Some(open), Some(own)) => Some(crate::types::matrix4_multiply(&open, &own)),
        (open, own) => open.or(own),
    }
}

/// The plane mapping of a box with its own matrix `own` under `parent`.
fn mapping(parent: &Xf, own: Option<crate::types::Matrix4>) -> Option<Homography> {
    compose(parent.flat.as_ref(), then_3d(parent.open, own).map(|m| crate::renderer::transform_3d::plane_homography(&m)))
}

/// What `node`'s descendants see: its context stays open under `preserve-3d`.
fn child_xf(parent: &Xf, node: &WebCore, ctx: &crate::types::TransformCtx) -> Xf {
    use crate::renderer::transform_3d as t3d;
    let open = then_3d(parent.open, own_transform(node, &crate::types::transform_reference_rect(node), ctx));
    if t3d::used_preserve_3d(node) || t3d::passes_3d_context_through(node) {
        Xf { flat: parent.flat, open }
    } else {
        Xf { flat: compose(parent.flat.as_ref(), open.map(|m| t3d::plane_homography(&m))), open: None }
    }
}

fn compose(parent: Option<&Homography>, own: Option<Homography>) -> Option<Homography> {
    match (parent, own) {
        (None, own) => own,
        (Some(parent), None) => Some(*parent),
        (Some(parent), Some(own)) => Some(crate::renderer::transform_3d::multiply_3x3(parent, &own)),
    }
}

/// The anchor's rectangle in the containing block's coordinate space: the
/// bounding box of its fragments (a box split between columns), each mapped
/// through its own transform about that fragment and then the transforms
/// of the boxes between it and the containing block (WPT `transform-001…
/// 009`, `anchor-position-multicol-*`; Chrome 156). A fragment projected
/// entirely behind the viewer contributes nothing.
fn anchor_rect(node: &WebCore, parent: &Xf, ctx: &crate::types::TransformCtx, line: Option<(f32, f32)>) -> Rect {
    anchor_rect_in_flow(node, parent, ctx, line, None).unwrap_or(node.layout.border_rect)
}

fn anchor_rect_in_flow(node: &WebCore, parent: &Xf, ctx: &crate::types::TransformCtx, line: Option<(f32, f32)>,
    columns: Option<&[Rect]>) -> Option<Rect> {
    let layout = &node.layout;
    // An inline box's fragments are its line pieces' content rectangles,
    // each with the edges it owns (an inline anchor across lines or
    // columns: WPT `anchor-position-inline-004…008`).
    let inline = matches!(node.used_display(), Display::Inline | Display::Ruby | Display::RubyText)
        && !node.transform_applies() && !layout.box_fragments.is_empty();
    let rtl = node.style.text.direction == Direction::RTL;
    let inline_fragments: Vec<Rect> = if inline {
        let mut rects: Vec<Rect> = layout.box_fragments.iter().enumerate()
            .map(|(index, fragment)| layout.inline_fragment_border_rect(*fragment, index, rtl)).collect();
        // A block inside the inline (block-in-inline) is part of it: its
        // margin box spans the line width (WPT `anchor-position-inline-008`:
        // a 6em block in an 11em line makes the anchor 11em wide).
        rects.extend(node.effective_children().iter().filter(|child| child.style.is_block_level()
            && !matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
            && child.style.box_.float == Float::None && !matches!(child.used_display(), Display::None))
            .map(|child| {
                let margin = child.layout.margin_rect;
                match line {
                    Some((left, right)) if inline_axis_is_horizontal(node.style.text.writing_mode) =>
                        Rect::new(left, margin.y, right - left, margin.h),
                    _ => margin,
                }
            }));
        rects
    } else { Vec::new() };
    let fragments: &[Rect] = if inline { &inline_fragments }
        else if layout.box_fragments.len() > 1 { &layout.box_fragments }
        else { std::slice::from_ref(&layout.border_rect) };
    let mut union: Option<Rect> = None;
    for fragment in fragments {
        // A fragmented box's transform origin lies in each fragment (Chrome).
        let reference = if fragments.len() > 1 { *fragment } else { crate::types::transform_reference_rect(node) };
        let mapped = match mapping(parent, own_transform(node, &reference, ctx)) {
            None => Some(*fragment),
            Some(h) => crate::renderer::transform_3d::map_rect_bounds(&h, *fragment),
        };
        let Some(rect) = mapped else { continue };
        let rect = match columns {
            Some(columns) => super::block::flow_rect(columns, rect)?,
            None => rect,
        };
        union = Some(match union {
            None => rect,
            Some(previous) => {
                let x = previous.x.min(rect.x);
                let y = previous.y.min(rect.y);
                Rect::new(x, y, previous.right().max(rect.right()) - x, previous.bottom().max(rect.bottom()) - y)
            }
        });
    }
    union
}

/// A scroll container (`VIEWPORT` for the document) and its scroll offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ScrollDep {
    pub(crate) scroller: u32, pub(crate) left: f32, pub(crate) top: f32,
    /// The scroller's padding box, unscrolled.
    pub(crate) clip: Rect,
    /// The scroll offset mapped into the containing block's space through
    /// the scroller's own transform and those between it and the
    /// containing block (WPT `transform-018`: a `scale(2)` scroller
    /// scrolled 150px moves its content 300px). Equal to the offset
    /// without transforms.
    pub(crate) shift: (f32, f32),
}

/// `(left, top)` scrolled inside a box whose content maps through `xf`,
/// from the box's padding origin `origin`, as a displacement in the
/// containing block's space. An open 3D context keeps the raw offset.
fn mapped_scroll(xf: &Xf, origin: (f32, f32), left: f32, top: f32) -> (f32, f32) {
    let (Some(h), None) = (xf.flat, xf.open) else { return (left, top) };
    let point = |x: f32, y: f32| crate::renderer::transform_3d::map_rect_bounds(&h, Rect::new(x, y, 0.0, 0.0)).map(|r| (r.x, r.y));
    match (point(origin.0, origin.1), point(origin.0 + left, origin.1 + top)) {
        (Some(a), Some(b)) => (b.0 - a.0, b.1 - a.1),
        _ => (left, top),
    }
}

/// The clip of an inherited (chained) scroller: none.
const UNCLIPPED: Rect = Rect { x: -1.0e9, y: -1.0e9, w: 2.0e9, h: 2.0e9 };

/// The scroller id recorded for the document's viewport scroll.
pub(crate) const VIEWPORT: u32 = u32::MAX;

#[derive(Clone, Debug, Default)]
pub(crate) struct AnchorTable {
    containing: Rect,
    direction: Direction,
    writing_mode: WritingMode,
    anchors: Vec<AnchorBox>,
    /// Query boxes: node id → pre-order range of their subtrees.
    queries: HashMap<u32, (usize, usize)>,
    /// The document scroll, for the viewport's fixed-position queries.
    viewport_scroll: Option<(f32, f32)>,
    /// Pseudo-element queries → their originating element, the implicit
    /// anchor (§2.1). It is recorded under the name `implicit_name`.
    implicit: HashMap<u32, u32>,
    /// `anchor-scope` elements: pre-order range and scoped names (`all`).
    scopes: Vec<(usize, usize, String)>,
    /// `position-anchor: match-parent` queries → the parent's default
    /// anchor name (`None` when the parent has none, or is not absolutely
    /// positioned, so `position-anchor` does not apply to it).
    match_parent: HashMap<u32, Option<ScopedName>>,
    /// The document's scrollable extent (right, bottom), for the initial
    /// containing block's fixed queries (`shift_bounds`).
    document_extent: (f32, f32),
    /// The containing block is a scroll container: overflow past its
    /// block-end/inline-end padding edges stays reachable by scrolling
    /// (`shift_bounds`).
    scroller_cb: bool,
    /// Out-of-flow boxes whose compensating anchor comes later in tree
    /// order: pre-order range, the anchor name and the scrollers already
    /// holding the box (`resolve_late_chains`).
    late_chains: Vec<(usize, usize, ScopedName, Vec<u32>)>,
    /// The scroll compensation of the query being placed, applied to the
    /// anchor rectangles `find` returns.
    shift: std::cell::Cell<(f32, f32)>,
    /// The containing block's own scroll offset, when it is a scroll
    /// container.
    cb_scroll: (f32, f32),
    cb_id: u32,
    /// Queries inside the top layer → their top-layer position.
    query_layers: HashMap<u32, u16>,
    /// While a box with fallbacks is placed: the source style of the option
    /// tried last, which is the one kept. Its default anchor decides the
    /// scroll compensation (WPT `position-try-switch-to-fixed-anchor`: the
    /// fallback anchors to a fixed box, which the viewport scroll does not
    /// move).
    chosen: std::cell::RefCell<Option<ComputedStyle>>,
    track_choice: std::cell::Cell<bool>,
    /// The laid-out document's `@position-try` scopes and popover invokers
    /// (`LayoutEngine::anchor_inputs`).
    inputs: AnchorInputs,
}

/// Per-document inputs of anchor placement, synced at the start of each
/// layout onto the `LayoutEngine` that lays the document out, so a nested
/// document's layout (an iframe's own engine) never replaces the outer
/// document's, also for the outer document's later subtree relayouts.
#[derive(Clone, Debug, Default)]
pub(crate) struct AnchorInputs {
    /// Each tree scope's `@position-try` rules (css-scoping-1 §3.5); its
    /// parent links also answer the anchor-name lookup (`AnchorTable::pick`).
    try_scopes: Option<std::sync::Arc<TryScopes>>,
    /// The showing popovers' invokers, (popover, invoker) sorted
    /// (`Document::showing_popover_invokers`).
    popover_invokers: std::sync::Arc<[(u32, u32)]>,
}

impl AnchorInputs {
    /// Install a document's `@position-try` rules (`TreeScopes::document`
    /// without shadow roots) and showing popovers' invokers. An unchanged
    /// table is kept.
    pub(crate) fn sync(&mut self, try_scopes: impl FnOnce(Option<&TryScopes>) -> Option<TryScopes>,
        popover_invokers: Vec<(u32, u32)>) {
        if let Some(scopes) = try_scopes(self.try_scopes.as_deref()) { self.try_scopes = Some(std::sync::Arc::new(scopes)); }
        if *self.popover_invokers != *popover_invokers { self.popover_invokers = popover_invokers.into(); }
    }

    fn popover_invoker(&self, popover: u32) -> Option<u32> {
        if popover == 0 { return None; }
        let pairs = &self.popover_invokers;
        pairs.binary_search_by_key(&popover, |&(popover, _)| popover).ok().map(|at| pairs[at].1)
    }

    fn is_popover_invoker(&self, node_id: u32) -> bool {
        node_id != 0 && self.popover_invokers.iter().any(|&(_, invoker)| invoker == node_id)
    }
}

fn implicit_name(node_id: u32) -> String { format!("auto:{node_id}") }

/// Style lengths that may hold anchor functions, in the order they are swapped.
fn anchored_lengths(style: &mut ComputedStyle) -> [&mut CssLength; 14] {
    let spacing = &mut *style.spacing;
    let box_ = &mut *style.box_;
    [&mut box_.top, &mut box_.right, &mut box_.bottom, &mut box_.left,
        &mut box_.width, &mut box_.height, &mut box_.min_width, &mut box_.min_height,
        &mut box_.max_width, &mut box_.max_height,
        &mut spacing.margin_top, &mut spacing.margin_right, &mut spacing.margin_bottom, &mut spacing.margin_left]
}

pub(crate) fn uses_anchor_positioning(style: &ComputedStyle) -> bool {
    position_visibility(style) & (crate::css::anchor::NO_OVERFLOW | crate::css::anchor::ANCHORS_VALID) != 0
        || !style.rare().position_area.is_none() || !style.rare().anchor_center.is_none() || !style.rare().position_try_fallbacks.is_none() || [&style.box_.top, &style.box_.right, &style.box_.bottom, &style.box_.left, &style.box_.width, &style.box_.height,
        &style.box_.min_width, &style.box_.min_height, &style.box_.max_width, &style.box_.max_height,
        &style.spacing.margin_top, &style.spacing.margin_right, &style.spacing.margin_bottom, &style.spacing.margin_left]
        .iter().any(|length| matches!(length, CssLength::Anchor(_)))
}

fn position_visibility(style: &ComputedStyle) -> u8 {
    let value = &style.rare().position_visibility;
    if value.is_none() { return crate::css::anchor::ANCHORS_VISIBLE; }
    crate::css::anchor::parse_position_visibility(value.as_str()).unwrap_or(crate::css::anchor::ANCHORS_VISIBLE)
}

fn anchor_names(style: &ComputedStyle) -> impl Iterator<Item = &str> {
    let names = style.anchor_name.as_str();
    names.split(',').map(str::trim).filter(|name| name.starts_with("--"))
}

#[derive(Clone, Copy)]
struct Search { absolute: bool, fixed: bool }

/// Pre-order walk of the containing block's subtree: anchor boxes, and the
/// query boxes whose containing block this is.
#[allow(clippy::too_many_arguments)]
/// A scroll container on the way down, with whether it is the containing
/// block of absolutely / fixed positioned descendants: an out-of-flow box
/// is clipped only by the scroll containers from its containing block up
/// (CSS 2.1 §11.1.1; WPT `position-visibility-anchors-visible-clip`).
#[derive(Clone, Copy)]
struct Scroller { dep: ScrollDep, positioned_cb: bool, fixed_cb: bool }

fn scroller_deps(scrollers: &[Scroller]) -> Vec<ScrollDep> { scrollers.iter().map(|s| s.dep).collect() }

fn absolute_child(node: &WebCore) -> bool { matches!(node.style.box_.position, Position::Absolute | Position::Fixed) }

/// The scroll containers an out-of-flow box at tree position `index`
/// follows through its compensating anchor, as collected so far (the anchor
/// precedes the box in tree order; scopes are not consulted). They stay with
/// positioned descendants, whose containing block is inside the box.
fn chained_scrollers(table: &AnchorTable, node: &WebCore, index: usize) -> Vec<Scroller> {
    if !uses_anchor_positioning(&node.style) { return Vec::new(); }
    let Some((name, scope)) = compensating_anchor(table, &node.style, node.node_id) else { return Vec::new(); };
    table.pick(&name, scope, |anchor| anchor.order < index && anchor.absolute_gate.is_none_or(|gate| gate < index))
        // Inherited scrollers move the chained box but do not clip its
        // anchors: those hide with the chained box itself (`refresh`; WPT
        // `position-visibility-anchors-visible-chained-004`, whose anchor
        // lies below the scroller's box yet shows).
        .map(|anchor| anchor.scrollers.iter()
            .map(|&dep| Scroller { dep: ScrollDep { clip: UNCLIPPED, ..dep }, positioned_cb: true, fixed_cb: false }).collect())
        .unwrap_or_default()
}

struct AnchorColumnFlow<'a> {
    columns: &'a [Rect],
    complete: std::cell::Cell<bool>,
    fragmented: std::cell::Cell<bool>,
}

#[allow(clippy::too_many_arguments)]
fn collect(engine: &LayoutEngine, table: &mut AnchorTable, node: &WebCore, search: Search,
    gate: Option<Option<usize>>, order: &mut usize, scrollers: &mut Vec<Scroller>, viewport: bool,
    transform: &Xf, font_px: f32, parent_default: Option<&ScopedName>,
    walk: (crate::renderer::display_list_builder::StickyGeometryContext, (f32, f32), (f32, f32), Option<ScrollDep>, u16),
    column_flow: Option<&AnchorColumnFlow<'_>>) {
    let (sticky_ctx, undo, sticky, sticky_dep, layer) = walk;
    for child in node.effective_children() {
        if matches!(child.used_display(), Display::None) { continue; }
        let index = *order;
        // Sticky offsets accumulate down the walk, and so does the scroll
        // compensation an inner pass gave a box (undone: anchors keep their
        // rectangles before compensation, see `refresh_shifted`).
        let mut child_sticky_ctx = sticky_ctx;
        let stuck = child_sticky_ctx.enter(child);
        // In the containing block's space, through the transforms above
        // (WPT `transform-020`/`-022`: a sticky anchor in a scaled scroller).
        let stuck = if stuck == (0.0, 0.0) { stuck } else {
            mapped_scroll(transform, (child.layout.border_rect.x, child.layout.border_rect.y), stuck.0, stuck.1)
        };
        let child_sticky = (sticky.0 + stuck.0, sticky.1 + stuck.1);
        let child_layer = match child.style.effects.top_layer_order { 0 => layer, order => order };
        let own = compensation_of(child);
        let child_undo = (undo.0 + own.0, undo.1 + own.1);
        let child_sticky_dep = if child.style.box_.position == Position::Sticky {
            let free = |scroller: u32, left: f32, top: f32| ScrollDep { scroller, left, top, clip: UNCLIPPED, shift: (0.0, 0.0) };
            scrollers.last().map(|held| free(held.dep.scroller, held.dep.left, held.dep.top))
                .or_else(|| table.scroller_cb.then(|| free(table.cb_id, table.cb_scroll.0, table.cb_scroll.1)))
                .or_else(|| table.viewport_scroll.map(|(left, top)| free(VIEWPORT, left, top)))
        } else { sticky_dep };
        *order += 1;
        // The child's own default anchor name, for `match-parent` below it:
        // only an absolutely positioned box has one.
        let child_default: Option<ScopedName> = match child.style.box_.position {
            Position::Absolute | Position::Fixed => {
                let value = child.style.position_anchor.trim();
                if value.starts_with("--") {
                    Some((value.to_owned(), crate::css::tree_scope::of(&child.style, crate::css::tree_scope::POSITION_ANCHOR)))
                } else if value.eq_ignore_ascii_case("match-parent") {
                    table.match_parent.insert(child.node_id, parent_default.cloned());
                    parent_default.cloned()
                } else if value == "auto" || (value == "normal" && !child.style.rare().position_area.is_none()) {
                    if child.is_pseudo_element() && node.node_id != 0 { Some((implicit_name(node.node_id), 0)) }
                    else { table.inputs.popover_invoker(child.node_id).map(|invoker| (implicit_name(invoker), 0)) }
                } else { None }
            }
            _ => None,
        };
        // An out-of-flow child escapes the scroll containers below its
        // containing block: walk its subtree with the shorter stack.
        let escaped: Option<Vec<Scroller>> = match child.style.box_.position {
            Position::Absolute | Position::Fixed => {
                let fixed = child.style.box_.position == Position::Fixed;
                let keep = scrollers.iter().rposition(|s| if fixed { s.fixed_cb } else { s.positioned_cb })
                    .map_or(0, |cb| cb + 1);
                (keep < scrollers.len()).then(|| scrollers[..keep].to_vec())
            }
            _ => None,
        };
        let mut escaped = escaped;
        let scrollers: &mut Vec<Scroller> = match escaped.as_mut() { Some(short) => short, None => &mut *scrollers };
        // A box that follows its anchor's scroll containers (§2.5) carries
        // its descendants' anchors with it: a query anchored to one of them
        // compensates and is clipped by the same scrollers (WPT
        // `position-visibility-anchors-visible-chained-001`).
        if child.is_pseudo_element() && node.node_id != 0 { table.implicit.insert(child.node_id, node.node_id); }
        else if let Some(invoker) = table.inputs.popover_invoker(child.node_id) { table.implicit.insert(child.node_id, invoker); }
        // Scrollers the box is already inside count once (WPT
        // `anchor-scroll-chained-002`: the first anchor's outer scroller also
        // holds the chained box).
        let chained: Vec<Scroller> = if absolute_child(child) { chained_scrollers(table, child, index) } else { Vec::new() }
            .into_iter().filter(|added| !scrollers.iter().any(|held| held.dep.scroller == added.dep.scroller)).collect();
        let chained_count = chained.len();
        scrollers.extend(chained);
        let late_chain = (absolute_child(child) && uses_anchor_positioning(&child.style))
            .then(|| compensating_anchor(table, &child.style, child.node_id)).flatten()
            .filter(|(name, scope)| table.pick(name, *scope, |anchor| anchor.order < index).is_none());
        let child_font_px = child.style.font_size_px(font_px, engine.root_font_px);
        let transform_ctx = crate::types::TransformCtx { font_px: child_font_px, root_font_px: engine.root_font_px,
            viewport_w: engine.viewport_w, viewport_h: engine.viewport_h };
        let absolute = matches!(child.style.box_.position, Position::Absolute | Position::Fixed);
        // Only the outermost containing-block box below the query's containing
        // block decides; inner ones are irrelevant (§2.4 "acceptable anchor").
        let decided = gate.or_else(|| (absolute || establishes_positioned_containing_block(child))
            .then_some(absolute.then_some(index)));
        let child_gate = decided.flatten();
        let child_viewport = viewport && child.style.box_.position != Position::Fixed;
        let first_anchor = table.anchors.len();
        let originates = child.children.iter().any(|pseudo| pseudo.is_pseudo_element()
            && matches!(pseudo.style.box_.position, Position::Absolute | Position::Fixed));
        let implicit = (originates || table.inputs.is_popover_invoker(child.node_id)).then(|| implicit_name(child.node_id));
        // A block parent's content box is the line an inline anchor's block
        // children span.
        let line = (!matches!(node.used_display(), Display::Inline | Display::Ruby | Display::RubyText))
            .then(|| (node.layout.content_rect.x, node.layout.content_rect.right()));
        let name_scope = crate::css::tree_scope::of(&child.style, crate::css::tree_scope::ANCHOR_NAME);
        let named = anchor_names(&child.style).map(|name| (name.to_owned(), name_scope));
        for (name, tree_scope) in named.chain(implicit.map(|name| (name, 0))) {
            table.anchors.push(AnchorBox {
                tree_scope,
                name, rect: {
                    // Placed and compensated by an inner containing block's
                    // pass: its rectangle before compensation (WPT
                    // `anchor-scroll-chained-002`).
                    let stitched = column_flow.and_then(|flow| {
                        let eligible = !absolute && child_gate.is_none() && scrollers.is_empty()
                            && child_undo == (0.0, 0.0) && child_sticky == (0.0, 0.0)
                            && transform.flat.is_none() && transform.open.is_none()
                            && !child.style.has_transform();
                        let projected = eligible.then(||
                            anchor_rect_in_flow(child, transform, &transform_ctx, line, Some(flow.columns))).flatten();
                        flow.complete.set(flow.complete.get() && projected.is_some());
                        if projected.is_some() && child.layout.box_fragments.len() > 1 {
                            flow.fragmented.set(true);
                        }
                        projected
                    });
                    let rect = stitched.unwrap_or_else(|| anchor_rect(child, transform, &transform_ctx, line));
                    Rect::new(rect.x + child_undo.0 + child_sticky.0, rect.y + child_undo.1 + child_sticky.1, rect.w, rect.h)
                }, order: index, sticky: child_sticky, sticky_dep: child_sticky_dep, layer: child_layer,
                absolute_gate: child_gate, node_id: child.node_id,
                scrollers: scroller_deps(scrollers), viewport: child_viewport, visible: child.style.text.visibility,
                scope: None, parent_transform: *transform, transform_ctx, line,
            });
        }
        let query = (child.style.box_.position == Position::Absolute && search.absolute)
            || (child.style.box_.position == Position::Fixed && search.fixed);
        let search_child = Search {
            absolute: search.absolute && !establishes_positioned_containing_block(child),
            fixed: search.fixed && !establishes_fixed_positioned_containing_block(child),
        };
        let (overflow_x, overflow_y) = child.used_overflow();
        let scroller = [overflow_x, overflow_y].iter()
            .any(|overflow| matches!(overflow, Overflow::Auto | Overflow::Scroll | Overflow::Hidden));
        // Descendants see this box's transform too (`transform-003`).
        let child_transform = child_xf(transform, child, &transform_ctx);
        if scroller {
            let (left, top) = (child.layout.scroll_left, child.layout.scroll_top);
            let origin = (child.layout.padding_rect.x, child.layout.padding_rect.y);
            scrollers.push(Scroller { dep: ScrollDep { scroller: child.node_id, left, top, clip: child.layout.padding_rect,
                shift: mapped_scroll(&child_transform, origin, left, top) },
                positioned_cb: establishes_positioned_containing_block(child),
                fixed_cb: establishes_fixed_positioned_containing_block(child) });
        }
        collect(engine, table, child, search_child, decided, order, scrollers, child_viewport,
            &child_transform, child_font_px, child_default.as_ref(),
            (child_sticky_ctx, child_undo, child_sticky, child_sticky_dep, child_layer), column_flow);
        if scroller { scrollers.pop(); }
        scrollers.truncate(scrollers.len() - chained_count);
        if let Some(name) = late_chain {
            table.late_chains.push((index, *order, name, scrollers.iter().map(|held| held.dep.scroller).collect()));
        }
        let scope = &child.style.rare().anchor_scope;
        if !scope.is_none() {
            let scope = scope.as_str();
            table.scopes.push((index, *order, scope.to_owned()));
            let all = scope == "all";
            for anchor in table.anchors[first_anchor..].iter_mut().filter(|anchor| anchor.scope.is_none()) {
                if anchor.name.starts_with("--") && (all || scope.split(", ").any(|name| name == anchor.name)) {
                    anchor.scope = Some((index, *order));
                }
            }
        }
        if query && uses_anchor_positioning(&child.style) {
            table.queries.insert(child.node_id, (index, *order));
            if child_layer != 0 { table.query_layers.insert(child.node_id, child_layer); }
        }
    }
}

impl AnchorTable {
    /// `chained_scrollers` for a box whose anchor follows it in tree order
    /// (WPT `anchor-scroll-chained-003`: the second anchored box precedes
    /// the first): once every anchor is collected, the anchors inside the
    /// box inherit that anchor's scrollers. Chains of chains settle in a few
    /// rounds.
    fn resolve_late_chains(&mut self) {
        let chains = std::mem::take(&mut self.late_chains);
        for _ in 0..4 {
            let mut changed = false;
            for (start, end, (name, scope), held) in &chains {
                let Some(anchor) = self.pick(name, *scope, |anchor|
                    !(*start..*end).contains(&anchor.order) && anchor.absolute_gate.is_none_or(|gate| gate < *start)) else { continue };
                let inherited: Vec<ScrollDep> = anchor.scrollers.iter().filter(|dep| !held.contains(&dep.scroller))
                    .map(|dep| ScrollDep { clip: UNCLIPPED, ..*dep }).collect();
                for inner in self.anchors.iter_mut().filter(|inner| (*start..*end).contains(&inner.order)) {
                    for dep in &inherited {
                        if !inner.scrollers.iter().any(|own| own.scroller == dep.scroller) {
                            inner.scrollers.push(*dep);
                            changed = true;
                        }
                    }
                }
            }
            if !changed { break; }
        }
    }

    fn refresh(&mut self, node: &WebCore) {
        self.refresh_shifted(node, (0.0, 0.0), false);
    }

    /// Anchors keep their rectangles before scroll compensation: a box
    /// anchored to a compensated box (or to an anchor inside one) inherits
    /// its scrollers and compensates once itself (WPT
    /// `anchor-scroll-chained-001…004`), so the compensation its anchor
    /// received is added back here.
    /// An anchor inside a box that `position-visibility` hid is not visible
    /// (WPT `position-visibility-anchors-visible-chained-*`).
    fn refresh_shifted(&mut self, node: &WebCore, offset: (f32, f32), hidden: bool) {
        let hidden = hidden || node.style.rare().position_visibility_hidden;
        let own = compensation_of(node);
        let offset = (offset.0 + own.0, offset.1 + own.1);
        if anchor_names(&node.style).next().is_some() {
            for anchor in self.anchors.iter_mut().filter(|anchor| anchor.node_id == node.node_id) {
                let rect = anchor_rect(node, &anchor.parent_transform, &anchor.transform_ctx, anchor.line);
                anchor.rect = Rect::new(rect.x + offset.0 + anchor.sticky.0, rect.y + offset.1 + anchor.sticky.1, rect.w, rect.h);
                anchor.visible = node.style.text.visibility && !hidden;
            }
        }
        for child in node.effective_children() { self.refresh_shifted(child, offset, hidden); }
    }

    /// The last acceptable anchor in tree order named `name` for `query`,
    /// whose reference was declared in tree scope `scope`.
    fn find(&self, name: &str, scope: u32, query: u32) -> Option<Rect> {
        let (dx, dy) = self.shift.get();
        self.find_box(name, scope, query).map(|anchor| Rect::new(anchor.rect.x + dx, anchor.rect.y + dy, anchor.rect.w, anchor.rect.h))
    }

    fn find_box(&self, name: &str, scope: u32, query: u32) -> Option<&AnchorBox> {
        let &(start, end) = self.queries.get(&query)?;
        // The top layer comes after the document, in its own order: an
        // anchor in a later top-layer element is not acceptable (§2.4 tree
        // order; WPT `anchor-position-top-layer-005/006`).
        let layer = self.query_layers.get(&query).copied().unwrap_or(0);
        self.pick(name, scope, |anchor| anchor.layer <= layer
            && !(start..end).contains(&anchor.order)
            && anchor.absolute_gate.is_none_or(|gate| gate < start)
            // A scoped name is visible only inside its scope, and a lookup
            // inside a scope sees only that scope's anchors of the name.
            && anchor.scope == self.scope_of(name, start))
    }

    /// The last anchor in tree order named `name` that `accept`s, in the
    /// reference's tree scope `scope` first, then outward through its
    /// shadow-including ancestors' scopes (css-scoping-1 §3.5; Chrome 155
    /// prefers the inner tree's anchor even when an outer one follows it).
    /// Without shadow trees every anchor and reference is in the document.
    fn pick(&self, name: &str, scope: u32, accept: impl Fn(&AnchorBox) -> bool) -> Option<&AnchorBox> {
        let in_scope = |tree: u32| self.anchors.iter().rev()
            .find(|anchor| anchor.name == name && anchor.tree_scope == tree && accept(anchor));
        if scope == 0 { return in_scope(0); }
        match self.inputs.try_scopes.as_deref() {
            Some(scopes) => crate::css::tree_scope::outward(scopes, scope, in_scope),
            None => in_scope(scope).or_else(|| in_scope(0)),
        }
    }

    /// The innermost `anchor-scope` range around pre-order `index` that
    /// scopes `name`.
    fn scope_of(&self, name: &str, index: usize) -> Option<(usize, usize)> {
        if !name.starts_with("--") { return None; }
        self.scopes.iter().filter(|(low, high, names)| (*low..*high).contains(&index)
            && (names == "all" || names.split(", ").any(|scoped| scoped == name)))
            .min_by_key(|(low, high, _)| high - low).map(|&(low, high, _)| (low, high))
    }

    /// The default anchor's name (§2.1): `position-anchor`'s, for `auto`
    /// (`normal` in WPT `position-anchor-normal-001`) the implicit anchor's,
    /// and for `match-parent` the parent's default anchor
    /// (`position-anchor-match-parent-*`).
    /// The rectangle a box that overflows its area is shifted back into
    /// (css-align-3 §5.1 auto safety as Chrome 156 applies it): its
    /// containing block, extended where overflow stays reachable by
    /// scrolling. In the initial containing block that is the root's
    /// block-end and inline-end side: without limit for an absolutely
    /// positioned box (its overflow grows the scrollable area), up to the
    /// document's extent for a fixed one (WPT `position-area-overflow-icb-001..004`).
    fn shift_bounds(&self, fixed: bool) -> Rect { self.shift_bounds_in(fixed, false) }

    /// `shift_bounds`, where `scrolled` extends a scroll container
    /// containing block too (used for areas with both insets set).
    fn shift_bounds_in(&self, fixed: bool, scrolled: bool) -> Rect {
        let cb = self.containing;
        if self.viewport_scroll.is_none() && !(scrolled && self.scroller_cb) { return cb; }
        let (doc_right, doc_bottom) = self.document_extent;
        let extend = |axis: Axis, low: f32, high: f32| {
            let extent = if axis == Axis::Horizontal { doc_right } else { doc_bottom };
            // A finite reach: an infinite one makes the rectangle's far edge
            // NaN (-inf + inf) when the reachable side is the low one (an
            // rtl root: WPT `position-area-overflow-icb-001/002`).
            let reach = if fixed && self.viewport_scroll.is_some() { (extent - high).max(0.0) } else { 1.0e9 };
            if start_is_min(axis, self.writing_mode, self.direction) { (low, high + reach) } else { (low - reach, high) }
        };
        let (x, right) = extend(Axis::Horizontal, cb.x, cb.right());
        let (y, bottom) = extend(Axis::Vertical, cb.y, cb.bottom());
        Rect::new(x, y, right - x, bottom - y)
    }

    /// With the tree scope of the `position-anchor` declaration naming it.
    fn default_anchor(&self, style: &ComputedStyle, query: u32) -> Option<ScopedName> {
        let value = style.position_anchor.trim();
        if value.starts_with("--") {
            return Some((value.to_owned(), crate::css::tree_scope::of(style, crate::css::tree_scope::POSITION_ANCHOR)));
        }
        if value.eq_ignore_ascii_case("match-parent") { return self.match_parent.get(&query).cloned().flatten(); }
        // `normal` reaches the implicit anchor only through `position-area`
        // (§3.3; WPT `position-anchor-normal-pseudo-element-implicit-002`).
        let implicit = value == "auto" || (value == "normal" && !style.rare().position_area.is_none());
        implicit.then(|| self.implicit.get(&query).map(|&origin| (implicit_name(origin), 0))).flatten()
    }
}

/// Physical axis of a property: horizontal for left/right/width.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis { Horizontal, Vertical }

/// Whether `axis`'s start edge (in `mode`/`direction`) is its physical minimum.
fn start_is_min(axis: Axis, mode: WritingMode, direction: Direction) -> bool {
    let horizontal_flow = mode == WritingMode::HorizontalTB;
    let inline = (axis == Axis::Horizontal) == horizontal_flow;
    if inline {
        direction != Direction::RTL
    } else {
        !matches!(mode, WritingMode::VerticalRL | WritingMode::SidewaysRL)
    }
}

/// Where a self-aligned absolutely positioned box sits in its inset-modified
/// containing block, on one physical axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InsetAlign { Low, Center, High }

/// css-position-3 §4.4 / css-align-3 §6: the self-alignment of an absolutely
/// positioned box whose insets on the `horizontal` (else vertical) axis are
/// both non-auto, with whether it is explicitly `safe`/`unsafe`. `None` for
/// `normal`, `auto` (which is `normal` for these boxes, whatever the parent's
/// `*-items`; Chrome 156 agrees), `stretch` and baselines: the box keeps the
/// usual inset equation. The axes and `start`/`end` are the containing
/// block's (the parent stands in for it), `self-*` the box's own.
pub(crate) fn inset_alignment(style: &ComputedStyle, horizontal: bool)
    -> Option<(InsetAlign, crate::css::box_alignment::AlignmentSafety, bool)> {
    use crate::css::box_alignment::{AlignmentKeyword as K, AlignmentProperty};
    let cb_mode = style.box_parent_writing_mode;
    let justify = horizontal == (cb_mode == WritingMode::HorizontalTB);
    let property = if justify { AlignmentProperty::JustifySelf } else { AlignmentProperty::AlignSelf };
    let value = crate::css::box_alignment::value_of(style, property);
    let axis = if horizontal { Axis::Horizontal } else { Axis::Vertical };
    let cb_start_low = start_is_min(axis, cb_mode, style.text.direction);
    let own_start_low = start_is_min(axis, style.text.writing_mode, style.text.direction);
    let edge = |start_low: bool, end: bool| if start_low != end { InsetAlign::Low } else { InsetAlign::High };
    let align = match value.keyword {
        K::Start | K::FlexStart => edge(cb_start_low, false),
        K::End | K::FlexEnd => edge(cb_start_low, true),
        K::SelfStart => edge(own_start_low, false),
        K::SelfEnd => edge(own_start_low, true),
        K::Left => if horizontal { InsetAlign::Low } else { edge(cb_start_low, false) },
        K::Right => if horizontal { InsetAlign::High } else { edge(cb_start_low, false) },
        K::Center => InsetAlign::Center,
        _ => return None,
    };
    Some((align, value.safety, !cb_start_low))
}

/// The start of a margin box of `size` aligned per [`inset_alignment`] in the
/// inset-modified containing block `low..high` of the containing block
/// `cb_low..cb_high`. css-position-3 §4.4: unless the alignment is explicitly
/// `unsafe`, a box that overflows is kept inside the containing block when it
/// fits there, else starts at the inset-modified block's start (`safe` always
/// does that). Chrome 156: a 200px `center` box in a 100px block starts at 0.
/// `start_high`: the containing block's start edge on this axis is `high`.
pub(crate) fn inset_aligned_start(align: InsetAlign, safety: crate::css::box_alignment::AlignmentSafety,
    start_high: bool, size: f32, (low, high): (f32, f32), (cb_low, cb_high): (f32, f32)) -> f32 {
    use crate::css::box_alignment::AlignmentSafety;
    let free = high - low - size;
    let start = match align { InsetAlign::Low => low, InsetAlign::High => high - size, InsetAlign::Center => low + free / 2.0 };
    if free >= 0.0 || safety == AlignmentSafety::Unsafe { return start; }
    let at_start = if start_high { high - size } else { low };
    if safety == AlignmentSafety::Safe { return at_start; }
    if size <= cb_high - cb_low { start.clamp(cb_low, cb_high - size) } else { at_start }
}

/// Treat `auto` margins on one axis (0 horizontal, 1 vertical) as 0: an axis
/// aligned in a `position-area` or over its anchor ignores them (WPT
/// `auto-margins-position-area`; Chrome 156).
fn zero_auto_margins(style: &mut ComputedStyle, index: usize) {
    let spacing: &mut crate::types::computed_style::SpacingStyle = &mut style.spacing;
    let pair = if index == 0 { [&mut spacing.margin_left, &mut spacing.margin_right] }
        else { [&mut spacing.margin_top, &mut spacing.margin_bottom] };
    for margin in pair { if margin.is_auto() { *margin = CssLength::Zero; } }
}

/// Resolve one query for the property at `slot` (index into `anchored_lengths`),
/// whose value was declared in tree scope `scope`.
fn resolve(table: &AnchorTable, cb: Rect, style: &ComputedStyle, node_id: u32, slot: usize, scope: u32,
    query: &AnchorQuery<'_>) -> Option<f32> {
    let default;
    let (name, scope) = match query {
        AnchorQuery::Side(Some(name), _) | AnchorQuery::Size(Some(name), _) => (*name, scope),
        _ => { default = table.default_anchor(style, node_id)?; (default.0.as_str(), default.1) }
    };
    let rect = table.find(name, scope, node_id)?;
    match *query {
        AnchorQuery::Side(_, side) => {
            // Only insets accept anchor(); slots 0–3 are top/right/bottom/left.
            if slot > 3 { return None; }
            let axis = if slot % 2 == 0 { Axis::Vertical } else { Axis::Horizontal };
            let (min, size, extent) = match axis {
                Axis::Horizontal => (rect.x - cb.x, rect.w, cb.w),
                Axis::Vertical => (rect.y - cb.y, rect.h, cb.h),
            };
            // Whether the inset property itself is on the minimum edge.
            let property_min = slot == 0 || slot == 3;
            let cb_start_min = start_is_min(axis, table.writing_mode, table.direction);
            let self_start_min = start_is_min(axis, style.text.writing_mode, style.text.direction);
            let at_min = |use_min: bool| if use_min { min } else { min + size };
            let position = match side {
                AnchorSide::Top | AnchorSide::Bottom if axis == Axis::Horizontal => return None,
                AnchorSide::Left | AnchorSide::Right if axis == Axis::Vertical => return None,
                AnchorSide::Top | AnchorSide::Left => min,
                AnchorSide::Bottom | AnchorSide::Right => min + size,
                AnchorSide::Inside => at_min(property_min),
                AnchorSide::Outside => at_min(!property_min),
                AnchorSide::Start => at_min(cb_start_min),
                AnchorSide::End => at_min(!cb_start_min),
                AnchorSide::SelfStart => at_min(self_start_min),
                AnchorSide::SelfEnd => at_min(!self_start_min),
                AnchorSide::Percent(percent) => {
                    let fraction = percent / 100.0;
                    if cb_start_min { min + size * fraction } else { min + size * (1.0 - fraction) }
                }
            };
            Some(if property_min { position } else { extent - position })
        }
        AnchorQuery::Size(_, size) => {
            // Insets and sizes on the left/right/width axis measure width by default.
            let horizontal_property = matches!(slot, 1 | 3 | 4 | 6 | 8 | 11 | 13);
            let horizontal_inline = style.text.writing_mode == WritingMode::HorizontalTB;
            let width = match size {
                None => horizontal_property,
                Some(AnchorSize::Width) => true,
                Some(AnchorSize::Height) => false,
                Some(AnchorSize::Inline | AnchorSize::SelfInline) => horizontal_inline,
                Some(AnchorSize::Block | AnchorSize::SelfBlock) => !horizontal_inline,
            };
            Some(if width { rect.w } else { rect.h })
        }
    }
}

thread_local! {
    /// The scroll compensation each re-placed box last received, undone
    /// when its anchors' rectangles are refreshed.
    /// Keyed by node, with the border box the shift produced: an entry
    /// counts only while the box still sits there (it was not laid out
    /// again since, and it is not a reused id of another document).
    static COMPENSATED: std::cell::RefCell<HashMap<u32, ((f32, f32), Rect)>> = std::cell::RefCell::new(HashMap::new());
}

/// The scroll compensation `node` currently carries (see `COMPENSATED`).
fn compensation_of(node: &WebCore) -> (f32, f32) {
    COMPENSATED.with(|map| map.borrow().get(&node.node_id)
        .filter(|(_, rect)| *rect == node.layout.border_rect).map(|(offset, _)| *offset))
        .unwrap_or((0.0, 0.0))
}

thread_local! {
    static SCOPE: std::cell::RefCell<Option<AnchorTable>> = const { std::cell::RefCell::new(None) };
    /// Scroll offsets the current layout compensated for, per query box.
    static SCROLL_DEPS: std::cell::RefCell<Option<Vec<(u32, ScrollDep)>>> = const { std::cell::RefCell::new(None) };
}

/// Start recording scroll compensation for a document layout; returns the
/// enclosing layout's recording, for `end_scroll_deps`.
pub(crate) fn begin_scroll_deps() -> Option<Vec<(u32, ScrollDep)>> {
    SCROLL_DEPS.with(|deps| deps.borrow_mut().replace(Vec::new()))
}

/// Finish a layout's recording. Queries this layout did not re-place keep
/// their previous entries, since their containing blocks were not laid out.
pub(crate) fn end_scroll_deps(outer: Option<Vec<(u32, ScrollDep)>>, previous: Vec<(u32, ScrollDep)>)
    -> Vec<(u32, ScrollDep)> {
    let mut recorded = SCROLL_DEPS.with(|deps| std::mem::replace(&mut *deps.borrow_mut(), outer))
        .unwrap_or_default();
    if !crate::css::anchor::any_live() { return Vec::new(); }
    let placed: std::collections::HashSet<u32> = recorded.iter().map(|(query, _)| *query).collect();
    recorded.extend(previous.into_iter().filter(|(query, _)| !placed.contains(query)));
    recorded
}

/// Query boxes whose recorded scroll offsets no longer match the document.
pub(crate) fn stale_scroll_queries(doc: &crate::types::Document, deps: &[(u32, ScrollDep)]) -> Vec<u32> {
    fn scrolls(node: &WebCore, wanted: &std::collections::HashSet<u32>, out: &mut HashMap<u32, (f32, f32)>) {
        if wanted.contains(&node.node_id) { out.insert(node.node_id, (node.layout.scroll_left, node.layout.scroll_top)); }
        for child in node.effective_children() { scrolls(child, wanted, out); }
    }
    let wanted = deps.iter().map(|(_, dep)| dep.scroller).collect();
    let mut current = HashMap::new();
    scrolls(&doc.root, &wanted, &mut current);
    current.insert(VIEWPORT, (doc.scroll_x, doc.scroll_y));
    let mut stale: Vec<u32> = deps.iter().filter(|(_, dep)| current.get(&dep.scroller)
        .is_some_and(|&(left, top)| (left - dep.left).abs() > 0.01 || (top - dep.top).abs() > 0.01))
        .map(|(query, _)| *query).collect();
    stale.dedup();
    stale
}

/// The anchor whose scroll the box follows: its default anchor, else the
/// first anchor its insets name (as Chrome 155 does).
fn compensating_anchor(table: &AnchorTable, style: &ComputedStyle, query: u32) -> Option<ScopedName> {
    if let Some(default) = table.default_anchor(style, query) { return Some(default); }
    let mut first = None;
    for length in [&style.box_.top, &style.box_.right, &style.box_.bottom, &style.box_.left] {
        let CssLength::Anchor(anchor) = length else { continue; };
        let scope = anchor.tree_scope();
        crate::css::anchor::substitute(anchor.source(), &mut |query| {
            let (AnchorQuery::Side(name, _) | AnchorQuery::Size(name, _)) = query;
            if first.is_none() { first = name.map(|name| (name.to_owned(), scope)); }
            Some(0.0)
        });
        if first.is_some() { break; }
    }
    first
}

/// Translate a placed box by the scroll offsets of the scroll containers
/// between its compensating anchor and its containing block (§2.5), in the
/// axes positioned against the anchor. The offsets are recorded so a later
/// scroll re-places the box.
///
/// Answers whether that anchor is visible: not `visibility: hidden` and not
/// clipped away by those scroll containers (the `anchors-visible` test).
fn compensate_scroll(table: &AnchorTable, node: &mut WebCore, style: &ComputedStyle) -> bool {
    COMPENSATED.with(|map| map.borrow_mut().remove(&node.node_id));
    let Some((name, scope)) = compensating_anchor(table, style, node.node_id) else { return true; };
    let Some(anchor) = table.find_box(&name, scope, node.node_id) else { return true; };
    let visible = anchor.visible && anchor_unclipped(table, anchor, style.box_.position == Position::Fixed);
    let Some((deps, dx, dy)) = compensation(table, anchor, style) else { return visible; };
    if dx != 0.0 || dy != 0.0 {
        // Placed against the scrolled anchor already (`AnchorTable::shift`).
        COMPENSATED.with(|map| map.borrow_mut().insert(node.node_id, ((-dx, -dy), node.layout.border_rect)));
    }
    let query = node.node_id;
    SCROLL_DEPS.with(|recorded| if let Some(recorded) = recorded.borrow_mut().as_mut() {
        recorded.extend(deps.into_iter().map(|dep| (query, dep)));
    });
    visible
}

/// The scroll containers a box with `style` follows through `anchor` and
/// the translation they give it (§2.5), in the axes positioned against the
/// anchor: `anchor()` insets, a `position-area`, or `anchor-center` (WPT
/// `anchor-center-scroll-*`). The viewport's scroll counts when exactly
/// one of the box and its anchor is fixed to the viewport: a fixed box
/// follows a scrolled anchor up, an absolutely positioned one follows a
/// fixed anchor down (WPT `anchor-abspos-to-fixedpos-002`).
fn compensation(table: &AnchorTable, anchor: &AnchorBox, style: &ComputedStyle) -> Option<(Vec<ScrollDep>, f32, f32)> {
    let (x, y) = compensated_axes(style);
    if !x && !y { return None; }
    let mut deps = anchor.scrollers.clone();
    if let Some((left, top)) = table.viewport_scroll {
        if anchor.viewport && style.box_.position == Position::Fixed {
            deps.push(ScrollDep { scroller: VIEWPORT, left, top, clip: table.containing, shift: (left, top) });
        } else if !anchor.viewport && style.box_.position == Position::Absolute {
            deps.push(ScrollDep { scroller: VIEWPORT, left, top, clip: table.containing, shift: (-left, -top) });
        }
    }
    if deps.is_empty() { return None; }
    let (dx, dy) = deps.iter().fold((0.0, 0.0), |(dx, dy), dep| (dx + dep.shift.0, dy + dep.shift.1));
    Some((deps, if x { -dx } else { 0.0 }, if y { -dy } else { 0.0 }))
}

/// The physical axes (x, y) in which a box with `style` follows its
/// anchor's scroll: those positioned against the anchor (`anchor()` insets,
/// a `position-area`, `anchor-center`). Scrolling an element into view
/// scrolls the viewport only in these axes for a fixed box (WPT
/// `scroll-to-anchored-fixed-000…006`).
pub(crate) fn compensated_axes(style: &ComputedStyle) -> (bool, bool) {
    use crate::css::box_alignment::{is_anchor_center, AlignmentProperty};
    let area = !style.rare().position_area.is_none();
    let anchored = |a: &CssLength, b: &CssLength| area
        || matches!(a, CssLength::Anchor(_)) || matches!(b, CssLength::Anchor(_));
    let inline_horizontal = style.text.writing_mode == WritingMode::HorizontalTB;
    let (horizontal, vertical) = if inline_horizontal { (AlignmentProperty::JustifySelf, AlignmentProperty::AlignSelf) }
        else { (AlignmentProperty::AlignSelf, AlignmentProperty::JustifySelf) };
    (anchored(&style.box_.left, &style.box_.right) || is_anchor_center(style, horizontal),
        anchored(&style.box_.top, &style.box_.bottom) || is_anchor_center(style, vertical))
}

/// The translation `compensate_scroll` will give a box with `style`.
fn scroll_shift(table: &AnchorTable, node_id: u32, style: &ComputedStyle) -> (f32, f32) {
    let Some((name, scope)) = compensating_anchor(table, style, node_id) else { return (0.0, 0.0) };
    let Some(anchor) = table.find_box(&name, scope, node_id) else { return (0.0, 0.0) };
    compensation(table, anchor, style).map_or((0.0, 0.0), |(_, dx, dy)| (dx, dy))
}

/// Whether some of `anchor` shows through every scroll container between
/// it and the containing block.
fn anchor_unclipped(table: &AnchorTable, anchor: &AnchorBox, fixed: bool) -> bool {
    let overlaps = |a: Rect, b: Rect| a.x < b.right() && a.right() > b.x && a.y < b.bottom() && a.bottom() > b.y;
    // Inherited (chained) scrollers moved the box holding the anchor: they
    // apply to the anchor first, whatever their place in the list, and
    // shift no clip (WPT `anchor-scroll-chained-002`: the chained box's
    // anchor is 200px further down before its own compensation).
    let chained = |dep: &&ScrollDep| dep.clip == UNCLIPPED;
    let (cx, cy) = anchor.scrollers.iter().filter(chained).fold((0.0, 0.0), |(x, y), dep| (x + dep.shift.0, y + dep.shift.1));
    let rect = Rect::new(anchor.rect.x - cx, anchor.rect.y - cy, anchor.rect.w, anchor.rect.h);
    // Where the anchor shows: moved by every scroller, inner ones included
    // (the rectangle is in the containing block's space, so by the mapped
    // offsets). Each scroller's clip moves with the scrollers outside it.
    let (total_x, total_y) = anchor.scrollers.iter().filter(|dep| !chained(dep))
        .fold((0.0, 0.0), |(x, y), dep| (x + dep.shift.0, y + dep.shift.1));
    let shown = Rect::new(rect.x - total_x, rect.y - total_y, rect.w, rect.h);
    let (mut left, mut top) = (0.0, 0.0);
    for dep in anchor.scrollers.iter().filter(|dep| !chained(dep)) {
        let clip = Rect::new(dep.clip.x - left, dep.clip.y - top, dep.clip.w, dep.clip.h);
        left += dep.left;
        top += dep.top;
        if !overlaps(shown, clip) { return false; }
    }
    // The viewport is not an intervening clip: a fixed box stays visible
    // while its anchor is scrolled off screen (WPT
    // `position-visibility-anchors-visible-both-position-fixed`,
    // `scroll-to-anchored-fixed-003…006`, Chrome 156).
    let _ = (table, fixed);
    true
}

/// How a `position-area` box aligns in one axis of its area.
#[derive(Clone, Copy, Debug, PartialEq)]
enum AreaAlign { Low, High, Center, AnchorCenter, Stretch }

/// One physical axis of a resolved `position-area`.
#[derive(Clone, Copy, Debug)]
struct AreaSpan { low: f32, high: f32, anchor_low: f32, anchor_high: f32, align: AreaAlign, cb_low: f32, cb_high: f32,
    /// Shift a box that fits `low..high` back into that range rather than
    /// the containing block (`anchor-center` without an area).
    fit_inside: bool,
    /// The containing block's start edge on this axis is `cb_high` (rtl,
    /// vertical-rl): a box too large for it starts there.
    start_high: bool }

impl AreaSpan {
    /// Where a box of `size` starts in this axis (css-position-3 §4.4 and
    /// css-anchor-position-1 §3.1.3 as Chrome 155 applies them): aligned in
    /// the area, then shifted back inside the containing block, but never so
    /// far that it stops covering the area's far edge (the anchor's, for
    /// `anchor-center`).
    fn start(self, size: f32, align: AreaAlign) -> f32 {
        if self.fit_inside && size <= self.high - self.low + 0.01 {
            return AreaSpan { cb_low: self.low, cb_high: self.high, fit_inside: false, ..self }.start(size, align);
        }
        let room = self.high - self.low;
        let (low, high) = if align == AreaAlign::AnchorCenter { (self.anchor_low, self.anchor_high) }
            else { (self.low, self.high) };
        let aligned = match align {
            AreaAlign::Low | AreaAlign::Stretch => self.low,
            AreaAlign::High => self.high - size,
            AreaAlign::Center => self.low + (room - size) / 2.0,
            AreaAlign::AnchorCenter => (self.anchor_low + self.anchor_high - size) / 2.0,
        };
        // css-align-3 §4.4: too large for the containing block, the box
        // aligns to its start edge (WPT `anchor-center-overflow-003`: the
        // rtl and vertical-rl blocks keep the overflow on their end side).
        if size > self.cb_high - self.cb_low { return if self.start_high { self.cb_high - size } else { self.cb_low }; }
        if aligned + size > self.cb_high {
            let inside = self.cb_high - size;
            aligned.min(inside.max(high - size))
        } else if aligned < self.cb_low {
            aligned.max(self.cb_low.min(low))
        } else {
            aligned
        }
    }
}

/// Track ranges [first, last] of the 3×3 grid, low to high, per physical
/// axis ([x, y]), selected by a `position-area` value.
type AreaTracks = [(u8, u8); 2];

fn area_tracks(table: &AnchorTable, style: &ComputedStyle,
    keywords: &[crate::css::anchor::AreaKeyword]) -> AreaTracks {
    crate::css::anchor::physical_area_tracks(keywords, (style.text.writing_mode, style.text.direction),
        (table.writing_mode, table.direction))
}

/// The area a `position-area` box is placed in (§3.1): tracks of the grid
/// formed by the default anchor's edges inside the containing block.
fn area_spans(table: &AnchorTable, style: &ComputedStyle, node_id: u32, tracks: AreaTracks) -> Option<[AreaSpan; 2]> {
    let (name, scope) = table.default_anchor(style, node_id)?;
    let anchor = table.find(&name, scope, node_id)?;
    let cb = table.containing;
    let bounds = table.shift_bounds(style.box_.position == Position::Fixed);
    let span = |axis: Axis, (first_track, last_track): (u8, u8)| {
        let (cb_low, cb_high, anchor_low, anchor_high, bound_low, bound_high) = match axis {
            Axis::Horizontal => (cb.x, cb.right(), anchor.x, anchor.right(), bounds.x, bounds.right()),
            Axis::Vertical => (cb.y, cb.bottom(), anchor.y, anchor.bottom(), bounds.y, bounds.bottom()),
        };
        // Lines are not clamped to the containing block. An inverted span (an
        // anchor past the containing block's edge) is empty at its start line,
        // as a negative inset-modified containing block is (css-position-3 §4.1).
        let lines = [cb_low, anchor_low, anchor_high, cb_high];
        // Default alignment points toward the anchor (§3.1.3).
        let align = match (first_track, last_track) {
            (1, 1) => AreaAlign::Center,
            (0, 2) => AreaAlign::AnchorCenter,
            (0, _) => AreaAlign::High,
            _ => AreaAlign::Low,
        };
        let (a, b) = (lines[first_track as usize], lines[last_track as usize + 1]);
        AreaSpan { low: a, high: a.max(b), anchor_low, anchor_high, align, cb_low: bound_low, cb_high: bound_high, fit_inside: false,
            start_high: !start_is_min(axis, table.writing_mode, table.direction) }
    };
    Some([span(Axis::Horizontal, tracks[0]), span(Axis::Vertical, tracks[1])])
}

/// The self-alignment that overrides the area's default, in physical terms.
fn explicit_align(value: AlignSelf, axis: Axis, table: &AnchorTable) -> Option<AreaAlign> {
    let start_min = start_is_min(axis, table.writing_mode, table.direction);
    Some(match value {
        AlignSelf::FlexStart => if start_min { AreaAlign::Low } else { AreaAlign::High },
        AlignSelf::FlexEnd => if start_min { AreaAlign::High } else { AreaAlign::Low },
        AlignSelf::Center => AreaAlign::Center,
        AlignSelf::Stretch => AreaAlign::Stretch,
        AlignSelf::Auto | AlignSelf::Baseline | AlignSelf::LastBaseline => return None,
    })
}

/// Each tree scope's `@position-try` rules (css-scoping-1 §3.5), in
/// [`AnchorInputs`].
pub(crate) type TryScopes = crate::css::tree_scope::TreeScopes<Vec<crate::css::anchor::PositionTryRule>>;

/// One way to place a box: its style before anchor resolution and the
/// `position-area` tracks it selects, if any.
#[derive(Clone)]
struct Candidate {
    style: ComputedStyle,
    tracks: Option<AreaTracks>,
}

/// The size of a candidate's inset-modified containing block (§5.2
/// `position-try-order`): its `position-area` or the containing block,
/// less its insets with anchor functions resolved (`auto` insets are 0).
fn imcb_size(engine: &LayoutEngine, table: &AnchorTable, candidate: &Candidate, node_id: u32,
    fonts: (f32, f32)) -> (f32, f32) {
    let style = &candidate.style;
    let cb = candidate.tracks.and_then(|tracks| area_spans(table, style, node_id, tracks))
        .map_or(table.containing, |[x, y]| Rect::new(x.low, y.low, x.high - x.low, y.high - y.low));
    let font_px = style.font_size_px(fonts.0, fonts.1);
    let inset = |slot: usize, length: &CssLength, basis: f32| -> f32 {
        let resolved = match length {
            CssLength::Anchor(anchor) => crate::css::anchor::substitute(anchor.source(),
                    &mut |query| resolve(table, cb, style, node_id, slot, anchor.tree_scope(), query))
                .and_then(|text| crate::css::anchor::parse_resolved(&text)).unwrap_or(CssLength::Auto),
            other => other.clone(),
        };
        if resolved.is_auto() { 0.0 } else { engine.res_len_for_style(style, &resolved, font_px, basis, fonts.1) }
    };
    let width = cb.w - inset(3, &style.box_.left, cb.w) - inset(1, &style.box_.right, cb.w);
    let height = cb.h - inset(0, &style.box_.top, cb.h) - inset(2, &style.box_.bottom, cb.h);
    (width.max(0.0), height.max(0.0))
}

impl Candidate {
    fn new(table: &AnchorTable, style: ComputedStyle) -> Self {
        let tracks = crate::css::anchor::parse_position_area(style.rare().position_area.as_str())
            .map(|keywords| area_tracks(table, &style, &keywords));
        Self { style, tracks }
    }
}

/// Rewrite the side keywords inside a value's anchor functions.
fn rewrite_sides(length: &mut CssLength, map: &dyn Fn(&str) -> Option<String>) {
    let CssLength::Anchor(anchor) = length else { return; };
    let source = anchor.source();
    let mut out = String::with_capacity(source.len());
    let mut word = String::new();
    // Only the anchor function's own argument (its side or size) maps; a
    // fallback or the surrounding `calc()` is an ordinary length.
    // Each open parenthesis: whether it is an anchor function still in its
    // first argument.
    let mut frames: Vec<bool> = Vec::new();
    let mut last_word = String::new();
    let flush = |word: &mut String, out: &mut String, frames: &[bool], last_word: &mut String| {
        if !word.is_empty() {
            let lower = word.to_ascii_lowercase();
            let mapped = frames.last().copied().unwrap_or(false).then(|| map(&lower)).flatten();
            out.push_str(&mapped.unwrap_or_else(|| word.clone()));
            *last_word = lower;
            word.clear();
        } else {
            last_word.clear();
        }
    };
    for ch in source.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '%' || ch == '.' { word.push(ch); continue; }
        flush(&mut word, &mut out, &frames, &mut last_word);
        match ch {
            '(' => frames.push(matches!(last_word.as_str(), "anchor" | "anchor-size")),
            ')' => { frames.pop(); }
            ',' => if let Some(first) = frames.last_mut() { *first = false; },
            _ => {}
        }
        if !ch.is_whitespace() { last_word.clear(); }
        out.push(ch);
    }
    flush(&mut word, &mut out, &frames, &mut last_word);
    if let Some(rewritten) = crate::css::anchor::parse(&out, if anchor.auto() {
        crate::css::anchor::AnchorContext::Inset
    } else {
        crate::css::anchor::AnchorContext::Margin
    }) {
        *length = rewritten;
    }
}

fn mirror(tracks: (u8, u8)) -> (u8, u8) { (2 - tracks.1, 2 - tracks.0) }

/// §5.1.1: a flip mirrors the self-alignment keyword of the flipped axis
/// (`start`↔`end`, `self-start`↔`self-end`, `flex-start`↔`flex-end`,
/// `left`↔`right`), written through the specified value so getComputedStyle
/// reads the flipped keyword too.
fn flip_self(style: &mut ComputedStyle, property: crate::css::box_alignment::AlignmentProperty) {
    use crate::css::box_alignment::{self, AlignmentKeyword::*};
    let value = box_alignment::value_of(style, property);
    let keyword = match value.keyword {
        Start => End, End => Start, SelfStart => SelfEnd, SelfEnd => SelfStart,
        FlexStart => FlexEnd, FlexEnd => FlexStart, Left => Right, Right => Left,
        _ => return,
    };
    box_alignment::apply_value(style, property, crate::css::box_alignment::AlignmentValue { keyword, ..value });
}

/// Mirror one physical axis (§5.1.1 flip-block/flip-inline/flip-x/flip-y).
fn flip_axis(candidate: &mut Candidate, axis: Axis, inline_horizontal: bool) {
    let style = &mut candidate.style;
    let swap_word = |a: &'static str, b: &'static str| move |word: &str| -> Option<String> {
        match word {
            w if w == a => Some(b.into()),
            w if w == b => Some(a.into()),
            "start" => Some("end".into()), "end" => Some("start".into()),
            "self-start" => Some("self-end".into()), "self-end" => Some("self-start".into()),
            w => w.strip_suffix('%').and_then(|n| n.parse::<f32>().ok()).map(|p| format!("{}%", 100.0 - p)),
        }
    };
    if axis == Axis::Horizontal {
        { let box_ = &mut *style.box_; std::mem::swap(&mut box_.left, &mut box_.right); }
        { let spacing = &mut *style.spacing; std::mem::swap(&mut spacing.margin_left, &mut spacing.margin_right); }
        let map = swap_word("left", "right");
        rewrite_sides(&mut style.box_.left, &map);
        rewrite_sides(&mut style.box_.right, &map);
    } else {
        { let box_ = &mut *style.box_; std::mem::swap(&mut box_.top, &mut box_.bottom); }
        { let spacing = &mut *style.spacing; std::mem::swap(&mut spacing.margin_top, &mut spacing.margin_bottom); }
        let map = swap_word("top", "bottom");
        rewrite_sides(&mut style.box_.top, &map);
        rewrite_sides(&mut style.box_.bottom, &map);
    }
    use crate::css::box_alignment::AlignmentProperty::{AlignSelf as Block, JustifySelf as Inline};
    flip_self(style, if (axis == Axis::Horizontal) == inline_horizontal { Inline } else { Block });
    if let Some(tracks) = candidate.tracks.as_mut() {
        let index = if axis == Axis::Horizontal { 0 } else { 1 };
        tracks[index] = mirror(tracks[index]);
    }
}

/// Transpose the axes (§5.1.1 flip-start).
fn flip_start(candidate: &mut Candidate) {
    let style = &mut candidate.style;
    let box_ = &mut *style.box_;
    std::mem::swap(&mut box_.top, &mut box_.left);
    std::mem::swap(&mut box_.bottom, &mut box_.right);
    std::mem::swap(&mut box_.width, &mut box_.height);
    std::mem::swap(&mut box_.min_width, &mut box_.min_height);
    std::mem::swap(&mut box_.max_width, &mut box_.max_height);
    let spacing = &mut *style.spacing;
    std::mem::swap(&mut spacing.margin_top, &mut spacing.margin_left);
    std::mem::swap(&mut spacing.margin_bottom, &mut spacing.margin_right);
    // align-self and justify-self trade values, specified keywords included.
    crate::css::box_alignment::transpose_axes_of(style, false, false, true);
    let map = |word: &str| -> Option<String> {
        Some(match word {
            "top" => "left", "left" => "top", "bottom" => "right", "right" => "bottom",
            "width" => "height", "height" => "width", "block" => "inline", "inline" => "block",
            "self-block" => "self-inline", "self-inline" => "self-block",
            _ => return None,
        }.into())
    };
    for length in anchored_lengths(style) { rewrite_sides(length, &map); }
    if let Some(tracks) = candidate.tracks.as_mut() { tracks.swap(0, 1); }
}

fn apply_tactic(candidate: &mut Candidate, tactic: crate::css::anchor::TryTactic, table: &AnchorTable) {
    use crate::css::anchor::TryTactic;
    let horizontal = table.writing_mode == WritingMode::HorizontalTB;
    let inline_horizontal = candidate.style.text.writing_mode == WritingMode::HorizontalTB;
    let (block, inline) = if horizontal { (Axis::Vertical, Axis::Horizontal) } else { (Axis::Horizontal, Axis::Vertical) };
    match tactic {
        TryTactic::FlipBlock => flip_axis(candidate, block, inline_horizontal),
        TryTactic::FlipInline => flip_axis(candidate, inline, inline_horizontal),
        TryTactic::FlipX => flip_axis(candidate, Axis::Horizontal, inline_horizontal),
        TryTactic::FlipY => flip_axis(candidate, Axis::Vertical, inline_horizontal),
        TryTactic::FlipStart => flip_start(candidate),
    }
}

/// The candidate for one `position-try-fallbacks` option, or `None` when it
/// names an `@position-try` rule that does not exist.
fn try_candidate(table: &AnchorTable, base: &ComputedStyle, option: &crate::css::anchor::TryOption) -> Option<Candidate> {
    use crate::css::anchor::TryOption;
    let mut style = base.clone();
    match option {
        TryOption::Area(keywords) => {
            let tracks = area_tracks(table, &style, keywords);
            style.rare_mut().position_area = crate::types::AnchorText::new(
                crate::css::anchor::serialize_position_area(keywords));
            Some(Candidate { style, tracks: Some(tracks) })
        }
        TryOption::Rule(name, tactics) => {
            if let Some(name) = name {
                // The name resolves in the tree of the `position-try-fallbacks`
                // declaration, then outward (css-scoping-1 §3.5; WPT
                // `position-try-tree-scoped-pseudo`); the rule's own anchor
                // references name the rule's tree.
                let reference = base.rare().position_try_fallbacks.tree_scope();
                let (rule_scope, declarations) = table.inputs.try_scopes.as_deref()?
                    .resolve(reference, |rules| rules.iter().rev().find(|rule| &rule.name == name)
                        .map(|rule| rule.declarations.clone()))?;
                if rule_scope != 0 { crate::css::tree_scope::settle_owned(&mut style, 0); }
                for (property, value) in &declarations { crate::css::apply_property(&mut style, property, value); }
                // css-anchor-position-1 §5.1: the position-try origin sits
                // below author `!important`, so the base style's important
                // longhands (recorded by the cascade for elements with
                // `position-try-fallbacks`) keep their values.
                for &id in &base.rare().important_properties {
                    let name = crate::css::property_defs::get(id).name;
                    if crate::css::property_defs::get(id).longhands.is_empty()
                        && declarations.iter().any(|(property, _)| crate::css::properties::includes_longhand(
                            crate::css::properties::resolve(property), id) || crate::css::properties::resolve(property) == id)
                    {
                        crate::css::inherit::copy_property_from_parent(&mut style, base, name);
                    }
                }
                crate::css::apply::finalize_logical(&mut style);
                if rule_scope != 0 { crate::css::tree_scope::settle_owned(&mut style, rule_scope); }
            }
            let mut candidate = Candidate::new(table, style);
            for &tactic in tactics { apply_tactic(&mut candidate, tactic, table); }
            Some(candidate)
        }
    }
}

/// `place`s `node` with one candidate; answers whether its margin box fits in
/// its inset-modified containing block (§5.2). `contained` reports whether
/// the box stays inside it (`no-overflow`) and `anchors_valid` whether every
/// anchor function and the default anchor found an acceptable anchor
/// (`anchors-valid`).
#[allow(clippy::too_many_arguments)]
fn attempt(engine: &LayoutEngine, table: &AnchorTable, node: &mut WebCore, candidate: &Candidate,
    fonts: (f32, f32), place: &mut dyn FnMut(&mut WebCore, Rect), contained: &mut bool,
    anchors_valid: &mut bool) -> bool {
    let node_id = node.node_id;
    let source = &candidate.style;
    table.shift.set(scroll_shift(table, node_id, source));
    if table.track_choice.get() { *table.chosen.borrow_mut() = Some(source.clone()); }
    let mut style = source.clone();
    let area = candidate.tracks.and_then(|tracks| area_spans(table, source, node_id, tracks));
    // A `position-area` needs the default anchor; a named one that is not
    // found makes the box's anchors invalid.
    let default_name = table.default_anchor(source, node_id);
    let default_found = default_name.as_ref().is_some_and(|(name, scope)| table.find(name, *scope, node_id).is_some());
    if !default_found && (candidate.tracks.is_some() || source.position_anchor.trim().starts_with("--")) {
        *anchors_valid = false;
    }
    // A position area is the box's containing block, anchor() included.
    let cb = area.map_or(table.containing, |[x, y]| Rect::new(x.low, y.low, x.high - x.low, y.high - y.low));
    for (slot, length) in anchored_lengths(&mut style).into_iter().enumerate() {
        let CssLength::Anchor(anchor) = length else { continue; };
        let scope = anchor.tree_scope();
        let value = crate::css::anchor::substitute(anchor.source(), &mut |query| {
            let resolved = resolve(table, cb, source, node_id, slot, scope, query);
            if resolved.is_none() { *anchors_valid = false; }
            resolved
        }).and_then(|text| crate::css::anchor::parse_resolved(&text));
        // An unresolvable function makes the declaration invalid at computed
        // value time: the property takes its initial value (§3.2, §4.1).
        let initial = match slot { 8 | 9 => CssLength::None, 10.. => CssLength::Zero, _ => CssLength::Auto };
        *length = value.unwrap_or(initial);
    }
    // Axes whose insets are both auto align in the area; their auto insets
    // become 0, so the start inset places the box and alignment shifts it.
    let mut aligns = [None, None];
    // `anchor-center` centers over the default anchor (§4.4); without one it
    // is `center`.
    let anchor = table.default_anchor(source, node_id).and_then(|(name, scope)| table.find(&name, scope, node_id));
    let inline_horizontal = style.text.writing_mode == WritingMode::HorizontalTB;
    let anchor_center = |style: &ComputedStyle, axis: Axis| anchor.is_some() && crate::css::box_alignment::is_anchor_center(style,
        if (axis == Axis::Horizontal) == inline_horizontal { crate::css::box_alignment::AlignmentProperty::JustifySelf }
        else { crate::css::box_alignment::AlignmentProperty::AlignSelf });
    let mut centered = [false, false];
    // Area axes with insets, aligned in the inset-modified area below.
    let mut inset_aligned: [Option<(AreaAlign, bool)>; 2] = [None, None];
    if let Some(spans) = area {
        for (index, axis) in [Axis::Horizontal, Axis::Vertical].into_iter().enumerate() {
            let (low, high) = if index == 0 { (&style.box_.left, &style.box_.right) } else { (&style.box_.top, &style.box_.bottom) };
            if !(low.is_auto() && high.is_auto()) {
                // §3.1.3: with an inset set, `normal` (and `anchor-center`)
                // align in the inset-modified area: an auto inset is 0 and
                // `normal` aligns toward the non-auto inset, unsafely, or
                // with both set as the area's default (WPT
                // `position-area-alignment-inset-001`,
                // `position-visibility-anchors-valid`). The box is sized to
                // fit; `layout_positioned_box` starts it at the block's start
                // and `aligns` moves it.
                use crate::css::box_alignment::{AlignmentKeyword, AlignmentProperty, AlignmentSafety, AlignmentValue};
                let one_auto = low.is_auto() != high.is_auto();
                let toward_low = !low.is_auto();
                let justify = (axis == Axis::Horizontal) == (style.box_parent_writing_mode == WritingMode::HorizontalTB);
                let property = if justify { AlignmentProperty::JustifySelf } else { AlignmentProperty::AlignSelf };
                let value = crate::css::box_alignment::value_of(&style, property);
                let align = match value.keyword {
                    AlignmentKeyword::Normal | AlignmentKeyword::Auto if one_auto =>
                        Some(if toward_low { AreaAlign::Low } else { AreaAlign::High }),
                    AlignmentKeyword::Normal | AlignmentKeyword::Auto
                        if spans[index].align != AreaAlign::Stretch => Some(spans[index].align),
                    AlignmentKeyword::AnchorCenter => Some(AreaAlign::AnchorCenter),
                    _ => None,
                };
                if align.is_some() {
                    let start_low = start_is_min(axis, style.box_parent_writing_mode, style.text.direction);
                    let keyword = if start_low { AlignmentKeyword::Start } else { AlignmentKeyword::End };
                    crate::css::box_alignment::apply_value(&mut style, property,
                        AlignmentValue { keyword, safety: AlignmentSafety::Unsafe, ..value });
                }
                match (index, one_auto, toward_low) {
                    (_, false, _) => {}
                    (0, _, true) => style.box_.right = CssLength::Zero,
                    (0, _, false) => style.box_.left = CssLength::Zero,
                    (_, _, true) => style.box_.bottom = CssLength::Zero,
                    (_, _, false) => style.box_.top = CssLength::Zero,
                }
                if let Some(align) = align {
                    inset_aligned[index] = Some((align, one_auto));
                    zero_auto_margins(&mut style, index);
                }
                continue;
            }
            let self_align = if (axis == Axis::Horizontal) == inline_horizontal { style.layout.justify_self } else { style.layout.align_self };
            let align = if anchor_center(&style, axis) { AreaAlign::AnchorCenter }
                else { explicit_align(self_align, axis, table).unwrap_or(spans[index].align) };
            if index == 0 {
                style.box_.left = CssLength::Zero;
                if align == AreaAlign::Stretch { style.box_.right = CssLength::Zero; }
            } else {
                style.box_.top = CssLength::Zero;
                if align == AreaAlign::Stretch { style.box_.bottom = CssLength::Zero; }
            }
            aligns[index] = Some((spans[index], align));
        }
    } else {
        for (index, axis) in [Axis::Horizontal, Axis::Vertical].into_iter().enumerate() {
            // Without a default anchor `anchor-center` behaves as `center`
            // (§4.4; WPT `no-anchor-anchor-center`).
            let wants_center = crate::css::box_alignment::is_anchor_center(&style,
                if (axis == Axis::Horizontal) == inline_horizontal { crate::css::box_alignment::AlignmentProperty::JustifySelf }
                else { crate::css::box_alignment::AlignmentProperty::AlignSelf });
            if !wants_center { continue; }
            // Without an anchor a statically positioned axis stays put (WPT
            // `anchor-center-no-default`); with one the static position is
            // the start and the box centers over the anchor from there.
            let static_axis = if index == 0 { style.box_.left.is_auto() && style.box_.right.is_auto() }
                else { style.box_.top.is_auto() && style.box_.bottom.is_auto() };
            if static_axis && anchor.is_none() { continue; }
            centered[index] = true;
            // Auto margins do not take an anchor-centered axis's free space
            // (WPT `auto-margins-position-area`: fuchsia/aqua).
            if anchor.is_some() { zero_auto_margins(&mut style, index); }
            if index == 0 && static_axis { style.box_.left = CssLength::Zero; }
            if index == 1 && static_axis { style.box_.top = CssLength::Zero; }
        }
    }
    // The inset-modified containing block, for the fit test.
    let (parent_font_px, root_font_px) = fonts;
    let font_px = style.font_size_px(parent_font_px, root_font_px);
    let inset = |length: &CssLength, basis: f32| if length.is_auto() { 0.0 } else {
        engine.res_len_for_style(&style, length, font_px, basis, root_font_px)
    };
    let imcb_x = (cb.x + inset(&style.box_.left, cb.w), cb.right() - inset(&style.box_.right, cb.w));
    let imcb_y = (cb.y + inset(&style.box_.top, cb.h), cb.bottom() - inset(&style.box_.bottom, cb.h));
    if let Some(spans) = area {
        for (index, imcb) in [imcb_x, imcb_y].into_iter().enumerate() {
            let Some((align, one_auto)) = inset_aligned[index] else { continue };
            // One authored inset aligns toward itself, unsafely: no shift
            // back into the containing block (WPT `position-area-anchor-002`).
            // With both set the area's default alignment keeps its default
            // overflow safety: a box overflowing the inset-modified area is
            // shifted back into the containing block, whose scroll
            // container's reachable overflow counts (`shift_bounds`; WPT
            // `position-visibility-remove-no-overflow` lands at 50px,
            // `-anchors-visible-with-position` stays below the scrollport).
            let bounds = table.shift_bounds_in(style.box_.position == Position::Fixed, true);
            let (cb_low, cb_high) = if one_auto { (-1.0e9, 1.0e9) }
                else if index == 0 { (bounds.x, bounds.right()) } else { (bounds.y, bounds.bottom()) };
            let span = AreaSpan { low: imcb.0, high: imcb.1, cb_low, cb_high, ..spans[index] };
            aligns[index] = Some((span, align));
        }
    }
    if let Some(anchor) = anchor {
        let bounds = table.shift_bounds(style.box_.position == Position::Fixed);
        // Without an area, the box centers over the anchor within its
        // inset-modified containing block and shifts back inside it; the
        // shift is bounded by the containing block itself, and a box too
        // large for it starts at the block's start edge (Chrome 156; WPT
        // `anchor-center-overflow-002/-003`: `inset: 6px` boxes wider than
        // the inset-modified block land at the containing block's edges).
        for (index, (low, high, anchor_low, anchor_high, cb_low, cb_high)) in [
            (imcb_x.0, imcb_x.1, anchor.x, anchor.right(), bounds.x, bounds.right()),
            (imcb_y.0, imcb_y.1, anchor.y, anchor.bottom(), bounds.y, bounds.bottom())].into_iter().enumerate() {
            if !centered[index] { continue; }
            // A box that fits its inset-modified containing block stays
            // inside it (WPT `anchor-center-overflow-001`/`-004`); a larger
            // one is held by the containing block (`-002`/`-003`).
            let axis = if index == 0 { Axis::Horizontal } else { Axis::Vertical };
            let span = AreaSpan { low, high, anchor_low, anchor_high, align: AreaAlign::AnchorCenter, cb_low, cb_high, fit_inside: true,
                start_high: !start_is_min(axis, table.writing_mode, table.direction) };
            aligns[index] = Some((span, AreaAlign::AnchorCenter));
        }
    } else {
        for (index, (low, high)) in [imcb_x, imcb_y].into_iter().enumerate() {
            if !centered[index] { continue; }
            let span = AreaSpan { low, high, anchor_low: low, anchor_high: high, align: AreaAlign::Center, cb_low: low, cb_high: high, fit_inside: false,
                start_high: false };
            aligns[index] = Some((span, AreaAlign::Center));
        }
    }
    // A candidate may change sizes (`@position-try` `min-height`): lay the
    // box out afresh rather than from its cached geometry (WPT
    // `under-invalidation`).
    let resized = node.style.box_.width != style.box_.width || node.style.box_.height != style.box_.height
        || node.style.box_.min_width != style.box_.min_width || node.style.box_.min_height != style.box_.min_height
        || node.style.box_.max_width != style.box_.max_width || node.style.box_.max_height != style.box_.max_height;
    node.style = std::sync::Arc::new(style);
    // Fallback options also leave the cached geometry of another option.
    let tries = !matches!(source.rare().position_try_fallbacks.as_str().trim(), "" | "none");
    if resized || tries { crate::dom::mark_layout_dirty(node); }
    inherit_try_values(node, source);
    let fixed = node.style.box_.position == Position::Fixed && area.is_some();
    let fixed_cb = engine.fixed_cb.get();
    if fixed { engine.fixed_cb.set(cb); }
    place(node, cb);
    engine.fixed_cb.set(fixed_cb);
    for (index, aligned) in aligns.into_iter().enumerate() {
        let Some((span, align)) = aligned else { continue; };
        let margin = node.layout.margin_rect;
        let (start, size) = if index == 0 { (margin.x, margin.w) } else { (margin.y, margin.h) };
        let delta = span.start(size, align) - start;
        if delta.abs() > 0.001 {
            if index == 0 { shift_rects(node, delta, 0.0); } else { shift_rects(node, 0.0, delta); }
        }
    }
    // Chrome 155 compares sizes: a box shifted back into its containing block
    // still fits when its margin box is no larger than the inset-modified
    // containing block, whose negative sizes are empty.
    let margin = node.layout.margin_rect;
    const SLACK: f32 = 0.01;
    // `position-visibility: no-overflow` asks whether the placed box stays
    // inside (§6).
    // A scroll container's inset-modified containing block is judged where
    // it shows, at the current scroll offset (WPT
    // `anchor-scroll-position-try-012`: scrolled 250px down, the box below
    // its anchor fits again). Its edges from plain or auto insets follow the
    // scrollport; edges from anchor functions stay on the scrolled anchor
    // (Chrome 156 lays the box out against the scroll-adjusted anchor in the
    // scrollport). Areas keep their anchor-relative edges.
    let (sx, sy) = if area.is_none() { table.cb_scroll } else { (0.0, 0.0) };
    let moves = |length: &CssLength, by: f32| if matches!(length, CssLength::Anchor(_)) { 0.0 } else { by };
    let (imcb_x, imcb_y) = ((imcb_x.0 + moves(&source.box_.left, sx), imcb_x.1 + moves(&source.box_.right, sx)),
        (imcb_y.0 + moves(&source.box_.top, sy), imcb_y.1 + moves(&source.box_.bottom, sy)));
    *contained = margin.x >= imcb_x.0 - SLACK && margin.right() <= imcb_x.1 + SLACK
        && margin.y >= imcb_y.0 - SLACK && margin.bottom() <= imcb_y.1 + SLACK;
    margin.w <= (imcb_x.1 - imcb_x.0).max(0.0) + SLACK && margin.h <= (imcb_y.1 - imcb_y.0).max(0.0) + SLACK
}

/// css-anchor-position-1 §5.1: the option a box is placed with acts as a
/// cascade origin, so a descendant that `inherit`s one of its properties
/// (`RareStyle::position_try_inherits`, recorded by the cascade) takes the
/// option's value. `parent` is the style the children inherit from: the
/// attempt's option (or the base style). Only children with recorded bits
/// are cloned; a style is replaced (never mutated through a shared `Arc`)
/// only when a value changes, and the child is then laid out afresh.
/// Anonymous wrappers pass `parent` through; a child that inherits passes
/// its own updated style on.
pub(crate) fn inherit_try_values(node: &mut WebCore, parent: &ComputedStyle) {
    let mut changed = false;
    for child in &mut node.children {
        let bits = child.style.rare().position_try_inherits;
        if bits == 0 {
            if child.tag == "anonymous-block" { inherit_try_values(child, parent); }
            continue;
        }
        let mut style = (*child.style).clone();
        for (index, id) in crate::css::anchor::TRY_INHERIT_PROPERTIES.iter().enumerate() {
            if bits & (1 << index) != 0 { (crate::css::property_defs::get(*id).copy)(&mut style, parent); }
        }
        if style != *child.style {
            child.style = std::sync::Arc::new(style);
            child.layout.layout_dirty = true;
            child.layout.intrinsic_dirty = true;
            changed = true;
        }
        let own = child.style.clone();
        inherit_try_values(child, &own);
    }
    if changed {
        node.has_dirty_layout_descendant = true;
        node.layout.intrinsic_dirty = true;
    }
}

/// Substitute `node`'s anchor functions, apply its `position-area` and try
/// its `position-try-fallbacks` for the duration of `place`, when the current
/// anchor scope answers for it. Nested layout runs without the scope: it
/// belongs to this containing block's queries alone. `place` receives the
/// containing block to use, and may run once per option tried.
pub(crate) fn with_resolved_lengths(engine: &LayoutEngine, node: &mut WebCore, containing: Rect,
    fonts: (f32, f32), mut place: impl FnMut(&mut WebCore, Rect)) {
    let scope = SCOPE.with(|scope| scope.borrow_mut().take());
    let Some(table) = scope.as_ref().filter(|table| table.queries.contains_key(&node.node_id)) else {
        place(node, containing);
        SCOPE.with(|slot| *slot.borrow_mut() = scope);
        return;
    };
    let mut original = node.style.clone();
    if original.rare().position_visibility_hidden {
        // A previous layout hid the box; start from its cascaded visibility.
        let style = std::sync::Arc::make_mut(&mut original);
        style.text.visibility = true;
        style.rare_mut().position_visibility_hidden = false;
    }
    let base = Candidate::new(table, (*original).clone());
    let mut contained = true;
    let mut anchors_valid = true;
    let options = crate::css::anchor::parse_try_fallbacks(original.rare().position_try_fallbacks.as_str())
        .unwrap_or_default();
    let order = original.rare().position_try_order;
    // Anchors are found where they show, scrolled (§2.5): the box is placed,
    // its fit judged (§5; WPT `anchor-scroll-chained-fallback`,
    // `position-visibility-no-overflow-scroll`) and its area clamped
    // against the compensated anchor.
    table.shift.set(scroll_shift(table, node.node_id, &original));
    table.track_choice.set(!options.is_empty());
    #[allow(clippy::too_many_arguments)]
    fn try_all(engine: &LayoutEngine, table: &AnchorTable, node: &mut WebCore, base: &Candidate,
        candidates: &[Candidate], fonts: (f32, f32), place: &mut dyn FnMut(&mut WebCore, Rect),
        anchors_valid: &mut bool, contained: &mut bool) -> Option<usize> {
        let placed = candidates.iter().position(|candidate| {
            *anchors_valid = true;
            attempt(engine, table, node, candidate, fonts, place, contained, anchors_valid)
        });
        // When no option fits, the box keeps its base placement.
        if placed.is_none() {
            *anchors_valid = true;
            attempt(engine, table, node, base, fonts, place, contained, anchors_valid);
        }
        placed
    }
    // The `position-try-fallbacks` option the box is placed with, for
    // `@container anchored(fallback: …)` (css-anchor-position-2).
    let mut fallback: Option<&crate::css::anchor::TryOption> = None;
    if order != crate::types::PositionTryOrder::Normal && !options.is_empty() {
        // §5.2: the base style is one of the options; larger inset-modified
        // containing blocks go first, stably, so a larger fallback beats a
        // base that fits (WPT `position-try-order-include-base`).
        let mut candidates = vec![(base.clone(), None)];
        candidates.extend(options.iter().filter_map(|option|
            try_candidate(table, &original, option).map(|candidate| (candidate, Some(option)))));
        let horizontal = table.writing_mode == WritingMode::HorizontalTB;
        let width_first = match order {
            crate::types::PositionTryOrder::MostWidth => true,
            crate::types::PositionTryOrder::MostHeight => false,
            crate::types::PositionTryOrder::MostInlineSize => horizontal,
            _ => !horizontal,
        };
        let room = |candidate: &Candidate| {
            let (width, height) = imcb_size(engine, table, candidate, node.node_id, fonts);
            if width_first { width } else { height }
        };
        candidates.sort_by(|a, b| room(&b.0).total_cmp(&room(&a.0)));
        let (candidates, labels): (Vec<_>, Vec<_>) = candidates.into_iter().unzip();
        fallback = try_all(engine, table, node, &base, &candidates, fonts, &mut place, &mut anchors_valid, &mut contained)
            .and_then(|index| labels[index]);
    } else if !attempt(engine, table, node, &base, fonts, &mut place, &mut contained, &mut anchors_valid)
        && !options.is_empty()
    {
        let (candidates, labels): (Vec<_>, Vec<_>) = options.iter()
            .filter_map(|option| try_candidate(table, &original, option).map(|candidate| (candidate, option)))
            .unzip();
        fallback = try_all(engine, table, node, &base, &candidates, fonts, &mut place, &mut anchors_valid, &mut contained)
            .map(|index| labels[index]);
    }
    table.track_choice.set(false);
    let chosen = table.chosen.borrow_mut().take();
    let chosen_style: &ComputedStyle = chosen.as_ref().unwrap_or(&original);
    // Inheriting descendants end with the chosen option's values. The last
    // attempt is the chosen one (or the base when none fit), so this changes
    // nothing and leaves no layout dirty; without fallbacks there is no choice.
    if let Some(chosen) = chosen.as_ref() { inherit_try_values(node, chosen); }
    let anchor_visible = compensate_scroll(table, node, chosen_style);
    // A sticky anchor moves with its scroll container's scroll.
    if let Some(dep) = compensating_anchor(table, chosen_style, node.node_id)
        .and_then(|(name, scope)| table.find_box(&name, scope, node.node_id)).and_then(|anchor| anchor.sticky_dep) {
        let query = if dep.scroller == table.cb_id { table.cb_id } else { node.node_id };
        SCROLL_DEPS.with(|recorded| if let Some(recorded) = recorded.borrow_mut().as_mut() { recorded.push((query, dep)); });
    }
    // The fit was judged at the containing block's scroll offset: a scroll
    // of it may change the chosen option or the overflow.
    if table.scroller_cb && (!options.is_empty()
        || position_visibility(&original) & crate::css::anchor::NO_OVERFLOW != 0) {
        let (left, top) = table.cb_scroll;
        // Keyed by the containing block: its scroll re-lays it out, which
        // re-places its queries (a dirty query alone is not re-placed when
        // its containing block is a scroll container).
        let query = table.cb_id;
        SCROLL_DEPS.with(|recorded| if let Some(recorded) = recorded.borrow_mut().as_mut() {
            recorded.push((query, ScrollDep { scroller: table.cb_id, left, top, clip: UNCLIPPED, shift: (0.0, 0.0) }));
        });
    }
    table.shift.set((0.0, 0.0));
    let flags = position_visibility(&original);
    let hide = (flags & crate::css::anchor::NO_OVERFLOW != 0 && !contained)
        || (flags & crate::css::anchor::ANCHORS_VISIBLE != 0 && !anchor_visible)
        || (flags & crate::css::anchor::ANCHORS_VALID != 0 && !anchors_valid);
    if hide && original.text.visibility {
        // Paint and hit testing skip a hidden box's subtree.
        let style = std::sync::Arc::make_mut(&mut original);
        style.text.visibility = false;
        style.rare_mut().position_visibility_hidden = true;
    }
    if original.rare().container_anchored {
        let key = fallback.map_or(0, |option| crate::css::scroll_state::anchored_fallback_key(option,
            (original.text.writing_mode, original.text.direction), (table.writing_mode, table.direction)));
        if original.rare().anchored_fallback != key {
            std::sync::Arc::make_mut(&mut original).rare_mut().anchored_fallback = key;
        }
    }
    // getComputedStyle reports the chosen option's values (§5.1: they are
    // the position-try origin); kept beside the base style, which layout
    // goes on reading as its base candidate.
    let kept = fallback.and(chosen).map(|mut style| {
        style.rare_mut().position_try_chosen = None;
        style
    });
    if original.rare().position_try_chosen.as_deref() != kept.as_ref() {
        std::sync::Arc::make_mut(&mut original).rare_mut().position_try_chosen = kept.map(std::sync::Arc::new);
    }
    node.style = original;
    SCOPE.with(|slot| *slot.borrow_mut() = scope);
}

/// The computed values of the `@position-try` option `style` was placed
/// with (`RareStyle::position_try_chosen`), over its base values: the
/// properties an option can set (§5.1).
pub(crate) fn take_chosen_try_values(style: &mut ComputedStyle) {
    let Some(chosen) = style.rare().position_try_chosen.clone() else { return };
    for id in crate::css::anchor::TRY_INHERIT_PROPERTIES {
        (crate::css::property_defs::get(id).copy)(style, &chosen);
    }
    style.rare_mut().position_try_chosen = None;
}

fn collect_anchor_table(engine: &LayoutEngine, node: &WebCore, containing: Rect,
    search: Search, font_px: f32, viewport_scroll: Option<(f32, f32)>,
    column_flow: Option<&AnchorColumnFlow<'_>>) -> AnchorTable {
    let border = node.layout.border_rect;
    let mut table = AnchorTable {
        containing, direction: node.style.text.direction, writing_mode: node.style.text.writing_mode,
        viewport_scroll, document_extent: (border.right().max(containing.right()), border.bottom().max(containing.bottom())),
        scroller_cb: { let (x, y) = node.used_overflow();
            [x, y].iter().any(|overflow| matches!(overflow, Overflow::Auto | Overflow::Scroll | Overflow::Hidden)) },
        cb_scroll: (node.layout.scroll_left, node.layout.scroll_top), cb_id: node.node_id,
        inputs: engine.anchor_inputs.borrow().clone(),
        ..AnchorTable::default()
    };
    let mut sticky = crate::renderer::display_list_builder::StickyGeometryContext::for_subtree(node, engine.root_font_px,
        viewport_scroll.map(|(x, y)| (x, y, containing.w, containing.h)), (engine.viewport_w, engine.viewport_h));
    sticky.enter(node);
    collect(engine, &mut table, node, search, None, &mut 0, &mut Vec::new(), true, &Xf::default(), font_px,
        None, (sticky, (0.0, 0.0), (0.0, 0.0), None, node.style.effects.top_layer_order), column_flow);
    table.resolve_late_chains();
    table
}

/// A single absolutely positioned query inside the column flow sees its
/// anchor in that flow's stitched coordinates (CSS Anchor Positioning §2).
pub(super) fn column_flow_anchor_table(engine: &LayoutEngine, node: &WebCore, containing: Rect,
    columns: &[Rect], query: u32, font_px: f32) -> Option<AnchorTable> {
    let flow = AnchorColumnFlow { columns, complete: true.into(), fragmented: false.into() };
    let table = collect_anchor_table(engine, node, containing, Search { absolute: true, fixed: false },
        font_px, None, Some(&flow));
    (flow.complete.get() && flow.fragmented.get() && table.queries.contains_key(&query)).then_some(table)
}

pub(super) fn layout_column_flow_query(engine: &LayoutEngine, node: &mut WebCore, table: AnchorTable,
    fonts: (f32, f32)) {
    let containing = table.containing;
    let previous = SCOPE.with(|scope| scope.borrow_mut().replace(table));
    layout_positioned_static(engine, node, containing, fonts.0, fonts.1, None, None);
    SCOPE.with(|scope| *scope.borrow_mut() = previous);
}

/// Re-place the boxes in `node`'s subtree whose containing block is `node`
/// (with padding box `containing`) and that use anchor functions.
pub(crate) fn place_anchored(engine: &LayoutEngine, node: &mut WebCore, containing: Rect,
    absolute: bool, fixed: bool, font_px: f32, root_font_px: f32, viewport_scroll: Option<(f32, f32)>) {
    if !crate::css::anchor::any_live() { return; }
    let table = collect_anchor_table(engine, node, containing, Search { absolute, fixed },
        font_px, viewport_scroll, None);
    if table.queries.is_empty() { return; }
    let outer = SCOPE.with(|scope| scope.borrow_mut().replace(table));
    if place_queries(engine, node, containing, Search { absolute, fixed }, font_px, root_font_px) {
        extend_scroll_extents(engine, node);
    }
    SCOPE.with(|scope| *scope.borrow_mut() = outer);
}

thread_local! {
    /// Set while anchored boxes are final and count in scroll extents
    /// (`defers_scroll_extent`); only through `IncludeAnchored`.
    static INCLUDE_ANCHORED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Makes anchored boxes count in the scroll extents measured while it
/// lives, restoring the previous state when dropped.
pub(crate) struct IncludeAnchored(bool);

impl IncludeAnchored {
    pub(crate) fn enter() -> Self { Self(INCLUDE_ANCHORED.with(|flag| flag.replace(true))) }
}

impl Drop for IncludeAnchored {
    fn drop(&mut self) { INCLUDE_ANCHORED.with(|flag| flag.set(self.0)); }
}

/// Whether `child`, a box `place_anchored` re-places, adds nothing to its
/// ancestors' scroll extents yet: its layout put it at its static position,
/// and it counts once, at its anchored rect, when `extend_scroll_extents`
/// measures again (css-overflow-3 §2.2 scrollable overflow is that of the
/// boxes as positioned; WPT css-anchor-position
/// `anchor-scroll-position-try-012`, `anchor-scroll-to-sticky-002`; Chrome
/// 157). Pages without live anchor lengths pay one position compare.
pub(crate) fn defers_scroll_extent(child: &WebCore) -> bool {
    matches!(child.style.box_.position, Position::Absolute | Position::Fixed)
        && crate::css::anchor::any_live()
        && !INCLUDE_ANCHORED.with(std::cell::Cell::get)
        && uses_anchor_positioning(&child.style)
}

/// Measure `node`'s scrollable overflow again now that its re-placed
/// descendants are final. Their layout-time extents left them out
/// (`defers_scroll_extent`), so the stored extents are the flow's own and
/// growing them by every child at its final rect counts each anchored box
/// once, where it ends up.
fn extend_scroll_extents(engine: &LayoutEngine, node: &mut WebCore) {
    let _include = IncludeAnchored::enter();
    let content = node.layout.content_rect;
    let scrollport_y = super::bottom_start_block_scrollport_y(engine, node, node.auto_inline_bar_shown());
    let (width, height) = scroll_extents_from_children(engine, node, content.x, content.y,
        node.layout.scroll_width, node.layout.scroll_height, scrollport_y);
    node.layout.scroll_width = width;
    node.layout.scroll_height = height;
}

/// Returns whether any box in `node`'s subtree was re-placed.
fn place_queries(engine: &LayoutEngine, node: &mut WebCore, containing: Rect, search: Search,
    font_px: f32, root_font_px: f32) -> bool {
    let mut placed = false;
    for child in node.effective_children_mut() {
        if matches!(child.used_display(), Display::None) { continue; }
        let query = SCOPE.with(|scope| scope.borrow().as_ref()
            .is_some_and(|table| table.queries.contains_key(&child.node_id)));
        if query {
            // A box whose own axis stays auto keeps its current static spot.
            // Under RTL that spot is its right edge, which must survive an
            // `anchor-size()` width.
            let static_y = Some(child.layout.margin_rect.y);
            if child.style.text.direction == Direction::RTL {
                let saved = (child.layout.abs_static_x, child.layout.abs_static_x_is_right_edge);
                child.layout.abs_static_x = Some(child.layout.margin_rect.right());
                child.layout.abs_static_x_is_right_edge = true;
                layout_positioned_static(engine, child, containing, font_px, root_font_px, None, static_y);
                (child.layout.abs_static_x, child.layout.abs_static_x_is_right_edge) = saved;
            } else {
                layout_positioned_static(engine, child, containing, font_px, root_font_px,
                    Some(child.layout.margin_rect.x), static_y);
            }
            SCOPE.with(|scope| if let Some(table) = scope.borrow_mut().as_mut() { table.refresh(child); });
            placed = true;
            // A fixed query nested in a fixed query shares the viewport as
            // its containing block: it is placed after its ancestor moved
            // it (WPT `anchor-scroll-fixedpos-nested-001/002`).
        }
        let search_child = Search {
            absolute: search.absolute && !establishes_positioned_containing_block(child),
            fixed: search.fixed && !establishes_fixed_positioned_containing_block(child),
        };
        if search_child.absolute || search_child.fixed {
            let child_font_px = child.style.font_size_px(font_px, root_font_px);
            if place_queries(engine, child, containing, search_child, child_font_px, root_font_px) {
                extend_scroll_extents(engine, child);
                placed = true;
            }
        }
    }
    placed
}
